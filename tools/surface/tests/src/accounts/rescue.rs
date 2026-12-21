//! An owner who has neither the password nor a session, and whose address somebody else has changed: what the operator does then, as DESIGN.md has it under
//! "What an operator can do for the owner".

use super::directory::sign;
use super::held::{free_all, read, tell};
use super::mails::{confirm, mailed, request_reset, reset, rest, someone, update};
use super::sessions::{go, is_revoked, refresh, sign_in};
use super::status::{DOWN, UP, order};
use super::steps::{rows, text};
use crate::world::{Ask, World, now_ms};

const ALICE: &str = "alice@example.com";
/// The owner's, if somebody else reads the mails to the one above
const NEW: &str = "alice@new.example";
const MALLORY: &str = "mallory@elsewhere.example";
const REQUEST_CONFIRMATION: &str = "com.atproto.server.requestEmailConfirmation";
const REQUEST_SIGNATURE: &str = "com.atproto.identity.requestPlcOperationSignature";
const REQUEST_DELETION: &str = "com.atproto.server.requestAccountDelete";

pub fn set_password(did: &str, password: &str) -> Ask {
    Ask::post("com.atproto.admin.updateAccountPassword", &format!(r#"{{"did":"{did}","password":"{password}"}}"#)).admin()
}

fn set_email(did: &str, email: &str) -> Ask {
    Ask::post("com.atproto.admin.updateAccountEmail", &format!(r#"{{"account":"{did}","email":"{email}"}}"#)).admin()
}

fn rename(session: &str, name: &str) -> Ask {
    Ask::post("com.atproto.identity.updateHandle", &format!(r#"{{"handle":"{name}.pds.test"}}"#)).bearer(session)
}

/// How far the thief has come.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Since {
    /// The mail about it hasn't gone out yet.
    Now,
    Days,
    /// The 72 hours are over, and they have made the account theirs, as its owner would.
    Over,
    /// They changed no address, as they read the mails to the owner's. So the account was never held, and it is theirs just as much.
    Mailbox,
}

impl Since {
    /// Where the mails go that they read, and which address the operator gives the account.
    fn addresses(self) -> (&'static str, &'static str) {
        if self == Since::Mailbox { (ALICE, NEW) } else { (MALLORY, ALICE) }
    }

    fn is_held(self) -> bool {
        matches!(self, Since::Now | Since::Days)
    }
}

/// The thief's credentials, and the codes in their mailbox.
struct Loot {
    sessions: Vec<(String, String)>,
    passwords: Vec<String>,
    reset: Option<String>,
    codes: Vec<String>,
}

fn steal(world: &World, did: &str, stolen: (String, String), since: Since) -> Loot {
    let mut loot = Loot { sessions: vec![stolen.clone()], passwords: vec!["alice-pass".into()], reset: None, codes: Vec::new() };
    let mut session = stolen.0;
    let mailbox = since.addresses().0;
    if since != Since::Mailbox {
        go(world, &update(&session, MALLORY, "")).ok();
    }
    go(world, &rename(&session, "mallory")).ok();
    let mut app = |session: &str, name: &str| {
        let made = go(world, &Ask::post("com.atproto.server.createAppPassword", &format!(r#"{{"name":"{name}"}}"#)).bearer(session)).ok().at("password");
        let signed_in = go(world, &sign_in("mallory.pds.test", &made)).ok();
        loot.sessions.push((signed_in.at("accessJwt"), signed_in.at("refreshJwt")));
        loot.passwords.push(made);
    };
    app(&session, "phone");
    if since == Since::Days {
        tell(world, did);
    }
    if !since.is_held() {
        free_all(world);
        go(world, &request_reset(mailbox)).ok();
        go(world, &reset(&mailed(world, "password reset"), "mallory-pass")).ok();
        session = go(world, &sign_in(mailbox, "mallory-pass")).ok().at("accessJwt");
        app(&session, "laptop");
        go(world, &update(&session, mailbox, r#","emailAuthFactor":true"#)).ok();
        go(world, &sign_in(mailbox, "mallory-pass")).is(401, "AuthFactorTokenRequired", "A sign in code has been sent to your email address");
        loot.codes.push(mailed(world, "sign-in"));
        for (method, what) in [(REQUEST_SIGNATURE, "PLC update"), (REQUEST_DELETION, "account deletion"), ("com.atproto.server.requestEmailUpdate", "email update")] {
            go(world, &Ask::poke(method).bearer(&session)).ok();
            loot.codes.push(mailed(world, what));
        }
        rest(world);
        go(world, &request_reset(mailbox)).ok();
        loot.reset = Some(mailed(world, "password reset"));
        loot.sessions.push((session, String::new()));
        loot.passwords.push("mallory-pass".into());
    }
    loot
}

/// The code in the last mail to this address about this, among those that came behind the first so many.
fn letter(world: &World, mailbox: &str, what: &str, seen: usize) -> Option<String> {
    let net = world.net.lock().unwrap();
    let mail = net.mails[seen..].iter().rfind(|mail| text(mail, "to") == mailbox && text(mail, "subject").contains(what))?;
    Some(text(mail, "subject").rsplit(' ').next().unwrap().to_string())
}

/// What the thief does in the moment between two steps of the operator's, with all that they have and whatever comes to their mailbox: a new password, sessions, also
/// during a takedown, another address, and an operation for the DID. What they get by it goes to the rest of the loot. Whether they got a new password, how many
/// sessions, and whether they have an operation.
fn strike(world: &World, did: &str, mailbox: &str, loot: &mut Loot) -> (bool, usize, bool) {
    let seen = || world.net.lock().unwrap().mails.len();
    rest(world);
    let before = seen();
    go(world, &request_reset(mailbox));
    // None comes if the last one is still good.
    loot.reset = letter(world, mailbox, "password reset", before).or(loot.reset.take());
    let password = format!("mallory-pass-{before}");
    let is_theirs = loot.reset.as_ref().is_some_and(|code| go(world, &reset(code, &password)).status == 200);
    if is_theirs {
        loot.passwords.push(password);
    }
    let mut count = 0;
    for password in &loot.passwords {
        let enter = |code: &str| {
            let body = format!(r#"{{"identifier":"{did}","password":"{password}","authFactorToken":"{code}","allowTakendown":true}}"#);
            go(world, &Ask::post("com.atproto.server.createSession", &body))
        };
        rest(world);
        let before = seen();
        let mut reply = enter("");
        loot.codes.extend(letter(world, mailbox, "sign-in", before));
        for code in &loot.codes {
            if reply.status != 200 && ["AuthFactorTokenRequired", "InvalidToken"].contains(&reply.at("error").as_str()) {
                reply = enter(code);
            }
        }
        if reply.status == 200 {
            count += 1;
            loot.sessions.push((reply.at("accessJwt"), reply.at("refreshJwt")));
        }
    }
    let mut has_operation = false;
    for (access, _) in &loot.sessions {
        go(world, &update(access, MALLORY, ""));
        rest(world);
        let before = seen();
        go(world, &Ask::poke(REQUEST_SIGNATURE).bearer(access));
        loot.codes.extend(letter(world, mailbox, "PLC update", before));
        for code in &loot.codes {
            has_operation |= go(world, &sign(access, code, "")).status == 200;
        }
    }
    (is_theirs, count, has_operation)
}

/// Nothing that the thief has gets anywhere.
fn is_useless(world: &World, did: &str, mailbox: &str, loot: &Loot) {
    for (access, second) in &loot.sessions {
        for ask in [update(access, "mallory2@elsewhere.example", ""), Ask::poke(REQUEST_CONFIRMATION).bearer(access), Ask::poke(REQUEST_SIGNATURE).bearer(access), rename(access, "mallory3")] {
            let reply = go(world, &ask);
            assert!((400..=401).contains(&reply.status), "{}", reply.text());
        }
        if !second.is_empty() {
            is_revoked(&go(world, &refresh(second)));
        }
        for code in &loot.codes {
            assert!((400..=401).contains(&go(world, &sign(access, code, "")).status));
        }
    }
    for password in &loot.passwords {
        for name in [did, "mallory.pds.test", ALICE, MALLORY] {
            go(world, &sign_in(name, password)).is(401, "AuthenticationRequired", "Invalid identifier or password");
        }
    }
    if let Some(code) = &loot.reset {
        go(world, &reset(code, "mallory-pass-2")).is(400, "InvalidToken", "Token is invalid");
    }
    go(world, &request_reset(mailbox)).is(400, "InvalidRequest", "account does not have an email address");
}

#[test]
fn what_the_operator_does_for_the_owner() {
    for since in [Since::Now, Since::Days, Since::Over, Since::Mailbox] {
        // Without a takedown the thief must not get to anything in between.
        for is_down in [true, false] {
            let world = World::new();
            let (made, did, _) = someone(&world, "alice");
            let mut loot = steal(&world, &did, (made.at("accessJwt"), made.at("refreshJwt")), since);
            let (mailbox, owners) = since.addresses();
            let has_address = |world: &World| read(world, &did).email.as_deref() == Some(owners);

            if is_down {
                go(&world, &order(&did, DOWN)).ok();
                // This alone doesn't keep out whoever reads the mails.
                let (is_theirs, _, has_operation) = strike(&world, &did, mailbox, &mut loot);
                assert_eq!((is_theirs, has_operation), (!since.is_held(), !since.is_held()), "{since:?}");
                go(&world, &set_email(&did, owners)).ok();
                let (is_theirs, sessions, has_operation) = strike(&world, &did, mailbox, &mut loot);
                assert!(!is_theirs && sessions > 0 && !has_operation && has_address(&world), "{since:?}");
                go(&world, &set_password(&did, "from-the-operator")).ok();
                assert_eq!(strike(&world, &did, mailbox, &mut loot), (false, 0, false), "{since:?}");
                go(&world, &order(&did, UP)).ok();
                assert_eq!(strike(&world, &did, mailbox, &mut loot), (false, 0, false), "{since:?}");
            } else {
                go(&world, &set_password(&did, "from-the-operator")).ok();
                // That isn't enough: a new password doesn't say whose the address is.
                assert_eq!(read(&world, &did).held(now_ms()).is_some(), since.is_held());
                go(&world, &set_email(&did, owners)).ok();
            }

            let account = read(&world, &did);
            assert!(account.readdressed.is_none() && account.confirmed.is_none() && !account.wants_code && account.takedown.is_none() && has_address(&world));
            // A session that the thief had until the last step may have caused a mail with a code, but that one went to the owner.
            let number = world.server.store.account(&did).unwrap();
            assert!((is_down || rows(&world, number, "m/").is_empty()) && rows(&world, number, "w/").is_empty() && rows(&world, 0, "y/").is_empty());
            is_useless(&world, &did, mailbox, &loot);

            // The owner signs in with the address, confirms it, takes a password of their own and has the name back.
            let session = go(&world, &sign_in(owners, "from-the-operator")).ok().at("accessJwt");
            rest(&world);
            go(&world, &Ask::poke(REQUEST_CONFIRMATION).bearer(&session)).ok();
            go(&world, &confirm(&session, owners, &mailed(&world, "email confirmation"))).ok();
            go(&world, &update(&session, "alice2@example.com", "")).is(400, "TokenRequired", "confirmation token required");
            go(&world, &request_reset(owners)).ok();
            go(&world, &reset(&mailed(&world, "password reset"), "owners-pass")).ok();
            let session = go(&world, &sign_in(owners, "owners-pass")).ok().at("accessJwt");
            go(&world, &rename(&session, "alice")).ok();
            // And the account isn't held, so they could also move it. If the thief has just asked for that code, it is the owner who has it.
            go(&world, &Ask::poke(REQUEST_SIGNATURE).bearer(&session)).ok();
            go(&world, &sign(&session, &letter(&world, owners, "PLC update", 0).unwrap(), "")).ok();
            is_useless(&world, &did, mailbox, &loot);
        }
    }
}

/// During a takedown a new password by mail still works. So as long as the thief reads what comes to the account's address, the last password is theirs.
#[test]
fn the_password_first_is_the_wrong_order_during_a_takedown() {
    for since in [Since::Over, Since::Mailbox] {
        let world = World::new();
        let (made, did, _) = someone(&world, "alice");
        let mut loot = steal(&world, &did, (made.at("accessJwt"), made.at("refreshJwt")), since);
        let (mailbox, owners) = since.addresses();
        go(&world, &order(&did, DOWN)).ok();
        go(&world, &set_password(&did, "from-the-operator")).ok();
        assert_eq!(strike(&world, &did, mailbox, &mut loot), (true, 1, true), "{since:?}");
        go(&world, &set_email(&did, owners)).ok();
        go(&world, &order(&did, UP)).ok();
        let theirs = loot.passwords.last().unwrap();
        go(&world, &sign_in(owners, "from-the-operator")).is(401, "AuthenticationRequired", "Invalid identifier or password");
        go(&world, &sign_in(&did, theirs)).ok();
        // Once more, now that the address is another one
        go(&world, &set_password(&did, "from-the-operator")).ok();
        go(&world, &sign_in(owners, "from-the-operator")).ok();
        is_useless(&world, &did, mailbox, &loot);
    }
}

/// And without a takedown the address first is no help: the thief's session goes on, and as the address isn't confirmed it is enough to change it again.
#[test]
fn the_address_first_is_the_wrong_order_without_a_takedown() {
    let world = World::new();
    let (_, did, stolen) = someone(&world, "alice");
    go(&world, &update(&stolen, MALLORY, "")).ok();
    go(&world, &set_email(&did, ALICE)).ok();
    go(&world, &update(&stolen, "mallory2@elsewhere.example", "")).ok();
    go(&world, &set_password(&did, "from-the-operator")).ok();
    assert_eq!(read(&world, &did).email.as_deref(), Some("mallory2@elsewhere.example"));
    // It can be done again, now that the session has ended.
    go(&world, &update(&stolen, MALLORY, "")).is(400, "ExpiredToken", "Token has been revoked");
    go(&world, &set_email(&did, ALICE)).ok();
    go(&world, &sign_in(ALICE, "from-the-operator")).ok();
}

/// The address from before is the account's for 72 hours, and after that somebody else may have it.
#[test]
fn an_address_that_is_somebody_elses_by_now() {
    let world = World::new();
    let (_, did, stolen) = someone(&world, "alice");
    go(&world, &update(&stolen, MALLORY, "")).ok();
    free_all(&world);
    let body = format!(r#"{{"handle":"carol.pds.test","email":"{ALICE}","password":"carol-pass"}}"#);
    go(&world, &Ask::post("com.atproto.server.createAccount", &body)).ok();
    go(&world, &set_password(&did, "from-the-operator")).ok();
    go(&world, &set_email(&did, ALICE)).is(400, "InvalidRequest", "This email address is already in use, please use a different email.");
    go(&world, &set_email(&did, "alice2@example.com")).ok();
    go(&world, &sign_in("alice2@example.com", "from-the-operator")).ok();
}
