//! Signing in, refresh tokens, app passwords, and what a takedown does to all of them.

use super::steps::{Act, Stop, base64url_bytes, change, put, quick_hash, row, rows, text, walk};
use crate::world::{Ask, Reply, World, now_ms};
use cbor::{Limits, Value};
use json::Json;
use server::{AppPassword, Auth, Scope, Verb};
use std::sync::{Arc, Mutex};
use store::{Batch, Reads};

const SIGN_IN: &str = "com.atproto.server.createSession";
const REFRESH: &str = "com.atproto.server.refreshSession";
const DELETE: &str = "com.atproto.server.deleteSession";
const HOUR: u64 = 60 * 60 * 1000;

/// An account with the password `alice-pass`, and what it got when it signed up.
pub fn account(world: &World, name: &str) -> Reply {
    let body = format!(r#"{{"handle":"{name}.pds.test","email":"{name}@example.com","password":"{name}-pass"}}"#);
    walk(world, &Ask::post("com.atproto.server.createAccount", &body), |_, _| Act::Go).reply.ok()
}

pub fn sign_in(identifier: &str, password: &str) -> Ask {
    Ask::post(SIGN_IN, &format!(r#"{{"identifier":"{identifier}","password":"{password}"}}"#))
}

pub fn refresh(token: &str) -> Ask {
    Ask::poke(REFRESH).bearer(token)
}

pub fn go(world: &World, ask: &Ask) -> Reply {
    walk(world, ask, |_, _| Act::Go).reply
}

pub fn number_of(world: &World, reply: &Reply) -> u32 {
    world.server.store.account(&reply.at("did")).unwrap()
}

fn claims(token: &str) -> Json {
    let part = base64url_bytes(token.split('.').nth(1).unwrap());
    json::parse(&part, &Limits::RECORD).unwrap_or_else(|_| panic!("no claims"))
}

/// The scope of an access token, and the ID of a refresh token.
fn scope(reply: &Reply) -> String {
    text(&claims(&reply.at("accessJwt")), "scope")
}

pub fn jti(reply: &Reply) -> String {
    text(&claims(&reply.at("refreshJwt")), "jti")
}

/// The row of an app password.
pub fn app_row(world: &World, did: &str, password: &str, is_privileged: bool) -> Vec<u8> {
    let key = hash::hmac_sha256(&world.server.config.session_secret, b"app passwords");
    let hex: String = hash::hmac_sha256(&key, format!("{did}\0{password}").as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect();
    AppPassword { hash: format!("hmac-sha256:{hex}"), is_privileged, created: 0 }.write()
}

pub fn app_password(world: &World, did: &str, name: &str, password: &str, is_privileged: bool) {
    let number = world.server.store.account(did).unwrap();
    put(world, number, vec![(format!("w/{name}").into_bytes(), Some(app_row(world, did, password, is_privileged)))]);
}

/// Sets when a session ends.
fn ends(world: &World, number: u32, jti: &str, at: u64) {
    let key = format!("s/{jti}").into_bytes();
    let Ok(Value::Map(mut members)) = cbor::decode(&row(world, number, &key).unwrap(), &Limits::RECORD) else { panic!() };
    members.retain(|member| member.0 != "expires");
    members.push(("expires".into(), Value::Int(at as i64)));
    let mut value = Vec::new();
    cbor::encode(&cbor::map(members).unwrap(), &mut value);
    put(world, number, vec![(key, Some(value))]);
}

fn expiry(world: &World, number: u32, jti: &str) -> u64 {
    let Ok(row) = cbor::decode(&row(world, number, format!("s/{jti}").as_bytes()).unwrap(), &Limits::RECORD) else { panic!() };
    let Some(Value::Int(at)) = row.get("expires") else { panic!() };
    *at as u64
}

#[track_caller]
fn is_refused(reply: &Reply) {
    reply.is(401, "AuthenticationRequired", "Invalid identifier or password");
}

#[track_caller]
pub fn is_revoked(reply: &Reply) {
    reply.is(400, "ExpiredToken", "Token has been revoked");
}

#[track_caller]
pub fn is_down(reply: &Reply) {
    reply.is(401, "AccountTakedown", "Account has been taken down");
}

// ---- Signing in

#[test]
fn by_handle_did_or_address() {
    let world = World::new();
    let made = account(&world, "alice");
    let did = made.at("did");
    for identifier in ["alice.pds.test", "ALICE.pds.test", "alice@example.com", "Alice@Example.COM", did.as_str()] {
        let reply = go(&world, &sign_in(identifier, "alice-pass")).ok();
        assert_eq!((reply.at("did"), reply.at("handle")), (did.clone(), "alice.pds.test".to_string()));
        assert_eq!((reply.at("email"), reply.at("active")), ("alice@example.com".into(), "true".into()));
        assert_eq!((reply.at("emailConfirmed"), reply.at("emailAuthFactor")), ("false".into(), "false".into()));
        assert_eq!(reply.at("didDoc/id"), did);
        assert!(!reply.has("status"));
        assert_eq!(scope(&reply), "com.atproto.access");
        let now = now_ms() / 1000;
        let (access, refresh) = (claims(&reply.at("accessJwt")), claims(&reply.at("refreshJwt")));
        for (claims, age) in [(&access, 2 * 60 * 60), (&refresh, 90 * 24 * 60 * 60)] {
            assert_eq!((text(claims, "aud"), text(claims, "sub")), ("did:web:pds.test".into(), did.clone()));
            let Some(Json::Number(exp)) = claims.get("exp") else { panic!() };
            assert!(exp.parse::<u64>().unwrap().abs_diff(now + age) < 60, "{exp}");
        }
        assert!(access.get("jti").is_none());
        assert_eq!(text(&refresh, "scope"), "com.atproto.refresh");
    }
    // One for each, and that of the sign-up
    assert_eq!(rows(&world, number_of(&world, &made), "s/").len(), 6);
}

#[test]
fn nobody_learns_which_accounts_there_are() {
    let world = World::new();
    account(&world, "alice");
    let many = account(&world, "bob").at("did");
    app_password(&world, &many, "phone", "aaaa-bbbb-cccc-dddd", false);
    let down = account(&world, "carl").at("did");
    app_password(&world, &down, "phone", "aaaa-bbbb-cccc-dddd", true);
    change(&world, &down, |account| account.takedown = Some("x".into()));
    let bare = Ask::post("com.atproto.server.createAccount", r#"{"handle":"dora.pds.test","email":"dora@example.com"}"#);
    go(&world, &bare).ok();
    let submits = world.server.store.standin_submits();
    let long = "x".repeat(5000);
    for (identifier, password) in [
        ("alice.pds.test", "wrong"),
        ("alice@example.com", "wrong"),
        ("alice.pds.test", ""),
        ("alice.pds.test", "aaaa-bbbb-cccc-dddd"),
        ("bob.pds.test", "wrong"),
        ("bob.pds.test", "AAAA-bbbb-cccc-dddd"),
        // An account that is taken down, with a wrong password or an app password
        ("carl.pds.test", "wrong"),
        ("carl.pds.test", "aaaa-bbbb-cccc-dddd"),
        // Without a password
        ("dora.pds.test", "wrong"),
        ("dora@example.com", ""),
        ("nobody.pds.test", "alice-pass"),
        ("nobody.example.zz", "alice-pass"),
        ("nobody@example.com", "alice-pass"),
        ("did:plc:aaaaaaaaaaaaaaaaaaaaaaaa", "alice-pass"),
        ("@alice.pds.test", "alice-pass"),
        ("", ""),
        ("not a name", "x"),
        ("x@\\u0000", "\\u0000"),
        (long.as_str(), "x"),
        (&format!("{long}@example.com"), "x"),
    ] {
        let walked = walk(&world, &sign_in(identifier, password), |_, _| Act::Go);
        is_refused(&walked.reply);
        assert_eq!(walked.names(), ["check"], "{identifier}");
        assert_eq!(walked.reply.headers.get("retry-after"), None);
    }
    assert_eq!(world.server.store.standin_submits(), submits);

    // When there is no room for its hash, everybody hears the same too.
    for identifier in ["alice.pds.test", "carl.pds.test", "nobody.pds.test"] {
        let walked = walk(&world, &sign_in(identifier, "wrong"), |_, _| Act::Refuse);
        walked.reply.is(503, "NotEnoughResources", "Not Enough Resources");
    }
}

#[test]
fn a_password_that_is_too_long_is_not_hashed() {
    let world = World::new();
    account(&world, "alice");
    let is_too_long = |password: &str| {
        let walked = walk(&world, &sign_in("alice.pds.test", password), |_, _| Act::Go);
        match walked.stops.len() {
            0 => {
                let message = "Password too long. Consider resetting your password.";
                walked.reply.is(401, "AuthenticationRequired", message);
                true
            }
            _ => {
                is_refused(&walked.reply);
                false
            }
        }
    };
    assert!(is_too_long(&"x".repeat(513)));
    assert!(is_too_long(&"\u{1f600}".repeat(257)));
    assert!(!is_too_long(&"x".repeat(512)));
    assert!(!is_too_long(&"\u{1f600}".repeat(256)));
}

#[test]
fn a_second_factor_that_nobody_asked_for() {
    let world = World::new();
    let down = account(&world, "alice").at("did");
    let ask = |password: &str, token: &str| {
        let body = format!(r#"{{"identifier":"alice.pds.test","password":"{password}","authFactorToken":"{token}"}}"#);
        go(&world, &Ask::post(SIGN_IN, &body))
    };
    ask("alice-pass", "").ok();
    ask("alice-pass", "ABC").is(400, "InvalidToken", "Token is invalid");
    is_refused(&ask("wrong", "ABC"));
    change(&world, &down, |account| account.takedown = Some("x".into()));
    ask("alice-pass", "ABC").is(400, "InvalidToken", "Token is invalid");
}

#[test]
fn a_takedown() {
    let world = World::new();
    let made = account(&world, "alice");
    let did = made.at("did");
    let number = number_of(&world, &made);
    change(&world, &did, |account| account.takedown = Some("x".into()));
    is_down(&go(&world, &sign_in("alice.pds.test", "alice-pass")));
    is_down(&go(&world, &refresh(&made.at("refreshJwt"))));
    let get = |reply: &Reply| go(&world, &Ask::get("com.atproto.server.getSession", "").bearer(&reply.at("accessJwt")));
    get(&made).is(400, "InvalidRequest", &format!("Could not find user info for account: {did}"));

    // Its owner may still sign in to appeal, but not for long.
    let body = r#"{"identifier":"alice.pds.test","password":"alice-pass","allowTakendown":true}"#;
    let before = rows(&world, number, "s/").len();
    let appeal = go(&world, &Ask::post(SIGN_IN, body)).ok();
    assert_eq!((appeal.at("active"), appeal.at("status")), ("false".into(), "takendown".into()));
    assert_eq!(scope(&appeal), "com.atproto.takendown");
    get(&appeal).is(400, "InvalidToken", "Bad token scope");
    assert_eq!(rows(&world, number, "s/").len(), before);
    is_down(&go(&world, &refresh(&appeal.at("refreshJwt"))));
    change(&world, &did, |account| account.takedown = None);
    is_revoked(&go(&world, &refresh(&appeal.at("refreshJwt"))));
    go(&world, &refresh(&made.at("refreshJwt"))).ok();

    // `allowTakendown` changes nothing for others.
    assert_eq!(scope(&go(&world, &Ask::post(SIGN_IN, body)).ok()), "com.atproto.access");
}

#[test]
fn what_changes_while_somebody_signs_in() {
    // After the password was found right
    let world = World::new();
    let did = account(&world, "alice").at("did");
    let number = world.server.store.account(&did).unwrap();
    let before = rows(&world, number, "s/").len();
    let sign_in = sign_in("alice.pds.test", "alice-pass");
    let walked = walk(&world, &sign_in, |_, stop| {
        if let Stop::Check(_) = stop {
            change(&world, &did, |account| account.takedown = Some("x".into()));
        }
        Act::Go
    });
    is_down(&walked.reply);
    change(&world, &did, |account| account.takedown = None);

    let walked = walk(&world, &sign_in, |number_of_stop, _| {
        if number_of_stop == 0 {
            put(&world, number, vec![(b"p/".to_vec(), Some(quick_hash("another", &[1; 16]).into_bytes()))]);
        }
        Act::Go
    });
    is_refused(&walked.reply);
    assert_eq!(walked.names(), ["check", "check"]);

    // Nobody waits for a password that is another one each time.
    let mut salt = 1;
    let walked = walk(&world, &sign_in, |_, _| {
        salt += 1;
        put(&world, number, vec![(b"p/".to_vec(), Some(quick_hash("another", &[salt; 16]).into_bytes()))]);
        Act::Go
    });
    walked.reply.is(503, "NotEnoughResources", "Not Enough Resources");
    assert_eq!(walked.names(), ["check"; 8]);
    assert_eq!(rows(&world, number, "s/").len(), before);
}

// ---- App passwords

#[test]
fn app_passwords_and_their_sessions() {
    let world = World::new();
    let made = account(&world, "alice");
    let (did, number) = (made.at("did"), number_of(&world, &made));
    app_password(&world, &did, "phone", "aaaa-bbbb-cccc-dddd", false);
    app_password(&world, &did, "chat", "eeee-ffff-gggg-hhhh", true);
    let phone = go(&world, &sign_in("alice.pds.test", "aaaa-bbbb-cccc-dddd")).ok();
    let chat = go(&world, &sign_in("alice@example.com", "eeee-ffff-gggg-hhhh")).ok();
    assert_eq!((scope(&phone).as_str(), scope(&chat).as_str()), ("com.atproto.appPass", "com.atproto.appPassPrivileged"));
    let phone = go(&world, &refresh(&phone.at("refreshJwt"))).ok();
    let chat = go(&world, &refresh(&chat.at("refreshJwt"))).ok();
    assert_eq!((scope(&phone).as_str(), scope(&chat).as_str()), ("com.atproto.appPass", "com.atproto.appPassPrivileged"));

    // Whoever revokes one ends what it began.
    put(&world, number, vec![(b"w/phone".to_vec(), None)]);
    is_revoked(&go(&world, &refresh(&phone.at("refreshJwt"))));
    is_refused(&go(&world, &sign_in("alice.pds.test", "aaaa-bbbb-cccc-dddd")));
    go(&world, &refresh(&chat.at("refreshJwt"))).ok();
    go(&world, &refresh(&made.at("refreshJwt"))).ok();

    // Also while it signs in or refreshes
    let before = rows(&world, number, "s/").len();
    let store = world.server.clone();
    world.server.store.standin_meanwhile(Box::new(move || {
        let mut batch = crate::hose::batch();
        batch.meta.push((number, b"w/chat".to_vec(), None));
        assert!(store.store.submit(batch).is_ok());
    }));
    is_refused(&go(&world, &sign_in("alice.pds.test", "eeee-ffff-gggg-hhhh")));
    assert_eq!(rows(&world, number, "s/").len(), before);

    // Another account's isn't good for this one.
    let bob = account(&world, "bob").at("did");
    app_password(&world, &bob, "phone", "aaaa-bbbb-cccc-dddd", false);
    is_refused(&go(&world, &sign_in("alice.pds.test", "aaaa-bbbb-cccc-dddd")));
}

// ---- Refresh tokens

#[test]
fn a_token_that_is_used_twice_has_one_successor() {
    let world = World::new();
    let made = account(&world, "alice");
    let number = number_of(&world, &made);
    let first = go(&world, &refresh(&made.at("refreshJwt"))).ok();
    assert!(jti(&first) != jti(&made));
    assert_eq!((first.at("handle"), first.at("email")), ("alice.pds.test".into(), "alice@example.com".into()));
    // It lasts two hours from now on.
    assert!(expiry(&world, number, &jti(&made)).abs_diff(now_ms() + 2 * HOUR) < 60_000);
    ends(&world, number, &jti(&made), now_ms() + HOUR);
    let again = go(&world, &refresh(&made.at("refreshJwt"))).ok();
    assert_eq!(jti(&again), jti(&first));
    // A second use doesn't make that longer.
    assert!(expiry(&world, number, &jti(&made)) <= now_ms() + HOUR);
    assert_eq!(rows(&world, number, "s/").len(), 2);

    // The successor goes on, and the old one still leads to it.
    let second = go(&world, &refresh(&first.at("refreshJwt"))).ok();
    let late = go(&world, &refresh(&made.at("refreshJwt"))).ok();
    assert_eq!(jti(&late), jti(&first));
    assert_eq!(jti(&go(&world, &refresh(&late.at("refreshJwt"))).ok()), jti(&second));
    assert_eq!(rows(&world, number, "s/").len(), 3);

    // Its time is over.
    ends(&world, number, &jti(&made), now_ms() - 1);
    is_revoked(&go(&world, &refresh(&made.at("refreshJwt"))));
    go(&world, &refresh(&second.at("refreshJwt"))).ok();
    // The refresh tidied up.
    assert!(row(&world, number, format!("s/{}", jti(&made)).as_bytes()).is_none());
}

#[test]
fn refresh_tokens_that_lead_nowhere() {
    let world = World::new();
    let made = account(&world, "alice");
    let (did, number) = (made.at("did"), number_of(&world, &made));
    let bob = account(&world, "bob");
    // It counts for the account that it names only.
    put(&world, number, vec![(format!("s/{}", jti(&made)).into_bytes(), None)]);
    is_revoked(&go(&world, &refresh(&made.at("refreshJwt"))));
    let forged = |sub: &str, jti: &str| {
        let part = |text: &str| json::parse(text.as_bytes(), &Limits::RECORD).unwrap_or_else(|_| panic!("{text}"));
        let claims = format!(r#"{{"scope":"com.atproto.refresh","aud":"did:web:pds.test","sub":"{sub}","jti":"{jti}","iat":1,"exp":4102444800}}"#);
        token::sign_hs256(&hash::HmacKey::new(b"a secret of the tests"), &part(r#"{"typ":"refresh+jwt","alg":"HS256"}"#), &part(&claims))
    };
    is_revoked(&go(&world, &refresh(&forged(&did, &jti(&bob)))));
    is_revoked(&go(&world, &refresh(&forged(&did, &"x".repeat(1500)))));
    let nobody = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
    go(&world, &refresh(&forged(nobody, "x"))).is(400, "InvalidRequest", &format!("Could not find user info for account: {nobody}"));
    // An access token isn't one.
    go(&world, &refresh(&bob.at("accessJwt"))).is(400, "InvalidToken", "Token could not be verified");

    // Whoever deactivated the account can still come back.
    change(&world, &bob.at("did"), |account| account.deactivated = Some(1));
    let reply = go(&world, &refresh(&bob.at("refreshJwt"))).ok();
    assert_eq!((reply.at("active"), reply.at("status")), ("false".into(), "deactivated".into()));
    go(&world, &sign_in("bob.pds.test", "bob-pass")).ok();
}

#[test]
fn two_uses_at_once_have_one_successor() {
    let world = World::new();
    let made = account(&world, "alice");
    let number = number_of(&world, &made);
    let mut token = made.at("refreshJwt");
    for round in 1..60 {
        let ask = refresh(&token);
        let replies: Vec<Reply> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..4).map(|_| scope.spawn(|| go(&world, &ask))).collect();
            threads.into_iter().map(|thread| thread.join().unwrap()).collect()
        });
        let next = jti(&replies[0]);
        for reply in replies {
            let reply = reply.ok();
            assert_eq!(jti(&reply), next);
            token = reply.at("refreshJwt");
        }
        assert_eq!(rows(&world, number, "s/").len(), 1 + round);
    }
}

#[test]
fn sessions_that_ran_out_go_away() {
    let world = World::new();
    let made = account(&world, "alice");
    let number = number_of(&world, &made);
    let session = |expires: u64| {
        let mut value = Vec::new();
        cbor::encode(&cbor::map(vec![("expires".into(), Value::Int(expires as i64))]).unwrap(), &mut value);
        value
    };
    let later = now_ms() + HOUR;
    let row = |id: &str, expires| (format!("s/{id}").into_bytes(), Some(session(expires)));
    // As the server's own, so that each new one is as likely to come before any of them.
    let id = |seed: &[u8]| encoding::base64_encode(&hash::sha256(seed));
    let old = (0..200u32).map(|at| row(&id(&at.to_be_bytes()), 1));
    let kept = (0..20u32).map(|at| row(&id(&[at as u8]), later));
    // No session comes before the first of these, and none after the last.
    let ends = [row("!", 1), row("~", 1)];
    put(&world, number, old.chain(kept).chain(ends).collect());
    let count = |expires: u64| rows(&world, number, "s/").iter().filter(|row| row.1 == session(expires)).count();

    let mut token = made.at("refreshJwt");
    let mut left = count(1);
    assert_eq!(left, 202);
    let (mut requests, mut most) = (0, 0);
    while left > 0 {
        requests += 1;
        // Each makes a session that stays, so the last ones take longer: 183 requests as a rule, 1,709 at most in 20,000 simulated runs.
        assert!(requests < 3000, "{left} stay");
        if requests % 50 == 0 {
            go(&world, &sign_in("alice.pds.test", "alice-pass")).ok();
        } else {
            token = go(&world, &refresh(&token)).ok().at("refreshJwt");
        }
        let now = count(1);
        // No request does much of it, or an account with many sessions would be slow.
        assert!(left - now <= 4, "{left} to {now}");
        most = most.max(left - now);
        left = now;
        // After as many requests as there were sessions, most are gone: all as a rule, and all but 13 at worst in those runs.
        assert!(requests < 222 || left < 20, "{left} after {requests}");
    }
    // But no less than it may, while nearly all of them ran out.
    assert_eq!((count(later), most), (20, 4));
}

#[test]
fn deleted_sessions() {
    let world = World::new();
    let made = account(&world, "alice");
    let number = number_of(&world, &made);
    let ask = Ask::poke(DELETE).bearer(&made.at("refreshJwt"));
    for _ in 0..2 {
        let reply = go(&world, &ask).ok();
        assert!(reply.body.is_empty());
        assert!(rows(&world, number, "s/").is_empty());
    }
    is_revoked(&go(&world, &refresh(&made.at("refreshJwt"))));
    // An access token lasts until its time is over.
    go(&world, &Ask::get("com.atproto.server.getSession", "").bearer(&made.at("accessJwt"))).ok();
    go(&world, &Ask::poke(DELETE).bearer(&made.at("accessJwt"))).is(400, "InvalidToken", "Token could not be verified");
}

#[test]
fn sessions_are_made_once_however_often_it_is_tried() {
    for method in [SIGN_IN, REFRESH, DELETE] {
        // The first two are about the account, and have the right of way there after four.
        let most = if method == DELETE { 8 } else { 11 };
        for (conflicts, status) in [(most, 200), (most + 1, 503)] {
            let world = World::new();
            let made = account(&world, "alice");
            let number = number_of(&world, &made);
            let ask = match method {
                SIGN_IN => sign_in("alice.pds.test", "alice-pass"),
                REFRESH => refresh(&made.at("refreshJwt")),
                _ => Ask::poke(DELETE).bearer(&made.at("refreshJwt")),
            };
            world.server.store.standin_conflicts(conflicts);
            world.server.store.standin_cold(0);
            let mut colds = 0;
            let walked = walk(&world, &ask, |_, stop| {
                // The account's rows are cold too, once.
                if *stop == Stop::Cold && colds == 0 {
                    colds += 1;
                    world.server.store.standin_cold(number);
                }
                Act::Go
            });
            assert_eq!(walked.reply.status, status, "{method}: {}", walked.reply.text());
            if status == 503 {
                walked.reply.is(503, "NotEnoughResources", "Not Enough Resources");
            }
            let count = if status == 503 { 1 } else if method == DELETE { 0 } else { 2 };
            assert_eq!(rows(&world, number, "s/").len(), count, "{method}");
        }
    }
}

/// An access token says that it is good for two hours, and somebody may have stolen it. So no method takes one from before another password, a takedown or
/// its end.
#[test]
fn what_an_access_token_from_before_does() {
    let world = World::new();
    let made = account(&world, "alice");
    let did = made.at("did");
    let new_session = || {
        let body = format!(r#"{{"identifier":"{did}","password":"alice-pass","allowTakendown":true}}"#);
        go(&world, &Ask::post(SIGN_IN, &body)).ok().at("accessJwt")
    };
    // Every method that takes a session, whoever else it takes, and one that goes on to another server
    let mut methods: Vec<(Verb, &str, Option<Scope>)> = vec![(Verb::Get, "app.bsky.feed.getLikes", None)];
    for route in &server::ROUTES {
        let extra = match route.auth {
            Auth::Access { extra } | Auth::Owner { extra, .. } | Auth::AccessOrAdmin { extra } | Auth::AccessOrModerator { extra } => extra,
            Auth::AccessOrService => None,
            Auth::Reader { extra } => extra,
            Auth::Writer => None,
            Auth::None | Auth::Refresh { .. } | Auth::Admin | Auth::Ours | Auth::Pull | Auth::Moderator | Auth::ServiceOrNobody | Auth::Credential | Auth::Server | Auth::Courier => continue,
        };
        methods.push((if route.verb == Verb::Get { Verb::Get } else { Verb::Post }, route.nsid, extra));
    }
    assert!(methods.len() > 40, "{}", methods.len());
    // The parameters are looked at first, so they have to be right for all of them.
    let blob = "bafkreihdwdcefgh4dqkjv67uzcmw7ojee6xedzdetojuzjevtenxquvyku";
    let query = format!(
        "space=at:space/{did}/a.b.c/x&actor={did}&actors={did}&uri=at://{did}/a.b.c/x&feed=at://{did}/a.b.c/x&did={did}&repo={did}&collection=a.b.c&rkey=x&cid={blob}&cids={blob}&aud={did}\
         &lxm=com.atproto.server.createAccount"
    );
    let ask = |method: &(Verb, &str, Option<Scope>), token: &str| {
        let ask = if method.0 == Verb::Get { Ask::get(method.1, &query) } else { Ask::post(method.1, "{}") };
        world.ask(&ask.bearer(token))
    };
    let is_over = |reply: &Reply| reply.status == 401 || reply.status == 400 && reply.at("error") == "ExpiredToken";
    let mut old = vec![made.at("accessJwt")];
    // A new password, or the end of a takedown
    for epoch in 1..3 {
        change(&world, &did, |account| account.epoch = epoch);
        let new = new_session();
        for method in &methods {
            let before = world.server.store.standin_submits();
            for token in &old {
                is_revoked(&ask(method, token));
            }
            assert_eq!(world.server.store.standin_submits(), before, "{}", method.1);
            let reply = ask(method, &new);
            assert!(!is_over(&reply), "{}: {}", method.1, reply.text());
            // Whatever it did, the account is as before.
            change(&world, &did, |account| account.deactivated = None);
        }
        old.push(new);
    }
    // During a takedown they hear of that. The owner may leave, with a new session.
    change(&world, &did, |account| (account.epoch, account.takedown) = (3, Some("case".into())));
    let leaving = new_session();
    for method in &methods {
        for token in &old {
            is_down(&ask(method, token));
        }
        let reply = ask(method, &leaving);
        // Without an AppView the preferences are elsewhere, and there it may ask for nothing.
        let may_ask = method.2 == Some(Scope::Takendown) && method.1 != "app.bsky.actor.getPreferences";
        assert_eq!(reply.text().contains("Bad token scope"), !may_ask, "{}: {}", method.1, reply.text());
        assert!(!is_over(&reply), "{}: {}", method.1, reply.text());
    }
    // That session is over with the takedown, and hears so wherever it asks. "Bad token scope" is no reason for an app to ask for the password.
    change(&world, &did, |account| (account.epoch, account.takedown) = (4, None));
    for method in &methods {
        is_revoked(&ask(method, &leaving));
    }
}

/// The look at the token comes before the work, and whoever ends all sessions may do so in between. So every batch counts only as long as the session does.
#[test]
fn nothing_is_written_once_a_session_has_ended() {
    let record = r#""collection":"com.example.a","record":{"$type":"com.example.a"}"#;
    let methods: [(&str, &str); 17] = [
        ("app.bsky.actor.putPreferences", r#"{"preferences":[]}"#),
        ("com.atproto.repo.createRecord", &format!(r#"{{"repo":"DID",{record}}}"#)),
        ("com.atproto.repo.putRecord", &format!(r#"{{"repo":"DID","rkey":"x",{record}}}"#)),
        ("com.atproto.repo.deleteRecord", r#"{"repo":"DID","collection":"com.example.a","rkey":"old"}"#),
        ("com.atproto.repo.applyWrites", r#"{"repo":"DID","writes":[{"$type":"com.atproto.repo.applyWrites#delete","collection":"com.example.a","rkey":"old"}]}"#),
        ("com.atproto.repo.uploadBlob", ""),
        ("com.atproto.identity.updateHandle", r#"{"handle":"renamed.pds.test"}"#),
        ("com.atproto.identity.requestPlcOperationSignature", ""),
        ("com.atproto.server.activateAccount", ""),
        ("com.atproto.server.deactivateAccount", "{}"),
        ("com.atproto.server.createAppPassword", r#"{"name":"new"}"#),
        ("com.atproto.server.revokeAppPassword", r#"{"name":"phone"}"#),
        ("com.atproto.server.requestAccountDelete", ""),
        ("com.atproto.server.requestEmailConfirmation", ""),
        ("com.atproto.server.requestEmailUpdate", ""),
        ("com.atproto.server.updateEmail", r#"{"email":"other@example.com"}"#),
        ("com.atproto.server.confirmEmail", ""),
    ];
    for (method, body) in methods {
        for ends in [true, false] {
            let world = World::with(|config| config.appview = Some(crate::world::service("did:web:view.zz")));
            let made = account(&world, "alice");
            let (did, number, token) = (made.at("did"), number_of(&world, &made), made.at("accessJwt"));
            app_password(&world, &did, "phone", "phone-pass", false);
            world.ask(&Ask::post("com.atproto.repo.createRecord", &format!(r#"{{"repo":"{did}","rkey":"old",{record}}}"#)).bearer(&token)).ok();
            let ask = match method {
                "com.atproto.repo.uploadBlob" => Ask::upload(method, "text/plain", b"hello"),
                "com.atproto.server.confirmEmail" => {
                    go(&world, &Ask::poke("com.atproto.server.requestEmailConfirmation").bearer(&token)).ok();
                    let mail = text(world.net.lock().unwrap().mails.last().unwrap(), "text");
                    let code = mail.lines().find(|line| line.len() == 11 && line.as_bytes()[5] == b'-').expect("no code").to_string();
                    Ask::post(method, &format!(r#"{{"email":"alice@example.com","token":"{code}"}}"#))
                }
                "com.atproto.server.requestEmailUpdate" => {
                    change(&world, &did, |account| account.confirmed = Some(1));
                    Ask::poke(method)
                }
                "com.atproto.server.activateAccount" => {
                    change(&world, &did, |account| account.deactivated = Some(1));
                    Ask::poke(method)
                }
                _ if body.is_empty() => Ask::poke(method),
                _ => Ask::post(method, &body.replace("DID", &did)),
            };
            let all = move |server: &server::Server| {
                let of = |owner: u32| server.store.view(owner, Reads::Wait).unwrap().scan_meta(b"", None, 100_000).unwrap();
                (of(0), of(number), server.store.view(number, Reads::Wait).unwrap().head().unwrap().commit)
            };
            let after = Arc::new(Mutex::new(None));
            let (server, seen) = (world.server.clone(), after.clone());
            let mut account = server::Account::read(&row(&world, number, b"a/").unwrap()).unwrap();
            world.server.store.standin_meanwhile(Box::new(move || {
                account.epoch += ends as u64;
                let meta = vec![(number, b"a/".to_vec(), Some(account.write()))];
                let batch = Batch { expect: Vec::new(), accounts: Vec::new(), commits: Vec::new(), meta, deletions: Vec::new(), events: Vec::new() };
                assert!(server.store.submit(batch).is_ok());
                *seen.lock().unwrap() = Some(all(&server));
            }));
            let reply = world.ask(&ask.bearer(&token));
            let same = all(&world.server) == after.lock().unwrap().take().unwrap_or_else(|| panic!("{method} writes nothing: {}", reply.text()));
            if ends {
                is_revoked(&reply);
                assert!(same, "{method}");
            } else {
                // Without that it does what it should, so the case above says something.
                assert!(reply.status == 200 && !same, "{method}: {}", reply.text());
            }
        }
    }
}

/// An account can go, and another one come for its DID, while a request runs. Then the look at the token found nobody, and the method finds an account that the token isn't for.
#[test]
fn an_account_that_comes_after_the_look_at_the_token() {
    let world = World::with(|config| config.appview = Some(crate::world::service("did:web:view.zz")));
    let made = account(&world, "alice");
    let (did, token) = (made.at("did"), made.at("accessJwt"));
    let batch = Batch { expect: vec![], accounts: vec![], commits: vec![], meta: vec![], deletions: vec![number_of(&world, &made)], events: vec![] };
    assert!(world.server.store.submit(batch).is_ok());
    let real = server::find_route("app.bsky.actor.putPreferences").unwrap();
    let route: &'static server::Route = Box::leak(Box::new(server::Route {
        // The method begins only when the token was looked at.
        handler: |turn| {
            let (did, store) = (turn.who.did().unwrap().to_string(), &turn.server.store);
            if store.account(&did).is_none() {
                let number = store.reserve_account();
                let account = server::Account {
                    handle: "alice.pds.test".into(),
                    email: None,
                    created: 1,
                    confirmed: None,
                    deactivated: None,
                    delete_after: None,
                    takedown: None,
                    no_invites: false,
                    epoch: now_ms(),
                    wants_code: false,
                    readdressed: None,
                    looked: None,
                    invite: None,
                };
                let batch = Batch { expect: vec![], accounts: vec![(number, did)], commits: vec![], meta: vec![(number, b"a/".to_vec(), Some(account.write()))], deletions: vec![], events: vec![] };
                assert!(store.submit(batch).is_ok());
            }
            (server::find_route("app.bsky.actor.putPreferences").unwrap().handler)(turn)
        },
        ..*real
    }));
    let mut job = Ask::post("app.bsky.actor.putPreferences", r#"{"preferences":[{"$type":"app.bsky.actor.defs#adultContentPref","enabled":true}]}"#).bearer(&token).job_of(route);
    is_revoked(&world.finish(&mut job, Reads::Wait));
    let number = world.server.store.account(&did).unwrap();
    assert_eq!(rows(&world, number, "").into_iter().map(|row| row.0).collect::<Vec<_>>(), ["a/"]);
}

/// refreshSession goes by the session's own row. Signing out does too, and that takes a token which is over, as in the reference: an app that signs out has to
/// hear that it is done, and nothing but that session's row goes.
#[test]
fn what_a_refresh_token_from_before_does() {
    let world = World::new();
    let made = account(&world, "alice");
    let (did, number) = (made.at("did"), number_of(&world, &made));
    let sessions = || rows(&world, number, "s/").into_iter().map(|row| row.0).collect::<Vec<String>>();
    let sign_in = || go(&world, &Ask::post(SIGN_IN, &format!(r#"{{"identifier":"{did}","password":"alice-pass","allowTakendown":true}}"#))).ok();
    let mut old = made;
    // A new password, a takedown, and its end
    for (epoch, takedown) in [(1, None), (2, Some("x".to_string())), (3, None)] {
        let mut account = server::Account::read(&row(&world, number, b"a/").unwrap()).unwrap();
        (account.epoch, account.takedown) = (epoch, takedown.clone());
        let batch = Batch { expect: Vec::new(), accounts: Vec::new(), commits: Vec::new(), meta: vec![(number, b"a/".to_vec(), Some(account.write()))], deletions: Vec::new(), events: Vec::new() };
        if epoch < 3 {
            // Right before the refresh takes effect. The answer that was ready has a token of the old epoch, and isn't given.
            let server = world.server.clone();
            world.server.store.standin_meanwhile(Box::new(move || assert!(server.store.submit(batch).is_ok())));
        } else {
            // During a takedown nothing is refreshed.
            assert!(world.server.store.submit(batch).is_ok());
        }
        let is_over = |reply: &Reply| if takedown.is_some() { is_down(reply) } else { is_revoked(reply) };
        let before = sessions();
        let ask = refresh(&old.at("refreshJwt"));
        is_over(&go(&world, &ask));
        is_over(&go(&world, &ask));
        assert!(sessions().iter().all(|key| before.contains(key)));

        let new = sign_in();
        let before = sessions();
        assert_eq!(go(&world, &Ask::poke(DELETE).bearer(&old.at("refreshJwt"))).ok().body.len(), 0);
        is_over(&go(&world, &ask));
        let left: Vec<String> = before.into_iter().filter(|key| *key != format!("s/{}", jti(&old))).collect();
        assert_eq!(sessions(), left);
        // One that began during a takedown is never refreshed.
        assert_eq!(left.contains(&format!("s/{}", jti(&new))), takedown.is_none());
        old = new;
    }
}

/// The program from before said no epoch in an access token, also where the account had one. Such a token is refused, but whoever is signed in stays so: the
/// session's row has always had its epoch.
#[test]
fn what_an_older_program_gave() {
    let world = World::new();
    let made = account(&world, "alice");
    let did = made.at("did");
    // All sessions ended once, and then somebody signed in.
    change(&world, &did, |account| account.epoch = 2);
    let session = go(&world, &sign_in(&did, "alice-pass")).ok();
    let access = session.at("accessJwt");
    let Json::Object(mut said) = claims(&access) else { panic!() };
    let known = said.len();
    said.retain(|member| member.0 != "epoch");
    assert_eq!(said.len() + 1, known);
    let header = json::parse(&base64url_bytes(access.split('.').next().unwrap()), &Limits::RECORD).ok().unwrap();
    let older = token::sign_hs256(&hash::HmacKey::new(&world.server.config.session_secret), &header, &Json::Object(said));
    let who = |token: &str| go(&world, &Ask::get("com.atproto.server.getSession", "").bearer(token));
    is_revoked(&who(&older));
    assert!(claims(&session.at("refreshJwt")).get("epoch").is_none());
    let next = go(&world, &refresh(&session.at("refreshJwt"))).ok().at("accessJwt");
    assert!(claims(&next).get("epoch") == Some(&Json::Number("2".into())));
    assert_eq!(who(&next).ok().at("did"), did);
}
