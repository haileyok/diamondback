//! Whoever has a stolen session can give an account that never confirmed its address another one. That alone must not be enough for the DID: the
//! codes go to the new address then. So for 72 hours no code changes the identity. They begin when the address before was warned; `tell` stands
//! for that here. The warning itself is in warnings.rs.

use super::directory::{go, operations, sign};
use super::mails::{age, confirm, mailed, mails, request_reset, reset, rest, said, someone, token, update};
use super::operator;
use super::sessions::{number_of, sign_in};
use super::status::{DOWN, UP, meanwhile_after, order};
use super::steps::{Act, change, put, row, rows, walk};
use crate::world::{Ask, Reply, World, now_ms};
use server::{Account, Clock, Held, Readdressed, Step};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::thread::{sleep, spawn};
use std::time::Duration;
use store::Reads;

const REQUEST: &str = "com.atproto.identity.requestPlcOperationSignature";
const REQUEST_CONFIRMATION: &str = "com.atproto.server.requestEmailConfirmation";
const REQUEST_UPDATE: &str = "com.atproto.server.requestEmailUpdate";
const HOUR: u64 = 60 * 60 * 1000;
const MALLORY: &str = "mallory@elsewhere.example";
const ALICE: &str = "alice@example.com";

pub fn read(world: &World, did: &str) -> Account {
    let number = world.server.store.account(did).unwrap();
    Account::read(&row(world, number, b"a/").unwrap()).unwrap()
}

pub fn mark(world: &World, did: &str) -> Option<Readdressed> {
    read(world, did).readdressed
}

/// As if the warning had gone out.
pub fn tell(world: &World, did: &str) {
    assert!(read(world, did).due().is_some());
    change(world, did, |account| account.heard(now_ms()));
}

/// The same for every account, for a test that is about something else.
pub fn tell_all(world: &World) {
    for number in 1..10 {
        if let Some(mut account) = row(world, number, b"a/").and_then(|row| Account::read(&row)) {
            account.heard(now_ms());
            put(world, number, vec![(b"a/".to_vec(), Some(account.write()))]);
        }
    }
}

/// And as if the 72 hours were over since.
pub fn free_all(world: &World) {
    tell_all(world);
    for number in 1..10 {
        if let Some(mut account) = row(world, number, b"a/").and_then(|row| Account::read(&row))
            && let Some(change) = &mut account.readdressed
        {
            change.clock = Clock::Runs(1);
            put(world, number, vec![(b"a/".to_vec(), Some(account.write()))]);
        }
    }
}

/// As if it had gone out so long ago.
pub fn wait(world: &World, did: &str, ms: u64) {
    change(world, did, |account| account.readdressed.as_mut().unwrap().clock = Clock::Runs(now_ms() - ms));
}

#[track_caller]
pub fn is_held(world: &World, did: &str, reply: &Reply) {
    let account = read(world, did);
    let when = match account.held(now_ms()).expect("not held") {
        Held::Until(until) => format!("until {}", server::plain_time(until)),
        Held::Open => "for now".to_string(),
    };
    let more = if account.held_address(now_ms()).is_some() { ". The address before gets a mail, with a code that puts it back" } else { "" };
    let words = "The email address of this account was changed lately, without a code from the one before. In case that wasn't its owner, codes from \
                 mails can't be used for this";
    reply.is(400, "InvalidRequest", &format!("{words} {when}{more}"));
}

/// No code goes out, and none is taken.
#[track_caller]
fn all_is_held(world: &World, did: &str, session: &str) {
    let sent = mails(world);
    is_held(world, did, &go(world, &Ask::poke(REQUEST).bearer(session)));
    is_held(world, did, &go(world, &sign(session, "AAAAA-AAAAA", r#","rotationKeys":["did:key:zThief"]"#)));
    assert_eq!((mails(world), operations(world, did).len()), (sent, 1));
}

/// Whoever reads this account's mails gets a signature.
#[track_caller]
fn is_free(world: &World, session: &str) {
    rest(world);
    assert_eq!(go(world, &Ask::poke(REQUEST).bearer(session)).status, 200);
    go(world, &sign(session, &mailed(world, "PLC update"), "")).ok();
}

/// The three requests of whoever has a stolen token.
#[test]
fn a_stolen_session_is_not_enough_for_a_did() {
    let world = World::new();
    let (_, did, stolen) = someone(&world, "alice");
    // The owner has just asked for a code, and the thief has read it over a shoulder.
    go(&world, &Ask::poke(REQUEST).bearer(&stolen));
    let code = mailed(&world, "PLC update");
    let before = now_ms();
    go(&world, &update(&stolen, MALLORY, "")).ok();
    let made = mark(&world, &did).unwrap();
    assert!((before..=now_ms()).contains(&made.at));
    assert_eq!((made.before.as_deref(), made.clock), (Some(ALICE), Clock::Due(ALICE.into())));
    all_is_held(&world, &did, &stolen);
    is_held(&world, &did, &go(&world, &sign(&stolen, &code, "")));
    // While nobody knows whether the warning went out there is no end.
    change(&world, &did, |account| account.readdressed.as_mut().unwrap().at = now_ms() - 1000 * HOUR);
    all_is_held(&world, &did, &stolen);
    tell(&world, &did);
    all_is_held(&world, &did, &stolen);
    wait(&world, &did, 72 * HOUR - 60_000);
    all_is_held(&world, &did, &stolen);
    wait(&world, &did, 72 * HOUR);
    go(&world, &sign(&stolen, &code, "")).is(400, "InvalidToken", "Token is invalid");
    is_free(&world, &stolen);
}

/// To put the old address back ends nothing. It begins anew, and so does each change.
#[test]
fn there_and_back_again() {
    let world = World::new();
    let (_, did, stolen) = someone(&world, "alice");
    let due = |email: &str| Clock::Due(email.into());
    go(&world, &update(&stolen, MALLORY, "")).ok();
    // Only one address at a time can be due.
    let words = "The address before this one still has to hear of the last change. Try again in a few minutes";
    for email in [ALICE, "mallory2@elsewhere.example"] {
        go(&world, &update(&stolen, email, "")).is(429, "RateLimitExceeded", words);
    }
    assert_eq!((said(&world, &stolen).0.as_str(), mark(&world, &did).unwrap().clock), (MALLORY, due(ALICE)));
    wait(&world, &did, 71 * HOUR);
    go(&world, &update(&stolen, ALICE, "")).ok();
    assert_eq!(mark(&world, &did).unwrap().clock, due(MALLORY));
    all_is_held(&world, &did, &stolen);
    // What the owner did first says nothing of what a thief does later, so the address is warned again.
    wait(&world, &did, 71 * HOUR);
    go(&world, &update(&stolen, MALLORY, "")).ok();
    assert_eq!(mark(&world, &did).unwrap().clock, due(ALICE));
    all_is_held(&world, &did, &stolen);
}

/// However often a thief changes the address, there is a way back, and nobody else gets the old one.
#[test]
fn nobody_waits_the_way_back_out() {
    let world = World::new();
    let (_, did, stolen) = someone(&world, "alice");
    let (_, _, bobs) = someone(&world, "bob");
    go(&world, &update(&stolen, MALLORY, "")).ok();
    change(&world, &did, |account| account.readdressed.as_mut().unwrap().undo = Some("the seed".into()));
    for round in 0..20 {
        // Two days for each
        wait(&world, &did, 48 * HOUR);
        go(&world, &update(&stolen, &format!("mallory{round}@elsewhere.example"), "")).ok();
        let mark = mark(&world, &did).unwrap();
        assert_eq!((mark.before.as_deref(), mark.undo.as_deref()), (Some(ALICE), Some("the seed")));
        assert_eq!(go(&world, &update(&bobs, ALICE, "")).status, 400);
        assert_eq!(rows(&world, 0, "e/").len(), 3);
        all_is_held(&world, &did, &stolen);
    }
    // The next mark after a free time has nothing of this one.
    wait(&world, &did, 72 * HOUR);
    go(&world, &update(&stolen, MALLORY, "")).ok();
    let mark = mark(&world, &did).unwrap();
    assert_eq!(mark.before.as_deref(), Some("mallory19@elsewhere.example"));
    assert!(mark.undo.is_some_and(|undo| undo.len() == 32 && undo != "the seed"));
}

/// A code from the new address says who reads that one, and nothing of who had the account before.
#[test]
fn what_does_not_end_it() {
    let world = World::new();
    let (made, did, stolen) = someone(&world, "alice");
    let number = number_of(&world, &made);
    go(&world, &update(&stolen, MALLORY, "")).ok();
    let start = mark(&world, &did);
    go(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&stolen)).ok();
    go(&world, &confirm(&stolen, MALLORY, &mailed(&world, "email confirmation"))).ok();
    assert!(said(&world, &stolen).1 && mark(&world, &did) == start);
    all_is_held(&world, &did, &stolen);
    // Another address with a code, and the same one again without any
    go(&world, &Ask::poke(REQUEST_UPDATE).bearer(&stolen)).ok();
    go(&world, &update(&stolen, "mallory2@elsewhere.example", &token(&mailed(&world, "email update")))).ok();
    assert_eq!(mark(&world, &did), start);
    go(&world, &update(&stolen, "mallory2@elsewhere.example", "")).ok();
    assert_eq!(mark(&world, &did), start);
    all_is_held(&world, &did, &stolen);
    // A new password, if somebody gets one
    if go(&world, &request_reset("mallory2@elsewhere.example")).status == 200 {
        go(&world, &reset(&mailed(&world, "password reset"), "mallory-pass")).ok();
        assert_eq!(mark(&world, &did), start);
        let session = go(&world, &sign_in("alice.pds.test", "mallory-pass")).ok().at("accessJwt");
        all_is_held(&world, &did, &session);
    }
    assert!(rows(&world, number, "m/plc").is_empty());
}

/// An account that is taken down may leave, as in the reference. One that is held may not, and its time stands still: the owner can't sign in to
/// do anything.
#[test]
fn a_takedown_stops_the_clock() {
    let world = World::new();
    let (_, did, stolen) = someone(&world, "alice");
    let (_, bobs_did, _) = someone(&world, "bob");
    let leaving = |name: &str| {
        let body = format!(r#"{{"identifier":"{name}.pds.test","password":"{name}-pass","allowTakendown":true}}"#);
        go(&world, &Ask::post("com.atproto.server.createSession", &body)).ok().at("accessJwt")
    };
    go(&world, &update(&stolen, MALLORY, "")).ok();
    wait(&world, &did, 70 * HOUR);
    for did in [&did, &bobs_did] {
        go(&world, &order(did, DOWN)).ok();
    }
    is_free(&world, &leaving("bob"));
    let session = leaving("alice");
    all_is_held(&world, &did, &session);
    let Clock::Stands(over) = mark(&world, &did).unwrap().clock else { panic!("the clock runs") };
    assert!((70 * HOUR..70 * HOUR + 60_000).contains(&over));
    // Another order changes nothing.
    go(&world, &order(&did, DOWN)).ok();
    assert_eq!(mark(&world, &did).unwrap().clock, Clock::Stands(over));
    all_is_held(&world, &did, &leaving("alice"));
    go(&world, &order(&did, UP)).ok();
    let Some(Held::Until(until)) = read(&world, &did).held(now_ms()) else { panic!("it is free") };
    assert!((HOUR..=2 * HOUR).contains(&(until - now_ms())));
    // A takedown after the time brings nothing back.
    wait(&world, &did, 72 * HOUR);
    go(&world, &order(&did, DOWN)).ok();
    is_free(&world, &leaving("alice"));
}

/// What takes a code from the old address needs no warning, and no 72 hours.
#[test]
fn what_does_not_begin_it() {
    let world = World::new();
    let (made, did, session) = someone(&world, "alice");
    let number = number_of(&world, &made);
    go(&world, &update(&session, "Alice@Example.com", "")).ok();
    is_free(&world, &session);
    go(&world, &request_reset(ALICE)).ok();
    go(&world, &reset(&mailed(&world, "password reset"), "owners-pass")).ok();
    let session = go(&world, &sign_in("alice.pds.test", "owners-pass")).ok().at("accessJwt");
    is_free(&world, &session);
    go(&world, &Ask::poke(REQUEST_UPDATE).bearer(&session)).ok();
    let code = mailed(&world, "email update");
    age(&world, number, "m/update", 60_000);
    go(&world, &update(&session, "alice2@example.com", &token(&code))).ok();
    assert_eq!(mark(&world, &did), None);
    is_free(&world, &session);
}

/// Nobody is to be warned if there was no address, but the codes go to a new one all the same.
#[test]
fn an_account_without_an_address() {
    let world = World::new();
    let (_, did, stolen) = someone(&world, "alice");
    change(&world, &did, |account| account.email = None);
    go(&world, &update(&stolen, MALLORY, "")).ok();
    assert!(matches!(mark(&world, &did).unwrap(), Readdressed { before: None, clock: Clock::Runs(_), .. }));
    all_is_held(&world, &did, &stolen);
}

/// Whose account has each address, by the rows of owner 0.
fn owners(world: &World) -> Vec<String> {
    let of = |row: (String, Vec<u8>)| format!("{} {}", row.0.strip_prefix("e/").unwrap(), u32::from_be_bytes(row.1[..4].try_into().unwrap()));
    rows(world, 0, "e/").into_iter().map(of).collect()
}

fn sign_up(name: &str, email: &str) -> Ask {
    let body = format!(r#"{{"handle":"{name}.pds.test","email":"{email}","password":"{name}-pass"}}"#);
    Ask::post("com.atproto.server.createAccount", &body)
}

/// Nobody else gets the owner's address while the account is held, or there would be no way back. Its row goes when it is worth nothing.
#[test]
fn the_old_address_stays_with_the_account() {
    let world = World::new();
    let (made, did, stolen) = someone(&world, "alice");
    let (bob, _, bobs) = someone(&world, "bob");
    let (alice, bob) = (number_of(&world, &made), number_of(&world, &bob));
    let owns = |email: &str, number: u32| format!("{email} {number}");
    let bobs_own = owns("bob@example.com", bob);
    go(&world, &update(&stolen, MALLORY, "")).ok();
    assert_eq!(owners(&world), [owns("alice@example.com", alice), bobs_own.clone(), owns(MALLORY, alice)]);
    let taken = "This email address is already in use, please use a different email.";
    go(&world, &update(&bobs, "Alice@example.com", "")).is(400, "InvalidRequest", taken);
    let reply = go(&world, &sign_up("carol", "Alice@example.com"));
    assert!(reply.status == 400 && reply.text().contains("Email already taken"), "{}", reply.text());
    // Its owner signs in with it, but no mail goes there or to the new one for it.
    let sign_in = |email: &str, name: &str| go(&world, &sign_in(email, &format!("{name}-pass")));
    assert_eq!(sign_in("ALICE@example.com", "alice").ok().at("did"), did);
    let sent = mails(&world);
    assert_eq!(go(&world, &request_reset("alice@example.com")).status, 400);
    assert_eq!(mails(&world), sent);

    // The second change frees the address in between, with a code or without one.
    tell(&world, &did);
    go(&world, &update(&stolen, "mallory2@elsewhere.example", "")).ok();
    assert_eq!(owners(&world), [owns("alice@example.com", alice), bobs_own.clone(), owns("mallory2@elsewhere.example", alice)]);
    change(&world, &did, |account| account.confirmed = Some(1));
    go(&world, &Ask::poke(REQUEST_UPDATE).bearer(&stolen)).ok();
    go(&world, &update(&stolen, MALLORY, &token(&mailed(&world, "email update")))).ok();
    assert_eq!(owners(&world), [owns("alice@example.com", alice), bobs_own.clone(), owns(MALLORY, alice)]);

    // Then the time is over, and whoever comes first gets it. Nothing has to run for that.
    wait(&world, &did, 72 * HOUR);
    assert_eq!(sign_in("alice@example.com", "alice").status, 401);
    assert_eq!(owners(&world).len(), 3);
    let carol = number_of(&world, &go(&world, &sign_up("carol", "alice@example.com")).ok());
    assert_eq!(owners(&world), [owns("alice@example.com", carol), bobs_own.clone(), owns(MALLORY, alice)]);
    assert_eq!(sign_in("alice@example.com", "carol").status, 200);
    // The next change of the first account leaves hers alone.
    go(&world, &update(&stolen, "mallory3@elsewhere.example", "")).ok();
    assert_eq!(owners(&world), [owns("alice@example.com", carol), bobs_own, owns("mallory3@elsewhere.example", alice), owns(MALLORY, alice)]);
}

/// A row that is worth nothing goes with the account, or with the next change, and with nobody else's.
#[test]
fn no_address_is_left_behind() {
    let request = "com.atproto.server.requestAccountDelete";
    let delete = |did: &str, code: &str| {
        Ask::post("com.atproto.server.deleteAccount", &format!(r#"{{"did":"{did}","password":"alice-pass","token":"{code}"}}"#))
    };
    let world = World::new();
    let (_, did, session) = someone(&world, "alice");
    go(&world, &update(&session, MALLORY, "")).ok();
    wait(&world, &did, 72 * HOUR);
    go(&world, &Ask::poke(request).bearer(&session)).ok();
    let last = delete(&did, &mailed(&world, "account deletion"));
    // How long ago the address changed. No code is good for this meanwhile, wherever it may come from.
    for ms in [0, 72 * HOUR - 60_000] {
        wait(&world, &did, ms);
        is_held(&world, &did, &go(&world, &last));
        assert_eq!(owners(&world).len(), 2);
    }
    wait(&world, &did, 72 * HOUR);
    go(&world, &last).ok();
    assert!(owners(&world).is_empty());
    // Somebody else has it by then.
    let world = World::new();
    let (_, did, session) = someone(&world, "alice");
    go(&world, &update(&session, MALLORY, "")).ok();
    wait(&world, &did, 72 * HOUR);
    let (bob, _, bobs) = someone(&world, "bob");
    let bob = number_of(&world, &bob);
    go(&world, &update(&bobs, "alice@example.com", "")).ok();
    go(&world, &Ask::poke(request).bearer(&session)).ok();
    go(&world, &delete(&did, &mailed(&world, "account deletion"))).ok();
    assert_eq!(owners(&world), [format!("alice@example.com {bob}"), format!("bob@example.com {bob}")]);
    // And a change after the time frees what is left from before.
    let world = World::new();
    let (made, did, session) = someone(&world, "alice");
    let alice = number_of(&world, &made);
    go(&world, &update(&session, "one@example.com", "")).ok();
    wait(&world, &did, 72 * HOUR);
    go(&world, &update(&session, "two@example.com", "")).ok();
    assert_eq!(owners(&world), [format!("one@example.com {alice}"), format!("two@example.com {alice}")]);
    tell(&world, &did);
    go(&world, &update(&session, "one@example.com", "")).ok();
    assert_eq!(owners(&world), [format!("one@example.com {alice}")]);
}

/// Whoever deletes an account has a view of the server's rows and then one of the account's. If that gets another address between the two, the server's rows don't say yet whose
/// that address is. Its row has to go all the same, or it leads to nobody, and nobody could ever have the address again.
#[test]
fn an_address_from_in_between_goes_too() {
    for who in ["the operator", "the owner, with a code", "somebody with a session"] {
        let world = World::new();
        let (_, did, session) = someone(&world, "alice");
        let email = "between@example.com";
        let first = match who {
            "the operator" => Ask::post("com.atproto.admin.updateAccountEmail", &format!(r#"{{"account":"{did}","email":"{email}"}}"#)).admin(),
            "the owner, with a code" => {
                change(&world, &did, |account| account.confirmed = Some(1));
                go(&world, &Ask::poke(REQUEST_UPDATE).bearer(&session)).ok();
                update(&session, email, &token(&mailed(&world, "email update")))
            }
            _ => update(&session, email, ""),
        };
        let (server, was) = (world.server.clone(), Arc::new(AtomicBool::new(false)));
        let done = was.clone();
        let change = move || {
            assert!(matches!(first.job().run(&server, Reads::Wait), Step::Commit(..)));
            done.store(true, Ordering::Relaxed);
        };
        world.server.store.standin_after_view(1, Box::new(change));
        go(&world, &operator::delete(&did)).ok();
        assert!(was.load(Ordering::Relaxed) && world.server.store.account(&did).is_none(), "{who}");
        assert_eq!(owners(&world), [""; 0], "{who}");
        go(&world, &sign_up("bob", email)).ok();
    }
}

/// Such a row from an older program keeps nobody from the address.
#[test]
fn a_row_that_leads_to_nobody() {
    let world = World::new();
    let (made, _, session) = someone(&world, "alice");
    let nobodys = |email: &str| (format!("e/{email}").into_bytes(), Some(b"\0\0\0\x63did:plc:aaaaaaaaaaaaaaaaaaaaaaaa".to_vec()));
    put(&world, 0, vec![nobodys("bob@example.com"), nobodys("two@example.com")]);
    assert_eq!(go(&world, &request_reset("bob@example.com")).status, 400);
    let bob = go(&world, &sign_up("bob", "bob@example.com")).ok();
    go(&world, &update(&session, "two@example.com", "")).ok();
    let (alice, bob) = (number_of(&world, &made), number_of(&world, &bob));
    assert_eq!(owners(&world), [format!("alice@example.com {alice}"), format!("bob@example.com {bob}"), format!("two@example.com {alice}")]);
}

/// The account still knows what it had before, but that says nothing about whose it is now.
#[test]
fn back_to_an_address_that_somebody_else_had() {
    let world = World::new();
    let (made, did, session) = someone(&world, "alice");
    let (_, bobs_did, bobs) = someone(&world, "bob");
    let alice = number_of(&world, &made);
    go(&world, &update(&session, MALLORY, "")).ok();
    wait(&world, &did, 72 * HOUR);
    go(&world, &update(&bobs, ALICE, "")).ok();
    assert_eq!(go(&world, &update(&session, ALICE, "")).status, 400);
    // With a code, so nothing of it stays with him.
    change(&world, &bobs_did, |account| (account.readdressed, account.confirmed) = (None, Some(1)));
    go(&world, &Ask::poke(REQUEST_UPDATE).bearer(&bobs)).ok();
    go(&world, &update(&bobs, "bob2@example.com", &token(&mailed(&world, "email update")))).ok();
    assert!(!owners(&world).iter().any(|owner| owner.starts_with(ALICE)));
    go(&world, &update(&session, ALICE, "")).ok();
    assert!(owners(&world).contains(&format!("{ALICE} {alice}")));
    go(&world, &sign_in(ALICE, "alice-pass")).ok();
    assert_eq!(go(&world, &sign_up("carol", ALICE)).status, 400);
}

/// At the end of the 72 hours one request still finds the account held, and another one that the address is free.
#[test]
fn an_address_is_free_for_one() {
    let world = World::new();
    let (made, did, session) = someone(&world, "alice");
    let (bob, _, bobs) = someone(&world, "bob");
    let (alice, bob) = (number_of(&world, &made), number_of(&world, &bob));
    go(&world, &update(&session, MALLORY, "")).ok();
    // The first would make the time longer, and has its batch when the time is over.
    wait(&world, &did, 72 * HOUR - 1000);
    meanwhile_after(&world, &update(&bobs, "alice@example.com", ""), 1200);
    go(&world, &update(&session, "mallory2@elsewhere.example", "")).ok();
    let all = ["alice@example.com", "bob@example.com", MALLORY, "mallory2@elsewhere.example"];
    let of = [bob, bob, alice, alice];
    let mut expected: Vec<String> = all.iter().zip(of).map(|(email, number)| format!("{email} {number}")).collect();
    expected.sort();
    assert_eq!(owners(&world), expected);
    // What it could still go back to is not somebody else's.
    assert_eq!(mark(&world, &did).unwrap().before.as_deref(), Some(MALLORY));

    // While a sign-up is about to take it, the one that had it can't.
    let world = World::new();
    let (made, did, session) = someone(&world, "alice");
    let alice = number_of(&world, &made);
    go(&world, &update(&session, MALLORY, "")).ok();
    wait(&world, &did, 72 * HOUR);
    let walked = walk(&world, &sign_up("carol", ALICE), |_, _| {
        assert_eq!(go(&world, &update(&session, ALICE, "")).status, 400);
        Act::Go
    });
    assert!(walked.stops.len() > 1);
    let carol = number_of(&world, &walked.reply.ok());
    assert_eq!(owners(&world), [format!("{ALICE} {carol}"), format!("{MALLORY} {alice}")]);
}

/// The other way round: the first one makes the time longer before the other one has its batch. Then the address isn't free any more.
#[test]
fn an_address_stays_with_whoever_was_first() {
    let world = World::new();
    let (made, did, session) = someone(&world, "alice");
    let (_, _, bobs) = someone(&world, "bob");
    go(&world, &update(&session, MALLORY, "")).ok();
    wait(&world, &did, 72 * HOUR - 1000);
    let (has_looked, looked) = channel();
    let (goes_on, first_is_done) = channel::<()>();
    let (server, mut second) = (world.server.clone(), update(&bobs, ALICE, "").job());
    let others = world.server.clone();
    let (at_work, threads) = channel();
    // The first has its batch, and the time is over. The second finds the address free, and stops before its batch is looked at.
    world.server.store.standin_meanwhile(Box::new(move || {
        sleep(Duration::from_millis(1200));
        others.store.standin_meanwhile(Box::new(move || {
            has_looked.send(()).unwrap();
            first_is_done.recv().unwrap();
        }));
        at_work.send(spawn(move || match second.run(&server, Reads::Wait) {
            Step::Answer(response) => response.status,
            Step::Commit(_, response) => response.status,
            _ => panic!("it waits for something"),
        }))
        .unwrap();
        looked.recv().unwrap();
    }));
    go(&world, &update(&session, "mallory2@elsewhere.example", "")).ok();
    goes_on.send(()).unwrap();
    assert_eq!(threads.recv().unwrap().join().unwrap(), 400);
    assert!(owners(&world).contains(&format!("{ALICE} {}", number_of(&world, &made))));
    assert_eq!(read(&world, &did).held_address(now_ms()), Some(ALICE));
}

/// No code from before a change is left after it, so nobody gets here. If one ever is, it doesn't count.
#[test]
fn a_code_that_should_be_gone() {
    let world = World::new();
    let (_, did, _) = someone(&world, "alice");
    go(&world, &request_reset(ALICE)).ok();
    let code = mailed(&world, "password reset");
    let held = Readdressed { at: now_ms(), before: None, clock: Clock::Runs(now_ms()), undo: None };
    change(&world, &did, |account| account.readdressed = Some(held));
    is_held(&world, &did, &go(&world, &reset(&code, "mallorys-pass")));
    wait(&world, &did, 72 * HOUR);
    go(&world, &reset(&code, "alices-pass")).ok();
}

/// A restart, a new session and another handle change nothing, and nobody else is held.
#[test]
fn it_is_the_account_that_is_held() {
    let world = World::new();
    let (_, did, stolen) = someone(&world, "alice");
    let (_, _, bobs) = someone(&world, "bob");
    go(&world, &update(&stolen, MALLORY, "")).ok();
    let session = go(&world, &sign_in("alice.pds.test", "alice-pass")).ok().at("accessJwt");
    all_is_held(&world, &did, &session);
    is_free(&world, &bobs);
}
