//! Every kind of credentials for every kind of method, against what the reference's AuthVerifier says to the same header
//! (vectors/credentials.json, by credentials.mjs).

use super::steps::{Act, Stranger, Walk, base64url, put, settle_in, text, walk};
use crate::world::{Ask, World, dig, now_ms, service};
use curve::{Curve, SecretKey};
use encoding::{base58_decode, base58_encode};
use json::Json;
use std::sync::atomic::{AtomicU32, Ordering};
use store::Batch;

/// Who sends a token that can't be taken apart, or one of an issuer whom nobody will ever find, hears what is wrong with it. This
/// is what we say to each of them, in place of what the vectors have.
fn instead(name: &str, method: &str) -> &'static str {
    match name.split_once(", ").map_or("", |it| it.1) {
        // Nobody knows whether this token is good, so we say the same.
        "issuer whose document fails" => "500 InternalServerError Internal Server Error",
        "issuer whose DID ended" | "issuer with another's document" | "did:web with a path" | "another method" => {
            "401 AuthenticationRequired could not resolve iss did"
        }
        "issuer with a bad key" => "401 AuthenticationRequired missing or bad key in did doc",
        _ if matches!(method, "createAccount" | "getSubjectStatus") || name.starts_with("upload, ") => "401 BadJwt poorly formatted jwt",
        _ => "400 InvalidToken Token could not be verified",
    }
}

/// Where one of the token crate's own rules refuses a token (its NOTES.md), in other words than the vectors have. And what we refuse on purpose.
fn otherwise(name: &str, method: &str) -> Option<&'static str> {
    match (name, method) {
        // Neither the case nor `application/` matters in a type.
        ("access, type in capitals", "createAccount" | "getSubjectStatus") => Some("401 BadJwtType Invalid jwt type \"AT+JWT\""),
        ("access, long type", "createAccount" | "getSubjectStatus") => Some("401 BadJwtType Invalid jwt type \"application/at+jwt\""),
        ("access, claims are a list", "createAccount" | "getSubjectStatus") => Some("401 BadJwt poorly formatted jwt"),
        // Ours say which app password their session began with, so that they end with it (accounts::apps).
        ("access, app password" | "access, privileged app password", method)
            if !matches!(method, "refreshSession" | "deleteSession" | "createAccount" | "createInviteCode" | "getSubjectStatus") =>
        {
            Some("400 ExpiredToken Token has been revoked")
        }
        _ => None,
    }
}

fn vectors() -> Json {
    json::parse(include_bytes!("../../vectors/credentials.json"), &cbor::Limits { depth: 16, items: 1 << 20 })
        .unwrap_or_else(|_| panic!("no vectors"))
}

fn members(json: &Json, path: &str) -> Vec<(String, Json)> {
    let Some(Json::Object(members)) = dig(json, path) else { panic!("no object at {path}") };
    members
}

/// A world with the accounts and the documents of the vectors.
fn world(vectors: &Json) -> World {
    world_with(vectors, |_| ())
}

fn world_with(vectors: &Json, change: impl FnOnce(&mut server::Config)) -> World {
    let trusted = members(vectors, "accounts")[0].0.replace("active", "alicea");
    let world = World::with(|config| {
        config.moderation = Some(service(&trusted));
        change(config);
    });
    for (did, state) in members(vectors, "accounts") {
        let number = world.server.store.reserve_account();
        let is = |name: &str| state.text() == Some(name);
        let account = server::Account {
            handle: format!("user{number}.pds.test"),
            email: None,
            created: 1,
            confirmed: None,
            deactivated: is("deactivated").then_some(1),
            delete_after: None,
            takedown: is("takendown").then(|| "x".to_string()),
            no_invites: false,
            invite: None,
            epoch: 0,
            wants_code: false,
            readdressed: None,
            looked: None,
        };
        let batch = Batch {
            expect: Vec::new(),
            accounts: vec![(number, did)],
            commits: Vec::new(),
            meta: vec![(number, b"a/".to_vec(), Some(account.write()))],
            deletions: Vec::new(),
            events: Vec::new(),
        };
        assert!(world.server.store.submit(batch).is_ok());
    }
    let mut net = world.net.lock().unwrap();
    for (url, page) in members(vectors, "pages") {
        let Some(Json::Number(status)) = dig(&page, "0") else { panic!("no status") };
        let mut body = Vec::new();
        json::write(&dig(&page, "1").unwrap(), &mut body);
        net.pages.insert(url, Ok((status.parse().unwrap(), String::from_utf8(body).unwrap())));
    }
    drop(net);
    world
}

static NEXT: AtomicU32 = AtomicU32::new(0);

/// A request that is wrong in a way that only somebody whose credentials are fine hears of, and what they hear.
fn probe(method: &str) -> (Ask, &'static str) {
    let nobody = "did=did:plc:zzzzzzzzzzzzzzzzzzzzzzzz";
    match method {
        "getSession" => (Ask::get("com.atproto.server.getSession", ""), ""),
        "refreshSession" => (Ask::poke("com.atproto.server.refreshSession"), ""),
        "deleteSession" => (Ask::poke("com.atproto.server.deleteSession"), ""),
        "createRecord" => (Ask::post("com.atproto.repo.createRecord", "{}"), "400 InvalidRequest Missing required key \"repo\" at $"),
        "uploadBlob" => (Ask::poke("com.atproto.repo.uploadBlob"), "400 InvalidRequest A request body is expected but none was provided"),
        "createAccount" => {
            // The token's issuer is asked for only if there could be an account, so this makes one, each time another.
            let name = format!("new{}", NEXT.fetch_add(1, Ordering::Relaxed));
            (Ask::post("com.atproto.server.createAccount", &format!(r#"{{"handle":"{name}.pds.test","email":"{name}@example.com"}}"#)), "")
        }
        "createInviteCode" => (Ask::post("com.atproto.server.createInviteCode", "{}"), "400 InvalidRequest Missing required key \"useCount\" at $"),
        "activateAccount" | "requestAccountDelete" => {
            let nsid = format!("com.atproto.server.{method}");
            (Ask::post(&nsid, "{}"), "400 InvalidRequest A request body was provided when none was expected")
        }
        "deactivateAccount" => {
            (Ask::poke("com.atproto.server.deactivateAccount"), "400 InvalidRequest A request body is expected but none was provided")
        }
        "getSubjectStatus" => (Ask::get("com.atproto.admin.getSubjectStatus", ""), "400 InvalidRequest No provided subject"),
        "getLatestCommit" => (Ask::get("com.atproto.sync.getLatestCommit", nobody), ""),
        "listBlobs" => (Ask::get("com.atproto.sync.listBlobs", nobody), ""),
        _ => panic!("no method {method}"),
    }
}

/// The names that only the check of the credentials gives.
const REFUSALS: [&str; 13] = [
    "AuthMissing", "InvalidToken", "AuthenticationRequired", "MissingTokenId", "BadJwt", "BadJwtType", "BadJwtIss", "BadJwtAudience",
    "BadJwtLexiconMethod", "BadJwtSignature", "JwtExpired", "MissingJwt", "InternalServerError",
];

#[test]
fn each_header_for_each_method_as_in_the_reference() {
    let vectors = vectors();
    let world = world(&vectors);
    let Some(Json::Array(cases)) = dig(&vectors, "cases") else { panic!("no cases") };
    let mut wrong = Vec::new();
    let (mut count, mut passed, mut services) = (0, 0, 0);
    for case in &cases {
        let name = text(case, "name");
        let Some(Json::Array(open)) = dig(case, "open") else { panic!("no list") };
        for (method, theirs) in members(case, "answers") {
            let theirs = theirs.text().unwrap().to_string();
            let (ask, usual) = probe(&method);
            let ask = match dig(case, "header") {
                Some(Json::Text(header)) => ask.header("Authorization", &header),
                _ => ask,
            };
            // An upload is an account's here, or nobody asks who sent it.
            let is_service = (name == "upload" || name.starts_with("upload, ")) && method == "uploadBlob";
            let issuer = if is_service { issuer_of(&text(case, "header")) } else { None };
            if let Some(did) = issuer.as_ref().filter(|did| syntax::is_did(did.as_bytes())) {
                settle_in(&world, did);
            }
            let walked = walk(&world, &ask, |_, _| Act::Go);
            let reply = &walked.reply;
            let said = match reply.status {
                200 => format!("200 {}", reply.text()),
                status => format!("{status} {} {}", reply.at("error"), reply.at("message")),
            };
            count += 1;
            let is_private = reply.headers.get("cache-control") == Some("private");
            let varies = reply.headers.get("vary").is_some_and(|names| names.contains("Authorization"));
            let is_open = open.contains(&Json::Text(method.clone())) && !theirs.starts_with("500 ");
            if is_private == is_open || is_private && !varies {
                wrong.push(format!("{name}, {method}: private: {is_private}, varies: {varies}, open in the reference: {is_open}"));
            }
            let theirs = match otherwise(&name, &method) {
                Some(other) => other.to_string(),
                // One of an account's services isn't the account.
                None if issuer.as_ref().is_some_and(|did| did.contains('#')) && !theirs.contains("BadJwtIss") => {
                    services += 1;
                    "403 AccountNotFound Account not found".to_string()
                }
                None if theirs.starts_with("500 ") => instead(&name, &method).to_string(),
                None => theirs,
            };
            let is_error = theirs.as_bytes()[0].is_ascii_digit();
            if is_error {
                if said != theirs {
                    wrong.push(format!("{name}, {method}: {said}, not {theirs}"));
                }
                continue;
            }
            passed += 1;
            let did = theirs.split(' ').nth(1).unwrap_or("");
            let is_right = match method.as_str() {
                "getSession" if did.contains("active") && !did.contains("deactivated") => reply.at("did") == did && reply.at("active") == "true",
                "getSession" if did.contains("deactivated") => reply.at("did") == did && reply.at("status") == "deactivated",
                "getSession" => said == format!("400 InvalidRequest Could not find user info for account: {did}"),
                // Nobody has these tokens in the store.
                "refreshSession" if did.contains("unknown") => said == format!("400 InvalidRequest Could not find user info for account: {did}"),
                "refreshSession" => said == "400 ExpiredToken Token has been revoked",
                "deleteSession" => said == "200 ",
                "createAccount" => reply.status == 200,
                _ if !usual.is_empty() => said == usual,
                _ => !REFUSALS.contains(&reply.at("error").as_str()),
            };
            if !is_right {
                wrong.push(format!("{name}, {method}: {said}, but the reference takes it as {theirs}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{} of {count}:\n{}", wrong.len(), wrong.join("\n"));
    assert!(count > 1200 && passed > 130, "{count}, {passed}");
    assert_eq!(services, 3);
}

/// getRecord and resolveHandle take anybody. If others are asked only for whoever is signed in, that is whoever could have any request passed on to the AppView, and whoever brings a
/// token that isn't good for that hears the same words. Any other header is as good as none.
#[test]
fn whoever_may_look_elsewhere_may_ask_the_appview() {
    let vectors = vectors();
    let world = world_with(&vectors, |config| {
        config.appview = Some(service("did:web:view.zz"));
        config.lookups_accounts_only = true;
    });
    for (did, _) in members(&vectors, "accounts") {
        put(&world, world.server.store.account(&did).unwrap(), vec![(b"k/sign".to_vec(), Some([vec![1], vec![7; 32]].concat()))]);
    }
    let Some(Json::Array(cases)) = dig(&vectors, "cases") else { panic!("no cases") };
    let (mut served, mut nobody, mut wrong) = (0, 0, 0);
    for case in &cases {
        let name = text(case, "name");
        let header = dig(case, "header").and_then(|header| header.text().map(str::to_string));
        let with = |ask: Ask| if let Some(header) = &header { ask.header("Authorization", header) } else { ask };
        let through = world.pass(&with(Ask::get("app.bsky.feed.getLikes", "")));
        let record = world.pass(&with(Ask::get("com.atproto.repo.getRecord", "repo=did:web:a.zz&collection=app.bsky.feed.post&rkey=x")));
        assert_eq!(super::proxy::asked(&world), [""; 0], "{name}");
        let handle = world.ask(&with(Ask::get("com.atproto.identity.resolveHandle", "handle=a.zz")));
        let asked = super::proxy::asked(&world);
        let Err(refusal) = through else {
            assert_eq!(record.map(|it| it.0.url).ok().as_deref(), Some("https://view.zz/xrpc/com.atproto.repo.getRecord?repo=did:web:a.zz&collection=app.bsky.feed.post&rkey=x"), "{name}");
            assert_eq!(asked, ["GET https://view.zz/xrpc/com.atproto.identity.resolveHandle?handle=a.zz"], "{name}");
            served += 1;
            continue;
        };
        assert_eq!(asked, [""; 0], "{name}");
        let Err(record) = record else { panic!("{name}: it is passed on") };
        let is_token = header.as_ref().is_some_and(|header| header.split(' ').count() == 2 && header.to_ascii_lowercase().starts_with("bearer "));
        if is_token {
            assert_eq!([(record.status, record.text()), (handle.status, handle.text())], [(refusal.status, refusal.text()), (refusal.status, refusal.text())], "{name}");
            wrong += 1;
        } else {
            record.is(400, "InvalidRequest", "Could not locate record");
            handle.is(400, "InvalidRequest", "Unable to resolve handle");
            nobody += 1;
        }
    }
    assert!(served >= 9 && nobody >= 15 && wrong > 150, "{served}, {nobody}, {wrong}");
}

/// Who a service token says that it is from.
fn issuer_of(header: &str) -> Option<String> {
    let claims = encoding::base64url_decode(header.split('.').nth(1)?)?;
    let claims = json::parse(&claims, &cbor::Limits::RECORD).ok()?;
    dig(&claims, "iss")?.text().map(str::to_string)
}

#[test]
fn a_service_token_is_its_issuers() {
    // For an account's own DID the token has to name the account itself, not one of its services.
    let mut known = std::collections::HashSet::new();
    let vectors = vectors();
    let world = world(&vectors);
    let Some(Json::Array(cases)) = dig(&vectors, "cases") else { panic!("no cases") };
    let mut count = 0;
    for case in &cases {
        let Some(theirs) = dig(case, "answers/createAccount") else { continue };
        let Some(issuer) = theirs.text().unwrap().strip_prefix("user_service_auth ") else { continue };
        let did = issuer.split('#').next().unwrap();
        let body = format!(r#"{{"handle":"user{count}.pds.test","email":"user{count}@example.com","did":"{did}"}}"#);
        let ask = Ask::post("com.atproto.server.createAccount", &body).header("Authorization", &text(case, "header"));
        let reply = walk(&world, &ask, |_, _| Act::Go).reply;
        if issuer != did {
            reply.is(401, "AuthenticationRequired", &format!("Missing auth to create account with did: {did}"));
        } else if known.insert(did.to_string()) {
            assert_eq!(reply.ok().at("did"), did);
        } else {
            reply.is(400, "AlreadyExists", "Repo already exists");
        }
        count += 1;
    }
    assert!(count >= 9, "{count}");
}

#[test]
fn no_token_is_oauths() {
    let world = World::new();
    let made = world.account("alice");
    let (access, refresh) = (made.at("accessJwt"), made.at("refreshJwt"));
    let forged = format!("{}A", &access[..access.len() - 1]);
    let forged = if forged == access { format!("{}Q", &access[..access.len() - 1]) } else { forged };
    let ask = |method: &str, token: &str| {
        walk(&world, &probe(method).0.header("Authorization", &format!("DPoP {token}")), |_, _| Act::Go).reply
    };
    for method in ["getSession", "listBlobs", "uploadBlob", "createRecord"] {
        for (token, message, header) in [
            (access.as_str(), "missing required \"iss\" claim", ""),
            (&refresh, "unexpected \"typ\" JWT header value", ""),
            (&forged, "signature verification failed", ", error_description=\"signature verification failed\""),
            ("abc", "Malformed token", ", error_description=\"Malformed token\""),
        ] {
            let reply = ask(method, token);
            reply.is(401, "invalid_token", message);
            assert_eq!(reply.headers.get("www-authenticate"), Some(format!("DPoP algs=\"ES256\", error=\"invalid_token\"{header}").as_str()));
            assert_eq!(reply.headers.get("access-control-expose-headers"), Some("WWW-Authenticate"));
            assert_eq!(reply.headers.get("cache-control"), Some("private"));
        }
    }
    for (method, name, message) in [
        ("refreshSession", "AuthMissing", "Authentication Required"),
        ("createAccount", "AuthenticationRequired", "Invalid authorization header"),
    ] {
        let reply = ask(method, &access);
        reply.is(401, name, message);
        assert_eq!(reply.headers.get("www-authenticate"), None);
    }
}

#[test]
fn some_methods_do_not_look_at_the_header() {
    let world = World::new();
    for header in ["", "Basic", "Bearer x", "Token", "a b c"] {
        let ask = Ask::get("com.atproto.server.describeServer", "").header("Authorization", header);
        let reply = world.ask(&ask).ok();
        assert_eq!(reply.headers.get("cache-control"), None);
    }
}

// ---- What the token crate leaves to its callers, by its NOTES.md

/// The claims of a good token, with some of them changed or left out (`None`). Values are JSON.
fn claims(usual: &[(&str, String)], changes: &[(&str, Option<&str>)]) -> Json {
    let mut members: Vec<String> = Vec::new();
    for (name, value) in usual {
        if !changes.iter().any(|change| change.0 == *name) {
            members.push(format!("\"{name}\":{value}"));
        }
    }
    for (name, value) in changes {
        if let Some(value) = value {
            members.push(format!("\"{name}\":{value}"));
        }
    }
    let text = format!("{{{}}}", members.join(","));
    json::parse(text.as_bytes(), &cbor::Limits::RECORD).unwrap_or_else(|_| panic!("{text}"))
}

/// What a method says to a token that our own secret signed.
fn ours(world: &World, method: &str, kind: &str, did: &str, changes: &[(&str, Option<&str>)]) -> String {
    let is_access = method == "getSession";
    let mut usual = vec![
        ("scope", format!("\"com.atproto.{}\"", if is_access { "access" } else { "refresh" })),
        ("aud", "\"did:web:pds.test\"".to_string()),
        ("sub", format!("\"{did}\"")),
        ("iat", (now_ms() / 1000).to_string()),
        ("exp", (now_ms() / 1000 + 60).to_string()),
    ];
    if !is_access {
        usual.push(("jti", "\"known\"".to_string()));
    }
    let header = claims(&[("typ", format!("\"{kind}\"")), ("alg", "\"HS256\"".to_string())], &[]);
    said(world, method, &token::sign_hs256(&hash::HmacKey::new(b"a secret of the tests"), &header, &claims(&usual, changes)))
}

/// What createAccount says to a token that a stranger's key signed.
fn theirs(world: &World, stranger: &Stranger, changes: &[(&str, Option<&str>)]) -> String {
    let usual = [
        ("iss", format!("\"{}\"", stranger.did)),
        ("aud", "\"did:web:pds.test\"".to_string()),
        ("lxm", "\"com.atproto.server.createAccount\"".to_string()),
        ("exp", (now_ms() / 1000 + 60).to_string()),
        ("jti", "\"x\"".to_string()),
    ];
    said(world, "createAccount", &token::sign_service(&stranger.key, &claims(&usual, changes)))
}

fn said(world: &World, method: &str, token: &str) -> String {
    let (ask, usual) = probe(method);
    let reply = walk(world, &ask.bearer(token), |_, _| Act::Go).reply;
    if reply.status == 200 {
        return "taken".to_string();
    }
    let said = format!("{} {} {}", reply.status, reply.at("error"), reply.at("message"));
    if said == usual { "taken".to_string() } else { said }
}

/// Gives the account a session of this name.
fn begin(world: &World, did: &str, jti: &str) {
    let expires = cbor::Value::Int((now_ms() + 3_600_000) as i64);
    let mut session = Vec::new();
    cbor::encode(&cbor::map(vec![("expires".into(), expires)]).unwrap(), &mut session);
    put(world, world.server.store.account(did).unwrap(), vec![(format!("s/{jti}").into_bytes(), Some(session))]);
}

const UNVERIFIED: &str = "400 InvalidToken Token could not be verified";
const EXPIRED: &str = "400 ExpiredToken Token has expired";
const REVOKED: &str = "400 ExpiredToken Token has been revoked";

#[test]
fn a_token_that_ran_out() {
    let world = World::new();
    let did = world.account("alice").at("did");
    let stranger = Stranger::new(&world, "bob");
    let now = now_ms() / 1000;
    let (before, after) = ((now - 1).to_string(), (now + 60).to_string());
    let (late, poor) = ("401 JwtExpired jwt expired", "401 BadJwt poorly formatted jwt");
    for (exp, session, service) in [
        (Some(after.as_str()), "taken", "taken"),
        // A time that never comes
        (Some("1e300"), "taken", "taken"),
        (Some(before.as_str()), EXPIRED, late),
        (Some("0"), EXPIRED, late),
        (Some("-1e300"), EXPIRED, late),
        // What is no time doesn't mean that it lasts.
        (Some("\"4102444800\""), UNVERIFIED, poor),
        (Some("null"), UNVERIFIED, poor),
        (Some("true"), UNVERIFIED, poor),
        (Some("[4102444800]"), UNVERIFIED, poor),
        (None, UNVERIFIED, poor),
    ] {
        let changes = [("exp", exp)];
        assert_eq!(ours(&world, "getSession", "at+jwt", &did, &changes), session, "{exp:?}");
        assert_eq!(theirs(&world, &stranger, &changes), service, "{exp:?}");
        begin(&world, &did, "known");
        assert_eq!(ours(&world, "refreshSession", "refresh+jwt", &did, &changes), session, "{exp:?}");
        // A session can be ended after its time too.
        let ended = if session == EXPIRED { "taken" } else { session };
        assert_eq!(ours(&world, "deleteSession", "refresh+jwt", &did, &changes), ended, "{exp:?}");
    }
    // The second that it names is too late already, and the one from which on it counts isn't too early.
    let this = || (now_ms() / 1000).to_string();
    assert_eq!(ours(&world, "getSession", "at+jwt", &did, &[("exp", Some(&this()))]), EXPIRED);
    assert_eq!(ours(&world, "getSession", "at+jwt", &did, &[("nbf", Some(&this()))]), "taken");
    // Nor does one count before its time.
    for (name, value, session) in
        [("nbf", after.as_str(), UNVERIFIED), ("nbf", "\"1\"", UNVERIFIED), ("nbf", "1", "taken"), ("iat", "\"1\"", UNVERIFIED)]
    {
        assert_eq!(ours(&world, "getSession", "at+jwt", &did, &[(name, Some(value))]), session, "{name} {value}");
    }
}

#[test]
fn a_token_of_another_type() {
    // Everything but the type is right, so it's the type that they are refused for.
    let world = World::new();
    let made = world.account("alice");
    let did = made.at("did");
    for (kind, access, refresh) in [
        ("at+jwt", "taken", UNVERIFIED),
        ("refresh+jwt", UNVERIFIED, "taken"),
        ("application/AT+JWT", "taken", UNVERIFIED),
        ("Application/Refresh+jwt", UNVERIFIED, "taken"),
        ("JWT", UNVERIFIED, UNVERIFIED),
        ("dpop+jwt", UNVERIFIED, UNVERIFIED),
        ("", UNVERIFIED, UNVERIFIED),
    ] {
        assert_eq!(ours(&world, "getSession", kind, &did, &[]), access, "{kind}");
        for method in ["refreshSession", "deleteSession"] {
            begin(&world, &did, "known");
            assert_eq!(ours(&world, method, kind, &did, &[]), refresh, "{method} {kind}");
        }
    }
    // The pair that a client has, each where the other belongs
    let (access, refresh) = (made.at("accessJwt"), made.at("refreshJwt"));
    for method in ["getSession", "createRecord", "uploadBlob", "listBlobs"] {
        assert_eq!(said(&world, method, &refresh), UNVERIFIED, "{method}");
    }
    for method in ["refreshSession", "deleteSession"] {
        assert_eq!(said(&world, method, &access), UNVERIFIED, "{method}");
    }
    assert_eq!(said(&world, "createAccount", &access), "401 BadJwtType Invalid jwt type \"at+jwt\"");
    assert_eq!(said(&world, "createAccount", &refresh), "401 BadJwtType Invalid jwt type \"refresh+jwt\"");
}

#[test]
fn a_token_for_somebody_or_something_else() {
    let world = World::new();
    let did = world.account("alice").at("did");
    let malformed = "400 InvalidToken Malformed token";
    let scope = "400 InvalidToken Bad token scope";
    for (name, value, access, refresh) in [
        ("aud", Some("\"did:web:other.test\""), UNVERIFIED, UNVERIFIED),
        ("aud", Some("\"did:web:pds.test#x\""), UNVERIFIED, UNVERIFIED),
        ("aud", None, UNVERIFIED, UNVERIFIED),
        ("aud", Some("[\"did:web:pds.test\",\"did:web:other.test\"]"), malformed, malformed),
        ("sub", Some("\"alice.pds.test\""), malformed, malformed),
        ("sub", None, malformed, malformed),
        ("scope", Some("\"com.atproto.refresh\""), scope, "taken"),
        ("scope", Some("\"com.atproto.access\""), "taken", scope),
        ("scope", Some("\"com.atproto.takendown\""), scope, scope),
        ("scope", Some("\"atproto transition:generic\""), scope, scope),
        ("scope", Some("[\"com.atproto.access\"]"), scope, scope),
        ("scope", None, scope, scope),
        // A service's token, even if it was our own secret that signed it
        ("lxm", Some("\"com.atproto.server.getSession\""), malformed, malformed),
    ] {
        let changes = [(name, value)];
        assert_eq!(ours(&world, "getSession", "at+jwt", &did, &changes), access, "{name} {value:?}");
        begin(&world, &did, "known");
        assert_eq!(ours(&world, "refreshSession", "refresh+jwt", &did, &changes), refresh, "{name} {value:?}");
    }
    let stranger = Stranger::new(&world, "bob");
    let audience = "401 BadJwtAudience jwt audience does not match service did";
    let method =
        |problem: &str| format!("401 BadJwtLexiconMethod {problem} jwt lexicon method (\"lxm\"). must match: com.atproto.server.createAccount");
    for (name, value, answer) in [
        ("aud", Some("\"did:web:other.test\""), audience.to_string()),
        ("aud", Some("\"did:web:pds.test#atproto_pds\""), audience.to_string()),
        ("aud", None, "401 BadJwt poorly formatted jwt".to_string()),
        ("lxm", Some("\"com.atproto.server.getSession\""), method("bad")),
        ("lxm", Some("\"com.atproto.server.createaccount\""), method("bad")),
        ("lxm", Some("\"*\""), method("bad")),
        ("lxm", Some("null"), method("bad")),
        ("lxm", None, method("missing")),
        // Bob's key didn't sign for Alice.
        ("iss", Some(&format!("\"{did}\"")), "401 BadJwtSignature jwt signature does not match jwt issuer".to_string()),
        ("iss", Some("\"bob.example.zz\""), "401 BadJwtIss jwt iss is not a valid did".to_string()),
    ] {
        assert_eq!(theirs(&world, &stranger, &[(name, value)]), answer, "{name} {value:?}");
    }
}

#[test]
fn a_refresh_token_is_its_id() {
    // Whatever else it says and however it is written, its session is the one that it names, of the account that it names.
    let world = World::new();
    let did = world.account("alice").at("did");
    begin(&world, &did, "known");
    for (jti, answer) in [
        (Some("\"unknown\""), REVOKED),
        (Some("\"Known\""), REVOKED),
        (Some("\"\""), "401 MissingTokenId Unexpected missing refresh token id"),
        (Some("7"), "400 InvalidToken Malformed token"),
        (None, "401 MissingTokenId Unexpected missing refresh token id"),
    ] {
        assert_eq!(ours(&world, "refreshSession", "refresh+jwt", &did, &[("jti", jti)]), answer, "{jti:?}");
    }
    let bob = world.account("bob").at("did");
    assert_eq!(ours(&world, "refreshSession", "refresh+jwt", &bob, &[]), REVOKED);
    // Three texts for one session: when one of them ends it, the others are worth nothing.
    let texts: [&[(&str, Option<&str>)]; 3] = [&[], &[("iat", Some("1"))], &[("more", Some("[1,2]"))]];
    assert_eq!(ours(&world, "refreshSession", "refresh+jwt", &did, texts[2]), "taken");
    assert_eq!(ours(&world, "deleteSession", "refresh+jwt", &did, texts[1]), "taken");
    for text in texts {
        assert_eq!(ours(&world, "refreshSession", "refresh+jwt", &did, text), REVOKED);
    }
}

// ---- An issuer's key

/// Gives the stranger another key, and the directory a document with that.
pub fn change_key(world: &World, stranger: &Stranger, curve: Curve, seed: u8) -> Stranger {
    let key = SecretKey::from_bytes(curve, &[seed; 32]).unwrap();
    let mut net = world.net.lock().unwrap();
    let Some(Ok((_, body))) = net.pages.get_mut(&stranger.url()) else { panic!("no document") };
    let old = body.split("Multibase\":\"").nth(1).unwrap().split('"').next().unwrap().to_string();
    *body = body.replace(&old, key.public().to_did_key().strip_prefix("did:key:").unwrap());
    Stranger { did: stranger.did.clone(), key }
}

#[test]
fn an_issuer_that_changed_its_key() {
    // The document that we remember is looked at first, and a token that its key doesn't fit is worth a new one, also if it is the
    // algorithm that doesn't fit.
    let world = World::new();
    let method = "com.atproto.repo.uploadBlob";
    let ask = probe("uploadBlob").0;
    let ask_of = |stranger: &Stranger| walk(&world, &ask.clone().bearer(&stranger.token(method)), |_, _| Act::Go);
    let is_welcome = |walked: &Walk| walked.reply.at("message") == "A request body is expected but none was provided";
    let mut stranger = Stranger::resident(&world, "alice");
    let first = ask_of(&stranger);
    assert!(is_welcome(&first));
    assert_eq!(first.names(), ["GET plc.test"]);

    for (seed, curve) in [(5, Curve::K256), (6, Curve::P256), (7, Curve::P256), (8, Curve::K256)] {
        let walked = ask_of(&stranger);
        assert!(is_welcome(&walked));
        assert_eq!(walked.names().len(), 0);

        let old = stranger;
        stranger = change_key(&world, &old, curve, seed);
        let walked = ask_of(&stranger);
        assert!(is_welcome(&walked), "{seed}: {}", walked.reply.text());
        assert_eq!(walked.names(), ["GET plc.test"]);

        // The old key is worth nothing from now on, and finding that out costs one question for each try, whatever is wrong.
        let walked = ask_of(&old);
        let is_same_curve = old.key.public().curve() == curve;
        let message = if is_same_curve { "jwt signature does not match jwt issuer" } else { "could not verify jwt signature" };
        walked.reply.is(401, "BadJwtSignature", message);
        assert_eq!(walked.names(), ["GET plc.test"], "{seed}");
    }
}

/// The texts are from the reference's crypto package, and so is what is refused.
#[test]
fn keys_as_documents_had_them_before_multikey() {
    const KEYS: [(Curve, u8, &str, &str, &str); 2] = [
        (
            Curve::K256,
            5,
            "EcdsaSecp256k1VerificationKey2019",
            "z21LSRhCkGH8pG4RqWKFbDqZKEjEhYxciXna2R3dwzdnaz",
            "zPSx7XXvqs2mY1msR2cEmjAwXKZFSRBW1p5aiPkMhADXLbhP1uVEYzF6mjf9i4oksxbyKaJ9DPysbGQpAL3goy1vC",
        ),
        (
            Curve::P256,
            6,
            "EcdsaSecp256r1VerificationKey2019",
            "zoKuPzg5aUmGo9TaZSqAcSuKyQLTw8BeCW6CN4XMmYczU",
            "zQztvPpZvGkDwzvjRa1XcBSTAQwo6Lf5XU49vGZQDP8brt5xm2Ky8kUYzfr2SM4ZS942LvNhpsir7hyG8XVMyqvZV",
        ),
    ];
    let ask = probe("uploadBlob").0;
    let said = |curve: Curve, seed: u8, kind: &str, text: &str| {
        let world = World::new();
        let stranger = change_key(&world, &Stranger::resident(&world, "alice"), curve, seed);
        let usual = stranger.key.public().to_did_key().strip_prefix("did:key:").unwrap().to_string();
        if let Some(Ok((_, body))) = world.net.lock().unwrap().pages.get_mut(&stranger.url()) {
            *body = body.replace("\"Multikey\"", &format!("\"{kind}\"")).replace(&usual, text);
        }
        let reply = walk(&world, &ask.clone().bearer(&stranger.token("com.atproto.repo.uploadBlob")), |_, _| Act::Go).reply;
        format!("{} {}", reply.status, reply.at("message"))
    };
    const TAKEN: &str = "400 A request body is expected but none was provided";
    const REFUSED: &str = "401 missing or bad key in did doc";
    for (at, (curve, seed, kind, short, long)) in KEYS.into_iter().enumerate() {
        assert_eq!(said(curve, seed, kind, short), TAKEN);
        assert_eq!(said(curve, seed, kind, long), TAKEN);
        // On the other curve it is no point, or another one.
        assert!(said(curve, seed, KEYS[1 - at].2, long) == REFUSED);
        assert_ne!(said(curve, seed, KEYS[1 - at].2, short), TAKEN);
        // A Multikey says its curve itself.
        assert_eq!(said(curve, seed, "Multikey", short), REFUSED);
        assert_eq!(said(curve, seed, "JsonWebKey2020", short), REFUSED);

        let bytes = base58_decode(&long[1..]).unwrap();
        let mut wrong = vec![bytes[1..].to_vec(), bytes[..64].to_vec(), base58_decode(&short[1..]).unwrap(), bytes.clone(), bytes.clone(), Vec::new()];
        wrong[2].push(0);
        // Another y, which is as odd as the right one, and the form that has the point twice.
        wrong[3][40] ^= 1;
        wrong[4][0] = 6 + bytes[64] % 2;
        for (at, bytes) in wrong.iter().enumerate() {
            assert_eq!(said(curve, seed, kind, &format!("z{}", base58_encode(bytes))), REFUSED, "{kind} {at}");
        }
        assert_eq!(said(curve, seed, kind, &short[1..]), REFUSED);
    }
}

#[test]
fn a_wrong_token_is_worth_one_question_at_most() {
    let ask = probe("uploadBlob").0;
    for (alg, message, questions) in [
        ("ES256K", "jwt signature does not match jwt issuer", 1),
        ("ES256", "could not verify jwt signature", 1),
        // No key has these, so no document can help.
        ("HS256", "could not verify jwt signature", 0),
        ("none", "could not verify jwt signature", 0),
        ("es256", "could not verify jwt signature", 0),
        ("", "could not verify jwt signature", 0),
    ] {
        let world = World::new();
        let stranger = Stranger::resident(&world, "alice");
        let good = stranger.token("com.atproto.repo.uploadBlob");
        // The signature is for another header.
        let header = base64url(format!(r#"{{"alg":"{alg}"}}"#).as_bytes());
        let wrong = format!("{header}.{}", good.split_once('.').unwrap().1);
        // The first one brings the document, and that is as new as it can be.
        for count in [1, questions, questions] {
            let walked = walk(&world, &ask.clone().bearer(&wrong), |_, _| Act::Go);
            walked.reply.is(401, "BadJwtSignature", message);
            assert_eq!(walked.names().len(), count, "{alg:?}");
        }
    }
}
