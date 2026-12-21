//! Many who need to know the same about an app at once, as when the server starts again. Through the driver, with an egress proxy of the test's own that answers when the test says so.

use super::proofs::Client;
use super::pushes::{self, PAR, URL, body, form, nonce, proof, push_from};
use super::signers::{APP, KEYS, NO_KEY, Signer, age, has_at, is_unsigned, list, papers, push_with, signature};
use crate::requests::{Sent, Site};
use crate::world::{Reply, World, reply};
use http::Answered;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

const PATIENCE: Duration = Duration::from_secs(20);
/// Where the app's own server is.
const HOME: &str = "203.0.113.7";

/// The egress proxy: what it is asked, and where the answer goes.
struct Egress(Receiver<(String, TcpStream)>);

impl Egress {
    #[track_caller]
    fn next(&self, url: &str) -> TcpStream {
        let (asked, stream) = self.0.recv_timeout(PATIENCE).unwrap_or_else(|_| panic!("nobody asks for {url}"));
        assert_eq!(asked, format!("GET {url}"));
        stream
    }

    #[track_caller]
    fn is_quiet(&self) {
        if let Ok((asked, _)) = self.0.recv_timeout(Duration::from_millis(50)) {
            panic!("one more: {asked}");
        }
    }
}

fn answer(mut stream: TcpStream, status: u16, text: &str) {
    write!(stream, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{text}", text.len()).unwrap();
}

fn start() -> (Site, Egress) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (sender, asked) = channel();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.unwrap());
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let mut line = first.clone();
            while !line.trim().is_empty() {
                line.clear();
                reader.read_line(&mut line).unwrap();
            }
            let words: Vec<&str> = first.split(' ').take(2).collect();
            if sender.send((words.join(" "), reader.into_inner())).is_err() {
                return;
            }
        }
    });
    let world = World::with(|config| {
        config.has_oauth = true;
        config.egress = address;
    });
    (Site::of(world), Egress(asked))
}

/// Somebody at the app's server begins to sign in. `by`: with this key.
fn begin(site: &Site, ip: &str, by: &Signer, nonce: &str) -> Receiver<Answered> {
    send(site, ip, &(body(APP) + "&" + &form(&signature(&by.sign()))), nonce)
}

fn send(site: &Site, ip: &str, text: &str, nonce: &str) -> Receiver<Answered> {
    let proof = proof(&Client::new(0), URL, Some(nonce));
    let sent = Sent::post(PAR, text.as_bytes()).header("Content-Type", "application/x-www-form-urlencoded").header("DPoP", &proof);
    site.begin(&sent.from(Some(ip)))
}

fn crowd(site: &Site, count: usize, by: &Signer) -> Vec<Receiver<Answered>> {
    let nonce = nonce(&site.world);
    (0..count).map(|_| begin(site, HOME, by, &nonce)).collect()
}

#[track_caller]
fn all(crowd: Vec<Receiver<Answered>>, is_right: impl Fn(Reply)) {
    let end = Instant::now() + PATIENCE;
    for one in crowd {
        match one.recv_timeout(end.saturating_duration_since(Instant::now())).expect("one is still waiting") {
            Answered::Response(response) => is_right(reply(response)),
            Answered::Upgrade(_) => panic!("a WebSocket"),
        }
    }
}

/// How many other apps this address may still make us look at. Then it may not for five minutes.
fn left(world: &World, ip: &str) -> usize {
    (0..99).take_while(|number| push_from(world, &body(&format!("https://x{number}.zz/c.json")), ip).status == 400).count()
}

/// The server has only just started, so it knows nothing about the app, and all who use it come at once.
#[test]
fn a_crowd_asks_once() {
    let (site, egress) = start();
    let key = Signer::new(0);
    let waiting = crowd(&site, 60, &key);
    let first = egress.next(APP);
    let unsigned = send(&site, HOME, &body(APP), &nonce(&site.world));
    egress.is_quiet();
    assert!(waiting.iter().all(|one| one.try_recv().is_err()));
    answer(first, 200, &papers(APP, Some(KEYS), &[]));
    let second = egress.next(KEYS);
    egress.is_quiet();
    // One who needn't know the keys hasn't waited for them.
    all(vec![unsigned], |reply| assert_eq!((reply.status, reply.at("error").as_str()), (400, "invalid_request")));
    // Whoever comes now knows the app, and waits for the keys.
    let later = crowd(&site, 5, &key);
    egress.is_quiet();
    answer(second, 200, &list(&[&key]));
    all(waiting, |reply| reply.ok_as(201));
    all(later, |reply| reply.ok_as(201));
    all(crowd(&site, 5, &key), |reply| reply.ok_as(201));
    egress.is_quiet();
    // Two of the twenty that one address has in five minutes are gone, and not 130.
    assert_eq!(left(&site.world, HOME), 18);
}

/// The app has a new key, and all of its people come with that one.
#[test]
fn a_crowd_looks_once_for_a_new_key() {
    let (site, egress) = start();
    let (old, new) = (Signer::new(0), Signer::new(1));
    age(&site.world, 61_000);
    has_at(&site.world, &[&old]);
    push_with(&site.world, &old.sign()).ok_as(201);
    let waiting = crowd(&site, 40, &new);
    let asked = egress.next(KEYS);
    // Whoever has the old key still needn't wait.
    all(crowd(&site, 3, &old), |reply| reply.ok_as(201));
    egress.is_quiet();
    assert!(waiting.iter().all(|one| one.try_recv().is_err()));
    answer(asked, 200, &list(&[&old, &new]));
    all(waiting, |reply| reply.ok_as(201));
    // And who has none of them hears that at once, without another question.
    let nobodys = Signer::named(0, "three");
    all(crowd(&site, 3, &nobodys), |reply| is_unsigned(&reply, NO_KEY));
    egress.is_quiet();
}

/// A set takes several questions, and whoever waits does so for the last of them.
#[test]
fn a_crowd_waits_for_a_set() {
    const SCOPE: &str = "atproto include:com.example.authFull";
    let (site, egress) = start();
    let nonce = nonce(&site.world);
    let text = body(pushes::APP).replace("scope=atproto", &form(&[("scope", SCOPE)]));
    let waiting: Vec<_> = (0..40).map(|_| send(&site, HOME, &text, &nonce)).collect();
    answer(egress.next(pushes::APP), 200, &pushes::papers(pushes::APP).replace("atproto transition:generic", SCOPE));
    answer(egress.next("http://egress/dns/txt?name=_lexicon.example.com"), 200, r#"{"records":["did=did:web:lexicons.zz"]}"#);
    let last = egress.next("https://lexicons.zz/.well-known/did.json");
    let later = send(&site, HOME, &text, &nonce);
    egress.is_quiet();
    assert!(waiting.iter().chain([&later]).all(|one| one.try_recv().is_err()));
    answer(last, 404, "{}");
    all(waiting.into_iter().chain([later]).collect(), |reply| assert_eq!((reply.status, reply.at("error").as_str()), (400, "invalid_scope")));
    egress.is_quiet();
    // The three questions count as one, beside that for the app.
    assert_eq!(left(&site.world, HOME), 18);
}

/// Nobody answers. All hear that, and nobody asks again for a minute.
#[test]
fn a_crowd_without_an_answer() {
    for is_there in [true, false] {
        let (site, egress) = start();
        let waiting = crowd(&site, 30, &Signer::new(0));
        let asked = egress.next(APP);
        egress.is_quiet();
        match is_there {
            true => answer(asked, 503, "{}"),
            false => drop(asked),
        }
        all(waiting, |reply| assert_eq!((reply.status, reply.at("error").as_str()), (400, "invalid_client_metadata")));
        egress.is_quiet();
        assert_eq!(left(&site.world, HOME), 19);
    }
}

/// One address can't take all places to wait, and a place is free again once somebody goes on.
#[test]
fn a_crowd_from_one_address_leaves_room() {
    let (site, egress) = start();
    let (key, nonce) = (Signer::new(0), nonce(&site.world));
    let begin = |ip: &str| begin(&site, ip, &key, &nonce);
    let first = begin(HOME);
    let asked = egress.next(APP);
    let waiting: Vec<_> = (0..150).map(|_| begin(HOME)).collect();
    for _ in 0..3 {
        all(vec![begin(HOME)], |reply| assert_eq!((reply.status, reply.at("error").as_str()), (503, "server_error")));
    }
    let other = begin("203.0.113.8");
    assert!(other.try_recv().is_err());
    // The first is in the log already.
    let line = site.world.server.refusals.line(Instant::now(), true).unwrap_or_default();
    assert!(line.ends_with(": 2 (no place among the requests to other servers)"), "{line}");
    // All of them wait again, now for the keys. So their places were free.
    answer(asked, 200, &papers(APP, Some(KEYS), &[]));
    answer(egress.next(KEYS), 200, &list(&[&key]));
    all(waiting.into_iter().chain([first, other]).collect(), |reply| reply.ok_as(201));
    egress.is_quiet();
}
