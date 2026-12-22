//! What holds for every request, whatever its method. These go through the driver, as they come from http: `admit` first.

use crate::accounts::proxy::packed;
use crate::points::{self, Meter};
use crate::records::HELD;
use crate::world::{Ask, Reply, World, client, reply};
use http::{Admit, Answered, Body, Handler, Head, Headers, Method, Request, RequestBody, Response};
use server::{OAUTH, OPERATOR, Pds, Step};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};
use store::Reads;

pub struct Site {
    pub world: World,
    pub pds: Pds,
}

/// A request as a client writes it. The target has no escapes.
#[derive(Clone)]
pub struct Sent<'a> {
    pub verb: Method,
    pub target: &'a str,
    pub headers: Vec<(&'a str, &'a str)>,
    pub body: &'a [u8],
    upgrades: bool,
    /// Whom http names. `None`: the proxy says nothing, though it should.
    client: Option<&'a str>,
}

impl<'a> Sent<'a> {
    pub fn new(verb: Method, target: &'a str) -> Sent<'a> {
        Sent { verb, target, headers: Vec::new(), body: b"", upgrades: false, client: Some("127.0.0.1") }
    }

    pub fn get(target: &'a str) -> Sent<'a> {
        Sent::new(Method::Get, target)
    }

    pub fn post(target: &'a str, body: &'a [u8]) -> Sent<'a> {
        Sent { body, ..Sent::new(Method::Post, target) }
    }

    pub fn header(mut self, name: &'a str, value: &'a str) -> Sent<'a> {
        self.headers.push((name, value));
        self
    }

    pub fn from(mut self, client: Option<&'a str>) -> Sent<'a> {
        self.client = client;
        self
    }
}

impl Site {
    fn new() -> Site {
        Site::of(World::new())
    }

    pub fn of(world: World) -> Site {
        let pds = Pds::new(world.server.clone());
        Site { world, pds }
    }

    /// What http gets to send, whole, or `None` if the connection becomes a WebSocket.
    fn send(&self, sent: &Sent) -> Option<Reply> {
        match self.send_raw(sent) {
            Answered::Response(response) => Some(reply(response)),
            Answered::Upgrade(_) => None,
        }
    }

    fn send_raw(&self, sent: &Sent) -> Answered {
        self.begin(sent).recv_timeout(Duration::from_secs(20)).unwrap_or_else(|_| panic!("no answer"))
    }

    pub fn head(&self, sent: &Sent) -> Head {
        let mut headers = Headers::new();
        for (name, value) in &sent.headers {
            assert!(headers.add(name, value));
        }
        if !sent.body.is_empty() {
            headers.add("Content-Length", &sent.body.len().to_string());
        }
        let (path, query) = sent.target.split_once('?').unwrap_or((sent.target, ""));
        let pairs = query.split('&').filter(|pair| !pair.is_empty());
        Head {
            method: sent.verb,
            target: sent.target.into(),
            path: path.into(),
            query: pairs.map(|pair| pair.split_once('=').unwrap_or((pair, ""))).map(|(k, v)| (k.into(), v.into())).collect(),
            headers,
            peer: "127.0.0.1:1234".parse().unwrap(),
            client: sent.client.map(client),
            upgrades: sent.upgrades,
            note: OnceLock::new(),
        }
    }

    /// Where the answer comes in.
    pub fn begin(&self, sent: &Sent) -> Receiver<Answered> {
        let head = self.head(sent);
        let (sender, answer) = http::Reply::standin();
        match self.pds.admit(&head) {
            Admit::Answer(response) | Admit::Refuse { response, .. } => sender.answer(response),
            Admit::Body { max } => {
                assert!(sent.body.len() <= max);
                self.pds.handle(Request { head, body: RequestBody::Bytes(sent.body.to_vec()) }, sender);
            }
            // It isn't read then. The stand-in has no such body to give, and the answer to one that is too long is the same.
            Admit::Stream | Admit::Either { .. } => sender.answer(self.pds.too_large(&head)),
        }
        answer
    }

    /// The answer to a request that doesn't become a WebSocket.
    #[track_caller]
    pub fn answer(&self, sent: &Sent) -> Reply {
        self.send(sent).expect("a WebSocket")
    }
}

#[test]
fn what_is_wrong_with_a_parameter_is_said_once() {
    let site = Site::new();
    for (query, problem) in [
        ("", "Missing required key \"repo\""),
        ("?repo=", "Missing required key \"repo\""),
        ("?repo=a.test&repo=b.test", "Expected string value type (got [\"a.test\", \"b.test\"])"),
    ] {
        let answer = site.answer(&Sent::get(&format!("/xrpc/com.atproto.repo.describeRepo{query}")));
        answer.is(400, "InvalidRequest", &format!("Invalid com.atproto.repo.describeRepo params: {problem}"));
    }
}

#[test]
fn how_long_a_body_may_be() {
    let site = Site::new();
    for (nsid, most) in [
        ("com.atproto.server.createSession", 150 * 1024),
        ("app.bsky.actor.putPreferences", 300 * 1024),
        ("com.atproto.repo.createRecord", 1_000_000),
        ("com.atproto.repo.uploadBlob", site.world.server.config.blob_limit),
        ("com.atproto.server.refreshSession", 0),
    ] {
        let admit = |length: usize| {
            let (target, length) = (format!("/xrpc/{nsid}"), length.to_string());
            site.pds.admit(&site.head(&Sent::post(&target, b"").header("Content-Length", &length)))
        };
        assert!(matches!(admit(most), Admit::Body { max } if max == most), "{nsid}");
        assert!(matches!(admit(most + 1), Admit::Stream), "{nsid}");
    }
}

/// So many bytes that don't get shorter, and that a text in JSON may have.
fn noise(length: usize) -> Vec<u8> {
    let mut state = 1u64;
    let mut next = || {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz-_"[(state >> 58) as usize]
    };
    (0..length).map(|_| next()).collect()
}

/// The same in zlib's format, with stored blocks.
fn deflated(bytes: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let count = bytes.chunks(65_535).count();
    for (number, part) in bytes.chunks(65_535).enumerate() {
        let length = part.len() as u16;
        out.push((number + 1 == count) as u8);
        out.extend_from_slice(&length.to_le_bytes());
        out.extend_from_slice(&(!length).to_le_bytes());
        out.extend_from_slice(part);
    }
    let sum = bytes.iter().fold((1u32, 0u32), |(a, b), byte| {
        let a = (a + *byte as u32) % 65521;
        (a, (b + a) % 65521)
    });
    out.extend_from_slice(&(sum.1 << 16 | sum.0).to_be_bytes());
    out
}

#[test]
fn a_body_may_come_packed() {
    let site = Site::new();
    let alice = site.world.account("alice");
    let session = format!("Bearer {}", alice.at("accessJwt"));
    let post = |text: &str| {
        format!(r#"{{"repo":"{}","collection":"app.bsky.feed.post","record":{{"$type":"app.bsky.feed.post","text":"{text}","createdAt":"2026-01-01T00:00:00Z"}}}}"#, alice.at("did"))
    };
    let send = |nsid: &str, kind: &str, coding: &[&str], body: &[u8]| {
        let target = format!("/xrpc/{nsid}");
        let mut sent = Sent::post(&target, body).header("Authorization", &session).header("Content-Type", kind);
        for coding in coding {
            sent = sent.header("Content-Encoding", coding);
        }
        site.answer(&sent)
    };
    let create = |coding: &[&str], body: &[u8]| send("com.atproto.repo.createRecord", "application/json", coding, body);
    let upload = |coding: &[&str], body: &[u8]| send("com.atproto.repo.uploadBlob", "image/png", coding, body);

    let plain = create(&[], post("a").as_bytes()).ok().at("cid");
    for (coding, body) in [("gzip", packed(post("a").as_bytes())), (" GZip ", packed(post("a").as_bytes())), ("deflate", deflated(post("a").as_bytes()))] {
        let created = create(&[coding], &body).ok();
        assert_eq!(created.at("cid"), plain, "{coding}");
        let key = created.at("uri").rsplit_once('/').unwrap().1.to_string();
        let query = format!("repo={}&collection=app.bsky.feed.post&rkey={key}", alice.at("did"));
        assert_eq!(site.world.ask(&Ask::get("com.atproto.repo.getRecord", &query)).ok().at("value/text"), "a");
    }
    // JSON is packed once, and not in every way that bytes may be.
    for coding in [&["x-gzip"][..], &["gzip, identity"], &["identity", "gzip"], &["br"], &["gzip;q=1"]] {
        let answer = create(coding, &packed(post("a").as_bytes()));
        answer.is(415, "UnsupportedMediaTypeError", &format!("unsupported content encoding \"{}\"", coding.join(", ")));
    }

    let bytes = noise(5000);
    let plain = upload(&[], &bytes).ok();
    assert_eq!(plain.at("blob/size"), "5000");
    let twice = packed(&deflated(&bytes));
    for (coding, body) in [
        (&["gzip"][..], packed(&bytes)),
        (&["X-Gzip"], packed(&bytes)),
        (&["deflate"], deflated(&bytes)),
        (&["identity , gzip,identity"], packed(&bytes)),
        (&["deflate, gzip"], twice.clone()),
        (&["deflate", "gzip"], twice.clone()),
        (&["identity, identity"], bytes.clone()),
        (&["gzip, gzip, gzip, gzip, gzip, gzip, gzip, gzip"], (0..8).fold(bytes.clone(), |bytes, _| packed(&bytes))),
    ] {
        assert_eq!(upload(coding, &body).ok().text(), plain.text(), "{coding:?}");
    }
    for coding in ["br", "gzip,", "zstd", "gzip, br", &["gzip"; 9].join(",")] {
        upload(&[coding], &packed(&bytes)).is(415, "UnsupportedMediaType", "unsupported content-encoding");
    }

    // What isn't as its header says is the client's mistake.
    let body = packed(&bytes);
    let mut wrong_sum = body.clone();
    let end = wrong_sum.len();
    wrong_sum[end - 5] ^= 1;
    for (coding, body, problem) in [
        ("gzip", &bytes[..], "incorrect header check"),
        ("deflate", &bytes, "incorrect header check"),
        ("gzip", &body[..end - 1], "unexpected end of file"),
        ("gzip", &wrong_sum, "incorrect data check"),
        ("gzip, deflate", &twice, "incorrect header check"),
        ("gzip", b"", "unexpected end of file"),
    ] {
        // That is a body of no bytes, and not one that is missing.
        let none = if body.is_empty() { "chunked" } else { "" };
        let ask = |nsid: &str, kind: &str| {
            let target = format!("/xrpc/{nsid}");
            let sent = Sent::post(&target, body).header("Authorization", &session).header("Content-Type", kind).header("Content-Encoding", coding);
            site.answer(&if none.is_empty() { sent } else { sent.header("Transfer-Encoding", none) })
        };
        ask("com.atproto.repo.uploadBlob", "image/png").is(400, "Error", problem);
        if !coding.contains(',') {
            ask("com.atproto.repo.createRecord", "application/json").is(400, "Error", problem);
        }
    }

    // The event loop leaves it to somebody else.
    let mut job = Ask::post("com.atproto.repo.createRecord", "").header("Content-Encoding", "gzip").bearer(&alice.at("accessJwt"));
    job.body = Some(packed(post("a").as_bytes()));
    assert!(matches!(job.job().run(&site.world.server, Reads::Cached), Step::Cold));
    let mut job = Ask::upload("com.atproto.repo.uploadBlob", "image/png", &packed(&bytes)).header("Content-Encoding", "gzip").bearer(&alice.at("accessJwt")).job();
    assert!(matches!(job.run(&site.world.server, Reads::Cached), Step::Cold));
}

/// Each value takes much more memory than its text, and a request may have to wait with all of them. So a method with a few fields takes few.
#[test]
fn how_many_values_a_body_may_have() {
    let world = World::new();
    let alice = world.account("alice").at("accessJwt");
    let said = |nsid: &str, count: usize| {
        // The member counts too.
        let body = format!(r#"{{"zz":[{}]}}"#, vec!["0"; count - 1].join(","));
        let ask = Ask::post(nsid, &body);
        let ask = match nsid {
            "com.atproto.server.createInviteCodes" => ask.admin(),
            "com.atproto.server.createAccount" => ask,
            _ => ask.bearer(&alice),
        };
        world.ask(&ask).text()
    };
    for (nsid, most) in [
        ("com.atproto.server.createSession", 4096),
        ("com.atproto.server.createAccount", 4096),
        ("com.atproto.server.requestPasswordReset", 4096),
        ("com.atproto.server.updateEmail", 4096),
        ("com.atproto.identity.updateHandle", 4096),
        ("com.atproto.repo.deleteRecord", 4096),
        ("com.atproto.server.createInviteCodes", 1 << 14),
        ("com.atproto.repo.createRecord", 1 << 18),
        ("com.atproto.repo.applyWrites", 1 << 18),
    ] {
        let too_many = r#"{"error":"SyntaxError","message":"Input has too many values"}"#;
        assert_eq!(said(nsid, most + 1), too_many, "{nsid}");
        assert!(said(nsid, most).contains("InvalidRequest"), "{nsid}");
    }
}

/// A thread that may take its time parses a long body, whatever it is for. So nobody who sends one keeps an event loop from its other clients. What it says
/// is done in the same run then, and parsed once.
#[test]
fn a_loop_parses_only_short_bodies() {
    const MOST: usize = 16 << 10;
    let world = World::with(|config| config.has_oauth = true);
    let alice = world.account("alice");
    let (did, token) = (alice.at("did"), alice.at("accessJwt"));
    let record = format!(r#"{{"repo":"{did}","collection":"com.example.a","record":{{"$type":"com.example.a"}}}}"#);
    let writes = format!(r#"{{"repo":"{did}","writes":[]}}"#);
    for (nsid, body) in [
        ("com.atproto.repo.createRecord", record.as_str()),
        ("com.atproto.repo.applyWrites", &writes),
        ("app.bsky.actor.putPreferences", r#"{"preferences":[]}"#),
        ("com.atproto.server.createSession", r#"{"identifier":"alice.pds.test","password":"alice-pass"}"#),
        ("com.atproto.identity.updateHandle", r#"{"handle":"alicia.pds.test"}"#),
        ("/oauth/par", "{}"),
        ("/oauth/token", "{}"),
        // Broken ones too: nobody looks into it before.
        ("com.atproto.repo.createRecord", "{"),
    ] {
        for (length, is_long) in [(MOST, false), (MOST + 1, true)] {
            let body = format!("{body}{}", " ".repeat(length - body.len()));
            let ask = Ask::post(nsid, &body);
            let mut job = match OAUTH.iter().find(|route| route.nsid == nsid) {
                Some(route) => ask.job_of(route),
                None if nsid.ends_with("createSession") => ask.job(),
                None => ask.bearer(&token).job(),
            };
            let step = job.run(&world.server, Reads::Cached);
            assert_eq!(matches!(step, Step::Cold), is_long, "{nsid}, {length}");
            if nsid.ends_with("createRecord") && body.starts_with("{\"") && is_long {
                assert!(matches!(job.run(&world.server, Reads::Wait), Step::Commit(..)));
            }
        }
    }
    // Whoever may not send it hears that at once.
    let long = format!("{record}{}", " ".repeat(MOST));
    assert!(matches!(Ask::post("com.atproto.repo.createRecord", &long).job().run(&world.server, Reads::Cached), Step::Answer(_)));
}

/// Of the threads that write for one account only one can win at a time, and with a few long records at once each has to lose now and then.
#[test]
fn a_long_record_tries_more_often() {
    let world = World::new();
    let alice = world.account("alice");
    let write = |length: usize| {
        let body = format!(r#"{{"repo":"{}","collection":"com.example.a","record":{{"$type":"com.example.a"}}}}"#, alice.at("did"));
        Ask::post("com.atproto.repo.createRecord", &format!("{body}{}", " ".repeat(length - body.len()))).bearer(&alice.at("accessJwt"))
    };
    for (length, most) in [(1_000, 8), (17_000, 40)] {
        world.server.store.standin_conflicts(most);
        world.ask(&write(length)).ok();
        world.server.store.standin_conflicts(most + 1);
        world.ask(&write(length)).is(503, "NotEnoughResources", "Not Enough Resources");
        world.server.store.standin_conflicts(0);
    }
}

/// Whoever keeps us busy with a body that is refused pays for that as for a large record. An honest client pays no more than if its record had been right, and
/// nothing up to 20 KB.
#[test]
fn a_refused_body_costs_by_its_length() {
    const CREATE: &str = "com.atproto.repo.createRecord";
    let meter = Meter::new();
    let world = &meter.home.world;
    let ask = |nsid: &str, body: &[u8]| Ask::upload(nsid, "application/json", body).bearer(&meter.home.token);
    let nothing = format!(r#"{{"repo":"{}","collection":"com.example.none","rkey":"a"}}"#, meter.home.did);
    // The delete costs one itself.
    let have = || points::left(&world.ask(&ask("com.atproto.repo.deleteRecord", nothing.as_bytes())).ok()) + 1;
    let deep = "[".repeat(300) + &"]".repeat(300);
    let mut before = have() - 1;
    for (nsid, body) in [
        (CREATE, "{"),
        (CREATE, "{}"),
        (CREATE, r#"{"repo":"did:plc:a","collection":"no","record":{}}"#),
        (CREATE, &format!(r#"{{"repo":"did:plc:a","collection":"com.example.a","record":{{"$type":"com.example.a","a":{deep}}}}}"#)),
        ("com.atproto.repo.putRecord", "{}"),
        ("com.atproto.repo.applyWrites", r#"{"repo":"did:plc:a","writes":1}"#),
        ("app.bsky.actor.putPreferences", "{}"),
        // This one may cost points, but not for what came. It may have no more than 150 KB, and few values.
        ("com.atproto.identity.updateHandle", "{}"),
        ("com.atproto.server.createAppPassword", "{}"),
    ] {
        for (length, points) in [(2000, 0), (20_000, 0), (20_001, 1), (100_000, 4), (300_000, 14), (1_000_000, 49)] {
            // http lets nothing longer in.
            let is_free = !nsid.contains(".repo.") && !nsid.ends_with("Preferences");
            if length > if is_free { 150_000 } else if nsid.contains(".repo.") { 1_000_000 } else { 300_000 } {
                continue;
            }
            let body = format!("{body}{}", " ".repeat(length - body.len()));
            let points = if is_free { 0 } else { points };
            for (text, coding) in [(body.as_bytes().to_vec(), "identity"), (packed(body.as_bytes()), "gzip")] {
                let answer = world.ask(&ask(nsid, &text).header("Content-Encoding", coding));
                assert_eq!(answer.status, 400, "{nsid}, {length}, {coding}: {}", answer.text());
                let now = have();
                assert_eq!(before - now, points, "{nsid}, {length}, {coding}");
                before = now - 1;
            }
        }
    }
    // Without points nothing is parsed any more, neither on the loop nor after it.
    let long = format!("{{{}", " ".repeat(999_999));
    while points::left(&world.ask(&ask(CREATE, long.as_bytes()))) > 0 {}
    for body in [&b"{"[..], long.as_bytes(), &packed(long.as_bytes())] {
        for nsid in [CREATE, "com.atproto.repo.applyWrites", "app.bsky.actor.putPreferences"] {
            let mut job = ask(nsid, body).header("Content-Encoding", if body[0] == b'{' { "identity" } else { "gzip" }).job();
            let Step::Answer(answer) = job.run(&world.server, Reads::Cached) else { panic!("{nsid}, {} bytes", body.len()) };
            let answer = reply(answer);
            answer.is(429, "RateLimitExceeded", "Rate Limit Exceeded");
            assert!(points::left(&answer) == 0 && answer.headers.get("retry-after").is_some());
        }
    }
    // The others still work.
    world.ask(&ask("com.atproto.server.createAppPassword", br#"{"name":"a"}"#)).ok();
    // Where there are no limits nothing is said of them.
    let free = World::with(|config| config.has_rate_limits = false);
    let token = free.account("alice").at("accessJwt");
    let answer = free.ask(&Ask::upload(CREATE, "application/json", long.as_bytes()).bearer(&token));
    assert!(answer.status == 400 && answer.headers.get("ratelimit-limit").is_none());
}

/// A thousand requests may wait for the disk. What a parsed body takes isn't counted anywhere, so none has one while it waits.
#[test]
fn a_request_that_waits_has_only_its_text() {
    let world = World::new();
    let alice = world.account("alice");
    let (did, token) = (alice.at("did"), alice.at("accessJwt"));
    let number = world.server.store.account(&did).unwrap();
    // 4,000 arrays in 8 KB, which are half a megabyte.
    let nests = vec!["[".repeat(100) + &"]".repeat(100); 40].join(",");
    let record = |rkey: &str| format!(r#"{{"repo":"{did}","collection":"com.example.a","rkey":"{rkey}","record":{{"$type":"com.example.a","x":[{nests}]}}}}"#);
    let sign_in = format!(r#"{{"identifier":"alice.pds.test","password":"alice-pass","x":[{nests}]}}"#);
    let rename = format!(r#"{{"handle":"alice.example.com","x":[{nests}]}}"#);
    let create = "com.atproto.repo.createRecord";
    for (what, ask, is_cold) in [
        ("a hash", Ask::post("com.atproto.server.createSession", &sign_in), false),
        ("the disk", Ask::post(create, &record("a")).bearer(&token), true),
        ("another server", Ask::post("com.atproto.identity.updateHandle", &rename).bearer(&token), false),
        ("the sync", Ask::post(create, &record("b")).bearer(&token), false),
    ] {
        let mut job = ask.job();
        if is_cold {
            world.server.store.standin_cold(number);
        }
        let before = HELD.get();
        let step = job.run(&world.server, Reads::Cached);
        let held = HELD.get() - before;
        let is_right = match (&step, what) {
            (Step::Hash(_), "a hash") | (Step::Cold, "the disk") | (Step::Fetch(_), "another server") | (Step::Commit(..), "the sync") => true,
            _ => false,
        };
        assert!(is_right, "it doesn't wait for {what}");
        assert!(held < 100_000, "{held} for {what}");
        // It goes on as if nothing had happened.
        if is_cold {
            assert!(matches!(job.run(&world.server, Reads::Wait), Step::Commit(..)));
        }
    }
}

/// It is unpacked again in each run, so it goes to the disk's lane again whenever another server has answered.
#[test]
fn a_packed_body_lasts_to_the_end() {
    let world = World::new();
    let ask = |nsid: &str, body: &str| {
        let mut ask = Ask::post(nsid, body).header("Content-Encoding", "gzip");
        ask.body = Some(packed(body.as_bytes()));
        ask
    };
    let made = world.ask(&ask("com.atproto.server.createAccount", r#"{"handle":"alice.pds.test","email":"alice@example.com","password":"alice-pass"}"#)).ok();
    let session = world.ask(&ask("com.atproto.server.createSession", r#"{"identifier":"alice.pds.test","password":"alice-pass"}"#)).ok();
    assert_eq!(session.at("did"), made.at("did"));
    world.ask(&ask("com.atproto.identity.updateHandle", r#"{"handle":"alicia.pds.test"}"#).bearer(&session.at("accessJwt"))).ok();
    assert_eq!(world.ask(&Ask::get("com.atproto.identity.resolveHandle", "handle=alicia.pds.test")).ok().at("did"), made.at("did"));
}

#[test]
fn a_packed_body_counts_as_what_is_in_it() {
    let site = Site::new();
    let session = format!("Bearer {}", site.world.account("alice").at("accessJwt"));
    let most = site.world.server.config.blob_limit;
    let upload = |coding: &str, body: &[u8]| {
        let sent = Sent::post("/xrpc/com.atproto.repo.uploadBlob", body).header("Authorization", &session).header("Content-Type", "image/png");
        site.answer(&sent.header("Content-Encoding", coding))
    };
    assert_eq!(upload("gzip", &packed(&vec![7; most])).ok().at("blob/size"), most.to_string());
    let too_large = "request entity too large";
    upload("gzip", &packed(&vec![7; most + 1])).is(413, "PayloadTooLarge", too_large);
    // A thousand times as long as it looks, and shorter still within something else.
    let bomb = packed(&vec![0; 50 << 20]);
    assert!(bomb.len() <= most);
    upload("gzip", &bomb).is(413, "PayloadTooLarge", too_large);
    upload("gzip, gzip", &packed(&bomb)).is(413, "PayloadTooLarge", too_large);
    // The same for what is only there on the way: many blocks with nothing in them, and an x.
    let padded = |blocks: usize| [&b"\x78\x01"[..], &b"\0\0\0\xff\xff".repeat(blocks), b"\x01\x01\0\xfe\xffx\0\x79\0\x79"].concat();
    assert_eq!(upload("deflate, gzip", &packed(&padded(1000))).ok().at("blob/size"), "1");
    upload("deflate, gzip", &packed(&padded(most / 5))).is(413, "PayloadTooLarge", too_large);
    // As it comes, it may be no longer either. The reference says so too.
    let long = deflated(&noise(most));
    assert!(long.len() > most);
    upload("deflate", &long).is(413, "PayloadTooLarge", too_large);

    // JSON counts as what it is in the end, so it may be a little longer until then.
    let sign_in = |length: usize| {
        let start = br#"{"identifier":"nobody.test","password":""#;
        let body = [&start[..], &noise(length - start.len() - 2), b"\"}"].concat();
        assert_eq!(body.len(), length);
        body
    };
    let ask = |coding: &str, body: &[u8]| {
        site.answer(&Sent::post("/xrpc/com.atproto.server.createSession", body).header("Content-Type", "application/json").header("Content-Encoding", coding))
    };
    let long = deflated(&sign_in(150 * 1024));
    assert!(long.len() > 150 * 1024);
    ask("deflate", &long).is(401, "AuthenticationRequired", "Password too long. Consider resetting your password.");
    ask("deflate", &deflated(&sign_in(150 * 1024 + 1))).is(413, "PayloadTooLargeError", too_large);
    ask("gzip", &bomb).is(413, "PayloadTooLargeError", too_large);
}

#[test]
fn a_repositorys_file_is_read_for_whoever_may_have_a_session() {
    let site = Site::new();
    let token = site.world.account("alice").at("accessJwt");
    // The last letter of a signature is an A already in one of sixteen.
    let forged = format!("{}{}", &token[..token.len() - 1], if token.ends_with('A') { 'E' } else { 'A' });
    let admit = |authorization: &str, length: usize| {
        let length = length.to_string();
        let sent = Sent::post("/xrpc/com.atproto.repo.importRepo", b"").header("Content-Length", &length);
        let sent = if authorization.is_empty() { sent } else { sent.header("Authorization", authorization) };
        site.pds.admit(&site.head(&sent))
    };
    let most = 32 << 20;
    for scheme in ["Bearer", "bearer"] {
        assert!(matches!(admit(&format!("{scheme} {token}"), most), Admit::Body { max } if max == most));
    }
    assert!(matches!(admit(&format!("Bearer {token}"), most + 1), Admit::Stream));
    // Nobody reads megabytes only to say that the token is wrong.
    for authorization in ["", "Bearer", "Bearer x", "Basic YWRtaW46YWRtaW4tcGFzcw==", &format!("DPoP {token}"), &format!("Bearer {forged}")] {
        assert!(matches!(admit(authorization, 1000), Admit::Stream), "{authorization}");
    }
}

#[test]
fn verbs_that_a_method_does_not_take() {
    let site = Site::new();
    let query = "/xrpc/com.atproto.server.describeServer";
    let procedure = "/xrpc/com.atproto.server.createSession";
    let neither = "XRPC requests only supports GET and POST";
    for (verb, target, message) in [
        (Method::Post, query, "Incorrect HTTP method (POST) expected GET"),
        (Method::Get, procedure, "Incorrect HTTP method (GET) expected POST"),
        (Method::Head, procedure, "Incorrect HTTP method (HEAD) expected POST"),
        (Method::Put, query, neither),
        (Method::Delete, query, neither),
        (Method::Patch, query, neither),
        (Method::Other, query, neither),
        (Method::Put, procedure, neither),
        (Method::Delete, "/xrpc/zz.not.known", neither),
        (Method::Put, "/xrpc/..", "invalid xrpc path"),
        (Method::Get, "/xrpc/not_a_name", "invalid xrpc path"),
    ] {
        let answer = site.answer(&Sent::new(verb, target));
        answer.is(400, "InvalidRequest", message);
        assert_eq!(answer.headers.get("allow"), None, "{target}");
    }
    assert_eq!(site.answer(&Sent::new(Method::Head, query)).status, 200);
    // What isn't XRPC says what it takes.
    let answer = site.answer(&Sent::new(Method::Put, "/robots.txt"));
    answer.is(405, "MethodNotAllowed", "Method Not Allowed");
    assert_eq!(answer.headers.get("allow"), Some("OPTIONS, GET, HEAD"));
}

#[test]
fn names_that_we_do_not_have_are_for_whoever_signed_in() {
    let site = Site::new();
    let token = format!("Bearer {}", site.world.account("alice").at("accessJwt"));
    let firehose = "/xrpc/com.atproto.sync.subscribeRepos";
    let post = Sent::post("/xrpc/zz.not.known?x=y&x=z", b"not JSON").header("Content-Type", "x");
    for sent in [Sent::get(firehose), Sent::post(firehose, b""), Sent::get("/xrpc/com.atproto.sync.subscribeRepos?cursor=x"), post] {
        let answer = site.answer(&sent);
        answer.is(401, "AuthMissing", "Authentication Required");
        assert_eq!((answer.headers.get("cache-control"), answer.headers.get("vary")), (Some("private"), Some("Authorization, Accept-Encoding")));
        let answer = site.answer(&Sent { headers: vec![("Authorization", "Bearer x")], ..sent });
        answer.is(400, "InvalidToken", "Token could not be verified");
    }
    // Nobody was named who might have them.
    let answer = site.answer(&Sent::post("/xrpc/zz.not.known", b"not JSON").header("Authorization", &token));
    answer.is(400, "InvalidRequest", "No service configured for zz.not.known");
    // This one nobody else is asked for.
    let answer = site.answer(&Sent::get(firehose).header("Authorization", &token));
    answer.is(501, "MethodNotImplemented", "Method Not Implemented");
    // With a WebSocket, that one is for everybody.
    for target in [firehose, "/xrpc/com.atproto.sync.subscribeRepos?cursor=0"] {
        assert!(site.send(&Sent { upgrades: true, ..Sent::get(target) }).is_none());
    }
    let elsewhere = Sent { upgrades: true, ..Sent::get("/xrpc/com.atproto.sync.listRepos") };
    assert_eq!(site.answer(&elsewhere).ok().text(), site.answer(&Sent::get("/xrpc/com.atproto.sync.listRepos")).text());
}

#[test]
fn the_driver_counts_who_listens() {
    let site = Site::new();
    let sent = Sent { upgrades: true, ..Sent::get("/xrpc/com.atproto.sync.subscribeRepos") };
    let mut open = Vec::new();
    let refused = loop {
        match site.send_raw(&sent) {
            Answered::Upgrade(consumer) => open.push(consumer),
            Answered::Response(response) => break reply(response),
        }
        assert!(open.len() < 100);
    };
    assert_eq!(open.len(), 16);
    refused.is(503, "NotEnoughResources", "Not Enough Resources");
    // Somebody else isn't kept out by that, and one that leaves makes room.
    assert!(site.send(&sent.clone().from(Some("203.0.113.9"))).is_none());
    open.pop();
    assert!(site.send(&sent).is_none());
}

/// How many requests the client has left after this one.
#[track_caller]
fn left(site: &Site, sent: &Sent) -> u32 {
    let answer = site.answer(sent).ok();
    assert_eq!(answer.headers.get("ratelimit-policy"), Some("3000;w=300"));
    answer.headers.get("ratelimit-remaining").unwrap().parse().unwrap()
}

#[test]
fn the_client_is_whom_http_names() {
    let site = Site::of(World::with(|config| config.has_rate_limits = true));
    let ask = |client: &'static str| Sent::get("/xrpc/com.atproto.server.describeServer").from(Some(client));
    assert_eq!([left(&site, &ask("192.0.2.1")), left(&site, &ask("192.0.2.2")), left(&site, &ask("192.0.2.1"))], [2999, 2999, 2998]);
    // What a client writes itself says nothing about it, not even one on this machine.
    for name in ["X-Forwarded-For", "CF-Connecting-IP", "X-Real-IP", "Forwarded"] {
        let before = left(&site, &ask("127.0.0.1"));
        assert_eq!(left(&site, &ask("127.0.0.1").header(name, "192.0.2.3")), before - 1, "{name}");
    }
    assert_eq!(left(&site, &ask("192.0.2.3")), 2999);
}

#[test]
fn a_client_that_the_proxy_does_not_name() {
    let site = Site::of(World::with(|config| config.has_rate_limits = true));
    let token = format!("Bearer {}", site.world.account("alice").at("accessJwt"));
    let long = vec![b' '; 2_000_000];
    let firehose = Sent { upgrades: true, ..Sent::get("/xrpc/com.atproto.sync.subscribeRepos") };
    let refused = [
        Sent::get("/xrpc/com.atproto.server.describeServer"),
        Sent::get("/xrpc/com.atproto.server.getSession").header("Authorization", &token),
        Sent::post("/xrpc/com.atproto.server.createSession", b"{}").header("Content-Type", "application/json"),
        Sent::post("/xrpc/com.atproto.repo.uploadBlob", &long).header("Authorization", &token),
        Sent::new(Method::Options, "/xrpc/com.atproto.server.describeServer"),
        Sent::get("/xrpc/zz.not.known"),
        Sent::get("/xrpc/.."),
        Sent::get("/"),
        Sent::get("/.well-known/atproto-did"),
        firehose.clone(),
    ];
    for sent in &refused {
        // Its peer isn't it, and what it says of itself is worth nothing.
        let answer = site.answer(&sent.clone().header("X-Forwarded-For", "192.0.2.1").from(None));
        answer.is(400, "InvalidRequest", "The proxy in front of this server doesn't say who the client is");
        assert_eq!(answer.headers.get("access-control-allow-origin"), Some("*"));
        assert!(answer.headers.get("ratelimit-policy").is_none());
    }
    // Neither do those that http asks about later take it for somebody.
    for sent in [&refused[0], &firehose] {
        let head = site.head(&sent.clone().from(None));
        assert_eq!(site.pds.too_large(&head).status, 400);
        let (sender, answer) = http::Reply::standin();
        site.pds.handle(Request { head, body: RequestBody::Bytes(Vec::new()) }, sender);
        let Ok(Answered::Response(response)) = answer.try_recv() else { panic!("no answer") };
        assert_eq!(response.status, 400);
    }
    // The first one is logged at once.
    let line = site.world.server.refusals.line(Instant::now(), true).unwrap();
    assert_eq!(line, "requests refused since the last such line: 13 (400, as the proxy didn't say who the client is in the header that is set for that)");
    // Who asks whether we are alive is on this machine.
    for client in [None, Some("192.0.2.1")] {
        assert_eq!(site.answer(&Sent::get("/xrpc/_health").from(client)).status, 200);
    }
    assert!(site.world.server.refusals.line(Instant::now(), true).is_none());
}

/// Anybody may send any, and the proxy in front needn't check it.
#[test]
fn the_host_is_in_no_answer() {
    let site = Site::new();
    let did = site.world.account("alice").at("did");
    let repo = format!("/xrpc/com.atproto.sync.getRepo?did={did}");
    let describe = format!("/xrpc/com.atproto.repo.describeRepo?repo={did}");
    let asked = [
        Sent::get("/"),
        Sent::get("/robots.txt"),
        Sent::get("/nothing"),
        Sent::get("/xrpc/_health"),
        Sent::get("/xrpc/.."),
        Sent::get("/.well-known/atproto-did"),
        Sent::get("/xrpc/com.atproto.server.describeServer"),
        Sent::get("/xrpc/com.atproto.sync.listRepos"),
        Sent::get("/xrpc/zz.not.known"),
        Sent::get(&describe),
        Sent::get(&repo),
        Sent::post("/xrpc/com.atproto.server.createSession", b"{}").header("Content-Type", "application/json"),
        Sent::new(Method::Options, "/xrpc/com.atproto.server.describeServer"),
        Sent::new(Method::Put, "/robots.txt"),
    ];
    let whole = |sent: Sent, host: &str| {
        let answer = site.answer(&Sent { headers: [sent.headers.clone(), vec![("Host", host), ("X-Forwarded-Host", host)]].concat(), ..sent });
        let headers: Vec<_> = (0..answer.headers.len()).map(|at| (answer.headers.at(at).0.to_vec(), answer.headers.at(at).1.to_vec())).collect();
        (answer.status, headers, answer.body)
    };
    for sent in asked {
        let ours = whole(sent.clone(), "pds.test");
        for host in ["evil.example", "evil.example:443", "alice.pds.test.evil.example", "evil.example/.pds.test", ".pds.test", "127.0.0.1", ""] {
            assert!(whole(sent.clone(), host) == ours, "{} for {host:?}", sent.target);
        }
    }
    // All that it decides is whose handle is asked for, and only among ours.
    for host in ["alice.pds.test", "Alice.PDS.test", "ALICE.PDS.TEST:443"] {
        assert_eq!(whole(Sent::get("/.well-known/atproto-did"), host).2, did.as_bytes(), "{host}");
    }
}

#[test]
fn an_answer_that_the_client_has() {
    let site = Site::new();
    let target = "/xrpc/com.atproto.server.describeServer";
    let first = site.answer(&Sent::get(target)).ok();
    let tag = first.headers.get("etag").unwrap().to_string();
    // It looks like Express's: the length in hex, and 27 characters of base64.
    let (length, value) = tag.strip_prefix("W/\"").unwrap().strip_suffix('"').unwrap().split_once('-').unwrap();
    assert_eq!(length, format!("{:x}", first.body.len()));
    assert!(value.len() == 27 && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"+/".contains(&byte)), "{tag}");
    assert_eq!(first.headers.get("vary"), Some("Accept-Encoding"));
    let strong = tag.trim_start_matches("W/").to_string();
    let several = format!("\"x\", {tag}");
    for known in [tag.as_str(), &strong, &several, "*"] {
        for verb in [Method::Get, Method::Head] {
            let answer = site.answer(&Sent::new(verb, target).header("If-None-Match", known));
            assert_eq!((answer.status, answer.body.len()), (304, 0));
            assert_eq!(answer.headers.get("etag"), Some(tag.as_str()));
            // As in the reference, what isn't sent has no type, and so nothing depends on how it could be compressed.
            assert_eq!((answer.headers.get("content-type"), answer.headers.get("vary")), (None, None));
        }
    }
    let fresh = Sent::get(target).header("If-None-Match", &tag).header("Cache-Control", "no-cache");
    for sent in [fresh, Sent::get(target).header("If-None-Match", "\"x\"")] {
        assert_eq!(site.answer(&sent).ok().body, first.body);
    }
    // Only what went well can be the same.
    let missing = "/xrpc/com.atproto.repo.describeRepo";
    assert_eq!(site.answer(&Sent::get(missing).header("If-None-Match", "*")).status, 400);
    assert_eq!(site.answer(&Sent::post("/xrpc/com.atproto.server.createSession", b"{}").header("If-None-Match", "*")).status, 400);
}

// ---- What isn't on disk yet

/// Requests of one account while the disk is slow. Where nothing takes another thread, an answer that doesn't wait is there when
/// `handle` comes back.
struct Slow {
    site: Site,
    did: String,
    access: String,
    refresh: String,
}

impl Slow {
    fn new() -> Slow {
        let site = Site::new();
        let made = site.world.account("alice");
        let [access, refresh] = ["accessJwt", "refreshJwt"].map(|name| format!("Bearer {}", made.at(name)));
        Slow { site, did: made.at("did"), access, refresh }
    }

    /// `rest` is the body's members after `repo` and `collection`.
    fn write(&self, method: &str, rest: &str) -> Receiver<Answered> {
        let body = format!(r#"{{"repo":"{}","collection":"com.example.note",{rest}}}"#, self.did);
        let target = format!("/xrpc/com.atproto.repo.{method}");
        let sent = Sent::post(&target, body.as_bytes()).header("Content-Type", "application/json");
        self.site.begin(&sent.header("Authorization", &self.access))
    }

    fn session(&self, method: &str) -> Receiver<Answered> {
        let target = format!("/xrpc/com.atproto.server.{method}");
        self.site.begin(&Sent::post(&target, b"").header("Authorization", &self.refresh))
    }

    fn get(&self, target: &str) -> Receiver<Answered> {
        self.site.begin(&Sent::get(&format!("/xrpc/{target}").replace("DID", &self.did)))
    }

    fn waiting(&self) -> usize {
        self.site.world.server.store.standin_waiting()
    }

    /// Asks twice while the disk takes nothing. What the first did is all that the second can tell of, so neither has an answer before
    /// it is on disk.
    #[track_caller]
    fn twice(&self, ask: &dyn Fn() -> Receiver<Answered>) -> (Reply, Reply) {
        let store = &self.site.world.server.store;
        store.standin_hold();
        let (first, submits) = (ask(), store.standin_submits());
        let second = ask();
        assert_eq!((first.try_recv().err(), second.try_recv().err()), (Some(TryRecvError::Empty), Some(TryRecvError::Empty)));
        assert_eq!((store.standin_submits(), self.waiting()), (submits, 2), "the second one writes nothing");
        store.standin_sync();
        (now(first), now(second))
    }
}

/// An answer that is there already.
#[track_caller]
fn now(answer: Receiver<Answered>) -> Reply {
    match answer.try_recv() {
        Ok(Answered::Response(response)) => reply(response),
        Ok(Answered::Upgrade(_)) => panic!("a WebSocket"),
        Err(_) => panic!("no answer yet"),
    }
}

#[test]
fn work_that_is_done_already_has_to_be_on_disk() {
    let slow = Slow::new();
    let record = |n: u32| format!(r#""rkey":"a","record":{{"n":{n}}}"#);
    let (first, second) = slow.twice(&|| slow.write("putRecord", &record(1)));
    let (first, second) = (first.ok(), second.ok());
    assert_eq!((first.has("commit"), second.has("commit"), first.at("cid")), (true, false, second.at("cid")));
    let (_, second) = slow.twice(&|| slow.write("deleteRecord", r#""rkey":"a""#));
    assert_eq!(second.ok().text(), "{}");
    let (_, second) = slow.twice(&|| slow.session("deleteSession"));
    second.ok();
}

#[test]
fn an_error_may_tell_of_what_is_not_on_disk_too() {
    let slow = Slow::new();
    let (first, second) = slow.twice(&|| slow.write("createRecord", r#""rkey":"a","record":{}"#));
    first.ok();
    assert_eq!((second.status, second.at("error").as_str()), (400, "InvalidRequest"));
}

#[test]
fn a_relay_sees_no_commit_that_is_not_on_disk() {
    let slow = Slow::new();
    let store = &slow.site.world.server.store;
    let old = now(slow.get("com.atproto.sync.getLatestCommit?did=DID")).ok().text();
    store.standin_hold();
    let write = slow.write("createRecord", r#""rkey":"a","record":{}"#);
    let targets = ["getLatestCommit?did=DID", "getRepo?did=DID", "listRepos", "getRecord?did=DID&collection=com.example.note&rkey=a"];
    let asked = targets.map(|target| slow.get(&format!("com.atproto.sync.{target}")));
    // A long list is made on another thread.
    let until = Instant::now() + Duration::from_secs(20);
    while slow.waiting() < 5 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(slow.waiting(), 5);
    assert!(asked.iter().all(|answer| answer.try_recv().is_err()));
    // Everybody else may see it at once.
    let record = now(slow.get("com.atproto.repo.getRecord?repo=DID&collection=com.example.note&rkey=a")).ok();
    assert_eq!(now(slow.get("com.atproto.repo.listRecords?repo=DID&collection=com.example.note")).ok().at("records/0/cid"), record.at("cid"));
    assert_eq!(slow.waiting(), 5);
    store.standin_sync();
    let written = now(write).ok();
    let answers = asked.map(|answer| now(answer).ok());
    assert_eq!((answers[0].at("cid"), answers[0].at("rev")), (written.at("commit/cid"), written.at("commit/rev")));
    assert_ne!(answers[0].text(), old);
}

/// With nothing under way there is nothing to wait for, though the disk takes nothing.
#[test]
fn what_is_on_disk_is_told_at_once() {
    let slow = Slow::new();
    now(slow.write("createRecord", r#""rkey":"a","record":{}"#)).ok();
    slow.site.world.server.store.standin_hold();
    now(slow.write("deleteRecord", r#""rkey":"b""#)).ok();
    now(slow.get("com.atproto.sync.getLatestCommit?did=DID")).ok();
    assert_eq!(now(slow.write("createRecord", r#""rkey":"a","record":{}"#)).status, 400);
    assert_eq!(slow.waiting(), 0);
}

#[test]
fn another_answer_has_another_tag() {
    let site = Site::new();
    let made = site.world.account("alice");
    let (did, token) = (made.at("did"), made.at("accessJwt"));
    let target = format!("/xrpc/com.atproto.repo.listRecords?repo={did}&collection=com.example.note");
    let mut tags: Vec<String> = Vec::new();
    for rkey in ["a", "b", "c"] {
        write(&site, &token, &did, rkey, 300);
        let answer = site.answer(&Sent::get(&target)).ok();
        let tag = answer.headers.get("etag").unwrap().to_string();
        let again = site.answer(&Sent::get(&target)).ok();
        assert_eq!((again.headers.get("etag"), &again.body), (Some(tag.as_str()), &answer.body));
        // What a client had before the write doesn't pass for what is there now.
        for old in &tags {
            assert_eq!(site.answer(&Sent::get(&target).header("If-None-Match", old)).ok().body, answer.body);
        }
        assert!(!tags.contains(&tag));
        tags.push(tag);
    }
    // Another answer to the same request, of the same length and with the same start: the last record on the page changes.
    let before = site.answer(&Sent::get(&target)).ok();
    let length = 300 + "a ".len();
    let body = format!(r#"{{"repo":"{did}","collection":"com.example.note","rkey":"a","record":{{"$type":"com.example.note","text":"{}"}}}}"#, "x".repeat(length));
    let authorization = format!("Bearer {token}");
    let put = Sent::post("/xrpc/com.atproto.repo.putRecord", body.as_bytes());
    site.answer(&put.header("Content-Type", "application/json").header("Authorization", &authorization)).ok();
    let after = site.answer(&Sent::get(&target).header("If-None-Match", before.headers.get("etag").unwrap())).ok();
    assert!(after.body.len() == before.body.len() && after.body[..800] == before.body[..800] && after.body != before.body);
    // And two answers to different requests
    let one = |rkey: &str| site.answer(&Sent::get(&format!("/xrpc/com.atproto.repo.getRecord?repo={did}&collection=com.example.note&rkey={rkey}"))).ok();
    let (a, b) = (one("a"), one("b"));
    assert!(a.body.len() == b.body.len() && a.headers.get("etag") != b.headers.get("etag"));
    // An error has one too, and never a 304.
    let missing = site.answer(&Sent::get("/xrpc/com.atproto.repo.describeRepo"));
    let known = Sent::get("/xrpc/com.atproto.repo.describeRepo").header("If-None-Match", missing.headers.get("etag").unwrap());
    assert_eq!((missing.status, site.answer(&known).status), (400, 400));
}

// ---- Compressed answers

fn plain(reply: &Reply) -> Vec<u8> {
    match reply.headers.get("content-encoding") {
        Some("gzip") => gzip::gunzip(&reply.body, 100 << 20).unwrap_or_else(|_| panic!("not gzip")),
        Some(other) => panic!("{other}"),
        None => reply.body.clone(),
    }
}

/// Creates a record with a text of this length in it, which isn't the same all over.
fn write(site: &Site, token: &str, did: &str, rkey: &str, length: usize) {
    let text: String = (0..length).map(|i| char::from(b'a' + (i * i / 7 % 23) as u8)).collect();
    let body = format!(r#"{{"repo":"{did}","collection":"com.example.note","rkey":"{rkey}","record":{{"$type":"com.example.note","text":"{rkey} {text}"}}}}"#);
    let authorization = format!("Bearer {token}");
    let sent = Sent::post("/xrpc/com.atproto.repo.createRecord", body.as_bytes());
    site.answer(&sent.header("Content-Type", "application/json").header("Authorization", &authorization)).ok();
}

#[test]
fn long_answers_are_compressed() {
    let site = Site::new();
    let made = site.world.account("alice");
    let (did, token) = (made.at("did"), made.at("accessJwt"));
    write(&site, &token, &did, "short", 700);
    write(&site, &token, &did, "long", 5000);
    let get = |rkey: &str| format!("/xrpc/com.atproto.repo.getRecord?repo={did}&collection=com.example.note&rkey={rkey}");
    let (short, long) = (get("short"), get("long"));
    let whole = site.answer(&Sent::get(&long)).ok();
    assert_eq!(whole.headers.get("content-encoding"), None);
    let packed = site.answer(&Sent::get(&long).header("Accept-Encoding", "gzip")).ok();
    assert_eq!(packed.headers.get("content-encoding"), Some("gzip"));
    assert!(packed.body.len() < whole.body.len() * 3 / 4 && plain(&packed) == whole.body);
    // The tag is that of the plain bytes, so whoever has them in either form has the answer.
    for name in ["etag", "vary", "content-type"] {
        assert_eq!(packed.headers.get(name), whole.headers.get(name));
    }
    assert_eq!(whole.headers.get("vary"), Some("Accept-Encoding"));
    let known = Sent::get(&long).header("If-None-Match", whole.headers.get("etag").unwrap()).header("Accept-Encoding", "gzip");
    let known = site.answer(&known);
    assert_eq!((known.status, known.body.len(), known.headers.get("content-encoding")), (304, 0, None));

    let has_gzip = |sent: Sent| site.answer(&sent).headers.get("content-encoding").is_some();
    assert!(!has_gzip(Sent::get(&short).header("Accept-Encoding", "gzip")));
    assert!(!has_gzip(Sent::new(Method::Head, &long).header("Accept-Encoding", "gzip")));
    // An error is an answer like others.
    let cids: String = ('a'..='x').map(|c| format!("&cids=bafyreia{}a", c.to_string().repeat(50))).collect();
    let missing = format!("/xrpc/com.atproto.sync.getBlocks?did={did}{cids}");
    let error = site.answer(&Sent::get(&missing).header("Accept-Encoding", "gzip"));
    assert_eq!((error.status, error.headers.get("content-encoding")), (400, Some("gzip")));
    for (accepted, expected) in [
        ("gzip, deflate, br, zstd", true), ("br;q=1.0, gzip;q=0.8, *;q=0.1", true), ("*", true), ("GZIP", true), ("x-gzip", true),
        ("identity;q=0.5, gzip", true), ("gzip;q=0.001", true), ("deflate, gzip;q=1.0, *;q=0.5", true), ("gzip ; q=1", true),
        ("", false), ("br", false), ("deflate", false), ("identity", false), ("gzip;q=0", false), ("*;q=0", false), ("gzip;q=0, *", false),
        ("identity, gzip;q=0.5", false), ("gzip;q=x", false), ("gzipped", false), ("gzip;q=NaN", false),
    ] {
        assert_eq!(has_gzip(Sent::get(&long).header("Accept-Encoding", accepted)), expected, "{accepted}");
    }
}

#[test]
fn no_answer_with_a_token_is_compressed() {
    let site = Site::new();
    let made = site.world.account("alice");
    let authorization = format!("Bearer {}", made.at("refreshJwt"));
    let body = br#"{"identifier":"alice.pds.test","password":"alice-pass"}"#;
    let create = Sent::post("/xrpc/com.atproto.server.createSession", body).header("Content-Type", "application/json");
    let refresh = Sent::post("/xrpc/com.atproto.server.refreshSession", b"").header("Authorization", &authorization);
    for sent in [create, refresh] {
        let answer = site.answer(&sent.header("Accept-Encoding", "gzip")).ok();
        assert!(answer.body.len() > 1024 && answer.at("accessJwt").len() > 100);
        assert_eq!(answer.headers.get("content-encoding"), None);
    }
    for name in ["createAccount", "createAppPassword", "createInviteCode", "createInviteCodes"] {
        assert!(server::find_route(&format!("com.atproto.server.{name}")).unwrap().is_secret);
    }
}

#[test]
fn a_repository_is_compressed_while_it_is_read() {
    let site = Site::new();
    let made = site.world.account("alice");
    let (did, token) = (made.at("did"), made.at("accessJwt"));
    let target = format!("/xrpc/com.atproto.sync.getRepo?did={did}");
    let both = |has_cold: bool| {
        if has_cold {
            site.world.server.store.standin_cold_exports();
        }
        let whole = site.answer(&Sent::get(&target)).ok();
        let packed = site.answer(&Sent::get(&target).header("Accept-Encoding", "gzip")).ok();
        assert_eq!((whole.headers.get("content-encoding"), packed.headers.get("content-encoding")), (None, Some("gzip")));
        assert_eq!(packed.headers.get("content-type"), Some("application/vnd.ipld.car"));
        let unpacked = plain(&packed);
        assert!(unpacked == whole.body, "{} {} {}", packed.body.len(), unpacked.len(), whole.body.len());
        assert!(packed.body.len() < whole.body.len());
        whole.body.len()
    };
    // In one piece, and then as a stream
    write(&site, &token, &did, "0", 5000);
    assert!(both(false) < 10_000);
    for i in 1..5 {
        write(&site, &token, &did, &i.to_string(), 300_000);
    }
    assert!(both(false) > 1 << 20);
    assert!(both(true) > 1 << 20);
    // http hears how much waits in the one that is behind the compressor.
    let kept = |sent: Sent| {
        let Answered::Response(Response { body: Body::Stream(source), .. }) = site.send_raw(&sent) else { panic!("no stream") };
        source.held()
    };
    let kept = [kept(Sent::get(&target)), kept(Sent::get(&target).header("Accept-Encoding", "gzip"))];
    assert!(kept[0] >= 200_000 && kept[0] == kept[1], "{kept:?}");
}

/// What the operator asks for below `/operator`, that no lexicon has. Nobody hears more than that it takes a password.
#[test]
fn the_operators_own_requests() {
    const RIGHT: (&str, &str) = ("Authorization", "Basic YWRtaW46YWRtaW4tcGFzcw==");
    let site = Site::new();
    let token = format!("Bearer {}", site.world.account("alice").at("accessJwt"));
    let all = site.answer(&Sent { headers: vec![RIGHT], ..Sent::get("/operator") }).ok();
    assert_eq!((all.headers.get("cache-control"), all.headers.get("vary")), (Some("private"), Some("Authorization, Accept-Encoding")));
    for (at, route) in OPERATOR.iter().enumerate() {
        assert_eq!(all.at(&format!("requests/{at}/path")), route.nsid);
        let verb = if all.at(&format!("requests/{at}/method")) == "GET" { Method::Get } else { Method::Post };
        for headers in [vec![], vec![("Authorization", token.as_str())], vec![("Authorization", "Basic YWRtaW46YWRtaW4=")]] {
            let sent = Sent { headers, body: if verb == Method::Post { b"{}" } else { b"" }, ..Sent::new(verb, route.nsid) };
            site.answer(&sent).is(401, "AuthenticationRequired", "Authentication Required");
        }
        for verb in [Method::Put, Method::Delete] {
            let answer = site.answer(&Sent { headers: vec![RIGHT], ..Sent::new(verb, route.nsid) });
            answer.is(405, "MethodNotAllowed", "Method Not Allowed");
            assert!(answer.headers.get("allow").unwrap().starts_with("OPTIONS, "));
        }
    }
    // Neither in another spelling, nor what isn't there. Whoever closes the path at a proxy has closed all of it.
    for target in ["/operator/", "/operator/x", "//operator", "/Operator", "/OPERATOR", "/%6fperator", "/operator%2Fidentities", "/operators", "/x/../operator"] {
        site.answer(&Sent { headers: vec![RIGHT], ..Sent::get(target) }).is(404, "NotFound", "Not Found");
    }
    // A word that means nothing is said to mean nothing.
    let answer = site.answer(&Sent { headers: vec![RIGHT], ..Sent::get("/operator?really=true") });
    answer.is(400, "InvalidRequest", "There is nothing to say here, and \"really\" was said");
}

/// It is one password, so it doesn't matter where somebody tries it: ten wrong ones in an hour are all, for both together.
#[test]
fn the_operators_password_is_guessed_ten_times_wherever() {
    const RIGHT: (&str, &str) = ("Authorization", "Basic YWRtaW46YWRtaW4tcGFzcw==");
    const WRONG: (&str, &str) = ("Authorization", "Basic YWRtaW46YWRtaW4=");
    const ELSEWHERE: &str = "/xrpc/com.atproto.admin.getAccountInfo?did=did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
    for (guessed, then) in [("/operator", ELSEWHERE), (ELSEWHERE, "/operator"), ("/operator", "/operator")] {
        let site = Site::of(World::with(|config| config.has_rate_limits = true));
        let ask = |target: &'static str, header| site.answer(&Sent { headers: vec![header], ..Sent::get(target) });
        for _ in 0..10 {
            ask(guessed, WRONG).is(401, "AuthenticationRequired", "Authentication Required");
        }
        for header in [WRONG, RIGHT] {
            assert_eq!(ask(then, header).status, 429, "{guessed}, {then}");
        }
        // Somebody at another address has tries of their own.
        let other = site.answer(&Sent { headers: vec![RIGHT], ..Sent::get("/operator") }.from(Some("192.0.2.77")));
        assert_eq!(other.status, 200);
    }
}
