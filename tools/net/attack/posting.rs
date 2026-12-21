//! Sends many small requests through the egress proxy as crates/server does, over the few connections that are kept, and tells of each that failed. For
//! posts/main.go, which has the proxy. Both compilers take it.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use http::*;

struct Shared {
    client: Client,
    is_over: AtomicBool,
    asked: AtomicU64,
    failed: AtomicU64,
    /// One line at a time.
    said: Mutex<()>,
}

fn random(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

fn say(shared: &Shared, line: &str) {
    let _one = shared.said.lock().unwrap();
    println!("{}", line);
}

/// `left` more requests, each sent by the callback of the one before, and then a word to the thread that waits.
fn ask(shared: Arc<Shared>, name: String, state: u64, left: u64, done: Sender<u64>) {
    let mut state = state;
    let id = format!("{}.{}", name, left);
    let kind = random(&mut state) % 6;
    if kind == 0 {
        return ask_aside(shared, name, state, left, done);
    }
    let is_post = kind > 1;
    let pause = if random(&mut state) % 4 == 0 { random(&mut state) % 2000 } else { 0 };
    let size = if is_post { 300 + random(&mut state) as usize % 700 } else { 0 };
    let mut headers = Headers::new();
    headers.add("Content-Type", "application/json");
    headers.set("Egress-Timeout-Ms", "10000");
    headers.set("Egress-Max-Body", "262144");
    headers.set("Egress-Redirects", "0");
    let request = ClientRequest {
        method: if is_post { Method::Post } else { Method::Get },
        url: format!("https://example.com/did:plc:abc?id={}&pause={}", id, pause),
        headers,
        body: if is_post { Body::Bytes(vec![b'x'; size]) } else { Body::Empty },
    };
    let limits = ClientLimits { head_ms: 12_000, pause_ms: 10_000, whole_ms: None, gather: Some(256 * 1024) };
    let began = Instant::now();
    let there = shared.clone();
    let answered = move |result: Result<Response, ClientError>| {
        shared.asked.fetch_add(1, SeqCst);
        let expected = format!("{} {}", size, id);
        let problem = match result {
            Ok(response) => match &response.body {
                Body::Bytes(bytes) if response.status == 200 && *bytes == expected.as_bytes() => None,
                Body::Bytes(bytes) => Some(format!("{} {:?}", response.status, String::from_utf8_lossy(bytes))),
                _ => Some(format!("{} without a body", response.status)),
            },
            Err(error) => Some(format!("{:?}", error)),
        };
        if let Some(problem) = problem {
            shared.failed.fetch_add(1, SeqCst);
            let kind = if is_post { "POST" } else { "GET" };
            say(&shared, &format!("WRONG: {} {} got {} after {} us, with {} left in its row", kind, id, problem, began.elapsed().as_micros(), left - 1));
        }
        if left > 1 {
            ask(shared, name, state, left - 1, done);
        } else {
            let _ = done.send(state);
        }
    };
    there.client.send(request, limits, Box::new(answered));
}

/// Something else that the server asks the proxy for between two sign-ups, over the same connections: names that don't exist, answers that are too long,
/// too slow or without a body. What counts is what that does to the posts, so of the answer itself only the status is looked at.
fn ask_aside(shared: Arc<Shared>, name: String, state: u64, left: u64, done: Sender<u64>) {
    let mut state = state;
    let mut most = "262144";
    let mut timeout = "3000";
    let mut redirects = "0";
    let size = random(&mut state) % 9_000;
    let is_rare = random(&mut state) % 20 == 0;
    // No status: the proxy cuts the answer, as it can't take back the head.
    let (url, status) = match random(&mut state) % 14 {
        0 => ("https://nobody.example.com/.well-known/atproto-did".to_string(), Some(502)),
        1 => ("https://inside.example.com/.well-known/did.json".to_string(), Some(502)),
        2 => ("http://egress/dns/txt?name=_atproto.example.com".to_string(), Some(200)),
        3 => ("http://egress/nothing".to_string(), Some(400)),
        4 => ("https://example.com/status?size=204".to_string(), Some(204)),
        5 => ("https://example.com/status?size=304".to_string(), Some(304)),
        6 => ("https://example.com/status?size=404".to_string(), Some(404)),
        7 => ("https://example.com/redirect?size=1".to_string(), Some(302)),
        8 => {
            redirects = "3";
            ("https://example.com/redirect?size=2".to_string(), Some(200))
        }
        9 => {
            most = "1000";
            ("https://example.com/counted?size=5000".to_string(), Some(502))
        }
        10 if is_rare => {
            most = "1000";
            ("https://example.com/chunked?size=5000".to_string(), None)
        }
        11 if is_rare => {
            timeout = "20";
            ("https://example.com/status?size=200&pause=60000".to_string(), Some(504))
        }
        10 | 12 => (format!("https://example.com/counted?size={}", size), Some(200)),
        _ => (format!("https://example.com/chunked?size={}", size), Some(200)),
    };
    let mut headers = Headers::new();
    headers.set("Egress-Timeout-Ms", timeout);
    headers.set("Egress-Max-Body", most);
    headers.set("Egress-Redirects", redirects);
    let request = ClientRequest { method: Method::Get, url: url.clone(), headers, body: Body::Empty };
    let limits = ClientLimits { head_ms: 5_000, pause_ms: 3_000, whole_ms: None, gather: Some(256 * 1024) };
    let there = shared.clone();
    let answered = move |result: Result<Response, ClientError>| {
        shared.asked.fetch_add(1, SeqCst);
        let got = match &result {
            Ok(response) => Some(response.status),
            Err(_) => None,
        };
        if got != status {
            shared.failed.fetch_add(1, SeqCst);
            say(&shared, &format!("WRONG: GET {} got {:?} and {:?}", url, got, result.err()));
        }
        if left > 1 {
            ask(shared, name, state, left - 1, done);
        } else {
            let _ = done.send(state);
        }
    };
    there.client.send(request, limits, Box::new(answered));
}

/// `threads` threads for `seconds` seconds. Each sends rows of requests, with pauses of up to a second between the rows.
pub fn post(proxy: u16, threads: u64, seconds: u64, seed: u64) -> bool {
    let shared = Arc::new(Shared {
        client: Client::new(([127, 0, 0, 1], proxy).into(), &ClientOptions::new()),
        is_over: AtomicBool::new(false),
        asked: AtomicU64::new(0),
        failed: AtomicU64::new(0),
        said: Mutex::new(()),
    });
    let mut all = Vec::new();
    for number in 0..threads {
        let shared = shared.clone();
        all.push(thread::spawn(move || {
            let mut state = (seed * 1000 + number + 1) * 0x9e37_79b9;
            let mut row = 0;
            while row == 0 || !shared.is_over.load(SeqCst) {
                row += 1;
                let (done, is_done) = channel();
                let left = 1 + random(&mut state) % 8;
                ask(shared.clone(), format!("{}.{}", number, row), state, left, done);
                state = match is_done.recv() {
                    Ok(state) => state,
                    Err(_) => {
                        shared.failed.fetch_add(1, SeqCst);
                        return say(&shared, "WRONG: a callback was dropped");
                    }
                };
                let pause = match random(&mut state) % 100 {
                    0 => random(&mut state) % 1_000_000,
                    1..=9 => random(&mut state) % 10_000,
                    10..=59 => random(&mut state) % 300,
                    _ => 0,
                };
                thread::sleep(Duration::from_micros(pause));
            }
        }));
    }
    thread::sleep(Duration::from_secs(seconds));
    shared.is_over.store(true, SeqCst);
    for one in all {
        if one.join().is_err() {
            shared.failed.fetch_add(1, SeqCst);
            say(&shared, "WRONG: a thread has died");
        }
    }
    let (asked, failed) = (shared.asked.load(SeqCst), shared.failed.load(SeqCst));
    println!("{} requests of {} threads, {} wrong", asked, threads, failed);
    // A thread asks a few hundred in a second. If each does less than one, something kept them from it.
    if asked < threads * seconds {
        println!("WRONG: that's less than there should be");
    }
    failed == 0 && asked >= threads * seconds
}

pub fn main_of(args: Vec<String>) {
    let number = |at: usize| args[at].parse::<u64>().unwrap();
    if !post(number(0) as u16, number(1), number(2), number(3)) {
        std::process::exit(1);
    }
}
