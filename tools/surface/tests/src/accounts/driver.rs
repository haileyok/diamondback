//! Sign-ups and lost DIDs under the driver, with an egress proxy of the test's own on loopback.

use super::invites::invite;
use super::mails::{someone, update};
use super::orphans::orphans;
use super::sessions::{app_password, go, refresh, sign_in};
use super::signup::{alice, moving};
use super::steps::{Stranger, change, cid_of, put, row, rows, text};
use crate::records::{ODD, ODD_ONES};
use crate::world::{Ask, Reply, World, client, document, now_ms, reply};
use cbor::Limits;
use http::{Admit, Answered, Body, Handler, Head, Headers, Method, Next, Request, RequestBody, Response, Source, Waker};
use json::Json;
use server::{Blob, Config, Hose, Lane, Orphan, Pds, Place, Refusals, Why};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use store::Reads;

const PATIENCE: Duration = Duration::from_secs(20);

/// Waits until it is so.
#[track_caller]
fn until(what: &str, mut is_so: impl FnMut() -> bool) {
    let end = Instant::now() + PATIENCE;
    while !is_so() {
        assert!(Instant::now() < end, "never: {what}");
        thread::sleep(Duration::from_millis(1));
    }
}

/// A question that the proxy got, and hasn't answered yet.
struct Asked {
    is_post: bool,
    url: String,
    body: String,
    stream: TcpStream,
}

impl Asked {
    fn answer(mut self, status: u16, body: &str) {
        let _ = write!(self.stream, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\n\r\n{body}", body.len());
    }

    fn fails(mut self, error: &str) {
        let _ = write!(self.stream, "HTTP/1.1 502 X\r\nEgress-Error: {error}\r\nContent-Length: 0\r\n\r\n");
    }

    fn operation(&self) -> Json {
        json::parse(self.body.as_bytes(), &Limits::RECORD).unwrap_or_else(|_| panic!("not JSON: {}", self.body))
    }

    fn kind(&self) -> String {
        if self.is_post { text(&self.operation(), "type") } else { "document".into() }
    }
}

/// The egress proxy, and all that is behind it. It answers when the test says so.
struct Proxy(Receiver<Asked>);

impl Proxy {
    fn start() -> (Proxy, SocketAddr) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, receiver) = channel();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Some(asked) = read(stream.unwrap()) else { continue };
                if sender.send(asked).is_err() {
                    return;
                }
            }
        });
        (Proxy(receiver), address)
    }

    #[track_caller]
    fn next(&self) -> Asked {
        self.0.recv_timeout(PATIENCE).expect("nobody asks")
    }

    #[track_caller]
    fn nobody_asks(&self) {
        if let Ok(asked) = self.0.recv_timeout(Duration::from_millis(50)) {
            panic!("somebody asks for {}", asked.url);
        }
    }
}

fn read(stream: TcpStream) -> Option<Asked> {
    let mut reader = BufReader::new(stream);
    let (mut first, mut length) = (String::new(), 0);
    reader.read_line(&mut first).ok()?;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        if line.trim().is_empty() {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().ok()?;
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    let mut words = first.split(' ');
    Some(Asked { is_post: words.next()? == "POST", url: words.next()?.into(), body: String::from_utf8(body).ok()?, stream: reader.into_inner() })
}

struct Site {
    world: World,
    pds: Pds,
    proxy: Proxy,
}

impl Site {
    /// `before` may put something into the store before the server starts.
    fn new(before: impl FnOnce(&World)) -> Site {
        let (proxy, address) = Proxy::start();
        Site::with(proxy, address, before)
    }

    fn with(proxy: Proxy, address: SocketAddr, before: impl FnOnce(&World)) -> Site {
        Site::with_config(proxy, address, |_| (), before)
    }

    fn with_config(proxy: Proxy, address: SocketAddr, change: impl FnOnce(&mut Config), before: impl FnOnce(&World)) -> Site {
        let world = World::with(|config| {
            config.egress = address;
            change(config);
        });
        before(&world);
        let pds = Pds::new(world.server.clone());
        Site { world, pds, proxy }
    }

    fn begin(&self, method: Method, target: &str, body: &str) -> Receiver<Answered> {
        self.begin_with(&[], method, target, body)
    }

    fn begin_with(&self, more: &[(&str, &str)], method: Method, target: &str, body: &str) -> Receiver<Answered> {
        self.begin_from("127.0.0.1", more, method, target, body)
    }

    fn begin_from(&self, ip: &str, more: &[(&str, &str)], method: Method, target: &str, body: &str) -> Receiver<Answered> {
        let mut headers = Headers::new();
        for (name, value) in more {
            headers.add(name, value);
        }
        let upgrades = headers.get("upgrade").is_some();
        if method == Method::Post {
            headers.add("Content-Type", "application/json");
            headers.add("Content-Length", &body.len().to_string());
        }
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let head = Head {
            method,
            target: target.into(),
            path: path.into(),
            query: query.split_once('=').map(|(name, value)| (name.into(), value.into())).into_iter().collect(),
            headers,
            peer: "127.0.0.1:1234".parse().unwrap(),
            client: Some(client(ip)),
            upgrades,
            note: OnceLock::new(),
        };
        let (sender, answer) = http::Reply::standin();
        match self.pds.admit(&head) {
            Admit::Body { .. } => self.pds.handle(Request { head, body: RequestBody::Bytes(body.as_bytes().to_vec()) }, sender),
            Admit::Answer(response) | Admit::Refuse { response, .. } => sender.answer(response),
            Admit::Stream | Admit::Either { .. } => panic!("it wants the body as it comes"),
        }
        answer
    }

    /// A blob, as http hands it over: a long one as it comes.
    fn upload(&self, token: &str, bytes: &[u8]) -> Receiver<Answered> {
        let mut headers = Headers::new();
        for (name, value) in [("Authorization", format!("Bearer {token}")), ("Content-Type", "video/mp4".into()), ("Content-Length", bytes.len().to_string())] {
            assert!(headers.add(name, &value));
        }
        let path = "/xrpc/com.atproto.repo.uploadBlob".to_string();
        let head = Head { method: Method::Post, target: path.clone(), path, query: Vec::new(), headers, peer: "127.0.0.1:1234".parse().unwrap(), client: Some(client("127.0.0.1")), upgrades: false, note: OnceLock::new() };
        let Admit::Either { max } = self.pds.admit(&head) else { panic!("it wants something else") };
        let body = if bytes.len() > max { RequestBody::Stream(http::Incoming::standin(bytes, true)) } else { RequestBody::Bytes(bytes.to_vec()) };
        let (sender, answer) = http::Reply::standin();
        self.pds.handle(Request { head, body }, sender);
        answer
    }

    fn sign_up(&self, more: &str) -> Receiver<Answered> {
        let ask = alice(more).job();
        let server::Sent::Whole(body) = &ask.asked().body else { unreachable!() };
        self.begin(Method::Post, "/xrpc/com.atproto.server.createAccount", std::str::from_utf8(body).unwrap())
    }

    /// Somebody else asks for a handle that lives elsewhere, which takes a place among the requests to other servers.
    fn look_up(&self, number: usize) -> Receiver<Answered> {
        self.begin(Method::Get, &format!("/xrpc/com.atproto.identity.resolveHandle?handle=user{number}.example.zz"), "")
    }

    /// Takes all of the disk's 8 threads until the sender is dropped.
    fn stop_the_disk(&self) -> std::sync::mpsc::Sender<()> {
        self.stop(&self.world.server.disk, 8)
    }

    /// The same for a lane with so many threads.
    fn stop(&self, lane: &Lane, threads: usize) -> std::sync::mpsc::Sender<()> {
        self.keep_busy(lane, threads, threads, |number| lane.place(client(&format!("192.0.2.{number}")), None))
    }

    /// Gives a lane so many pieces of work that end when the sender is dropped, and waits until as many threads as `threads` are at it.
    fn keep_busy(&self, lane: &Lane, pieces: usize, threads: usize, place: impl Fn(usize) -> Option<Place>) -> std::sync::mpsc::Sender<()> {
        let (sender, receiver) = channel::<()>();
        let receiver = Arc::new(Mutex::new(receiver));
        let busy = Arc::new(Mutex::new(0));
        for number in 0..pieces {
            let (receiver, busy) = (receiver.clone(), busy.clone());
            let place = place(number).unwrap();
            lane.run(place, Box::new(move |_| {
                *busy.lock().unwrap() += 1;
                let _ = receiver.lock().unwrap().recv();
            }));
        }
        until("all threads are busy", || *busy.lock().unwrap() == threads);
        sender
    }
}

/// All places that a client can have. A thread gives one back only after the answer went out.
#[track_caller]
fn take_all(lane: &Lane, ip: &str, count: usize) -> Vec<Place> {
    let mut places = Vec::new();
    until("all places are free", || {
        places.extend(lane.place(client(ip), None));
        places.len() == count
    });
    places
}

#[track_caller]
fn answer_of(receiver: Receiver<Answered>) -> Reply {
    match receiver.recv_timeout(PATIENCE).expect("no answer") {
        Answered::Response(response) => reply(response),
        Answered::Upgrade(_) => panic!("a WebSocket"),
    }
}

fn did_of(asked: &Asked) -> String {
    asked.url.strip_prefix("https://plc.test/").unwrap().replace("%3A", ":")
}

const BUSY: (u16, &str, &str) = (503, "NotEnoughResources", "Not Enough Resources");
const SIGN_IN: &str = "/xrpc/com.atproto.server.createSession";

/// What the log would still say if the server ended now. The first of all was logged at once.
fn refused(site: &Site) -> String {
    let line = site.world.server.refusals.line(Instant::now(), true).unwrap_or_default();
    line.strip_prefix("requests refused since the last such line: ").unwrap_or_default().to_string()
}

/// Whoever has sent hundreds of MB isn't told then that too many wait for the disk. A picture is.
#[test]
fn a_large_blob_waits_for_the_disk() {
    let (proxy, address) = Proxy::start();
    let site = Site::with_config(proxy, address, |config| config.blob_limit = 20 << 20, |_| ());
    let token = site.world.account("alice").at("accessJwt");
    let places = take_all(&site.world.server.disk, "127.0.0.1", 32);
    let (status, name, message) = BUSY;
    answer_of(site.upload(&token, &vec![1; 300_000])).is(status, name, message);
    let blob = answer_of(site.upload(&token, &vec![2; 9_000_000])).ok();
    assert_eq!((blob.at("blob/size"), blob.at("blob/mimeType")), ("9000000".into(), "video/mp4".into()));
    drop(places);
    answer_of(site.upload(&token, &vec![1; 300_000])).ok();
}

/// Six at once from one account, of which two find a place: no thread waits for the others, and each gets in. What the server ends for hears so at once.
#[test]
fn large_blobs_of_one_account_wait_for_each_other() {
    let (proxy, address) = Proxy::start();
    let site = Site::with_config(proxy, address, |config| config.blob_limit = 20 << 20, |_| ());
    let made = site.world.account("alice");
    let (token, account) = (made.at("accessJwt"), site.world.server.store.account(&made.at("did")).unwrap());
    for round in 0..6u8 {
        let answers: Vec<_> = (0..6).map(|number| site.upload(&token, &vec![1 + 6 * round + number; 9_000_000])).collect();
        answers.into_iter().for_each(|answer| drop(answer_of(answer).ok()));
    }
    let uploads = &site.world.server.uploads;
    until("nobody has a place", || uploads.count() == 0);
    assert_eq!(uploads.waiting(), 0);
    let places = [1, 2].map(|_| uploads.take(client("127.0.0.1"), account, 0, server::steady_ms()).unwrap());
    let waits = site.upload(&token, &vec![100; 9_000_000]);
    until("it waits", || uploads.waiting() == 1);
    site.pds.hurry();
    let (status, name, message) = BUSY;
    answer_of(waits).is(status, name, message);
    answer_of(site.upload(&token, &vec![101; 9_000_000])).is(status, name, message);
    drop(places);
    answer_of(site.upload(&token, &vec![102; 9_000_000])).ok();
}

/// Strangers can have us ask servers of theirs, which take their time, and whoever has a session can make us ask the PLC directory. That keeps nobody from the mail
/// that gets the account back.
#[test]
fn mails_have_places_of_their_own() {
    let site = Site::new(|world| for number in 0..10 { drop(world.account(&format!("user{number}"))) });
    let look_up = |ip: &str, number: usize| {
        site.begin_from(ip, &[], Method::Get, &format!("/xrpc/com.atproto.identity.resolveHandle?handle=user{number}.example.zz"), "")
    };
    // Each address one, as nobody gets more than an eighth of what is left.
    let waiting: Vec<_> = (0..160).map(|number| look_up(&format!("198.51.100.{number}"), number)).collect();
    let held: Vec<Asked> = waiting.iter().map(|_| site.proxy.next()).collect();
    answer_of(look_up("192.0.2.99", 256)).is(BUSY.0, BUSY.1, BUSY.2);
    assert_eq!(refused(&site), "");

    // From somebody new, and from one of those who wait
    let ask = |ip: &str, name: &str| {
        site.begin_from(ip, &[], Method::Post, "/xrpc/com.atproto.server.requestPasswordReset", &format!(r#"{{"email":"{name}@example.com"}}"#))
    };
    let mut mails = Vec::new();
    for (ip, name) in [("192.0.2.99", "user0"), ("192.0.2.1", "user1")] {
        let answer = ask(ip, name);
        let mail = site.proxy.next();
        assert_eq!((mail.is_post, mail.url.as_str(), text(&mail.operation(), "to")), (true, "http://egress/mail", format!("{name}@example.com")));
        mails.push((mail, answer));
    }
    for (mail, answer) in mails {
        mail.answer(204, "");
        assert_eq!(answer_of(answer).status, 200);
    }

    // Nobody takes all of these either.
    let asked: Vec<_> = (2..10).map(|number| (ask("192.0.2.7", &format!("user{number}")), site.proxy.next())).collect();
    drop(site.world.account("late"));
    answer_of(ask("192.0.2.7", "late")).is(BUSY.0, BUSY.1, BUSY.2);
    assert_eq!(refused(&site), "1 (no place among the mails)");
    let answer = ask("192.0.2.8", "late");
    site.proxy.next().answer(204, "");
    assert_eq!(answer_of(answer).status, 200);
    drop((asked, held));
}

/// Not every method that takes these asks others today. The next one that does must not have to think of it.
#[test]
fn whose_places_a_request_takes() {
    let world = World::new();
    let made = world.account("alice");
    let did = made.at("did");
    app_password(&world, &did, "phone", "phone-pass", true);
    let phone = go(&world, &sign_in(&did, "phone-pass")).ok();
    let stranger = Stranger::new(&world, "stranger");
    let holder = |ask: Ask| {
        let mut job = ask.job();
        job.run(&world.server, Reads::Wait);
        job.holder().map(str::to_string)
    };
    let get = || Ask::get("com.atproto.server.getSession", "");
    let subject = || Ask::get("com.atproto.admin.getSubjectStatus", &format!("did={did}"));
    for (what, ask, expected) in [
        ("a session", get().bearer(&made.at("accessJwt")), Some(did.as_str())),
        ("an app password's", get().bearer(&phone.at("accessJwt")), Some(did.as_str())),
        ("a refresh token", refresh(&made.at("refreshJwt")), None),
        ("the operator", subject().admin(), Some("the operator")),
        ("nobody", Ask::get("com.atproto.identity.resolveHandle", "handle=alice.example.zz"), None),
        ("nobody yet", sign_in(&did, "alice-pass"), None),
        ("a session that isn't one", get().bearer(&made.at("refreshJwt")), None),
        ("a wrong password", subject().header("Authorization", "Basic YWRtaW46YWRtaW4tcGFz"), None),
        ("another server", moving(&stranger, ""), None),
    ] {
        assert_eq!(holder(ask).as_deref(), expected, "{what}");
    }
    // A session that has ended takes none of what its account has.
    change(&world, &did, |account| account.epoch += 1);
    assert_eq!(holder(get().bearer(&made.at("accessJwt"))), None);
}

/// Whoever has a session can make us ask the PLC directory as often as they like, by turning the account on. However many addresses they do it from, that is one account.
#[test]
fn an_account_has_eight_questions_under_way() {
    let mut tokens = Vec::new();
    let site = Site::new(|world| {
        for name in ["mallory", "bob"] {
            let made = world.account(name);
            tokens.push((made.at("did"), format!("Bearer {}", made.at("accessJwt")), super::sessions::number_of(world, &made)));
        }
        change(world, &tokens[0].0, |account| account.deactivated = Some(1));
    });
    let activate = |number: usize| {
        let ip = format!("198.51.100.{number}");
        site.begin_from(&ip, &[("Authorization", &tokens[0].1)], Method::Post, "/xrpc/com.atproto.server.activateAccount", "")
    };
    let storm: Vec<_> = (0..200).map(activate).collect();
    let held: Vec<Asked> = (0..8).map(|_| site.proxy.next()).collect();
    assert!(held.iter().all(|asked| did_of(asked).contains(&tokens[0].0)), "{}", held[0].url);
    site.proxy.nobody_asks();
    // All others hear at once that there is no place, and which of them that is doesn't matter.
    let mut storm = storm;
    let mut count = 0;
    until("192 are refused", || {
        storm.retain(|answer| match answer.try_recv() {
            Ok(Answered::Response(response)) => {
                reply(response).is(BUSY.0, BUSY.1, BUSY.2);
                count += 1;
                false
            }
            Ok(Answered::Upgrade(_)) => panic!("a WebSocket"),
            Err(_) => true,
        });
        count == 192
    });
    assert_eq!(storm.len(), 8);
    assert_eq!(refused(&site), "191 (no place among the requests to other servers)");

    // Strangers take all that they can get, too.
    let look_up = |number: usize| {
        site.begin_from(&format!("203.0.113.{number}"), &[], Method::Get, &format!("/xrpc/com.atproto.identity.resolveHandle?handle=user{number}.example.zz"), "")
    };
    let first = look_up(0);
    let first = (site.proxy.next(), first);

    // Meanwhile somebody signs up, from an address that the storm comes from as well,
    let ask = alice("").job();
    let server::Sent::Whole(body) = &ask.asked().body else { unreachable!() };
    let sign_up = site.begin_from("198.51.100.1", &[], Method::Post, "/xrpc/com.atproto.server.createAccount", std::str::from_utf8(body).unwrap());
    let genesis = site.proxy.next();
    let (did, operation) = (did_of(&genesis), genesis.operation());
    genesis.answer(200, "");
    site.proxy.next().answer(200, &document(&did, &operation));
    assert_eq!(answer_of(sign_up).ok().at("did"), did);

    // and somebody else gets another handle, though strangers have all of their places by then.
    let others: Vec<_> = (1..160).map(look_up).collect();
    let theirs: Vec<Asked> = others.iter().map(|_| site.proxy.next()).collect();
    answer_of(look_up(160)).is(BUSY.0, BUSY.1, BUSY.2);
    let rename = site.begin_from("198.51.100.1", &[("Authorization", &tokens[1].1)], Method::Post, "/xrpc/com.atproto.identity.updateHandle", r#"{"handle":"robert.pds.test"}"#);
    let asked = site.proxy.next();
    assert_eq!((did_of(&asked).contains(&tokens[1].0), asked.kind().as_str()), (true, "document"));
    asked.answer(404, "{}");
    assert!(answer_of(rename).status != 503);
    drop((others, theirs, first));

    // What was answered makes room for the next.
    for asked in held {
        asked.answer(404, "{}");
    }
    for answer in storm {
        assert!(answer_of(answer).status != 503);
    }
    let again: Vec<_> = (0..8).map(activate).collect();
    let held: Vec<Asked> = again.iter().map(|_| site.proxy.next()).collect();
    answer_of(activate(8)).is(BUSY.0, BUSY.1, BUSY.2);
    drop(held);
}

#[test]
fn the_log_says_what_there_was_not_enough_of() {
    let site = Site::new(|world| drop(world.account("bob")));
    let server = &site.world.server;
    let get = |target: &str| site.begin(Method::Get, target, "");

    server.store.standin_full(true);
    for _ in 0..4 {
        answer_of(site.sign_up("")).is(BUSY.0, BUSY.1, BUSY.2);
    }
    server.store.standin_full(false);
    assert_eq!(refused(&site), "3 (the store took no more, as its disk is full or too slow, or too much waits for it)");
    assert_eq!(refused(&site), "");

    let waiting: Vec<_> = (0..16).map(|number| site.look_up(number)).collect();
    answer_of(site.look_up(16)).is(BUSY.0, BUSY.1, BUSY.2);
    // A sign-up's first operation
    answer_of(site.sign_up("")).is(BUSY.0, BUSY.1, BUSY.2);
    assert_eq!(refused(&site), "2 (no place among the requests to other servers)");
    drop(waiting);

    let places = take_all(&server.scrypt, "127.0.0.1", 4);
    answer_of(site.begin(Method::Post, SIGN_IN, r#"{"identifier":"bob.pds.test","password":"x"}"#)).is(BUSY.0, BUSY.1, BUSY.2);
    drop(places);
    let places = take_all(&server.disk, "127.0.0.1", 32);
    server.store.standin_cold(0);
    answer_of(get("/xrpc/com.atproto.identity.resolveHandle?handle=bob.pds.test")).is(BUSY.0, BUSY.1, BUSY.2);
    // One that isn't for a method
    let name = site.begin_with(&[("Host", "bob.pds.test")], Method::Get, "/.well-known/atproto-did", "");
    assert_eq!(answer_of(name).status, 503);
    drop(places);
    assert_eq!(
        refused(&site),
        "1 (no place among those who wait for a password to be hashed), 2 (no place among those who wait for the disk)"
    );

    let hose = || site.begin_with(&[("Upgrade", "websocket")], Method::Get, "/xrpc/com.atproto.sync.subscribeRepos", "");
    let consumers: Vec<_> = (0..16).map(|_| hose().recv_timeout(PATIENCE).unwrap()).collect();
    assert!(consumers.iter().all(|answered| matches!(answered, Answered::Upgrade(_))));
    answer_of(hose()).is(BUSY.0, BUSY.1, BUSY.2);
    assert_eq!(refused(&site), "1 (no place among the firehose's consumers)");

    // The end logs the rest.
    answer_of(hose()).is(BUSY.0, BUSY.1, BUSY.2);
    site.pds.close(Duration::from_secs(1)).unwrap();
    assert_eq!(refused(&site), "");
}

/// `/.well-known/atproto-did`, by which others find out whose a handle is.
#[test]
fn a_handle_leads_to_an_account_that_is_active() {
    let site = Site::new(|world| drop(world.account("bob")));
    let did = String::from_utf8(row(&site.world, 0, b"h/bob.pds.test").unwrap()[4..].to_vec()).unwrap();
    let asked = |host: &str| {
        let reply = answer_of(site.begin_with(&[("Host", host)], Method::Get, "/.well-known/atproto-did", ""));
        (reply.status, reply.text())
    };
    let nobody = (404, "User not found".to_string());
    assert_eq!(asked("bob.pds.test"), (200, did.clone()));
    assert_eq!(asked("bobby.pds.test"), nobody);
    change(&site.world, &did, |account| account.deactivated = Some(1));
    assert_eq!(asked("bob.pds.test"), nobody);
    change(&site.world, &did, |account| (account.deactivated, account.takedown) = (None, Some(String::new())));
    assert_eq!(asked("bob.pds.test"), nobody);
    change(&site.world, &did, |account| account.takedown = None);
    assert_eq!(asked("bob.pds.test"), (200, did.clone()));
}

#[test]
fn a_network_is_one_client() {
    // Whoever has one IPv6 address has 2^64 of them.
    let site = Site::new(|world| drop(world.account("bob")));
    let from = |ip: &str, target: &str| {
        let method = if target == SIGN_IN { Method::Post } else { Method::Get };
        site.begin_from(ip, &[("Host", "bob.pds.test")], method, target, r#"{"identifier":"bob.pds.test","password":"x"}"#)
    };
    let server = &site.world.server;

    let places = take_all(&server.scrypt, "2001:db8:0:1::", 4);
    answer_of(from("2001:db8:0:1::77", SIGN_IN)).is(BUSY.0, BUSY.1, BUSY.2);
    assert_eq!(answer_of(from("2001:db8:0:2::77", SIGN_IN)).status, 401);
    drop(places);

    let places = take_all(&server.disk, "2001:db8:0:1::", 32);
    for target in ["/xrpc/com.atproto.identity.resolveHandle?handle=bob.pds.test", "/.well-known/atproto-did"] {
        for (ip, is_busy) in [("2001:db8:0:1::77", true), ("2001:db8:0:2::77", false)] {
            server.store.standin_cold(0);
            assert_eq!(answer_of(from(ip, target)).status == 503, is_busy, "{ip} {target}");
        }
    }
    drop(places);

    let asked = |ip: String| from(&ip, "/xrpc/com.atproto.identity.resolveHandle?handle=user.example.zz");
    let waiting: Vec<_> = (1..=16).map(|number| asked(format!("2001:db8:0:1::{number}"))).collect();
    let questions: Vec<_> = waiting.iter().map(|_| site.proxy.next()).collect();
    answer_of(asked("2001:db8:0:1::77".into())).is(BUSY.0, BUSY.1, BUSY.2);
    let other = asked("2001:db8:0:2::77".into());
    site.proxy.next().answer(200, r#"{"records":["did=did:plc:aaaaaaaaaaaaaaaaaaaaaaaa"]}"#);
    answer_of(other).ok();
    drop(questions);
}

#[test]
fn refusals_make_no_more_than_a_line_a_minute() {
    let refusals = Refusals::new();
    let start = Instant::now();
    let line = |seconds: u64, is_last: bool| refusals.line(start + Duration::from_secs(seconds), is_last);
    assert_eq!(line(0, true), None);
    refusals.add(Why::Store);
    // That one was logged at once.
    assert_eq!(line(300, true), None);
    refusals.add(Why::Store);
    refusals.add(Why::Disk);
    refusals.add(Why::Store);
    assert_eq!(line(59, false), None);
    let both = line(61, false).unwrap();
    assert!(both.contains(": 2 (the store ") && both.contains(", 1 (no place among those who wait for the disk)"), "{both}");
    refusals.add(Why::Disk);
    assert_eq!(line(120, false), None);
    assert!(line(120, true).unwrap().contains(": 1 (no place"));
    assert_eq!(line(500, true), None);
}

/// Whoever logs what has to wait sleeps until there is something, and then until it may be logged.
#[test]
fn refusals_that_wait_ring_once() {
    let refusals = Refusals::new();
    let rings = || refusals.bell.wait(Duration::ZERO) == server::Heard::Ring;
    assert!(!rings() && refusals.rest().is_none());
    // That one is logged at once.
    refusals.add(Why::Store);
    assert!(!rings() && refusals.rest().is_none());
    refusals.add(Why::Store);
    assert!(rings());
    let rest = refusals.rest().unwrap();
    assert!(rest > Duration::from_secs(50) && rest <= Duration::from_secs(60), "{rest:?}");
    refusals.add(Why::Disk);
    refusals.name_account("did:web:a");
    assert!(!rings());
    assert!(refusals.line(Instant::now() + Duration::from_secs(61), false).is_some());
    assert!(refusals.rest().is_none());
    refusals.add(Why::Disk);
    assert!(rings());
}

#[test]
fn the_operation_waits_until_its_row_is_on_disk() {
    let site = Site::new(|_| ());
    let store = &site.world.server.store;
    store.standin_hold();
    let answer = site.sign_up("");
    until("the row is written", || store.standin_waiting() == 1);
    assert_eq!(orphans(&site.world).len(), 1);
    site.proxy.nobody_asks();
    store.standin_sync();
    let genesis = site.proxy.next();
    assert_eq!(genesis.kind(), "plc_operation");
    let (did, operation) = (did_of(&genesis), genesis.operation());
    genesis.answer(200, "");
    site.proxy.next().answer(200, &document(&did, &operation));
    let made = answer_of(answer).ok();
    assert_eq!((made.at("did"), made.at("didDoc/id")), (did.clone(), did));
    assert!(orphans(&site.world).is_empty());
}

#[test]
fn a_sign_up_that_published_a_did_keeps_its_place() {
    // Whether the account is made in the end or not
    for is_made in [true, false] {
        // The code is somebody's whose account can be looked at only from the disk later.
        let site = Site::new(|world| invite(world, "code", 1, false, &world.account("bob").at("did")));
        let store = &site.world.server.store;
        let sign_up = site.sign_up(r#""inviteCode":"code""#);
        let genesis = site.proxy.next();
        let (did, operation) = (did_of(&genesis), genesis.operation());
        // 15 others of the same client take the rest of its places. Their first question is one for DNS.
        let others: Vec<_> = (0..15).map(|number| site.look_up(number)).collect();
        let held: Vec<Asked> = others.iter().map(|_| site.proxy.next()).collect();
        assert!(held.iter().all(|asked| asked.url.starts_with("http://egress/dns/")));
        answer_of(site.look_up(15)).is(503, "NotEnoughResources", "Not Enough Resources");

        // The next run needs the disk, which is busy. Meanwhile nobody gets the sign-up's place.
        store.standin_cold(1);
        let disk = site.stop_the_disk();
        genesis.answer(200, "");
        until("it waits for the disk", || site.world.server.disk.taken() == 9);
        answer_of(site.look_up(16)).is(503, "NotEnoughResources", "Not Enough Resources");
        site.proxy.nobody_asks();
        drop(disk);

        let question = site.proxy.next();
        assert_eq!((question.kind(), did_of(&question)), ("document".to_string(), did.clone()));
        store.standin_conflicts(if is_made { 0 } else { 99 });
        question.answer(200, &document(&did, &operation));
        if is_made {
            assert_eq!(answer_of(sign_up).ok().at("did"), did);
        } else {
            let end = site.proxy.next();
            assert_eq!((end.kind(), did_of(&end)), ("plc_tombstone".to_string(), did.clone()));
            assert!(orphans(&site.world)[0].1.is_claimed);
            end.answer(200, "");
            answer_of(sign_up).is(503, "NotEnoughResources", "Not Enough Resources");
        }
        assert!(orphans(&site.world).is_empty());
        // Then its place is free again.
        let last = site.look_up(17);
        site.proxy.next().answer(200, r#"{"records":["did=did:plc:aaaaaaaaaaaaaaaaaaaaaaaa"]}"#);
        assert_eq!(answer_of(last).ok().at("did"), "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa");
        drop(held);
    }
}

#[test]
fn whoever_waits_for_the_disk_leaves_its_place_to_others() {
    let site = Site::new(|_| ());
    let store = &site.world.server.store;
    let mut waiting: Vec<_> = (0..16).map(|number| site.look_up(number)).collect();
    let mut held: Vec<Asked> = waiting.iter().map(|_| site.proxy.next()).collect();
    answer_of(site.look_up(16)).is(BUSY.0, BUSY.1, BUSY.2);

    // One has its answer, and its next run needs the disk, which is busy.
    let disk = site.stop_the_disk();
    // The thread that warns people looks at the same rows every few seconds, and doesn't wait for that disk.
    store.standin_keep_cold(0, true);
    assert!(store.view(0, Reads::Wait).is_some());
    let records = r#"{"records":["did=did:plc:aaaaaaaaaaaaaaaaaaaaaaaa"]}"#;
    held.pop().unwrap().answer(200, records);
    until("it waits for the disk", || site.world.server.disk.taken() == 9);
    // Memory has the rows again, for whoever comes now.
    store.standin_keep_cold(0, false);
    waiting.push(site.look_up(17));
    held.push(site.proxy.next());
    drop(disk);
    for asked in held {
        asked.answer(200, records);
    }
    for answer in waiting {
        assert_eq!(answer_of(answer).ok().at("did"), "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa");
    }
}

/// A record goes, and with it the file of its blob, once that is on disk and a thread has time for it. The body of the request isn't there any more then:
/// http counts it only until the answer is out.
#[test]
fn a_body_goes_before_the_files() {
    let mut made = None;
    let site = Site::new(|world| made = Some(world.account("alice")));
    let made = made.unwrap();
    let (did, token) = (made.at("did"), format!("Bearer {}", made.at("accessJwt")));
    let post = |method: &str, body: &str| site.begin_with(&[("Authorization", &token)], Method::Post, &format!("/xrpc/com.atproto.repo.{method}"), body);
    let blob = answer_of(post("uploadBlob", "{}")).ok().at("blob/ref/$link");
    let blob = format!(r#"{{"$type":"blob","ref":{{"$link":"{blob}"}},"mimeType":"application/json","size":2}}"#);
    let record = format!(r#"{{"$type":"com.example.a","blob":{blob}}}"#);
    answer_of(post("createRecord", &format!(r#"{{"repo":"{did}","collection":"com.example.a","rkey":"a","record":{record}}}"#))).ok();

    let count = || ODD_ONES.load(Ordering::SeqCst);
    let store = &site.world.server.store;
    store.standin_hold();
    let mut delete = String::with_capacity(ODD + 1);
    delete.push_str(&format!(r#"{{"repo":"{did}","collection":"com.example.a","rkey":"a"}}"#));
    delete.push_str(&" ".repeat(ODD - delete.len()));
    let answer = post("deleteRecord", &delete);
    until("it waits for the sync", || store.standin_waiting() == 1);
    assert_eq!(count(), 0);
    store.standin_sync();
    answer_of(answer).ok();
}

/// Work for one account takes as many places as for one address, wherever its requests come from, and leaves some of the threads to others.
#[test]
fn an_account_leaves_room_in_a_lane() {
    let mut made = Vec::new();
    let site = Site::new(|world| made = vec![world.account("alice"), world.account("bob")]);
    let (alice, bob) = (&made[0], &made[1]);
    // So long that a disk's thread parses it.
    let write = |ip: &str, who: &Reply| {
        let body = format!(r#"{{"repo":"{}","collection":"com.example.a","record":{{"$type":"com.example.a","a":"{}"}}}}"#, who.at("did"), "a".repeat(17_000));
        site.begin_from(ip, &[("Authorization", &format!("Bearer {}", who.at("accessJwt")))], Method::Post, "/xrpc/com.atproto.repo.createRecord", &body)
    };
    let did = alice.at("did");
    let server = &site.world.server;
    let busy = site.keep_busy(&server.disk, 8, 6, |number| server.disk.place(client(&format!("192.0.2.{number}")), Some(&did)));
    let waiting: Vec<_> = (0..26).map(|number| write(&format!("198.51.100.{}", number % 4), alice)).collect();
    for number in 0..4 {
        answer_of(write(&format!("198.51.100.{number}"), bob)).ok();
    }
    until("alice has 32 places", || server.disk.taken() == 32);
    // If somebody else has her session, she still gets a place where she is, and they lose one.
    let hers = write("203.0.113.1", alice);
    drop(busy);
    answer_of(hers).ok();
    let mut statuses: Vec<u16> = waiting.into_iter().map(|answer| answer_of(answer).status).collect();
    statuses.sort_unstable();
    assert_eq!((statuses[..23].to_vec(), statuses[23..].to_vec()), (vec![200; 23], vec![503; 3]));

    // Of those that count what an account has there are two.
    let busy = site.keep_busy(&server.counts, 2, 1, |_| server.counts.place(client("192.0.2.1"), Some(&did)));
    let _other = site.keep_busy(&server.counts, 1, 1, |_| server.counts.place(client("192.0.2.1"), Some("bob")));
    drop(busy);
}

/// A count of more than 20,000 things goes on behind the others in its own lane, with the place that it has.
#[test]
fn a_long_count_stays_in_its_lane() {
    let mut made = Vec::new();
    let site = Site::new(|world| {
        made.push(world.account("alice"));
        let number = world.server.store.account(&made[0].at("did")).unwrap();
        let upload = |bytes: &[u8]| world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "image/png", bytes).bearer(&made[0].at("accessJwt"))).ok();
        let row = row(world, number, format!("f/{}", upload(b"one").at("blob/ref/$link")).as_bytes());
        let cid = |i: u32| cbor::Cid::of(cbor::Codec::Raw, &i.to_be_bytes()).to_text();
        put(world, number, (0..49_999).map(|i| (format!("f/{}", cid(i)).into_bytes(), row.clone())).collect());
    });
    let server = &site.world.server;
    let _others = site.stop(&server.imports, 1);
    let answer = site.begin_from("192.0.2.9", &[("Authorization", &format!("Bearer {}", made[0].at("accessJwt")))], Method::Get, "/xrpc/com.atproto.server.checkAccountStatus", "");
    assert_eq!(answer_of(answer).ok().at("importedBlobs"), "50000");
    until("the place is free", || server.counts.taken() == 0);
}

/// Many addresses with a few sign-ins each leave no place for anybody else. But somebody who has none gets one of theirs.
#[test]
fn a_newcomer_gets_a_place_to_sign_in() {
    let site = Site::new(|world| drop(world.account("alice")));
    let sign_in = |ip: &str, password: &str| site.begin_from(ip, &[], Method::Post, SIGN_IN, &format!(r#"{{"identifier":"alice.pds.test","password":"{password}"}}"#));
    let scrypt = &site.world.server.scrypt;
    let threads = (thread::available_parallelism().unwrap().get() / 2).clamp(1, 4);
    let busy = site.stop(scrypt, threads);
    let mut strangers: Vec<_> = (0..64 - threads).map(|number| (number, sign_in(&format!("198.51.100.{}", number / 4), "wrong"))).collect();
    assert_eq!(scrypt.taken(), 64);
    let alice = sign_in("203.0.113.1", "alice-pass");
    // The last one of those with four is refused at once, and so is the next of them, who has no less than others.
    let last = strangers.iter().rposition(|(number, _)| number % 4 == 3).unwrap();
    answer_of(strangers.remove(last).1).is(BUSY.0, BUSY.1, BUSY.2);
    answer_of(sign_in(&format!("198.51.100.{}", last / 4), "wrong")).is(BUSY.0, BUSY.1, BUSY.2);
    assert_eq!((scrypt.taken(), refused(&site).as_str()), (64, "1 (no place among those who wait for a password to be hashed)"));
    drop(busy);
    answer_of(alice).ok();
    for (_, answer) in strangers {
        assert_eq!(answer_of(answer).status, 401);
    }
}

/// There may be more strangers than places. Then whoever has signed in to the account from there before gets one of theirs, and whoever only guesses has to leave first.
#[test]
fn whom_we_know_gets_a_place_to_sign_in() {
    let site = Site::new(|world| {
        world.account("alice");
        world.ask(&Ask { ip: "203.0.113.1".into(), ..sign_in("alice.pds.test", "alice-pass") }).ok();
    });
    let sign_in = |ip: &str, name: &str, password: &str| site.begin_from(ip, &[], Method::Post, SIGN_IN, &format!(r#"{{"identifier":"{name}","password":"{password}"}}"#));
    let scrypt = &site.world.server.scrypt;
    for _ in 0..5 {
        assert_eq!(answer_of(sign_in("198.51.100.40", "bob.pds.test", "guess")).status, 401);
    }
    until("the lane is empty", || scrypt.taken() == 0);
    let threads = (thread::available_parallelism().unwrap().get() / 2).clamp(1, 4);
    let busy = site.stop(scrypt, threads);
    let stranger = |number: usize| sign_in(&format!("198.51.100.{number}"), "alice.pds.test", "wrong");
    let mut strangers: Vec<_> = (0..64 - threads).map(stranger).collect();
    assert_eq!(scrypt.taken(), 64);
    // One who guesses is there, and leaves to a stranger. The next stranger finds nobody like that.
    let next = stranger(100);
    answer_of(strangers.remove(40)).is(BUSY.0, BUSY.1, BUSY.2);
    answer_of(sign_in("203.0.114.1", "alice.pds.test", "alice-pass")).is(BUSY.0, BUSY.1, BUSY.2);
    answer_of(sign_in("198.51.100.40", "alice.pds.test", "alice-pass")).is(BUSY.0, BUSY.1, BUSY.2);
    // From her network, but not for a name that nobody has.
    answer_of(sign_in("203.0.113.9", "bob.pds.test", "alice-pass")).is(BUSY.0, BUSY.1, BUSY.2);
    let alice = sign_in("203.0.113.9", "ALICE.pds.test", "alice-pass");
    answer_of(next).is(BUSY.0, BUSY.1, BUSY.2);
    assert_eq!(scrypt.taken(), 64);
    drop(busy);
    answer_of(alice).ok();
    for answer in strangers {
        assert_eq!(answer_of(answer).status, 401);
    }
}

/// There are so many others whom we know that all their places are taken, by one each. Then somebody whom we know still has what a stranger would have.
#[test]
fn whom_we_know_has_a_strangers_place_at_least() {
    let site = Site::new(|world| {
        world.account("alice");
        world.ask(&Ask { ip: "203.0.113.1".into(), ..sign_in("alice.pds.test", "alice-pass") }).ok();
    });
    let scrypt = &site.world.server.scrypt;
    let threads = (thread::available_parallelism().unwrap().get() / 2).clamp(1, 4);
    let known = |number: usize| scrypt.place_known(client(&format!("192.0.2.{number}")), &format!("somebody {number}"));
    let busy = site.keep_busy(scrypt, threads, threads, known);
    // Of 64 places 24 are for strangers, and three of them are at each of eight addresses.
    for number in threads..40 {
        scrypt.run(known(number).unwrap(), Box::new(|_| ()));
    }
    for number in 0..24 {
        scrypt.run(scrypt.place(client(&format!("198.51.100.{}", number % 8)), None).unwrap(), Box::new(|_| ()));
    }
    let alice = site.begin_from("203.0.113.1", &[], Method::Post, SIGN_IN, r#"{"identifier":"alice.pds.test","password":"alice-pass"}"#);
    assert_eq!(scrypt.taken(), 64);
    drop(busy);
    answer_of(alice).ok();
}

/// Whoever has waited longer than anybody does has gone, and the thread is for those who came later.
#[test]
fn a_password_that_waited_too_long_is_not_hashed() {
    let mut token = String::new();
    let site = Site::new(|world| token = format!("Bearer {}", world.account("alice").at("accessJwt")));
    let sign_in = || site.begin(Method::Post, SIGN_IN, r#"{"identifier":"alice.pds.test","password":"alice-pass"}"#);
    let threads = (thread::available_parallelism().unwrap().get() / 2).clamp(1, 4);
    let (busy, disk) = (site.stop(&site.world.server.scrypt, threads), site.stop_the_disk());
    let first = sign_in();
    // Whoever sends a file waits for it as long as it takes.
    let upload = site.begin_with(&[("Authorization", &token)], Method::Post, "/xrpc/com.atproto.repo.uploadBlob", "{}");
    thread::sleep(Duration::from_millis(4000));
    let second = sign_in();
    thread::sleep(Duration::from_millis(6100));
    drop((busy, disk));
    answer_of(first).is(BUSY.0, BUSY.1, BUSY.2);
    answer_of(second).ok();
    answer_of(upload).ok();
    until("all places are free", || site.world.server.scrypt.taken() == 0);
}

/// The pieces of a stream wait for others of the same client, and those of nobody else.
#[test]
fn a_clients_streams_wait_for_its_own() {
    let mut made = None;
    let site = Site::new(|world| {
        let alice = world.account("alice");
        for one in ["a", "b", "c", "d"] {
            let body = format!(r#"{{"repo":"{}","collection":"com.example.a","record":{{"$type":"com.example.a","a":"{}"}}}}"#, alice.at("did"), one.repeat(300_000));
            world.ask(&Ask::post("com.atproto.repo.createRecord", &body).bearer(&alice.at("accessJwt"))).ok();
        }
        world.server.store.standin_cold_exports();
        world.server.store.standin_cold_events();
        made = Some(alice);
    });
    let target = format!("/xrpc/com.atproto.sync.getRepo?did={}", made.unwrap().at("did"));
    let server = &site.world.server;
    let hose = Hose::start(server.clone());
    // As http does it: until there is nothing more for now.
    let begin = |ip: &str, is_export: bool| -> (Box<dyn Source>, Waker) {
        let mut source: Box<dyn Source> = if is_export {
            match site.begin_from(ip, &[], Method::Get, &target, "").recv_timeout(PATIENCE) {
                Ok(Answered::Response(Response { body: Body::Stream(source), .. })) => source,
                _ => panic!("no stream"),
            }
        } else {
            Box::new(hose.connect(client(ip), &[("cursor".to_string(), "0".to_string())]).unwrap())
        };
        let waker = Waker::standin();
        source.start(waker.clone());
        while !matches!(source.next(1000), Next::Wait) {}
        (source, waker)
    };
    for is_export in [true, false] {
        let busy = site.keep_busy(&server.disk, 6, 6, |_| server.disk.place(client("192.0.2.1"), None));
        let (mut own, own_waker) = begin("192.0.2.1", is_export);
        let (mut other, other_waker) = begin("192.0.2.2", is_export);
        assert!(other_waker.standin_wait(5000) && matches!(other.next(1000), Next::Data(_)));
        assert!(!own_waker.standin_wait(50));
        drop(busy);
        assert!(own_waker.standin_wait(5000) && matches!(own.next(1000), Next::Data(_)));
    }
}

/// To look for what a large account lacks takes long. Those who read and upload don't wait for it, nor it for them.
#[test]
fn who_counts_is_not_in_the_way() {
    let mut tokens = Vec::new();
    let site = Site::new(|world| {
        for name in ["alice", "bob"] {
            let made = world.account(name);
            tokens.push(format!("Bearer {}", made.at("accessJwt")));
            let number = world.server.store.account(&made.at("did")).unwrap();
            // Alice has 2,500 blobs, and all of them are here.
            let cids = (0..if name == "alice" { 2_500u32 } else { 0 }).map(|i| crate::blobs::cid_of(&i.to_be_bytes()).to_text());
            let blob = Blob { mime: "image/png".into(), size: 1, is_temporary: false, by: None, created: 1, takedown: None, is_gone: false }.write();
            let rows = cids.flat_map(|cid| [(format!("f/{cid}").into_bytes(), Some(blob.clone())), (format!("x/{cid}\0com.example.a/a").into_bytes(), Some(vec![]))]);
            put(world, number, rows.collect());
        }
    });
    let missing = || site.begin_with(&[("Authorization", &tokens[0])], Method::Get, "/xrpc/com.atproto.repo.listMissingBlobs", "");
    let upload = || site.begin_with(&[("Authorization", &tokens[1])], Method::Post, "/xrpc/com.atproto.repo.uploadBlob", "{}");

    let disk = site.stop_the_disk();
    assert_eq!(answer_of(missing()).ok().text(), r#"{"blobs":[]}"#);
    drop(disk);
    let counts = site.stop(&site.world.server.counts, 2);
    let waiting: Vec<_> = (0..4).map(|_| missing()).collect();
    answer_of(missing()).is(BUSY.0, BUSY.1, BUSY.2);
    answer_of(upload()).ok();
    drop(counts);
    // Whichever comes first has its answer, as there are two threads. Another one is refused if it comes while that is under way.
    let replies: Vec<_> = waiting.into_iter().map(answer_of).collect();
    assert!(replies.iter().all(|reply| [200, 503].contains(&reply.status)));
    assert!(replies.iter().any(|reply| reply.status == 200));
}

#[test]
fn what_the_proxy_could_not_send_leaves_no_row() {
    for (error, is_left) in [
        ("connect-failure", false),
        ("tls-failure", false),
        ("dns-failure", false),
        ("no-such-name", false),
        ("forbidden-address", false),
        ("bad-target", false),
        ("timeout", true),
        ("upstream-failure", true),
        ("too-large", true),
        ("something-new", true),
    ] {
        let site = Site::new(|_| ());
        let answer = site.sign_up("");
        site.proxy.next().fails(error);
        answer_of(answer).is(500, "InternalServerError", "Internal Server Error");
        assert_eq!(orphans(&site.world).len(), usize::from(is_left), "{error}");
    }
    // There is no proxy.
    let (proxy, _) = Proxy::start();
    let site = Site::with(proxy, "127.0.0.1:1".parse().unwrap(), |_| ());
    answer_of(site.sign_up("")).is(500, "InternalServerError", "Internal Server Error");
    assert!(orphans(&site.world).is_empty());
    // The connection breaks: nobody knows.
    let site = Site::new(|_| ());
    let answer = site.sign_up("");
    drop(site.proxy.next());
    answer_of(answer).is(500, "InternalServerError", "Internal Server Error");
    assert_eq!(orphans(&site.world).len(), 1);
}

#[test]
fn a_start_ends_what_the_last_process_left() {
    let did = |letter: &str| format!("did:plc:{}", letter.repeat(24));
    let sent = now_ms() - 11 * 60 * 1000;
    let old = Orphan { operation: cid_of(&Json::Null), sent, by: "another".into(), is_claimed: false, tries: 0, next: 0, said: None };
    // The operator has named two of them. The third may be somebody's.
    let (proxy, address) = Proxy::start();
    let named = |config: &mut Config| config.end_dids = vec![did("a"), did("b")];
    let site = Site::with_config(proxy, address, named, |world| {
        put(world, 0, ["a", "b", "c"].iter().map(|letter| (format!("g/{}", did(letter)).into_bytes(), Some(old.write()))).collect());
        world.server.store.standin_hold();
    });
    let store = &site.world.server.store;
    // The claim is on disk before anybody hears of it.
    until("a claim is written", || store.standin_waiting() == 1);
    let claimed = || orphans(&site.world).iter().map(|left| left.1.is_claimed).collect::<Vec<_>>();
    assert_eq!(claimed(), [true, false, false]);
    site.proxy.nobody_asks();
    store.standin_sync();
    let first = site.proxy.next();
    assert_eq!((first.kind(), did_of(&first)), ("plc_tombstone".to_string(), did("a")));
    // One at a time
    assert_eq!(claimed(), [true, false, false]);
    site.proxy.nobody_asks();
    first.answer(200, "");
    let second = site.proxy.next();
    assert_eq!((second.kind(), did_of(&second)), ("plc_tombstone".to_string(), did("b")));
    second.answer(400, "");
    let question = site.proxy.next();
    assert_eq!((question.kind(), did_of(&question)), ("document".to_string(), did("b")));
    question.answer(410, "");
    until("one row is left", || claimed().len() == 1);
    assert_eq!((orphans(&site.world)[0].0.clone(), claimed()), (did("c"), vec![false]));
    site.proxy.nobody_asks();

    // The thread goes when the server is closed.
    let left = Arc::downgrade(&site.world.server);
    let before = left.strong_count();
    site.pds.close(Duration::from_secs(1)).unwrap();
    until("the thread has ended", || left.strong_count() < before);
}

/// What a password has put up goes when it ends, and if the process ended first, at the next start.
#[test]
fn uploads_go_with_their_password() {
    let mut alice = (String::new(), 0, String::new());
    let left = |by: &str| Blob { mime: "a/b".into(), size: 1, is_temporary: true, by: Some(by.into()), created: now_ms(), takedown: None, is_gone: false };
    let put_up = |world: &World, number: u32, by: &str| {
        let (cid, blob) = (crate::blobs::cid_of(by.as_bytes()).to_text(), left(by));
        put(world, 0, vec![(format!("b/{:016x}/{number}/{cid}", blob.created).into_bytes(), Some(vec![]))]);
        let mut staged = server::Staged { waiting: vec![], all: 0 };
        staged.add(&blob.by, 1);
        put(world, number, vec![(format!("f/{cid}").into_bytes(), Some(blob.write())), (b"b/".to_vec(), Some(staged.write()))]);
    };
    let site = Site::new(|world| {
        let (made, did, token) = someone(world, "alice");
        alice = (token, world.server.store.account(&made.at("did")).unwrap(), did);
        put_up(world, alice.1, "8");
    });
    let is_empty = || rows(&site.world, alice.1, "f/").is_empty() && rows(&site.world, 0, "b/").is_empty() && row(&site.world, alice.1, b"b/").is_none();
    until("the start removes it", is_empty);

    app_password(&site.world, &alice.2, "phone", "phone-pass", false);
    go(&site.world, &sign_in(&alice.2, "phone-pass")).ok();
    let mark = rows(&site.world, alice.1, "q/")[0].0.clone();
    put_up(&site.world, alice.1, &format!("0 {mark}"));
    let header = format!("Bearer {}", alice.0);
    answer_of(site.begin_with(&[("Authorization", &header)], Method::Post, "/xrpc/com.atproto.server.revokeAppPassword", r#"{"name":"phone"}"#)).ok();
    until("the revoke removes it", is_empty);
}

/// The warning about an address that changed goes out by itself, also after a restart, and while the PLC directory takes its time.
#[test]
fn a_warning_is_sent() {
    for (error, clock) in [("", "runs"), ("no-such-mailbox", "runs"), ("mail-refused", "refused"), ("timeout", "")] {
        let old = Orphan { operation: cid_of(&Json::Null), sent: 1, by: "another".into(), is_claimed: true, tries: 0, next: 0, said: None };
        let site = Site::new(|world| {
            let (_, _, session) = someone(world, "alice");
            world.ask(&update(&session, "mallory@elsewhere.example", "")).ok();
            put(world, 0, vec![(b"g/did:plc:aaaaaaaaaaaaaaaaaaaaaaaa".to_vec(), Some(old.write()))]);
        });
        let (first, second) = (site.proxy.next(), site.proxy.next());
        let (mail, directory) = if first.url == "http://egress/mail" { (first, second) } else { (second, first) };
        assert_eq!((mail.url.as_str(), text(&mail.operation(), "to").as_str()), ("http://egress/mail", "alice@example.com"));
        assert!(directory.url.starts_with("https://plc.test/"));
        let account = || rows(&site.world, 1, "a/")[0].1.clone();
        let warning = || row(&site.world, 0, b"y/00000001").map(|row| server::Warning::read(&row).unwrap());
        assert_eq!(warning().unwrap().tries, 1);
        if error.is_empty() { mail.answer(204, "") } else { mail.fails(error) }
        match clock {
            "runs" => until("the time begins", || warning().is_none()),
            _ => until("the answer is known", || warning().unwrap().said.is_some()),
        }
        let account = server::Account::read(&account()).unwrap();
        assert_eq!(matches!(account.readdressed.unwrap().clock, server::Clock::Runs(_)), clock == "runs", "{error}");
        assert_eq!(warning().is_some_and(|warning| warning.refused > 0), clock == "refused");
        directory.answer(200, "");
    }
}

/// And one that comes while the server runs, after a few seconds. Then both threads end.
#[test]
fn a_warning_is_sent_soon() {
    let site = Site::new(|_| ());
    let (_, _, session) = someone(&site.world, "alice");
    site.world.ask(&update(&session, "mallory@elsewhere.example", "")).ok();
    let begun = Instant::now();
    let mail = site.proxy.next();
    assert!(mail.url == "http://egress/mail" && begun.elapsed() < Duration::from_secs(10));
    mail.answer(204, "");
    let left = Arc::downgrade(&site.world.server);
    let before = left.strong_count();
    site.pds.close(Duration::from_secs(1)).unwrap();
    until("the threads have ended", || left.strong_count() < before - 1);
}

const CRAWL: &str = "/xrpc/com.atproto.sync.requestCrawl";

/// A site whose settings have these relays, and somebody who writes there.
fn crawled(relays: &[&str]) -> (Site, impl Fn(&Site) -> Receiver<Answered> + use<>) {
    let (proxy, address) = Proxy::start();
    let mut made = None;
    let relays = relays.iter().map(|relay| relay.to_string()).collect();
    let site = Site::with_config(proxy, address, |config| config.crawlers = relays, |world| made = Some(world.account("alice")));
    let made = made.unwrap();
    let (did, token) = (made.at("did"), format!("Bearer {}", made.at("accessJwt")));
    let body = format!(r#"{{"repo":"{did}","collection":"com.example.a","record":{{"$type":"com.example.a"}}}}"#);
    (site, move |site| site.begin_with(&[("Authorization", &token)], Method::Post, "/xrpc/com.atproto.repo.createRecord", &body))
}

#[test]
fn nobody_is_asked_to_crawl_us_without_the_setting() {
    let (site, write) = crawled(&[]);
    for _ in 0..3 {
        answer_of(write(&site)).ok();
    }
    site.proxy.nobody_asks();
}

/// After an event is on disk, all at once, and not again soon, whatever they answer. No write waits for them, and the end doesn't either.
#[test]
fn relays_are_asked_to_crawl_us() {
    let (site, write) = crawled(&["https://one.test", "https://two.test", "https://three.test"]);
    // Neither a start nor a request that writes nothing is a reason soon.
    answer_of(site.begin(Method::Get, "/xrpc/com.atproto.sync.listRepos", "")).ok();
    site.proxy.nobody_asks();

    let store = &site.world.server.store;
    store.standin_hold();
    let answer = write(&site);
    until("it waits for the sync", || store.standin_waiting() == 1);
    site.proxy.nobody_asks();
    let begun = Instant::now();
    store.standin_sync();
    answer_of(answer).ok();
    let mut asked = vec![site.proxy.next(), site.proxy.next(), site.proxy.next()];
    // Nobody has answered yet, and that takes 30 s at most. So neither the store's thread nor the last of them has waited for that.
    assert!(begun.elapsed() < Duration::from_secs(10), "{:?}", begun.elapsed());
    asked.sort_by_key(|asked| asked.url.clone());
    let urls: Vec<&str> = asked.iter().map(|asked| asked.url.as_str()).collect();
    assert_eq!(urls, ["one", "three", "two"].map(|name| format!("https://{name}.test{CRAWL}")));
    assert!(asked.iter().all(|asked| asked.is_post && asked.body == r#"{"hostname":"pds.test"}"#));

    // They still say nothing, one takes it, one doesn't, and one can't be reached.
    answer_of(write(&site)).ok();
    let silent = asked.pop();
    asked.pop().unwrap().answer(400, r#"{"error":"HostBanned"}"#);
    asked.pop().unwrap().fails("connect-failure");
    for _ in 0..3 {
        answer_of(write(&site)).ok();
    }
    site.proxy.nobody_asks();
    let begun = Instant::now();
    site.pds.close(Duration::from_secs(5)).unwrap();
    assert!(begun.elapsed() < Duration::from_secs(2), "{:?}", begun.elapsed());
    drop(silent);
}

/// The thread that asks ends like the others, though it would have to ask again in a minute.
#[test]
fn after_the_end_nobody_is_asked_to_crawl_us() {
    let (site, write) = crawled(&["https://one.test"]);
    answer_of(write(&site)).ok();
    site.proxy.next().answer(200, "");
    let Site { world, pds, .. } = site;
    pds.close(Duration::from_secs(5)).unwrap();
    drop(pds);
    until("nobody has the server any more", || Arc::strong_count(&world.server) == 1);
}

/// The next process knows when the last one has asked, and waits until a minute is over.
#[test]
fn a_restart_has_nobody_asked_to_crawl_again() {
    let (site, write) = crawled(&["https://one.test"]);
    answer_of(write(&site)).ok();
    site.proxy.next().answer(200, "");
    until("the row is there", || row(&site.world, 0, b"l/").is_some());
    let next = Pds::new(site.world.server.clone());
    answer_of(write(&site)).ok();
    site.proxy.nobody_asks();
    next.close(Duration::from_secs(1)).ok();
}
