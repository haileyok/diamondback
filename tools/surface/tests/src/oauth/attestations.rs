//! Client attestations: which app asks for a credential of a space. `vectors/attestations.json` has what the reference's verifier says to the same; attestations.mjs makes it.

use super::pushes::{self, asked};
use crate::accounts::steps::{Act, Stop, walk_job};
use crate::world::{Ask, Reply, World, now_ms};
use curve::{Curve, SecretKey};
use encoding::base64url_encode;
use hash::sha256;
use http::{Body, Response};
use json::Json;
use server::{Auth, Done, Fetched, Route, find_route};
use store::Reads;

const APP: &str = "https://app.zz/client.json";
const KEYS: &str = "https://app.zz/jwks.json";
pub const HOST: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa#atproto_pds";
const INVALID: &str = "InvalidClientAttestation";

fn vectors() -> Vec<Vec<Json>> {
    let vectors = json::parse(include_bytes!("../../vectors/attestations.json"), &cbor::Limits { depth: 32, items: 1 << 20 }).ok().unwrap();
    assert_eq!(vectors.get("host").and_then(Json::text), Some(HOST));
    let Some(Json::Array(rows)) = vectors.get("rows").cloned() else { panic!("no rows") };
    rows.into_iter().map(|row| if let Json::Array(row) = row { row } else { panic!("a row isn't a list") }).collect()
}

fn written(json: &Json) -> String {
    let mut out = Vec::new();
    json::write(json, &mut out);
    String::from_utf8(out).unwrap()
}

/// A method whose handler does nothing but this. Its input is a text in a member that has no format. It looks twice, as a job may have to start again.
fn route() -> &'static Route {
    let named = find_route("com.atproto.server.requestPasswordReset").unwrap();
    Box::leak(Box::new(Route {
        auth: Auth::None,
        limit: find_route("com.atproto.server.confirmEmail").unwrap().limit,
        floor_ms: 0,
        handler: |turn| {
            let sent = turn.input.get("email").and_then(Json::text).unwrap_or_default().to_string();
            let app = server::attested(turn, &sent, HOST)?;
            assert_eq!(server::attested(turn, "nobody reads it again", HOST).ok(), Some(app.clone()));
            Ok(Done::read(Response::new(200, Body::Bytes(app.into_bytes()))))
        },
        ..*named
    }))
}

fn ask(attestation: &str) -> Ask {
    Ask::post("com.atproto.server.requestPasswordReset", &written(&Json::Object(vec![("email".to_string(), Json::Text(attestation.to_string()))])))
}

pub fn show(world: &World, attestation: &str) -> Reply {
    world.finish(&mut ask(attestation).job_of(route()), Reads::Cached)
}

fn sign(by: u8, header: &str, claims: &str) -> String {
    let signed = format!("{}.{}", base64url_encode(header.as_bytes()), base64url_encode(claims.as_bytes()));
    let key = SecretKey::from_bytes(Curve::P256, &[by; 32]).unwrap();
    format!("{signed}.{}", base64url_encode(&key.sign(&sha256(signed.as_bytes()))))
}

/// The attestation that a row describes, made now.
fn token(described: &Json) -> String {
    if let Some(text) = described.get("text") {
        return text.text().unwrap().to_string();
    }
    let Some(Json::Object(claims)) = described.get("claims").cloned() else { panic!("no claims") };
    let now = now_ms() as i64 / 1000;
    let timed = claims.into_iter().map(|(name, value)| {
        let value = match value.text().and_then(|text| text.strip_prefix('@')) {
            Some(after) => Json::Number((now + after.parse::<i64>().unwrap()).to_string()),
            None => value,
        };
        (name, value)
    });
    let by = if let Some(Json::Number(by)) = described.get("by") { by.parse().unwrap() } else { panic!("nobody signs it") };
    sign(by, &written(described.get("header").unwrap()), &written(&Json::Object(timed.collect())))
}

/// The first that the vectors have, as an app would make it at this moment.
fn right() -> String {
    token(&vectors()[0][2])
}

fn publish(world: &World, documents: &Json) {
    let Json::Object(documents) = documents else { panic!("no documents") };
    let mut net = world.net.lock().unwrap();
    for (url, document) in documents {
        net.pages.insert(url.clone(), Ok((200, written(document))));
    }
}

fn world() -> World {
    let world = pushes::world();
    publish(&world, &vectors()[0][1]);
    world
}

fn refused(reply: &Reply, why: &str) {
    reply.is(400, INVALID, why);
}

#[test]
fn attestations_as_the_reference_sees_them() {
    let (mut good, mut bad, mut stricter, mut words) = (0, 0, Vec::new(), Vec::new());
    for row in vectors() {
        let name = row[0].text().unwrap();
        let world = pushes::world();
        publish(&world, &row[1]);
        let attestation = token(&row[2]);
        let theirs = |at: usize| match row[at].get("ok") {
            Some(app) => (200, app.text().unwrap().to_string()),
            None => (400, row[at].get("message").unwrap().text().unwrap().to_string()),
        };
        let ours = [show(&world, &attestation), show(&world, &attestation)].map(|reply| match reply.status {
            200 => (200, reply.text()),
            status => {
                assert_eq!((status, reply.at("error").as_str()), (400, INVALID), "{name}");
                (400, reply.at("message"))
            }
        });
        match (theirs(3).0, ours[0].0) {
            (200, 200) => {
                good += 1;
                assert_eq!(ours, [theirs(3), theirs(4)], "{name}");
            }
            (400, 400) => {
                bad += 1;
                if ours[0] != theirs(3) {
                    words.push(format!("{name}: {}", ours[0].1));
                }
                assert_eq!(ours[0], ours[1], "{name}");
            }
            (200, _) => stricter.push(format!("{name}: {}", ours[0].1)),
            _ => panic!("{name}: the reference refuses it"),
        }
    }
    assert_eq!((good, bad), (16, 43));
    // Whoever has something else at their own URL isn't that app, and an app is at https:// only.
    assert_eq!(stricter, [format!("metadata of another app: Could not resolve client metadata for \"{APP}\""), "http: Client attestation issuer is not a client_id: http://app.zz/client.json".to_string()]);
    // Nobody is asked for what no app can be called, and a token that wants something of its reader that this one doesn't know isn't looked at any further.
    assert_eq!(words, ["an issuer that is a DID: Client attestation issuer is not a client_id: did:web:app.zz", "crit: Malformed client attestation: unsupported token \"crit\""]);
}

fn questions(world: &World) -> Vec<String> {
    let found = asked(world);
    world.net.lock().unwrap().asked.clear();
    found
}

/// Another one with this ID, for the same app.
fn with_id(id: &str) -> String {
    let now = now_ms() / 1000;
    sign(1, r#"{"alg":"ES256","typ":"atproto-client-attestation+jwt","kid":"one"}"#, &format!(r#"{{"iss":"{APP}","sub":"{APP}","aud":"{HOST}","iat":{now},"exp":{},"jti":"{id}"}}"#, now + 60))
}

/// Two requests with the same one at the same moment, each of which has to ask for the app's documents first.
#[test]
fn an_attestation_counts_once() {
    let world = world();
    let one = right();
    let mut second = None;
    let first = walk_job(&world, &mut ask(&one).job_of(route()), |number, stop| {
        // The other one waits for the answer to the same question, and has it when this one has it.
        if number == 0 {
            assert!(matches!(stop, Stop::Fetch(question) if question.url == APP));
            second = Some(ask(&one).job_of(route()));
        }
        Act::Go
    });
    assert_eq!((first.reply.status, first.reply.text()), (200, APP.to_string()));
    refused(&walk_job(&world, &mut second.unwrap(), |_, _| Act::Go).reply, &format!("Client attestation for \"{APP}\" has already been used"));
    // Another one of the same app isn't the same, and its documents are known by now.
    show(&world, &with_id("another")).ok();
    assert_eq!(questions(&world), [format!("GET {APP}")]);
    // One that was wrong uses nothing up, or somebody could spoil those of others who knows their IDs.
    let [header, claims, _] = [0, 1, 2].map(|at| with_id("a third").split('.').nth(at).unwrap().to_string());
    refused(&show(&world, &format!("{header}.{claims}.{}", base64url_encode(&[7; 64]))), &format!("Invalid client attestation for \"{APP}\""));
    show(&world, &with_id("a third")).ok();
}

/// A stranger can send any text in anybody's name, so whatever can be seen in the text itself comes before the questions to others.
#[test]
fn what_is_wrong_at_once_has_us_ask_nobody() {
    let mut count = 0;
    for row in vectors().into_iter().filter(|row| row[1] == vectors()[0][1]) {
        let name = row[0].text().unwrap();
        let world = world();
        let reply = show(&world, &token(&row[2]));
        // Only whoever knows the app's keys can say something of these.
        let is_about_keys = reply.status == 200 || ["signed by another", "alg none", "ES384", "ES256K", "HS256"].contains(&name);
        assert_eq!(questions(&world), if is_about_keys { vec![format!("GET {APP}")] } else { vec![] }, "{name}");
        count += !is_about_keys as u32;
    }
    assert_eq!(count, 26);
}

/// An app may have a new key, which counts as soon as it is there. Not each stranger who names a key that nobody knows has us look.
#[test]
fn an_app_with_a_new_key() {
    let of = |name: &str| vectors().into_iter().find(|row| row[0].text() == Some(name)).unwrap();
    let world = pushes::world();
    publish(&world, &of("keys at a URL")[1]);
    show(&world, &right()).ok();
    assert_eq!(questions(&world), [format!("GET {APP}"), format!("GET {KEYS}")]);
    let named = |name: &str, id: &str| {
        let now = now_ms() / 1000;
        sign(2, &format!(r#"{{"alg":"ES256","typ":"atproto-client-attestation+jwt","kid":"{name}"}}"#), &format!(r#"{{"iss":"{APP}","sub":"{APP}","aud":"{HOST}","exp":{},"jti":"{id}"}}"#, now + 60))
    };
    let list = written(of("keys at a URL")[1].get(KEYS).unwrap());
    let second = written(of("another key by this name")[1].get(APP).unwrap().get("jwks").unwrap());
    let new = second.replace("\"one\"", "\"two\"");
    assert!(new != second && list != second);
    // We have looked just now.
    let wrong = format!("Invalid client attestation for \"{APP}\"");
    refused(&show(&world, &named("two", "a")), &wrong);
    assert_eq!(questions(&world), Vec::<String>::new());
    // A list that came a minute ago is another matter.
    let world = pushes::world();
    publish(&world, &of("keys at a URL")[1]);
    world.net.lock().unwrap().age = 61_000;
    show(&world, &right()).ok();
    questions(&world);
    world.net.lock().unwrap().age = 0;
    world.net.lock().unwrap().pages.insert(KEYS.into(), Ok((200, new)));
    let reply = show(&world, &named("two", "a"));
    assert_eq!((questions(&world), reply.status), (vec![format!("GET {KEYS}")], 200), "{}", reply.text());
    refused(&show(&world, &right()), &wrong);
}

/// It needn't be one that people could sign in with. Whoever tries that hears what is wrong with it, before and after.
#[test]
fn an_app_that_signs_nobody_in() {
    let world = pushes::world();
    publish(&world, &vectors().into_iter().find(|row| row[0].text() == Some("no alg for its keys")).unwrap()[1]);
    let push = || pushes::push(&world, &pushes::body(APP)).is_refused(400, "invalid_client_metadata", &format!("Invalid client metadata for \"{APP}\": token_endpoint_auth_signing_alg has to be ES256"));
    push();
    show(&world, &with_id("a")).ok();
    push();
    show(&world, &with_id("b")).ok();
    // And all that takes one question to them.
    assert_eq!(questions(&world), [format!("GET {APP}")]);
}

/// What isn't the attestation's fault has another name, so an app may try again with the same one: it wasn't used up.
#[test]
fn what_goes_wrong_here_uses_nothing_up() {
    let world = world();
    for number in 0..20 {
        pushes::push_from(&world, &pushes::body(&format!("https://b{number}.zz/x.json")), "192.0.2.77");
    }
    let one = right();
    let mut from = ask(&one);
    from.ip = "192.0.2.77".into();
    walk_job(&world, &mut from.job_of(route()), |_, _| Act::Go).reply.is(429, "RateLimitExceeded", "Rate Limit Exceeded");
    // No room for the question.
    let refused = walk_job(&world, &mut ask(&one).job_of(route()), |_, _| Act::Refuse).reply;
    assert!(refused.status >= 429 && refused.at("error") != INVALID, "{}", refused.text());
    show(&world, &one).ok();
}

/// The operator's word on apps counts here too, and nobody is asked for one that may not come.
#[test]
fn an_app_that_may_not_come() {
    let of = |change: &dyn Fn(&mut server::Config)| {
        let world = World::with(|config| {
            config.has_oauth = true;
            change(config);
        });
        publish(&world, &vectors()[0][1]);
        world
    };
    for world in [of(&|config| config.oauth_refused = vec![APP.into()]), of(&|config| config.oauth_apps = Some(vec!["https://other.zz/client.json".into()]))] {
        refused(&show(&world, &right()), &format!("The operator of this server doesn't let \"{APP}\" in"));
        assert_eq!(questions(&world), Vec::<String>::new());
    }
    for world in [of(&|config| config.oauth_apps = Some(vec![APP.into()])), of(&|config| config.has_oauth = false)] {
        show(&world, &right()).ok();
    }
}

/// Its minute may be over before the job is done, which may have to ask others for other things.
#[test]
fn an_attestation_that_ends_meanwhile() {
    let world = world();
    let now = now_ms();
    let until = now / 1000 + 2;
    let short = sign(1, r#"{"alg":"ES256","typ":"atproto-client-attestation+jwt","kid":"one"}"#, &format!(r#"{{"iss":"{APP}","sub":"{APP}","aud":"{HOST}","iat":{},"exp":{until},"jti":"short"}}"#, now / 1000));
    let slow = Box::leak(Box::new(Route {
        handler: |turn| {
            let sent = turn.input.get("email").and_then(Json::text).unwrap_or_default().to_string();
            let app = server::attested(turn, &sent, HOST)?;
            let _ = turn.fetch(server::Question::get("https://slow.zz/".to_string()))?;
            Ok(Done::read(Response::new(200, Body::Bytes(app.into_bytes()))))
        },
        ..*route()
    }));
    let walk = walk_job(&world, &mut ask(&short).job_of(slow), |_, stop| {
        if matches!(stop, Stop::Fetch(question) if question.url == "https://slow.zz/") {
            while now_ms() < until * 1000 {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            return Act::Answer(Ok(Fetched { status: 200, mime: String::new(), etag: String::new(), body: Vec::new(), at: now_ms() }));
        }
        Act::Go
    });
    assert_eq!((walk.reply.status, walk.reply.text(), walk.stops.len()), (200, APP.to_string(), 2));
    refused(&show(&world, &short), &format!("Invalid client attestation for \"{APP}\""));
}

/// What was used is forgotten with the process, so nothing from before counts but for the few seconds that clocks may differ. The app makes another one for its next try.
#[test]
fn an_attestation_from_before_the_start() {
    let made = |ago: u64, id: &str| {
        let now = now_ms() / 1000;
        sign(1, r#"{"alg":"ES256","typ":"atproto-client-attestation+jwt","kid":"one"}"#, &format!(r#"{{"iss":"{APP}","sub":"{APP}","aud":"{HOST}","iat":{},"exp":{},"jti":"{id}"}}"#, now - ago, now - ago + 60))
    };
    let world = world();
    let why = format!("Client attestation for \"{APP}\" is from before the last start of this server, which can't say whether it was used");
    refused(&show(&world, &made(20, "old")), &why);
    refused(&show(&world, &made(20, "old")), &why);
    show(&world, &made(0, "new")).ok();
    // Somebody whose clock is a little behind
    show(&world, &made(3, "behind")).ok();
}

/// The whole way to a credential, for an app that signs people in and a space that lets in this one only. The job waits for the app's document and for the syncer's word, so it runs several times, and
/// uses up each of the two tokens once.
#[test]
fn a_space_that_lets_in_one_app() {
    use crate::spaces::{AUTHORIZE, any_key, members, person};
    let world = world();
    let (alice, bob) = (person(&world, "alice"), person(&world, "bob"));
    let space = alice.space(&world, "main", &members(&format!(r#""allowedApps":["{APP}"]"#)));
    alice.invite(&world, &space, &bob.did, true, false);
    world.net.lock().unwrap().syncers.push("https://syncer.zz".into());
    questions(&world);

    let delegation = || bob.get(&world, "com.atproto.space.getDelegationToken", &format!("space={space}")).ok().at("token");
    let attestation = |id: &str| {
        let now = now_ms() / 1000;
        let claims = format!(r#"{{"iss":"{APP}","sub":"{APP}","aud":"{}#atproto_pds","iat":{now},"exp":{},"jti":"{id}"}}"#, alice.did, now + 60);
        sign(1, r#"{"alg":"ES256","typ":"atproto-client-attestation+jwt","kid":"one"}"#, &claims)
    };
    let holder = any_key(Curve::P256).public().to_did_key();
    let authorize = |delegation: &str, more: &str| world.ask(&Ask::post(AUTHORIZE, &format!(r#"{{"space":"{space}","credentialKey":"{holder}","delegationToken":"{delegation}"{more}}}"#)));
    let by_app = |attestation: &str| format!(r#","clientAttestation":"{attestation}""#);

    let (first, one) = (delegation(), attestation("one"));
    let reply = authorize(&first, &format!(r#"{},"notify":{{"endpoint":"https://syncer.zz","token":"t"}}"#, by_app(&one)));
    assert!(reply.ok().at("credential").contains('.'));
    let asked = questions(&world);
    assert!(asked.contains(&format!("GET {APP}")) && asked.iter().any(|url| url.starts_with("POST https://syncer.zz/")), "{asked:?}");

    authorize(&first, &by_app(&attestation("two"))).is(400, "InvalidDelegationToken", "delegation token has already been used");
    refused(&authorize(&delegation(), &by_app(&one)), &format!("Client attestation for \"{APP}\" has already been used"));
    // No word of an app, or one for another host
    authorize(&delegation(), "").is(400, "AppNotAuthorized", "Application not authorized for this space");
    refused(&authorize(&delegation(), &by_app(&right())), &format!("Invalid client attestation for \"{APP}\""));
    authorize(&delegation(), &by_app(&attestation("three"))).ok();
}
