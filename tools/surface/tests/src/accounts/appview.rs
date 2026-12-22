//! What goes to the AppView with a token for somebody else: a feed, and where to send notifications.

use super::proxy::{Site, all, answered, asked, begin, entry, publish, refused, sent, services, token};
use super::sessions::{app_password, go, sign_in};
use super::steps::change;
use crate::world::{Ask, Reply, World, service};
use cbor::Limits;
use http::{Body, ClientRequest, Method};
use json::Json;
use server::Failure;

const FEED: &str = "app.bsky.feed.getFeed";
const SKELETON: &str = "app.bsky.feed.getFeedSkeleton";
const REGISTER: &str = "app.bsky.notification.registerPush";
const UNREGISTER: &str = "app.bsky.notification.unregisterPush";
const VIEW: &str = "did:web:view.zz";
const MAKER: &str = "did:web:maker.zz";
const PUSHER: &str = "did:web:push.zz";
const URI: &str = "at://did:plc:aaaaaaaaaaaaaaaaaaaaaaaa/app.bsky.feed.generator/y:1";
/// Where the AppView has the feed's record.
const RECORD: &str =
    "https://view.zz/xrpc/com.atproto.repo.getRecord?repo=did%3Aplc%3Aaaaaaaaaaaaaaaaaaaaaaaaa&collection=app.bsky.feed.generator&rkey=y%3A1";

fn found(world: &World, answer: Result<(u16, &str), Failure>) {
    let answer = answer.map(|(status, body)| (status, body.to_string()));
    world.net.lock().unwrap().pages.insert(RECORD.into(), answer);
}

fn record(did: &str) -> String {
    format!(r#"{{"uri":"{URI}","cid":"x","value":{{"$type":"app.bsky.feed.generator","did":"{did}"}}}}"#)
}

fn feed(uri: &str, session: &str) -> Ask {
    Ask::get(FEED, &format!("feed={uri}&limit=3")).bearer(session)
}

#[test]
fn a_feed_gets_a_token_for_whoever_makes_it() {
    let (world, alice, session) = begin(services);
    found(&world, Ok((200, &record(MAKER))));
    let request = sent(&world, &feed(URI, &session));
    assert_eq!((request.url, request.method == Method::Get), (format!("https://view.zz/xrpc/{FEED}?feed={URI}&limit=3"), true));
    assert_eq!(asked(&world), [format!("GET {RECORD}")]);
    let request = sent(&world, &feed(URI, &session));
    assert_eq!(token(&world, &alice, &request), (MAKER.into(), SKELETON.into()));
    asked(&world);

    // The record is always the AppView's, whoever is asked for the feed. A part of it is in it.
    publish(&world, "did:web:other.zz", &entry("#bsky_appview", "https://other.zz"));
    let request = sent(&world, &feed(&format!("{URI}#/value"), &session).header("Atproto-Proxy", "did:web:other.zz#bsky_appview"));
    assert!(request.url.starts_with("https://other.zz/xrpc/app.bsky.feed.getFeed?"), "{}", request.url);
    assert_eq!(token(&world, &alice, &request), (MAKER.into(), SKELETON.into()));
    assert_eq!(asked(&world)[0], format!("GET {RECORD}"));

    // Of a name
    let by_name = "https://view.zz/xrpc/com.atproto.repo.getRecord?repo=bob.test&collection=app.bsky.feed.generator&rkey=y";
    world.net.lock().unwrap().pages.insert(by_name.into(), Ok((200, record("did:plc:bbbbbbbbbbbbbbbbbbbbbbbb"))));
    let request = sent(&world, &feed("at://bob.test/app.bsky.feed.generator/y", &session));
    asked(&world);
    // As `URLSearchParams` has it, which is stricter than `encodeURIComponent`.
    world.pass(&feed("at://bob.test/app.bsky.feed.generator/a~b_c.d-e", &session)).err().unwrap();
    assert_eq!(asked(&world), [format!("GET {}", by_name.replace("rkey=y", "rkey=a%7Eb_c.d-e"))]);
    assert_eq!(token(&world, &alice, &request), ("did:plc:bbbbbbbbbbbbbbbbbbbbbbbb".into(), SKELETON.into()));

    app_password(&world, &alice.at("did"), "app", "aaaa-bbbb-cccc-dddd", false);
    let app = go(&world, &sign_in("alice.pds.test", "aaaa-bbbb-cccc-dddd")).ok().at("accessJwt");
    sent(&world, &feed(URI, &app));
}

#[test]
fn whoever_asks_for_a_feeds_record_is_not_said() {
    let (world, _, session) = begin(services);
    found(&world, Ok((200, &record(MAKER))));
    let mut job = feed(URI, &session).header("Accept-Language", "fr").job();
    let server::Step::Fetch(question) = job.run(&world.server, store::Reads::Cached) else { panic!("it asks nobody") };
    assert_eq!((question.url.as_str(), question.is_post, question.redirects, question.timeout_ms), (RECORD, false, 0, 10_000));
    assert_eq!(question.headers, [("Accept".to_string(), "application/json".to_string())]);
}

#[test]
fn a_feed_that_nobody_makes() {
    let (world, _, session) = begin(services);
    let ask = |answer: Result<(u16, &str), Failure>| {
        found(&world, answer);
        match world.pass(&feed(URI, &session)) {
            Ok(_) => panic!("it is passed on"),
            Err(reply) => reply,
        }
    };
    let unknown = |did: &str| ask(Ok((200, did))).is(400, "UnknownFeed", "could not resolve feed did");
    unknown(&record("maker.zz"));
    unknown(&record(""));
    unknown(&record("did:web:"));
    unknown(&record(MAKER).replace("\"did\":\"", "\"dod\":\""));
    unknown(r#"{"value":{"did":1}}"#);
    unknown(r#"{"value":7}"#);
    unknown("{}");
    // What the AppView says goes to the client, but never as a mistake of ours.
    ask(Ok((400, r#"{"error":"RecordNotFound","message":"Could not locate it"}"#))).is(400, "RecordNotFound", "Could not locate it");
    ask(Ok((500, r#"{"error":"InternalServerError","message":"x"}"#))).is(502, "InternalServerError", "x");
    ask(Ok((429, "no"))).is(429, "RateLimitExceeded", "Rate Limit Exceeded");
    for answer in [Ok((200, "no JSON")), Ok((302, "{}")), Ok((100, "{}")), Err(Failure::Other), Err(Failure::Unreachable), Err(Failure::Unsent), Err(Failure::NoSuchName)] {
        ask(answer).is(502, "UpstreamFailure", "Upstream service unreachable");
    }
}

#[test]
fn what_nobody_is_asked_for() {
    let (world, alice, session) = begin(services);
    found(&world, Ok((200, &record(MAKER))));
    refused(&world, &Ask::get(FEED, &format!("feed={URI}"))).is(401, "AuthMissing", "Authentication Required");
    refused(&world, &Ask::get(FEED, "").bearer(&session)).is(400, "InvalidRequest", "Invalid app.bsky.feed.getFeed params: Missing required key \"feed\"");
    for uri in ["at://did:plc:aaaaaaaaaaaaaaaaaaaaaaaa", "at://did:plc:aaaaaaaaaaaaaaaaaaaaaaaa/app.bsky.feed.generator"] {
        refused(&world, &feed(uri, &session)).is(400, "InvalidRequest", "feed must be the URI of a record");
    }
    change(&world, &alice.at("did"), |account| account.takedown = Some("x".into()));
    refused(&world, &feed(URI, &session)).is(401, "AccountTakedown", "Account has been taken down");
    // Not even for the document of who would be told
    for did in [VIEW, PUSHER] {
        let register = push(REGISTER, did).bearer(&session);
        refused(&world, &register).is(401, "AccountTakedown", "Account has been taken down");
        refused(&world, &Ask { headers: Vec::new(), ..register }).is(401, "AuthMissing", "Authentication Required");
    }
}

/// None of these does anything unless the operator names an AppView.
#[test]
fn without_an_appview_they_are_nobodys() {
    let (world, alice, session) = begin(|_| ());
    for ask in [feed(URI, &session), push(REGISTER, VIEW).bearer(&session), push(UNREGISTER, VIEW).bearer(&session)] {
        refused(&world, &ask).is(400, "InvalidRequest", &format!("No service configured for {}", ask.nsid));
        let named = ask.clone().header("Atproto-Proxy", "did:web:api.bsky.app#bsky_appview");
        refused(&world, &named).is(400, "InvalidRequest", "this server doesn't pass requests on to that service");
    }
    // Whoever names a service that may be asked gets there as with any other method.
    let (world, alice_there, session) = begin(|config| config.any_service = true);
    let request = sent(&world, &feed(URI, &session).header("Atproto-Proxy", "did:web:chat.zz#bsky_chat"));
    assert_eq!(token(&world, &alice_there, &request), ("did:web:chat.zz".into(), FEED.into()));
    drop(alice);
}

// ---- Notifications

fn body(did: &str) -> String {
    format!(r#"{{"serviceDid":"{did}","token":"a \" \u00e9","platform":"ios","appId":"x","more":[1.50]}}"#)
}

fn push(nsid: &str, did: &str) -> Ask {
    Ask::post(nsid, &body(did))
}

fn notifier(id: &str, kind: &str, url: &str) -> String {
    format!(r#"{{"id":"{id}","type":"{kind}","serviceEndpoint":"{url}"}}"#)
}

fn told(request: &ClientRequest) -> (String, String) {
    let Body::Bytes(bytes) = &request.body else { panic!("no body") };
    (request.url.clone(), String::from_utf8(bytes.clone()).unwrap())
}

#[test]
fn whoever_sends_notifications_is_told_where() {
    let (world, alice, session) = begin(services);
    publish(&world, PUSHER, &notifier("#bsky_notif", "BskyNotificationService", "https://push.zz:8443"));
    for nsid in [REGISTER, UNREGISTER] {
        for (did, place) in [(VIEW, "https://view.zz"), (PUSHER, "https://push.zz:8443")] {
            // Only the body says who that is, and nothing else of the request goes along.
            let ask = push(nsid, did).bearer(&session).header("Atproto-Proxy", "did:web:chat.zz#bsky_chat");
            let ask = ask.header("Accept-Language", "fr").header("X-Atproto-Thing", "1").header("Cookie", "a=b");
            let request = sent(&world, &ask);
            assert_eq!(token(&world, &alice, &request), (did.into(), nsid.into()));
            assert!(request.method == Method::Post);
            let (url, body) = told(&request);
            assert_eq!(url, format!("{place}/xrpc/{nsid}"));
            assert_eq!(body, format!(r#"{{"serviceDid":"{did}","token":"a \" é","platform":"ios","appId":"x","more":[1.5]}}"#));
            let names: Vec<String> = all(&request.headers).into_keys().collect();
            assert_eq!(names, ["authorization", "content-type", "egress-max-body", "egress-redirects", "egress-timeout-ms"]);
            assert_eq!(request.headers.get("content-type"), Some("application/json"));
        }
    }
    // The AppView's document isn't needed for what the operator said of it.
    asked(&world);
    sent(&world, &push(REGISTER, VIEW).bearer(&session));
    assert_eq!(asked(&world), [""; 0]);
}

/// The app of somebody who waits for an account may say where to send word of it, and nothing else.
#[test]
fn whoever_waits_for_an_account_can_register() {
    let (world, alice, _) = begin(services);
    let part = |text: &str| json::parse(text.as_bytes(), &Limits::RECORD).unwrap_or_else(|_| panic!("{text}"));
    let claims = format!(
        r#"{{"scope":"com.atproto.signupQueued","aud":"did:web:pds.test","sub":"{}","iat":1,"exp":4102444800}}"#,
        alice.at("did")
    );
    let queued = token::sign_hs256(&hash::HmacKey::new(b"a secret of the tests"), &part(r#"{"typ":"at+jwt","alg":"HS256"}"#), &part(&claims));
    let request = sent(&world, &push(REGISTER, VIEW).bearer(&queued));
    assert_eq!(token(&world, &alice, &request), (VIEW.into(), REGISTER.into()));
    for ask in [push(UNREGISTER, VIEW).bearer(&queued), feed(URI, &queued)] {
        refused(&world, &ask).is(400, "InvalidToken", "Bad token scope");
    }
}

#[test]
fn a_service_that_sends_no_notifications() {
    let (world, _, session) = begin(services);
    let ask = |did: &str| match world.pass(&push(REGISTER, did).bearer(&session)) {
        Ok(_) => panic!("it is passed on"),
        Err(reply) => reply,
    };
    let no_place = format!("invalid notification service details in did document: {PUSHER}");
    for services in [
        String::new(),
        notifier("#bsky_notif", "BskyAppView", "https://push.zz"),
        notifier("#bsky_notifs", "BskyNotificationService", "https://push.zz"),
        r##"{"id":"#bsky_notif","type":"BskyNotificationService","serviceEndpoint":{"a":"b"}}"##.into(),
    ] {
        let (world, _, session) = begin(super::proxy::services);
        publish(&world, PUSHER, &services);
        let Err(reply) = world.pass(&push(REGISTER, PUSHER).bearer(&session)) else { panic!("it is passed on") };
        reply.is(400, "InvalidRequest", &no_place);
    }
    publish(&world, "did:web:inside.zz", &notifier("#bsky_notif", "BskyNotificationService", "https://127.0.0.1"));
    ask("did:web:inside.zz").is(502, "UpstreamFailure", "Upstream service unreachable");
    ask("did:web:nobody.zz").is(400, "InvalidRequest", "could not resolve did document: did:web:nobody.zz");
    ask("did:key:zabc").is(400, "InvalidRequest", "could not resolve did document: did:key:zabc");
    let page = |url: &str, status: u16, body: &str| world.net.lock().unwrap().pages.insert(url.into(), Ok((status, body.into())));
    page("https://odd.zz/.well-known/did.json", 200, "{}");
    ask("did:web:odd.zz").is(400, "InvalidRequest", "invalid did document: did:web:odd.zz");
    page("https://plc.test/did%3Aplc%3Aaaaaaaaaaaaaaaaaaaaaaaaa", 500, "{}");
    ask("did:plc:aaaaaaaaaaaaaaaaaaaaaaaa").is(500, "InternalServerError", "Internal Server Error");
    for body in ["{}", r#"{"serviceDid":"x","token":"a","platform":"ios","appId":"x"}"#] {
        assert_eq!(world.ask(&Ask::post(REGISTER, body).bearer(&session)).status, 400);
    }
}

#[test]
fn only_a_service_that_the_settings_allow_is_told() {
    let (world, _, session) = begin(|config| config.appview = Some(service(VIEW)));
    refused(&world, &push(REGISTER, PUSHER).bearer(&session)).is(400, "InvalidRequest", "this server doesn't pass requests on to that service");
    sent(&world, &push(REGISTER, VIEW).bearer(&session));
}

#[test]
fn a_registration_has_no_answer_but_an_error() {
    let site = Site::new();
    let tell = |status: u16, text: &str| -> Reply {
        let answer = site.post(REGISTER, &body(VIEW));
        let mut sent = site.next();
        assert_eq!(sent.first, format!("POST https://view.zz/xrpc/{REGISTER} HTTP/1.1"));
        let length = sent.headers["content-length"].parse().unwrap();
        assert!(matches!(json::parse(&sent.body(length), &cbor::Limits::RECORD), Ok(Json::Object(_))));
        sent.answer(status, "Content-Type: application/json\r\nAtproto-Repo-Rev: x\r\n", text.as_bytes());
        answered(answer)
    };
    for (status, body) in [(200, ""), (200, r#"{"a":1}"#), (204, ""), (299, "x")] {
        let reply = tell(status, body);
        assert_eq!((reply.status, reply.text().as_str()), (200, ""), "{status}");
        assert!(reply.headers.get("atproto-repo-rev").is_none() && reply.headers.get("content-type").is_none());
    }
    tell(302, "").is(502, "UpstreamFailure", "Upstream service unreachable");
    tell(400, r#"{"error":"BadToken","message":"no"}"#).is(400, "BadToken", "no");
    tell(500, r#"{"error":"X","message":"no"}"#).is(502, "X", "no");
    let answer = site.post(REGISTER, &body(VIEW));
    drop(site.next());
    answered(answer).is(502, "UpstreamFailure", "Upstream service unreachable");
}
