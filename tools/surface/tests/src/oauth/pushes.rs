//! `POST /oauth/par`, whole: what a stranger can make us do with it, and what an app gets.

use super::proofs::Client;
use crate::requests::{Sent, Site};
use crate::world::{Ask, Reply, World, now_ms};
use encoding::{base64url_decode, base64url_encode};
use hash::{HmacKey, hmac_sha256, sha256};
use http::Method;
use oauth::{LIVES, Mode, Request};
use server::{Failure, OAUTH, Step};
use std::cell::Cell;
use std::sync::atomic::{AtomicU32, Ordering};
use store::Reads;

pub const PAR: &str = "/oauth/par";
pub const URL: &str = "https://pds.test/oauth/par";
pub const APP: &str = "https://app.zz/client.json";
pub const LOCAL: &str = "http://localhost?scope=atproto%20transition:generic";
/// For an app that has one place for its answers. `LOCAL` has two.
const ASKS: [(&str, &str); 5] =
    [("response_type", "code"), ("code_challenge", "c"), ("code_challenge_method", "S256"), ("scope", "atproto"), ("state", "s t&u")];

pub fn world() -> World {
    World::with(|config| config.has_oauth = true)
}

/// What the app at this URL says of itself.
pub fn papers(id: &str) -> String {
    format!(
        r#"{{"client_id":"{id}","scope":"atproto transition:generic","redirect_uris":["https://app.zz/cb"],"token_endpoint_auth_method":"none","dpop_bound_access_tokens":true,"grant_types":["authorization_code","refresh_token"]}}"#
    )
}

pub fn publish(world: &World, id: &str) {
    world.net.lock().unwrap().pages.insert(id.into(), Ok((200, papers(id))));
}

pub fn form(pairs: &[(&str, &str)]) -> String {
    let escaped = |text: &str| -> String {
        text.bytes().map(|byte| if byte.is_ascii_alphanumeric() { (byte as char).to_string() } else { format!("%{byte:02X}") }).collect()
    };
    let fields: Vec<String> = pairs.iter().map(|(name, value)| format!("{}={}", escaped(name), escaped(value))).collect();
    fields.join("&")
}

pub fn body(id: &str) -> String {
    form(&[&[("client_id", id)], &ASKS[..]].concat())
}

/// One that nobody has used. `nonce`: with this, or without any.
pub fn proof(client: &Client, url: &str, nonce: Option<&str>) -> String {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let nonce = nonce.map_or(String::new(), |nonce| format!(r#","nonce":"{nonce}""#));
    let id = COUNT.fetch_add(1, Ordering::Relaxed);
    client.sign(&format!(r#"{{"jti":"number {id}","htm":"POST","htu":"{url}","iat":{}{nonce}}}"#, now_ms() / 1000))
}

pub fn ask(body: &str) -> Ask {
    let mut ask = Ask::post(PAR, body);
    ask.headers = vec![("Content-Type".into(), "application/x-www-form-urlencoded".into())];
    ask
}

pub fn send(world: &World, ask: &Ask) -> Reply {
    world.finish(&mut ask.job_of(&OAUTH[0]), Reads::Cached)
}

/// What an app that has no nonce yet gets one from.
pub fn nonce(world: &World) -> String {
    let app = world.server.config.oauth_apps.as_ref().map_or(LOCAL, |apps| &apps[0]);
    let answer = send(world, &ask(&body(app)).header("DPoP", &proof(&Client::new(0), URL, None)));
    answer.is_refused(400, "use_dpop_nonce", "Authorization server requires nonce in DPoP proof");
    answer.headers.get("dpop-nonce").expect("no nonce").to_string()
}

/// With a right proof by the first client's key.
pub fn push(world: &World, body: &str) -> Reply {
    push_from(world, body, "192.0.2.1")
}

/// The same before it is sent.
pub fn right(world: &World, body: &str) -> Ask {
    ask(body).header("DPoP", &proof(&Client::new(0), URL, Some(&nonce(world))))
}

pub fn push_from(world: &World, body: &str, ip: &str) -> Reply {
    let mut ask = right(world, body);
    ask.ip = ip.into();
    send(world, &ask)
}

impl Reply {
    #[track_caller]
    pub fn is_refused(&self, status: u16, name: &str, why: &str) {
        assert_eq!((self.status, self.at("error").as_str(), self.at("error_description").as_str()), (status, name, why));
    }
}

pub fn asked(world: &World) -> Vec<String> {
    world.net.lock().unwrap().asked.clone()
}

/// The same with a nonce from before.
pub fn push_with(world: &World, body: &str, ip: &str, nonce: &str) -> Reply {
    let mut ask = ask(body).header("DPoP", &proof(&Client::new(0), URL, Some(nonce)));
    ask.ip = ip.into();
    send(world, &ask)
}

/// The request that is in the answer. Only the server's key opens it.
pub fn opened(answer: &Reply, id: &str) -> Request {
    let key = HmacKey::new(&hmac_sha256(b"a secret of the tests", b"oauth request"));
    Request::open(&answer.at("request_uri"), id, &key, LIVES, now_ms()).expect("it isn't one of ours")
}

#[test]
fn an_app_gets_its_request_uri() {
    let world = world();
    publish(&world, APP);
    let before = now_ms();
    let answer = push(&world, &body(APP));
    assert_eq!((answer.status, answer.at("expires_in").as_str()), (201, "300"), "{}", answer.text());
    let request = opened(&answer, APP);
    assert!((before..=now_ms()).contains(&request.made()));
    let id = request.id;
    let expected = Request {
        id,
        client: sha256(APP.as_bytes()),
        redirect: "https://app.zz/cb".into(),
        scope: "atproto".into(),
        state: Some("s t&u".into()),
        challenge: "c".into(),
        mode: Mode::Query,
        hint: None,
        key: Client::new(0).thumbprint,
        signer: None,
        refreshes: true,
        is_silent: false,
    };
    assert_eq!(request, expected);
    assert_eq!(asked(&world), [format!("GET {APP}")]);

    // The next one needs no fetch, and is another request.
    let next = opened(&push(&world, &body(APP)), APP);
    assert_ne!(next.id, id);
    assert_eq!(asked(&world).len(), 1);
}

/// RFC 9126, 9449 and 6749: what there is around each answer. Apps are pages elsewhere, too.
#[test]
fn headers_of_the_answers() {
    let world = world();
    let good = form(&[("client_id", LOCAL), ("redirect_uri", "http://127.0.0.1:4000/")]) + "&" + &form(&ASKS);
    for (answer, status) in [(push(&world, &good), 201), (push(&world, "client_id=nope"), 400), (send(&world, &ask(&good)), 401)] {
        assert_eq!(answer.status, status, "{}", answer.text());
        for (name, value) in [("content-type", "application/json"), ("cache-control", "no-store"), ("pragma", "no-cache"), ("access-control-allow-headers", "Content-Type,DPoP")] {
            assert_eq!(answer.headers.get(name), Some(value), "{status}");
        }
        assert_eq!(base64url_decode(answer.headers.get("dpop-nonce").unwrap()).unwrap().len(), 32);
        assert!((0..answer.headers.len()).any(|at| answer.headers.at(at) == (b"Access-Control-Expose-Headers".as_slice(), b"DPoP-Nonce".as_slice())));
        let challenge = answer.headers.get("www-authenticate");
        let expected = r#"DPoP algs="ES256", error="invalid_dpop_proof", error_description="DPoP proof required""#;
        assert_eq!(challenge, (status == 401).then_some(expected));
    }
}

/// What may be read, for how long, and that nothing says who wanted it.
#[test]
fn what_we_ask_of_an_app() {
    let world = world();
    let ask = ask(&body(APP)).header("DPoP", &proof(&Client::new(0), URL, Some(&nonce(&world))));
    let mut job = ask.job_of(&OAUTH[0]);
    let Step::Fetch(question) = job.run(&world.server, Reads::Cached) else { panic!("it asks nothing") };
    assert_eq!((question.url.as_str(), question.is_post, question.body.len()), (APP, false, 0));
    assert_eq!((question.most, question.redirects, question.timeout_ms), (65_536, 0, 5000));
    assert_eq!(question.headers, [("Accept".to_string(), "application/json".to_string())]);
}

/// A stranger can send as many as the limits let through, so nothing may be left of any.
#[test]
fn par_stores_nothing() {
    let world = world();
    publish(&world, APP);
    let before = world.events().len();
    for body in [body(APP), body(LOCAL), "client_id=nope".into(), body("https://nobody.zz/client.json")] {
        let ask = ask(&body).header("DPoP", &proof(&Client::new(0), URL, Some(&nonce(&world))));
        let mut job = ask.job_of(&OAUTH[0]);
        loop {
            match job.run(&world.server, Reads::Cached) {
                Step::Answer(_) => break,
                Step::Fetch(question) => {
                    let page = world.net.lock().unwrap().pages.get(&question.url).cloned();
                    let answer = page.unwrap_or(Err(Failure::NoSuchName));
                    let answer = answer.map(|(status, body)| server::Fetched { status, mime: "application/json".into(), etag: String::new(), body: body.into(), at: 0 });
                    job.fetched(question, answer);
                }
                _ => panic!("it does something else"),
            }
        }
        assert!(!job.needs_cleaning());
    }
    assert_eq!(world.events().len(), before);
}

/// Each of these is refused before we ask anybody for anything.
#[test]
fn no_fetch_without_a_proof() {
    let world = world();
    publish(&world, APP);
    let (ours, other) = (Client::new(0), Client::new(1));
    let nonce = nonce(&world);
    let good = proof(&ours, URL, Some(&nonce));
    let refused = |headers: &[&str], status: u16, name: &str, why: &str| {
        let mut ask = ask(&body(APP));
        for value in headers {
            ask = ask.header("DPoP", value);
        }
        send(&world, &ask).is_refused(status, name, why);
        assert_eq!(asked(&world), Vec::<String>::new(), "{why}");
    };
    let invalid = |headers: &[&str], why: &str| refused(headers, 401, "invalid_dpop_proof", why);
    invalid(&[], "DPoP proof required");
    invalid(&[""], "DPoP header cannot be empty");
    invalid(&[&good, &proof(&ours, URL, Some(&nonce))], "DPoP header must contain a single proof");
    invalid(&["nope"], "Failed to verify DPoP proof");
    invalid(&[&proof(&ours, "https://pds.test/oauth/token", Some(&nonce))], "DPoP \"htu\" mismatch");
    let thiefs = proof(&other, URL, Some(&nonce));
    let mixed = format!("{}.{}", good.rsplit_once('.').unwrap().0, thiefs.rsplit_once('.').unwrap().1);
    invalid(&[&mixed], "Failed to verify DPoP proof: signature verification failed");
    refused(&[&proof(&ours, URL, None)], 400, "use_dpop_nonce", "Authorization server requires nonce in DPoP proof");
    refused(&[&proof(&ours, URL, Some("nope"))], 400, "use_dpop_nonce", "DPoP \"nonce\" mismatch");
    // What is wrong with the request itself comes first, as nothing is as cheap to say.
    let answer = send(&world, &ask("scope=atproto").header("DPoP", &good));
    answer.is_refused(400, "invalid_client", "Client credentials missing: client_id is required");
    let answer = send(&world, &ask(&form(&[("client_id", APP)])).header("DPoP", &good));
    answer.is_refused(400, "invalid_request", "Invalid authorization request: response_type is required");
    assert_eq!(asked(&world).len(), 0);
}

/// Whoever sees a request can't send it again, but the job that has it may run as often as it needs.
#[test]
fn a_proof_works_once() {
    let world = world();
    publish(&world, APP);
    let ask = ask(&body(APP)).header("DPoP", &proof(&Client::new(0), URL, Some(&nonce(&world))));
    // This one runs twice, as the app isn't known yet.
    assert_eq!(send(&world, &ask).status, 201);
    assert_eq!(asked(&world).len(), 1);
    for _ in 0..2 {
        send(&world, &ask).is_refused(401, "invalid_dpop_proof", "DPoP proof replayed");
    }
    // Refused or not, it was used.
    let lost = self::ask("client_id=nope&response_type=code").header("DPoP", &proof(&Client::new(0), URL, Some(&nonce(&world))));
    assert_eq!(send(&world, &lost).status, 400);
    send(&world, &lost).is_refused(401, "invalid_dpop_proof", "DPoP proof replayed");
}

/// Whoever names a URL is told whether an app is there, and nothing else about what is.
#[test]
fn what_an_app_answers() {
    let unclear = format!("Unable to obtain client metadata for \"{APP}\". It has to be answered with 200, application/json, and a client_id that is this URL");
    let json = "application/json";
    let good = papers(APP);
    for (name, page, mime) in [
        ("no such name", Err(Failure::NoSuchName), json),
        ("an address of our own network, or nobody there", Err(Failure::Unreachable), json),
        ("no egress proxy", Err(Failure::Unsent), json),
        ("too late, or too long", Err(Failure::Other), json),
        ("404", Ok((404, good.clone())), json),
        ("201", Ok((201, good.clone())), json),
        ("a redirect", Ok((302, good.clone())), json),
        ("a page", Ok((200, "<html>".into())), "text/html"),
        ("another type", Ok((200, good.clone())), "text/plain"),
        ("no type", Ok((200, good.clone())), ""),
        ("another JSON", Ok((200, good.clone())), "application/ld+json"),
        ("no JSON", Ok((200, "{".into())), json),
        ("a list", Ok((200, "[]".into())), json),
        ("other JSON", Ok((200, r#"{"secret":"x"}"#.into())), json),
        ("another app", Ok((200, papers("https://app.zz/other.json"))), json),
        ("deep", Ok((200, "[".repeat(30_000))), json),
    ] {
        let world = world();
        world.net.lock().unwrap().pages.insert(APP.into(), page);
        world.net.lock().unwrap().mimes.insert(APP.into(), mime.into());
        push(&world, &body(APP)).is_refused(400, "invalid_client_metadata", &unclear);
        // Nor do we ask again at once.
        push(&world, &body(APP)).is_refused(400, "invalid_client_metadata", &unclear);
        assert_eq!(asked(&world).len(), 1, "{name}");
    }
    // An app's own words are another thing: somebody has to mend them.
    let world = world();
    world.net.lock().unwrap().pages.insert(APP.into(), Ok((200, good.replace("true", "false"))));
    let why = format!("Invalid client metadata for \"{APP}\": dpop_bound_access_tokens has to be true");
    push(&world, &body(APP)).is_refused(400, "invalid_client_metadata", &why);
    // But not all 64 KB of them, which we would keep, too.
    let other = "https://app.zz/long.json";
    let long = papers(other).replace("https://app.zz/cb", &format!("nope:{}", "x".repeat(60_000)));
    world.net.lock().unwrap().pages.insert(other.into(), Ok((200, long)));
    let why = format!("Invalid client metadata for \"{other}\": redirect_uris has \"nope:{}...", "x".repeat(500 - 24));
    push(&world, &body(other)).is_refused(400, "invalid_client_metadata", &why);
}

/// Only what `apps::names_of_apps` lets through is fetched.
#[test]
fn urls_that_are_not_fetched() {
    let world = world();
    for id in ["https://127.0.0.1/client.json", "https://intranet/client.json", "https://app.zz:22/client.json", "http://app.zz/client.json", "nope", "file:///etc/passwd"] {
        let answer = push(&world, &body(id));
        assert_eq!((answer.status, answer.at("error").as_str()), (400, "invalid_client_metadata"), "{id}");
        assert!(answer.at("error_description").starts_with(&format!("Invalid client ID \"{id}\": ")), "{id}");
    }
    assert_eq!(asked(&world), Vec::<String>::new());
}

/// It isn't for strangers to have the directory asked, or a relay, by saying that an app is there. Both are asked for reasons of our own, and could turn us away. For the AppView: `accounts::strangers::an_app_at_the_appview`.
#[test]
fn an_app_at_the_directory_or_a_relay() {
    let world = |directory: &str, is_on: bool| {
        World::with(|config| {
            (config.plc_url, config.crawlers) = (directory.into(), vec!["https://relay.zz".into(), "http://two.relay.zz:2470".into()]);
            (config.has_oauth, config.lookups_accounts_only) = (true, is_on);
        })
    };
    let directory = "https://plc.zz/did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
    let theirs = [directory, "https://plc.zz/did%3Aplc%3Aaaaaaaaaaaaaaaaaaaaaaaaa/log/last", "https://plc.zz/.well-known/client.json", "https://relay.zz/xrpc/com.atproto.sync.listRepos?limit=1", "https://two.relay.zz/x"];
    let asks = |world: &World, id: &str, ip: &str| {
        let why = format!("Unable to obtain client metadata for \"{id}\". It has to be answered with 200, application/json, and a client_id that is this URL");
        push_from(world, &body(id), ip).is_refused(400, "invalid_client_metadata", &why);
        std::mem::take(&mut world.net.lock().unwrap().asked)
    };
    for is_on in [false, true] {
        let world = world("https://plc.zz", is_on);
        for id in theirs {
            let questions = if is_on { vec![] } else { vec![format!("GET {id}")] };
            assert_eq!(asks(&world, id, "192.0.2.1"), questions, "{is_on}");
        }
        // Whose names only look alike is somebody else.
        for id in ["https://a.plc.zz/x", "https://plc.zz.example.zz/x", "https://elay.zz/x"] {
            assert_eq!(asks(&world, id, "192.0.2.2"), [format!("GET {id}")], "{is_on}");
        }
    }
    // The name counts and nothing else of the setting: behind another port there is the same machine.
    let spared = [("https://PLC.zz:443", true), ("https://plc.zz/below", true), ("https://plc.zz:8443", true), ("http://plc.zz", true), ("https://plc.zz.example.zz", false), ("https://a.plc.zz", false)];
    for (url, is_theirs) in spared {
        assert_eq!(asks(&world(url, true), directory, "192.0.2.1").is_empty(), is_theirs, "{url}");
    }
    // It counts all the same.
    let on = world("https://plc.zz", true);
    let last = (0..21).map(|number| push_from(&on, &body(&format!("https://plc.zz/{number}")), "192.0.2.3").status).collect::<Vec<_>>();
    assert_eq!((last[19], last[20], asked(&on)), (400, 429, vec![]));
}

/// Also where clients have no limits: these protect others.
#[test]
fn fetch_limits() {
    for has_limits in [true, false] {
        let world = World::with(|config| (config.has_oauth, config.has_rate_limits) = (true, has_limits));
        let app = |host: &str, number: usize| format!("https://{host}/{number}.json");
        publish(&world, APP);
        assert_eq!(push_from(&world, &body(APP), "198.51.100.1").status, 201);

        // One address: 20 in five minutes
        for number in 0..25 {
            let answer = push_from(&world, &body(&app("one.zz", number)), "192.0.2.7");
            assert_eq!(answer.status, if number < 20 { 400 } else { 429 }, "{number}");
            if number >= 20 {
                assert_eq!((answer.at("error"), answer.at("error_description")), ("invalid_request".into(), "Rate Limit Exceeded".into()));
            }
        }
        assert_eq!(asked(&world).len(), 21);
        // It may still use what we have, and others may ask for more.
        assert_eq!(push_from(&world, &body(APP), "192.0.2.7").status, 201);
        assert_eq!(push_from(&world, &body(&app("one.zz", 30)), "192.0.2.8").status, 400);

        // One host: 100, whoever asks
        let mut count = 0;
        for number in 0..150 {
            let answer = push_from(&world, &body(&app("app.zz", number)), &format!("192.0.2.{}", 20 + number / 10));
            count += (answer.status == 400) as u32;
        }
        assert_eq!(count, 99);
        // The app that we know there isn't locked out by that.
        assert_eq!(push_from(&world, &body(APP), "203.0.113.1").status, 201);
    }
}

/// All that strangers have us ask for apps has one ceiling, from however many addresses and at however many hosts. It holds for each app that nobody here uses, also if we know it, and for no other one.
#[test]
fn a_ceiling_for_all_strangers() {
    for has_limits in [true, false] {
        let world = World::with(|config| (config.has_oauth, config.has_rate_limits) = (true, has_limits));
        let nonce = nonce(&world);
        let ask = |id: &str, network: usize| push_with(&world, &body(id), &format!("2001:db8:0:{network:x}::1"), &nonce).status;
        let (known, used) = ("https://known.zz/client.json", "https://used.zz/client.json");
        // After ten minutes each of these is asked for again.
        world.net.lock().unwrap().age = 11 * 60_000;
        for app in [known, used] {
            publish(&world, app);
            assert_eq!(ask(app, 100), 201);
        }
        for number in 0..598 {
            assert_eq!(ask(&format!("https://a{number}.zz/x.json"), number / 20), 400, "{number}");
        }
        assert_eq!(asked(&world).len(), 600);
        for app in ["https://new.zz/x.json", known, used] {
            assert_eq!(ask(app, 101), 429, "{app}");
        }
        // The first of them is in the log already.
        let line = world.server.refusals.line(std::time::Instant::now(), true).unwrap();
        assert!(line.contains("2 (429, as too much was asked of other servers for apps)"), "{line}");
        assert_eq!(asked(&world).len(), 600);
        // What nobody has to be asked for goes on.
        super::tokens::request_uri(&world, LOCAL, "atproto", &super::tokens::new_verifier());

        // Somebody here has let this one in.
        let key = format!("o/a/{}", encoding::hex_encode(&hash::sha256(used.as_bytes())[..16])).into_bytes();
        crate::accounts::steps::put(&world, 0, vec![(key, Some(server::InUse { until: now_ms() + 60_000 }.write()))]);
        for _ in 0..3 {
            assert_eq!(ask(used, 102), 201);
        }
        assert_eq!((asked(&world).len(), ask(known, 102)), (603, 429));
    }
}

/// The reference asks nobody there either: Google shows under these names what anybody has put there.
#[test]
fn an_app_at_a_host_that_anybody_may_fill() {
    let world = world();
    for (id, is_asked) in [
        ("https://googleusercontent.com/x.json", false),
        ("https://a.b.googleusercontent.com/x.json", false),
        ("https://agoogleusercontent.com/x.json", true),
        ("https://googleusercontent.com.zz/x.json", true),
    ] {
        publish(&world, id);
        assert_eq!((push(&world, &body(id)).status, asked(&world).contains(&format!("GET {id}"))), (if is_asked { 201 } else { 400 }, is_asked), "{id}");
    }
}

/// Fifteen addresses push the metadata of an app that somebody uses out of our memory, and then ask for a hundred others at its host. The
/// next person gets through all the same, whether those of the first kind had right requests or not.
#[test]
fn a_flood_locks_nobody_out() {
    for is_right in [false, true] {
        let world = World::with(|config| (config.has_oauth, config.has_rate_limits) = (true, true));
        publish(&world, APP);
        assert_eq!(push_from(&world, &body(APP), "198.51.100.1").status, 201);
        for number in 0..200 {
            let id = format!("https://a{number}.zz/x.json");
            let places: Vec<String> = (0..100).map(|nth| format!("\"https://app.zz/{nth}/{}\"", "x".repeat(600))).collect();
            let papers = papers(&id).replace("\"https://app.zz/cb\"", &places.join(","));
            world.net.lock().unwrap().pages.insert(id.clone(), Ok((200, papers)));
            let place = if is_right { format!("https://app.zz/7/{}", "x".repeat(600)) } else { "https://app.zz/cb".to_string() };
            let sent = form(&[("client_id", &id), ("redirect_uri", &place)]) + "&" + &form(&ASKS);
            let answer = push_from(&world, &sent, &format!("2001:db8:0:{:x}::1", number / 20));
            assert_eq!(answer.status, if is_right { 201 } else { 400 }, "{}", answer.text());
        }
        for number in 0..100 {
            push_from(&world, &body(&format!("https://app.zz/{number}.json")), &format!("2001:db8:1:{:x}::1", number / 20));
        }
        let before = asked(&world).len();
        assert_eq!(push_from(&world, &body("https://app.zz/new.json"), "203.0.113.1").status, 429);
        assert_eq!(push_from(&world, &body(APP), "203.0.113.1").status, 201);
        // Among apps that had no right request it wasn't even the one to go.
        assert_eq!(asked(&world).len(), before + is_right as usize);
    }
}

/// As the reference: 50 in five minutes for one address and app.
#[test]
fn how_often_an_app_may_ask() {
    let world = World::with(|config| (config.has_oauth, config.has_rate_limits) = (true, true));
    publish(&world, APP);
    // `push` sends two requests each time, and the one without a nonce doesn't count here.
    for number in 0..52 {
        let answer = push(&world, &body(APP));
        assert_eq!(answer.status, if number < 50 { 201 } else { 429 }, "{number}");
    }
    assert_eq!(push_from(&world, &body(APP), "192.0.2.2").status, 201);
    let local = form(&[("redirect_uri", "http://[::1]/")]) + "&" + &body(LOCAL);
    assert_eq!(push(&world, &local).status, 201);
}

#[test]
fn bodies() {
    let world = world();
    let nonce = nonce(&world);
    let sent = |kind: Option<&str>, body: &str| {
        let mut ask = ask(body).header("DPoP", &proof(&Client::new(0), URL, Some(&nonce)));
        ask.headers.retain(|header| header.0 != "Content-Type");
        if let Some(kind) = kind {
            ask = ask.header("Content-Type", kind);
        }
        send(&world, &ask)
    };
    let form_type = "application/x-www-form-urlencoded";
    let good = form(&[("redirect_uri", "http://[::1]/")]) + "&" + &body(LOCAL);
    let json = r#"{"client_id":"http://localhost","redirect_uri":"http://[::1]/","response_type":"code","code_challenge":"c","code_challenge_method":"S256","scope":"atproto"}"#;
    for (kind, body) in [
        (form_type, good.as_str()),
        ("application/x-www-form-urlencoded; charset=UTF-8", &good),
        ("APPLICATION/X-WWW-FORM-URLENCODED;charset=\"utf-8\"", &good),
        ("application/json", json),
        ("application/json; charset=utf-8", json),
    ] {
        let answer = sent(Some(kind), body);
        assert_eq!(answer.status, 201, "{kind}: {}", answer.text());
    }
    let unsupported = "The body has to be application/x-www-form-urlencoded or application/json";
    let twice = format!("{good}&scope=atproto");
    let twice_in_json = json.replace("{", r#"{"client_id":"https://app.zz/client.json","#);
    let nested = json.replace("{", r#"{"x:\":\\":[{"client_id":1,"client_id":2}],"#);
    assert_eq!(sent(Some("application/json"), &nested).status, 201);
    // 4,096 values, and one more.
    let most = good.clone() + &"&".repeat(4095 - good.matches('&').count());
    assert_eq!(sent(Some(form_type), &most).status, 201);
    let too_many = most + "&";
    let many_in_json = json.replace("{", &format!(r#"{{"x":[0{}],"#, ",0".repeat(4096)));
    for (kind, body, status, name, why) in [
        (None, good.as_str(), 415, "invalid_request", unsupported),
        (Some("text/plain"), &good, 415, "invalid_request", unsupported),
        (Some("multipart/form-data; boundary=x"), &good, 415, "invalid_request", unsupported),
        (Some("application/x-www-form-urlencoded; charset=iso-8859-1"), &good, 415, "invalid_request", "Unsupported charset"),
        (Some(form_type), &twice, 400, "invalid_request", "A parameter is there more than once"),
        (Some(form_type), &too_many, 400, "invalid_request", "There are too many parameters"),
        (Some("application/json"), &many_in_json, 400, "invalid_request", "Invalid JSON"),
        (Some(form_type), "client_id=%ff", 400, "invalid_request", "Invalid URL-encoded data"),
        (Some(form_type), "", 400, "invalid_client", "Client credentials missing: client_id is required"),
        (Some("application/json"), &twice_in_json, 400, "invalid_request", "A parameter is there more than once"),
        (Some("application/json"), "{", 400, "invalid_request", "Invalid JSON"),
        (Some("application/json"), "[]", 400, "invalid_request", "Invalid JSON"),
        (Some("application/json"), &good, 400, "invalid_request", "Invalid JSON"),
        (Some("application/json"), r#"{"client_id":7}"#, 400, "invalid_client", "Client credentials missing: client_id is required"),
        (Some("application/json"), r#"{"client_id":"x","response_type":["code"]}"#, 400, "invalid_request", "Invalid authorization request: response_type isn't a text"),
    ] {
        sent(kind, body).is_refused(status, name, why);
    }
}

#[test]
fn requests_that_we_refuse() {
    let world = world();
    publish(&world, APP);
    let with = |name: &str, value: &str| push(&world, &(body(APP) + "&" + &form(&[(name, value)])));
    with("redirect_uri", "https://evil.zz/cb").is_refused(400, "invalid_request", "Invalid redirect_uri https://evil.zz/cb");
    with("dpop_jkt", &Client::new(1).thumbprint).is_refused(400, "invalid_request", "The \"dpop_jkt\" isn't of the key that made the DPoP proof");
    assert_eq!(with("dpop_jkt", &Client::new(0).thumbprint).status, 201);
    with("login_hint", &"x".repeat(5000)).is_refused(400, "invalid_request", &format!("Invalid login_hint \"{}\"", "x".repeat(5000)));
    with("whatever", &"x".repeat(5000)).ok_as(201);
    let long = body(APP).replace("s%20t%26u", &"x".repeat(5000));
    push(&world, &long).is_refused(400, "invalid_request", "The request is too long");
}

/// Whether each has a scope of its own or not. Those that we don't know count for nothing, as nobody is asked for them.
#[test]
fn how_much_an_app_may_ask_for() {
    let world = world();
    let count = Cell::new(0);
    let ask = |scope: &str| {
        count.set(count.get() + 1);
        let id = format!("https://app.zz/{}.json", count.get());
        world.net.lock().unwrap().pages.insert(id.clone(), Ok((200, papers(&id).replace("atproto transition:generic", scope))));
        push(&world, &body(&id).replace("scope=atproto", &form(&[("scope", scope)])))
    };
    let single = |count: usize| (0..count).map(|number| format!(" repo:a.zz.n{number}")).collect::<String>();
    let joined = |name: &str, key: &str, count: usize| format!(" {name}?{}", (0..count).map(|number| format!("{key}=a.zz.n{number}")).collect::<Vec<_>>().join("&"));
    let types = |count: usize| format!(" blob?{}", (0..count).map(|number| format!("accept=a/{number}")).collect::<Vec<_>>().join("&"));
    for (most, more) in [
        (single(99), single(100)),
        (joined("repo", "collection", 99), joined("repo", "collection", 100)),
        (joined("rpc", "lxm", 99) + "&aud=*", joined("rpc", "lxm", 100) + "&aud=*"),
        (types(99), types(100)),
        (single(50) + &joined("repo", "collection", 48) + " identity:*", single(50) + &joined("repo", "collection", 49) + " identity:*"),
        (single(99) + " what:ever nothing:else", single(99) + " what:ever account:email"),
    ] {
        ask(&format!("atproto{most}")).ok_as(201);
        ask(&format!("atproto{more}")).is_refused(400, "invalid_scope", "An app may name 100 collections, types and methods at most");
    }
    let long = |length: usize| format!("atproto {}", "x".repeat(length - 8));
    ask(&long(8192)).ok_as(201);
    ask(&long(8193)).is_refused(400, "invalid_request", "Invalid authorization request: scope isn't a list of scopes with one space between them, or it is too long");
}

impl Reply {
    #[track_caller]
    pub fn ok_as(&self, status: u16) {
        assert_eq!(self.status, status, "{}", self.text());
    }
}

/// Through the whole program, from the socket's side.
#[test]
fn the_endpoint_from_outside() {
    let site = Site::of(world());
    let kind = ("Content-Type", "application/x-www-form-urlencoded");
    let body = form(&[("redirect_uri", "http://[::1]/")]) + "&" + &body(LOCAL);
    let post = |proof: &str| site.answer(&Sent::post(PAR, body.as_bytes()).header(kind.0, kind.1).header("DPoP", proof).header("Accept-Encoding", "gzip"));
    let first = post(&proof(&Client::new(0), URL, None));
    first.is_refused(400, "use_dpop_nonce", "Authorization server requires nonce in DPoP proof");
    let answer = post(&proof(&Client::new(0), URL, first.headers.get("dpop-nonce")));
    assert_eq!(answer.status, 201, "{}", answer.text());
    assert!(answer.at("request_uri").starts_with("urn:ietf:params:oauth:request_uri:req-"));
    for name in ["etag", "content-encoding"] {
        assert_eq!(answer.headers.get(name), None);
    }
    assert_eq!(answer.headers.get("access-control-allow-origin"), Some("*"));

    for verb in [Method::Get, Method::Head, Method::Put, Method::Delete] {
        let answer = site.answer(&Sent::new(verb, PAR));
        answer.is_refused(405, "invalid_request", "Method Not Allowed");
        assert_eq!((answer.headers.get("allow"), answer.headers.get("content-type")), (Some("OPTIONS, POST"), Some("application/json")));
    }
    let preflight = site.answer(&Sent::new(Method::Options, PAR).header("Access-Control-Request-Headers", "dpop,content-type"));
    assert_eq!((preflight.status, preflight.headers.get("access-control-allow-headers")), (204, Some("dpop,content-type")));
    let long = "a=".to_string() + &"x".repeat(64 * 1024);
    site.answer(&Sent::post(PAR, long.as_bytes()).header(kind.0, kind.1)).is_refused(413, "invalid_request", "request entity too large");
    for path in ["/oauth/par/", "/oauth", "/oauth/authorize/", "/oauth/token/", "/oauth/revoke/"] {
        site.answer(&Sent::post(path, b"")).is(404, "NotFound", "Not Found");
    }
}

/// Off unless somebody sets it: nothing of all this is there.
#[test]
fn without_the_setting() {
    let site = Site::of(World::new());
    for verb in [Method::Get, Method::Post] {
        site.answer(&Sent::new(verb, PAR)).is(404, "NotFound", "Not Found");
    }
}

/// The base64url of a request must not be taken for what is in it.
#[test]
fn a_request_uri_that_we_did_not_make() {
    let world = world();
    publish(&world, APP);
    let answer = push(&world, &body(APP));
    let mut bytes = base64url_decode(answer.at("request_uri").strip_prefix("urn:ietf:params:oauth:request_uri:req-").unwrap()).unwrap();
    let request = opened(&answer, APP);
    let at = bytes.windows(7).position(|part| part == b"atproto").unwrap();
    bytes[at] = b'b';
    let key = HmacKey::new(&hmac_sha256(b"a secret of the tests", b"oauth request"));
    let changed = format!("urn:ietf:params:oauth:request_uri:req-{}", base64url_encode(&bytes));
    assert_eq!(Request::open(&changed, APP, &key, LIVES, request.made()), None);
    // Session tokens are by the secret itself, so a MAC of theirs is none of these.
    assert_eq!(Request::open(&answer.at("request_uri"), APP, &HmacKey::new(b"a secret of the tests"), LIVES, request.made()), None);
}
