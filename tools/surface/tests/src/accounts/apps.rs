//! App passwords: making them, seeing which there are, revoking one, and what their sessions may do.

use super::mails::{age as age_code, mailed, mails, request_reset, reset};
use super::service::key;
use super::sessions::{account, app_password, app_row, go, is_revoked, jti, number_of, refresh, sign_in};
use super::status::meanwhile;
use super::steps::{Act, Stop, base64url_bytes, change, put, ready, row, rows, text, walk};
use crate::world::{Ask, Reply, World, now_ms, reply};
use cbor::{Limits, Value};
use json::Json;
use server::{AppPassword, Auth, MOST_APPS, Step, Verb};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use store::Reads;

const CREATE: &str = "com.atproto.server.createAppPassword";
const LIST: &str = "com.atproto.server.listAppPasswords";
const REVOKE: &str = "com.atproto.server.revokeAppPassword";

/// `name` as JSON has it, without the quotation marks.
fn create(token: &str, name: &str) -> Ask {
    Ask::post(CREATE, &format!(r#"{{"name":"{name}"}}"#)).bearer(token)
}

fn revoke(token: &str, name: &str) -> Ask {
    Ask::post(REVOKE, &format!(r#"{{"name":"{name}"}}"#)).bearer(token)
}

fn session_of(token: &str) -> Ask {
    Ask::get("com.atproto.server.getSession", "").bearer(token)
}

/// The rows by which access tokens are good.
fn marks(world: &World, number: u32) -> Vec<(String, Vec<u8>)> {
    rows(world, number, "q/")
}

fn list(token: &str) -> Ask {
    Ask::get(LIST, "").bearer(token)
}

/// The names in a list, as they come.
fn names(world: &World, token: &str) -> Vec<String> {
    let reply = go(world, &list(token)).ok();
    let Some(Json::Array(all)) = reply.json().get("passwords").cloned() else { panic!("no list") };
    all.iter().map(|app| text(app, "name")).collect()
}

fn claims(token: &str) -> Json {
    let part = base64url_bytes(token.split('.').nth(1).unwrap());
    json::parse(&part, &Limits::RECORD).unwrap_or_else(|_| panic!("no claims"))
}

#[track_caller]
fn is_refused(reply: &Reply) {
    reply.is(401, "AuthenticationRequired", "Invalid identifier or password");
}

#[track_caller]
fn lacks_scope(reply: &Reply) {
    reply.is(400, "InvalidToken", "Bad token scope");
}

/// Makes one as old as this.
fn age(world: &World, number: u32, name: &str, ms: u64) {
    let key = format!("w/{name}").into_bytes();
    let mut app = AppPassword::read(&row(world, number, &key).unwrap()).unwrap();
    app.created -= ms;
    put(world, number, vec![(key, Some(app.write()))]);
}

/// The next batch comes after that of this request, though it was made before. So many passwords are hashed for this one ahead. Its answer comes through what
/// this returns.
fn made_meanwhile(world: &World, ask: &Ask, passwords: usize) -> Receiver<Reply> {
    let (mut job, server) = (ready(world, ask, passwords), world.server.clone());
    let (send, answer) = channel();
    world.server.store.standin_meanwhile(Box::new(move || {
        let Step::Commit(_, response) = job.run(&server, Reads::Wait) else { panic!("nothing is written") };
        send.send(reply(response).ok()).unwrap();
    }));
    answer
}

// ---- Making one

#[test]
fn one_for_a_program() {
    let world = World::new();
    let made = account(&world, "alice");
    let (did, number, owner) = (made.at("did"), number_of(&world, &made), made.at("accessJwt"));
    assert_eq!(go(&world, &list(&owner)).ok().text(), r#"{"passwords":[]}"#);

    let before = now_ms();
    let walked = walk(&world, &create(&owner, "phone"), |_, _| Act::Go);
    // Its digest takes no time, so neither this nor signing in with it waits for a thread that hashes.
    assert!(walked.stops.is_empty());
    let phone = walked.reply.ok();
    let password = phone.at("password");
    let is_letter = |byte: u8| byte.is_ascii_lowercase() || (b'2'..=b'7').contains(&byte);
    assert!(password.len() == 19 && password.bytes().enumerate().all(|(at, byte)| if at % 5 == 4 { byte == b'-' } else { is_letter(byte) }), "{password}");
    let made_at = phone.at("createdAt");
    let whole = format!(r#"{{"name":"phone","password":"{password}","createdAt":"{made_at}","privileged":false}}"#);
    assert_eq!(phone.text(), whole);
    let app = AppPassword::read(&row(&world, number, b"w/phone").unwrap()).unwrap();
    assert!(app.created >= before && app.created <= now_ms() && !app.is_privileged);
    assert!(!app.hash.contains(&password) && syntax::is_datetime(made_at.as_bytes()));

    let chat = go(&world, &Ask::post(CREATE, r#"{"name":"chat","privileged":true}"#).bearer(&owner)).ok();
    assert!(chat.at("privileged") == "true" && chat.at("password") != password);
    // The newest first, whatever their names, and nothing about the passwords themselves
    age(&world, number, "phone", 2000);
    age(&world, number, "chat", 1000);
    let shown = go(&world, &list(&owner)).ok().text();
    let entry = |name: &str, is_privileged: bool| {
        let app = AppPassword::read(&row(&world, number, format!("w/{name}").as_bytes()).unwrap()).unwrap();
        let ms = app.created % 1000;
        (format!(r#"{{"name":"{name}","createdAt":""#), format!(r#".{ms:03}Z","privileged":{is_privileged}}}"#))
    };
    let (chats, phones) = (entry("chat", true), entry("phone", false));
    assert!(shown.starts_with(&format!(r#"{{"passwords":[{}"#, chats.0)) && shown.ends_with(&format!("{}]}}", phones.1)), "{shown}");
    assert!(shown.contains(&format!("{},{}", chats.1, phones.0)), "{shown}");
    age(&world, number, "chat", 2000);
    assert_eq!(names(&world, &owner), ["phone", "chat"]);

    // It opens the account, and only as it was given.
    for identifier in ["alice.pds.test", "alice@example.com", did.as_str()] {
        let walked = walk(&world, &sign_in(identifier, &password), |_, _| panic!("a password is hashed"));
        let session = walked.reply.ok();
        assert_eq!(text(&claims(&session.at("accessJwt")), "scope"), "com.atproto.appPass");
    }
    let session = go(&world, &sign_in(&did, &chat.at("password"))).ok();
    assert_eq!(text(&claims(&session.at("accessJwt")), "scope"), "com.atproto.appPassPrivileged");
    for wrong in [password.to_uppercase(), password.replace('-', ""), format!("{password} "), String::new()] {
        is_refused(&go(&world, &sign_in("alice.pds.test", &wrong)));
    }
    // Nobody else's account
    account(&world, "bob");
    is_refused(&go(&world, &sign_in("bob.pds.test", &password)));
}

#[test]
fn any_name_will_do() {
    let world = World::new();
    let made = account(&world, "alice");
    let (number, owner) = (number_of(&world, &made), made.at("accessJwt"));
    let long = "x".repeat(1000);
    let mut all = Vec::new();
    // As JSON writes it, and as the row's key has it
    for (sent, name) in [
        ("", ""),
        ("a", "a"),
        ("a/b", "a/b"),
        ("A", "A"),
        (r"a\u0000b", "a\0b"),
        ("\u{e9} \u{1f4f1}", "\u{e9} \u{1f4f1}"),
        (r#"\"\\"#, "\"\\"),
        (long.as_str(), long.as_str()),
    ] {
        let reply = go(&world, &create(&owner, sent)).ok();
        assert_eq!(reply.at("name"), name);
        assert!(row(&world, number, format!("w/{name}").as_bytes()).is_some());
        go(&world, &sign_in("alice.pds.test", &reply.at("password"))).ok();
        go(&world, &create(&owner, sent)).is(400, "InvalidRequest", "there is already an app password with this name");
        all.push((sent, name.to_string()));
    }
    let mut shown = names(&world, &owner);
    shown.sort();
    let mut known: Vec<String> = all.iter().map(|pair| pair.1.clone()).collect();
    known.sort();
    assert_eq!(shown, known);
    for (sent, name) in &all {
        assert_eq!(go(&world, &revoke(&owner, sent)).ok().body.len(), 0);
        let left = names(&world, &owner);
        assert!(!left.contains(name) && left.len() == rows(&world, number, "w/").len());
    }
    assert!(rows(&world, number, "w/").is_empty());

    // Characters of several bytes count for more.
    for name in ["x".repeat(1001), "\u{e9}".repeat(501), "x".repeat(100_000)] {
        go(&world, &create(&owner, &name)).is(400, "InvalidRequest", "name is too long");
        assert_eq!(go(&world, &revoke(&owner, &name)).ok().body.len(), 0);
    }
    go(&world, &create(&owner, r"\ud83d")).is(400, "InvalidRequest", "String contains a lone surrogate at $.name");
    go(&world, &Ask::post(CREATE, "{}").bearer(&owner)).is(400, "InvalidRequest", "Missing required key \"name\" at $");
    go(&world, &Ask::post(CREATE, r#"{"name":1}"#).bearer(&owner)).is(400, "InvalidRequest", "Expected string value type (got 1) at $.name");
    assert!(rows(&world, number, "w/").is_empty());
}

#[test]
fn there_are_not_too_many() {
    let world = World::new();
    let made = account(&world, "alice");
    let (did, number, owner) = (made.at("did"), number_of(&world, &made), made.at("accessJwt"));
    for at in 1..MOST_APPS {
        app_password(&world, &did, &format!("app{at}"), &format!("password {at}"), false);
    }
    // Two at once make the last one.
    let other = made_meanwhile(&world, &create(&owner, "other"), 0);
    let full = "an account can have 100 app passwords";
    go(&world, &create(&owner, "last")).is(400, "InvalidRequest", full);
    let other = other.try_recv().unwrap().at("password");
    // The name comes first.
    go(&world, &create(&owner, "one more")).is(400, "InvalidRequest", full);
    go(&world, &create(&owner, "app1")).is(400, "InvalidRequest", "there is already an app password with this name");
    assert_eq!((rows(&world, number, "w/").len(), names(&world, &owner).len()), (MOST_APPS, MOST_APPS));
    // Each of them opens the account, wherever it stands among the others.
    for password in ["password 1", "password 50", "password 99", other.as_str()] {
        go(&world, &sign_in("alice.pds.test", password)).ok();
    }
    go(&world, &revoke(&owner, "app1")).ok();
    go(&world, &create(&owner, "one more")).ok();
}

#[test]
fn two_of_one_name() {
    let world = World::new();
    let made = account(&world, "alice");
    let (number, owner) = (number_of(&world, &made), made.at("accessJwt"));
    let first = made_meanwhile(&world, &create(&owner, "phone"), 0);
    go(&world, &create(&owner, "phone")).is(400, "InvalidRequest", "there is already an app password with this name");
    assert_eq!(rows(&world, number, "w/").len(), 1);
    go(&world, &sign_in("alice.pds.test", &first.try_recv().unwrap().at("password"))).ok();
}

/// What older programs read in such a row, and what they compare a password with.
mod before {
    use cbor::{Limits, Value};

    pub struct Row {
        pub hash: String,
        pub is_privileged: bool,
        pub created: i64,
    }

    /// A list needs all rows to be readable, or it is a 500.
    pub fn read(bytes: &[u8]) -> Option<Row> {
        let map = cbor::decode(bytes, &Limits { depth: 8, items: 10_000 }).ok()?;
        let (Some(Value::Text(hash)), Some(Value::Int(created))) = (map.get("hash"), map.get("created")) else { return None };
        Some(Row { hash: hash.clone(), is_privileged: matches!(map.get("privileged"), Some(Value::Bool(true))), created: *created })
    }

    pub fn hash(did: &str, password: &str) -> String {
        password::hash_password(password.as_bytes(), hash::sha256(did.as_bytes())[..16].try_into().unwrap())
    }

    pub fn mark(row: &Row) -> String {
        hash::sha256(row.hash.as_bytes())[..8].iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

/// Before, an app password had a slow hash too. Whoever has one of those needs a new one to sign in with, and all else goes on.
#[test]
fn one_from_an_older_program() {
    let world = World::new();
    let made = account(&world, "alice");
    let (did, number, owner) = (made.at("did"), number_of(&world, &made), made.at("accessJwt"));
    let password = go(&world, &create(&owner, "phone")).ok().at("password");
    let phone = go(&world, &sign_in(&did, &password)).ok();
    // As if the older one had made it, and its session.
    let old = AppPassword { hash: before::hash(&did, &password), is_privileged: false, created: 7000 };
    let key = format!("s/{}", jti(&phone)).into_bytes();
    let Ok(Value::Map(mut session)) = cbor::decode(&row(&world, number, &key).unwrap(), &Limits::RECORD) else { panic!() };
    session.iter_mut().filter(|member| member.0 == "mark").for_each(|member| member.1 = Value::Text(old.mark()));
    let mut value = Vec::new();
    cbor::encode(&cbor::map(session).unwrap(), &mut value);
    put(&world, number, vec![(b"w/phone".to_vec(), Some(old.write())), (key, Some(value))]);

    is_refused(&go(&world, &sign_in(&did, &password)));
    let next = go(&world, &refresh(&phone.at("refreshJwt"))).ok();
    go(&world, &session_of(&next.at("accessJwt"))).ok();
    assert_eq!(go(&world, &list(&owner)).ok().text(), r#"{"passwords":[{"name":"phone","createdAt":"1970-01-01T00:00:07.000Z","privileged":false}]}"#);
    go(&world, &create(&owner, "phone")).is(400, "InvalidRequest", "there is already an app password with this name");
    go(&world, &revoke(&owner, "phone")).ok();
    is_revoked(&go(&world, &session_of(&next.at("accessJwt"))));
    is_revoked(&go(&world, &refresh(&next.at("refreshJwt"))));
    let password = go(&world, &create(&owner, "phone")).ok().at("password");
    go(&world, &sign_in(&did, &password)).ok();
}

/// If somebody goes back to the older program, one that was made meanwhile is a wrong password there, and is listed and revoked as any other.
#[test]
fn what_an_older_program_makes_of_one() {
    let world = World::new();
    let made = account(&world, "alice");
    let (did, number, owner) = (made.at("did"), number_of(&world, &made), made.at("accessJwt"));
    for privileged in [false, true] {
        let password = go(&world, &Ask::post(CREATE, &format!(r#"{{"name":"{privileged}","privileged":{privileged}}}"#)).bearer(&owner)).ok().at("password");
        let row = row(&world, number, format!("w/{privileged}").as_bytes()).unwrap();
        let (seen, ours) = (before::read(&row).unwrap(), AppPassword::read(&row).unwrap());
        assert_eq!((seen.is_privileged, seen.created), (privileged, ours.created as i64));
        assert!(before::hash(&did, &password) != seen.hash);
        // Its session has the mark by which that program revokes it, and refreshes it until then.
        let session = go(&world, &sign_in(&did, &password)).ok();
        assert!(claims(&session.at("accessJwt")).get("app") == Some(&Json::Text(before::mark(&seen))));
        assert!(marks(&world, number).contains(&(format!("q/{}", before::mark(&seen)), Vec::new())));
    }
}

/// Whoever has the rows and not the secret can't try a password. And with another secret none is good any more, as no session is. Nor is one of another account.
#[test]
fn the_servers_secret_is_in_the_digest() {
    let world = World::new();
    let other = World::with(|config| config.session_secret = b"another secret of the tests".to_vec());
    let (did, bob) = (account(&world, "alice").at("did"), account(&world, "bob").at("did"));
    let number = world.server.store.account(&did).unwrap();
    for (row, status) in [(app_row(&other, &did, "phone-pass", false), 401), (app_row(&world, &bob, "phone-pass", false), 401), (app_row(&world, &did, "phone-pass", false), 200)] {
        put(&world, number, vec![(b"w/phone".to_vec(), Some(row))]);
        assert_eq!(go(&world, &sign_in(&did, "phone-pass")).status, status);
    }
    // All of it counts, to the last digit.
    let mut app = AppPassword::read(&app_row(&world, &did, "phone-pass", false)).unwrap();
    let last = app.hash.pop().unwrap();
    let start = app.hash.clone();
    for end in ["", if last == '0' { "1" } else { "0" }] {
        app.hash = format!("{start}{end}");
        put(&world, number, vec![(b"w/phone".to_vec(), Some(app.write()))]);
        is_refused(&go(&world, &sign_in(&did, "phone-pass")));
    }
}

// ---- Who may

#[test]
fn what_only_the_owners_own_password_does() {
    let world = World::new();
    let made = account(&world, "alice");
    let (did, number, owner) = (made.at("did"), number_of(&world, &made), made.at("accessJwt"));
    app_password(&world, &did, "phone", "phone-pass", false);
    app_password(&world, &did, "chat", "chat-pass", true);
    for password in ["phone-pass", "chat-pass"] {
        let session = go(&world, &sign_in(&did, password)).ok().at("accessJwt");
        lacks_scope(&go(&world, &create(&session, "more")));
        // Before anybody looks at the body
        lacks_scope(&go(&world, &Ask::post(CREATE, "{}").bearer(&session)));
        // The names it may see, as in the reference.
        assert_eq!(names(&world, &session).len(), 2);
    }
    assert_eq!(rows(&world, number, "w/").len(), 2);

    let missing = |reply: &Reply| reply.is(401, "AuthMissing", "Authentication Required");
    for ask in [Ask::post(CREATE, r#"{"name":"x"}"#), Ask::get(LIST, ""), Ask::post(REVOKE, r#"{"name":"phone"}"#)] {
        missing(&go(&world, &ask));
        go(&world, &ask.bearer(&made.at("refreshJwt"))).is(400, "InvalidToken", "Token could not be verified");
    }
    // Nobody's but their own
    let bob = account(&world, "bob").at("accessJwt");
    assert!(names(&world, &bob).is_empty());
    assert_eq!(go(&world, &revoke(&bob, "phone")).ok().body.len(), 0);
    assert_eq!(names(&world, &owner).len(), 2);

    // An account that is taken down has a session that leads out, and nowhere else.
    change(&world, &did, |account| account.takedown = Some("x".into()));
    go(&world, &create(&owner, "more")).is(401, "AccountTakedown", "Account has been taken down");
    let body = r#"{"identifier":"alice.pds.test","password":"alice-pass","allowTakendown":true}"#;
    let leaving = go(&world, &Ask::post("com.atproto.server.createSession", body)).ok().at("accessJwt");
    for ask in [create(&leaving, "more"), list(&leaving), revoke(&leaving, "phone")] {
        lacks_scope(&go(&world, &ask));
    }
    assert_eq!(rows(&world, number, "w/").len(), 2);
    // One that is off may.
    change(&world, &did, |account| (account.takedown, account.deactivated) = (None, Some(1)));
    go(&world, &create(&owner, "more")).ok();
    // And one that is gone has none.
    change(&world, &did, |account| account.deactivated = None);
}

/// A new password, a takedown or its end makes `epoch` one more.
#[test]
fn a_token_from_before_makes_none() {
    let world = World::new();
    let made = account(&world, "alice");
    let (did, number, first) = (made.at("did"), number_of(&world, &made), made.at("accessJwt"));
    // A token of an account that never had another epoch says nothing about it, as the reference's.
    assert!(claims(&first).get("epoch").is_none());
    assert!(claims(&go(&world, &sign_in(&did, "alice-pass")).ok().at("accessJwt")).get("epoch").is_none());
    assert!(claims(&go(&world, &refresh(&made.at("refreshJwt"))).ok().at("accessJwt")).get("epoch").is_none());
    let mut old = vec![first];
    for epoch in 1..4 {
        change(&world, &did, |account| account.epoch = epoch);
        for token in &old {
            is_revoked(&go(&world, &create(token, "thief")));
        }
        assert!(rows(&world, number, "w/").len() + 1 == epoch as usize);
        // Whoever signs in again gets one that is good, and whoever refreshes that one too.
        let session = go(&world, &sign_in(&did, "alice-pass")).ok();
        assert!(claims(&session.at("accessJwt")).get("epoch") == Some(&Json::Number(epoch.to_string())));
        assert!(claims(&session.at("refreshJwt")).get("epoch").is_none());
        let next = go(&world, &refresh(&session.at("refreshJwt"))).ok().at("accessJwt");
        assert!(claims(&next).get("epoch") == Some(&Json::Number(epoch.to_string())));
        go(&world, &create(&next, &format!("mine {epoch}"))).ok();
        old.extend([session.at("accessJwt"), next]);
    }
    // Only the last ones are good, also when an epoch comes back that there was.
    change(&world, &did, |account| account.epoch = 0);
    go(&world, &create(&old[0], "again")).ok();
    is_revoked(&go(&world, &create(&old[1], "and again")));
}

/// The owner gets the account back after the token was looked at.
#[test]
fn a_token_that_ends_meanwhile_makes_none() {
    let world = World::new();
    let made = account(&world, "alice");
    let number = number_of(&world, &made);
    let code = asks(&world, number).1;
    let answer = made_meanwhile(&world, &reset(&code, "new-pass"), 1);
    is_revoked(&go(&world, &create(&made.at("accessJwt"), "thief")));
    answer.try_recv().unwrap();
    assert!(rows(&world, number, "w/").is_empty());
}

// ---- Revoking

#[test]
fn what_ends_with_one() {
    let world = World::new();
    let made = account(&world, "alice");
    let (did, number, owner) = (made.at("did"), number_of(&world, &made), made.at("accessJwt"));
    let mut sessions = Vec::new();
    for name in ["phone", "tv"] {
        let password = go(&world, &create(&owner, name)).ok().at("password");
        sessions.push((go(&world, &sign_in(&did, &password)).ok(), password));
    }
    let (phone, password) = &sessions[0];
    let (tv, tvs) = &sessions[1];
    // An app may revoke its own, and another's, as in the reference.
    assert_eq!(go(&world, &revoke(&phone.at("accessJwt"), "phone")).ok().body.len(), 0);
    is_revoked(&go(&world, &refresh(&phone.at("refreshJwt"))));
    is_refused(&go(&world, &sign_in(&did, password)));
    assert_eq!(names(&world, &owner), ["tv"]);
    is_revoked(&go(&world, &session_of(&phone.at("accessJwt"))));
    go(&world, &session_of(&tv.at("accessJwt"))).ok();
    let next = go(&world, &refresh(&tv.at("refreshJwt"))).ok();
    go(&world, &refresh(&made.at("refreshJwt"))).ok();
    // Once more, or one that there never was, is no error, and nothing is written.
    for name in ["phone", "nope", "", &"x".repeat(1001)] {
        let Step::Answer(response) = revoke(&owner, name).job().run(&world.server, Reads::Wait) else { panic!("something is written") };
        assert_eq!(reply(response).ok().body.len(), 0);
    }
    assert_eq!(rows(&world, number, "w/").len(), 1);

    // A new one with an old name is another one: the sessions of the old one stay ended.
    let again = go(&world, &create(&owner, "phone")).ok().at("password");
    is_revoked(&go(&world, &refresh(&phone.at("refreshJwt"))));
    is_refused(&go(&world, &sign_in(&did, password)));
    let session = go(&world, &sign_in(&did, &again)).ok();
    is_revoked(&go(&world, &session_of(&phone.at("accessJwt"))));
    let session = go(&world, &refresh(&session.at("refreshJwt"))).ok();
    go(&world, &session_of(&session.at("accessJwt"))).ok();
    go(&world, &refresh(&session.at("refreshJwt"))).ok();
    assert!(row(&world, number, format!("s/{}", jti(phone)).as_bytes()).is_some());

    // The whole chain of a session ends, not only its last token.
    go(&world, &revoke(&owner, "tv")).ok();
    is_revoked(&go(&world, &refresh(&tv.at("refreshJwt"))));
    is_revoked(&go(&world, &refresh(&next.at("refreshJwt"))));
    for old in [tv, &next] {
        is_revoked(&go(&world, &session_of(&old.at("accessJwt"))));
    }
    is_refused(&go(&world, &sign_in(&did, tvs)));
    // Only the phone's is left.
    assert_eq!(marks(&world, number).len(), 1);
}

/// An access token is good for two hours, and with it somebody gets a token for this server that is good for one more. Whoever revokes an app password means all of it, now, and at every
/// method.
#[test]
fn no_method_takes_what_a_revoked_one_left() {
    let world = World::new();
    let made = account(&world, "alice");
    let (did, number, owner) = (made.at("did"), number_of(&world, &made), made.at("accessJwt"));
    let mut sessions = Vec::new();
    for (name, is_privileged) in [("phone", false), ("tablet", true), ("tv", false), ("car", true)] {
        app_password(&world, &did, name, &format!("{name}-pass"), is_privileged);
        sessions.push(go(&world, &sign_in(&did, &format!("{name}-pass"))).ok().at("accessJwt"));
    }
    // The methods that take a session, also those that are the owner's alone, and one that goes on to another server
    let mut methods = vec![(Verb::Get, "app.bsky.feed.getLikes", false)];
    for route in &server::ROUTES {
        let is_owners = matches!(route.auth, Auth::Owner { .. } | Auth::Writer | Auth::Reader { .. });
        if is_owners || matches!(route.auth, Auth::Access { .. } | Auth::AccessOrAdmin { .. } | Auth::AccessOrModerator { .. } | Auth::AccessOrService) {
            methods.push((if route.verb == Verb::Get { Verb::Get } else { Verb::Post }, route.nsid, is_owners));
        }
    }
    assert!(methods.iter().filter(|method| !method.2).count() > 20 && methods.iter().filter(|method| method.2).count() > 8, "{methods:?}");
    let blob = "bafkreihdwdcefgh4dqkjv67uzcmw7ojee6xedzdetojuzjevtenxquvyku";
    let query = format!("space=at:space/{did}/a.b.c/x&actor={did}&actors={did}&uri=at://{did}/a.b.c/x&feed=at://{did}/a.b.c/x&did={did}&repo={did}&collection=a.b.c&rkey=x&cid={blob}&cids={blob}&aud={did}&lxm=com.example.a");
    let ask = |method: (Verb, &str, bool), token: &str| {
        let ask = if method.0 == Verb::Get { Ask::get(method.1, &query) } else { Ask::post(method.1, "{}") };
        world.ask(&ask.bearer(token))
    };
    let to_us = |session: &str| {
        let made = go(&world, &Ask::get("com.atproto.server.getServiceAuth", "aud=did:web:pds.test&lxm=com.atproto.repo.uploadBlob").bearer(session)).ok();
        Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"hello").bearer(&made.at("token"))
    };
    let is_over = |reply: &Reply| reply.status == 401 || reply.status == 400 && ["ExpiredToken", "InvalidToken"].contains(&reply.at("error").as_str());
    let uploads: Vec<Ask> = sessions.iter().map(|session| to_us(session)).collect();
    let is_fine = |sessions: &[String]| {
        for method in &methods {
            for session in sessions {
                let reply = ask(*method, session);
                // Whatever it did, the account is as before.
                change(&world, &did, |account| account.deactivated = None);
                if method.2 && *session != owner {
                    lacks_scope(&reply);
                } else {
                    assert!(!is_over(&reply), "{}: {}", method.1, reply.text());
                }
            }
        }
    };
    is_fine(&sessions);
    for (at, name) in ["phone", "tablet"].iter().enumerate() {
        world.ask(&uploads[at]).ok();
        go(&world, &revoke(&owner, name)).ok();
        let before = rows(&world, number, "");
        for method in &methods {
            is_revoked(&ask(*method, &sessions[at]));
        }
        is_revoked(&world.ask(&uploads[at]));
        assert!(rows(&world, number, "") == before);
    }
    // The other two go on, and the owner.
    is_fine(&sessions[2..]);
    is_fine(&[owner.clone()]);
    uploads[2..].iter().for_each(|upload| assert_eq!(world.ask(upload).status, 200));
}

/// The look at the token comes before the work, and the app password may be revoked in between.
#[test]
fn nothing_is_written_once_one_is_revoked() {
    let record = r#""collection":"com.example.a","record":{"$type":"com.example.a"}"#;
    let methods: [(&str, &str); 9] = [
        ("app.bsky.actor.putPreferences", r#"{"preferences":[]}"#),
        ("com.atproto.repo.createRecord", &format!(r#"{{"repo":"DID",{record}}}"#)),
        ("com.atproto.repo.putRecord", &format!(r#"{{"repo":"DID","rkey":"x",{record}}}"#)),
        ("com.atproto.repo.deleteRecord", r#"{"repo":"DID","collection":"com.example.a","rkey":"old"}"#),
        ("com.atproto.repo.applyWrites", r#"{"repo":"DID","writes":[{"$type":"com.atproto.repo.applyWrites#delete","collection":"com.example.a","rkey":"old"}]}"#),
        ("com.atproto.repo.uploadBlob", "a session"),
        ("com.atproto.repo.uploadBlob", "a token for this server"),
        ("com.atproto.identity.updateHandle", r#"{"handle":"renamed.pds.test"}"#),
        ("com.atproto.server.revokeAppPassword", r#"{"name":"car"}"#),
    ];
    for (method, body) in methods {
        for ends in [true, false] {
            let world = World::with(|config| config.appview = Some(crate::world::service("did:web:view.zz")));
            let made = account(&world, "alice");
            let (did, number, owner) = (made.at("did"), number_of(&world, &made), made.at("accessJwt"));
            for name in ["phone", "tv", "car"] {
                app_password(&world, &did, name, &format!("{name}-pass"), false);
            }
            let phone = go(&world, &sign_in(&did, "phone-pass")).ok().at("accessJwt");
            world.ask(&Ask::post("com.atproto.repo.createRecord", &format!(r#"{{"repo":"{did}","rkey":"old",{record}}}"#)).bearer(&owner)).ok();
            let ask = match body {
                "a session" => Ask::upload(method, "text/plain", b"hello").bearer(&phone),
                "a token for this server" => {
                    let made = go(&world, &Ask::get("com.atproto.server.getServiceAuth", &format!("aud=did:web:pds.test&lxm={method}")).bearer(&phone)).ok();
                    Ask::upload(method, "text/plain", b"hello").bearer(&made.at("token"))
                }
                _ => Ask::post(method, &body.replace("DID", &did)).bearer(&phone),
            };
            let all = move |server: &server::Server| {
                let of = |owner: u32| server.store.view(owner, Reads::Wait).unwrap().scan_meta(b"", None, 100_000).unwrap();
                (of(0), of(number), server.store.view(number, Reads::Wait).unwrap().head().unwrap().commit)
            };
            let after = Arc::new(Mutex::new(None));
            let (server, seen) = (world.server.clone(), after.clone());
            let mut job = revoke(&owner, if ends { "phone" } else { "tv" }).job();
            world.server.store.standin_meanwhile(Box::new(move || {
                assert!(matches!(job.run(&server, Reads::Wait), Step::Commit(..)));
                *seen.lock().unwrap() = Some(all(&server));
            }));
            let reply = world.ask(&ask);
            let is_same = all(&world.server) == after.lock().unwrap().take().unwrap_or_else(|| panic!("{method} writes nothing: {}", reply.text()));
            if ends {
                is_revoked(&reply);
            }
            assert_eq!((reply.status == 200, is_same), (!ends, ends), "{method}, {body}: {}", reply.text());
        }
    }
}

/// What a token says about it, and to whom.
#[test]
fn a_token_says_which_one_its_session_began_with() {
    let world = World::new();
    let made = account(&world, "alice");
    let (did, number) = (made.at("did"), number_of(&world, &made));
    let password = go(&world, &create(&made.at("accessJwt"), "phone")).ok().at("password");
    let mark = AppPassword::read(&row(&world, number, b"w/phone").unwrap()).unwrap().mark();
    assert!(mark.len() == 16 && marks(&world, number).is_empty());
    let session = go(&world, &sign_in(&did, &password)).ok();
    let written = marks(&world, number);
    assert_eq!(written, [(format!("q/{mark}"), Vec::new())]);
    // It's written once. Every other time would be a change, by which other requests of the app would have to begin again.
    let next = go(&world, &refresh(&session.at("refreshJwt"))).ok();
    let another = go(&world, &sign_in(&did, &password)).ok();
    for ask in [refresh(&another.at("refreshJwt")), sign_in(&did, &password)] {
        let mut job = ask.job();
        put(&world, number, vec![(written[0].0.clone().into_bytes(), Some(b"as it was".to_vec()))]);
        assert!(matches!(job.run(&world.server, Reads::Wait), Step::Commit(..)));
        assert_eq!(marks(&world, number)[0].1, b"as it was");
    }
    let says = |token: &str| claims(token).get("app").cloned();
    for reply in [&session, &next, &another] {
        assert!(says(&reply.at("accessJwt")) == Some(Json::Text(mark.clone())) && says(&reply.at("refreshJwt")).is_none());
    }
    // One of the owner's says nothing.
    assert!(says(&made.at("accessJwt")).is_none() && says(&go(&world, &sign_in(&did, "alice-pass")).ok().at("accessJwt")).is_none());
    // Another server learns nothing of it, also not from what we ask it for the app.
    let service = |session: &Reply, aud: &str| {
        let query = format!("aud={aud}&lxm=com.atproto.repo.uploadBlob");
        go(&world, &Ask::get("com.atproto.server.getServiceAuth", &query).bearer(&session.at("accessJwt"))).ok().at("token")
    };
    assert!(says(&service(&session, "did:web:pds.test")) == Some(Json::Text(mark)));
    assert!(says(&service(&made, "did:web:pds.test")).is_none());
    for aud in ["did:web:view.zz", "did:web:pds.test#atproto_pds", "did:web:pds.test.zz"] {
        assert!(says(&service(&session, aud)).is_none(), "{aud}");
    }
}

/// A token from before the update doesn't say it, and neither does one that somebody else made with the account's key.
#[test]
fn a_token_that_does_not_say_it() {
    let world = World::new();
    let made = account(&world, "alice");
    let (did, number) = (made.at("did"), number_of(&world, &made));
    app_password(&world, &did, "phone", "phone-pass", false);
    let phone = go(&world, &sign_in(&did, "phone-pass")).ok();
    // As an older version leaves it: neither the row nor the claim is there.
    put(&world, number, vec![(marks(&world, number)[0].0.clone().into_bytes(), None)]);
    let now = now_ms() / 1000;
    let parsed = |text: String| json::parse(text.as_bytes(), &Limits::RECORD).unwrap_or_else(|_| panic!("{text}"));
    let access = |scope: &str, more: &str| {
        let claims = parsed(format!(r#"{{"scope":"com.atproto.{scope}","aud":"did:web:pds.test","sub":"{did}","iat":{now},"exp":{}{more}}}"#, now + 7200));
        token::sign_hs256(&hash::HmacKey::new(b"a secret of the tests"), &parsed(r#"{"typ":"at+jwt","alg":"HS256"}"#.to_string()), &claims)
    };
    for scope in ["appPass", "appPassPrivileged"] {
        is_revoked(&go(&world, &session_of(&access(scope, ""))));
        // Nor is one good that says something else.
        for more in [r#","app":"""#, r#","app":"0011223344556677""#, r#","app":7"#, r#","app":null"#, r#","app":["x"]"#] {
            is_revoked(&go(&world, &session_of(&access(scope, more))));
        }
    }
    go(&world, &session_of(&access("access", ""))).ok();
    // The app refreshes, as it does whenever it hears that, and all is well.
    let next = go(&world, &refresh(&phone.at("refreshJwt"))).ok();
    go(&world, &session_of(&next.at("accessJwt"))).ok();
    assert_eq!(marks(&world, number).len(), 1);

    let key = key(&world, &made);
    let upload = |more: &str| {
        let claims = parsed(format!(r#"{{"iss":"{did}","aud":"did:web:pds.test","exp":{},"iat":{now},"lxm":"com.atproto.repo.uploadBlob","jti":"x"{more}}}"#, now + 60));
        world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"hello").bearer(&token::sign_service(&key, &claims)))
    };
    // It might be one of the owner's sessions, or be from before the update. Then it's good until it runs out, within the hour.
    upload("").ok();
    upload(&format!(r#","app":"{}""#, &marks(&world, number)[0].0[2..])).ok();
    for more in [r#","app":"""#, r#","app":"0011223344556677""#] {
        is_revoked(&upload(more));
    }
    for more in [r#","app":7"#, r#","app":null"#, r#","app":{}"#] {
        upload(more).is(401, "BadJwt", "poorly formatted jwt");
    }
}

/// Whichever of a revocation and a sign-in comes first, no token of that password is good after both.
#[test]
fn a_session_that_begins_while_one_is_revoked() {
    let begun = || {
        let world = World::new();
        let made = account(&world, "alice");
        let (did, number) = (made.at("did"), number_of(&world, &made));
        app_password(&world, &did, "phone", "phone-pass", false);
        (world, made.at("accessJwt"), did, number)
    };
    let (world, owner, did, number) = begun();
    // The first session: its mark isn't there yet when somebody looks what there is to remove.
    let answer = made_meanwhile(&world, &sign_in(&did, "phone-pass"), 0);
    go(&world, &revoke(&owner, "phone")).ok();
    let session = answer.try_recv().unwrap();
    is_revoked(&go(&world, &session_of(&session.at("accessJwt"))));
    is_revoked(&go(&world, &refresh(&session.at("refreshJwt"))));
    assert!(marks(&world, number).is_empty() && rows(&world, number, "w/").is_empty());

    // The other way round it doesn't begin.
    let (world, owner, did, number) = begun();
    meanwhile(&world, &revoke(&owner, "phone"));
    is_refused(&go(&world, &sign_in(&did, "phone-pass")));
    assert!(marks(&world, number).is_empty() && rows(&world, number, "s/").len() == 1);

    // Another one gets its name and has a session, all before the row goes. Then that session goes with it.
    let (world, owner, did, number) = begun();
    let old = go(&world, &sign_in(&did, "phone-pass")).ok();
    let (server, mut first) = (world.server.clone(), revoke(&owner, "phone").job());
    world.server.store.standin_meanwhile(Box::new(move || {
        assert!(matches!(first.run(&server, Reads::Wait), Step::Commit(..)));
        let another = AppPassword { hash: "another".to_string(), is_privileged: false, created: 1 };
        let mut batch = crate::hose::batch();
        batch.meta.push((number, b"w/phone".to_vec(), Some(another.write())));
        batch.meta.push((number, format!("q/{}", another.mark()).into_bytes(), Some(Vec::new())));
        assert!(server.store.submit(batch).is_ok());
    }));
    go(&world, &revoke(&owner, "phone")).ok();
    is_revoked(&go(&world, &session_of(&old.at("accessJwt"))));
    assert!(marks(&world, number).is_empty() && rows(&world, number, "w/").is_empty());
}

/// A row that can't be read says nothing about what its session may do, so that ends.
#[test]
fn one_whose_row_is_damaged() {
    let world = World::new();
    let made = account(&world, "alice");
    let (did, number, owner) = (made.at("did"), number_of(&world, &made), made.at("accessJwt"));
    let password = go(&world, &create(&owner, "phone")).ok().at("password");
    let session = go(&world, &sign_in(&did, &password)).ok();
    app_password(&world, &did, "tv", "tv-pass", false);
    let tv = go(&world, &sign_in(&did, "tv-pass")).ok();
    put(&world, number, vec![(b"w/phone".to_vec(), Some(b"\xa0".to_vec()))]);
    is_revoked(&go(&world, &refresh(&session.at("refreshJwt"))));
    is_refused(&go(&world, &sign_in(&did, &password)));
    go(&world, &list(&owner)).is(500, "InternalServerError", "Internal Server Error");
    // Its name leads out of that.
    go(&world, &create(&owner, "phone")).is(400, "InvalidRequest", "there is already an app password with this name");
    go(&world, &revoke(&owner, "phone")).ok();
    assert_eq!(names(&world, &owner), ["tv"]);
    // Nobody can tell which access tokens were its own, so all are over. The other apps get new ones by themselves.
    for old in [&session, &tv] {
        is_revoked(&go(&world, &session_of(&old.at("accessJwt"))));
    }
    is_revoked(&go(&world, &refresh(&session.at("refreshJwt"))));
    let next = go(&world, &refresh(&tv.at("refreshJwt"))).ok();
    go(&world, &session_of(&next.at("accessJwt"))).ok();
    go(&world, &session_of(&owner)).ok();
}

/// It takes another one's place while a program signs in with the first, or refreshes.
#[test]
fn one_that_is_replaced_meanwhile() {
    let world = World::new();
    let made = account(&world, "alice");
    let (did, number, owner) = (made.at("did"), number_of(&world, &made), made.at("accessJwt"));
    let password = go(&world, &create(&owner, "phone")).ok().at("password");
    let session = go(&world, &sign_in(&did, &password)).ok();
    let before = rows(&world, number, "s/").len();
    let (server, mut jobs) = (world.server.clone(), [revoke(&owner, "phone").job(), create(&owner, "phone").job()]);
    world.server.store.standin_meanwhile(Box::new(move || {
        for job in &mut jobs {
            assert!(matches!(job.run(&server, Reads::Wait), Step::Commit(..)));
        }
    }));
    is_refused(&go(&world, &sign_in(&did, &password)));
    assert_eq!(names(&world, &owner), ["phone"]);
    is_revoked(&go(&world, &refresh(&session.at("refreshJwt"))));
    assert_eq!(rows(&world, number, "s/").len(), before);

    // A refresh asks nobody for anything, so only its batch can come too late.
    let password = go(&world, &create(&owner, "tv")).ok().at("password");
    let session = go(&world, &sign_in(&did, &password)).ok();
    let before = rows(&world, number, "s/");
    meanwhile(&world, &revoke(&owner, "tv"));
    is_revoked(&go(&world, &refresh(&session.at("refreshJwt"))));
    assert!(rows(&world, number, "s/") == before);
}

// ---- A new password

/// The text of the last mail, and the code in it.
fn asks(world: &World, number: u32) -> (String, String) {
    for (key, _) in rows(world, number, "m/reset/") {
        age_code(world, number, &key, 2 * 60_000);
    }
    go(world, &request_reset("alice@example.com")).ok();
    let code = mailed(world, "password reset");
    (text(world.net.lock().unwrap().mails.last().unwrap(), "text"), code)
}

/// Whoever got at the account may have made one, so its owner has to be able to end them.
#[test]
fn a_new_password_ends_them_all() {
    let world = World::new();
    let made = account(&world, "alice");
    let (did, number, owner) = (made.at("did"), number_of(&world, &made), made.at("accessJwt"));
    let bob = account(&world, "bob");
    let bobs = go(&world, &create(&bob.at("accessJwt"), "phone")).ok().at("password");
    // The mail says what else goes, if there is anything.
    assert!(!asks(&world, number).0.contains("app password"));
    let password = go(&world, &create(&owner, "phone")).ok().at("password");
    let (one, _) = asks(&world, number);
    assert!(one.contains("\n\nIt works for 15 minutes. A new password also removes your app password. ") && one.contains("sign in with it will"), "{one}");
    for at in 1..MOST_APPS {
        app_password(&world, &did, &format!("app{at}"), &format!("password {at}"), at % 2 == 0);
    }
    put(&world, number, vec![(b"w/app50".to_vec(), Some(b"\xa0".to_vec()))]);
    let (all, code) = asks(&world, number);
    assert!(all.contains(" A new password also removes your 100 app passwords. ") && all.contains("sign in with one will"), "{all}");
    let session = go(&world, &sign_in(&did, &password)).ok();
    // Asking for it changes nothing, nor does a wrong code.
    go(&world, &reset("AAAAA-AAAAA", "new-pass")).is(400, "InvalidToken", "Token is invalid");
    assert_eq!(rows(&world, number, "w/").len(), MOST_APPS);

    assert_eq!(marks(&world, number).len(), 1);
    go(&world, &reset(&code, "new-pass")).ok();
    assert!(rows(&world, number, "w/").is_empty() && marks(&world, number).is_empty());
    is_revoked(&go(&world, &session_of(&session.at("accessJwt"))));
    for old in [password.as_str(), "password 1", "password 99"] {
        is_refused(&go(&world, &sign_in(&did, old)));
    }
    is_revoked(&go(&world, &refresh(&session.at("refreshJwt"))));
    is_revoked(&go(&world, &create(&owner, "thief")));
    // Its owner makes new ones, also with a name from before, and the old sessions don't come back.
    let mine = go(&world, &sign_in(&did, "new-pass")).ok().at("accessJwt");
    assert!(names(&world, &mine).is_empty());
    let again = go(&world, &create(&mine, "phone")).ok().at("password");
    let phone = go(&world, &sign_in(&did, &again)).ok();
    go(&world, &refresh(&phone.at("refreshJwt"))).ok();
    is_revoked(&go(&world, &refresh(&session.at("refreshJwt"))));
    // Nobody else's
    go(&world, &sign_in("bob.pds.test", &bobs)).ok();
}

/// A thief makes one more while the owner gets a new password: while that is hashed, and when each of the two batches knows nothing of the other.
#[test]
fn none_is_left_that_is_made_meanwhile() {
    for case in 0..3 {
        let world = World::new();
        let made = account(&world, "alice");
        let (did, number, owner) = (made.at("did"), number_of(&world, &made), made.at("accessJwt"));
        go(&world, &create(&owner, "before")).ok();
        let code = asks(&world, number).1;
        let (owners, thiefs) = (reset(&code, "new-pass"), create(&owner, "thief"));
        let mut made = None;
        match case {
            0 => {
                let walked = walk(&world, &owners, |_, stop| {
                    assert_eq!(*stop, Stop::Make);
                    made = Some(go(&world, &thiefs).ok());
                    Act::Go
                });
                walked.reply.ok();
            }
            1 => {
                let answer = made_meanwhile(&world, &thiefs, 0);
                go(&world, &owners).ok();
                made = Some(answer.try_recv().unwrap());
            }
            _ => {
                let answer = made_meanwhile(&world, &owners, 1);
                is_revoked(&go(&world, &thiefs));
                answer.try_recv().unwrap();
            }
        }
        if let Some(made) = made {
            is_refused(&go(&world, &sign_in(&did, &made.at("password"))));
        }
        assert!(rows(&world, number, "w/").is_empty(), "{case}");
        go(&world, &sign_in(&did, "new-pass")).ok();
    }
}

/// One is made while the mail is on its way. The mail doesn't know of it, and it goes like the others.
#[test]
fn one_that_the_mail_does_not_know_of() {
    let world = World::new();
    let made = account(&world, "alice");
    let owner = made.at("accessJwt");
    let walked = walk(&world, &request_reset("alice@example.com"), |_, _| {
        go(&world, &create(&owner, "phone")).ok();
        Act::Go
    });
    walked.reply.ok();
    assert_eq!((mails(&world), rows(&world, number_of(&world, &made), "w/").len()), (1, 1));
    assert!(!text(&world.net.lock().unwrap().mails[0], "text").contains("app password"));
    go(&world, &reset(&mailed(&world, "password reset"), "new-pass")).ok();
    assert!(rows(&world, number_of(&world, &made), "w/").is_empty());
}
