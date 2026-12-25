//! What the owner of an account hears when it gets another address without a code, and how they get it back. held.rs has what an account that is
//! held can't do.

use super::directory::{operations, sign};
use super::held::{free_all, is_held, mark, read, tell, wait};
use super::mails::{confirm, mailed, mails, request_reset, reset, rest, said, someone, token, update};
use super::sessions::{go, is_revoked, number_of, refresh, sign_in};
use super::status::{DOWN, UP, meanwhile, order};
use super::steps::{answer, change, fetched, put, row, rows, settle_in, text};
use crate::world::{Ask, Reply, World, now_ms};
use server::{Clock, Failure, Fetched, Held, Question, Readdressed, Warning, sweep_warnings};
use std::cell::RefCell;

const REQUEST_CONFIRMATION: &str = "com.atproto.server.requestEmailConfirmation";
const REQUEST_UPDATE: &str = "com.atproto.server.requestEmailUpdate";
const REQUEST_SIGNATURE: &str = "com.atproto.identity.requestPlcOperationSignature";
const REQUEST_DELETION: &str = "com.atproto.server.requestAccountDelete";
const MINUTE: u64 = 60 * 1000;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;
const ALICE: &str = "alice@example.com";
const MALLORY: &str = "mallory@elsewhere.example";
const WRONG: &str = "AAAAA-AAAAA";

/// When the pause between two warnings to one address is over, which takes 2 minutes. It goes by another clock than what is passed to `sweep_with`, and with a thread that has to wait for the processor
/// between a look at the one and at the other they are some milliseconds or more apart.
const OVER: u64 = 3 * MINUTE;

/// Runs the job so many milliseconds from now. `each` is the mail server. Says to whom something was sent.
fn sweep_with(world: &World, after: u64, each: impl Fn(&Question) -> Result<Fetched, Failure>) -> Vec<String> {
    let sent = RefCell::new(Vec::new());
    let ask = |question: Question| {
        assert!(question.is_post && question.url == "http://egress/mail");
        let mail = json::parse(&question.body, &cbor::Limits::RECORD).unwrap_or_else(|_| panic!("not JSON"));
        sent.borrow_mut().push(text(&mail, "to"));
        each(&question)
    };
    sweep_warnings(&world.server, now_ms() + after, &ask);
    sent.into_inner()
}

/// As the server does every few seconds. The mail server takes it.
fn sweep(world: &World) -> Vec<String> {
    sweep_with(world, 0, |question| answer(world, question))
}

fn last_text(world: &World) -> String {
    text(world.net.lock().unwrap().mails.last().expect("no mail"), "text")
}

/// The code in a warning, on a line of its own.
fn code_in(written: &str) -> Option<String> {
    let is_code = |line: &&str| line.len() == 11 && line.as_bytes()[5] == b'-' && !line.contains(' ');
    let codes: Vec<&str> = written.lines().filter(is_code).collect();
    assert!(codes.len() < 2);
    codes.first().map(|code| code.to_string())
}

/// Sends the warning that is due, and has the code from it.
pub fn sweep_for_code(world: &World) -> String {
    rest(world);
    sweep(world);
    code_in(&last_text(world)).expect("no code")
}

/// Somebody with a stolen session changes the address, and the owner has the mail with this code.
fn robbed(world: &World, stolen: &str) -> String {
    rest(world);
    go(world, &update(stolen, MALLORY, "")).ok();
    assert_eq!(sweep(world), [ALICE]);
    code_in(&last_text(world)).expect("no code")
}

fn warning(world: &World, did: &str) -> Option<Warning> {
    let number = world.server.store.account(did).unwrap();
    row(world, 0, format!("y/{number:08x}").as_bytes()).map(|row| Warning::read(&row).unwrap())
}

#[track_caller]
fn is_wrong(reply: &Reply) {
    reply.is(400, "InvalidToken", "Token is invalid");
}

/// The address is Alice's again, and nothing is left of the change.
#[track_caller]
fn is_back(world: &World, did: &str, session: &str) {
    assert_eq!(said(world, session), (ALICE.into(), true, false));
    assert_eq!((mark(world, did), warning(world, did)), (None, None));
    assert_eq!(rows(world, 0, "e/").into_iter().map(|row| row.0).collect::<Vec<String>>(), [format!("e/{ALICE}")]);
}

// ---- The mail

#[test]
fn what_a_warning_says() {
    let world = World::new();
    let (_, did, stolen) = someone(&world, "alice");
    let before = now_ms();
    go(&world, &update(&stolen, MALLORY, "")).ok();
    // Nothing goes out while the client waits.
    assert_eq!((mails(&world), warning(&world, &did)), (0, Some(Warning::new(&did, "alice.pds.test"))));
    assert_eq!((sweep(&world), sweep(&world)), (vec![ALICE.to_string()], vec![]));
    let Some(Readdressed { clock: Clock::Runs(since), .. }) = mark(&world, &did) else { panic!("the time didn't begin") };
    assert!((before..=now_ms()).contains(&since) && warning(&world, &did).is_none());

    let mail = world.net.lock().unwrap().mails[0].clone();
    assert_eq!((text(&mail, "from"), text(&mail, "subject")), ("pds@pds.test".into(), "Your account on pds.test has another email address".into()));
    let written = text(&mail, "text");
    let code = code_in(&written).unwrap();
    // First sign in, then the address, then the password.
    let parts = ["the account alice.pds.test on pds.test", "whoever did this can have changed it too", "1. Sign in", "2. In the settings", &code];
    let places: Vec<usize> = parts
        .into_iter()
        .chain(["3. Ask for a new password", "72 hours", "write to", "If you have never had an account on pds.test"])
        .map(|part| written.find(part).unwrap_or_else(|| panic!("no {part} in {written}")))
        .collect();
    assert!(places.is_sorted(), "{written}");
    assert!(written.contains("write to whoever runs pds.test"));
    // A link that does something would be enough by itself. And the new address is the thief's, or the owner's who may not want it known.
    assert!(!written.contains("://") && !written.contains(MALLORY) && !written.contains("  "), "{written}");

    // An address that the account had for a while only has no code: the one that it had when it was free is the owner's.
    go(&world, &update(&stolen, "mallory2@elsewhere.example", "")).ok();
    assert_eq!(sweep(&world), [MALLORY]);
    let written = last_text(&world);
    assert!(code_in(&written).is_none() && !written.contains(&code) && written.contains("If another address of yours had a mail like this"));
    assert!(written.contains("whoever runs pds.test") && !written.contains("://") && !written.contains("mallory2") && !written.contains(ALICE));

    let world = World::with(|config| config.contact_email = Some("help@pds.test".into()));
    let (_, _, stolen) = someone(&world, "alice");
    robbed(&world, &stolen);
    assert!(last_text(&world).contains("write to help@pds.test before the time is over"));
}

/// The thief gives the account another name first, and once more afterwards. The mail has the one that it had at the change, and doesn't sound like
/// one for somebody else.
#[test]
fn a_name_that_the_owner_does_not_know() {
    let world = World::new();
    let (_, did, stolen) = someone(&world, "alice");
    let rename = |handle: &str| {
        let renamed = go(&world, &Ask::post("com.atproto.identity.updateHandle", &format!(r#"{{"handle":"{handle}"}}"#)).bearer(&stolen));
        renamed.ok();
        assert_eq!(read(&world, &did).handle, handle);
    };
    rename("newsletter-7.pds.test");
    go(&world, &update(&stolen, MALLORY, "")).ok();
    rename("newsletter-8.pds.test");
    assert_eq!(sweep(&world), [ALICE]);
    let written = last_text(&world);
    for part in [
        "this was the email address of the account newsletter-7.pds.test on pds.test until somebody changed it",
        "That name may be new to you, as whoever did this can have changed it too",
        "If you have an account on pds.test with this address, this is about yours",
        "Sign in, with this email address and your password",
    ] {
        assert!(written.contains(part), "no {part} in {written}");
    }
    // Nobody is told that it's nothing without being told when. The name isn't a reason.
    assert!(!written.contains("newsletter-8") && !written.contains("forget") && !written.contains("ignore") && !written.contains("such account"), "{written}");
    let ends = written.split("\n\n").last().unwrap();
    assert!(ends.starts_with("If you have never had an account on pds.test, ") && ends.ends_with("there is nothing to do.\n"), "{ends}");
    // What it says works, whatever the account is called by now.
    let own = go(&world, &sign_in(ALICE, "alice-pass")).ok().at("accessJwt");
    go(&world, &update(&own, ALICE, &token(&code_in(&written).unwrap()))).ok();
    is_back(&world, &did, &own);
}

/// An address that nobody has to hear of, and one that proves itself.
#[test]
fn who_is_not_warned() {
    let world = World::new();
    let (_, did, session) = someone(&world, "alice");
    go(&world, &update(&session, "ALICE@example.com", "")).ok();
    change(&world, &did, |account| account.confirmed = Some(1));
    go(&world, &Ask::poke(REQUEST_UPDATE).bearer(&session)).ok();
    go(&world, &update(&session, "alice2@example.com", &token(&mailed(&world, "email update")))).ok();
    change(&world, &did, |account| account.email = None);
    go(&world, &update(&session, "alice3@example.com", "")).ok();
    assert!(warning(&world, &did).is_none() && sweep(&world).is_empty() && mark(&world, &did).unwrap().undo.is_none());
    // Nor is an account that is gone, or free by now.
    put(&world, 0, vec![(b"y/00000063".to_vec(), Some(Warning::new("did:plc:gone", "gone.pds.test").write())), (b"y/00000001".to_vec(), Some(Warning::new(&did, "alice.pds.test").write()))]);
    assert!(sweep(&world).is_empty() && rows(&world, 0, "y/").is_empty());
}

// ---- The whole attack

/// A thief has the session that the owner had when they lost it, and maybe the password too. The address wasn't confirmed, so it takes no code to
/// change it. They try all that sends a mail or takes a code, and use up what there is to use up. Then the owner comes home.
#[test]
fn a_thief_and_the_owner() {
    for knows_password in [false, true] {
        let world = World::with(|config| config.has_rate_limits = true);
        let (made, did, stolen) = someone(&world, "alice");
        let (_, _, bobs) = someone(&world, "bob");
        let number = number_of(&world, &made);
        let password = if knows_password { "alice-pass" } else { "a guess" };
        let poke = |method: &str| go(&world, &Ask::poke(method).bearer(&stolen));
        let delete = |code: &str, password: &str| {
            let body = format!(r#"{{"did":"{did}","password":"{password}","token":"{code}"}}"#);
            go(&world, &Ask::post("com.atproto.server.deleteAccount", &body))
        };
        let nothing_for_free = |codes: &[String]| {
            let sent = mails(&world);
            for method in [REQUEST_SIGNATURE, REQUEST_DELETION] {
                is_held(&world, &did, &poke(method));
            }
            for email in [ALICE.to_string(), said(&world, &stolen).0] {
                is_held(&world, &did, &go(&world, &request_reset(&email)));
            }
            let factor = go(&world, &update(&stolen, &said(&world, &stolen).0, r#","emailAuthFactor":true"#));
            if said(&world, &stolen).1 { is_held(&world, &did, &factor) } else { assert_eq!(factor.status, 400) }
            for code in codes {
                is_held(&world, &did, &go(&world, &sign(&stolen, code, r#","rotationKeys":["did:key:zThief"]"#)));
                is_wrong(&go(&world, &reset(code, "mallory-pass")));
                let deleted = delete(code, password);
                if knows_password { is_held(&world, &did, &deleted) } else { assert_eq!(deleted.status, 401) }
            }
            assert_eq!((mails(&world), operations(&world, &did).len()), (sent, 1));
        };
        // Codes from before, that the thief may have read over a shoulder
        let mut codes = vec![WRONG.to_string()];
        for (method, what) in [(REQUEST_SIGNATURE, "PLC update"), (REQUEST_DELETION, "account deletion"), (REQUEST_CONFIRMATION, "email confirmation")] {
            poke(method).ok();
            codes.push(mailed(&world, what));
        }
        go(&world, &request_reset(ALICE)).ok();
        codes.push(mailed(&world, "password reset"));

        // And something to come back with
        let make = Ask::post("com.atproto.server.createAppPassword", r#"{"name":"phone"}"#).bearer(&stolen);
        let app = go(&world, &make).ok().at("password");
        go(&world, &update(&stolen, MALLORY, "")).ok();
        nothing_for_free(&codes);
        assert_eq!(sweep(&world), [ALICE]);
        let way_back = code_in(&last_text(&world)).unwrap();
        nothing_for_free(&codes);
        // The new address is the thief's, so they get a code there, and it counts as confirmed.
        poke(REQUEST_CONFIRMATION).ok();
        codes.push(mailed(&world, "email confirmation"));
        go(&world, &confirm(&stolen, MALLORY, codes.last().unwrap())).ok();
        assert_eq!(said(&world, &stolen), (MALLORY.into(), true, false));
        poke(REQUEST_UPDATE).ok();
        codes.push(mailed(&world, "email update"));
        nothing_for_free(&codes);
        go(&world, &update(&stolen, "mallory2@elsewhere.example", &token(codes.last().unwrap()))).ok();
        // Then on from there without a code, as nobody confirmed that one. Five are allowed in an hour, and this is the first but one.
        for round in 3..7 {
            go(&world, &update(&stolen, &format!("mallory{round}@elsewhere.example"), "")).ok();
            assert_eq!(sweep(&world).len(), 1);
            assert_eq!(code_in(&last_text(&world)), None);
        }
        go(&world, &update(&stolen, MALLORY, "")).is(429, "RateLimitExceeded", "Rate Limit Exceeded");
        nothing_for_free(&codes);
        // Nobody else can have the owner's address, so nobody else gets a mail that is for them.
        assert_eq!(go(&world, &update(&bobs, ALICE, "")).status, 400);
        // All that the thief can use up: mails, their pauses, and guesses.
        for _ in 0..20 {
            assert_eq!(poke(REQUEST_UPDATE).ok().at("tokenRequired"), "true");
            // Ten guesses end the code in the thief's own mailbox, but not the owner's.
            assert_eq!(go(&world, &update(&stolen, ALICE, &token(WRONG))).status, 400);
        }

        // The owner has the password, unless the thief changed it, and that takes a code. They sign in with the address that they know.
        let owners = go(&world, &sign_in(ALICE, "alice-pass")).ok();
        let session = owners.at("accessJwt");
        // An app asks for a code if it hears that it takes one.
        assert_eq!(go(&world, &Ask::poke(REQUEST_UPDATE).bearer(&session)).ok().at("tokenRequired"), "true");
        go(&world, &update(&session, ALICE, &token(&way_back))).ok();
        is_back_with_bob(&world, &did, &session);
        assert!(rows(&world, number, "m/").is_empty() && rows(&world, 0, "r/").is_empty());
        // The thief has a session still, which now is good for nothing: every code goes to the owner.
        go(&world, &update(&stolen, MALLORY, "")).is(400, "TokenRequired", "confirmation token required");
        is_wrong(&go(&world, &update(&stolen, MALLORY, &token(&way_back))));
        for code in &codes {
            assert!(go(&world, &sign(&stolen, code, "")).status == 400 && go(&world, &reset(code, "mallory-pass")).status == 400);
        }
        // They asked for a new password when the address was still the owner's, so there may be a pause.
        rest(&world);
        go(&world, &request_reset(ALICE)).ok();
        go(&world, &reset(&mailed(&world, "password reset"), "owners-pass")).ok();
        is_revoked(&go(&world, &refresh(&made.at("refreshJwt"))));
        assert_eq!(go(&world, &sign_in("alice.pds.test", "alice-pass")).status, 401);
        go(&world, &sign_in("alice.pds.test", "owners-pass")).ok();
        assert_eq!((go(&world, &sign_in(&did, &app)).status, rows(&world, number, "w/").len()), (401, 0));
        is_revoked(&go(&world, &make));
        assert!(sweep(&world).is_empty());
    }
}

/// As `is_back`, where there is Bob too.
#[track_caller]
fn is_back_with_bob(world: &World, did: &str, session: &str) {
    assert_eq!(said(world, session), (ALICE.into(), true, false));
    assert_eq!((mark(world, did), warning(world, did)), (None, None));
    assert_eq!(rows(world, 0, "e/").len(), 2);
}

/// Whoever knows the password keeps signing in, and changes the address again right after the owner put it back.
#[test]
fn a_thief_who_knows_the_password_comes_back() {
    let world = World::new();
    let (_, did, stolen) = someone(&world, "alice");
    let code = robbed(&world, &stolen);
    go(&world, &update(&stolen, ALICE, &token(&code))).ok();
    is_back(&world, &did, &stolen);
    let thiefs = go(&world, &sign_in("alice.pds.test", "alice-pass")).ok();
    for ask in [update(&thiefs.at("accessJwt"), MALLORY, ""), update(&thiefs.at("accessJwt"), MALLORY, &token(&code))] {
        assert_eq!(go(&world, &ask).status, 400);
    }
    go(&world, &request_reset(ALICE)).ok();
    go(&world, &reset(&mailed(&world, "password reset"), "owners-pass")).ok();
    is_revoked(&go(&world, &refresh(&thiefs.at("refreshJwt"))));
    is_back(&world, &did, &go(&world, &sign_in("alice.pds.test", "owners-pass")).ok().at("accessJwt"));
}

// ---- The code

#[test]
fn what_the_way_back_is_good_for() {
    let world = World::new();
    let (made, did, stolen) = someone(&world, "alice");
    let (_, _, bobs) = someone(&world, "bob");
    let code = robbed(&world, &stolen);
    let start = read(&world, &did);
    let same = |world: &World| assert!(read(world, &did).write() == start.write());
    // **Alone it is good for nothing**, as the address may be a stranger's.
    is_wrong(&go(&world, &reset(&code, "mallory-pass")));
    assert_eq!(go(&world, &sign_in(ALICE, &code)).status, 401);
    // Nor for anything else, or for anybody else
    is_wrong(&go(&world, &confirm(&stolen, MALLORY, &code)));
    is_held(&world, &did, &go(&world, &sign(&stolen, &code, "")));
    let delete = Ask::post("com.atproto.server.deleteAccount", &format!(r#"{{"did":"{did}","password":"alice-pass","token":"{code}"}}"#));
    is_held(&world, &did, &go(&world, &delete));
    is_wrong(&go(&world, &update(&bobs, ALICE, &token(&code))));
    is_wrong(&go(&world, &update(&bobs, "bob@example.com", &token(&code))));
    // Not for another address, also not the one that the account has
    for email in ["alice2@example.com", MALLORY, "bob@example.com"] {
        go(&world, &update(&stolen, email, &token(&code))).is(400, "InvalidRequest", "This code only puts back the email address that it was sent to");
    }
    let refused = "Please change and verify your email before enabling OTP";
    go(&world, &update(&stolen, ALICE, &format!(r#","emailAuthFactor":true{}"#, token(&code)))).is(400, "InvalidRequest", refused);
    same(&world);
    // Another account's code is another one, and none is among the rows.
    go(&world, &update(&bobs, "bob2@example.com", "")).ok();
    sweep(&world);
    let bobs_code = code_in(&last_text(&world)).unwrap();
    assert_ne!(code, bobs_code);
    is_wrong(&go(&world, &update(&stolen, ALICE, &token(&bobs_code))));
    for (_, value) in rows(&world, 0, "").into_iter().chain(rows(&world, number_of(&world, &made), "")) {
        assert!(!String::from_utf8_lossy(&value).to_uppercase().contains(&code));
    }

    // It works until the end, however it is written, and once.
    go(&world, &update(&bobs, "bob@example.com", &token(&bobs_code))).ok();
    wait(&world, &did, 72 * HOUR - MINUTE);
    go(&world, &update(&stolen, "Alice@Example.com", &format!(r#","emailAuthFactor":false{}"#, token(&code.to_lowercase())))).ok();
    is_back_with_bob(&world, &did, &stolen);
    is_wrong(&go(&world, &update(&stolen, ALICE, &token(&code))));

    // Not after it. The next change has another code.
    change(&world, &did, |account| account.confirmed = None);
    let next = robbed(&world, &stolen);
    assert_ne!(code, next);
    is_wrong(&go(&world, &update(&stolen, ALICE, &token(&code))));
    wait(&world, &did, 72 * HOUR);
    is_wrong(&go(&world, &update(&stolen, ALICE, &token(&next))));
    assert_eq!(said(&world, &stolen).0, MALLORY);
}

/// The address is the old one again, but nobody knows who did that. The code ends that too.
#[test]
fn an_address_that_came_back_without_the_code() {
    let world = World::new();
    let (_, did, stolen) = someone(&world, "alice");
    let code = robbed(&world, &stolen);
    go(&world, &update(&stolen, ALICE, "")).ok();
    assert_eq!(sweep(&world), [MALLORY]);
    is_held(&world, &did, &go(&world, &request_reset(ALICE)));
    // The first address hears of the next change again, and the code is the one that it has.
    rest(&world);
    go(&world, &update(&stolen, MALLORY, "")).ok();
    assert_eq!(sweep(&world), [ALICE]);
    assert_eq!(code_in(&last_text(&world)).unwrap(), code);
    go(&world, &update(&stolen, ALICE, "")).ok();
    go(&world, &update(&stolen, ALICE, &token(&code))).ok();
    is_back(&world, &did, &stolen);
    assert!(sweep(&world).is_empty());
}

/// Whichever change was first, the code in the mail is good.
#[test]
fn two_changes_at_once() {
    for is_owner_first in [true, false] {
        let world = World::new();
        let (_, did, session) = someone(&world, "alice");
        let (first, second) = if is_owner_first { ("alice2@example.com", MALLORY) } else { (MALLORY, "alice2@example.com") };
        meanwhile(&world, &update(&session, first, ""));
        let words = "The address before this one still has to hear of the last change. Try again in a few minutes";
        go(&world, &update(&session, second, "")).is(429, "RateLimitExceeded", words);
        assert_eq!(sweep(&world), [ALICE]);
        let code = code_in(&last_text(&world)).unwrap();
        go(&world, &update(&session, second, "")).ok();
        assert_eq!(sweep(&world), [first]);
        go(&world, &update(&session, ALICE, &token(&code))).ok();
        is_back(&world, &did, &session);
        // Two who have the code: one gets through, and the other one finds that it was used.
        change(&world, &did, |account| account.confirmed = None);
        rest(&world);
        let code = robbed(&world, &session);
        meanwhile(&world, &update(&session, ALICE, &token(&code)));
        is_wrong(&go(&world, &update(&session, ALICE, &token(&code))));
        is_back(&world, &did, &session);
    }
}

/// Each change without a code causes a mail to somebody, so there are five in an hour. How often a request runs doesn't matter.
#[test]
fn five_changes_in_an_hour() {
    let world = World::with(|config| config.has_rate_limits = true);
    let (_, did, session) = someone(&world, "alice");
    let (_, _, bobs) = someone(&world, "bob");
    for round in 0..5 {
        // What is refused for another reason doesn't count.
        assert_eq!(go(&world, &update(&session, "bob@example.com", "")).status, 400);
        world.server.store.standin_conflicts(3);
        go(&world, &update(&session, &format!("a{round}@example.com"), "")).ok();
        assert_eq!(go(&world, &update(&session, ALICE, "")).status, 429);
        tell(&world, &did);
    }
    // Nor does the same address again, or one with a code.
    go(&world, &update(&session, "a5@example.com", "")).is(429, "RateLimitExceeded", "Rate Limit Exceeded");
    go(&world, &update(&session, "a4@example.com", "")).ok();
    go(&world, &Ask::poke(REQUEST_UPDATE).bearer(&session)).ok();
    go(&world, &update(&session, "a5@example.com", &token(&mailed(&world, "email update")))).ok();
    go(&world, &update(&bobs, "bob2@example.com", "")).ok();
}

/// An app asks for a code only if requestEmailUpdate says that it takes one. Whatever a thief did before, the owner has to hear that.
#[test]
fn an_app_always_asks_for_the_code() {
    let world = World::with(|config| config.has_rate_limits = true);
    let (_, did, session) = someone(&world, "alice");
    let ask = Ask::poke(REQUEST_UPDATE).bearer(&session);
    assert_eq!(go(&world, &ask).ok().at("tokenRequired"), "false");
    go(&world, &update(&session, MALLORY, "")).ok();
    // Not confirmed, and there is a mail all the same: whoever only corrected a typo may want to change it once more.
    assert_eq!(go(&world, &ask).ok().at("tokenRequired"), "true");
    let code = mailed(&world, "email update");
    // The mail server doesn't take it, or there was one a moment ago.
    let is_told = |expected: usize| {
        assert_eq!(go(&world, &ask).ok().at("tokenRequired"), "true");
        assert_eq!(mails(&world), expected);
    };
    is_told(1);
    go(&world, &update(&session, "mallory2@elsewhere.example", &token(&code))).ok();
    for failure in [Failure::Other, Failure::NoSuchName, Failure::Refused] {
        world.net.lock().unwrap().pages.insert("http://egress/mail".into(), Err(failure));
        rest(&world);
        is_told(1);
    }
    world.net.lock().unwrap().pages.clear();
    rest(&world);
    // That were five in an hour, or more, and the next is no error either.
    for _ in 0..20 {
        is_told(1);
    }
    // An account that is free has the limit that it always had.
    free_all(&world);
    go(&world, &ask).is(429, "RateLimitExceeded", "Rate Limit Exceeded");
    change(&world, &did, |account| account.confirmed = Some(1));
    go(&world, &ask).is(429, "RateLimitExceeded", "Rate Limit Exceeded");
}

// ---- The job

/// A failure that isn't an answer.
fn fails(failure: Failure) -> Result<Fetched, Failure> {
    Err(failure)
}

/// All that doesn't say that nobody will ever read it. The time doesn't begin, and it is tried again, after longer and longer pauses.
#[test]
fn a_warning_that_does_not_go_out() {
    let failures =
        [fails(Failure::Refused), fails(Failure::Other), fails(Failure::Unreachable), fails(Failure::Unsent), fetched(502, ""), fetched(200, "")];
    for failure in failures {
        let world = World::new();
        let (_, did, stolen) = someone(&world, "alice");
        go(&world, &update(&stolen, MALLORY, "")).ok();
        let codes = RefCell::new(Vec::new());
        let (mut after, mut waits) = (0, Vec::new());
        for _ in 0..11 {
            rest(&world);
            let sent = sweep_with(&world, after, |question| {
                // The try is written down before the mail goes out.
                assert!(warning(&world, &did).unwrap().next > now_ms() + after);
                codes.borrow_mut().push(code_of(question));
                failure.clone()
            });
            assert_eq!(sent, [ALICE]);
            assert_eq!(read(&world, &did).held(u64::MAX), Some(Held::Open));
            let wait = (warning(&world, &did).unwrap().next + 1000 - now_ms() - after) / MINUTE * MINUTE;
            rest(&world);
            assert!(sweep_with(&world, after + wait - 10_000, |_| panic!("too soon")).is_empty());
            waits.push(wait / MINUTE);
            after += wait;
        }
        assert_eq!(waits, [1, 2, 4, 8, 16, 32, 64, 128, 240, 240, 240]);
        let said = warning(&world, &did).unwrap().said.unwrap();
        assert!(!said.is_empty() && !said.contains('@'));
        // Any of these mails may have come, so they all have the same code.
        let mut codes = codes.into_inner();
        codes.dedup();
        rest(&world);
        assert_eq!(sweep_with(&world, after, |question| answer(&world, question)), [ALICE]);
        assert_eq!(codes, [code_in(&last_text(&world)).unwrap()]);
        let Some(Clock::Runs(since)) = mark(&world, &did).map(|mark| mark.clock) else { panic!("the time didn't begin") };
        assert!(since.abs_diff(now_ms() + after) < 10_000);
        go(&world, &update(&stolen, ALICE, &token(&codes[0]))).ok();
        is_back(&world, &did, &stolen);
    }
}

fn code_of(question: &Question) -> String {
    let mail = json::parse(&question.body, &cbor::Limits::RECORD).unwrap_or_else(|_| panic!("not JSON"));
    code_in(&text(&mail, "text")).expect("no code")
}

/// Nobody will ever read it, so there is nothing to wait for.
#[test]
fn a_mailbox_that_does_not_exist() {
    let world = World::new();
    let (_, did, session) = someone(&world, "alice");
    go(&world, &update(&session, MALLORY, "")).ok();
    assert_eq!(sweep_with(&world, HOUR, |_| fails(Failure::NoSuchName)), [ALICE]);
    let Some(Clock::Runs(since)) = mark(&world, &did).map(|mark| mark.clock) else { panic!("the time didn't begin") };
    assert!(since.abs_diff(now_ms() + HOUR) < 10_000);
    assert!(warning(&world, &did).is_none() && sweep(&world).is_empty());
}

/// The time for which the mail server says no to a warning, in tries that are four hours apart. Says how many there were until the end.
fn refused_for(world: &World, did: &str, after: &mut u64, most: usize, each: impl Fn(usize) -> Failure) -> usize {
    for count in 0..most {
        rest(world);
        assert_eq!(sweep_with(world, *after, |_| Err(each(count))), [ALICE], "{count}");
        *after += 4 * HOUR;
        if warning(world, did).is_none() {
            return count + 1;
        }
    }
    most
}

/// An address that was mistyped may never take a mail, and the mail server doesn't say so in a way that we know. After two weeks of that its
/// account goes on.
#[test]
fn a_mail_server_that_always_says_no() {
    let world = World::new();
    let (_, did, session) = someone(&world, "alice");
    go(&world, &update(&session, MALLORY, "")).ok();
    let refused = |_: usize| Failure::Refused;
    let mut after = 0;
    // As long as it has taken no mail at all, it may be the wrong one, or it doesn't know us.
    assert_eq!(refused_for(&world, &did, &mut after, 200, refused), 200);
    assert_eq!(read(&world, &did).held(u64::MAX), Some(Held::Open));
    go(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&session)).ok();
    assert_eq!(refused_for(&world, &did, &mut after, 200, refused), 1);
    // Then the 72 hours begin.
    let Some(Clock::Runs(since)) = mark(&world, &did).map(|mark| mark.clock) else { panic!("the time didn't begin") };
    assert!(since.abs_diff(now_ms() + after - 4 * HOUR) < 10_000);

    // Two weeks have 84 times four hours. They begin with the first no.
    let ready = || {
        let world = World::new();
        let (_, did, session) = someone(&world, "alice");
        go(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&session)).ok();
        go(&world, &update(&session, MALLORY, "")).ok();
        (world, did, session)
    };
    let (world, did, _) = ready();
    let mut after = 0;
    let away = |_: usize| Failure::Unreachable;
    assert_eq!(refused_for(&world, &did, &mut after, 100, away), 100);
    assert_eq!(refused_for(&world, &did, &mut after, 100, |_| Failure::Other), 100);
    assert_eq!(refused_for(&world, &did, &mut after, 60, refused), 60);
    // What comes in between doesn't count, and what was before that does.
    assert_eq!(refused_for(&world, &did, &mut after, 100, away), 100);
    assert_eq!(refused_for(&world, &did, &mut after, 200, refused), 84 + 2 - 60);

    // Nor does the time of a takedown, or the one in which this server wasn't running.
    let (world, did, _) = ready();
    let mut after = 0;
    assert_eq!(refused_for(&world, &did, &mut after, 60, refused), 60);
    go(&world, &order(&did, DOWN)).ok();
    rest(&world);
    assert!(sweep_with(&world, after, |_| panic!("a mail during a takedown")).is_empty());
    after += 20 * DAY;
    go(&world, &order(&did, UP)).ok();
    assert_eq!(refused_for(&world, &did, &mut after, 10, refused), 10);
    after += 20 * DAY;
    assert_eq!(refused_for(&world, &did, &mut after, 200, refused), 84 + 1 - 60 - 9);
}

/// Whoever is taken down can't do anything about a thief, so their warning waits, as the time does.
#[test]
fn a_warning_during_a_takedown() {
    let world = World::new();
    let (_, did, stolen) = someone(&world, "alice");
    go(&world, &update(&stolen, MALLORY, "")).ok();
    go(&world, &order(&did, DOWN)).ok();
    for _ in 0..3 {
        assert!(sweep_with(&world, 10 * DAY, |_| panic!("a mail")).is_empty());
    }
    assert_eq!(warning(&world, &did), Some(Warning::new(&did, "alice.pds.test")));
    // It comes while the mail is on its way.
    go(&world, &order(&did, UP)).ok();
    let sent = sweep_with(&world, 0, |question| {
        go(&world, &order(&did, DOWN)).ok();
        answer(&world, question)
    });
    assert_eq!((sent, mark(&world, &did).unwrap().clock), (vec![ALICE.to_string()], Clock::Stands(0)));
    go(&world, &order(&did, UP)).ok();
    assert!(matches!(mark(&world, &did).unwrap().clock, Clock::Runs(_)));
}

/// Without a sender nobody can be warned, and there are no codes either. So the time doesn't begin, or a thief could be done with it when the
/// operator turns mails on.
#[test]
fn a_server_that_sends_no_mail() {
    let world = World::with(|config| config.mail_from = None);
    let (_, did, session) = someone(&world, "alice");
    // Whoever mistypes it twice can go on. The first address is the one that hears of it later.
    for email in [MALLORY, "mallory2@elsewhere.example", "mallory3@elsewhere.example"] {
        go(&world, &update(&session, email, "")).ok();
        assert_eq!(said(&world, &session).0, email);
    }
    let made = mark(&world, &did).unwrap();
    assert_eq!((made.before.as_deref(), &made.clock), (Some(ALICE), &Clock::Due(ALICE.into())));
    assert_eq!(rows(&world, 0, "e/").len(), 2);
    assert!(sweep_with(&world, 100 * DAY, |_| panic!("a mail")).is_empty());
    is_held(&world, &did, &go(&world, &request_reset("mallory3@elsewhere.example")));

    // The next start, with a sender
    let next = World::new();
    let number = world.server.store.account(&did).unwrap();
    assert_eq!(number_of(&next, &someone(&next, "alice").0), number);
    for owner in [0, number] {
        put(&next, owner, rows(&world, owner, "").into_iter().map(|(key, value)| (key.into_bytes(), Some(value))).collect());
    }
    assert_eq!(sweep(&next), [ALICE]);
    assert_eq!(code_in(&last_text(&next)).unwrap().len(), 11);
    assert!(rows(&next, 0, "y/").is_empty());
}

/// Before we write down that a mail went out, the store may take nothing any more. Nobody gets one after the other because of that.
#[test]
fn a_store_that_is_full() {
    let world = World::new();
    let (_, did, stolen) = someone(&world, "alice");
    go(&world, &update(&stolen, MALLORY, "")).ok();
    world.server.store.standin_full(true);
    assert!(sweep(&world).is_empty());
    world.server.store.standin_full(false);
    rest(&world);
    let fill = |question: &Question| {
        world.server.store.standin_full(true);
        answer(&world, question)
    };
    assert_eq!(sweep_with(&world, 0, fill), [ALICE]);
    world.server.store.standin_full(false);
    rest(&world);
    assert!(sweep(&world).is_empty());
    assert_eq!(sweep_with(&world, OVER, |question| answer(&world, question)), [ALICE]);
    assert!(warning(&world, &did).is_none());
}

/// The mail came, and the mail server says so later. What was done meanwhile counts.
#[test]
fn what_happens_while_a_warning_is_on_its_way() {
    let world = World::new();
    let (_, did, stolen) = someone(&world, "alice");
    // The owner uses the code, and then a thief changes the address again. That is another change, which nobody has heard of.
    for answered in [fetched(204, ""), fails(Failure::NoSuchName), fails(Failure::Refused), fails(Failure::Other)] {
        rest(&world);
        go(&world, &update(&stolen, MALLORY, "")).ok();
        let first = mark(&world, &did);
        let sent = sweep_with(&world, 0, |question| {
            go(&world, &update(&stolen, ALICE, &token(&code_of(question)))).ok();
            is_back(&world, &did, &stolen);
            change(&world, &did, |account| account.confirmed = None);
            go(&world, &update(&stolen, MALLORY, "")).ok();
            answered.clone()
        });
        assert_eq!(sent, [ALICE]);
        let second = mark(&world, &did);
        assert!(first != second && second.unwrap().clock == Clock::Due(ALICE.into()));
        assert_eq!(warning(&world, &did), Some(Warning::new(&did, "alice.pds.test")));
        rest(&world);
        assert_eq!(sweep(&world), [ALICE]);
        go(&world, &update(&stolen, ALICE, &token(&code_in(&last_text(&world)).unwrap()))).ok();
        change(&world, &did, |account| account.confirmed = None);
    }
    // Only the code was used, or something else of the account changed.
    rest(&world);
    go(&world, &update(&stolen, MALLORY, "")).ok();
    sweep_with(&world, 0, |question| {
        go(&world, &update(&stolen, ALICE, &token(&code_of(question)))).ok();
        fetched(204, "")
    });
    is_back(&world, &did, &stolen);
    change(&world, &did, |account| account.confirmed = None);
    rest(&world);
    go(&world, &update(&stolen, MALLORY, "")).ok();
    sweep_with(&world, 0, |_| {
        world.server.store.standin_conflicts(3);
        fetched(204, "")
    });
    assert!(matches!(mark(&world, &did).unwrap().clock, Clock::Runs(_)) && warning(&world, &did).is_none());
}

/// Whoever writes down that a warning was heard has read the account's row before, and what somebody else has changed since stays.
#[test]
fn what_changes_right_before_a_warning_counts() {
    let world = World::new();
    let (_, did, stolen) = someone(&world, "alice");
    go(&world, &update(&stolen, MALLORY, "")).ok();
    sweep_with(&world, 0, |_| {
        meanwhile(&world, &Ask::post("com.atproto.server.deactivateAccount", "{}").bearer(&stolen));
        fetched(204, "")
    });
    assert!(read(&world, &did).deactivated.is_some());
    assert!(matches!(mark(&world, &did).unwrap().clock, Clock::Runs(_)) && warning(&world, &did).is_none());
}

/// Only a mail server that can't be reached is a reason not to try the others.
#[test]
fn one_address_that_is_refused_does_not_stop_the_others() {
    let world = World::new();
    for name in ["alice", "bob", "carol"] {
        let (_, _, stolen) = someone(&world, name);
        go(&world, &update(&stolen, &format!("{name}@elsewhere.example"), "")).ok();
    }
    let all = ["alice@example.com", "bob@example.com", "carol@example.com"];
    let mut after = 0;
    for (answered, is_over) in [
        (fails(Failure::Refused), false),
        (fails(Failure::Other), false),
        (fetched(502, ""), false),
        (fails(Failure::Unreachable), true),
        (fails(Failure::Unsent), true),
        (fails(Failure::NoSuchName), false),
    ] {
        after += DAY;
        let sent = sweep_with(&world, after, |_| answered.clone());
        assert_eq!(sent, if is_over { &all[..1] } else { &all[..] });
    }
    assert!(rows(&world, 0, "y/").is_empty());
}

/// Two warnings to one address have a pause between them, which other mails don't make. It only makes the second one later.
#[test]
fn a_pause_does_not_swallow_a_warning() {
    let world = World::new();
    let (_, did, stolen) = someone(&world, "alice");
    // The thief has just seen to it that there is one for everything else.
    for method in [REQUEST_CONFIRMATION, REQUEST_SIGNATURE, REQUEST_DELETION] {
        go(&world, &Ask::poke(method).bearer(&stolen)).ok();
    }
    go(&world, &request_reset(ALICE)).ok();
    robbed(&world, &stolen);
    go(&world, &update(&stolen, ALICE, "")).ok();
    assert_eq!(sweep(&world), [MALLORY]);
    go(&world, &update(&stolen, MALLORY, "")).ok();
    assert!(sweep(&world).is_empty() && warning(&world, &did) == Some(Warning::new(&did, "alice.pds.test")));
    assert_eq!(sweep_with(&world, OVER, |question| answer(&world, question)), [ALICE]);
    // A code for something else has its own.
    go(&world, &request_reset("nobody@example.com")).is(400, "InvalidRequest", "account does not have an email address");
    go(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&stolen)).ok();
    go(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&stolen)).ok();
}

/// More of them than are read at once. If the mail server is away, the others needn't be tried.
#[test]
fn many_warnings() {
    let world = World::new();
    let (_, did, stolen) = someone(&world, "alice");
    go(&world, &update(&stolen, MALLORY, "")).ok();
    let mut account = read(&world, &did);
    for other in 0..230 {
        let did = format!("did:plc:{other}");
        settle_in(&world, &did);
        account.readdressed.as_mut().unwrap().clock = Clock::Due(format!("a{other}@example.com"));
        let number = world.server.store.account(&did).unwrap();
        put(&world, number, vec![(b"a/".to_vec(), Some(account.write()))]);
        put(&world, 0, vec![(format!("y/{number:08x}").into_bytes(), Some(Warning::new(&did, "alice.pds.test").write()))]);
    }
    // What can't be read stays, and stops nobody.
    put(&world, 0, vec![(b"y/nonsense".to_vec(), Some(vec![0])), (b"y/00000020x".to_vec(), Some(vec![0]))]);
    assert_eq!(sweep_with(&world, 0, |_| fails(Failure::Unreachable)), [ALICE]);
    assert_eq!(sweep_with(&world, 0, |_| fails(Failure::Unsent)), ["a0@example.com"]);
    let sent = sweep(&world);
    assert_eq!((sent.len(), sent[0].as_str(), sent[228].as_str()), (229, "a1@example.com", "a229@example.com"));
    rest(&world);
    assert_eq!(sweep_with(&world, OVER, |question| answer(&world, question)), [ALICE, "a0@example.com"]);
    assert_eq!(rows(&world, 0, "y/").len(), 2);
}

/// The clock was a year ahead at the last try, and is right again. The owner hears of it today.
#[test]
fn a_try_by_a_clock_that_was_ahead() {
    let world = World::new();
    let (_, did, stolen) = someone(&world, "alice");
    go(&world, &update(&stolen, MALLORY, "")).ok();
    assert_eq!(sweep_with(&world, 0, |_| Err(Failure::Refused)), [ALICE]);
    assert!(sweep_with(&world, 0, |_| panic!("it isn't due")).is_empty());
    let number = world.server.store.account(&did).unwrap();
    let mut late = warning(&world, &did).unwrap();
    late.next += 365 * DAY;
    put(&world, 0, vec![(rows(&world, 0, "y/").remove(0).0.into_bytes(), Some(late.write()))]);
    assert_eq!(sweep_with(&world, 3 * MINUTE, |question| answer(&world, question)), [ALICE]);
    assert!(warning(&world, &did).is_none());
}
