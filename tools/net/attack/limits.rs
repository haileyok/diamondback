//! Many idle clients, slow ones of every kind, the connection limit, and `Stop` in the middle of everything.
//!
//!     rt --test --crate-name limits --extern http tools/net/attack/limits.rs -o $S/out/limits
//!     on $S/out/limits --exact --nocapture NAME        each in a process of its own

extern crate linux_shim;
mod kit;

use std::collections::HashSet;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::thread;
use std::time::{Duration, Instant};

use http::*;
use kit::*;

/// Hundredths of a second that this process has used
fn cpu() -> u64 {
    let text = std::fs::read_to_string("/proc/self/stat").unwrap();
    text.rsplit(") ").next().unwrap().split(' ').skip(11).take(2).filter_map(|it| it.parse::<u64>().ok()).sum()
}

/// The middle and the slowest of many `/hello`, one after the other on a new connection each
fn hellos(server: &Server, count: usize) -> (Duration, Duration) {
    let mut times: Vec<Duration> = (0..count).map(|_| {
        let begin = Instant::now();
        let (answer, _) = server.ask(b"GET /hello HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n", Duration::from_secs(10));
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer:?}");
        begin.elapsed()
    }).collect();
    times.sort();
    (times[count / 2], times[count - 1])
}

#[test]
fn idle_20000() {
    let server = server(|_| {});
    println!("/hello with nobody else: {:?}", hellos(&server, 300));
    let (before, open) = (resident(), descriptors());
    let start = Instant::now();
    let mut clients: Vec<TcpStream> = (0..20_000).map(|index| {
        let mut client = connect(server.address);
        // Half of them have had an answer, and the others have sent nothing or half a head.
        match index % 4 {
            0 | 1 => client.write_all(b"GET /hello HTTP/1.1\r\nHost: a\r\n\r\n").unwrap(),
            2 => client.write_all(b"GET /hello HTTP/1.1\r\nHos").unwrap(),
            _ => {}
        }
        client
    }).collect();
    for client in clients.iter_mut().step_by(4) {
        let mut answer = [0; 300];
        assert!(client.read(&mut answer).unwrap() > 0);
    }
    println!("20000 connected in {:?}, {} bytes of memory each, {} descriptors", start.elapsed(), (resident().saturating_sub(before)) / 20_000, descriptors() - open);
    println!("/hello beside them: {:?}", hellos(&server, 300));
    let used = cpu();
    thread::sleep(Duration::from_secs(5));
    println!("{} hundredths of a second of CPU in 5 s", cpu() - used);
    let start = Instant::now();
    drop(clients);
    assert!(eventually("the descriptors are back", 20, || descriptors() <= open + 1));
    println!("all closed after {:?}; /hello after that: {:?}", start.elapsed(), hellos(&server, 300));
}

/// What a slow client does: what it sends first, what it then sends again and again, and how much it reads each time.
struct Slow {
    name: &'static str,
    first: Vec<u8>,
    then: &'static [u8],
    reads: usize,
    /// The server may take so many seconds.
    most: u64,
}

#[test]
fn slow_clients() {
    let server = server(|options| {
        options.head_ms = 2_000;
        options.idle_ms = 2_000;
        options.pause_ms = 2_000;
        options.ping_ms = 1_000;
        options.pong_ms = 3_000;
        options.bytes_per_second = 100_000;
    });
    let get = |path: &str| format!("GET {path} HTTP/1.1\r\nHost: a\r\n\r\n").into_bytes();
    let post = |path: &str, fields: &str| format!("POST {path} HTTP/1.1\r\nHost: a\r\n{fields}\r\n").into_bytes();
    let events = |n: usize| format!("GET /events?n={n}&piece=9000 HTTP/1.1\r\nHost: a\r\n{UPGRADE}\r\n").into_bytes();
    let chunked = "Transfer-Encoding: chunked\r\n";
    // 600,000 bytes are allowed 2 + 6 s, and 100,000 are allowed 2 + 1 s. Whoever goes on sending after the answer is thrown out 30 s after it.
    let kinds = vec![
        Slow { name: "nothing at all", first: vec![], then: b"", reads: 100, most: 9 },
        Slow { name: "a head by the byte", first: b"GET /hello HTTP/1.1\r\nX-A: ".to_vec(), then: b"a", reads: 100, most: 42 },
        Slow { name: "empty lines before a head", first: vec![], then: b"\r\n", reads: 100, most: 42 },
        Slow { name: "a gathered body by the byte", first: post("/echo", "Content-Length: 100000\r\n"), then: b"a", reads: 100, most: 42 },
        Slow { name: "a streamed body by the byte", first: post("/upload", "Content-Length: 100000\r\n"), then: b"a", reads: 100, most: 11 },
        Slow { name: "a refused body by the byte", first: post("/refuse", "Content-Length: 1000\r\n"), then: b"a", reads: 100, most: 42 },
        Slow { name: "a dropped body by the byte", first: post("/drop", "Content-Length: 1000\r\n"), then: b"a", reads: 100, most: 42 },
        Slow { name: "chunks of a byte", first: post("/upload", chunked), then: b"1\r\na\r\n", reads: 100, most: 11 },
        Slow { name: "chunks of a byte, gathered", first: post("/echo", chunked), then: b"1\r\na\r\n", reads: 100, most: 42 },
        Slow { name: "an endless extension", first: [post("/echo", chunked), b"1;".to_vec()].concat(), then: b"a", reads: 100, most: 42 },
        Slow { name: "endless trailers", first: [post("/echo", chunked), b"0\r\n".to_vec()].concat(), then: b"X-A: 1\r\n", reads: 100, most: 42 },
        Slow { name: "endless trailers of a stream", first: [post("/upload", chunked), b"0\r\n".to_vec()].concat(), then: b"X-A: 1\r\n", reads: 100, most: 11 },
        Slow { name: "reads nothing of bytes", first: get("/bytes?n=600000"), then: b"", reads: 0, most: 15 },
        Slow { name: "reads bytes slowly", first: get("/bytes?n=600000"), then: b"", reads: 1000, most: 15 },
        Slow { name: "reads a file slowly", first: get("/file?n=600000"), then: b"", reads: 1000, most: 15 },
        Slow { name: "reads a stream slowly", first: get("/stream?n=600000"), then: b"", reads: 1000, most: 15 },
        Slow { name: "reads nothing of 300 answers", first: get("/bytes?n=9000").repeat(300), then: b"", reads: 0, most: 15 },
        Slow { name: "a request each time", first: vec![], then: b"GET /bytes?n=5000 HTTP/1.1\r\nHost: a\r\n\r\n", reads: 1000, most: 99 },
        Slow { name: "a WebSocket that says nothing", first: events(100), then: b"", reads: 9000, most: 11 },
        Slow { name: "a WebSocket that reads nothing", first: events(6_000_000), then: b"", reads: 0, most: 36 },
        Slow { name: "a WebSocket that reads slowly", first: events(6_000_000), then: b"", reads: 1000, most: 99 },
        Slow { name: "a frame by the byte", first: [events(0), vec![0x82, 0xff, 0, 0, 0, 0, 0, 1, 0, 0, 1, 2, 3, 4]].concat(), then: b"a", reads: 100, most: 36 },
    ];
    let each = 20;
    let port = server.address.port();
    // Those that were held once and aren't any more
    let gone = Arc::new(Mutex::new(HashSet::<u16>::new()));
    let before = resident();
    let start = Instant::now();
    let threads: Vec<_> = kinds.into_iter().map(|kind| {
        let mut clients: Vec<Option<TcpStream>> = (0..each).map(|_| {
            let stream = TcpStream::connect(server.address).unwrap();
            receive_little(&stream, 5_000);
            stream.set_nonblocking(true).unwrap();
            let _ = (&stream).write(&kind.first);
            Some(stream)
        }).collect();
        let gone = gone.clone();
        thread::spawn(move || {
            let mut ends = Vec::new();
            let begin = Instant::now();
            let mut last = Vec::new();
            while clients.iter().any(Option::is_some) && begin.elapsed() < Duration::from_secs(kind.most.min(45)) {
                for client in &mut clients {
                    let Some(stream) = client else { continue };
                    let _ = stream.write(kind.then);
                    let mut buffer = vec![0; kind.reads];
                    if let (true, Ok(size)) = (kind.reads > 0, stream.read(&mut buffer)) {
                        if size > 0 {
                            last = buffer[..size].to_vec();
                        }
                    }
                    if gone.lock().unwrap().contains(&stream.local_addr().unwrap().port()) {
                        ends.push(begin.elapsed());
                        *client = None;
                    }
                }
                thread::sleep(Duration::from_millis(50));
            }
            let left = clients.iter().flatten().count();
            let last = String::from_utf8_lossy(&last[..last.len().min(40)]).into_owned();
            let line = match (ends.first(), ends.last()) {
                (Some(first), Some(last_end)) => format!("{:32} closed after {:.1} to {:.1} s, {left} still open; last: {last:?}", kind.name, first.as_secs_f32(), last_end.as_secs_f32()),
                _ => format!("{:32} never closed in {} s; last: {last:?}", kind.name, kind.most.min(45)),
            };
            (line, left > 0 && kind.most < 99)
        })
    }).collect();
    let mut slowest = Duration::ZERO;
    let mut most = 0;
    let mut held_before = held_by(port);
    println!("{} connections are held at first", held_before.len());
    while !threads.iter().all(|it| it.is_finished()) {
        slowest = slowest.max(hellos(&server, 5).1);
        let held = held_by(port);
        gone.lock().unwrap().extend(held_before.difference(&held));
        held_before = held;
        most = most.max(resident());
        thread::sleep(Duration::from_millis(100));
    }
    let mut is_wrong = false;
    for thread in threads {
        let (line, is_left) = thread.join().unwrap();
        println!("{line}");
        is_wrong |= is_left;
    }
    println!("{:?} in all; the slowest /hello {slowest:?}; {} MiB more at most", start.elapsed(), (most.max(before) - before) >> 20);
    let counts = &server.handler.counts;
    assert!(eventually("the sources are gone", 10, || counts.sources.load(SeqCst) == 0));
    assert!(!is_wrong, "a slow client outlived its limit");
}

/// A client that looks for the answer only when it has sent all, or can't send any more. `each` is what it sends in a second.
struct Late {
    name: &'static str,
    head: String,
    each: Vec<u8>,
    seconds: u32,
    /// Between which seconds its connection may break. `None`: it sends all, and then reads its answer.
    breaks: Option<(u32, u32)>,
}

/// How long a refused body may go on coming. The server's clock is 10 times faster here, and all seconds are the server's.
#[test]
fn refused_bodies() {
    let second = Duration::from_millis(100);
    linux_shim::run_faster(10);
    let server = server(|_| {});
    let post = |path: &str, field: &str| format!("POST {path} HTTP/1.1\r\nHost: a\r\n{field}\r\n\r\n");
    // A refused one just before leaves nothing to those in chunks.
    let short = post("/unwanted", "Content-Length: 5") + "hello";
    let chunked = "Transfer-Encoding: chunked";
    let (bytes, chunk) = (vec![b'x'; 9_000], [b"2328\r\n".to_vec(), vec![b'x'; 9_000], b"\r\n".to_vec()].concat());
    let kinds = vec![
        Late { name: "1.9 MB at 9 KB/s", head: post("/unwanted?max=2000000", "Content-Length: 1900000"), each: bytes.clone(), seconds: 211, breaks: None },
        Late { name: "1.5 MB at 25 KB/s", head: post("/unwanted?max=2000000", "Content-Length: 1500000"), each: vec![b'x'; 25_000], seconds: 60, breaks: None },
        // 300 s, and 18 for what it has announced. What comes doesn't count.
        Late { name: "more than it has announced", head: post("/unwanted?max=2000000", "Content-Length: 300000"), each: bytes.clone(), seconds: 400, breaks: Some((310, 380)) },
        Late { name: "chunks", head: short.clone() + &post("/unwanted?max=2000000", chunked), each: chunk, seconds: 400, breaks: Some((28, 90)) },
        Late { name: "a byte too long", head: post("/unwanted?max=1899999", "Content-Length: 1900000"), each: bytes.clone(), seconds: 211, breaks: Some((28, 90)) },
        Late { name: "a byte too long for one that was wanted", head: post("/echo?max=1899999", "Content-Length: 1900000"), each: bytes.clone(), seconds: 211, breaks: Some((28, 90)) },
        Late { name: "nobody says how long it might have been", head: post("/refuse", "Content-Length: 1900000"), each: bytes.clone(), seconds: 211, breaks: Some((28, 90)) },
    ];
    let threads: Vec<_> = kinds.into_iter().map(|kind| {
        let mut stream = connect(server.address);
        thread::spawn(move || {
            stream.write_all(kind.head.as_bytes()).unwrap();
            let begin = Instant::now();
            let broke = (0..kind.seconds).find(|at| {
                thread::sleep((begin + second * *at).saturating_duration_since(Instant::now()));
                stream.write_all(&kind.each).is_err()
            });
            // By the clock: on a busy machine this may be behind with what it sends.
            let after = broke.map(|_| begin.elapsed().as_millis() as u32 / second.as_millis() as u32);
            let answer = read_head(&mut stream).unwrap_or_default();
            println!("{:42} broke after {after:?} s; then {:?}", kind.name, answer.lines().next());
            match (after, kind.breaks) {
                (None, None) => answer.starts_with("HTTP/1.1 401 "),
                (Some(after), Some((from, to))) => from <= after && after <= to,
                _ => false,
            }
        })
    }).collect();
    // They announce 5 MB, and nothing comes. After 30 s the one that is refused is gone, and the one that is wanted isn't.
    let mut silent = ["/unwanted", "/echo"].map(|path| {
        let mut stream = connect(server.address);
        stream.write_all(post(&format!("{path}?max=5000000"), "Content-Length: 5000000").as_bytes()).unwrap();
        stream
    });
    thread::sleep(second * 30);
    // The first byte to a closed connection is answered by a reset, and the next one fails.
    let is_gone = silent.each_mut().map(|stream| {
        let _ = stream.write_all(b"x");
        thread::sleep(Duration::from_millis(50));
        stream.write_all(b"x").is_err()
    });
    let are_right: Vec<bool> = threads.into_iter().map(|it| it.join().unwrap()).collect();
    drop((silent, server));
    linux_shim::run_faster(1);
    assert_eq!(is_gone, [true, false], "a silent body that is refused, and one that is wanted");
    assert!(are_right.iter().all(|it| *it), "{are_right:?}");
}

/// Whoever is refused may stay for minutes, but not in the place of somebody who isn't: of 7 slow clients, the 3 that were refused go first when others come.
#[test]
fn refused_bodies_make_room_first() {
    let server = server(|options| options.connections = 8);
    let send = |path: &str| {
        let mut stream = connect(server.address);
        write!(stream, "POST {path}?max=2000000 HTTP/1.1\r\nHost: a\r\nContent-Length: 1900000\r\n\r\n").unwrap();
        stream
    };
    // The wanted ones are the slower ones, and were here first.
    let mut wanted: Vec<_> = (0..4).map(|_| send("/echo")).collect();
    let mut refused: Vec<_> = (0..3).map(|_| send("/unwanted")).collect();
    let mut go_on = |seconds: u32| {
        for _ in 0..seconds * 4 {
            wanted.iter_mut().for_each(|it| { let _ = it.write_all(b"x"); });
            refused.iter_mut().for_each(|it| { let _ = it.write_all(&[b'x'; 5_000]); });
            thread::sleep(Duration::from_millis(250));
        }
        [&mut wanted, &mut refused].map(|all| all.iter_mut().filter_map(|it| it.write_all(b"x").ok()).count())
    };
    assert_eq!(go_on(3), [4, 3]);
    let mut new = Vec::new();
    for left in [[4, 2], [4, 1], [4, 0], [3, 0]] {
        // It has its place for as long as this takes.
        let mut stream = connect(server.address);
        stream.write_all(b"GET /later?ms=20000 HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
        new.push(stream);
        assert_eq!(go_on(2), left, "after {} new ones", new.len());
    }
}

/// The ports of the clients whose connections the server hasn't closed. A client that doesn't read can't see that itself, since
/// the close comes after the bytes.
fn held_by(server: u16) -> HashSet<u16> {
    let out = std::process::Command::new("ss").args(["-Htne", &format!("sport = :{server}")]).output().unwrap();
    String::from_utf8(out.stdout).unwrap().lines()
        // Without a process it has no inode.
        .filter(|line| line.contains(" ino:") && !line.contains(" ino:0 "))
        .filter_map(|line| line.split_whitespace().nth(4)?.rsplit(':').next()?.parse().ok())
        .collect()
}

/// Idle clients up to the limit. A new one waits until the first of them runs into `idle_ms`.
#[test]
fn idle_clients_at_the_limit() {
    let server = server(|options| {
        options.connections = 100;
        options.idle_ms = 4_000;
    });
    let mut idle: Vec<TcpStream> = (0..100).map(|_| server.connect()).collect();
    for client in &mut idle {
        client.write_all(b"GET /hello HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
        assert!(client.read(&mut [0; 500]).unwrap() > 0);
    }
    let begin = Instant::now();
    let (answer, end) = server.ask(b"GET /hello HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n", Duration::from_secs(10));
    println!("one more client: {:?}, {end:?} after {:?}", answer.get(..15), begin.elapsed());
    assert!(begin.elapsed() < Duration::from_millis(2_500), "one client that opens as many connections as are allowed keeps everyone out for `idle_ms`");
}

fn odd_upstream(stopped: Arc<AtomicBool>) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    thread::spawn(move || for (index, stream) in listener.incoming().enumerate() {
        let Ok(mut stream) = stream else { continue };
        let stopped = stopped.clone();
        thread::spawn(move || {
            stream.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
            let mut got = vec![0; 100_000];
            while !stopped.load(SeqCst) {
                match stream.read(&mut got) {
                    Ok(0) => return,
                    Ok(_) => {}
                    Err(_) => continue,
                }
                let out: &[u8] = match index % 4 {
                    0 => b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello",
                    1 => b"HTTP/1.1 200 OK\r\nContent-Length: 500000\r\n\r\nhe",
                    2 => b"",
                    _ => b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n",
                };
                if stream.write_all(out).is_err() {
                    return;
                }
            }
        });
    });
    address
}

/// Stops a server that has traffic of every kind, many times. `serve` has to end in time, and nothing may be left.
#[test]
fn stop_in_the_middle() {
    let rounds: u64 = std::env::var("ROUNDS").map_or(60, |it| it.parse().unwrap());
    let stopped = Arc::new(AtomicBool::new(false));
    let proxy = odd_upstream(stopped.clone());
    let (mut slowest, mut unanswered, mut sources, mut fetches, mut handled) = (Duration::ZERO, 0, 0, 0, 0);
    for round in 0..rounds {
        let grace = [1, 50, 300, 1_000][round as usize % 4];
        let server = server_with(proxy, ClientLimits { head_ms: 2_000, pause_ms: 2_000, whole_ms: None, gather: None }, |options| {
            options.loops = 1 + round as usize % 3;
            options.grace_ms = grace;
        });
        let is_over = Arc::new(AtomicBool::new(false));
        let answers = Arc::new(AtomicU64::new(0));
        let address = server.address;
        let clients: Vec<_> = (0..40u64).map(|index| {
            let (is_over, answers) = (is_over.clone(), answers.clone());
            thread::spawn(move || {
                let mut turn = index;
                while !is_over.load(SeqCst) {
                    turn = turn.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(round * 40 + 12345);
                    let Ok(mut stream) = TcpStream::connect(address) else {
                        thread::sleep(Duration::from_millis(1));
                        continue;
                    };
                    stream.set_read_timeout(Some(Duration::from_millis(3_000))).unwrap();
                    let body = vec![b'x'; 300_000];
                    let post = |path: &str| [format!("POST {path} HTTP/1.1\r\nHost: a\r\nContent-Length: 300000\r\n\r\n").as_bytes(), &body].concat();
                    let get = |path: &str| format!("GET {path} HTTP/1.1\r\nHost: a\r\n\r\n").into_bytes();
                    let bytes = match (turn >> 32) % 12 {
                        0 => post("/upload"),
                        1 => post("/through?to=/a"),
                        2 => get("/through?to=/a"),
                        3 => get("/through?to=/a&gather=900000"),
                        4 => get("/stream?n=900000&piece=5000&waits=3"),
                        5 => format!("GET /events?n=900000&piece=5000&waits=3 HTTP/1.1\r\nHost: a\r\n{UPGRADE}\r\n").into_bytes(),
                        6 => get("/later?ms=20"),
                        7 => get("/grouped").repeat(5),
                        8 => get("/bytes?n=2000000"),
                        9 => post("/upload?ms=5"),
                        10 => get("/file?n=2000000"),
                        _ => post("/drop"),
                    };
                    let _ = stream.write_all(&bytes);
                    let mut buffer = vec![0; 50_000];
                    let begin = Instant::now();
                    while begin.elapsed() < Duration::from_millis(30 + (turn >> 40) % 100) {
                        match stream.read(&mut buffer) {
                            Ok(size) if size > 0 => drop(answers.fetch_add(1, SeqCst)),
                            _ => break,
                        }
                    }
                    if turn >> 50 & 1 == 0 {
                        let _ = stream.shutdown(Shutdown::Both);
                    }
                }
            })
        }).collect();
        thread::sleep(Duration::from_millis(40 + round * 37 % 160));
        let begin = Instant::now();
        server.stop.stop();
        let mut server = server;
        let thread = server.thread.take().unwrap();
        while !thread.is_finished() {
            if begin.elapsed() > Duration::from_millis(grace + 10_000) {
                println!("round {round}: `serve` hasn't ended {:?} after `stop`, with a grace of {grace} ms and {} loops", begin.elapsed(), 1 + round % 3);
                std::process::exit(1);
            }
            thread::sleep(Duration::from_millis(1));
        }
        let took = begin.elapsed();
        slowest = slowest.max(took.saturating_sub(Duration::from_millis(grace)));
        thread.join().unwrap().unwrap();
        is_over.store(true, SeqCst);
        for client in clients {
            client.join().unwrap();
        }
        let counts = server.handler.counts.clone();
        assert!(eventually("the sources are gone", 5, || counts.sources.load(SeqCst) == 0), "round {round}: {} sources left", counts.sources.load(SeqCst));
        assert!(eventually("the callbacks are done", 5, || counts.fetches.load(SeqCst) == 0), "round {round}: {} fetches left", counts.fetches.load(SeqCst));
        unanswered += counts.undone.load(SeqCst);
        sources += counts.sources_made.load(SeqCst);
        fetches += counts.fetches_made.load(SeqCst);
        handled += counts.handled.load(SeqCst);
    }
    stopped.store(true, SeqCst);
    println!("{rounds} stops, {handled} requests handled, {sources} sources, {fetches} fetches, {unanswered} callbacks never called; `serve` ended at most {slowest:?} after its grace");
    assert_eq!(unanswered, 0);
}
