//! What takes a code from a mail: confirming an address, changing it, a new password, and signing in with a second factor.

use super::held::{free_all, is_held, mark, tell_all};
use super::sessions::{account, app_password, go, is_down, is_revoked, number_of, refresh, sign_in};
use super::status::{UP, meanwhile, meanwhile_job, order};
use super::steps::{Act, Stop, change, fetched, put, ready, row, rows, somebodys, text, walk};
use crate::world::{Ask, Reply, World, now_ms};
use server::{Account, Failure, Mailed, Pauses};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const REQUEST_CONFIRMATION: &str = "com.atproto.server.requestEmailConfirmation";
const CONFIRM: &str = "com.atproto.server.confirmEmail";
const REQUEST_UPDATE: &str = "com.atproto.server.requestEmailUpdate";
const UPDATE: &str = "com.atproto.server.updateEmail";
const REQUEST_RESET: &str = "com.atproto.server.requestPasswordReset";
const RESET: &str = "com.atproto.server.resetPassword";
const SIGN_IN: &str = "com.atproto.server.createSession";
const SIGN_UP: &str = "com.atproto.server.createAccount";
const DELETE: &str = "com.atproto.server.deleteAccount";
const MINUTE: u64 = 60 * 1000;
const WRONG: &str = "AAAAA-AAAAA";
pub const TOO_SOON: &str = "A mail went to this address a moment ago. Wait two minutes before you ask for another";

/// The code in the last mail, which its subject and its text have. `what` it is for.
#[track_caller]
pub fn mailed(world: &World, what: &str) -> String {
    let net = world.net.lock().unwrap();
    let mail = net.mails.last().expect("no mail");
    let subject = text(mail, "subject");
    let code = subject.strip_prefix(&format!("Your pds.test {what} code is ")).unwrap_or_else(|| panic!("{subject}")).to_string();
    let is_letter = |byte: u8| byte.is_ascii_uppercase() || (b'2'..=b'7').contains(&byte);
    assert!(code.len() == 11 && code.bytes().enumerate().all(|(at, byte)| if at == 5 { byte == b'-' } else { is_letter(byte) }), "{code}");
    let written = text(mail, "text");
    assert!(written.matches(&code).count() == 1 && written.contains(".pds.test on pds.test") && written.contains("15 minutes"), "{written}");
    code
}

fn sent_to(world: &World) -> String {
    text(world.net.lock().unwrap().mails.last().expect("no mail"), "to")
}

pub fn mails(world: &World) -> usize {
    world.net.lock().unwrap().mails.len()
}

/// As if two minutes had passed since the last mails, for the memory of whom they went to.
pub fn rest(world: &World) {
    *world.server.pauses.lock().unwrap() = Pauses::new();
}

/// Makes a code as old as this, since the last mail with it. The first one is as much longer ago as that.
#[track_caller]
pub fn age(world: &World, number: u32, key: &str, ms: u64) {
    if ms >= 2 * MINUTE {
        rest(world);
    }
    let mut mailed = Mailed::read(&row(world, number, key.as_bytes()).expect("no code")).unwrap();
    let created = now_ms() - ms;
    if let Some(seed) = &mut mailed.seed {
        seed.first = seed.first + created - mailed.created;
    }
    mailed.created = created;
    put(world, number, vec![(key.as_bytes().to_vec(), Some(mailed.write()))]);
}

/// An account, its DID and its access token.
pub fn someone(world: &World, name: &str) -> (Reply, String, String) {
    let made = account(world, name);
    let (did, token) = (made.at("did"), made.at("accessJwt"));
    (made, did, token)
}

pub fn confirm(token: &str, email: &str, code: &str) -> Ask {
    Ask::post(CONFIRM, &format!(r#"{{"email":"{email}","token":"{code}"}}"#)).bearer(token)
}

/// `more` as `,"token":".."`.
pub fn update(token: &str, email: &str, more: &str) -> Ask {
    Ask::post(UPDATE, &format!(r#"{{"email":"{email}"{more}}}"#)).bearer(token)
}

pub fn token(code: &str) -> String {
    format!(r#","token":"{code}""#)
}

pub fn request_reset(email: &str) -> Ask {
    Ask::post(REQUEST_RESET, &format!(r#"{{"email":"{email}"}}"#))
}

pub fn reset(code: &str, password: &str) -> Ask {
    Ask::post(RESET, &format!(r#"{{"token":"{code}","password":"{password}"}}"#))
}

fn sign_in_with(password: &str, code: &str) -> Ask {
    Ask::post(SIGN_IN, &format!(r#"{{"identifier":"alice.pds.test","password":"{password}","authFactorToken":"{code}"}}"#))
}

#[track_caller]
fn is_wrong(reply: &Reply) {
    reply.is(400, "InvalidToken", "Token is invalid");
}

#[track_caller]
fn is_old(reply: &Reply) {
    reply.is(400, "ExpiredToken", "Token is expired");
}

#[track_caller]
fn wants_code(reply: &Reply) {
    reply.is(401, "AuthFactorTokenRequired", "A sign in code has been sent to your email address");
}

#[track_caller]
fn is_refused(reply: &Reply) {
    reply.is(401, "AuthenticationRequired", "Invalid identifier or password");
}

#[track_caller]
fn too_soon(reply: &Reply) {
    reply.is(429, "RateLimitExceeded", TOO_SOON);
}

/// What a session says about the address.
pub fn said(world: &World, token: &str) -> (String, bool, bool) {
    let session = go(world, &Ask::get("com.atproto.server.getSession", "").bearer(token)).ok();
    (session.at("email"), session.at("emailConfirmed") == "true", session.at("emailAuthFactor") == "true")
}

/// Alice's address is confirmed.
fn confirmed(world: &World) -> (Reply, String, String) {
    let alice = someone(world, "alice");
    change(world, &alice.1, |account| account.confirmed = Some(1));
    alice
}

/// And she has to give a code when she signs in.
fn careful(world: &World) -> (Reply, String, String) {
    let alice = confirmed(world);
    change(world, &alice.1, |account| account.wants_code = true);
    alice
}

// ---- Confirming

#[test]
fn an_address_that_its_owner_reads() {
    let world = World::new();
    let (made, did, session) = someone(&world, "alice");
    let number = number_of(&world, &made);
    let right = |code: &str| confirm(&session, "alice@example.com", code);
    // Nobody asked for one yet.
    is_wrong(&go(&world, &right(WRONG)));
    let asked = walk(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&session), |_, _| Act::Go);
    assert_eq!((asked.reply.status, asked.reply.body.len(), asked.names()), (200, 0, vec!["POST egress".to_string()]));
    assert_eq!(sent_to(&world), "alice@example.com");
    let code = mailed(&world, "email confirmation");
    is_wrong(&go(&world, &right(WRONG)));
    is_wrong(&go(&world, &right("")));
    is_wrong(&go(&world, &right(&code.replace('-', ""))));
    go(&world, &confirm(&session, "bob@example.com", &code)).is(400, "InvalidEmail", "invalid email");
    assert_eq!(said(&world, &session), ("alice@example.com".into(), false, false));
    age(&world, number, "m/confirm", 15 * MINUTE);
    is_old(&go(&world, &right(&code)));
    age(&world, number, "m/confirm", 14 * MINUTE + 30_000);
    // However it is written
    let done = go(&world, &confirm(&session, "Alice@Example.COM", &code.to_lowercase())).ok();
    assert_eq!(done.body.len(), 0);
    assert_eq!(said(&world, &session), ("alice@example.com".into(), true, false));
    assert!(rows(&world, number, "m/").is_empty());
    is_wrong(&go(&world, &right(&code)));

    // Again, for an account that is off
    change(&world, &did, |account| (account.deactivated, account.confirmed) = (Some(1), None));
    go(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&session)).ok();
    go(&world, &right(&mailed(&world, "email confirmation"))).ok();
    assert!(said(&world, &session).1);

    change(&world, &did, |account| account.email = None);
    go(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&session)).is(400, "InvalidRequest", "account does not have an email address");
    go(&world, &right(&code)).is(400, "InvalidEmail", "invalid email");
    // Before anybody looks at the body
    change(&world, &did, |account| account.takedown = Some("x".into()));
    for ask in [Ask::poke(REQUEST_CONFIRMATION), Ask::post(CONFIRM, "{}"), Ask::poke(REQUEST_UPDATE), Ask::post(UPDATE, "{}")] {
        is_down(&go(&world, &ask.bearer(&session)));
    }
}

// ---- Another address

#[test]
fn another_address() {
    let world = World::new();
    let (made, _, session) = someone(&world, "alice");
    let (_, _, bobs) = someone(&world, "bob");
    let number = number_of(&world, &made);
    let request = Ask::poke(REQUEST_UPDATE).bearer(&session);
    let owner = |email: &str| row(&world, 0, format!("e/{email}").as_bytes()).map(|row| u32::from_be_bytes(row[..4].try_into().unwrap()));

    // Nobody confirmed the first one, so nobody has to read what is sent there.
    let walked = walk(&world, &request, |_, _| panic!("a mail is sent"));
    assert_eq!(walked.reply.ok().at("tokenRequired"), "false");
    is_wrong(&go(&world, &update(&session, "alice2@example.com", &token(WRONG))));
    assert_eq!(go(&world, &update(&session, "Alice2@Example.com", "")).ok().body.len(), 0);
    // Without a code the one before stays with the account for a while (held.rs).
    assert_eq!((owner("alice@example.com"), owner("alice2@example.com")), (Some(number), Some(number)));
    assert_eq!(said(&world, &session), ("alice2@example.com".into(), false, false));
    go(&world, &sign_in("alice2@example.com", "alice-pass")).ok();

    go(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&session)).ok();
    go(&world, &confirm(&session, "alice2@example.com", &mailed(&world, "email confirmation"))).ok();
    assert_eq!(go(&world, &request).ok().at("tokenRequired"), "true");
    assert_eq!(sent_to(&world), "alice2@example.com");
    let code = mailed(&world, "email update");
    for more in ["", r#","token":"""#] {
        go(&world, &update(&session, "alice3@example.com", more)).is(400, "TokenRequired", "confirmation token required");
    }
    is_wrong(&go(&world, &update(&session, "alice3@example.com", &token(WRONG))));
    let taken = "This email address is already in use, please use a different email.";
    go(&world, &update(&session, "Bob@example.com", &token(&code))).is(400, "InvalidRequest", taken);
    for email in ["nope", "a@mailinator.com", ""] {
        // Before the code
        let refused = "This email address is not supported, please use a different email.";
        go(&world, &update(&session, email, &token(WRONG))).is(400, "InvalidRequest", refused);
    }
    age(&world, number, "m/update", 15 * MINUTE);
    is_old(&go(&world, &update(&session, "alice3@example.com", &token(&code))));
    age(&world, number, "m/update", 14 * MINUTE + 30_000);
    is_wrong(&go(&world, &update(&bobs, "alice3@example.com", &token(&code))));
    // Codes for other things that went to the old address are worth nothing after this.
    free_all(&world);
    go(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&session)).ok();
    go(&world, &request_reset("alice2@example.com")).ok();
    let new_password = mailed(&world, "password reset");
    assert_eq!((rows(&world, number, "m/").len(), rows(&world, 0, "r/").len()), (3, 1));
    go(&world, &update(&session, "alice3@example.com", &token(&code.to_lowercase()))).ok();
    assert_eq!((rows(&world, number, "m/").len(), rows(&world, 0, "r/").len()), (0, 0));
    assert_eq!((owner("alice2@example.com"), owner("alice3@example.com")), (None, Some(number)));
    assert_eq!(said(&world, &session), ("alice3@example.com".into(), false, false));
    is_wrong(&go(&world, &reset(&new_password, "mallory-pass")));
    go(&world, &sign_in("alice3@example.com", "alice-pass")).ok();
    is_refused(&go(&world, &sign_in("alice2@example.com", "alice-pass")));

    // The same address once more counts as a new one.
    change(&world, &made.at("did"), |account| account.confirmed = Some(1));
    go(&world, &request).ok();
    go(&world, &update(&session, "ALICE3@example.com", &token(&mailed(&world, "email update")))).ok();
    assert_eq!((owner("alice3@example.com"), said(&world, &session).1), (Some(number), false));
    // One without any gets one.
    tell_all(&world);
    change(&world, &made.at("did"), |account| account.email = None);
    go(&world, &request).is(400, "InvalidRequest", "account does not have an email address");
    go(&world, &update(&session, "alice4@example.com", "")).ok();
    assert_eq!(owner("alice4@example.com"), Some(number));
}

/// Nor does it confirm one: ten wrong codes would end the owner's, and five requests use up the owner's mails for an hour.
#[test]
fn an_app_password_changes_no_address() {
    let world = World::new();
    let (_, did, session) = someone(&world, "alice");
    app_password(&world, &did, "phone", "phone-pass", false);
    app_password(&world, &did, "chat", "chat-pass", true);
    go(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&session)).ok();
    let code = mailed(&world, "email confirmation");
    for password in ["phone-pass", "chat-pass"] {
        let phone = go(&world, &sign_in("alice.pds.test", password)).ok().at("accessJwt");
        for _ in 0..10 {
            go(&world, &confirm(&phone, "alice@example.com", WRONG)).is(400, "InvalidToken", "Bad token scope");
            go(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&phone)).is(400, "InvalidToken", "Bad token scope");
        }
        go(&world, &confirm(&phone, "alice@example.com", &code)).is(400, "InvalidToken", "Bad token scope");
        go(&world, &Ask::poke(REQUEST_UPDATE).bearer(&phone)).is(400, "InvalidToken", "Bad token scope");
        go(&world, &update(&phone, "mallory@example.com", "")).is(400, "InvalidToken", "Bad token scope");
    }
    assert_eq!((mails(&world), said(&world, &session)), (1, ("alice@example.com".into(), false, false)));
    go(&world, &confirm(&session, "alice@example.com", &code)).ok();
}

#[test]
fn an_address_that_somebody_else_takes_meanwhile() {
    let world = World::new();
    let (_, _, alices) = someone(&world, "alice");
    let (_, _, bobs) = someone(&world, "bob");
    let taken = "This email address is already in use, please use a different email.";
    // Two at once: the first one holds it from its look to its batch.
    let (server, mut bob) = (world.server.clone(), update(&bobs, "new@example.com", "").job());
    world.server.store.standin_meanwhile(Box::new(move || {
        let server::Step::Answer(response) = bob.run(&server, store::Reads::Wait) else { panic!("both get it") };
        crate::world::reply(response).is(400, "InvalidRequest", taken);
    }));
    go(&world, &update(&alices, "new@example.com", "")).ok();
    // And if somebody got it without a hold, the row counts.
    tell_all(&world);
    let (server, somebodys) = (world.server.clone(), somebodys(&world));
    world.server.store.standin_meanwhile(Box::new(move || {
        let meta = vec![(0, b"e/newer@example.com".to_vec(), Some(somebodys))];
        let batch = store::Batch { expect: vec![], accounts: vec![], commits: vec![], meta, deletions: vec![], events: vec![] };
        assert!(server.store.submit(batch).is_ok());
    }));
    go(&world, &update(&alices, "newer@example.com", "")).is(400, "InvalidRequest", taken);
    assert_eq!((said(&world, &alices).0, said(&world, &bobs).0), ("new@example.com".into(), "bob@example.com".into()));

    // A sign-up that is about to have it already told the PLC directory of its DID.
    let body = r#"{"handle":"carol.pds.test","email":"carol@example.com","password":"carol-pass"}"#;
    walk(&world, &Ask::post(SIGN_UP, body), |_, stop| {
        if matches!(stop, Stop::Fetch(_)) {
            go(&world, &update(&alices, "carol@example.com", "")).is(400, "InvalidRequest", taken);
        }
        Act::Go
    })
    .reply
    .ok();
    // And who is refused keeps nobody from it.
    go(&world, &update(&alices, "alice@example.com", "")).ok();
}

// ---- What a code is good for

/// Whoever has two mailboxes, or none, must not get further with a code than the mailbox that it was sent to.
#[test]
fn a_code_belongs_to_one_address() {
    let world = World::new();
    let (made, did, session) = someone(&world, "alice");
    let number = number_of(&world, &made);
    let is_confirmed = |world: &World| said(world, &session).1;
    // As if another request had changed the address without knowing of the code
    let move_to = |email: &str| change(&world, &did, |account| account.email = Some(email.into()));
    go(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&session)).ok();
    let code = mailed(&world, "email confirmation");
    move_to("president@example.com");
    is_wrong(&go(&world, &confirm(&session, "president@example.com", &code)));
    move_to("alice@example.com");
    go(&world, &request_reset("alice@example.com")).ok();
    let new_password = mailed(&world, "password reset");
    move_to("president@example.com");
    is_wrong(&go(&world, &reset(&new_password, "mallory-pass")));
    move_to("alice@example.com");
    assert_eq!(rows(&world, number, "m/").len(), 2);
    age(&world, number, "m/confirm", 2 * MINUTE);

    // The address changes after the mail went out, and before its code is written. One request sends one mail, so the new address gets none.
    let sent = mails(&world);
    let walked = walk(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&session), |number, _| {
        meanwhile(&world, &update(&session, &format!("victim{number}@example.com"), ""));
        Act::Go
    });
    too_soon(&walked.reply);
    assert_eq!((mails(&world), sent_to(&world)), (sent + 1, "alice@example.com".into()));
    is_wrong(&go(&world, &confirm(&session, "victim0@example.com", &mailed(&world, "email confirmation"))));
    // It would get one if the first took more than two minutes. That has another code, or whoever reads the first one could confirm an
    // address that isn't theirs.
    let mut codes = Vec::new();
    walk(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&session), |number, _| {
        if number == 0 {
            tell_all(&world);
            let (mut job, server) = (update(&session, "president@example.com", "").job(), world.server.clone());
            world.server.store.standin_meanwhile(Box::new(move || {
                assert!(matches!(job.run(&server, store::Reads::Wait), server::Step::Commit(..)));
                *server.pauses.lock().unwrap() = Pauses::new();
            }));
        } else {
            codes.push(mailed(&world, "email confirmation"));
        }
        Act::Go
    })
    .reply
    .ok();
    codes.push(mailed(&world, "email confirmation"));
    assert_eq!((sent_to(&world), codes.len()), ("president@example.com".into(), 2));
    assert_ne!(codes[0], codes[1]);
    is_wrong(&go(&world, &confirm(&session, "president@example.com", &codes[0])));
    assert!(!is_confirmed(&world));
    go(&world, &confirm(&session, "president@example.com", &codes[1])).ok();

    // A new password: after that change nobody has the address that it was asked for.
    let old = "president@example.com";
    free_all(&world);
    let walked = walk(&world, &request_reset(old), |_, _| {
        change(&world, &did, |account| account.confirmed = None);
        tell_all(&world);
        meanwhile(&world, &update(&session, "alice@example.com", ""));
        Act::Go
    });
    is_held(&world, &did, &walked.reply);
    is_wrong(&go(&world, &reset(&mailed(&world, "password reset"), "mallory-pass")));
    assert!(rows(&world, 0, "r/").is_empty() && rows(&world, number, "m/").is_empty());
}

/// It changes, or the account goes, right after a run has looked at the account and before that looks at the codes. One request sends one mail all the same.
#[test]
fn one_mail_though_the_address_changes_between_two_looks() {
    let mut changes = 0;
    for goes in [false, true] {
        for place in 1..8 {
            let world = World::new();
            let (made, did, session) = someone(&world, "alice");
            let number = number_of(&world, &made);
            go(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&session)).ok();
            let code = mailed(&world, "email confirmation");
            age(&world, number, "m/confirm", 3 * MINUTE);
            let change = if goes { Ask::post("com.atproto.admin.deleteAccount", &format!(r#"{{"did":"{did}"}}"#)).admin() } else { update(&session, "new@example.com", "") };
            let (server, is_done) = (world.server.clone(), Arc::new(Mutex::new(false)));
            let (mut change, done) = (Some(change.job()), is_done.clone());
            let walked = walk(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&session), |_, _| {
                // The mail is out, and this is the run after it.
                if let Some(mut change) = change.take() {
                    let (server, done) = (server.clone(), done.clone());
                    let hook = move || {
                        assert!(matches!(change.run(&server, store::Reads::Wait), server::Step::Commit(..)));
                        *done.lock().unwrap() = true;
                    };
                    world.server.store.standin_after_view_of(number, place, Box::new(hook));
                }
                Act::Go
            });
            world.server.store.standin_after_view(1, Box::new(|| ()));
            if *is_done.lock().unwrap() {
                changes += 1;
                assert_eq!((mails(&world), sent_to(&world), mailed(&world, "email confirmation")), (2, "alice@example.com".into(), code), "{goes} {place}: {}", walked.reply.text());
                assert!(walked.reply.status >= 400);
            }
        }
    }
    assert!(changes >= 4, "{changes}");
}

/// Its row comes after the change has looked for those that there are. Then the new address has no code, and whoever asks for one must not hear that it has.
#[test]
fn a_code_that_comes_while_the_address_changes() {
    for older in [0, 3 * MINUTE] {
        let world = World::new();
        let (made, _, session) = someone(&world, "alice");
        let mut late = Ask::poke(REQUEST_CONFIRMATION).bearer(&session).job();
        let server::Step::Fetch(question) = late.run(&world.server, store::Reads::Wait) else { panic!("no mail") };
        late.fetched(question, fetched(204, ""));
        let server = world.server.clone();
        world.server.store.standin_meanwhile(Box::new(move || {
            assert!(matches!(late.run(&server, store::Reads::Wait), server::Step::Commit(..)));
        }));
        go(&world, &update(&session, "new@example.com", "")).ok();
        let number = number_of(&world, &made);
        assert_eq!(rows(&world, number, "m/").len(), 1);
        age(&world, number, "m/confirm", older);

        let sent = mails(&world);
        go(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&session)).ok();
        assert_eq!((mails(&world), sent_to(&world)), (sent + 1, "new@example.com".into()));
        // And it is good for as long as any.
        age(&world, number, "m/confirm", 14 * MINUTE);
        go(&world, &confirm(&session, "new@example.com", &mailed(&world, "email confirmation"))).ok();
    }
}

/// The session ends while a mail is on its way, so that one is written down nowhere. The next request comes too soon after it for another. If the mail had the code from before, all is
/// well. If it had a new one, that is good for nothing, so nobody may hear that a mail with a good one was sent.
#[test]
fn a_mail_that_nobody_wrote_down_leaves_the_code_before() {
    for older in [3 * MINUTE, 13 * MINUTE] {
        let world = World::new();
        let (made, did, session) = someone(&world, "alice");
        let number = number_of(&world, &made);
        go(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&session)).ok();
        let code = mailed(&world, "email confirmation");
        if older > 3 * MINUTE {
            // Its hour is nearly over, though a mail went out 13 minutes ago.
            let key = b"m/confirm".to_vec();
            let mut row = server::Mailed::read(&row(&world, number, &key).unwrap()).unwrap();
            row.seed.as_mut().unwrap().first -= 44 * MINUTE;
            put(&world, number, vec![(key, Some(row.write()))]);
        }
        age(&world, number, "m/confirm", older);
        let walked = walk(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&session), |_, _| {
            go(&world, &order(&did, UP)).ok();
            Act::Go
        });
        is_revoked(&walked.reply);
        let sent = mails(&world);
        assert_eq!(sent, 2);
        let newest = mailed(&world, "email confirmation");
        assert_eq!(newest == code, older == 3 * MINUTE);
        let session = go(&world, &sign_in("alice.pds.test", "alice-pass")).ok().at("accessJwt");
        let again = go(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&session));
        assert_eq!(mails(&world), sent);
        if newest == code {
            again.ok();
        } else {
            too_soon(&again);
            go(&world, &confirm(&session, "alice@example.com", &newest)).is(400, "InvalidToken", "Token is invalid");
        }
        go(&world, &confirm(&session, "alice@example.com", &code)).ok();
    }
}

/// And while that mail is still going out, whoever asks at the new address gets one all the same.
#[test]
fn a_mail_on_its_way_to_the_address_before_keeps_none_from_the_new_one() {
    let world = World::new();
    let (_, _, session) = someone(&world, "alice");
    let ask = Ask::poke(REQUEST_CONFIRMATION).bearer(&session);
    let mut code = String::new();
    let walked = walk(&world, &ask, |number, _| {
        assert_eq!(number, 0);
        go(&world, &update(&session, "new@example.com", "")).ok();
        go(&world, &ask).ok();
        assert_eq!((mails(&world), sent_to(&world)), (1, "new@example.com".into()));
        code = mailed(&world, "email confirmation");
        Act::Go
    });
    // The first one finds that the address has its code, and one request sends one mail.
    walked.reply.ok();
    assert_eq!((mails(&world), sent_to(&world)), (2, "alice@example.com".into()));
    go(&world, &confirm(&session, "new@example.com", &code)).ok();
}

#[test]
fn a_code_is_for_one_thing() {
    let world = World::new();
    let (_, did, session) = careful(&world);
    let post = |method: &str| go(&world, &Ask::poke(method).bearer(&session)).ok();
    let delete = |code: &str| go(&world, &Ask::post(DELETE, &format!(r#"{{"did":"{did}","password":"alice-pass","token":"{code}"}}"#)));
    post(REQUEST_CONFIRMATION);
    let mut codes = vec![mailed(&world, "email confirmation")];
    post(REQUEST_UPDATE);
    codes.push(mailed(&world, "email update"));
    go(&world, &request_reset("alice@example.com")).ok();
    codes.push(mailed(&world, "password reset"));
    wants_code(&go(&world, &sign_in("alice.pds.test", "alice-pass")));
    codes.push(mailed(&world, "sign-in"));
    post("com.atproto.server.requestAccountDelete");
    codes.push(mailed(&world, "account deletion"));
    let uses: [&dyn Fn(&str) -> Reply; 5] = [
        &|code: &str| go(&world, &confirm(&session, "alice@example.com", code)),
        &|code: &str| go(&world, &update(&session, "alice@example.com", &format!(r#","emailAuthFactor":false{}"#, token(code)))),
        &|code: &str| go(&world, &reset(code, "alice-pass")),
        &|code: &str| go(&world, &sign_in_with("alice-pass", code)),
        &delete,
    ];
    for (at, code) in codes.iter().enumerate() {
        for (other, attempt) in uses.iter().enumerate() {
            if at != other {
                is_wrong(&attempt(code));
            }
        }
    }
    // Each of them was right. After a new password a session from before confirms and changes nothing.
    for at in [0, 1, 2, 3, 4] {
        uses[at](&codes[at]).ok();
    }
}

/// Whoever gets hold of a copy of the data can't use the codes in it.
#[test]
fn no_code_is_among_the_rows() {
    let world = World::new();
    let (made, _, session) = careful(&world);
    go(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&session)).ok();
    let mut codes = vec![mailed(&world, "email confirmation")];
    go(&world, &request_reset("alice@example.com")).ok();
    codes.push(mailed(&world, "password reset"));
    wants_code(&go(&world, &sign_in("alice.pds.test", "alice-pass")));
    codes.push(mailed(&world, "sign-in"));
    let mut kept = Vec::new();
    for owner in [0, number_of(&world, &made)] {
        for (key, value) in rows(&world, owner, "") {
            kept.push(format!("{key} {}", String::from_utf8_lossy(&value)).to_uppercase());
        }
    }
    assert!(kept.iter().any(|row| row.starts_with("R/")) && kept.iter().any(|row| row.starts_with("M/RESET/")));
    let hex = |bytes: [u8; 32]| bytes.iter().map(|byte| format!("{byte:02X}")).collect::<String>();
    for code in codes {
        // Nor what everybody can work out: there are only 2^50 codes to try.
        for shape in [code.clone(), code.replace('-', ""), hex(hash::sha256(code.as_bytes()))] {
            assert!(!kept.iter().any(|row| row.contains(&shape)), "{shape}");
        }
    }
}

/// The rows have what the codes are made from. With a copy of them somebody could start a server of their own and have it mail the codes to themselves, if the
/// secret weren't in them too.
#[test]
fn a_copy_of_the_rows_makes_no_code() {
    let world = World::new();
    let (made, did, session) = confirmed(&world);
    go(&world, &Ask::poke(REQUEST_UPDATE).bearer(&session)).ok();
    let code = mailed(&world, "email update");
    let kept = row(&world, number_of(&world, &made), b"m/update").unwrap();
    change(&world, &did, |account| account.confirmed = None);
    go(&world, &update(&session, "mallory@elsewhere.example", "")).ok();
    let change_kept = mark(&world, &did);
    let warned = super::warnings::sweep_for_code(&world);

    for is_ours in [true, false] {
        let copy = World::with(|config| {
            if !is_ours {
                config.session_secret = "another".into();
            }
        });
        let (made, did, session) = confirmed(&copy);
        put(&copy, number_of(&copy, &made), vec![(b"m/update".to_vec(), Some(kept.clone()))]);
        age(&copy, number_of(&copy, &made), "m/update", 3 * MINUTE);
        go(&copy, &Ask::poke(REQUEST_UPDATE).bearer(&session)).ok();
        assert_eq!(mailed(&copy, "email update") == code, is_ours);

        change(&copy, &did, |account| (account.confirmed, account.email, account.readdressed) = (None, Some("mallory@elsewhere.example".into()), change_kept.clone()));
        let back = go(&copy, &update(&session, "alice@example.com", &token(&warned)));
        assert_eq!(back.status, if is_ours { 200 } else { 400 }, "{}", back.text());
    }
}

// ---- Guessing

#[test]
fn ten_wrong_codes_end_one() {
    let world = World::new();
    let (made, _, session) = someone(&world, "alice");
    let number = number_of(&world, &made);
    let request = || {
        go(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&session)).ok();
        mailed(&world, "email confirmation")
    };
    let attempt = |code: &str| go(&world, &confirm(&session, "alice@example.com", code));
    // Where there is no code nothing is counted.
    for _ in 0..20 {
        is_wrong(&attempt(WRONG));
    }
    let first = request();
    for _ in 0..10 {
        is_wrong(&attempt(WRONG));
    }
    is_old(&attempt(WRONG));
    is_old(&attempt(&first));
    // Nobody is told that a good one is in their mailbox, but there is a pause before the next.
    let sent = mails(&world);
    too_soon(&go(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&session)));
    assert_eq!(mails(&world), sent);
    rest(&world);
    // The next one is as good as the first was, and nine wrong ones don't end it.
    let second = request();
    for _ in 0..9 {
        is_wrong(&attempt(WRONG));
    }
    attempt(&second).ok();
    assert!(rows(&world, number, "m/").is_empty());

    // Many at once don't get more answers than one after the other.
    let third = request();
    let (wrong, old) = (AtomicUsize::new(0), AtomicUsize::new(0));
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                for _ in 0..50 {
                    let reply = attempt(WRONG);
                    let count = if reply.at("error") == "InvalidToken" { &wrong } else { &old };
                    count.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
    });
    assert_eq!((wrong.into_inner(), old.into_inner()), (10, 390));
    is_old(&attempt(&third));
}

/// Without a session or the right password nobody gets at another's code, or they could keep somebody from signing in.
#[test]
fn a_stranger_uses_up_no_code() {
    let world = World::new();
    let (_, did, session) = careful(&world);
    app_password(&world, &did, "phone", "phone-pass", true);
    wants_code(&go(&world, &sign_in("alice.pds.test", "alice-pass")));
    let sign_in_code = mailed(&world, "sign-in");
    go(&world, &Ask::poke("com.atproto.server.requestAccountDelete").bearer(&session)).ok();
    let deletion = mailed(&world, "account deletion");
    go(&world, &request_reset("alice@example.com")).ok();
    let new_password = mailed(&world, "password reset");
    let sent = mails(&world);
    let delete = |password: &str, code: &str| {
        go(&world, &Ask::post(DELETE, &format!(r#"{{"did":"{did}","password":"{password}","token":"{code}"}}"#)))
    };
    for _ in 0..50 {
        is_refused(&go(&world, &sign_in_with("wrong", WRONG)));
        is_refused(&go(&world, &sign_in("alice.pds.test", "wrong")));
        delete("wrong", WRONG).is(401, "AuthenticationRequired", "Invalid did or password");
        is_wrong(&go(&world, &reset(WRONG, "mallory-pass")));
        go(&world, &request_reset("alice@example.com")).ok();
    }
    assert_eq!(mails(&world), sent);
    go(&world, &sign_in_with("alice-pass", &sign_in_code)).ok();
    go(&world, &reset(&new_password, "alice-pass")).ok();
    delete("alice-pass", &deletion).ok();
}

/// Somebody with a stolen session asks for the owner's codes too, as often as they may, or knows the password and keeps signing in. Each mail has the code
/// that is out already, so the one that the owner is about to type stays good.
#[test]
fn the_next_mail_has_the_same_code() {
    let turn_off = r#","emailAuthFactor":false"#;
    for (what, purpose) in [("email confirmation", "confirm"), ("email update", "update"), ("PLC update", "plc"), ("account deletion", "delete"), ("sign-in", "factor")] {
        let world = World::new();
        let (made, did, session) = careful(&world);
        let number = number_of(&world, &made);
        let ask = |times: usize| match purpose {
            "confirm" => Ask::poke(REQUEST_CONFIRMATION).bearer(&session),
            // By either way that there is
            "update" if times % 2 == 0 => Ask::poke(REQUEST_UPDATE).bearer(&session),
            "update" => update(&session, "alice@example.com", turn_off),
            "plc" => Ask::poke("com.atproto.identity.requestPlcOperationSignature").bearer(&session),
            "delete" => Ask::poke("com.atproto.server.requestAccountDelete").bearer(&session),
            _ => sign_in("alice.pds.test", "alice-pass"),
        };
        let use_it = |code: &str| match purpose {
            "confirm" => confirm(&session, "alice@example.com", code),
            "update" => update(&session, "alice@example.com", &format!("{turn_off}{}", token(code))),
            "plc" => super::directory::sign(&session, code, ""),
            "delete" => Ask::post(DELETE, &format!(r#"{{"did":"{did}","password":"alice-pass","token":"{code}"}}"#)),
            _ => sign_in_with("alice-pass", code),
        };
        let mut sent = 0;
        let mut next = |times: usize| {
            go(&world, &ask(times));
            sent += 1;
            assert_eq!(mails(&world), sent, "{what} {times}");
            mailed(&world, what)
        };
        let key = format!("m/{purpose}");
        let oldest = next(0);
        // Its 15 minutes begin anew with each, but nothing lives for more than an hour. So after 45 minutes the next mail has another.
        for (times, passed) in [14 * MINUTE, 14 * MINUTE, 14 * MINUTE, 2 * MINUTE + 50_000].into_iter().enumerate() {
            age(&world, number, &key, passed);
            assert_eq!(next(times + 1), oldest, "{what}");
        }
        age(&world, number, &key, 2 * MINUTE);
        let first = next(5);
        assert_ne!(first, oldest);
        is_wrong(&go(&world, &use_it(&oldest)));
        // That was the first wrong guess at this one. Another mail doesn't make them forgotten, and the tenth is the last.
        for times in 6..10 {
            is_wrong(&go(&world, &use_it(WRONG)));
            is_wrong(&go(&world, &use_it(WRONG)));
            age(&world, number, &key, 3 * MINUTE);
            assert_eq!(next(times), first, "{what}");
        }
        is_wrong(&go(&world, &use_it(WRONG)));
        is_old(&go(&world, &use_it(WRONG)));
        is_old(&go(&world, &use_it(&first)));
        // They count for as long as it can live.
        let count_lasts = || {
            let digest = Mailed::read(&row(&world, number, key.as_bytes()).unwrap()).unwrap().digest;
            assert!(!world.server.limits.may_learn(&digest, true, MINUTE, now_ms() + 59 * MINUTE), "{what}");
        };
        count_lasts();
        rest(&world);
        let second = next(10);
        assert_ne!(second, first);
        // Also if the next mail, which looks at them, comes before the first of them.
        age(&world, number, &key, 3 * MINUTE);
        assert_eq!(next(11), second, "{what}");
        is_wrong(&go(&world, &use_it(&first)));
        for _ in 0..9 {
            is_wrong(&go(&world, &use_it(WRONG)));
        }
        count_lasts();
        rest(&world);
        // Another address has its own, whatever the row says.
        change(&world, &did, |account| account.email = Some("alice2@example.com".into()));
        age(&world, number, &key, 2 * MINUTE);
        let third = next(0);
        assert!(third != second && third != first, "{what}");
        change(&world, &did, |account| account.email = Some("alice@example.com".into()));
        is_wrong(&go(&world, &use_it(&third)));
    }
}

/// The owner uses the code while the next mail with it is on its way, or right before the batch that keeps it once more. It works once, so that mail is worth
/// nothing, and another one follows. Using these two changes nothing else of the account.
#[test]
fn a_code_that_is_used_while_it_is_mailed_again() {
    for (what, purpose, is_late) in [("PLC update", "plc", false), ("PLC update", "plc", true), ("sign-in", "factor", false), ("sign-in", "factor", true)] {
        let world = World::new();
        let (made, _, session) = careful(&world);
        let number = number_of(&world, &made);
        let ask = match purpose {
            "plc" => Ask::poke("com.atproto.identity.requestPlcOperationSignature").bearer(&session),
            _ => sign_in("alice.pds.test", "alice-pass"),
        };
        let use_it = |code: &str| match purpose {
            "plc" => super::directory::sign(&session, code, ""),
            _ => sign_in_with("alice-pass", code),
        };
        go(&world, &ask);
        let code = mailed(&world, what);
        age(&world, number, &format!("m/{purpose}"), 2 * MINUTE);
        let mut count = 0;
        walk(&world, &ask, |_, stop| {
            if matches!(stop, Stop::Fetch(_)) {
                count += 1;
                if count == 1 && is_late {
                    // It has the directory's answer, or the password's hash.
                    meanwhile_job(&world, ready(&world, &use_it(&code), 1), 0);
                } else if count == 1 {
                    go(&world, &use_it(&code)).ok();
                }
            }
            Act::Go
        });
        assert_eq!((count, mails(&world)), (2, 3), "{what}");
        let next = mailed(&world, what);
        assert_ne!(next, code);
        is_wrong(&go(&world, &use_it(&code)));
        go(&world, &use_it(&next)).ok();
    }
}

/// The owner takes another address right before the batch that keeps the code for a sign-in. That code went to the old one, and the account wants none any more. So nobody is asked for one that is
/// good for nothing, and there is no row that says that a mail went out a moment ago.
#[test]
fn a_sign_in_while_the_address_changes() {
    let world = World::new();
    let (made, _, session) = careful(&world);
    go(&world, &Ask::poke(REQUEST_UPDATE).bearer(&session)).ok();
    let change = update(&session, "new@example.com", &token(&mailed(&world, "email update")));
    let walked = walk(&world, &sign_in("alice.pds.test", "alice-pass"), |number, _| {
        if number == 0 {
            meanwhile(&world, &change);
        }
        Act::Go
    });
    assert_eq!(walked.reply.ok().at("email"), "new@example.com");
    assert_eq!((mails(&world), sent_to(&world)), (2, "alice@example.com".into()));
    assert!(rows(&world, number_of(&world, &made), "m/").is_empty());
}

/// Of many that have the same code only one gets through.
#[test]
fn one_code_is_used_once() {
    for kind in 0..3 {
        for _ in 0..20 {
            let world = World::new();
            let (_, _, session) = careful(&world);
            let ask: Box<dyn Fn(usize) -> Ask + Sync> = match kind {
                0 => {
                    go(&world, &request_reset("alice@example.com")).ok();
                    let code = mailed(&world, "password reset");
                    Box::new(move |number| reset(&code, &format!("pass-{number}")))
                }
                1 => {
                    wants_code(&go(&world, &sign_in("alice.pds.test", "alice-pass")));
                    let code = mailed(&world, "sign-in");
                    Box::new(move |_| sign_in_with("alice-pass", &code))
                }
                _ => {
                    go(&world, &Ask::poke(REQUEST_UPDATE).bearer(&session)).ok();
                    let code = mailed(&world, "email update");
                    Box::new(move |number| update(&session, &format!("alice{number}@example.com"), &token(&code)))
                }
            };
            let (start, world, ask) = (std::sync::Barrier::new(4), &world, &ask);
            let replies: Vec<(usize, Reply)> = std::thread::scope(|scope| {
                let threads: Vec<_> = (0..4)
                    .map(|number| {
                        let start = &start;
                        scope.spawn(move || {
                            start.wait();
                            (number, go(world, &ask(number)))
                        })
                    })
                    .collect();
                threads.into_iter().map(|thread| thread.join().unwrap()).collect()
            });
            let winners: Vec<usize> = replies.iter().filter(|(_, reply)| reply.status == 200).map(|(number, _)| *number).collect();
            assert_eq!(winners.len(), 1, "{kind}");
            for (_, reply) in replies.iter().filter(|(_, reply)| reply.status != 200) {
                // Once the address is another one the account needs no code, and the one that was given is wrong.
                is_wrong(reply);
            }
            if kind == 0 {
                go(world, &sign_in_with(&format!("pass-{}", winners[0]), "")).is(401, "AuthFactorTokenRequired", "A sign in code has been sent to your email address");
            }
        }
    }
}

// ---- A new password

#[test]
fn a_new_password() {
    let world = World::new();
    let (made, did, session) = someone(&world, "alice");
    let number = number_of(&world, &made);
    app_password(&world, &did, "phone", "phone-pass", false);
    let phone = go(&world, &sign_in("alice.pds.test", "phone-pass")).ok();
    go(&world, &request_reset("nobody@example.com")).is(400, "InvalidRequest", "account does not have an email address");
    go(&world, &request_reset("")).is(400, "InvalidRequest", "account does not have an email address");
    assert_eq!(go(&world, &request_reset("Alice@Example.com")).ok().body.len(), 0);
    assert_eq!(sent_to(&world), "alice@example.com");
    let code = mailed(&world, "password reset");
    let too_long = "\u{1f600}".repeat(128) + "x";
    // One that is too long comes before the code, and one that is none after it. Nothing is hashed for a wrong code.
    go(&world, &reset(WRONG, &too_long)).is(400, "InvalidRequest", "Invalid password length.");
    is_wrong(&go(&world, &reset(WRONG, "")));
    go(&world, &reset(&code, "")).is(400, "InvalidRequest", "Invalid password length.");
    for wrong in [WRONG, "", &code[..10], &"A".repeat(5000)] {
        is_wrong(&walk(&world, &reset(wrong, "new-pass"), |_, _| panic!("a password is hashed")).reply);
    }
    let key = rows(&world, number, "m/reset/")[0].0.clone();
    age(&world, number, &key, 15 * MINUTE);
    is_old(&walk(&world, &reset(&code, "new-pass"), |_, _| panic!("a password is hashed")).reply);
    age(&world, number, &key, 14 * MINUTE + 30_000);
    let done = go(&world, &reset(&code.to_lowercase(), &too_long[..too_long.len() - 1])).ok();
    assert_eq!(done.body.len(), 0);
    is_refused(&go(&world, &sign_in("alice.pds.test", "alice-pass")));
    go(&world, &sign_in("alice.pds.test", &too_long[..too_long.len() - 1])).ok();
    is_wrong(&go(&world, &reset(&code, "newer-pass")));
    assert!(rows(&world, 0, "r/").is_empty() && rows(&world, number, "m/").is_empty());

    // All sessions from before end with their access tokens, an app password's too, and it goes itself.
    is_revoked(&go(&world, &refresh(&made.at("refreshJwt"))));
    is_revoked(&go(&world, &refresh(&phone.at("refreshJwt"))));
    for token in [&session, &phone.at("accessJwt")] {
        is_revoked(&go(&world, &Ask::get("com.atproto.server.getSession", "").bearer(token)));
    }
    is_refused(&go(&world, &sign_in("alice.pds.test", "phone-pass")));

    // Also for an account that is off, and one that is taken down stays so.
    change(&world, &did, |account| (account.deactivated, account.takedown) = (Some(1), Some("x".into())));
    go(&world, &request_reset("alice@example.com")).ok();
    go(&world, &reset(&mailed(&world, "password reset"), "alice-pass")).ok();
    is_down(&go(&world, &sign_in("alice.pds.test", "alice-pass")));
}

/// Anybody can ask for a new password of anybody. That must not fill a mailbox, nor take away the code that its owner is typing.
#[test]
fn somebody_keeps_asking_for_another_password() {
    let world = World::new();
    let (made, _, _) = someone(&world, "alice");
    let number = number_of(&world, &made);
    let ask = request_reset("alice@example.com");
    let ages = |world: &World| rows(world, number, "m/reset/").into_iter().map(|row| row.0).collect::<Vec<String>>();
    go(&world, &ask).ok();
    let first = mailed(&world, "password reset");
    let one = ages(&world);
    // For two minutes nothing happens.
    for old in [0, 2 * MINUTE - 5000] {
        age(&world, number, &one[0], old);
        assert_eq!(walk(&world, &ask, |_, _| panic!("a mail is sent")).reply.ok().body.len(), 0);
    }
    age(&world, number, &one[0], 2 * MINUTE);
    go(&world, &ask).ok();
    let second = mailed(&world, "password reset");
    assert!(first != second && ages(&world).len() == 2 && rows(&world, 0, "r/").len() == 2);
    // The newest one counts, whatever the order of the keys is.
    go(&world, &ask).ok();
    assert_eq!(mails(&world), 2);
    // Both are good, and once one was used neither is.
    go(&world, &reset(&first, "new-pass")).ok();
    is_wrong(&go(&world, &reset(&second, "mallory-pass")));
    assert!(ages(&world).is_empty() && rows(&world, 0, "r/").is_empty());

    // What ran out goes with the next mail.
    for _ in 0..3 {
        go(&world, &ask).ok();
        for key in ages(&world) {
            age(&world, number, &key, 15 * MINUTE);
        }
    }
    go(&world, &ask).ok();
    assert_eq!((ages(&world).len(), rows(&world, 0, "r/").len(), mails(&world)), (1, 1, 6));

    // While the mail server takes its time others ask too.
    for key in ages(&world) {
        age(&world, number, &key, 3 * MINUTE);
    }
    walk(&world, &ask, |_, _| {
        for _ in 0..5 {
            walk(&world, &ask, |_, _| panic!("a second mail is sent")).reply.ok();
        }
        Act::Go
    })
    .reply
    .ok();
    assert_eq!(mails(&world), 7);
    assert_eq!(world.server.holds.count(), 0);
}

/// Each mail for a new password has a code of its own, for 15 minutes. So no other mail makes one last longer, as it does for the codes that take a session, and none lives for an hour.
#[test]
fn no_mail_makes_a_code_for_a_new_password_last_longer() {
    let world = World::new();
    let (made, _, _) = someone(&world, "alice");
    let number = number_of(&world, &made);
    let codes = || rows(&world, number, "m/reset/").into_iter().map(|row| row.0).collect::<Vec<String>>();
    // Of each: its row, its code, and when it was mailed. Somebody asks every three minutes, for an hour and a half.
    let mut sent: Vec<(String, String, u64)> = Vec::new();
    for now in (0..90).step_by(3) {
        for (key, _, at) in &sent {
            if codes().contains(key) {
                age(&world, number, key, (now - at) * MINUTE);
            }
        }
        rest(&world);
        go(&world, &request_reset("alice@example.com")).ok();
        let key = codes().into_iter().find(|key| sent.iter().all(|one| one.0 != *key)).expect("the mail has a code from before");
        let code = mailed(&world, "password reset");
        assert!(sent.iter().all(|one| one.1 != code));
        sent.push((key, code, now));
        // What ran out went with this mail.
        assert_eq!(codes().len(), sent.iter().filter(|one| now - one.2 < 15).count());
    }
    for (_, code, at) in &sent[..sent.len() - 1] {
        let is_good = 87 - at < 15;
        // Without a new password the answer says as much.
        let reply = go(&world, &reset(code, ""));
        reply.is(400, if is_good { "InvalidRequest" } else { "InvalidToken" }, if is_good { "Invalid password length." } else { "Token is invalid" });
    }
    // One that ran out and wasn't replaced says so, and the last mail helps none before it.
    let (oldest, last) = (&sent[sent.len() - 5], &sent[sent.len() - 1]);
    age(&world, number, &oldest.0, 15 * MINUTE);
    is_old(&go(&world, &reset(&oldest.1, "new-pass")));
    go(&world, &reset(&last.1, "new-pass")).ok();
    assert!(codes().is_empty());
}

/// A wrong code for a new password is at nobody's code in particular, so there is no count by the code that a mail could make forgotten. What counts is the client, and the next mail
/// doesn't give it more. The others go on.
#[test]
fn wrong_codes_for_a_new_password_are_the_clients() {
    let world = World::with(|config| config.has_rate_limits = true);
    someone(&world, "alice");
    let from = |client: &str, mut ask: Ask| {
        ask.ip = client.into();
        go(&world, &ask)
    };
    let request = || {
        rest(&world);
        from("192.0.2.1", request_reset("alice@example.com")).ok();
        mailed(&world, "password reset")
    };
    let mut codes = vec![request()];
    for count in 0..50 {
        if count % 20 == 10 {
            for key in rows(&world, 1, "m/reset/") {
                age(&world, 1, &key.0, 3 * MINUTE);
            }
            codes.push(request());
        }
        is_wrong(&from("192.0.2.66", reset(WRONG, "mallory-pass")));
    }
    codes.push(request());
    for code in codes.iter().map(String::as_str).chain([WRONG]) {
        from("192.0.2.66", reset(code, "mallory-pass")).is(429, "RateLimitExceeded", "Rate Limit Exceeded");
    }
    from("192.0.2.1", reset(&codes[0], "new-pass")).ok();
}

/// Whoever has an account can give it any address. So this server's mails can go to people who never heard of it.
#[test]
fn nobody_gets_many_mails() {
    let world = World::new();
    let sent_to = |world: &World, to: &str| world.net.lock().unwrap().mails.iter().filter(|mail| text(mail, "to") == to).count();
    let victim = "victim@elsewhere.example";
    let set = |session: &str, email: &str| {
        assert_eq!(go(&world, &update(session, email, "")).status, 200);
        free_all(&world);
    };
    let accounts: Vec<(Reply, String, String)> = ["alice", "bob", "carol"].iter().map(|name| someone(&world, name)).collect();
    let session = &accounts[0].2;
    set(session, victim);
    go(&world, &request_reset(victim)).ok();
    // The account's codes go when the address is set again, and also if it had another one in between.
    for round in 0..45 {
        if round % 2 == 0 {
            set(session, "alice@example.com");
        }
        set(session, victim);
        let mut ask = request_reset(victim);
        ask.ip = format!("2001:db8:{round:x}::1");
        too_soon(&go(&world, &ask));
    }
    assert_eq!(sent_to(&world, victim), 1);

    // It is passed on from one account to the next, and each asks for all that is mailed to somebody with a session. One mail for each thing.
    set(session, "alice@example.com");
    // (For 72 hours after such a change there is less than that, see warnings.rs.)
    let things = [REQUEST_CONFIRMATION, "com.atproto.server.requestAccountDelete", "com.atproto.identity.requestPlcOperationSignature"];
    for round in 0..9 {
        let session = &accounts[round % 3].2;
        set(session, victim);
        for method in things {
            let reply = go(&world, &Ask::poke(method).bearer(session));
            if round == 0 { assert_eq!(reply.status, 200) } else { too_soon(&reply) }
        }
        too_soon(&go(&world, &request_reset(victim)));
        set(session, &format!("a{round}@example.com"));
    }
    assert_eq!(sent_to(&world, victim), 1 + things.len());

    // One account can't go through a list of addresses either.
    let sent = mails(&world);
    for round in 0..20 {
        let email = format!("victim{round}@elsewhere.example");
        set(&accounts[1].2, &email);
        assert_eq!(go(&world, &request_reset(&email)).status, if round == 0 { 200 } else { 429 });
    }
    assert_eq!(mails(&world), sent + 1);
    // Whoever has another account isn't held up by that, and after two minutes nobody is.
    go(&world, &request_reset("a8@example.com")).ok();
    rest(&world);
    go(&world, &request_reset("victim19@elsewhere.example")).ok();
    assert_eq!(mails(&world), sent + 3);
}

/// The mail server has the mail, but says so when nobody waits for it any more.
#[test]
fn an_answer_of_the_mail_server_that_is_late() {
    let world = World::new();
    let (made, _, _) = someone(&world, "alice");
    let ask = request_reset("alice@example.com");
    let mut count = 0;
    let mut request = || {
        walk(&world, &ask, |_, stop| {
            if matches!(stop, Stop::Fetch(_)) {
                count += 1;
                return Act::Answer(Err(Failure::Other));
            }
            Act::Go
        })
        .reply
    };
    request().is(500, "InternalServerError", "Internal Server Error");
    for _ in 0..45 {
        too_soon(&request());
    }
    assert_eq!(count, 1);
    assert!(rows(&world, number_of(&world, &made), "m/").is_empty());
    rest(&world);
    go(&world, &ask).ok();
    go(&world, &reset(&mailed(&world, "password reset"), "new-pass")).ok();
}

/// A code that was used was wanted. Whoever signs in on two devices one after the other mustn't wait, nor does a stranger who asks for a
/// new password hold that up.
#[test]
fn a_used_code_makes_room_for_the_next() {
    let world = World::new();
    let (_, _, session) = careful(&world);
    for count in 0..4 {
        go(&world, &request_reset("alice@example.com")).ok();
        wants_code(&go(&world, &sign_in("alice.pds.test", "alice-pass")));
        assert_eq!(mails(&world), 2 + count);
        go(&world, &sign_in_with("alice-pass", &mailed(&world, "sign-in"))).ok();
    }
    let sent = mails(&world);
    for count in 0..3 {
        go(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&session)).ok();
        go(&world, &confirm(&session, "alice@example.com", &mailed(&world, "email confirmation"))).ok();
        assert_eq!(mails(&world), sent + 1 + count);
    }
}

/// One that ran out doesn't. The next one may have gone out, though nobody heard whether it did.
#[test]
fn an_old_code_makes_no_room_for_the_next() {
    let world = World::new();
    let (made, _, session) = someone(&world, "alice");
    let ask = Ask::poke(REQUEST_CONFIRMATION).bearer(&session);
    go(&world, &ask).ok();
    let code = mailed(&world, "email confirmation");
    age(&world, number_of(&world, &made), "m/confirm", 15 * MINUTE);
    walk(&world, &ask, |_, _| Act::Answer(Err(Failure::Other))).reply.is(500, "InternalServerError", "Internal Server Error");
    is_old(&go(&world, &confirm(&session, "alice@example.com", &code)));
    too_soon(&go(&world, &ask));
}

/// Somebody has a stolen access token, which lasts longer than the password that it came from.
#[test]
fn a_reset_puts_a_thief_out() {
    let world = World::new();
    let (made, did, stolen) = someone(&world, "alice");
    let since = |world: &World| Account::read(&row(world, number_of(world, &made), b"a/").unwrap()).unwrap().confirmed;
    let address = "mallory@elsewhere.example";
    go(&world, &request_reset("alice@example.com")).ok();
    assert_eq!(said(&world, &stolen), ("alice@example.com".into(), false, false));
    go(&world, &reset(&mailed(&world, "password reset"), "owners-pass")).ok();
    // The code came to that address, so its owner reads what is sent there.
    let then = since(&world).expect("not confirmed");
    assert!(now_ms() - then < 10_000);

    let sent = mails(&world);
    for ask in [update(&stolen, address, ""), update(&stolen, address, &token(WRONG)), Ask::poke(REQUEST_UPDATE).bearer(&stolen)] {
        is_revoked(&go(&world, &ask));
    }
    assert_eq!(mails(&world), sent);
    go(&world, &request_reset(address)).is(400, "InvalidRequest", "account does not have an email address");
    // Nobody changes it without a code, with a new session either.
    let session = go(&world, &sign_in("alice.pds.test", "owners-pass")).ok().at("accessJwt");
    assert_eq!(said(&world, &session), ("alice@example.com".into(), true, false));
    go(&world, &update(&session, address, "")).is(400, "TokenRequired", "confirmation token required");
    is_refused(&go(&world, &sign_in("alice.pds.test", "alice-pass")));

    // Another reset doesn't change since when it is confirmed.
    change(&world, &did, |account| account.confirmed = Some(1));
    go(&world, &request_reset("alice@example.com")).ok();
    go(&world, &reset(&mailed(&world, "password reset"), "other-pass")).ok();
    assert_eq!(since(&world), Some(1));
}

#[test]
fn a_reset_of_an_account_that_goes() {
    let world = World::new();
    let (made, did, session) = someone(&world, "alice");
    let number = number_of(&world, &made);
    let ready = || {
        go(&world, &Ask::poke("com.atproto.server.requestAccountDelete").bearer(&session)).ok();
        let code = mailed(&world, "account deletion");
        Ask::post(DELETE, &format!(r#"{{"did":"{did}","password":"alice-pass","token":"{code}"}}"#))
    };
    let delete = ready();
    go(&world, &request_reset("alice@example.com")).ok();
    let code = mailed(&world, "password reset");
    // One more comes while the account is deleted.
    age(&world, number, &rows(&world, number, "m/reset/")[0].0, 3 * MINUTE);
    let mut late = request_reset("alice@example.com").job();
    let server::Step::Fetch(question) = late.run(&world.server, store::Reads::Wait) else { panic!("no mail") };
    late.fetched(question, fetched(204, ""));
    let server = world.server.clone();
    world.server.store.standin_meanwhile(Box::new(move || {
        assert!(matches!(late.run(&server, store::Reads::Wait), server::Step::Commit(..)));
    }));
    go(&world, &delete).ok();
    assert!(world.server.store.account(&did).is_none());
    assert!(rows(&world, 0, "r/").is_empty());
    is_wrong(&go(&world, &reset(&code, "mallory-pass")));

    // The account goes while the new password is hashed.
    rest(&world);
    let (_, did, session) = someone(&world, "alice");
    go(&world, &request_reset("alice@example.com")).ok();
    let code = mailed(&world, "password reset");
    go(&world, &Ask::poke("com.atproto.server.requestAccountDelete").bearer(&session)).ok();
    let deletion = mailed(&world, "account deletion");
    let walked = walk(&world, &reset(&code, "new-pass"), |_, _| {
        go(&world, &Ask::post(DELETE, &format!(r#"{{"did":"{did}","password":"alice-pass","token":"{deletion}"}}"#))).ok();
        Act::Go
    });
    is_wrong(&walked.reply);
}

#[test]
fn a_takedown_during_a_reset() {
    let world = World::new();
    let (_, did, _) = someone(&world, "alice");
    go(&world, &request_reset("alice@example.com")).ok();
    let order = format!(r#"{{"subject":{{"$type":"com.atproto.admin.defs#repoRef","did":"{did}"}},"takedown":{{"applied":true}}}}"#);
    meanwhile(&world, &Ask::post("com.atproto.admin.updateSubjectStatus", &order).admin());
    go(&world, &reset(&mailed(&world, "password reset"), "new-pass")).ok();
    is_down(&go(&world, &sign_in("alice.pds.test", "new-pass")));
}

// ---- A second factor

#[test]
fn a_code_to_sign_in() {
    let world = World::new();
    let (made, did, session) = someone(&world, "alice");
    let number = number_of(&world, &made);
    app_password(&world, &did, "phone", "phone-pass", false);
    let turn_on = |email: &str| go(&world, &update(&session, email, r#","emailAuthFactor":true"#));
    // Not with an address that nobody confirmed, and not with another one.
    let refused = "Please change and verify your email before enabling OTP";
    turn_on("alice@example.com").is(400, "InvalidRequest", refused);
    change(&world, &did, |account| account.confirmed = Some(1));
    turn_on("other@example.com").is(400, "InvalidRequest", refused);
    assert_eq!(said(&world, &session), ("alice@example.com".into(), true, false));
    for _ in 0..2 {
        assert_eq!(turn_on("Alice@example.com").ok().body.len(), 0);
        assert_eq!(said(&world, &session), ("alice@example.com".into(), true, true));
    }

    let plain = sign_in("alice.pds.test", "alice-pass");
    let sessions = rows(&world, number, "s/").len();
    let walked = walk(&world, &plain, |_, _| Act::Go);
    wants_code(&walked.reply);
    assert_eq!((walked.names(), sent_to(&world)), (vec!["check".to_string(), "POST egress".into()], "alice@example.com".to_string()));
    let code = mailed(&world, "sign-in");
    assert_eq!(rows(&world, number, "s/").len(), sessions);
    // Whoever tries again has the code in their mailbox already.
    age(&world, number, "m/factor", 2 * MINUTE - 5000);
    wants_code(&go(&world, &plain));
    wants_code(&go(&world, &sign_in_with("alice-pass", "")));
    assert_eq!(mails(&world), 1);
    is_wrong(&go(&world, &sign_in_with("alice-pass", WRONG)));
    age(&world, number, "m/factor", 15 * MINUTE);
    is_old(&go(&world, &sign_in_with("alice-pass", &code)));
    // After that there is a new one in its place.
    wants_code(&go(&world, &plain));
    let next = mailed(&world, "sign-in");
    is_wrong(&go(&world, &sign_in_with("alice-pass", &code)));
    let signed_in = go(&world, &sign_in_with("alice-pass", &next.to_lowercase())).ok();
    assert_eq!(signed_in.at("emailAuthFactor"), "true");
    go(&world, &refresh(&signed_in.at("refreshJwt"))).ok();
    is_wrong(&go(&world, &sign_in_with("alice-pass", &next)));

    // An app password is there for programs that can't ask for one. A code that comes with it isn't looked at, or whoever has such a
    // password could use up the guesses, and the owner would never get in.
    wants_code(&go(&world, &plain));
    let code = mailed(&world, "sign-in");
    let sent = mails(&world);
    go(&world, &sign_in("alice.pds.test", "phone-pass")).ok();
    for words in [WRONG, &code].repeat(6) {
        go(&world, &sign_in_with("phone-pass", words)).ok();
    }
    assert_eq!(mails(&world), sent);

    // Somebody who is taken down and wants to object
    change(&world, &did, |account| account.takedown = Some("x".into()));
    is_down(&go(&world, &sign_in_with("alice-pass", &code)));
    let body = format!(r#"{{"identifier":"{did}","password":"alice-pass","authFactorToken":"{code}","allowTakendown":true}}"#);
    let appeal = go(&world, &Ask::post(SIGN_IN, &body)).ok();
    assert_eq!((appeal.at("status"), rows(&world, number, "m/").len()), ("takendown".into(), 0));
    is_wrong(&go(&world, &Ask::post(SIGN_IN, &body)));
}

#[test]
fn no_more_codes_to_sign_in() {
    let world = World::new();
    let (made, did, session) = careful(&world);
    let number = number_of(&world, &made);
    let turn_off = |code: &str| go(&world, &update(&session, "alice@example.com", &format!(r#","emailAuthFactor":false{}"#, token(code))));
    let needs = |reply: Reply| reply.is(400, "TokenRequired", "confirmation token required");
    // A session isn't enough, and causes no more than one mail in two minutes.
    needs(turn_off(""));
    let code = mailed(&world, "email update");
    for _ in 0..5 {
        needs(turn_off(""));
    }
    assert_eq!(mails(&world), 1);
    is_wrong(&turn_off(WRONG));
    assert!(said(&world, &session).2);
    age(&world, number, "m/update", 2 * MINUTE);
    needs(turn_off(""));
    assert_eq!(mailed(&world, "email update"), code);
    turn_off(&code).ok();
    assert_eq!(said(&world, &session), ("alice@example.com".into(), true, false));
    assert!(rows(&world, number, "m/").is_empty());
    go(&world, &sign_in("alice.pds.test", "alice-pass")).ok();
    // It is off already.
    for code in ["", WRONG] {
        assert_eq!(walk(&world, &update(&session, "alice@example.com", &format!(r#","emailAuthFactor":false{}"#, token(code))), |_, _| panic!()).reply.status, 200);
    }

    // It ends with the address too, whether or not anybody says so.
    for more in ["", r#","emailAuthFactor":false"#] {
        change(&world, &did, |account| (account.confirmed, account.wants_code) = (Some(1), true));
        go(&world, &Ask::poke(REQUEST_UPDATE).bearer(&session)).ok();
        let code = mailed(&world, "email update");
        let email = if more.is_empty() { "alice2@example.com" } else { "alice3@example.com" };
        go(&world, &update(&session, email, &format!("{more}{}", token(&code)))).ok();
        assert_eq!(said(&world, &session), (email.into(), false, false));
    }
    // With an account that wants a code but has no address nobody could sign in.
    change(&world, &did, |account| (account.email, account.wants_code) = (None, true));
    go(&world, &sign_in("alice.pds.test", "alice-pass")).ok();
}

#[test]
fn what_changes_while_somebody_signs_in() {
    // The second factor is turned on after the look at the account.
    let world = World::new();
    let (made, _, session) = confirmed(&world);
    meanwhile(&world, &update(&session, "alice@example.com", r#","emailAuthFactor":true"#));
    wants_code(&go(&world, &sign_in("alice.pds.test", "alice-pass")));
    assert_eq!(rows(&world, number_of(&world, &made), "s/").len(), 1);
    // Ten at once cause one mail.
    age(&world, number_of(&world, &made), "m/factor", 3 * MINUTE);
    walk(&world, &sign_in("alice.pds.test", "alice-pass"), |_, stop| {
        if matches!(stop, Stop::Fetch(_)) {
            for _ in 0..9 {
                wants_code(&go(&world, &sign_in("alice.pds.test", "alice-pass")));
            }
        }
        Act::Go
    });
    assert_eq!(mails(&world), 2);
    go(&world, &sign_in_with("alice-pass", &mailed(&world, "sign-in"))).ok();
}

/// While one mail is on its way, one for the same account and purpose isn't sent again. Everything else goes out.
#[test]
fn one_mail_does_not_hold_up_another() {
    let world = World::new();
    let (_, _, alice) = someone(&world, "alice");
    let (_, _, bob) = someone(&world, "bob");
    let request = |session: &str| Ask::poke(REQUEST_CONFIRMATION).bearer(session);
    walk(&world, &request(&alice), |_, stop| {
        assert!(matches!(stop, Stop::Fetch(_)));
        go(&world, &request(&alice)).ok();
        assert_eq!(mails(&world), 0);
        go(&world, &request(&bob)).ok();
        assert_eq!((mails(&world), sent_to(&world)), (1, "bob@example.com".into()));
        go(&world, &Ask::poke("com.atproto.server.requestAccountDelete").bearer(&alice)).ok();
        mailed(&world, "account deletion");
        assert_eq!((mails(&world), sent_to(&world)), (2, "alice@example.com".into()));
        Act::Go
    })
    .reply
    .ok();
    assert_eq!((mails(&world), sent_to(&world)), (3, "alice@example.com".into()));
}

// ---- The mail server

#[test]
fn a_mail_that_nobody_gets() {
    let world = World::new();
    let (made, _, session) = careful(&world);
    let number = number_of(&world, &made);
    let asks = [
        Ask::poke(REQUEST_CONFIRMATION).bearer(&session),
        Ask::poke(REQUEST_UPDATE).bearer(&session),
        update(&session, "alice@example.com", r#","emailAuthFactor":false"#),
        request_reset("alice@example.com"),
        sign_in("alice.pds.test", "alice-pass"),
    ];
    for ask in &asks {
        for answer in [Err(Failure::Unsent), Err(Failure::Other), fetched(502, "")] {
            let answered = |_: usize, stop: &Stop| if matches!(stop, Stop::Fetch(_)) { Act::Answer(answer.clone()) } else { Act::Go };
            walk(&world, ask, answered).reply.is(500, "InternalServerError", "Internal Server Error");
            assert!(rows(&world, number, "m/").is_empty() && rows(&world, 0, "r/").is_empty());
            // It may have gone out all the same, unless not even the proxy heard of it.
            if !matches!(answer, Err(Failure::Unsent)) {
                let walked = walk(&world, ask, |_, stop| if matches!(stop, Stop::Fetch(_)) { panic!("another mail") } else { Act::Go });
                too_soon(&walked.reply);
                rest(&world);
            }
        }
        // One mail for one request, however often the store says no after it. And its code is good.
        let before = mails(&world);
        walk(&world, ask, |_, stop| {
            if matches!(stop, Stop::Fetch(_)) {
                world.server.store.standin_conflicts(4);
                world.server.store.standin_cold(number);
            }
            Act::Go
        });
        assert_eq!((mails(&world), rows(&world, number, "m/").len()), (before + 1, 1));
        put(&world, number, rows(&world, number, "m/").into_iter().map(|row| (row.0.into_bytes(), None)).collect());
        put(&world, 0, rows(&world, 0, "r/").into_iter().map(|row| (row.0.into_bytes(), None)).collect());
        rest(&world);
    }
}

// ---- Limits

#[test]
fn how_often_somebody_may_ask() {
    let world = World::with(|config| config.has_rate_limits = true);
    let (_, _, session) = confirmed(&world);
    for method in [REQUEST_CONFIRMATION, REQUEST_UPDATE] {
        for count in 0..6 {
            let reply = go(&world, &Ask::poke(method).bearer(&session));
            assert_eq!(reply.status, if count < 5 { 200 } else { 429 }, "{method}");
            assert_eq!(reply.headers.get("ratelimit-policy"), Some("5;w=3600"));
        }
    }
    // By the client, not by the address
    for count in 0..16 {
        let reply = go(&world, &request_reset(&format!("nobody{count}@example.com")));
        assert_eq!(reply.status, if count < 15 { 400 } else { 429 });
        assert_eq!(reply.headers.get("ratelimit-policy"), Some("15;w=3600"));
    }
    let mut elsewhere = request_reset("alice@example.com");
    elsewhere.ip = "198.51.100.7".into();
    go(&world, &elsewhere).ok();
    for count in 0..51 {
        let reply = go(&world, &reset(WRONG, "new-pass"));
        assert_eq!(reply.status, if count < 50 { 400 } else { 429 });
        assert_eq!(reply.headers.get("ratelimit-policy"), Some("50;w=300"));
    }
}

/// A code went out while the clock was a year ahead. It isn't good for a year, and the owner doesn't have to wait so long for the next one.
#[test]
fn a_code_from_a_clock_that_was_ahead() {
    let world = World::new();
    let (made, _, session) = someone(&world, "alice");
    let number = number_of(&world, &made);
    let ask = || go(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&session)).ok();
    ask();
    let first = mailed(&world, "email confirmation");
    let mut late = Mailed::read(&row(&world, number, b"m/confirm").unwrap()).unwrap();
    late.created += 365 * 24 * 60 * MINUTE;
    if let Some(seed) = &mut late.seed {
        seed.first += 365 * 24 * 60 * MINUTE;
    }
    put(&world, number, vec![(b"m/confirm".to_vec(), Some(late.write()))]);
    go(&world, &confirm(&session, "alice@example.com", &first)).is(400, "ExpiredToken", "Token is expired");
    rest(&world);
    ask();
    let second = mailed(&world, "email confirmation");
    assert!(second != first);
    go(&world, &confirm(&session, "alice@example.com", &second)).ok();
}
