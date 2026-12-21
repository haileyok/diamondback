//! Tokens for other servers: what is in one, and who gets none.

use super::sessions::{app_password, go, number_of, sign_in};
use super::status::{DOWN, order};
use super::steps::{Stranger, change, put, row};
use crate::world::{Ask, Reply, World, document, now_ms, service};
use curve::{Curve, SecretKey};
use json::Json;
use server::{Auth, Verb};
use std::collections::BTreeSet;
use std::sync::Arc;
use store::Reads;

const GET: &str = "com.atproto.server.getServiceAuth";
const VIEW: &str = "did:web:view.test";
const TAKE_DOWN: &str = "com.atproto.admin.updateSubjectStatus";
const SEND_EMAIL: &str = "com.atproto.admin.sendEmail";

/// Each of them manages an account.
pub const PROTECTED: [&str; 16] = [
    "com.atproto.admin.sendEmail", "com.atproto.identity.requestPlcOperationSignature", "com.atproto.identity.signPlcOperation",
    "com.atproto.identity.updateHandle", "com.atproto.server.activateAccount", "com.atproto.server.confirmEmail",
    "com.atproto.server.createAppPassword", "com.atproto.server.deactivateAccount", "com.atproto.server.getAccountInviteCodes",
    "com.atproto.server.getSession", "com.atproto.server.listAppPasswords", "com.atproto.server.requestAccountDelete",
    "com.atproto.server.requestEmailConfirmation", "com.atproto.server.requestEmailUpdate", "com.atproto.server.revokeAppPassword",
    "com.atproto.server.updateEmail",
];

fn ask(world: &World, token: &str, query: &str) -> Reply {
    world.ask(&Ask::get(GET, query).bearer(token))
}

fn text(claims: &Json, name: &str) -> String {
    claims.get(name).and_then(|it| it.text()).unwrap_or_else(|| panic!("no {name}")).to_string()
}

fn seconds(claims: &Json, name: &str) -> u64 {
    match claims.get(name) {
        Some(Json::Number(number)) => number.parse().unwrap(),
        _ => panic!("no {name}"),
    }
}

/// The secret that the account's document has the public key of.
pub fn key(world: &World, account: &Reply) -> SecretKey {
    let row = row(world, number_of(world, account), b"k/sign").unwrap();
    SecretKey::from_bytes(if row[0] == 1 { Curve::K256 } else { Curve::P256 }, &row[1..].try_into().unwrap()).unwrap()
}

/// Its claims, if the account's key signed it.
pub fn claims(world: &World, account: &Reply, token: &str) -> Json {
    let parsed = token::parse_service(token).unwrap_or_else(|_| panic!("not a service token: {token}"));
    assert!(parsed.verify(&key(world, account).public()).is_ok(), "another key signed it");
    assert_eq!(text(parsed.header(), "typ"), "JWT");
    assert_eq!(text(parsed.claims(), "iss"), account.at("did"));
    parsed.claims().clone()
}

fn names(json: &Json) -> Vec<String> {
    let Json::Object(members) = json else { panic!("not an object") };
    members.iter().map(|member| member.0.clone()).collect()
}

#[test]
fn what_a_token_says() {
    let world = World::new();
    let alice = world.account("alice");
    let session = alice.at("accessJwt");
    let before = now_ms() / 1000;

    let reply = ask(&world, &session, &format!("aud={VIEW}&lxm=app.bsky.feed.getTimeline")).ok();
    assert_eq!(reply.headers.get("cache-control"), Some("private"));
    let one = claims(&world, &alice, &reply.at("token"));
    assert_eq!(names(&one), ["iat", "iss", "aud", "exp", "lxm", "jti"]);
    assert_eq!((text(&one, "aud").as_str(), text(&one, "lxm").as_str()), (VIEW, "app.bsky.feed.getTimeline"));
    assert!((before..=now_ms() / 1000).contains(&seconds(&one, "iat")));
    assert_eq!(seconds(&one, "exp"), seconds(&one, "iat") + 60);

    // What was asked for is in it as it was asked for.
    let until = before + 1800;
    let query = format!("aud={VIEW}#some_service&lxm=App.Bsky.feed.getTimeline&exp={until}");
    let two = claims(&world, &alice, &ask(&world, &session, &query).ok().at("token"));
    assert_eq!((text(&two, "aud"), text(&two, "lxm")), (format!("{VIEW}#some_service"), "App.Bsky.feed.getTimeline".into()));
    assert_eq!(seconds(&two, "exp"), until);

    // For every method, which the service can see from there being none.
    let all = claims(&world, &alice, &ask(&world, &session, &format!("aud={VIEW}")).ok().at("token"));
    assert_eq!(names(&all), ["iat", "iss", "aud", "exp", "jti"]);
    assert_eq!(seconds(&all, "exp"), seconds(&all, "iat") + 60);
}

#[test]
fn no_id_comes_twice() {
    let world = World::new();
    let alice = world.account("alice");
    let session = alice.at("accessJwt");
    let id = |_| text(&claims(&world, &alice, &ask(&world, &session, &format!("aud={VIEW}")).ok().at("token")), "jti");
    let ids: BTreeSet<String> = (0..50).map(id).collect();
    assert_eq!(ids.len(), 50);
    assert!(ids.iter().all(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit())), "{ids:?}");
}

#[test]
fn which_audience_a_token_can_have() {
    let world = World::new();
    let session = world.account("alice").at("accessJwt");
    let of = |aud: &str| ask(&world, &session, &format!("aud={aud}&lxm=app.bsky.feed.getTimeline"));
    for aud in [
        "did:plc:abcdefghijklmnopqrstuvwx", "did:plc:234567abcdefghijklmnopqr#bsky_appview", "did:web:view.test", "did:web:localhost",
        "did:web:localhost%3A2583", "did:web:view.test#a-b._~!$'()*+,;:@/?%3A",
    ] {
        assert_eq!(of(aud).status, 200, "{aud}");
    }
    for aud in [
        "did:plc:abcdefghijklmnopqrstuvw", "did:plc:abcdefghijklmnopqrstuvwxy", "did:plc:abcdefghijklmnopqrstuvw1", "did:plc:ABCDEFGHIJKLMNOPQRSTUVWX",
        "did:web:view.test:path", "did:web:view.test%3A443", "did:web:view.test%2Fx", "did:key:zQ3shokFTS3brHcDQrn82RUDfCZESWL1ZdCEJwekUDPQiYBme",
        "did:web:view.test#", "did:web:view.test#a#b", "did:web:view.test#a b", "did:web:view.test#%4", "did:web:view.test#%zz", "did:web:view.test#ü",
    ] {
        let reply = of(aud);
        assert_eq!((aud, reply.status, reply.at("message").as_str()), (aud, 400, "aud must be a valid atproto DID or did#serviceId reference"));
    }
}

#[test]
fn when_a_token_may_run_out() {
    let world = World::new();
    let alice = world.account("alice");
    let session = alice.at("accessJwt");
    let now = (now_ms() / 1000) as i64;
    let at = |exp: i64, more: &str| ask(&world, &session, &format!("aud={VIEW}{more}&exp={exp}"));
    let named = "&lxm=app.bsky.feed.getTimeline";
    for (exp, more) in [(now + 30, ""), (now + 58, ""), (now + 30, named), (now + 3595, named)] {
        let claims = claims(&world, &alice, &at(exp, more).ok().at("token"));
        assert_eq!(seconds(&claims, "exp") as i64, exp);
    }
    for exp in [now - 1, 1, -1, -9_007_199_254_740_991] {
        at(exp, named).is(400, "BadExpiration", "expiration is in past");
    }
    for exp in [now + 3700, now * 1000, 9_007_199_254_740_991] {
        at(exp, named).is(400, "BadExpiration", "cannot request a token with an expiration more than an hour in the future");
    }
    let message = "cannot request a method-less token with an expiration more than a minute in the future";
    at(now + 90, "").is(400, "BadExpiration", message);
    // As in the reference: it isn't checked, and nobody accepts what comes of it.
    assert_eq!(seconds(&claims(&world, &alice, &at(0, "").ok().at("token")), "exp"), 0);
}

#[test]
fn nobody_gets_a_token_to_manage_an_account() {
    let world = World::new();
    let session = world.account("alice").at("accessJwt");
    for method in PROTECTED {
        for method in [method.to_string(), method.replace("com.atproto", "COM.ATPROTO"), method.to_lowercase()] {
            let reply = ask(&world, &session, &format!("aud={VIEW}&lxm={method}"));
            let message = format!("cannot request a service auth token for the following protected method: {method}");
            reply.is(400, "InvalidRequest", &message);
        }
    }
    for method in [GET, "com.atproto.SERVER.getserviceauth"] {
        ask(&world, &session, &format!("aud={VIEW}&lxm={method}")).is(400, "InvalidRequest", "may not generate auth tokens recursively");
    }
    // An account that is here needs it for somewhere else only.
    for (aud, method) in [("did:web:pds.test", "createAccount"), ("did:web:pds.test#atproto_pds", "createaccount")] {
        let reply = ask(&world, &session, &format!("aud={aud}&lxm=com.atproto.server.{method}"));
        reply.is(400, "InvalidRequest", "may not generate createAccount tokens for this server");
    }
    assert_eq!(ask(&world, &session, &format!("aud={VIEW}&lxm=com.atproto.server.createAccount")).status, 200);
    assert_eq!(ask(&world, &session, "aud=did:web:pds.test&lxm=com.atproto.repo.uploadBlob").status, 200);
}

#[test]
fn an_app_password_gets_no_messages_and_no_new_home() {
    let world = World::new();
    let alice = world.account("alice");
    app_password(&world, &alice.at("did"), "reader", "aaaa-bbbb-cccc-dddd", false);
    app_password(&world, &alice.at("did"), "chatter", "eeee-ffff-gggg-hhhh", true);
    let token = |password: &str| go(&world, &sign_in("alice.pds.test", password)).ok().at("accessJwt");
    let (plain, privileged) = (token("aaaa-bbbb-cccc-dddd"), token("eeee-ffff-gggg-hhhh"));
    for method in ["chat.bsky.convo.listConvos", "CHAT.Bsky.convo.getLog", "com.atproto.server.createAccount", "com.atproto.server.createaccount"] {
        let query = format!("aud={VIEW}&lxm={method}");
        let message = format!("insufficient access to request a service auth token for the following method: {method}");
        ask(&world, &plain, &query).is(400, "InvalidRequest", &message);
        assert_eq!(ask(&world, &privileged, &query).status, 200, "{method}");
    }
    // One without a method would do for those as well, and for what a privileged one doesn't get either.
    let refusal = "insufficient access to request a service auth token for every method. lxm must name one";
    for session in [&plain, &privileged] {
        for query in ["aud=did:web:chat.zz".to_string(), format!("aud=did:web:chat.zz&exp={}", now_ms() / 1000 + 30)] {
            ask(&world, session, &query).is(400, "InvalidRequest", refusal);
        }
    }
    assert_eq!(ask(&world, &alice.at("accessJwt"), "aud=did:web:chat.zz").status, 200);
    for method in ["app.bsky.feed.getTimeline", "chat.bskyish.convo.listConvos", "com.atproto.server.createAccounts"] {
        assert_eq!(ask(&world, &plain, &format!("aud={VIEW}&lxm={method}")).status, 200, "{method}");
    }
}

/// The moderation service may have its account here, and its token takes down everybody else's.
#[test]
fn an_app_password_moderates_nobody() {
    let mut world = World::new();
    let mods = world.account("mods");
    Arc::get_mut(&mut world.server).unwrap().config.moderation = Some(service(&mods.at("did")));
    app_password(&world, &mods.at("did"), "plain", "aaaa-bbbb-cccc-dddd", false);
    app_password(&world, &mods.at("did"), "privileged", "eeee-ffff-gggg-hhhh", true);
    let bob = world.account("bob");
    let order = format!(r#"{{"subject":{{"$type":"com.atproto.admin.defs#repoRef","did":"{}"}},"takedown":{{"applied":true}}}}"#, bob.at("did"));
    let is_here = || world.ask(&sign_in("bob.pds.test", "bob-pass")).status == 200;
    for password in ["aaaa-bbbb-cccc-dddd", "eeee-ffff-gggg-hhhh"] {
        let session = go(&world, &sign_in("mods.pds.test", password)).ok().at("accessJwt");
        for method in [TAKE_DOWN, "com.atproto.admin.getAccountInfo", "COM.atproto.Admin.x"] {
            for aud in ["did:web:pds.test", "did:web:pds.test#atproto_pds", VIEW] {
                let message = format!("insufficient access to request a service auth token for the following method: {method}");
                ask(&world, &session, &format!("aud={aud}&lxm={method}")).is(400, "InvalidRequest", &message);
            }
        }
        // One that has another method is no good for it.
        let token = ask(&world, &session, "aud=did:web:pds.test&lxm=com.atproto.administration.x").ok().at("token");
        let answer = world.ask(&Ask::post(TAKE_DOWN, &order).bearer(&token));
        assert_eq!((answer.status, answer.at("error").as_str()), (401, "BadJwtLexiconMethod"));
        assert!(is_here());
    }
    // Nor is one for every method, which its own password gets.
    let token = ask(&world, &mods.at("accessJwt"), "aud=did:web:pds.test").ok().at("token");
    let answer = world.ask(&Ask::post(TAKE_DOWN, &order).bearer(&token));
    assert_eq!((answer.status, answer.at("error").as_str()), (401, "BadJwtLexiconMethod"));
    assert!(is_here());
    let token = ask(&world, &mods.at("accessJwt"), &format!("aud=did:web:pds.test&lxm={TAKE_DOWN}")).ok().at("token");
    world.ask(&Ask::post(TAKE_DOWN, &order).bearer(&token)).ok();
    assert!(!is_here());
}

#[test]
fn whoever_is_taken_down_may_only_leave() {
    let world = World::new();
    let alice = world.account("alice");
    let before = alice.at("accessJwt");
    assert_eq!(ask(&world, &before, &format!("aud={VIEW}")).status, 200);
    let order = format!(
        r#"{{"subject":{{"$type":"com.atproto.admin.defs#repoRef","did":"{}"}},"takedown":{{"applied":true}}}}"#,
        alice.at("did")
    );
    world.ask(&Ask::post("com.atproto.admin.updateSubjectStatus", &order).admin()).ok();
    let body = r#"{"identifier":"alice.pds.test","password":"alice-pass","allowTakendown":true}"#;
    let session = world.ask(&Ask::post("com.atproto.server.createSession", body)).ok().at("accessJwt");
    for query in ["", "&lxm=app.bsky.feed.getTimeline", "&lxm=chat.bsky.convo.listConvos", "&lxm=com.atproto.repo.uploadBlob"] {
        ask(&world, &session, &format!("aud={VIEW}{query}")).is(400, "InvalidToken", "Bad token scope");
        // A session from before gets none at all.
        ask(&world, &before, &format!("aud={VIEW}{query}")).is(401, "AccountTakedown", "Account has been taken down");
    }
    // Whoever signs in again with the password can move the account to another server.
    let query = format!("aud={VIEW}&lxm=com.atproto.server.createAccount");
    ask(&world, &before, &query).is(401, "AccountTakedown", "Account has been taken down");
    let reply = ask(&world, &session, &query).ok();
    assert_eq!(text(&claims(&world, &alice, &reply.at("token")), "lxm"), "com.atproto.server.createAccount");
}

#[test]
fn who_gets_none_at_all() {
    let world = World::new();
    let alice = world.account("alice");
    let query = format!("aud={VIEW}&lxm=app.bsky.feed.getTimeline");
    world.ask(&Ask::get(GET, &query)).is(401, "AuthMissing", "Authentication Required");
    world.ask(&Ask::get(GET, &query).admin()).is(400, "InvalidToken", "Unexpected authorization type");
    ask(&world, &alice.at("refreshJwt"), &query).is(400, "InvalidToken", "Token could not be verified");
    // Nor does a token from here or from elsewhere lead to the next one.
    let own = ask(&world, &alice.at("accessJwt"), "aud=did:web:pds.test").ok().at("token");
    ask(&world, &own, &query).is(400, "InvalidToken", "Token could not be verified");
    let stranger = Stranger::new(&world, "stranger");
    ask(&world, &stranger.token(GET), &query).is(400, "InvalidToken", "Token could not be verified");
}

/// All of a server that a request could have changed.
fn everything(server: &server::Server, numbers: &[u32]) -> Vec<Vec<(Vec<u8>, Vec<u8>)>> {
    numbers.iter().map(|number| server.store.view(*number, Reads::Wait).unwrap().scan_meta(b"", None, 100_000).unwrap()).collect()
}

/// A server whose moderation service is alice, who has an account here, and what she made of bob.
fn moderated() -> (World, Reply, Reply) {
    let mut world = World::new();
    let (alice, bob) = (super::sessions::account(&world, "alice"), super::sessions::account(&world, "bob"));
    Arc::get_mut(&mut world.server).unwrap().config.moderation = Some(service(&alice.at("did")));
    (world, alice, bob)
}

/// What else takes the moderation service's word shows what nobody else may see. So an app password of that service's account gets no token for any such method of this server, whichever
/// come later, and none of the ways to have one sent leads there either.
#[test]
fn an_app_password_is_no_moderator() {
    const PREFS: &str = "app.bsky.actor.getPreferences";
    let (mut world, alice, bob) = moderated();
    super::proxy::services(&mut Arc::get_mut(&mut world.server).unwrap().config);
    Arc::get_mut(&mut world.server).unwrap().config.moderation = Some(service(&alice.at("did")));
    for (name, password, is_privileged) in [("plain", "aaaa-bbbb-cccc-dddd", false), ("privileged", "eeee-ffff-gggg-hhhh", true)] {
        app_password(&world, &alice.at("did"), name, password, is_privileged);
    }
    let birth = r#"{"$type":"app.bsky.actor.defs#personalDetailsPref","birthDate":"1990-03-04T00:00:00.000Z"}"#;
    world.ask(&Ask::post("app.bsky.actor.putPreferences", &format!(r#"{{"preferences":[{birth}]}}"#)).bearer(&bob.at("accessJwt"))).ok();
    let takes = |route: &&server::Route| matches!(route.auth, Auth::Moderator | Auth::AccessOrModerator { .. });
    let methods: Vec<&str> = server::ROUTES.iter().filter(takes).map(|route| route.nsid).collect();
    assert!(methods.contains(&PREFS) && methods.contains(&TAKE_DOWN), "{methods:?}");
    // The server has a document here, and says in it where it is.
    super::proxy::publish(&world, "did:web:pds.test", &super::proxy::entry("#atproto_pds", "https://pds.test"));
    let to_us = |session: &str| Ask::get(PREFS, &format!("did={}", bob.at("did"))).bearer(session).header("Atproto-Proxy", "did:web:pds.test#atproto_pds");
    // Our own DID in any other form is another server to us, so whoever has such a token gets in at none of these methods. How many of the forms there can be a token for
    let elsewhere = |session: &str, methods: &[&str]| {
        let forms = [VIEW, "did:web:pds.test#atproto_pds", "did:web:pds.test#", "did:web:PDS.test", "did:web:PDS.TEST#atproto_pds", "did:web:pds.test%3A443", "did:web:pds.test."];
        let mut count = 0;
        for aud in forms {
            for route in server::ROUTES.iter().filter(|route| methods.contains(&route.nsid)) {
                let made = ask(&world, session, &format!("aud={aud}&lxm={}", route.nsid));
                if made.status != 200 {
                    made.is(400, "InvalidRequest", "aud must be a valid atproto DID or did#serviceId reference");
                    continue;
                }
                count += 1;
                let to_us = match route.verb {
                    Verb::Get => Ask::get(route.nsid, &format!("did={0}&dids={0}", bob.at("did"))),
                    Verb::Post | Verb::Either => Ask::post(route.nsid, "{}"),
                };
                let reply = world.ask(&to_us.bearer(&made.at("token")));
                match route.auth {
                    Auth::Moderator => reply.is(401, "BadJwtAudience", "jwt audience does not match service did"),
                    // It might be a session's too, so that is what it hears last.
                    _ => reply.is(400, "InvalidToken", "Token could not be verified"),
                }
            }
        }
        count
    };
    for password in ["aaaa-bbbb-cccc-dddd", "eeee-ffff-gggg-hhhh"] {
        let session = go(&world, &sign_in("alice.pds.test", password)).ok().at("accessJwt");
        for method in methods.iter().copied().chain(["APP.bsky.Actor.getPreferences"]) {
            let message = format!("insufficient access to request a service auth token for the following method: {method}");
            ask(&world, &session, &format!("aud=did:web:pds.test&lxm={method}")).is(400, "InvalidRequest", &message);
        }
        // Another server knows best what that means there.
        assert_eq!(elsewhere(&session, &[PREFS]), 5);
        let Err(refused) = world.pass(&to_us(&session)) else { panic!("it goes to ourselves, as a moderator") };
        refused.is(400, "InvalidToken", "Bad token method");
    }
    // By its own password that service is what it is. Even so nobody gets a token to send mails with, as in the reference.
    ask(&world, &alice.at("accessJwt"), &format!("aud=did:web:pds.test&lxm={SEND_EMAIL}")).is(400, "InvalidRequest", &format!("cannot request a service auth token for the following protected method: {SEND_EMAIL}"));
    let others: Vec<&str> = methods.iter().copied().filter(|method| *method != SEND_EMAIL).collect();
    assert_eq!(elsewhere(&alice.at("accessJwt"), &others), 5 * others.len());
    let token = ask(&world, &alice.at("accessJwt"), &format!("aud=did:web:pds.test&lxm={PREFS}")).ok().at("token");
    let seen = world.ask(&Ask::get(PREFS, &format!("did={}", bob.at("did"))).bearer(&token)).ok().text();
    assert!(seen.contains("1990-03-04"), "{seen}");
    assert!(world.pass(&to_us(&alice.at("accessJwt"))).is_ok());
}

/// Whoever has a session can have a token made for this server too, which is good for an hour. A new password has to end that as it ends the session.
#[test]
fn a_token_for_this_server_ends_with_the_sessions() {
    let (world, alice, bob) = moderated();
    let (did, bobs) = (alice.at("did"), bob.at("did"));
    let numbers = [0, number_of(&world, &alice), number_of(&world, &bob)];
    let new_session = || {
        let body = format!(r#"{{"identifier":"{did}","password":"alice-pass","allowTakendown":true}}"#);
        go(&world, &Ask::post("com.atproto.server.createSession", &body)).ok().at("accessJwt")
    };
    // Each method that takes such a token
    let takes = |route: &&server::Route| matches!(route.auth, Auth::AccessOrService | Auth::Moderator | Auth::AccessOrModerator { .. });
    // But one, which nobody gets a token for
    let has_token = |route: &&server::Route| route.nsid != SEND_EMAIL;
    let methods: Vec<(&str, bool)> = server::ROUTES.iter().filter(takes).filter(has_token).map(|route| (route.nsid, route.verb == Verb::Get)).collect();
    assert!(methods.len() >= 4, "{methods:?}");
    let ask = |method: (&str, bool), token: &str| {
        let ask = match method.0 {
            "com.atproto.repo.uploadBlob" => Ask::upload(method.0, "text/plain", b"hello"),
            TAKE_DOWN => Ask::post(TAKE_DOWN, &format!(r#"{{"subject":{{"$type":"com.atproto.admin.defs#repoRef","did":"{bobs}"}},"takedown":{{"applied":true}}}}"#)),
            name if method.1 => Ask::get(name, &format!("did={bobs}&dids={bobs}")),
            name => Ask::post(name, "{}"),
        };
        world.ask(&ask.bearer(token))
    };
    let tokens = |session: &str| -> Vec<String> {
        let made = |method: &(&str, bool)| self::ask(&world, session, &format!("aud=did:web:pds.test&lxm={}&exp={}", method.0, now_ms() / 1000 + 3000)).ok().at("token");
        methods.iter().map(made).collect()
    };
    let is_over = |reply: &Reply| reply.status != 200 && reply.has("error") && ["ExpiredToken", "AccountTakedown"].contains(&reply.at("error").as_str());
    let mut old = vec![tokens(&alice.at("accessJwt"))];
    // The account of a token that says nothing never had another password.
    assert_eq!(names(&claims(&world, &alice, &old[0][0])), ["iat", "iss", "aud", "exp", "lxm", "jti"]);
    for epoch in 1..3 {
        change(&world, &did, |account| account.epoch = epoch);
        let session = new_session();
        let new = tokens(&session);
        assert_eq!(seconds(&claims(&world, &alice, &new[0]), "epoch"), epoch);
        // To nobody else it says how often that was.
        for aud in ["did:web:pds.test.zz", "did:web:view.zz", "did:web:view.zz#did:web:pds.test"] {
            let theirs = self::ask(&world, &session, &format!("aud={aud}&lxm=com.example.a")).ok().at("token");
            assert!(claims(&world, &alice, &theirs).get("epoch").is_none(), "{aud}");
        }
        // One of our services by name isn't this server, and such a token gets nobody in.
        let named = self::ask(&world, &session, "aud=did:web:pds.test#atproto_pds&lxm=com.atproto.repo.uploadBlob").ok().at("token");
        assert!(claims(&world, &alice, &named).get("epoch").is_none());
        ask(("com.atproto.repo.uploadBlob", false), &named).is(401, "BadJwtAudience", "jwt audience does not match service did");
        for (at, method) in methods.iter().enumerate() {
            let before = everything(&world.server, &numbers);
            for tokens in &old {
                super::sessions::is_revoked(&ask(*method, &tokens[at]));
            }
            assert!(everything(&world.server, &numbers) == before, "{}", method.0);
            let reply = ask(*method, &new[at]);
            assert!(!is_over(&reply) && reply.status != 401, "{}: {}", method.0, reply.text());
        }
        old.push(new);
    }
    // One that says something else than we write, or nothing though the account had another password
    let upload = |epoch: &str| {
        let (now, claim) = (now_ms() / 1000, if epoch.is_empty() { String::new() } else { format!(r#","epoch":{epoch}"#) });
        let text = format!(r#"{{"iss":"{did}","aud":"did:web:pds.test","exp":{},"iat":{now},"lxm":"com.atproto.repo.uploadBlob","jti":"x"{claim}}}"#, now + 60);
        let Ok(claims) = json::parse(text.as_bytes(), &cbor::Limits::RECORD) else { unreachable!() };
        world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"hello").bearer(&token::sign_service(&key(&world, &alice), &claims)))
    };
    upload("2").ok();
    for epoch in ["", "0", "1", "3"] {
        super::sessions::is_revoked(&upload(epoch));
    }
    for epoch in ["\"2\"", "-1", "2.5", "null", "[2]"] {
        upload(epoch).is(401, "BadJwt", "poorly formatted jwt");
    }
    // While she is taken down she does nothing either.
    change(&world, &did, |account| (account.epoch, account.takedown) = (3, Some("case".into())));
    for (at, method) in methods.iter().enumerate() {
        for tokens in &old {
            let reply = ask(*method, &tokens[at]);
            // A method that takes sessions too takes it for one, once it isn't good as this.
            let expected = if method.0 == "app.bsky.actor.getPreferences" { (400, "InvalidToken") } else { (401, "AccountTakedown") };
            assert_eq!((reply.status, reply.at("error").as_str()), expected, "{}", method.0);
        }
    }
}

/// The look at the token comes before the work.
#[test]
fn nothing_is_written_once_a_token_for_this_server_has_ended() {
    let (world, alice, bob) = moderated();
    let did = alice.at("did");
    let numbers = [0, number_of(&world, &alice), number_of(&world, &bob)];
    let token = |method: &str| ask(&world, &alice.at("accessJwt"), &format!("aud=did:web:pds.test&lxm={method}")).ok().at("token");
    let take = order(&bob.at("did"), DOWN);
    let take = Ask { headers: take.headers.into_iter().filter(|header| header.0 != "Authorization").collect(), ..take };
    for (method, ask) in [("com.atproto.repo.uploadBlob", Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"hello")), (TAKE_DOWN, take)] {
        for ends in [true, false] {
            change(&world, &did, |account| account.epoch = 0);
            let ask = ask.clone().bearer(&token(method));
            let mut account = server::Account::read(&row(&world, numbers[1], b"a/").unwrap()).unwrap();
            account.epoch += ends as u64;
            let after = Arc::new(std::sync::Mutex::new(None));
            let (server, seen) = (world.server.clone(), after.clone());
            world.server.store.standin_meanwhile(Box::new(move || {
                let mut batch = crate::hose::batch();
                batch.meta.push((numbers[1], b"a/".to_vec(), Some(account.write())));
                assert!(server.store.submit(batch).is_ok());
                *seen.lock().unwrap() = Some(everything(&server, &numbers));
            }));
            let reply = world.ask(&ask);
            let is_same = everything(&world.server, &numbers) == after.lock().unwrap().take().expect("nothing is written");
            if ends {
                super::sessions::is_revoked(&reply);
            }
            assert_eq!((reply.status == 200, is_same), (!ends, ends), "{method}: {}", reply.text());
        }
    }
}

/// Nobody here knows how often an account's sessions have ended at another server, and a token that it signed has nothing to do with those here. Nor has one that the moderation service
/// signed with the key that it keeps itself.
#[test]
fn a_token_that_somebody_else_signed_says_no_epoch() {
    let (world, alice, bob) = moderated();
    // It has an account here with a key of ours, but the document names the other server's.
    let moved = Stranger::resident(&world, "moved");
    let number = world.server.store.account(&moved.did).unwrap();
    put(&world, number, vec![(b"k/sign".to_vec(), row(&world, number_of(&world, &alice), b"k/sign"))]);
    change(&world, &moved.did, |account| account.epoch = 7);
    let upload = Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"hello");
    world.ask(&upload.bearer(&moved.token("com.atproto.repo.uploadBlob"))).ok();

    let did = alice.at("did");
    change(&world, &did, |account| account.epoch = 7);
    let own = SecretKey::from_bytes(Curve::K256, &[9; 32]).unwrap();
    let operation = super::directory::operations(&world, &did).pop().unwrap();
    let label = own.public().to_did_key();
    let method = format!(r##"{{"id":"{did}#atproto_label","type":"Multikey","controller":"{did}","publicKeyMultibase":"{}"}},"##, label.strip_prefix("did:key:").unwrap());
    let document = document(&did, &operation).replacen(r#""verificationMethod":["#, &format!(r#""verificationMethod":[{method}"#), 1);
    world.net.lock().unwrap().pages.insert(format!("https://plc.test/{}", did.replace(':', "%3A")), Ok((200, document)));
    let token = |issuer: &str| {
        let now = now_ms() / 1000;
        let text = format!(r#"{{"iss":"{issuer}","aud":"did:web:pds.test","exp":{},"iat":{now},"lxm":"{TAKE_DOWN}","jti":"x"}}"#, now + 60);
        let Ok(claims) = json::parse(text.as_bytes(), &cbor::Limits::RECORD) else { unreachable!() };
        token::sign_service(&own, &claims)
    };
    let take = order(&bob.at("did"), DOWN);
    let take = Ask { headers: take.headers.into_iter().filter(|header| header.0 != "Authorization").collect(), ..take };
    // The first one, by a key that isn't the account's, makes us ask for the document again.
    world.ask(&take.clone().bearer(&token(&did))).is(401, "BadJwtSignature", "jwt signature does not match jwt issuer");
    world.ask(&take.bearer(&token(&format!("{did}#atproto_labeler")))).ok();
}
