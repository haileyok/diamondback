//! YubiKeys as the second factor: every way in to an account that has one, and what somebody can do who has only a part of what it takes. `cloud` stands in for YubiCloud, and nothing here goes to the real one.
//! The passwords are hashed by `quick_hash`.

pub mod cloud;

use crate::accounts::mails::{mailed, rest};
use crate::accounts::sessions::app_password;
use crate::accounts::steps::{Act, Stop, Walk, change, give, put, quick_hash, row, rows, walk, walk_job};
use crate::oauth::list;
use crate::oauth::pages::{allow_as, code_in, fields, names, says, tags};
use crate::oauth::pushes::{APP, body, form, publish, push};
use crate::oauth::tokens::{Login, exchange, login_with, new_verifier, refresh as renew_app, request_uri};
use crate::world::{Ask, Reply, World, now_ms};
use cloud::{Key, Lie};
use server::{OAUTH, OPERATOR, Route, Step, YubiKey, YubiKeys, Yubico};
use store::Reads;

pub const PATH: &str = "/account/yubikeys";
pub const ADD: &str = "/account/yubikeys/add";
pub const REMOVE: &str = "/account/yubikeys/remove";
const SIGN_IN: &str = "com.atproto.server.createSession";
const TOUCH: &str = "This account needs its YubiKey too. Click into the field for the code, and touch the key.";
const WRONG: &str = "Token is invalid. That wasn't a code of a YubiKey that this account has. Empty the field, and touch the key once more.";
const USED: &str = "Token is invalid. That code was used before, and each is good once. Empty the field, and touch the key once more.";
const SILENT: &str = "Your YubiKey couldn't be checked just now, as Yubico gave no answer that counts. Try again in a moment, with a new touch.";
const UNSET: &str = "This account needs its YubiKey, and this server can't check one at the moment. Only its operator can change that.";
const LOCKED: &str = "There were too many wrong codes. Wait 15 minutes, and then touch your YubiKey again.";
const TOO_OLD: &str = "This page is too old. Open it again.";
const MINUTE: u64 = 60 * 1000;

pub fn yubico() -> Option<Yubico> {
    Some(Yubico { id: cloud::ID.to_string(), key: cloud::SECRET.to_vec() })
}

/// Alice and Bob, and nobody has a key.
fn world() -> World {
    let world = World::with(|config| (config.has_oauth, config.yubico) = (true, yubico()));
    publish(&world, APP);
    for name in ["alice", "bob"] {
        crate::oauth::pages::account(&world, name);
    }
    world
}

/// The same, and Alice has this key.
fn with_key() -> (World, Key) {
    let world = world();
    let mut key = new_key(&world, 1);
    let page = shown(&world, "alice", "");
    let added = add(&world, &ticket(&page), &key.touch(), "at home");
    says(&added, 200, "That YubiKey is good from now on, and your password alone lets nobody in any more. All apps and browsers were signed out. Sign in there once more, with a touch.");
    (world, key)
}

pub fn new_key(world: &World, number: u8) -> Key {
    let key = Key::new(number);
    world.net.lock().unwrap().yubico.knows(&key);
    key
}

fn lie(world: &World, lie: Option<Lie>) {
    world.net.lock().unwrap().yubico.lie = lie;
}

/// How often Yubico was asked.
fn asked(world: &World) -> usize {
    world.net.lock().unwrap().yubico.asked
}

/// Without a sign-in
fn owner(world: &World) -> Vec<u8> {
    row(world, 0, b"h/alice.pds.test").unwrap()
}

fn number(world: &World) -> u32 {
    u32::from_be_bytes(owner(world)[..4].try_into().unwrap())
}

fn did(world: &World) -> String {
    String::from_utf8(owner(world)[4..].to_vec()).unwrap()
}

fn keys_of(world: &World) -> Vec<YubiKey> {
    row(world, number(world), b"y/").map_or(Vec::new(), |row| YubiKeys::read(&row).unwrap().0)
}

// ---- What somebody sends

fn sign_in(password: &str, code: &str) -> Ask {
    Ask::post(SIGN_IN, &format!(r#"{{"identifier":"alice.pds.test","password":"{password}","authFactorToken":"{code}"}}"#))
}

fn go(world: &World, ask: &Ask) -> Reply {
    walk(world, ask, |_, _| Act::Go).reply
}

fn enter(world: &World, code: &str) -> Reply {
    go(world, &sign_in("alice-pass", code))
}

/// Alice lets in an app, by a touch.
fn login_with_touch(world: &World, touch: &str) -> Login {
    let verifier = new_verifier();
    let uri = request_uri(world, APP, "atproto", &verifier);
    let pairs = [("client_id", APP), ("request_uri", &uri), ("identifier", "alice.pds.test"), ("password", "alice-pass"), ("touch", touch), ("answer", "allow")];
    let answer = walk_job(world, &mut filled("/oauth/authorize", &pairs).job_of(&OAUTH[2]), |_, _| Act::Go).reply;
    Login { client: APP.into(), code: code_in(&answer), verifier }
}

fn from(mut ask: Ask, ip: &str) -> Ask {
    ask.ip = ip.into();
    ask
}

fn refresh(token: &str) -> Ask {
    Ask::poke("com.atproto.server.refreshSession").bearer(token)
}

fn route(path: &str, is_form: bool) -> &'static Route {
    OAUTH.iter().filter(|route| route.nsid == path).nth(usize::from(is_form && [PATH, list::PATH].contains(&path))).expect("no such page")
}

/// A form as our own page sends it.
fn filled(path: &str, pairs: &[(&str, &str)]) -> Ask {
    let mut ask = Ask::post(path, &form(pairs));
    ask.headers = vec![("Content-Type".into(), "application/x-www-form-urlencoded".into()), ("Origin".into(), "https://pds.test".into())];
    ask
}

fn send(world: &World, path: &str, pairs: &[(&str, &str)]) -> Walk {
    walk_job(world, &mut filled(path, pairs).job_of(route(path, true)), |_, _| Act::Go)
}

/// The page with somebody's keys.
pub fn shown(world: &World, name: &str, touch: &str) -> Reply {
    shown_to(world, &format!("{name}.pds.test"), &format!("{name}-pass"), touch)
}

pub fn shown_to(world: &World, identifier: &str, password: &str, touch: &str) -> Reply {
    send(world, PATH, &[("identifier", identifier), ("password", password), ("touch", touch)]).reply
}

pub fn ticket(page: &Reply) -> String {
    let found = fields(page).into_iter().find(|field| field.0 == "ticket");
    found.unwrap_or_else(|| panic!("no ticket: {}", page.text())).1
}

pub fn add(world: &World, ticket: &str, touch: &str, name: &str) -> Reply {
    send(world, ADD, &[("ticket", ticket), ("name", name), ("touch", touch)]).reply
}

pub fn remove(world: &World, ticket: &str, key: &Key) -> Reply {
    send(world, REMOVE, &[("ticket", ticket), ("key", &key.id)]).reply
}

fn operator(world: &World, ask: Ask) -> Reply {
    let route = OPERATOR.iter().find(|route| route.nsid == ask.nsid).unwrap();
    walk_job(world, &mut ask.admin().job_of(route), |_, _| Act::Go).reply
}

// ---- createSession

#[test]
fn the_password_alone_is_not_enough() {
    let (world, mut key) = with_key();
    // It wants a code from a mail too, but whoever has a key needs none.
    change(&world, &did(&world), |account| (account.confirmed, account.wants_code) = (Some(1), true));
    let before = (asked(&world), rows(&world, number(&world), "s/").len());
    for code in ["", " "] {
        enter(&world, code).is(401, "AuthFactorTokenRequired", TOUCH);
    }
    assert_eq!((asked(&world), rows(&world, number(&world), "s/").len()), before);
    let otp = key.touch();
    let session = enter(&world, &otp).ok();
    assert_eq!(go(&world, &Ask::get("com.atproto.server.getSession", "").bearer(&session.at("accessJwt"))).ok().at("did"), did(&world));
    go(&world, &refresh(&session.at("refreshJwt"))).ok();
    assert!(world.net.lock().unwrap().mails.is_empty());
    // As a phone writes it
    let otp = key.touch();
    enter(&world, &format!(" {}\\n", otp.to_uppercase())).ok();
    // Bob has none, and nobody asks him for one.
    go(&world, &Ask::post(SIGN_IN, r#"{"identifier":"bob.pds.test","password":"bob-pass"}"#)).ok();
}

#[test]
fn a_code_is_good_once() {
    let (world, mut key) = with_key();
    let (first, second) = (key.touch(), key.touch());
    enter(&world, &second).ok();
    enter(&world, &second).is(400, "InvalidToken", USED);
    // An older one that was never used here is no better.
    enter(&world, &first).is(400, "InvalidToken", USED);
    // Not even if Yubico takes it for new.
    lie(&world, Some(Lie::AllNew));
    for otp in [&second, &first] {
        enter(&world, otp).is(400, "InvalidToken", USED);
    }
    enter(&world, &key.touch()).ok();
    lie(&world, None);
    // The next time it is plugged in the touches are counted from the beginning.
    key.counters = (2, 0);
    enter(&world, &key.touch()).ok();
}

/// Two sign-ins with one code at the same moment, while Yubico says of each that it is new.
#[test]
fn of_two_at_once_one_gets_in() {
    let (world, mut key) = with_key();
    lie(&world, Some(Lie::AllNew));
    let ask = sign_in("alice-pass", &key.touch());
    let mut jobs = [ask.job(), ask.job(), ask.job()];
    let mut questions = Vec::new();
    for job in &mut jobs {
        questions.push(loop {
            match world.run(job, Reads::Wait) {
                step @ Step::Fetch(_) => break step,
                step => drop(give(&world, job, step, Act::Go)),
            }
        });
    }
    // All have an answer in hand that lets them in.
    for (job, question) in jobs.iter_mut().zip(questions) {
        give(&world, job, question, Act::Go);
    }
    let [mut first, mut second, mut third] = jobs;
    walk_job(&world, &mut first, |_, _| Act::Go).reply.ok();
    let sessions = rows(&world, number(&world), "s/");
    for job in [&mut second, &mut third] {
        walk_job(&world, job, |_, _| Act::Go).reply.is(400, "InvalidToken", USED);
    }
    assert_eq!(rows(&world, number(&world), "s/"), sessions);
}

#[test]
fn an_answer_that_cannot_be_trusted() {
    let (world, mut key) = with_key();
    let sessions = rows(&world, number(&world), "s/").len();
    let lies = [
        Lie::Forged, Lie::Unsigned, Lie::Nonce, Lie::NoNonce, Lie::Code, Lie::Last, Lie::Silence, Lie::Broken, Lie::Says("BACKEND_ERROR"), Lie::Says("NOT_ENOUGH_ANSWERS"),
        Lie::Says("NO_SUCH_CLIENT"), Lie::Says("OPERATION_NOT_ALLOWED"), Lie::Says("whatever"),
    ];
    // More of them than wrong codes that anybody may send
    assert!(lies.len() > 10);
    for one in lies {
        lie(&world, Some(one.clone()));
        let reply = enter(&world, &key.touch());
        assert_eq!((reply.status, reply.at("error"), reply.at("message")), (503, "SecondFactorUnavailable".into(), SILENT.into()), "{one:?}");
    }
    assert_eq!(rows(&world, number(&world), "s/").len(), sessions);
    lie(&world, None);
    enter(&world, &key.touch()).ok();
    // It says so itself.
    for (says, status) in [("BAD_OTP", WRONG), ("REPLAYED_OTP", USED), ("REPLAYED_REQUEST", USED)] {
        lie(&world, Some(Lie::Says(says)));
        enter(&world, &key.touch()).is(400, "InvalidToken", status);
    }
}

/// Yubico may answer after so long that everybody has given up.
#[test]
fn a_question_has_an_end() {
    let (world, mut key) = with_key();
    let ask = sign_in("alice-pass", &key.touch());
    let walked = walk(&world, &ask, |_, stop| match stop {
        Stop::Fetch(question) => {
            assert!(question.timeout_ms <= 6000 && question.redirects == 0 && question.most <= 4096 && !question.is_post);
            assert!(question.headers.is_empty());
            Act::Answer(Err(server::Failure::Other))
        }
        _ => Act::Go,
    });
    walked.reply.is(503, "SecondFactorUnavailable", SILENT);
    assert_eq!(walked.names(), ["check", "GET api.yubico.com"]);
}

#[test]
fn a_key_of_somebody_else() {
    let (world, mut key) = with_key();
    // Yubico knows this one, and so does Bob.
    let mut other = new_key(&world, 2);
    let page = shown(&world, "bob", "");
    add(&world, &ticket(&page), &other.touch(), "");
    let before = asked(&world);
    let otp = key.touch();
    let mixed = otp[..12].to_string() + &other.touch()[12..];
    for code in [&other.touch(), "123456", "AAAAA-AAAAA", &otp[1..], &("c".to_string() + &otp)] {
        enter(&world, code).is(400, "InvalidToken", WRONG);
    }
    // It isn't even asked about those.
    assert_eq!(asked(&world), before);
    enter(&world, &mixed).is(400, "InvalidToken", WRONG);
    assert_eq!(asked(&world), before + 1);
    enter(&world, &otp).ok();
}

/// Whoever hasn't the password hears nothing of a key, and does nothing to it.
#[test]
fn without_the_password() {
    let (world, mut key) = with_key();
    let before = asked(&world);
    let otp = key.touch();
    let heard = |name: &str, code: &str| {
        let ask = Ask::post(SIGN_IN, &format!(r#"{{"identifier":"{name}.pds.test","password":"a guess","authFactorToken":"{code}"}}"#));
        let walked = walk(&world, &from(ask, "192.0.2.9"), |_, _| Act::Go);
        (walked.names(), walked.reply.status, walked.reply.text())
    };
    for code in ["", "x", &otp] {
        let with = heard("alice", code);
        assert_eq!(with, heard("bob", code));
        assert_eq!((with.1, with.2.contains("Invalid identifier or password")), (401, true));
    }
    let page = |name: &str| {
        let identifier = format!("{name}.pds.test");
        let reply = send(&world, PATH, &[("identifier", &identifier), ("password", "a guess"), ("touch", "")]).reply;
        (reply.status, reply.text().replace(name, ""))
    };
    assert_eq!(page("alice"), page("bob"));
    for _ in 0..20 {
        heard("alice", "wrong");
    }
    assert_eq!(asked(&world), before);
    enter(&world, &otp).ok();
}

#[test]
fn ten_wrong_codes() {
    let (world, mut key) = with_key();
    let thief = |code: &str| go(&world, &from(sign_in("alice-pass", code), "192.0.2.66"));
    for _ in 0..10 {
        thief("wrong").is(400, "InvalidToken", WRONG);
    }
    // Then not even a right one helps, and Yubico isn't asked.
    let before = asked(&world);
    let otp = key.touch();
    for code in ["wrong", &otp] {
        let reply = thief(code);
        assert_eq!((reply.status, reply.at("error"), reply.at("message")), (429, "RateLimitExceeded".into(), LOCKED.into()));
    }
    assert_eq!(asked(&world), before);
    // The owner, at another address, can sign in all the while, and so can Bob from there.
    enter(&world, &otp).ok();
    go(&world, &from(Ask::post(SIGN_IN, r#"{"identifier":"bob.pds.test","password":"bob-pass"}"#), "192.0.2.66")).ok();
    // Missing ones and those that Yubico says nothing of don't count.
    lie(&world, Some(Lie::Silence));
    for _ in 0..12 {
        enter(&world, "").is(401, "AuthFactorTokenRequired", TOUCH);
        assert_eq!(enter(&world, &key.touch()).status, 503);
    }
    lie(&world, None);
    enter(&world, &key.touch()).ok();
}

#[test]
fn an_app_password_needs_no_touch() {
    let (world, _) = with_key();
    app_password(&world, &did(&world), "phone", "phone-pass", false);
    let before = asked(&world);
    let session = go(&world, &sign_in("phone-pass", "")).ok();
    go(&world, &refresh(&session.at("refreshJwt"))).ok();
    assert_eq!(asked(&world), before);
}

/// Somebody signs in with the password alone while the owner registers the first key.
#[test]
fn a_key_that_comes_during_a_sign_in() {
    let world = world();
    let mut key = new_key(&world, 1);
    let page = shown(&world, "alice", "");
    let mut otp = Some(key.touch());
    let walked = walk(&world, &sign_in("alice-pass", ""), |_, stop| {
        if matches!(stop, Stop::Check(_)) && let Some(otp) = otp.take() {
            assert_eq!(add(&world, &ticket(&page), &otp, "").status, 200);
        }
        Act::Go
    });
    assert!(otp.is_none());
    walked.reply.is(401, "AuthFactorTokenRequired", TOUCH);
    // One key more changes nothing for somebody who has their answer already, and both are there afterwards.
    let page = shown(&world, "alice", &key.touch());
    let mut second = new_key(&world, 2);
    assert_eq!(add(&world, &ticket(&page), &second.touch(), "").status, 200);
    enter(&world, &second.touch()).ok();
    enter(&world, &key.touch()).ok();
    assert_eq!(keys_of(&world).len(), 2);
}

// ---- What is there when the operator changes something

#[test]
fn without_the_settings() {
    let (mut world, mut key) = with_key();
    app_password(&world, &did(&world), "phone", "phone-pass", false);
    let session = enter(&world, &key.touch()).ok();
    world.restart(|config| config.has_oauth = true);
    publish(&world, APP);
    world.net.lock().unwrap().yubico.knows(&key);
    for code in [String::new(), key.touch(), "wrong".into()] {
        let reply = enter(&world, &code);
        assert_eq!((reply.status, reply.at("error"), reply.at("message")), (503, "SecondFactorUnavailable".into(), UNSET.into()));
    }
    let uri = request_uri(&world, APP, "atproto", &new_verifier());
    says(&allow_as(&world, APP, &uri, "alice.pds.test", "alice-pass"), 503, UNSET);
    says(&list::seen_from(&world, "192.0.2.1", "alice.pds.test", "alice-pass", ""), 503, UNSET);
    // Nobody hears that who hasn't the password.
    go(&world, &sign_in("a guess", "")).is(401, "AuthenticationRequired", "Invalid identifier or password");
    // The page for the keys has no form, and nothing that was made before is good there.
    let page = walk_job(&world, &mut Ask::get(PATH, "").job_of(route(PATH, false)), |_, _| Act::Go).reply;
    for page in [page, shown(&world, "alice", "")] {
        says(&page, 200, "This server has no YubiKeys. Its operator can change that.");
        assert!(!page.text().contains("<form"));
    }
    assert_eq!(send(&world, ADD, &[("ticket", "x"), ("touch", &key.touch())]).reply.status, 400);
    assert_eq!(asked(&world), 0);
    // What is there goes on.
    go(&world, &refresh(&session.at("refreshJwt"))).ok();
    go(&world, &sign_in("phone-pass", "")).ok();
    go(&world, &Ask::post(SIGN_IN, r#"{"identifier":"bob.pds.test","password":"bob-pass"}"#)).ok();

    // And with the settings all is as before.
    let used = keys_of(&world);
    world.restart(|config| config.yubico = yubico());
    world.net.lock().unwrap().yubico.knows(&key);
    assert_eq!((used.len(), keys_of(&world)), (1, used));
    enter(&world, "").is(401, "AuthFactorTokenRequired", TOUCH);
    enter(&world, &key.touch()).ok();
}

/// A row that can't be read, or is gone while the password's says that there are keys, must not look like no keys.
#[test]
fn rows_that_are_damaged() {
    for damage in [Some(b"x".to_vec()), Some(YubiKeys(Vec::new()).write()), None] {
        let (world, mut key) = with_key();
        put(&world, number(&world), vec![(b"y/".to_vec(), damage)]);
        for code in [String::new(), key.touch()] {
            assert_eq!(enter(&world, &code).status, 500);
        }
        // Whoever doesn't know the password doesn't hear of that.
        go(&world, &sign_in("a guess", "")).is(401, "AuthenticationRequired", "Invalid identifier or password");
        let about = operator(&world, Ask::get("/operator/yubikeys", "account=alice.pds.test")).ok();
        assert_eq!((about.at("accounts/0/unreadable"), about.has("accounts/0/keys/0")), ("true".into(), false));
        assert_eq!(operator(&world, Ask::post("/operator/yubikeys/remove", r#"{"account":"alice.pds.test"}"#)).ok().at("left"), "0");
        enter(&world, "").ok();
    }
    // Nor one that the password's says nothing of
    let (world, _) = with_key();
    let stored = row(&world, number(&world), b"p/").unwrap();
    put(&world, number(&world), vec![(b"p/".to_vec(), Some(stored.strip_prefix(b"yubikey:").unwrap().to_vec()))]);
    enter(&world, "").is(401, "AuthFactorTokenRequired", TOUCH);
}

/// A program from before there were YubiKeys compares a password with the whole row, and must not let anybody in by it.
#[test]
fn an_older_program_lets_nobody_in() {
    let salt = [7; 16];
    let stored = password::hash_password(b"alice-pass", &salt);
    assert!(password::verify_password(b"alice-pass", &stored));
    assert!(!password::verify_password(b"alice-pass", &format!("yubikey:{stored}")));
    let (world, mut key) = with_key();
    assert!(row(&world, number(&world), b"p/").unwrap().starts_with(b"yubikey:"));
    // Without a key the row is again what such a program knows.
    let page = shown(&world, "alice", &key.touch());
    remove(&world, &ticket(&page), &key);
    assert!(!row(&world, number(&world), b"p/").unwrap().starts_with(b"yubikey:"));
    enter(&world, "").ok();
}

/// The operator goes back to a program from before there were YubiKeys, and somebody who reads the owner's mails gets a new password there. All that they have got by it ends at the first start here.
#[test]
fn what_an_older_program_let_in_ends_here() {
    let (world, mut key) = with_key();
    let (did, alice, bob) = (did(&world), number(&world), u32::from_be_bytes(row(&world, 0, b"h/bob.pds.test").unwrap()[..4].try_into().unwrap()));
    app_password(&world, &did, "phone", "phone-pass", false);
    let session = enter(&world, &key.touch()).ok();
    let app = exchange(&world, &login_with_touch(&world, &key.touch())).ok();
    let waiting = login_with_touch(&world, &key.touch());
    let page = shown(&world, "alice", &key.touch());
    go(&world, &Ask::poke("com.atproto.server.requestAccountDelete").bearer(&session.at("accessJwt"))).ok();
    // With the mark there was no new password, so nothing ends, and nothing is written.
    let all = |world: &World| [0, alice, bob].map(|owner| rows(world, owner, ""));
    let before = all(&world);
    server::mend_yubikeys(&world.server).unwrap();
    assert!(all(&world) == before);
    go(&world, &refresh(&session.at("refreshJwt"))).ok();

    // As that program writes it. The epoch goes up there too, so all these are from after that.
    let older = |world: &World| {
        let stored = quick_hash("the thief's", &[7; 16]);
        put(world, alice, vec![(b"p/".to_vec(), Some(stored.into_bytes()))]);
    };
    older(&world);
    let his = rows(&world, bob, "");
    server::mend_yubikeys(&world.server).unwrap();
    assert_eq!(go(&world, &refresh(&session.at("refreshJwt"))).status, 400);
    assert_ne!(go(&world, &Ask::get("com.atproto.server.getSession", "").bearer(&session.at("accessJwt"))).status, 200);
    assert_eq!((renew_app(&world, &app.at("refresh_token")).status, exchange(&world, &waiting).status), (400, 400));
    says(&remove(&world, &ticket(&page), &key), 400, TOO_OLD);
    go(&world, &sign_in("phone-pass", "")).is(401, "AuthenticationRequired", "Invalid identifier or password");
    for left in ["w/", "q/", "m/"] {
        assert!(rows(&world, alice, left).is_empty(), "{left}");
    }
    // Others hear nothing of it, and the mark is back.
    assert!(rows(&world, bob, "") == his && row(&world, alice, b"p/").unwrap().starts_with(b"yubikey:"));
    go(&world, &sign_in("the thief's", "")).is(401, "AuthFactorTokenRequired", TOUCH);
    let session = go(&world, &sign_in("the thief's", &key.touch())).ok();
    // The next start ends nothing, and after one more way back and here all ends again.
    server::mend_yubikeys(&world.server).unwrap();
    let session = go(&world, &refresh(&session.at("refreshJwt"))).ok();
    older(&world);
    server::mend_yubikeys(&world.server).unwrap();
    assert_eq!(go(&world, &refresh(&session.at("refreshJwt"))).status, 400);

    // An account that is gone is no reason not to start.
    put(&world, 0, vec![(b"f/0000ffff".to_vec(), Some(Vec::new()))]);
    server::mend_yubikeys(&world.server).unwrap();
    assert!(rows(&world, bob, "") == his);
}

/// What another process finds that starts with a copy of the data of this one.
fn restarted(world: &World, store: store::Store) -> World {
    let next = World::over(store, |config| (config.has_oauth, config.yubico) = (true, yubico()));
    publish(&next, APP);
    next.net.lock().unwrap().yubico = std::mem::take(&mut world.net.lock().unwrap().yubico);
    next
}

/// A row of Alice's account can't be read at the start, so what an older program let in there can't be ended. Bob goes on. Nobody gets in at Alice's by whatever they have, also when it can be read again, until a start has looked at it.
#[test]
fn an_account_that_cannot_be_read_is_shut() {
    let (first, mut key) = with_key();
    let alice = number(&first);
    app_password(&first, &did(&first), "phone", "phone-pass", false);
    let session = enter(&first, &key.touch()).ok();
    let app = exchange(&first, &login_with_touch(&first, &key.touch())).ok();
    let waiting = login_with_touch(&first, &key.touch());
    let keys = ticket(&shown(&first, "alice", &key.touch()));
    let whole = row(&first, alice, b"a/").unwrap();
    // An older program was here, and then something happened to the disk.
    let stored = quick_hash("alice-pass", &[7; 16]).into_bytes();
    put(&first, alice, vec![(b"p/".to_vec(), Some(stored)), (b"a/".to_vec(), Some(b"x".to_vec()))]);

    let world = restarted(&first, first.server.store.standin_copy());
    server::mend_yubikeys(&world.server).unwrap();
    let shut = |world: &World, key: &mut Key| {
        let get = |token: &str| Ask::get("com.atproto.server.getSession", "").bearer(token);
        let answers = [
            go(world, &get(&session.at("accessJwt"))),
            go(world, &refresh(&session.at("refreshJwt"))),
            enter(world, &key.touch()),
            enter(world, ""),
            go(world, &sign_in("phone-pass", "")),
            renew_app(world, &app.at("refresh_token")),
            exchange(world, &waiting),
            shown(world, "alice", &key.touch()),
            remove(world, &keys, key),
            send(world, list::PATH, &[("identifier", "alice.pds.test"), ("password", "alice-pass"), ("touch", &key.touch())]).reply,
        ];
        for (number, answer) in answers.iter().enumerate() {
            assert_eq!(answer.status, 503, "{number}: {}", answer.text());
            // Strangers hear that too, so it says neither what is wrong nor what the account has.
            assert!(!["shut", "key", "read", "log"].iter().any(|word| answer.text().to_lowercase().contains(word)), "{number}: {}", answer.text());
        }
        go(world, &Ask::post(SIGN_IN, r#"{"identifier":"bob.pds.test","password":"bob-pass"}"#)).ok();
        let all = operator(world, Ask::get("/operator/yubikeys", "")).ok();
        assert_eq!((all.at("accounts/0/did"), all.at("accounts/0/shut"), all.has("accounts/0/keys/0")), (did(world), "true".into(), false));
    };
    shut(&world, &mut key);
    put(&world, alice, vec![(b"a/".to_vec(), Some(whole))]);
    shut(&world, &mut key);
    // It is still among all accounts, for whoever reads those.
    assert!(go(&world, &Ask::get("com.atproto.sync.listRepos", "")).ok().text().contains(&did(&world)));

    let next = restarted(&world, world.server.store.standin_copy());
    server::mend_yubikeys(&next.server).unwrap();
    assert_eq!((go(&next, &refresh(&session.at("refreshJwt"))).status, renew_app(&next, &app.at("refresh_token")).status, exchange(&next, &waiting).status), (400, 400, 400));
    go(&next, &sign_in("phone-pass", "")).is(401, "AuthenticationRequired", "Invalid identifier or password");
    enter(&next, "").is(401, "AuthFactorTokenRequired", TOUCH);
    enter(&next, &key.touch()).ok();
}

/// The list says that Alice has keys, and one of the rows that go with that is gone. Then nobody can say what is so, and nobody gets in, not even by what looks like a password without a key.
#[test]
fn an_account_that_lacks_a_row_is_shut() {
    for lost in [b"y/", b"p/", b"a/"] {
        let what = String::from_utf8_lossy(lost);
        let (first, mut key) = with_key();
        let alice = number(&first);
        let session = enter(&first, &key.touch()).ok();
        let bare = quick_hash("alice-pass", &[7; 16]).into_bytes();
        put(&first, alice, vec![(b"p/".to_vec(), Some(bare)), (lost.to_vec(), None)]);
        if lost == b"p/" {
            put(&first, alice, vec![(b"p/".to_vec(), None)]);
        }
        let world = restarted(&first, first.server.store.standin_copy());
        server::mend_yubikeys(&world.server).unwrap();
        for code in [String::new(), key.touch()] {
            assert_eq!(enter(&world, &code).status, 503, "{what}");
        }
        assert_eq!(go(&world, &refresh(&session.at("refreshJwt"))).status, 503, "{what}");
        assert_eq!(operator(&world, Ask::get("/operator/yubikeys", "")).ok().at("accounts/0/shut"), "true", "{what}");
        go(&world, &Ask::post(SIGN_IN, r#"{"identifier":"bob.pds.test","password":"bob-pass"}"#)).ok();
    }
}

/// The epoch of Alice's account.
fn epoch(world: &World) -> u64 {
    server::Account::read(&row(world, number(world), b"a/").unwrap()).unwrap().epoch
}

/// What a program that knows less has left behind, beside a new password.
struct Left {
    what: &'static str,
    /// What `f/` says: the epoch that it is less by, or nothing.
    seen: Option<u64>,
    has_looked: bool,
    /// A way back, so many milliseconds after the epoch, and whether it raises.
    back: Option<(i64, bool)>,
    /// An app password, made so long after the epoch.
    made: i64,
    ends_sessions: bool,
    ends_apps: bool,
}

/// The sessions end once, and the app passwords if somebody without the key may have made one. Nothing ends without a sign of that.
#[test]
fn a_program_that_knows_less_was_here() {
    let as_we_left_it = Left { what: "nothing", seen: Some(0), has_looked: true, back: None, made: -100, ends_sessions: false, ends_apps: false };
    // A way back that ended nothing is newer than the epoch, or something has ended all sessions since. The data are 50 ms older than that.
    let (after, before) = (Some((1000, false)), Some((-1000, false)));
    let cases = [
        // The oldest adds one with a takedown, and once more with its end. The session is from after that, as a token of another line would be.
        Left { what: "another epoch", seen: Some(1), has_looked: false, ends_sessions: true, ends_apps: true, ..as_we_left_it },
        Left { what: "another epoch, and a way back before it", seen: Some(1), has_looked: false, back: before, ends_sessions: true, ends_apps: true, ..as_we_left_it },
        Left { what: "its row, with the same epoch", has_looked: false, ..as_we_left_it },
        Left { what: "its data", back: after, ends_sessions: true, ..as_we_left_it },
        Left { what: "its data and its row", has_looked: false, back: after, ends_sessions: true, ..as_we_left_it },
        Left { what: "its data, and a touch in between", seen: None, back: after, ends_sessions: true, ..as_we_left_it },
        Left { what: "its data and its row, and a touch in between", seen: None, has_looked: false, back: after, ends_sessions: true, ends_apps: true, ..as_we_left_it },
        Left { what: "data that were looked at, and its row", has_looked: false, back: before, ..as_we_left_it },
        Left { what: "a way back before the epoch, and an older app password", seen: None, has_looked: false, back: before, made: -1100, ..as_we_left_it },
        Left { what: "the same, and one from right after the data", seen: None, has_looked: false, back: before, made: -1040, ends_apps: true, ..as_we_left_it },
        Left { what: "the same, and one from shortly before the epoch", seen: None, has_looked: false, back: before, ends_apps: true, ..as_we_left_it },
        Left { what: "the same, and one from after it", seen: None, has_looked: false, back: before, made: 1, ..as_we_left_it },
        Left { what: "our data", back: Some((1000, true)), ..as_we_left_it },
        Left { what: "an update", seen: None, has_looked: false, ..as_we_left_it },
        Left { what: "an update of data that we brought back", seen: None, has_looked: false, back: Some((1000, true)), ..as_we_left_it },
        as_we_left_it,
    ];
    for left in &cases {
        let what = left.what;
        let (first, mut key) = with_key();
        let (did, alice, now) = (did(&first), number(&first), epoch(&first));
        let at = |after: i64| now.checked_add_signed(after).unwrap();
        app_password(&first, &did, "phone", "phone-pass", false);
        let mut app = server::AppPassword::read(&row(&first, alice, b"w/phone").unwrap()).unwrap();
        app.created = at(left.made);
        put(&first, alice, vec![(b"w/phone".to_vec(), Some(app.write()))]);
        let session = enter(&first, &key.touch()).ok();
        let app = exchange(&first, &login_with_touch(&first, &key.touch())).ok();
        if !left.has_looked {
            change(&first, &did, |account| account.looked = None);
        }
        let listed = format!("f/{alice:08x}").into_bytes();
        put(&first, 0, vec![(listed.clone(), Some(left.seen.map_or(Vec::new(), |less| format!("looked {}", now - less).into_bytes())))]);
        if let Some((after, raises)) = left.back {
            let restore = server::Restore { life: 1, from: 1 << 30, to: 1 << 41, of_ms: at(after - 50), at_ms: at(after), accounts: Some(0), raises };
            put(&first, 0, vec![(b"s/j/0000020000000000".to_vec(), Some(restore.write()))]);
        }
        let bobs = go(&first, &Ask::post(SIGN_IN, r#"{"identifier":"bob.pds.test","password":"bob-pass"}"#)).ok();

        let world = restarted(&first, first.server.store.standin_copy());
        server::mend_yubikeys(&world.server).unwrap();
        assert_eq!(is_in(&world, &session), !left.ends_sessions, "{what}");
        assert_eq!(renew_app(&world, &app.at("refresh_token")).status == 200, !left.ends_sessions, "{what}");
        assert_eq!(go(&world, &sign_in("phone-pass", "")).status == 200, !left.ends_apps, "{what}");
        assert!(is_in(&world, &bobs), "{what}");
        let says = |world: &World| String::from_utf8(row(world, 0, &listed).unwrap()).unwrap();
        assert_eq!(says(&world), format!("looked {}", epoch(&world)), "{what}");
        enter(&world, "").is(401, "AuthFactorTokenRequired", TOUCH);

        // The next start has nothing to do.
        let session = enter(&world, &key.touch()).ok();
        let next = restarted(&world, world.server.store.standin_copy());
        let before = [0, alice].map(|owner| rows(&next, owner, ""));
        server::mend_yubikeys(&next.server).unwrap();
        assert!([0, alice].map(|owner| rows(&next, owner, "")) == before, "{what}");
        assert!(is_in(&next, &session), "{what}");
        // Not even after what this program writes itself, and after an older one has been here it has.
        go(&next, &Ask::post("com.atproto.admin.updateAccountEmail", &format!(r#"{{"account":"{did}","email":"other@example.com"}}"#)).admin()).ok();
        server::mend_yubikeys(&next.server).unwrap();
        assert!(is_in(&next, &session), "{what}");
        change(&next, &did, |account| account.looked = None);
        put(&next, 0, vec![(listed.clone(), Some(format!("looked {}", epoch(&next) - 1).into_bytes()))]);
        server::mend_yubikeys(&next.server).unwrap();
        assert!(!is_in(&next, &session), "{what}");
    }
}

fn is_in(world: &World, session: &Reply) -> bool {
    go(world, &Ask::get("com.atproto.server.getSession", "").bearer(&session.at("accessJwt"))).status == 200
}

/// The clock was ahead when the epoch was raised, so the epoch says nothing about whether that was before the way back or after it. Then it counts as before.
#[test]
fn a_way_back_with_an_epoch_that_is_ahead() {
    for seen in [false, true] {
        let (first, mut key) = with_key();
        app_password(&first, &did(&first), "phone", "phone-pass", false);
        change(&first, &did(&first), |account| (account.epoch, account.looked) = (now_ms() + 3_600_000, None));
        let session = enter(&first, &key.touch()).ok();
        let restore = server::Restore { life: 1, from: 1 << 30, to: 1 << 41, of_ms: now_ms(), at_ms: now_ms(), accounts: Some(0), raises: false };
        let value = if seen { format!("looked {}", epoch(&first)).into_bytes() } else { Vec::new() };
        put(&first, 0, vec![(b"s/j/0000020000000000".to_vec(), Some(restore.write())), (format!("f/{:08x}", number(&first)).into_bytes(), Some(value))]);
        let world = restarted(&first, first.server.store.standin_copy());
        server::mend_yubikeys(&world.server).unwrap();
        assert!(!is_in(&world, &session), "{seen}");
        assert_eq!(go(&world, &sign_in("phone-pass", "")).status == 200, seen);
    }
}

/// `f/` says the epoch that the account has, after each change of the keys, and after the next start if something else has raised it. So an ordinary write by a program that knows less ends nothing.
#[test]
fn the_list_has_the_epoch() {
    let (world, mut key) = with_key();
    let mut second = new_key(&world, 2);
    let listed = format!("f/{:08x}", number(&world)).into_bytes();
    let is_right = |world: &World| row(world, 0, &listed) == Some(format!("looked {}", epoch(world)).into_bytes());
    assert!(is_right(&world), "the first key");
    let page = shown(&world, "alice", &key.touch());
    assert!(is_right(&world), "a touch");
    add(&world, &ticket(&page), &second.touch(), "in the drawer");
    assert!(is_right(&world) && keys_of(&world).len() == 2, "another key");
    assert_eq!(remove(&world, &ticket(&page), &second).status, 200);
    assert!(is_right(&world) && keys_of(&world).len() == 1, "without it");
    let page = shown(&world, "alice", &key.touch());
    // Its codes begin anew for this account, as it isn't known here any more.
    add(&world, &ticket(&page), &second.touch(), "in the drawer");
    operator(&world, Ask::post("/operator/yubikeys/remove", &format!(r#"{{"account":"alice.pds.test","key":"{}"}}"#, second.id))).ok();
    assert!(is_right(&world) && keys_of(&world).len() == 1, "the operator removes one");
    for down in ["true", "false"] {
        let order = format!(r#"{{"subject":{{"$type":"com.atproto.admin.defs#repoRef","did":"{}"}},"takedown":{{"applied":{down}}}}}"#, did(&world));
        go(&world, &Ask::post("com.atproto.admin.updateSubjectStatus", &order).admin()).ok();
    }
    assert!(!is_right(&world));
    let next = restarted(&world, world.server.store.standin_copy());
    server::mend_yubikeys(&next.server).unwrap();
    assert!(is_right(&next), "the next start");
    let session = enter(&next, &key.touch()).ok();
    change(&next, &did(&next), |account| account.looked = None);
    server::mend_yubikeys(&next.server).unwrap();
    assert!(is_in(&next, &session) && is_right(&next));
}

/// The rows of accounts are written with a restore that raises, and the restore says so. So the next start ends nothing more.
#[test]
fn our_own_restore_says_that_it_raises() {
    let (first, mut key) = with_key();
    let store = first.server.store.standin_copy();
    let restore = server::Restore { life: 1, from: 1 << 30, to: 1 << 41, of_ms: now_ms(), at_ms: now_ms(), accounts: None, raises: true };
    server::mark_restore(&store, &restore, (1 << 30, 0), &[], false, false, || ()).unwrap();
    let session = enter(&first, &key.touch()).ok();
    put(&first, 0, vec![(b"s/j/0000020000000000".to_vec(), rows(&World::over(store, |_| ()), 0, "s/j/").pop().map(|row| row.1))]);
    let world = restarted(&first, first.server.store.standin_copy());
    server::mend_yubikeys(&world.server).unwrap();
    assert!(is_in(&world, &session));
}

/// One account that can't be read is left out of what lists many, and hides nobody else: both one with a key, which is shut, and one without. The operator sees that something is wrong.
#[test]
fn one_that_cannot_be_read_hides_no_other() {
    let (first, _) = with_key();
    let (alice, damaged) = (number(&first), did(&first));
    crate::oauth::pages::account(&first, "carol");
    let owner = |name: &str| row(&first, 0, format!("h/{name}.pds.test").as_bytes()).unwrap();
    let whole = ["bob", "carol"].map(|name| String::from_utf8(owner(name)[4..].to_vec()).unwrap());
    let kept = row(&first, alice, b"a/").unwrap();
    put(&first, alice, vec![(b"a/".to_vec(), Some(b"x".to_vec()))]);
    let shut = restarted(&first, first.server.store.standin_copy());
    server::mend_yubikeys(&shut.server).unwrap();
    for (what, world) in [("since the start", &first), ("shut", &shut)] {
        let list = "com.atproto.sync.listRepos";
        let all = go(world, &Ask::get(list, "")).ok().text();
        assert!(whole.iter().all(|did| all.contains(did)) && !all.contains(&damaged), "{what}: {all}");
        // One after the other, also from a place that was the damaged one's
        let mut cursor = format!("limit=1&cursor={}::{damaged}", server::Account::read(&kept).unwrap().created);
        let mut seen = String::new();
        for _ in 0..5 {
            let page = go(world, &Ask::get(list, &cursor)).ok();
            seen += &page.text();
            if !page.has("cursor") {
                break;
            }
            cursor = format!("limit=1&cursor={}", page.at("cursor"));
        }
        assert!(seen.contains(&whole[1]), "{what}: {seen}");
        let infos = go(world, &Ask::get("com.atproto.admin.getAccountInfos", &format!("dids={damaged}&dids={}", whole[0])).admin()).ok();
        assert_eq!((infos.at("infos/0/did"), infos.has("infos/1")), (whole[0].clone(), false), "{what}");
        let keys = operator(world, Ask::get("/operator/yubikeys", "")).ok();
        assert_eq!((keys.at("accounts/0/did"), keys.has("accounts/0/shut"), keys.has("accounts/0/unreadable")), (damaged.clone(), what == "shut", what != "shut"), "{what}");
        assert_eq!(go(world, &Ask::post("internal.pds.recountSpacesMigration", "{}").admin()).ok().at("stored/total"), "3", "{what}");
    }
}

/// The data go back to a copy, and somebody has tokens from the server that went on without it. That one may have been an older program, which adds one to an epoch. None of these may count here, not even after
/// something has ended the sessions here too. And whatever ends the sessions leaves the app passwords, unless they are to end as well.
#[test]
fn nothing_from_a_line_that_was_given_up_counts() {
    for (ends_sessions, ends_apps) in [(false, false), (true, false), (true, true)] {
        let what = format!("{ends_sessions} {ends_apps}");
        let gone = world();
        let (did, alice) = (did(&gone), number(&gone));
        app_password(&gone, &did, "phone", "phone-pass", false);
        go(&gone, &Ask::post("com.atproto.server.requestPasswordReset", r#"{"email":"alice@example.com"}"#)).ok();
        mailed(&gone, "password reset");
        let before = enter(&gone, "").ok();
        let app = exchange(&gone, &login_with_touch(&gone, "")).ok();
        let store = gone.server.store.standin_copy();
        let epoch = || server::Account::read(&row(&gone, alice, b"a/").unwrap()).unwrap().epoch;
        // By an older program, and by this one
        let mut theirs = Vec::new();
        for next in [epoch() + 1, epoch() + 2, now_ms() - 5] {
            change(&gone, &did, |account| account.epoch = next);
            theirs.push((enter(&gone, "").ok(), ticket(&shown(&gone, "alice", ""))));
        }

        let restore = server::Restore { life: 1, from: 1 << 30, to: 1 << 41, of_ms: now_ms(), at_ms: now_ms() + 10, accounts: None, raises: true };
        server::mark_restore(&store, &restore, (1 << 30, 0), &[], ends_sessions, ends_apps, || ()).unwrap();
        let world = restarted(&gone, store);
        let is_in = |session: &Reply| go(&world, &Ask::get("com.atproto.server.getSession", "").bearer(&session.at("accessJwt"))).status == 200;
        assert_eq!(is_in(&before), !ends_sessions, "{what}");
        assert_eq!(go(&world, &refresh(&before.at("refreshJwt"))).status == 200, !ends_sessions, "{what}");
        assert_eq!(renew_app(&world, &app.at("refresh_token")).status == 200, !ends_sessions, "{what}");
        assert_eq!(rows(&world, alice, "m/").is_empty() && rows(&world, 0, "r/").is_empty(), ends_sessions, "{what}");
        assert_eq!(go(&world, &sign_in("phone-pass", "")).status == 200, !ends_apps, "{what}");
        let none = |when: &str| {
            for (number, (session, ticket)) in theirs.iter().enumerate() {
                assert!(!is_in(session), "{what} {when} {number}");
                says(&add(&world, ticket, "", ""), 400, TOO_OLD);
            }
        };
        none("at first");
        // A takedown and its end, each of which ends all sessions, a new password, and a key that comes and goes
        for down in ["true", "false"] {
            let order = format!(r#"{{"subject":{{"$type":"com.atproto.admin.defs#repoRef","did":"{did}"}},"takedown":{{"applied":{down}}}}}"#);
            go(&world, &Ask::post("com.atproto.admin.updateSubjectStatus", &order).admin()).ok();
            none(down);
        }
        let mut key = new_key(&world, 1);
        let page = add(&world, &ticket(&shown(&world, "alice", "")), &key.touch(), "");
        none("a key");
        assert_eq!(remove(&world, &ticket(&page), &key).status, 200);
        none("no key");
        go(&world, &Ask::post("com.atproto.admin.updateAccountPassword", &format!(r#"{{"did":"{did}","password":"another"}}"#)).admin()).ok();
        none("a password");

        // Somebody who comes now may get the number that another one had there.
        crate::oauth::pages::account(&world, "carol");
        let carol = u32::from_be_bytes(row(&world, 0, b"h/carol.pds.test").unwrap()[..4].try_into().unwrap());
        assert!(server::Account::read(&row(&world, carol, b"a/").unwrap()).unwrap().epoch >= restore.of_ms);
    }
}

#[test]
fn a_new_password_takes_no_key_away() {
    let (world, mut key) = with_key();
    let page = shown(&world, "alice", &key.touch());
    go(&world, &Ask::post("com.atproto.server.requestPasswordReset", r#"{"email":"alice@example.com"}"#)).ok();
    let code = mailed(&world, "password reset");
    let reset = Ask::post("com.atproto.server.resetPassword", &format!(r#"{{"token":"{code}","password":"by mail"}}"#));
    // Whoever reads the owner's mails has no session of that.
    let done = go(&world, &reset).ok();
    assert!(done.body.is_empty());
    go(&world, &sign_in("by mail", "")).is(401, "AuthFactorTokenRequired", TOUCH);
    go(&world, &sign_in("by mail", &key.touch())).ok();
    says(&add(&world, &ticket(&page), &key.touch(), ""), 400, TOO_OLD);

    let set = Ask::post("com.atproto.admin.updateAccountPassword", &format!(r#"{{"did":"{}","password":"by hand"}}"#, did(&world))).admin();
    go(&world, &set).ok();
    go(&world, &sign_in("by hand", "")).is(401, "AuthFactorTokenRequired", TOUCH);
    go(&world, &sign_in("by hand", &key.touch())).ok();
    assert_eq!(keys_of(&world).len(), 1);
}

/// While a password is hashed the owner registers the first key.
#[test]
fn a_key_that_comes_during_a_new_password() {
    let world = world();
    let mut key = new_key(&world, 1);
    let page = shown(&world, "alice", "");
    let mut otp = Some(key.touch());
    let set = Ask::post("com.atproto.admin.updateAccountPassword", &format!(r#"{{"did":"{}","password":"by hand"}}"#, did(&world))).admin();
    let walked = walk(&world, &set, |_, stop| {
        if *stop == Stop::Make && let Some(otp) = otp.take() {
            assert_eq!(add(&world, &ticket(&page), &otp, "").status, 200);
        }
        Act::Go
    });
    assert!(otp.is_none());
    walked.reply.ok();
    assert!(row(&world, number(&world), b"p/").unwrap().starts_with(b"yubikey:"));
    go(&world, &sign_in("by hand", "")).is(401, "AuthFactorTokenRequired", TOUCH);
}

#[test]
fn a_takedown_and_a_deletion() {
    let (world, mut key) = with_key();
    let subject = |is_on: bool| {
        let body = format!(r#"{{"subject":{{"$type":"com.atproto.admin.defs#repoRef","did":"{}"}},"takedown":{{"applied":{is_on}}}}}"#, did(&world));
        world.ask(&Ask::post("com.atproto.admin.updateSubjectStatus", &body).admin()).ok()
    };
    subject(true);
    enter(&world, "").is(401, "AuthFactorTokenRequired", TOUCH);
    let page = shown(&world, "alice", &key.touch());
    says(&page, 400, "This account has been taken down");
    subject(false);
    enter(&world, "").is(401, "AuthFactorTokenRequired", TOUCH);
    let session = enter(&world, &key.touch()).ok();

    // The code for that goes only to whoever has a session, and that took a touch.
    let before = rows(&world, 0, "f/");
    assert_eq!(before.iter().map(|row| row.0.clone()).collect::<Vec<_>>(), [format!("f/{:08x}", number(&world))]);
    rest(&world);
    go(&world, &Ask::poke("com.atproto.server.requestAccountDelete").bearer(&session.at("accessJwt"))).ok();
    let code = mailed(&world, "account deletion");
    let account = number(&world);
    let delete = |password: &str| Ask::post("com.atproto.server.deleteAccount", &format!(r#"{{"did":"{}","password":"{password}","token":"{code}"}}"#, did(&world)));
    assert_eq!(go(&world, &delete("a guess")).status, 401);
    go(&world, &delete("alice-pass")).ok();
    assert!(rows(&world, 0, "f/").is_empty() && world.server.store.view(account, Reads::Wait).is_none_or(|view| view.meta(b"y/").unwrap().is_none()));
}

// ---- The page of the sign-in for apps, and the list of apps

#[test]
fn an_app_needs_a_touch_too() {
    let (world, mut key) = with_key();
    let allow = |uri: &str, touch: &str| {
        let pairs = [("client_id", APP), ("request_uri", uri), ("identifier", "alice.pds.test"), ("password", "alice-pass"), ("touch", touch), ("answer", "allow")];
        walk_job(&world, &mut filled("/oauth/authorize", &pairs).job_of(&OAUTH[2]), |_, _| Act::Go).reply
    };
    let uri = request_uri(&world, APP, "atproto", &new_verifier());
    // There is a field for it from the beginning, for everybody, which nobody has to fill in.
    let first = crate::oauth::pages::page(&world, APP, &uri);
    assert_eq!(names(&first), ["client_id", "request_uri", "identifier", "password", "touch"]);
    assert!(!tags(&first.text(), "input")[4].iter().any(|(name, _)| name == "required"));
    let before = asked(&world);
    let page = allow(&uri, "");
    says(&page, 200, "This account needs its YubiKey too. Enter your password once more, click into the field for the YubiKey, and touch the key.");
    assert!(tags(&page.text(), "input")[4].iter().any(|(name, _)| name == "required"));
    assert!(!page.text().contains("alice-pass"));
    says(&allow(&uri, "wrong"), 400, "That wasn't a code of a YubiKey that this account has. Enter your password once more, and touch the key again.");
    assert_eq!(asked(&world), before);
    lie(&world, Some(Lie::Forged));
    says(&allow(&uri, &key.touch()), 503, SILENT);
    lie(&world, None);
    let otp = key.touch();
    let code = code_in(&allow(&uri, &otp));
    // The second press of the button has a code that was used, and another touch gives what the first gave.
    says(&allow(&uri, &otp), 400, "That code was used before, and each is good once. Enter your password once more, and touch the key again.");
    assert_eq!(code_in(&allow(&uri, &key.touch())), code);
    // One code doesn't let in two apps.
    let another = request_uri(&world, APP, "atproto", &new_verifier());
    says(&allow(&another, &otp), 400, "That code was used before, and each is good once. Enter your password once more, and touch the key again.");
    // Nor one that was used for a session.
    let otp = key.touch();
    enter(&world, &otp).ok();
    assert_eq!(allow(&another, &otp).status, 400);

    let seen = |touch: &str| send(&world, list::PATH, &[("identifier", "alice.pds.test"), ("password", "alice-pass"), ("touch", touch)]).reply;
    assert!(seen("").text().contains("This account needs its YubiKey too.") && !seen("").text().contains("alice.pds.test</strong>"));
    assert!(seen(&key.touch()).text().contains("<h1>Apps that can use <strong>alice.pds.test</strong></h1>"));
}

/// Whoever names a host has us ask there: an app, a handle, a DID, a service. Nobody can name Yubico's.
#[test]
fn strangers_have_us_ask_nothing_there() {
    let (world, mut key) = with_key();
    let session = enter(&world, &key.touch()).ok();
    let heard = |world: &World| world.net.lock().unwrap().asked.iter().filter(|url| url.contains("https://") && url.to_lowercase().contains("yubico.com")).count();
    let before = heard(&world);
    assert!(before > 0);
    let verify = format!("https://api.yubico.com/wsapi/2.0/verify?id=1&nonce=0123456789abcdef&otp={}", "c".repeat(44));
    for id in [&verify, "https://api.yubico.com/wsapi/2.0/verify", "https://api.yubico.com/x.json", "https://a.api.yubico.com/x.json"] {
        publish(&world, id);
        assert_eq!(push(&world, &body(&id.replace('&', "%26").replace('=', "%3D"))).status, 400, "{id}");
        assert_eq!(push(&world, &body(id)).status, 400, "{id}");
    }
    for (method, query) in [("resolveHandle", "handle=api.yubico.com"), ("resolveIdentity", "identifier=api.yubico.com"), ("resolveDid", "did=did:web:api.yubico.com"), ("resolveDid", "did=did:web:api.yubico.com%253A443")] {
        let ask = Ask::get(&format!("com.atproto.identity.{method}"), query);
        assert_ne!(go(&world, &ask).status, 200, "{query}");
        assert_ne!(go(&world, &ask.bearer(&session.at("accessJwt"))).status, 200, "{query}");
    }
    assert_eq!(heard(&world), before);
    // Where a document says that a service or somebody's old server is
    for url in ["https://api.yubico.com", "https://api.yubico.com/", "https://API.yubico.com", "https://api.yubico.com:443", "https://a.api.yubico.com"] {
        assert_eq!(server::origin_of(url), None, "{url}");
    }
    assert!(server::origin_of("https://xapi.yubico.com").is_some());
    enter(&world, &key.touch()).ok();
    assert!( heard(&world) == before + 1);
}

// ---- The page for the keys

#[test]
fn the_first_key_ends_what_the_password_began() {
    let world = world();
    let session = enter(&world, "").ok();
    let login = login_with(&world, APP, "alice", "atproto", &new_verifier());
    let app = exchange(&world, &login).ok();
    // Somebody has let in an app that hasn't come yet.
    let waiting = login_with(&world, APP, "alice", "atproto", &new_verifier());
    app_password(&world, &did(&world), "phone", "phone-pass", false);
    let theirs = go(&world, &Ask::post(SIGN_IN, r#"{"identifier":"bob.pds.test","password":"bob-pass"}"#)).ok();

    let start = walk_job(&world, &mut Ask::get(PATH, "").job_of(route(PATH, false)), |_, _| Act::Go).reply;
    assert!(start.text().contains("<h1>YubiKeys of your account at pds.test</h1>") && names(&start) == ["identifier", "password", "touch"]);
    let page = shown(&world, "alice", "");
    assert!(page.text().contains("There are none") && page.text().contains("App passwords go on without a YubiKey. This account has 1."));
    let mut key = new_key(&world, 1);
    let old = ticket(&page);
    let added = add(&world, &old, &key.touch(), " <b>at home</b> ");
    assert_eq!(added.status, 200, "{}", added.text());
    assert!(added.text().contains(&format!("<h2>&lt;b&gt;at home&lt;/b&gt;</h2><p>Added on {}. Its codes begin with <code>{}</code>.</p>", &server::plain_time(crate::world::now_ms())[..10], key.id)));

    let ended = go(&world, &refresh(&session.at("refreshJwt")));
    assert_eq!(ended.status, 400, "{}", ended.text());
    assert_ne!(go(&world, &Ask::get("com.atproto.server.getSession", "").bearer(&session.at("accessJwt"))).status, 200);
    assert_eq!((renew_app(&world, &app.at("refresh_token")).status, exchange(&world, &waiting).status), (400, 400));
    go(&world, &sign_in("phone-pass", "")).ok();
    go(&world, &refresh(&theirs.at("refreshJwt"))).ok();
    // The ticket that the password alone gave is over too, and the new one goes on.
    let mut second = new_key(&world, 2);
    says(&add(&world, &old, &second.touch(), ""), 400, TOO_OLD);
    let new = ticket(&added);
    says(&add(&world, &new, &second.touch(), ""), 200, "That YubiKey is good from now on.");
    assert_eq!(keys_of(&world).iter().map(|key| key.name.clone()).collect::<Vec<_>>(), ["<b>at home</b>", "YubiKey"]);

    // Another key ends nothing.
    let session = enter(&world, &second.touch()).ok();
    let mut third = new_key(&world, 3);
    assert_eq!(add(&world, &new, &third.touch(), "").status, 200);
    let session = go(&world, &refresh(&session.at("refreshJwt"))).ok();

    // One that is stolen, by whoever has the password too: they have signed in, and have the page open. It ends with the key, whichever it was.
    let app = exchange(&world, &login_with_touch(&world, &second.touch())).ok();
    go(&world, &Ask::poke("com.atproto.server.requestAccountDelete").bearer(&session.at("accessJwt"))).ok();
    assert!(!rows(&world, number(&world), "m/").is_empty());
    let page = remove(&world, &new, &second);
    says(&page, 200, "That YubiKey lets nobody in any more. All apps and browsers were signed out. If somebody else had it, look through your app passwords too: those go on.");
    assert_eq!(go(&world, &refresh(&session.at("refreshJwt"))).status, 400);
    assert_ne!(go(&world, &Ask::get("com.atproto.server.getSession", "").bearer(&session.at("accessJwt"))).status, 200);
    assert_eq!(renew_app(&world, &app.at("refresh_token")).status, 400);
    assert!(rows(&world, number(&world), "m/").is_empty());
    says(&add(&world, &new, &second.touch(), ""), 400, TOO_OLD);
    says(&remove(&world, &new, &key), 400, TOO_OLD);
    go(&world, &sign_in("phone-pass", "")).ok();
    // The page goes on for whoever has pressed the button.
    let new = ticket(&page);
    says(&remove(&world, &new, &second), 200, "This account doesn't have that YubiKey any more.");
    enter(&world, &second.touch()).is(400, "InvalidToken", WRONG);
    let new = ticket(&remove(&world, &new, &third));
    let session = enter(&world, &key.touch()).ok();
    says(&remove(&world, &new, &key), 200, "That was the last YubiKey of this account. From now on its password alone is enough to sign in. All apps and browsers were signed out.");
    assert_eq!(go(&world, &refresh(&session.at("refreshJwt"))).status, 400);
    enter(&world, "").ok();
    assert!(row(&world, number(&world), b"y/").is_none() && rows(&world, 0, "f/").is_empty());
    let _ = key.touch();
}

#[test]
fn which_keys_can_be_added() {
    let (world, mut key) = with_key();
    // To see the page takes a touch now, and so does all that comes of it.
    let page = shown(&world, "alice", "");
    says(&page, 200, "This account needs its YubiKey too. Enter your password once more, click into the field for the YubiKey, and touch the key.");
    assert!(!page.text().contains("ticket"));
    let ticket = ticket(&shown(&world, "alice", &key.touch()));
    says(&add(&world, &ticket, &key.touch(), ""), 400, "This account has that YubiKey already.");
    let before = asked(&world);
    says(&add(&world, &ticket, "", ""), 200, "Click into the field for the YubiKey, and touch the key that you want to add.");
    says(&add(&world, &ticket, "123456", ""), 400, "That wasn't a code that Yubico knows. Touch the key once more. If this happens again, the key may have been set up anew, and then it doesn't work here.");
    assert_eq!(asked(&world), before);
    // One that Yubico doesn't know, and one whose code was used elsewhere
    assert_eq!(add(&world, &ticket, &Key::new(9).touch(), "").status, 400);
    let mut second = new_key(&world, 2);
    let otp = second.touch();
    assert_eq!(add(&world, &ticket, &otp, "").status, 200);
    let ticket = self::ticket(&remove(&world, &ticket, &second));
    says(&add(&world, &ticket, &otp, ""), 400, "That code was used before, and each is good once. Empty the field, and touch the key once more.");
    for one in [Lie::Forged, Lie::Unsigned, Lie::Nonce, Lie::Code, Lie::Silence, Lie::Last] {
        lie(&world, Some(one));
        says(&add(&world, &ticket, &second.touch(), ""), 503, SILENT);
    }
    lie(&world, None);
    for number in 2..=5 {
        assert_eq!(add(&world, &ticket, &new_key(&world, number + 10).touch(), "").status, 200);
    }
    says(&add(&world, &ticket, &second.touch(), ""), 400, "An account can have 5 YubiKeys. Remove one first.");
    let page = shown(&world, "alice", &key.touch());
    assert_eq!((keys_of(&world).len(), tags(&page.text(), "form").len()), (5, 5));
}

/// What a page elsewhere, or somebody with another account, can do with it.
#[test]
fn only_our_own_page_and_only_its_owner() {
    let (world, mut key) = with_key();
    let page = shown(&world, "alice", &key.touch());
    let hers = ticket(&page);
    for reply in [&page, &walk_job(&world, &mut Ask::get(PATH, "").job_of(route(PATH, false)), |_, _| Act::Go).reply] {
        let policy = reply.headers.get("content-security-policy").unwrap();
        assert!(policy.contains("default-src 'none'") && policy.contains("frame-ancestors 'none'") && !policy.contains("unsafe"));
        assert_eq!((reply.headers.get("x-frame-options"), reply.headers.get("cache-control")), (Some("DENY"), Some("no-store, no-transform")));
        assert!(!reply.text().contains("<script") && reply.headers.get("set-cookie").is_none());
    }
    for origin in [None, Some("https://evil.zz"), Some("null")] {
        for (path, pairs) in [(REMOVE, [("ticket", hers.as_str()), ("key", key.id.as_str())]), (ADD, [("ticket", hers.as_str()), ("touch", "x")]), (PATH, [("identifier", "alice.pds.test"), ("password", "alice-pass")])] {
            let mut ask = filled(path, &pairs);
            ask.headers.retain(|header| header.0 != "Origin");
            ask.headers.extend(origin.map(|origin| ("Origin".to_string(), origin.to_string())));
            let reply = walk_job(&world, &mut ask.job_of(route(path, true)), |_, _| Act::Go).reply;
            says(&reply, 403, "This form came from another page. Open the page again.");
        }
    }
    let mut framed = Ask::get(PATH, "");
    framed.headers.push(("Sec-Fetch-Dest".into(), "iframe".into()));
    assert_eq!(walk_job(&world, &mut framed.job_of(route(PATH, false)), |_, _| Act::Go).reply.status, 403);

    // Bob's ticket is for his own keys.
    let his = ticket(&shown(&world, "bob", ""));
    says(&remove(&world, &his, &key), 200, "This account doesn't have that YubiKey any more.");
    // One of the list of apps isn't one of these, nor one that is old, or altered.
    let apps = |made: u64, name: &str| {
        let account = server::Account::read(&row(&world, number(&world), b"a/").unwrap()).unwrap();
        let key = hash::HmacKey::new(&hash::hmac_sha256(b"a secret of the tests", name.as_bytes()));
        oauth::Ticket { account: number(&world), epoch: account.epoch, made }.text(&key)
    };
    let now = crate::world::now_ms();
    let mut altered = hers.clone();
    altered.replace_range(20..21, if &hers[20..21] == "0" { "1" } else { "0" });
    for wrong in [apps(now, "oauth list"), apps(now - 11 * MINUTE, "yubikeys"), altered, String::new()] {
        says(&remove(&world, &wrong, &key), 400, TOO_OLD);
    }
    assert_eq!(keys_of(&world).len(), 1);
    // It is right but for its age.
    assert_eq!(remove(&world, &apps(now - 9 * MINUTE, "yubikeys"), &key).status, 200);
    assert!(keys_of(&world).is_empty());
}

/// Whoever reads the mails to the address can set a new password, and without a key that is enough. So somebody who removes the last one sees both before.
#[test]
fn the_page_says_what_is_left_without_a_key() {
    const LAST: &str = "This is the last one. Without it <strong>your password alone is enough</strong>";
    let (world, mut key) = with_key();
    let mut second = new_key(&world, 2);
    change(&world, &did(&world), |account| account.email = Some("<b>@example.com".into()));
    let page = shown(&world, "alice", &key.touch());
    assert!(page.text().contains("The address of this account is <strong>&lt;b&gt;@example.com</strong>") && page.text().contains(LAST), "{}", page.text());
    let page = add(&world, &ticket(&page), &second.touch(), "");
    assert!(page.text().contains("&lt;b&gt;@example.com") && !page.text().contains(LAST));
    let page = remove(&world, &ticket(&page), &key);
    assert!(page.text().contains(LAST));
    change(&world, &did(&world), |account| account.email = None);
    assert!(shown(&world, "alice", &second.touch()).text().contains("This account has no address."));
}

#[test]
fn an_app_password_opens_no_page() {
    let (world, _) = with_key();
    app_password(&world, &did(&world), "phone", "phone-pass", true);
    let reply = send(&world, PATH, &[("identifier", "alice.pds.test"), ("password", "phone-pass"), ("touch", "")]).reply;
    says(&reply, 400, "App passwords don't work here. Use the password of your account.");
}

/// Without OAuth nobody lets in an app, but whoever has the setting has this page.
#[test]
fn the_page_is_there_without_oauth() {
    let world = World::with(|config| config.yubico = yubico());
    crate::oauth::pages::account(&world, "alice");
    let mut key = new_key(&world, 1);
    let page = shown(&world, "alice", "");
    assert_eq!(add(&world, &ticket(&page), &key.touch(), "").status, 200);
    enter(&world, "").is(401, "AuthFactorTokenRequired", TOUCH);
}

/// Somebody whose account wants codes from mails gets one for this page too, as long as there is no key.
#[test]
fn the_page_wants_a_mailed_code() {
    let world = world();
    change(&world, &did(&world), |account| (account.confirmed, account.wants_code) = (Some(1), true));
    let page = shown(&world, "alice", "");
    assert!(page.text().contains("A code was mailed to") && names(&page).contains(&"code".to_string()) && !page.text().contains("ticket"));
    let code = mailed(&world, "sign-in");
    let page = send(&world, PATH, &[("identifier", "alice.pds.test"), ("password", "alice-pass"), ("code", &code)]).reply;
    assert_eq!(add(&world, &ticket(&page), &new_key(&world, 1).touch(), "").status, 200);
}

// ---- The operator

#[test]
fn the_operator_removes_what_was_lost() {
    let (world, mut key) = with_key();
    let mut second = new_key(&world, 2);
    let page = shown(&world, "alice", &key.touch());
    add(&world, &ticket(&page), &second.touch(), "in the drawer");
    let list = |query: &str| operator(&world, Ask::get("/operator/yubikeys", query));
    let all = list("").ok();
    assert_eq!([all.at("set"), all.at("accounts/0/handle"), all.at("accounts/0/did"), all.at("accounts/0/keys/1/name")], ["true".into(), "alice.pds.test".into(), did(&world), "in the drawer".into()]);
    assert_eq!(all.at("accounts/0/email"), "alice@example.com");
    assert!(!all.has("accounts/1") && !all.has("cursor") && all.at("accounts/0/keys/0/id") == key.id);
    assert!(!list("account=bob.pds.test").ok().has("accounts/0/keys/0"));
    list("account=nobody.pds.test").is(400, "InvalidRequest", "Account not found");
    assert_eq!(list("what=1").status, 400);

    let remove = |body: &str| operator(&world, Ask::post("/operator/yubikeys/remove", body));
    remove(r#"{"account":"bob.pds.test"}"#).is(400, "InvalidRequest", "This account has no YubiKey");
    remove(r#"{"account":"alice.pds.test","key":"cccccccccccc"}"#).is(400, "InvalidRequest", "This account doesn't have that YubiKey");
    for wrong in ["{}", r#"{"account":"alice.pds.test","kye":"x"}"#, r#"{"account":"alice.pds.test","key":1}"#] {
        assert_eq!(remove(wrong).status, 400, "{wrong}");
    }
    assert_eq!(keys_of(&world).len(), 2);
    app_password(&world, &did(&world), "phone", "phone-pass", false);
    let ends = |key: &str, left: &str, otp: &str| {
        let session = enter(&world, otp).ok();
        assert_eq!(remove(&format!(r#"{{"account":"{}"{key}}}"#, did(&world))).ok().at("left"), left);
        assert_eq!(go(&world, &refresh(&session.at("refreshJwt"))).status, 400);
        assert_ne!(go(&world, &Ask::get("com.atproto.server.getSession", "").bearer(&session.at("accessJwt"))).status, 200);
        go(&world, &sign_in("phone-pass", "")).ok();
    };
    ends(&format!(r#","key":"{}""#, second.id), "1", &second.touch());
    enter(&world, "").is(401, "AuthFactorTokenRequired", TOUCH);
    ends("", "0", &key.touch());
    enter(&world, "").ok();
    // Nobody but the operator
    let ask = Ask::post("/operator/yubikeys/remove", r#"{"account":"alice.pds.test"}"#);
    assert_eq!(walk_job(&world, &mut ask.job_of(OPERATOR.iter().find(|route| route.nsid == ask.nsid).unwrap()), |_, _| Act::Go).reply.status, 401);
}

/// The clock was far ahead for a while, so an account's epoch is a time that comes much later: here up to the last that Linux's clock can show. It gets in all the same, and each end of its sessions ends them.
#[test]
fn an_epoch_far_ahead_ends_sessions_too() {
    let (world, mut key) = with_key();
    let did = did(&world);
    let is_in = |session: &Reply| go(&world, &Ask::get("com.atproto.server.getSession", "").bearer(&session.at("accessJwt"))).status == 200;
    for far in [now_ms() + 1000, now_ms() + 315_000_000_000, i64::MAX as u64 / 1_000_000] {
        change(&world, &did, |account| account.epoch = far);
        let mut before = Vec::new();
        for down in ["true", "false", "true", "false"] {
            if down == "true" {
                enter(&world, "").is(401, "AuthFactorTokenRequired", TOUCH);
                let session = enter(&world, &key.touch()).ok();
                assert!(is_in(&session), "{far}");
                before.push(session);
            }
            let order = format!(r#"{{"subject":{{"$type":"com.atproto.admin.defs#repoRef","did":"{did}"}},"takedown":{{"applied":{down}}}}}"#);
            go(&world, &Ask::post("com.atproto.admin.updateSubjectStatus", &order).admin()).ok();
            assert!(before.iter().all(|session| !is_in(session)), "{far}");
        }
    }
}

/// The same copy is put back twice. What somebody got in the first of these lines must not count in the second.
#[test]
fn two_ways_back_to_one_copy() {
    two_ways_back(0);
}

/// And the clock was far ahead when the account's epoch was last raised. Then both lines begin with the same one.
#[test]
fn two_ways_back_with_a_clock_that_was_ahead() {
    two_ways_back(315_000_000_000);
}

fn two_ways_back(ahead: u64) {
    let gone = world();
    let did = did(&gone);
    // The copy is one and the same, so its epoch is too.
    change(&gone, &did, |account| account.epoch = now_ms() + ahead);
    let marked = |at_ms: u64| {
        let store = gone.server.store.standin_copy();
        let restore = server::Restore { life: 1, from: 1 << 30, to: 1 << 41, of_ms: now_ms(), at_ms, accounts: None, raises: true };
        server::mark_restore(&store, &restore, (1 << 30, 0), &[], true, false, || ()).unwrap();
        store
    };
    let one = restarted(&gone, marked(now_ms() + 2000));
    let session = enter(&one, "").ok();
    let two = restarted(&one, marked(now_ms() + 60_000));
    assert_eq!(go(&two, &Ask::get("com.atproto.server.getSession", "").bearer(&session.at("accessJwt"))).status, 400, "ahead by {ahead}");
}

/// A restore has brought an account back without the file in which its keys were, or something else of it can't be read. Nobody gets in, and the operator can delete it, so that it can come anew (docs/BACKUPS.md, "An account that
/// isn't whole"). That is all: nothing else goes through, whoever asks.
#[test]
fn an_account_that_is_shut_can_be_deleted() {
    for (lost, is_left_off) in [(b"y/", true), (b"y/", false), (b"p/", false), (b"a/", false), (b"a/", true)] {
        for with in [None, Some(b"x".to_vec())] {
            // Only the account's row is looked at for whether it can be read as one.
            if lost != b"a/" && with.is_some() {
                continue;
            }
            let what = format!("{} {is_left_off} {}", String::from_utf8_lossy(lost), with.is_some());
            let (first, mut key) = with_key();
            let (alice, did) = (number(&first), did(&first));
            let session = enter(&first, &key.touch()).ok();
            put(&first, alice, vec![(lost.to_vec(), with.clone())]);
            let store = first.server.store.standin_copy();
            if is_left_off {
                let restore = server::Restore { life: 1, from: 1 << 30, to: 1 << 41, of_ms: now_ms(), at_ms: now_ms(), accounts: None, raises: true };
                server::mark_restore(&store, &restore, (1 << 30, 0), &[(alice, 0)], false, false, || ()).unwrap();
            }
            let world = restarted(&first, store);
            if is_left_off && lost == b"a/" {
                // The restore has written a new one.
                put(&world, alice, vec![(b"a/".to_vec(), with.clone())]);
            }
            server::mend_yubikeys(&world.server).unwrap();
            let repo = format!(r#"{{"$type":"com.atproto.admin.defs#repoRef","did":"{did}"}}"#);
            let refused = [
                enter(&world, ""),
                enter(&world, &key.touch()),
                go(&world, &refresh(&session.at("refreshJwt"))),
                go(&world, &Ask::post("com.atproto.admin.updateSubjectStatus", &format!(r#"{{"subject":{repo},"takedown":{{"applied":false}}}}"#)).admin()),
                go(&world, &Ask::post("com.atproto.admin.updateAccountPassword", &format!(r#"{{"did":"{did}","password":"another one"}}"#)).admin()),
                go(&world, &Ask::post("com.atproto.server.deleteAccount", &format!(r#"{{"did":"{did}","password":"alice-pass","token":"x"}}"#))),
                operator(&world, Ask::post("/operator/yubikeys/remove", &format!(r#"{{"account":"{did}"}}"#))),
            ];
            assert_eq!(refused.map(|reply| reply.status), [503; 7], "{what}");
            let delete = Ask::post("com.atproto.admin.deleteAccount", &format!(r#"{{"did":"{did}"}}"#));
            assert_eq!(go(&world, &delete).status, 401, "{what}");
            assert!(world.server.store.account(&did).is_some(), "{what}");
            let answer = go(&world, &delete.admin()).ok();
            assert!(answer.text().contains("no other server was told so") && answer.text().contains("a restore had left it off") == is_left_off, "{what}: {}", answer.text());
            // Nothing leads there any more, and somebody can have the names.
            assert!(world.server.store.account(&did).is_none(), "{what}");
            let left: Vec<String> = ["h/", "e/", "f/"].into_iter().flat_map(|prefix| rows(&world, 0, prefix)).map(|(key, _)| key).filter(|key| !key.contains("bob")).collect();
            assert!(left.is_empty(), "{what}: {left:?}");
            crate::oauth::pages::account(&world, "alice");
            enter(&world, "").ok();
        }
    }
}

/// docs/BACKUPS.md, "An account that isn't whole", step 2: the operator gets into an account with a YubiKey on a second server, which nobody else can reach. A password alone isn't enough there before the keys are gone.
#[test]
fn the_operator_gets_in_at_a_second_server() {
    let (world, _) = with_key();
    let account = format!(r#""{}""#, did(&world));
    let new_password = || go(&world, &Ask::post("com.atproto.admin.updateAccountPassword", &format!(r#"{{"did":{account},"password":"for the operator"}}"#)).admin()).ok();
    let sign_in = || go(&world, &Ask::post(SIGN_IN, &format!(r#"{{"identifier":{account},"password":"for the operator"}}"#)));
    new_password();
    sign_in().is(401, "AuthFactorTokenRequired", TOUCH);
    operator(&world, Ask::post("/operator/yubikeys/remove", &format!(r#"{{"account":{account}}}"#))).ok();
    new_password();
    assert!(is_in(&world, &sign_in().ok()));
}

/// docs/BACKUPS.md, "An account that isn't whole", also for one that is shut: it is to come anew, and others keep what they have of it. If it isn't to come, the operator says so once more, perhaps to the next process.
#[test]
fn nobody_hears_that_a_shut_account_goes() {
    let told = |world: &World, did: &str| {
        let is_it = |event: &cbor::Value| matches!((event.get("status"), event.get("did")), (Some(cbor::Value::Text(status)), Some(cbor::Value::Text(whose))) if status == "deleted" && whose == did);
        world.events().iter().filter(|(name, event)| name == "#account" && is_it(event)).count()
    };
    let delete = |did: &str| Ask::post("com.atproto.admin.deleteAccount", &format!(r#"{{"did":"{did}"}}"#)).admin();
    for restarts in [false, true] {
        let (first, _) = with_key();
        let (alice, did) = (number(&first), did(&first));
        put(&first, alice, vec![(b"y/".to_vec(), None)]);
        let mut world = restarted(&first, first.server.store.standin_copy());
        server::mend_yubikeys(&world.server).unwrap();
        let answer = go(&world, &delete(&did)).ok();
        assert!(told(&world, &did) == 0 && answer.text().contains("something of it couldn't be read"), "{}", answer.text());
        if restarts {
            world = restarted(&world, world.server.store.standin_copy());
            server::mend_yubikeys(&world.server).unwrap();
        }
        assert_eq!((go(&world, &delete(&did)).ok().text(), told(&world, &did)), (String::new(), 1));
    }
    // Of a whole one they hear at once.
    let (world, _) = with_key();
    let did = did(&world);
    assert_eq!((go(&world, &delete(&did)).ok().text(), told(&world, &did)), (String::new(), 1));
}
