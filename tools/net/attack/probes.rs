//! One test for each thing that looked wrong while reading crates/http. Each says what should happen, so it fails while the bug is there.
//!
//!     rt --test --crate-name probes --extern http --extern http_wire tools/net/attack/probes.rs -o $S/out/probes
//!     on $S/out/probes --test-threads 2

mod kit;

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use http::*;
use kit::*;

const QUIET: Duration = Duration::from_millis(400);

fn count(text: &str, what: &str) -> usize {
    text.matches(what).count()
}

/// Asks for something small on new connections for a while, and gives the longest that it took.
fn slowest_hello(server: &Server, seconds: f32) -> Duration {
    let start = Instant::now();
    let mut slowest = Duration::ZERO;
    while start.elapsed().as_secs_f32() < seconds {
        let begin = Instant::now();
        let mut stream = server.connect();
        stream.write_all(b"GET /hello HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n").unwrap();
        let (answer, _) = read_for(&mut stream, Duration::from_secs(20));
        assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
        slowest = slowest.max(begin.elapsed());
        thread::sleep(Duration::from_millis(1));
    }
    slowest
}

// ---- One client who slows the others

/// `next_pair` looks for the `=` of each part through all of the query that follows.
#[test]
fn a_query_with_no_equals_signs() {
    let server = server(|_| {});
    let quiet = slowest_hello(&server, 0.5);
    let bad = format!("GET /hello?{}{} HTTP/1.1\r\nHost: a\r\n\r\n", "a&".repeat(1000), "b".repeat(17_900));
    let good = format!("GET /hello?{}{} HTTP/1.1\r\nHost: a\r\n\r\n", "a=&".repeat(1000), "b".repeat(16_900));
    let mut times = Vec::new();
    for request in [&good, &bad] {
        let mut stream = server.connect();
        let start = Instant::now();
        for _ in 0..50 {
            stream.write_all(request.as_bytes()).unwrap();
            let (mut got, mut buffer) = (Vec::new(), [0; 4096]);
            while !got.ends_with(b"hello") {
                let size = stream.read(&mut buffer).unwrap();
                assert!(size > 0);
                got.extend_from_slice(&buffer[..size]);
            }
        }
        times.push(start.elapsed() / 50);
    }
    println!("a head of 20 KB with a `=` in each part takes {:?}, and one with none {:?}", times[0], times[1]);
    // Eight clients at once
    let done = Arc::new(AtomicUsize::new(0));
    let clients: Vec<_> = (0..8).map(|_| {
        let (mut stream, bad, done) = (server.connect(), bad.clone(), done.clone());
        thread::spawn(move || {
            let mut out = stream.try_clone().unwrap();
            thread::spawn(move || while done.load(SeqCst) == 0 && out.write_all(bad.as_bytes()).is_ok() {});
            let mut buffer = [0; 4096];
            while stream.read(&mut buffer).unwrap_or(0) > 0 {}
        })
    }).collect();
    thread::sleep(Duration::from_millis(200));
    let loud = slowest_hello(&server, 3.0);
    done.store(1, SeqCst);
    println!("/hello took at most {quiet:?} alone, and {loud:?} beside 8 clients that send such heads");
    server.stop.stop();
    drop(clients);
    assert!(times[1] < times[0] * 5, "{times:?}");
}

// ---- Two answers to one request, and none

/// The answer has gone out, and the short body that should be read past never comes. The time limit then sends a 408.
#[test]
fn a_second_answer_when_the_time_is_up() {
    let server = server(|options| options.pause_ms = 1_000);
    let (answer, end) = server.ask(b"POST /refuse HTTP/1.1\r\nHost: a\r\nContent-Length: 10\r\n\r\n12345", Duration::from_secs(5));
    assert_eq!((count(&answer, "HTTP/1.1 "), end), (1, End::Closed), "{answer}");
}

/// The same where a proxy in front has sent the rest of the body and its next request by then.
#[test]
fn a_408_that_answers_the_next_request() {
    let server = server(|options| options.pause_ms = 1_000);
    let mut stream = server.connect();
    stream.write_all(b"POST /refuse?id=1 HTTP/1.1\r\nHost: a\r\nContent-Length: 10\r\n\r\n12345").unwrap();
    let mut seen = [0; 4096];
    let first = stream.read(&mut seen).unwrap();
    assert!(seen[..first].starts_with(b"HTTP/1.1 401 "));
    // Whatever comes now, comes before the next request was sent.
    let (early, _) = read_for(&mut stream, Duration::from_millis(3_000));
    assert_eq!(early, "", "an answer before its request");
}

/// 256 KiB is still "short", but the rest of the connection is lost.
#[test]
fn a_refused_body_of_just_256_kib() {
    let server = server(|_| {});
    for size in [262_143, 262_144] {
        let mut stream = server.connect();
        let mut bytes = format!("POST /refuse?id=1 HTTP/1.1\r\nHost: a\r\nContent-Length: {size}\r\n\r\n").into_bytes();
        bytes.resize(bytes.len() + size, b'x');
        bytes.extend_from_slice(b"GET /hello?id=2 HTTP/1.1\r\nHost: a\r\n\r\n");
        stream.write_all(&bytes).unwrap();
        let (answer, end) = read_for(&mut stream, QUIET);
        assert!(!answer.contains("Connection: close"));
        assert_eq!((count(&answer, "HTTP/1.1 "), end), (2, End::Quiet), "{size}: {answer}");
    }
}

#[test]
fn a_refused_head_request_has_no_body() {
    let server = server(|_| {});
    let (answer, _) = server.ask(b"HEAD /%zz HTTP/1.1\r\nHost: a\r\n\r\n", QUIET);
    assert!(answer.ends_with("\r\n\r\n"), "{answer}");
}

/// A 426 to a client that asked for a close, or to HTTP/1.0, doesn't say that the connection closes.
#[test]
fn a_426_says_that_it_closes() {
    let server = server(|_| {});
    let (answer, end) = server.ask(b"GET /events HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n", QUIET);
    assert!(answer.starts_with("HTTP/1.1 426 "));
    assert!(end != End::Closed || answer.to_lowercase().contains("close"), "{answer}");
}

/// The client has sent more than was read when the server closes. The reset that Linux then sends takes answers from a client
/// that hasn't read them yet, those of earlier requests too.
#[test]
fn answers_before_a_close_arrive() {
    let server = server(|_| {});
    let mut lost = Vec::new();
    for (what, last) in [("a client that asks for a close and sends on", "GET /hello HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n"),
        ("a stream that fails", "GET /stream?n=50000&fail=20000 HTTP/1.1\r\nHost: a\r\n\r\n")] {
        for _ in 0..20 {
            let mut stream = server.connect();
            let mut bytes = b"GET /bytes?n=200000 HTTP/1.1\r\nHost: a\r\n\r\n".to_vec();
            bytes.extend_from_slice(last.as_bytes());
            stream.write_all(&bytes).unwrap();
            thread::sleep(Duration::from_millis(1));
            let _ = stream.write_all(&vec![b'x'; 300_000]);
            thread::sleep(Duration::from_millis(30));
            let mut got = Vec::new();
            let _ = stream.read_to_end(&mut got);
            if got.len() < 200_000 {
                lost.push(format!("{what}: {} bytes of the first answer", got.len()));
            }
        }
    }
    println!("{} of 40 lost the first answer", lost.len());
    assert!(lost.is_empty(), "{:?}", &lost[..lost.len().min(4)]);
}

// ---- Memory

fn many(server: &Server, count: usize, request: &[u8]) -> Vec<TcpStream> {
    (0..count).map(|_| {
        let mut stream = server.connect();
        stream.write_all(request).unwrap();
        stream
    }).collect()
}

/// The room for a promised body counts as memory in use, so promises alone make the server refuse everyone.
#[test]
fn promises_of_bodies_refuse_everyone() {
    let server = server(|options| options.memory = 64 << 20);
    let before = resident();
    let kept = many(&server, 1_100, b"POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 65536\r\n\r\n");
    thread::sleep(Duration::from_millis(300));
    let (answer, _) = server.ask(b"GET /hello HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n", QUIET);
    println!("1100 clients that sent 60 bytes each and nothing more; memory grew by {} KiB", (resident().saturating_sub(before)) / 1024);
    drop(kept);
    assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
}

/// A pipe counts its bytes and not its pieces, and the loop's limit doesn't see pipes at all.
#[test]
fn memory_chunks_of_one_byte() {
    // An upstream that takes nothing, as any service that a client names may be
    let proxy = upstream(|_, _, _| thread::sleep(Duration::from_secs(60)));
    let server = server_with(proxy, ClientLimits::new(), |options| options.memory = 16 << 20);
    let mut request = b"POST /through?to=/x HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    request.extend(b"1\r\nx\r\n".repeat(3_000_000));
    let request = Arc::new(request);
    let before = resident();
    let sent = Arc::new(AtomicU64::new(0));
    let clients = 10;
    let kept: Vec<_> = (0..clients).map(|_| {
        let (mut stream, request, sent) = (server.connect(), request.clone(), sent.clone());
        stream.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
        thread::spawn(move || {
            let mut at = 0;
            while at < request.len() {
                match stream.write(&request[at..]) {
                    Ok(size) => at += size,
                    Err(_) => break,
                }
            }
            sent.fetch_add(at as u64, SeqCst);
            stream
        })
    }).collect();
    let kept: Vec<_> = kept.into_iter().map(|it| it.join().unwrap()).collect();
    let grown = resident().saturating_sub(before);
    println!("{clients} clients sent {} KiB in all, and memory grew by {} KiB", sent.load(SeqCst) / 1024, grown / 1024);
    let (answer, _) = server.ask(b"GET /hello HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n", QUIET);
    println!("the limit of 16 MiB was {}", if answer.contains(" 503 ") { "seen" } else { "not seen" });
    drop(kept);
    assert!(grown < 60 << 20);
}

/// Heads that wait for their bodies aren't counted either.
#[test]
fn memory_heads_that_wait() {
    let server = server(|options| options.memory = 16 << 20);
    let request = format!("POST /echo?{} HTTP/1.1\r\nHost: a\r\nContent-Length: 1\r\n\r\n", "ab=cd&".repeat(1000));
    let before = resident();
    let kept = many(&server, 1000, request.as_bytes());
    thread::sleep(Duration::from_millis(300));
    let grown = resident().saturating_sub(before);
    let (answer, _) = server.ask(b"GET /hello HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n", QUIET);
    println!("1000 heads of {} bytes, whose bodies don't come, hold {} KiB; the limit of 16 MiB was {}", request.len(), grown / 1024,
        if answer.contains(" 503 ") { "seen" } else { "not seen" });
    drop(kept);
    assert!(grown < 48 << 20 || answer.contains(" 503 "));
}

// ---- Sources and wakes

/// `Source::next` isn't to be called after `Wait` before a wake. A connection that lets others go first forgets that.
#[test]
fn a_source_that_waits_is_left_alone() {
    let server = server(|_| {});
    let mut stream = server.connect();
    // It waits after 1,050,000 bytes, when 60,000 of them aren't sent yet. That send passes the megabyte of one turn.
    stream.write_all(b"GET /stream?n=20000000&piece=30000&waits=35 HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n").unwrap();
    let mut total = 0;
    let mut buffer = vec![0; 1 << 20];
    loop {
        match stream.read(&mut buffer).unwrap() {
            0 => break,
            size => total += size,
        }
    }
    assert!(total > 20_000_000, "{total}");
    assert_eq!(server.handler.counts.uncalled.load(SeqCst), 0, "calls of `next` between `Wait` and the wake");
}

// ---- The client

/// A body that ends with its connection, and a reset instead of an end
#[test]
fn a_reset_is_no_end() {
    let proxy = upstream(|stream, _, _| {
        stream.write_all(b"HTTP/1.1 200 OK\r\n\r\nthe first half").unwrap();
        thread::sleep(Duration::from_millis(100));
        reset_on_close(stream);
        let there = unsafe { <TcpStream as std::os::fd::FromRawFd>::from_raw_fd(std::os::fd::AsRawFd::as_raw_fd(stream)) };
        drop(there);
        thread::park();
    });
    let server = server_with(proxy, ClientLimits::new(), |_| {});
    let (answer, _) = server.ask(b"GET /through?to=/x HTTP/1.1\r\nHost: a\r\n\r\n", Duration::from_secs(2));
    assert!(!answer.ends_with("0\r\n\r\n"), "a cut body was passed on as a whole one: {answer}");
}

/// A field that `Connection` names belongs to that connection alone.
#[test]
fn fields_that_connection_names() {
    let seen = Arc::new(Mutex::new(String::new()));
    let there = seen.clone();
    let proxy = upstream(move |stream, head, _| {
        *there.lock().unwrap() = head.to_string();
        stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: X-Hop\r\nX-Hop: 1\r\nContent-Length: 0\r\n\r\n").unwrap();
    });
    let server = server_with(proxy, ClientLimits::new(), |_| {});
    let (answer, _) = server.ask(b"GET /through?to=/x HTTP/1.1\r\nHost: a\r\nConnection: X-Secret\r\nX-Secret: 1\r\n\r\n", QUIET);
    let up = seen.lock().unwrap().clone();
    assert!(!up.contains("X-Secret") && !answer.contains("X-Hop"), "{up}{answer}");
}

/// A response that never ends, a byte at a time, has no limit in all.
#[test]
fn a_trickle_ends_some_time() {
    let proxy = upstream(|stream, _, _| {
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 60000\r\n\r\n").unwrap();
        while stream.write_all(b"x").is_ok() {
            thread::sleep(Duration::from_millis(700));
        }
    });
    let mut limits = ClientLimits::new();
    limits.pause_ms = 1_000;
    limits.head_ms = 1_000;
    let server = server_with(proxy, limits, |_| {});
    let (answer, end) = server.ask(b"GET /through?to=/x&gather=100000 HTTP/1.1\r\nHost: a\r\n\r\n", Duration::from_secs(12));
    assert!(end != End::Quiet || !answer.is_empty(), "12 s, with limits of 1 s for the head and for a pause");
}

/// Bytes that follow a response a little later, when the connection may be in use again. Every pool has this race
/// (`pool/main.go` counts it for another client): only bytes that are there before the next request goes out can be told apart.
#[test]
fn a_late_answer_to_nothing() {
    let mut early = 0;
    for (pause, think) in [(0, 0), (100, 0), (100, 1000), (0, 1000)] {
        let proxy = upstream(move |stream, _, _| {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
            thread::sleep(Duration::from_micros(pause));
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\npoison");
        });
        let server = server_with(proxy, ClientLimits::new(), |_| {});
        let mut wrong = 0;
        let mut stream = server.connect();
        let rounds = 2_000;
        for id in 0..rounds {
            stream.write_all(format!("GET /through?to=/{id} HTTP/1.1\r\nHost: a\r\n\r\n").as_bytes()).unwrap();
            let mut got = Vec::new();
            let mut buffer = [0; 4096];
            while !(got.ends_with(b"\r\n\r\nok") || got.ends_with(b"\r\n\r\npoison") || got.ends_with(b"\r\n\r\nBroken")) {
                let size = stream.read(&mut buffer).unwrap();
                assert!(size > 0);
                got.extend_from_slice(&buffer[..size]);
            }
            wrong += got.ends_with(b"poison") as usize;
            thread::sleep(Duration::from_micros(think));
        }
        println!("ours, {pause} us before the extra response, {think} us before the next request: {wrong} of {rounds} answers were for nobody");
        // With a pause it depends even more on how well the threads get their turns.
        if think > pause && pause == 0 {
            early += wrong;
        }
    }
    // A busy machine may hold the second write back for over a millisecond.
    assert!(early < 40, "{early}");
}

// ---- WebSockets

/// These codes may never stand in a frame, so 1002 is the answer to them.
#[test]
fn close_codes_that_may_not_be_sent() {
    let server = server(|_| {});
    let mut wrong = Vec::new();
    for code in [999u16, 1004, 1005, 1006, 1015, 1016, 2999, 5000, 65535] {
        let mut stream = server.connect();
        stream.write_all(format!("GET /events?n=10&waits=1&piece=1 HTTP/1.1\r\nHost: a\r\n{UPGRADE}\r\n").as_bytes()).unwrap();
        read_head(&mut stream).unwrap();
        stream.write_all(&frame(0x88, &code.to_be_bytes())).unwrap();
        let mut bytes = Vec::new();
        let _ = stream.read_to_end(&mut bytes);
        let answer = u16::from_be_bytes([bytes[bytes.len() - 2], bytes[bytes.len() - 1]]);
        // The source may have come to its own end first.
        if answer != 1002 && answer != 1008 {
            wrong.push((code, answer));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// The source has ended with a reason, and a slow reader is still taking what comes before it.
#[test]
fn a_slow_reader_gets_the_last_frames() {
    let server = server(|options| {
        options.ping_ms = 1_000;
        options.pong_ms = 60_000;
    });
    let stream = TcpStream::connect(server.address).unwrap();
    receive_little(&stream, 16_000);
    let mut stream = stream;
    stream.write_all(format!("GET /events?n=6000000&piece=60000 HTTP/1.1\r\nHost: a\r\n{UPGRADE}\r\n").as_bytes()).unwrap();
    let (mut total, mut last) = (0, Vec::new());
    let mut buffer = vec![0; 40_000];
    let start = Instant::now();
    let how = loop {
        match stream.read(&mut buffer) {
            Ok(0) => break "closed",
            Ok(size) => {
                total += size;
                last.extend_from_slice(&buffer[..size]);
                last.drain(..last.len().saturating_sub(10));
                thread::sleep(Duration::from_millis(12));
            }
            Err(_) => break "reset",
        }
    };
    println!("{total} bytes in {:?}, then {how}", start.elapsed());
    assert_eq!(last[2..], [0x03, 0xf0, b'e', b'n', b'o', b'u', b'g', b'h'][..], "no close frame at the end");
}

// ---- Locks

// ---- Stop

/// While the last requests are answered, new clients should be turned away and not left to wait.
#[test]
fn new_clients_during_the_grace() {
    let server = server(|options| options.grace_ms = 4_000);
    let mut busy = server.connect();
    busy.write_all(b"GET /later?ms=3000 HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    thread::sleep(Duration::from_millis(100));
    server.stop.stop();
    thread::sleep(Duration::from_millis(100));
    let start = Instant::now();
    if let Ok(mut stream) = TcpStream::connect(server.address) {
        let _ = stream.write_all(b"GET /hello HTTP/1.1\r\nHost: a\r\n\r\n");
        let (answer, end) = read_for(&mut stream, Duration::from_secs(8));
        assert!(start.elapsed() < Duration::from_millis(500), "waited {:?} for {end:?} {answer:?}", start.elapsed());
    }
}

// ---- A body whose last bytes fill the pipe

/// Keeps each body for a while before it reads it, as a handler that waits for its turn at a disk would.
struct Slow(Client);

impl Handler for Slow {
    fn admit(&self, _head: &Head) -> Admit {
        Admit::Stream
    }

    fn handle(&self, request: Request, reply: Reply) {
        let RequestBody::Stream(mut body) = request.body else { return };
        if request.head.path == "/through" {
            drop(body);
            let request = ClientRequest { method: Method::Get, url: "https://a/".into(), headers: Headers::new(), body: Body::Empty };
            let mut limits = ClientLimits::new();
            limits.pause_ms = 2_000;
            return self.0.send(request, limits, Box::new(move |result| match result {
                // The answer waits for something else first, such as a disk.
                Ok(response) => drop(thread::spawn(move || {
                    thread::sleep(Duration::from_millis(300));
                    reply.answer(response);
                })),
                Err(error) => reply.answer(Response::text(502, &format!("{error:?}"))),
            }));
        }
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(300));
            let mut size = 0;
            loop {
                match body.read() {
                    Ok(Some(bytes)) => size += bytes.len(),
                    Ok(None) => return reply.answer(Response::text(200, &format!("whole {size}"))),
                    Err(_) => return reply.answer(Response::text(400, &format!("cut {size}"))),
                }
            }
        });
    }
}

fn slow_server(proxy: std::net::SocketAddr) -> (std::net::SocketAddr, Stop) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let stop = Stop::new();
    let mut options = ServerOptions::new();
    options.stop = Some(stop.clone());
    options.pause_ms = 3_000;
    options.grace_ms = 100;
    thread::spawn(move || serve(listener, Arc::new(Slow(Client::new(proxy, &ClientOptions::new()))), &options));
    (address, stop)
}

#[test]
fn an_upload_whose_last_bytes_fill_the_pipe() {
    let (address, stop) = slow_server(nowhere());
    let mut wrong = Vec::new();
    for half_closes in [false, true] {
        for size in [100_000, 262_143, 262_144, 300_000, 327_000, 400_000, 1_000_000] {
            let mut stream = connect(address);
            let mut bytes = format!("POST /x HTTP/1.1\r\nHost: a\r\nContent-Length: {size}\r\n\r\n").into_bytes();
            bytes.resize(bytes.len() + size, b'x');
            stream.write_all(&bytes).unwrap();
            if half_closes {
                stream.shutdown(Shutdown::Write).unwrap();
            }
            let start = Instant::now();
            let mut got = Vec::new();
            let mut buffer = [0; 4096];
            while !got.ends_with(format!(" {size}").as_bytes()) {
                match stream.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(size) => got.extend_from_slice(&buffer[..size]),
                }
            }
            let answer = String::from_utf8_lossy(&got).rsplit("\r\n\r\n").next().unwrap().to_string();
            if answer != format!("whole {size}") {
                wrong.push(format!("{size}, half-closed {half_closes}: {answer:?} after {:.1?}", start.elapsed()));
            }
        }
    }
    stop.stop();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The other way: a response from upstream that is passed on a little later. The client then sends its next request.
#[test]
fn a_response_whose_last_bytes_fill_the_pipe() {
    let mut wrong = Vec::new();
    for size in [100_000, 262_143, 262_144, 300_000, 327_000, 400_000, 1_000_000] {
        let proxy = upstream(move |stream, _, _| {
            let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\n").as_bytes());
            let _ = stream.write_all(&vec![b'x'; size]);
        });
        let (address, stop) = slow_server(proxy);
        let mut stream = connect(address);
        stream.write_all(b"GET /through HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
        read_head(&mut stream).unwrap();
        let mut body = vec![0; size];
        stream.read_exact(&mut body).unwrap();
        // It has the whole answer. The next one should come after 0.3 s.
        let start = Instant::now();
        stream.write_all(b"GET /through HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
        let next = stream.read(&mut [0; 9]).unwrap_or(0);
        if next == 0 || start.elapsed() > Duration::from_millis(1_000) {
            wrong.push(format!("{size}: the next request got {next} bytes after {:.1?}", start.elapsed()));
        }
        stop.stop();
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The server has said its last word, and the client goes on. Each byte puts the end off by another 5 s.
#[test]
fn a_socket_that_goes_on_after_the_close() {
    let server = server(|_| {});
    for (name, more) in [("pings", frame(0x89, b"")), ("a byte of a frame that never ends", b"a".to_vec()), ("nothing", vec![])] {
        let mut stream = server.connect();
        write!(stream, "GET /events?n=0 HTTP/1.1\r\nHost: a\r\n{UPGRADE}\r\n").unwrap();
        let (answer, _) = read_for(&mut stream, Duration::from_millis(500));
        assert!(answer.ends_with("enough"), "{answer:?}");
        if name.starts_with("a byte") {
            stream.write_all(&[0x82, 0xff, 0, 0, 0, 0, 0, 1, 0, 0, 1, 2, 3, 4]).unwrap();
        }
        let begin = Instant::now();
        let mut end = End::Quiet;
        while end == End::Quiet && begin.elapsed() < Duration::from_secs(20) {
            let _ = stream.write_all(&more);
            end = read_for(&mut stream, Duration::from_millis(500)).1;
        }
        println!("{name}: {end:?} {:?} after the close frame", begin.elapsed());
        assert!(end != End::Quiet || name == "nothing", "with {name} it is kept for ever");
    }
}

/// `head_ms` is for the whole head, whatever comes in the meantime.
#[test]
fn a_response_head_that_never_ends() {
    for (name, first, more) in [("interim responses", "", "HTTP/1.1 103 X\r\nLink: a\r\n\r\n"), ("a head by the byte", "HTTP/1.1 200 OK\r\nX-A: ", "a"), ("a long 100", "HTTP/1.1 100 ", "a")] {
        let proxy = upstream(move |stream, _, _| {
            let _ = stream.write_all(first.as_bytes());
            while stream.write_all(more.as_bytes()).is_ok() {
                thread::sleep(Duration::from_millis(50));
            }
        });
        let mut limits = ClientLimits::new();
        (limits.head_ms, limits.pause_ms) = (1_000, 1_000);
        let server = server_with(proxy, limits, |_| {});
        let begin = Instant::now();
        let (answer, _) = server.ask(b"GET /through?to=/a HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n", Duration::from_secs(10));
        println!("{name}: {:?} after {:?}", answer.lines().last(), begin.elapsed());
        assert!(answer.starts_with("HTTP/1.1 502") && begin.elapsed() < Duration::from_secs(4), "{name}: {answer:?} after {:?}", begin.elapsed());
    }
}

/// A client that reads all the time, 32 KB a second, may not be taken for one that reads nothing. Linux says that a socket takes
/// more only when a third of what it holds is gone, and it holds up to 4 MB, so for `STALL` there may be no sign of the reading.
fn slow_but_steady(least: Option<i32>) {
    let server = server(|_| {});
    if let Some(bytes) = least {
        // Accepted connections have it from the listener.
        send_little(&server, bytes);
    }
    let mut stream = TcpStream::connect(server.address).unwrap();
    receive_little(&stream, 4096);
    stream.write_all(format!("GET /events?n=9000000&piece=9000 HTTP/1.1\r\nHost: a\r\n{UPGRADE}\r\n").as_bytes()).unwrap();
    let start = Instant::now();
    let (mut total, mut buffer) = (0, vec![0; 1600]);
    let sources = || server.handler.counts.sources.load(SeqCst);
    while start.elapsed() < Duration::from_secs(45) {
        if total < start.elapsed().as_millis() as usize * 32 {
            total += stream.read(&mut buffer).unwrap();
        } else {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(sources() == 1 || start.elapsed() < Duration::from_secs(1), "the server gave it up after {:?}; it had read {total} bytes", start.elapsed());
    }
    println!("still there after {:?} and {total} bytes", start.elapsed());
}

#[test]
fn a_slow_but_steady_reader() {
    slow_but_steady(None);
}

#[test]
fn a_slow_but_steady_reader_with_a_small_queue() {
    slow_but_steady(Some(128 * 1024));
}

/// A body of 20 MB: with a length, or as chunks of 300 KB whose end goes out with the last one, later, or with trailers.
fn write_20_mb(stream: &mut TcpStream, kind: usize, body: &[u8]) -> std::io::Result<()> {
    if kind == 0 {
        stream.write_all(b"Content-Length: 20000000\r\n\r\n")?;
        return stream.write_all(body);
    }
    let mut bytes = b"Transfer-Encoding: chunked\r\n\r\n".to_vec();
    for (index, piece) in body.chunks(300_000).enumerate() {
        bytes.extend_from_slice(if index > 0 { b"\r\n" } else { b"" });
        bytes.extend_from_slice(format!("{:x}\r\n", piece.len()).as_bytes());
        bytes.extend_from_slice(piece);
    }
    if kind == 2 {
        stream.write_all(&bytes)?;
        thread::sleep(Duration::from_millis(5));
        bytes.clear();
    }
    bytes.extend_from_slice(if kind == 3 { b"\r\n0\r\nX-Sum: 1\r\nX-More: 2\r\n\r\n" } else { b"\r\n0\r\n\r\n" });
    stream.write_all(&bytes)
}

/// By chance, too, a long upload ended just as the pipe was full: 7 of 100.
#[test]
fn uploads_of_20_mb() {
    let server = server(|options| options.pause_ms = 3_000);
    let body = vec![b'x'; 20_000_000];
    let want = format!("20000000 {}", sum(&body, 0));
    let next = AtomicUsize::new(0);
    let failed = [const { AtomicUsize::new(0) }; 4];
    thread::scope(|scope| for _ in 0..2 {
        scope.spawn(|| loop {
            let index = next.fetch_add(1, SeqCst);
            // 200 with a length, and 100 of each other kind
            let kind = [0, 1, 0, 2, 3][index % 5];
            if index >= 500 {
                return;
            }
            let mut stream = server.connect();
            stream.write_all(b"POST /upload HTTP/1.1\r\nHost: a\r\nConnection: close\r\n").unwrap();
            let _ = write_20_mb(&mut stream, kind, &body);
            let (answer, _) = read_for(&mut stream, Duration::from_secs(8));
            failed[kind].fetch_add(!answer.ends_with(&want) as usize, SeqCst);
        });
    });
    assert_eq!(failed.map(|it| it.into_inner()), [0; 4], "failed, of 200 with a length and 100 of each kind of chunks");
}
