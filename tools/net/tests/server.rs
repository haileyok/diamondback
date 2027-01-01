//! crates/http under rustc, against real sockets on loopback.

#[path = "../attack/alone.rs"]
mod alone;
mod demo;

use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::fd::{AsRawFd, FromRawFd};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use demo::Demo;
use http::*;

/// Starts a server on a free port of loopback, on its own thread.
fn start(demo: Arc<Demo>, options: &ServerOptions) -> (SocketAddr, thread::JoinHandle<std::io::Result<()>>) {
    alone::go_alone();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let options = options.clone();
    (address, thread::spawn(move || serve(listener, demo, &options)))
}


struct Server {
    address: SocketAddr,
    demo: Arc<Demo>,
    stop: Stop,
    thread: Option<thread::JoinHandle<std::io::Result<()>>>,
}

/// A file of 3 MB, by a path that is good as long as this process runs. It has no name in the folder any more, so nothing is left of it, however the tests end.
fn large_file() -> std::path::PathBuf {
    static FILE: std::sync::OnceLock<std::fs::File> = std::sync::OnceLock::new();
    let file = FILE.get_or_init(|| {
        // Not after this process: in a box of its own it has the same number as another one in the next.
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
        let path = std::env::temp_dir().join(format!("net-file-{}", now.as_nanos()));
        std::fs::write(&path, (0..3_000_000u32).map(|it| (it / 7) as u8).collect::<Vec<u8>>()).unwrap();
        let file = std::fs::File::open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        file
    });
    format!("/proc/self/fd/{}", file.as_raw_fd()).into()
}

fn server_with(proxy: SocketAddr, change: impl FnOnce(&mut ServerOptions)) -> Server {
    server_and_client_with(proxy, &ClientOptions::new(), change)
}

fn server_and_client_with(proxy: SocketAddr, client: &ClientOptions, change: impl FnOnce(&mut ServerOptions)) -> Server {
    let mut demo = Demo::new(proxy, large_file());
    demo.client = Client::new(proxy, client);
    let demo = Arc::new(demo);
    let stop = Stop::new();
    let mut options = ServerOptions::new();
    options.stop = Some(stop.clone());
    change(&mut options);
    let (address, thread) = start(demo.clone(), &options);
    Server { address, demo, stop, thread: Some(thread) }
}

fn server() -> Server {
    server_with("127.0.0.1:1".parse().unwrap(), |_| {})
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.stop();
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap().unwrap();
        }
    }
}

fn connect(server: &Server) -> TcpStream {
    let stream = TcpStream::connect(server.address).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    stream.set_nodelay(true).unwrap();
    stream
}

/// Whatever comes until the server closes.
fn read_all(stream: &mut TcpStream) -> String {
    let mut bytes = Vec::new();
    match stream.read_to_end(&mut bytes) {
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::ConnectionReset => bytes.extend_from_slice(b"<reset>"),
        Err(error) => panic!("{error} after {:?}", String::from_utf8_lossy(&bytes)),
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn ask(server: &Server, request: &str) -> String {
    let mut stream = connect(server);
    stream.write_all(request.as_bytes()).unwrap();
    read_all(&mut stream)
}

fn read_head(stream: &mut TcpStream) -> String {
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        assert_eq!(stream.read(&mut byte).unwrap(), 1, "ended in {:?}", String::from_utf8_lossy(&head));
        head.push(byte[0]);
    }
    String::from_utf8(head).unwrap()
}

/// How many bytes a chunked body has, which ends without trailers.
fn read_chunks(stream: &mut TcpStream) -> usize {
    let mut total = 0;
    loop {
        let mut line = Vec::new();
        let mut byte = [0];
        while !line.ends_with(b"\r\n") {
            stream.read_exact(&mut byte).unwrap();
            line.push(byte[0]);
        }
        let size = usize::from_str_radix(std::str::from_utf8(&line).unwrap().trim(), 16).unwrap();
        stream.read_exact(&mut vec![0; size + 2]).unwrap();
        if size == 0 {
            return total;
        }
        total += size;
    }
}

/// One response with a `Content-Length`.
fn read_response(stream: &mut TcpStream) -> (String, Vec<u8>) {
    let head = read_head(stream);
    let length = head.lines().find_map(|it| it.strip_prefix("Content-Length: ")).map_or(0, |it| it.parse().unwrap());
    let mut body = vec![0; length];
    stream.read_exact(&mut body).unwrap();
    (head, body)
}

fn without_date(text: &str) -> String {
    text.split_inclusive("\r\n").filter(|it| !it.starts_with("Date: ")).collect()
}

const CLOSE: &str = "Host: a\r\nConnection: close\r\n\r\n";

#[test]
fn answers() {
    let server = server();
    assert_eq!(
        without_date(&ask(&server, &format!("GET /hello HTTP/1.1\r\n{CLOSE}"))),
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 19\r\nConnection: close\r\n\r\n{\"version\":\"0.4.0\"}"
    );
    assert_eq!(
        without_date(&ask(&server, &format!("HEAD /hello HTTP/1.1\r\n{CLOSE}"))),
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 19\r\nConnection: close\r\n\r\n"
    );
    // HTTP/1.0 closes unless it is asked not to.
    assert!(ask(&server, "GET /hello HTTP/1.0\r\n\r\n").ends_with("\r\nConnection: close\r\n\r\n{\"version\":\"0.4.0\"}"));
    let mut stream = connect(&server);
    for _ in 0..2 {
        stream.write_all(b"GET /hello HTTP/1.0\r\nConnection: keep-alive\r\n\r\n").unwrap();
        assert!(read_response(&mut stream).0.contains("\r\nConnection: keep-alive\r\n"));
    }
    // A stream has no length: chunks in HTTP/1.1, and up to the end in HTTP/1.0.
    let chunked = ask(&server, &format!("GET /stream?n=12000 HTTP/1.1\r\n{CLOSE}"));
    assert!(chunked.contains("\r\nTransfer-Encoding: chunked\r\n"));
    assert!(chunked.ends_with(&format!("\r\n\r\n2710\r\n{}\r\n7d0\r\n{}\r\n0\r\n\r\n", "s".repeat(10000), "s".repeat(2000))));
    let raw = ask(&server, "GET /stream?n=12000 HTTP/1.0\r\n\r\n");
    assert!(raw.ends_with(&format!("\r\n\r\n{}", "s".repeat(12000))) && !raw.contains("chunked"));
    // With a length it isn't chunked, and a source that ends early or late breaks off.
    let counted = ask(&server, &format!("GET /stream?n=12000&length=12000 HTTP/1.1\r\n{CLOSE}"));
    assert!(counted.contains("\r\nContent-Length: 12000\r\n") && counted.ends_with(&format!("\r\n\r\n{}", "s".repeat(12000))));
    for (n, length) in [(12000, 13000), (12000, 11000)] {
        let cut = ask(&server, &format!("GET /stream?n={n}&length={length} HTTP/1.1\r\n{CLOSE}"));
        assert_ne!(cut.split("\r\n\r\n").nth(1).unwrap().len(), length);
    }
    let failed = ask(&server, &format!("GET /stream?n=30000&fail=10000 HTTP/1.1\r\n{CLOSE}"));
    assert!(!failed.ends_with("0\r\n\r\n"));
    // Files, and what a handler never answers
    let file = std::fs::read(&server.demo.file).unwrap();
    let mut stream = connect(&server);
    stream.write_all(b"GET /file?offset=1000 HTTP/1.1\r\nHost: a\r\n\r\nGET /file?offset=5&n=2 HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    assert!(read_response(&mut stream).1 == file[1000..]);
    assert!(read_response(&mut stream).1 == file[5..7]);
    assert!(ask(&server, &format!("GET /ignore HTTP/1.1\r\n{CLOSE}")).starts_with("HTTP/1.1 500 Internal Server Error\r\n"));
    // A target as it was sent, and what it stands for. The reference reads all of a query, whatever is in it.
    let echo = ask(&server, &format!("GET /ech%6f?a=%2B+x&a=%zz+%41&%ff&&b% HTTP/1.1\r\n{CLOSE}"));
    assert!(echo.contains("\r\nEcho-Target: /ech%6f?a=%2B+x&a=%zz+%41&%ff&&b%\r\n") && echo.contains("\r\nEcho-Path: /echo\r\n"));
    assert!(echo.contains("\r\nEcho-Query: [(\"a\", \"+ x\"), (\"a\", \"%zz A\"), (\"\u{fffd}\", \"\"), (\"b%\", \"\")]\r\n"), "{echo}");
}

#[test]
fn refusals() {
    let server = server();
    for (request, status) in [
        ("GET / HTTP/1.1\r\n\r\n", "400 Bad Request"),
        ("GET / HTTP/1.1\nHost: a\n\n", "400 Bad Request"),
        ("GET / HTTP/1.1\r\nHost : a\r\n\r\n", "400 Bad Request"),
        ("GET / HTTP/3.0\r\nHost: a\r\n\r\n", "505 HTTP Version Not Supported"),
        ("GET /%zz HTTP/1.1\r\nHost: a\r\n\r\n", "400 Bad Request"),
        ("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 3\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n", "400 Bad Request"),
        ("POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: gzip\r\n\r\n", "501 Not Implemented"),
        ("POST / HTTP/1.1\r\nHost: a\r\nExpect: tea\r\n\r\n", "417 Expectation Failed"),
        ("POST /echo HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\nxyz\r\n", "400 Bad Request"),
        ("POST /echo?max=4 HTTP/1.1\r\nHost: a\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello", "413 Payload Too Large"),
        ("POST /echo?max=4 HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n", "413 Payload Too Large"),
    ] {
        let answer = ask(&server, request);
        assert!(answer.starts_with(&format!("HTTP/1.1 {status}\r\n")), "{request:?} got {answer:?}");
        assert!(answer.contains("\r\nConnection: close\r\n"), "{answer}");
        // One answer, although what follows might look like a request
        assert_eq!(answer.matches("HTTP/1.1 ").count(), 1);
    }
    let long = format!("GET / HTTP/1.1\r\nHost: a\r\nX: {}\r\n\r\n", "x".repeat(30_000));
    assert!(ask(&server, &long).starts_with("HTTP/1.1 431 "));
    assert_eq!(server.demo.handled.load(Ordering::SeqCst), 0);
}

/// A client that sends a lot that nobody wants still gets to read its answer.
#[test]
fn refusal_before_a_long_body() {
    let server = server();
    for length in ["Content-Length: 3000000", "Transfer-Encoding: chunked"] {
        let mut stream = connect(&server);
        stream.write_all(format!("POST /refuse HTTP/1.1\r\nHost: a\r\n{length}\r\n\r\n").as_bytes()).unwrap();
        for _ in 0..30 {
            if stream.write_all(&[b'1'; 100_000]).is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
        let answer = read_all(&mut stream);
        assert!(answer.starts_with("HTTP/1.1 401 ") && answer.ends_with("\r\n\r\nno"), "{answer:?}");
    }
    // A short one is read past, and the connection goes on.
    let mut stream = connect(&server);
    stream.write_all(format!("POST /refuse HTTP/1.1\r\nHost: a\r\nContent-Length: 50000\r\n\r\n{}", "1".repeat(50000)).as_bytes()).unwrap();
    assert!(read_response(&mut stream).0.starts_with("HTTP/1.1 401 "));
    stream.write_all(b"GET /hello HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    assert!(read_response(&mut stream).0.starts_with("HTTP/1.1 200 "));
}

/// The same bytes give the same answers, wherever they are cut.
#[test]
fn split_at_every_byte() {
    let server = server();
    let requests = "POST /echo?x=%41 HTTP/1.1\r\nHost: a\r\nContent-Length: 11\r\nX: y\r\n\r\nhello world\
        POST /echo HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n5;q\r\nhello\r\n6\r\n world\r\n0\r\nT: u\r\n\r\n\
        GET /echo HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n".as_bytes();
    let expected = without_date(&ask(&server, std::str::from_utf8(requests).unwrap()));
    assert_eq!(expected.matches("HTTP/1.1 200 OK").count(), 3, "{expected}");
    assert_eq!((expected.matches("Echo-Method: POST").count(), expected.matches("Echo-Method: GET").count()), (2, 1), "{expected}");
    let expected = &expected;
    let server = &server;
    thread::scope(|scope| {
        for part in 0..8 {
            scope.spawn(move || {
                for at in (1..requests.len()).filter(|at| at % 8 == part) {
                    // Also in three. Then the second piece comes to one that waits, and what it has too much, down to one byte, is left over from both.
                    for first in [0, at / 2, at - 1] {
                        let mut stream = connect(server);
                        for piece in [&requests[..first], &requests[first..at]] {
                            stream.write_all(piece).unwrap();
                            thread::sleep(Duration::from_millis(3));
                        }
                        stream.write_all(&requests[at..]).unwrap();
                        assert_eq!(&without_date(&read_all(&mut stream)), expected, "cut at {first} and {at}");
                    }
                }
            });
        }
    });
    let mut stream = connect(server);
    for byte in requests {
        stream.write_all(&[*byte]).unwrap();
    }
    assert_eq!(&without_date(&read_all(&mut stream)), expected);
    println!("{} cuts of 3 requests in two and twice as many in three, and byte by byte", requests.len() - 1);
}

#[test]
fn pipelined() {
    let server = server();
    let mut stream = connect(&server);
    let count = 5000;
    let mut out = stream.try_clone().unwrap();
    let writer = thread::spawn(move || {
        let mut requests = Vec::new();
        for index in 0..count {
            // Some are answered on another thread, so an answer could pass an earlier one.
            let path = if index % 7 == 0 { "/synced" } else { "/bytes" };
            requests.extend_from_slice(format!("GET {path}?n={} HTTP/1.1\r\nHost: a\r\n\r\n", index % 300).as_bytes());
        }
        out.write_all(&requests).unwrap();
    });
    let mut stream2 = std::io::BufReader::new(&mut stream);
    for index in 0..count {
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            assert!(std::io::BufRead::read_line(&mut stream2, &mut head).unwrap() > 0);
        }
        let length: usize = head.lines().find_map(|it| it.strip_prefix("Content-Length: ")).unwrap().parse().unwrap();
        assert_eq!(length, if index % 7 == 0 { 2 } else { index % 300 }, "answer {index}");
        std::io::copy(&mut stream2.by_ref().take(length as u64), &mut std::io::sink()).unwrap();
    }
    writer.join().unwrap();
    println!("{count} pipelined requests, answered in order");
}

#[test]
fn half_closed_client_gets_its_answer() {
    let server = server();
    let mut stream = connect(&server);
    stream.write_all(b"GET /later?ms=50 HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    stream.shutdown(Shutdown::Write).unwrap();
    assert!(read_all(&mut stream).ends_with("\r\n\r\nlater"));
}

#[test]
fn expect_continue() {
    let server = server();
    let mut stream = connect(&server);
    stream.write_all(b"POST /echo HTTP/1.1\r\nHost: a\r\nExpect: 100-continue\r\nContent-Length: 5\r\n\r\n").unwrap();
    let mut interim = [0; 25];
    stream.read_exact(&mut interim).unwrap();
    assert_eq!(&interim, b"HTTP/1.1 100 Continue\r\n\r\n");
    stream.write_all(b"hello").unwrap();
    assert_eq!(read_response(&mut stream).1, b"hello");
    // One that is refused isn't asked for.
    stream.write_all(b"POST /echo?max=1 HTTP/1.1\r\nHost: a\r\nExpect: 100-continue\r\nContent-Length: 5\r\n\r\n").unwrap();
    assert!(read_all(&mut stream).starts_with("HTTP/1.1 413 "));
}

/// What `admit` leaves with a request is there for `handle` and `too_large`, for this request alone.
#[test]
fn a_note_goes_with_its_request() {
    let server = server();
    let mut stream = connect(&server);
    let bodies = [
        ("no body", "\r\n", ""),
        ("a length", "Content-Length: 5\r\n\r\n", "hello"),
        ("chunks", "Transfer-Encoding: chunked\r\n\r\n", "2\r\nhe\r\n3\r\nllo\r\n0\r\n\r\n"),
    ];
    let mut count = 0;
    // After each one there is one of which `admit` says nothing, on the same connection where that goes on.
    for path in ["/noted", "/noted-stream"] {
        for (name, start, body) in bodies {
            // The body is there with the head, or comes later.
            for wait in [0, 30] {
                count += 1;
                for (query, seen) in [(format!("?word=w{count}"), format!("Some(({}, \"w{count}\"))", 1 + count.to_string().len())), (String::new(), "None".to_string())] {
                    let head = format!("POST {path}{query} HTTP/1.1\r\nHost: a\r\n{start}");
                    if wait == 0 {
                        stream.write_all(format!("{head}{body}").as_bytes()).unwrap();
                    } else {
                        stream.write_all(head.as_bytes()).unwrap();
                        thread::sleep(Duration::from_millis(wait));
                        stream.write_all(body.as_bytes()).unwrap();
                    }
                    let (head, answer) = read_response(&mut stream);
                    assert_eq!(String::from_utf8_lossy(&answer), seen, "{path} with {name} after {wait} ms");
                    // As after a body in chunks that nobody has read
                    if head.contains("Connection: close") {
                        stream = connect(&server);
                    }
                }
            }
        }
    }
    // Both are there at once, so the second one's `admit` comes before anybody has read the first one's answer.
    stream.write_all(b"GET /noted?word=one HTTP/1.1\r\nHost: a\r\n\r\nGET /noted HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    assert_eq!(read_response(&mut stream).1, b"Some((3, \"one\"))");
    assert_eq!(read_response(&mut stream).1, b"None");
    // One that says how long it is, and one that turns out to be too long
    for (start, body) in [("Content-Length: 11\r\n", "hello world"), ("Transfer-Encoding: chunked\r\n", "6\r\nhello \r\n5\r\nworld\r\n0\r\n\r\n")] {
        for (query, seen) in [("&word=big", "Some(\"big\")"), ("", "None")] {
            let answer = ask(&server, &format!("POST /noted?max=10{query} HTTP/1.1\r\n{start}{CLOSE}{body}"));
            assert!(answer.starts_with("HTTP/1.1 413 ") && answer.contains(&format!("\r\n\r\n{seen}")), "{start}: {answer}");
        }
    }
}

/// A note is the client's memory as long as its request is here, and goes with it however that ends.
#[test]
fn a_note_counts_and_goes() {
    let server = server_with("127.0.0.1:1".parse().unwrap(), |options| options.client_memory = 1_000_000);
    // 400 kB each
    let send = |count: usize, path: &str, start: &[u8]| -> Vec<TcpStream> {
        let and = if path.contains('?') { '&' } else { '?' };
        (0..count).map(|_| {
            let mut stream = connect(&server);
            write!(stream, "POST {path}{and}word=xxxxxxxx&times=50000 HTTP/1.1\r\nHost: a\r\n").unwrap();
            stream.write_all(start).unwrap();
            stream
        }).collect()
    };
    type End = (&'static str, &'static str, &'static [u8], &'static [u8]);
    let ends: [End; 6] = [
        ("the client leaves while its body comes", "/noted", b"Transfer-Encoding: chunked\r\n\r\n5\r\nhel", b""),
        ("the body isn't one", "/noted", b"Transfer-Encoding: chunked\r\n\r\n5\r\nhel", b"lono chunk\r\n"),
        ("the body is too long", "/noted?max=10", b"Transfer-Encoding: chunked\r\n\r\n5\r\nhel", b"lo\r\n6\r\n world\r\n0\r\n\r\n"),
        ("the body ends", "/noted", b"Content-Length: 5\r\n\r\nhel", b"lo"),
        ("a handler has it", "/later?ms=200", b"\r\n", b""),
        ("a handler has it, and the client leaves", "/later?ms=200", b"\r\n", b""),
    ];
    for (name, path, start, rest) in ends {
        // There is room for two. If one of an earlier kind still counted, there wouldn't be.
        for _ in 0..2 {
            let mut kept = send(2, path, start);
            thread::sleep(Duration::from_millis(50));
            for stream in &mut kept {
                stream.write_all(rest).unwrap();
            }
            if name.contains("leaves") {
                kept.drain(..).for_each(reset);
                thread::sleep(Duration::from_millis(300));
            }
            for stream in &mut kept {
                let head = read_head(stream);
                assert_eq!(head.starts_with("HTTP/1.1 200 "), !name.starts_with("the body is"), "{name}: {head}");
            }
        }
    }
    // With a third one the client has too much, and the slowest ends.
    let mut kept = send(3, "/noted", b"Content-Length: 5\r\n\r\nhel");
    thread::sleep(Duration::from_millis(100));
    let ends = kept.iter_mut().filter_map(|stream| {
        stream.write_all(b"lo").ok()?;
        let mut first = [0; 12];
        stream.read_exact(&mut first).ok()?;
        (&first == b"HTTP/1.1 200").then_some(())
    }).count();
    assert_eq!(ends, 2, "notes of bodies that come don't count");
    // What a handler has can't be ended, so a large request of the same client is refused.
    let mut kept = send(3, "/later?ms=300", b"\r\n");
    let large = format!("POST /noted HTTP/1.1\r\nTransfer-Encoding: chunked\r\n{CLOSE}0\r\n\r\n");
    assert!(ask(&server, &large).starts_with("HTTP/1.1 429 "), "notes that a handler has don't count");
    for stream in &mut kept {
        assert!(read_head(stream).starts_with("HTTP/1.1 200 "));
    }
    assert!(ask(&server, &large).starts_with("HTTP/1.1 200 "));
}

fn resident() -> usize {
    let text = std::fs::read_to_string("/proc/self/statm").unwrap();
    text.split(' ').nth(1).unwrap().parse::<usize>().unwrap() * 4096
}

/// A client that doesn't read holds up nobody else, and doesn't make the server hold the whole answer.
#[test]
fn memory_slow_reader() {
    // What the other tests hold would count too.
    if !is_alone("memory_slow_reader") {
        return;
    }
    let server = server();
    let size = 400_000_000;
    let before = resident();
    let mut slow = connect(&server);
    slow.write_all(format!("GET /stream?n={size} HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
    thread::sleep(Duration::from_millis(300));
    let start = Instant::now();
    for _ in 0..100 {
        assert!(ask(&server, &format!("GET /hello HTTP/1.1\r\n{CLOSE}")).starts_with("HTTP/1.1 200 "));
    }
    let others = start.elapsed();
    let grown = resident().saturating_sub(before);
    let mut total = 0;
    let mut buffer = vec![0; 1 << 20];
    loop {
        match slow.read(&mut buffer).unwrap() {
            0 => break,
            got => total += got,
        }
    }
    assert!(total > size);
    assert!(grown < 64 << 20, "{grown}");
    println!("100 other requests took {others:?} beside a reader that waited, and memory grew by {} KiB", grown / 1024);
}

#[test]
fn uploads() {
    let server = server();
    let bytes: Vec<u8> = (0..20_000_000u32).map(|it| (it / 3) as u8).collect();
    let sum = bytes.iter().fold(0u64, |sum, &it| sum.wrapping_mul(31).wrapping_add(it as u64));
    let mut stream = connect(&server);
    stream.write_all(format!("POST /upload HTTP/1.1\r\nHost: a\r\nContent-Length: {}\r\n\r\n", bytes.len()).as_bytes()).unwrap();
    stream.write_all(&bytes).unwrap();
    assert_eq!(read_response(&mut stream).1, format!("{} {sum}", bytes.len()).as_bytes());
    // The same in chunks, on the same connection
    stream.write_all(b"POST /upload HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n").unwrap();
    for piece in bytes.chunks(777_777) {
        stream.write_all(format!("{:X}\r\n", piece.len()).as_bytes()).unwrap();
        stream.write_all(piece).unwrap();
        stream.write_all(b"\r\n").unwrap();
    }
    stream.write_all(b"0\r\n\r\n").unwrap();
    assert_eq!(read_response(&mut stream).1, format!("{} {sum}", bytes.len()).as_bytes());
    // One that is cut short is told apart from one that ended.
    let mut stream = connect(&server);
    stream.write_all(b"POST /upload HTTP/1.1\r\nHost: a\r\nContent-Length: 100\r\n\r\nabc").unwrap();
    thread::sleep(Duration::from_millis(30));
    drop(stream);
    let start = Instant::now();
    while server.demo.failed_reads.load(Ordering::SeqCst) == 0 {
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(1));
    }
    // A handler that drops the body: a short rest is read past, a long one ends the connection.
    let mut stream = connect(&server);
    for _ in 0..2 {
        stream.write_all(b"POST /drop HTTP/1.1\r\nHost: a\r\nContent-Length: 5\r\n\r\nhello").unwrap();
        assert_eq!(read_response(&mut stream).1, b"dropped");
    }
    stream.write_all(b"POST /drop HTTP/1.1\r\nHost: a\r\nContent-Length: 5000000\r\n\r\nhello").unwrap();
    assert!(read_all(&mut stream).ends_with("dropped"));
}

/// Whoever leaves a body unread answers before its end. If that ends the connection, the answer has to say so: a client that has sent all of the
/// body, into the buffers on the way, sends its next request there and would lose it.
#[test]
fn bodies_that_are_left_unread() {
    let server = server();
    for path in ["/drop", "/refuse"] {
        for size in [5, 200_000, 300_000, 3_000_000] {
            for is_chunked in [false, true] {
                let mut request = format!("POST {path} HTTP/1.1\r\nHost: a\r\n").into_bytes();
                if is_chunked {
                    request.extend_from_slice(format!("Transfer-Encoding: chunked\r\n\r\n{size:x}\r\n").as_bytes());
                } else {
                    request.extend_from_slice(format!("Content-Length: {size}\r\n\r\n").as_bytes());
                }
                request.resize(request.len() + size, b'x');
                if is_chunked {
                    request.extend_from_slice(b"\r\n0\r\n\r\n");
                }
                let mut stream = connect(&server);
                let mut there = stream.try_clone().unwrap();
                let sent = thread::spawn(move || there.write_all(&request).is_ok());
                let what = format!("{path} of {size}, chunked: {is_chunked}");
                let (head, _) = read_response(&mut stream);
                assert!(sent.join().unwrap(), "{what}");
                if head.contains("Connection: close\r\n") {
                    // A short one with a length is worth reading.
                    assert!(is_chunked || size > 256 * 1024, "{what}");
                    assert_eq!(read_all(&mut stream), "", "{what}");
                } else {
                    stream.write_all(format!("GET /hello HTTP/1.1\r\n{CLOSE}").as_bytes()).unwrap();
                    assert!(read_all(&mut stream).starts_with("HTTP/1.1 200 "), "{what}");
                }
            }
        }
    }
}

/// Whether it becomes true within so many seconds.
fn eventually(seconds: u64, mut is_so: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while !is_so() {
        if start.elapsed() > Duration::from_secs(seconds) {
            return false;
        }
        thread::sleep(Duration::from_millis(5));
    }
    true
}

/// How many bytes Linux still has for the server's end of a connection between these two ports.
fn unread_by_the_server(ports: [u16; 2]) -> usize {
    let [server, client] = ports.map(|it| format!(":{it:04X}"));
    let table = std::fs::read_to_string("/proc/net/tcp").unwrap();
    let fields = table.lines().map(|it| it.split_whitespace().collect::<Vec<_>>()).find(|it| it[1].ends_with(&server) && it[2].ends_with(&client));
    usize::from_str_radix(fields.unwrap()[4].split_once(':').unwrap().1, 16).unwrap()
}

/// What still comes of a body that its handler has dropped, or that was refused, is no request, though it looks like one.
#[test]
fn the_rest_of_a_body_is_no_request() {
    let server = server();
    let body = format!("{}GET /bytes?n=7 HTTP/1.1\r\nHost: a\r\n\r\n", "x".repeat(100));
    for path in ["/drop", "/refuse"] {
        for first in [0, 1, 100, 110, body.len() - 1] {
            let mut stream = connect(&server);
            stream.write_all(format!("POST {path} HTTP/1.1\r\nHost: a\r\nContent-Length: {}\r\n\r\n{}", body.len(), &body[..first]).as_bytes()).unwrap();
            let (head, _) = read_response(&mut stream);
            assert!(!head.contains("Connection: close"), "{path}: {head}");
            // By then the loop has mostly heard that nobody reads it. If not, this passes too.
            thread::sleep(Duration::from_millis(20));
            stream.write_all(format!("{}GET /hello HTTP/1.1\r\n{CLOSE}", &body[first..]).as_bytes()).unwrap();
            let rest = read_all(&mut stream);
            assert!(rest.matches("HTTP/1.1 ").count() == 1 && rest.ends_with("{\"version\":\"0.4.0\"}"), "{path} after {first} bytes: {rest}");
        }
    }
    // This one is dropped when 256 KiB of it wait for a reader, more than 64 KiB wait in Linux, and the connection waits for room.
    let request = format!("POST /hold-body HTTP/1.1\r\nHost: a\r\nContent-Length: {}\r\n\r\n{}{body}", 450_000 + body.len(), "x".repeat(450_000));
    let mut stream = connect(&server);
    stream.write_all(request.as_bytes()).unwrap();
    let ports = [server.address.port(), stream.local_addr().unwrap().port()];
    assert!(eventually(20, || request.len() - unread_by_the_server(ports) > 257 * 1024), "the server doesn't read on");
    let held = std::mem::take(&mut *server.demo.held.lock().unwrap());
    for (what, call) in held {
        call();
        if what == "drop" {
            // Now it reads the rest, which goes nowhere. Only then comes the answer, so that it isn't the answer that makes the loop forget the body.
            assert!(eventually(20, || unread_by_the_server(ports) == 0), "the server doesn't read the rest of a body that was dropped");
        }
    }
    stream.write_all(format!("GET /hello HTTP/1.1\r\n{CLOSE}").as_bytes()).unwrap();
    let all = read_all(&mut stream);
    assert!(all.contains("dropped") && all.matches("HTTP/1.1 ").count() == 2 && all.ends_with("{\"version\":\"0.4.0\"}"), "{all}");
}

/// HTTP/1.0 has no chunks, so an answer whose length nobody knew ends with its connection. A cut one must not look whole, so it ends by a reset.
#[test]
fn cut_answers_look_cut() {
    let server = server_with(proxy(), |options| options.pause_ms = 1_000);
    let get = |path: &str| ask(&server, &format!("GET {path} HTTP/1.0\r\n\r\n"));
    let whole = get("/stream?n=50000");
    assert!(whole.ends_with(&format!("\r\n\r\n{}", "s".repeat(50_000))), "{}", whole.len());
    assert!(get("/through?to=/chunks").ends_with("\r\n\r\nabcde"));
    // The source fails, and upstream's answer is cut.
    let cut = get("/stream?n=50000&fail=20000");
    assert!(cut.starts_with("HTTP/1.1 200 ") && cut.ends_with("<reset>"), "{}", cut.len());
    let cut = get("/through?to=/cut-chunks");
    assert!(cut.starts_with("HTTP/1.1 200 ") && cut.ends_with("<reset>"), "{cut}");
    // The client stalls for longer than it may.
    let mut stream = connect(&server);
    stream.write_all(b"GET /stream?n=50000000 HTTP/1.0\r\n\r\n").unwrap();
    thread::sleep(Duration::from_secs(5));
    let cut = read_all(&mut stream);
    assert!(cut.len() < 50_000_000 && cut.ends_with("<reset>"), "{}", cut.len());
    // One that has said that it sends no more, and gets all of it
    let mut stream = connect(&server);
    stream.write_all(b"GET /stream?n=3000000 HTTP/1.0\r\n\r\n").unwrap();
    stream.shutdown(Shutdown::Write).unwrap();
    assert!(read_all(&mut stream).ends_with(&"s".repeat(100_000)));
    // Too long for a chunk's size. It isn't left out: the body breaks off there.
    let cut = ask(&server, &format!("GET /hesitant?waits=2&last=2147483648 HTTP/1.1\r\n{CLOSE}"));
    assert!(cut.ends_with("\r\n\r\n1\r\nh\r\n1\r\nh\r\n"), "{cut}");
}

/// How long the source takes for a body isn't the client's fault: here 6 s for 60 bytes, and then the client leaves a long rest for 2.5 s. Were the
/// source's time counted, the limit would be over 5 s after the start, and the loop, which looks once a second, would close at 7 or 8 s. It is over at 11 s.
#[test]
fn a_slow_source_is_no_slow_client() {
    let server = server_with("127.0.0.1:1".parse().unwrap(), |options| {
        options.pause_ms = 5_000;
        options.bytes_per_second = 1 << 30;
    });
    let mut stream = connect(&server);
    stream.write_all(b"GET /hesitant?waits=60&last=30000000 HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    thread::sleep(Duration::from_millis(8_500));
    read_head(&mut stream);
    assert_eq!(read_chunks(&mut stream), 30_000_060);
}

/// A client may go on after the last answer, or have sent more than anybody reads. A close at once would be a reset, and with that go the answers
/// that it hasn't read yet.
#[test]
fn answers_before_a_close() {
    let server = server();
    // One that asks for a close, and a source that breaks off
    for last in [format!("GET /hello HTTP/1.1\r\n{CLOSE}"), "GET /stream?n=50000&fail=20000 HTTP/1.1\r\nHost: a\r\n\r\n".into()] {
        for _ in 0..5 {
            let mut stream = connect(&server);
            stream.write_all(format!("GET /bytes?n=200000 HTTP/1.1\r\nHost: a\r\n\r\n{last}").as_bytes()).unwrap();
            thread::sleep(Duration::from_millis(1));
            stream.write_all(&[b'x'; 300_000]).unwrap();
            thread::sleep(Duration::from_millis(30));
            assert_eq!(read_response(&mut stream).1.len(), 200_000);
            let rest = read_all(&mut stream);
            assert!(rest.starts_with("HTTP/1.1 200 ") && !rest.ends_with("<reset>"), "{rest:?}");
        }
    }
}

/// Asks in one go for whole answers, `count` of them, then for one to HTTP/1.0 that will be cut, and for more, from a client that takes in only a few thousand bytes until it reads.
fn ask_for_a_cut_one(server: &Server, count: usize, first: &str, last: &str) -> TcpStream {
    // Once it is connected its kernel has offered more, and would then drop what comes.
    let mut stream = connect_with([127, 0, 0, 1], 5_000, server);
    write_for_a_cut_one(&mut stream, count, first, last);
    stream
}

fn write_for_a_cut_one(stream: &mut TcpStream, count: usize, first: &str, last: &str) {
    let get = |path: &str, count: usize| format!("GET {path} HTTP/1.1\r\nHost: a\r\n\r\n").repeat(count);
    stream.write_all(format!("{}GET {last} HTTP/1.0\r\nConnection: keep-alive\r\n\r\n{}", get(first, count), get("/hello", 5)).as_bytes()).unwrap();
}

/// The reset that ends a cut answer throws away what our kernel hasn't sent yet, and that may be whole answers from before it. So it waits until the client has taken them.
#[test]
fn whole_answers_before_a_cut_one() {
    let server = server_with(proxy(), |_| {});
    let large = (1, "/bytes?n=60000", 60_000);
    for (first, last, part) in [
        (large, "/stream?n=30000&fail=10000", "s".repeat(20_000)),
        (large, "/through?to=/cut-chunks", "hello".into()),
        // Small ones go out another way.
        ((400, "/hello", 19), "/stream?n=1000&fail=1000", String::new()),
    ] {
        for what in ["waits", "sends no more", "goes on"] {
            let (count, path, size) = first;
            let mut stream = ask_for_a_cut_one(&server, count, path, last);
            if what == "sends no more" {
                stream.shutdown(Shutdown::Write).unwrap();
            }
            thread::sleep(Duration::from_millis(100));
            let begin = Instant::now();
            if what == "goes on" {
                stream.write_all(&[b'x'; 300_000]).unwrap();
            }
            for _ in 0..count {
                let (head, body) = read_response(&mut stream);
                assert!(head.starts_with("HTTP/1.1 200 ") && body.len() == size);
            }
            // The cut one looks cut, there is all of it that there was, and nothing comes behind it.
            let rest = read_all(&mut stream);
            assert!(rest.starts_with("HTTP/1.1 200 ") && rest.ends_with(&format!("\r\n\r\n{part}<reset>")), "{what}, {last}: {} bytes, {:?}", rest.len(), &rest[..rest.len().min(200)]);
            // The server looks once a second, whatever still comes.
            assert!(begin.elapsed() < Duration::from_millis(4_500), "{what}, {last}: {:?}", begin.elapsed());
        }
    }
}

/// A client that reads slowly gets all before the reset, although its kernel may take nothing for longer than 5 s: it does so only when a good part of its buffer is free again. This one has
/// as much room as Linux gives it, and segments as they are between two machines. It's the same if places are short, since it takes more than 4 KiB a second.
#[test]
fn slow_clients_get_all_before_a_reset() {
    let try_one = |per_second: usize, is_full: bool| {
        let server = server_with(proxy(), |options| options.connections = if is_full { 2 } else { 100 });
        // `TCP_MAXSEG`
        let mut stream = connect_set([127, 0, 0, 1], &[(6, 2, 1_400)], &server);
        write_for_a_cut_one(&mut stream, 3, "/bytes?n=60000", "/stream?n=1000&fail=1000");
        assert!(eventually(5, || server.demo.handled.load(Ordering::SeqCst) == 4));
        // This one takes the last place.
        let _other = is_full.then(|| later(&server));
        let mut got = 0;
        let end = loop {
            thread::sleep(Duration::from_millis(250));
            match stream.read(&mut vec![0; per_second / 4]) {
                Ok(size) if size > 0 => got += size,
                end => break end.map_err(|it| it.kind()),
            }
        };
        assert!(got > 180_000 && end == Err(ErrorKind::ConnectionReset), "{per_second} bytes a second, {is_full}: {got} bytes, then {end:?}");
    };
    thread::scope(|scope| for (per_second, is_full) in [(10_000, false), (20_000, false), (10_000, true), (50_000, true)] {
        scope.spawn(move || try_one(per_second, is_full));
    });
}

/// A client that takes nothing keeps its place for 30 s, and one more or two, as this is looked at once a second. If places are short it's a second, and one more for each 4 KiB that its
/// kernel has taken, here 5 to 10 KB.
#[test]
fn a_reset_waits_for_nobody_for_long() {
    let try_one = |more: &[u8], is_full: bool| {
        let server = server_with(proxy(), |options| options.connections = if is_full { 2 } else { 100 });
        let begin = Instant::now();
        let mut stream = ask_for_a_cut_one(&server, 1, "/bytes?n=60000", "/stream?n=1000&fail=1000");
        assert!(eventually(5, || server.demo.handled.load(Ordering::SeqCst) == 2));
        let _other = is_full.then(|| later(&server));
        let error = loop {
            // Whichever comes first gets to know of it.
            if let Some(error) = stream.write(more).err().or(stream.take_error().unwrap()) {
                break error.kind();
            }
            assert!(begin.elapsed() < Duration::from_secs(60), "it is never reset");
            thread::sleep(Duration::from_millis(100));
        };
        let after = begin.elapsed().as_millis();
        let expected = if is_full { 1_000..6_000 } else { 29_900..34_000 };
        assert!(error == ErrorKind::ConnectionReset && expected.contains(&after), "{error:?} after {after} ms, {is_full}");
        assert!(ask(&server, &format!("GET /hello HTTP/1.1\r\n{CLOSE}")).starts_with("HTTP/1.1 200 "));
    };
    // It may also go on sending.
    thread::scope(|scope| for (more, is_full) in [(&b""[..], false), (b"x", false), (b"", true), (b"x", true)] {
        scope.spawn(move || try_one(more, is_full));
    });
}

/// What the kernel has for a client counts while the reset waits. That may be 256 KiB for each of these, and there is room for four.
#[test]
fn who_waits_for_a_reset_counts() {
    let server = server_with(proxy(), |options| options.memory = 1 << 20);
    let mut clients: Vec<TcpStream> = (0..40).map(|_| ask_for_a_cut_one(&server, 1, "/bytes?n=60000", "/stream?n=1000&fail=1000")).collect();
    thread::sleep(Duration::from_secs(2));
    // The others were reset, or refused for want of room.
    let mut waits = |it: &mut TcpStream| it.take_error().unwrap().is_none() && read_all(it).len() > 60_000;
    let count = clients.iter_mut().filter_map(|it| waits(it).then_some(())).count();
    assert!((1..=4).contains(&count), "{count} of 40 wait");
}

mod c {
    unsafe extern "C" {
        pub fn setsockopt(socket: i32, level: i32, name: i32, value: *const [i32; 2], size: u32) -> i32;
        pub fn socket(family: i32, kind: i32, protocol: i32) -> i32;
        pub fn bind(socket: i32, address: *const [u8; 16], size: u32) -> i32;
        pub fn connect(socket: i32, address: *const [u8; 16], size: u32) -> i32;
        pub fn listen(socket: i32, waiting: i32) -> i32;
    }
}

/// A connection from one of the addresses 127.0.0.0/8, all of which are this machine.
fn connect_from(address: [u8; 4], server: &Server) -> TcpStream {
    connect_with(address, 0, server)
}

/// Its kernel keeps about twice `room` bytes for it, or what it likes if that is 0.
fn connect_with(address: [u8; 4], room: u32, server: &Server) -> TcpStream {
    // `SO_RCVBUF`
    let options = [(1, 8, room as i32)];
    connect_set(address, &options[..(room > 0) as usize], server)
}

/// With these options, each a level, a name and a value.
fn connect_set(address: [u8; 4], options: &[(i32, i32, i32)], server: &Server) -> TcpStream {
    let encode = |ip: [u8; 4], port: u16| {
        let mut bytes = [0; 16];
        bytes[0] = 2;
        bytes[2..4].copy_from_slice(&port.to_be_bytes());
        bytes[4..8].copy_from_slice(&ip);
        bytes
    };
    let stream = unsafe {
        let number = c::socket(2, 1 | 0x8_0000, 0);
        assert!(number >= 0);
        let stream = TcpStream::from_raw_fd(number);
        for (level, name, value) in options {
            assert_eq!(c::setsockopt(number, *level, *name, &[*value, 0], 4), 0);
        }
        assert_eq!(c::bind(number, &encode(address, 0), 16), 0);
        assert_eq!(c::connect(number, &encode([127, 0, 0, 1], server.address.port()), 16), 0);
        stream
    };
    stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    stream
}

/// Clients who take nothing of a large answer hold up nobody else, be they one or many, and with or without a proxy.
#[test]
fn slow_readers_keep_nobody_out() {
    if !is_alone("slow_readers_keep_nobody_out") {
        return;
    }
    let mut wrong = Vec::new();
    // 600 MiB for a server that may hold 512, and the same with six large answers, a ninth of everything
    for (clients, size, memory, share) in [(600, 1 << 20, 512, 64), (6, 12_000_000, 56, 7)] {
        for (is_one, has_proxy) in [(true, false), (false, false), (true, true), (false, true)] {
            let name = format!("{clients} readers of {size} bytes, one address: {is_one}, a proxy: {has_proxy}");
            let server = server_with("127.0.0.1:1".parse().unwrap(), |options| {
                options.client_header = if has_proxy { Some("X-Client".to_string()) } else { None };
                options.memory = memory << 20;
                options.client_memory = share << 20;
            });
            let from = |index: usize| if is_one { [127, 0, 1, 1] } else { [127, 0, 2 + (index / 250) as u8, 1 + (index % 250) as u8] };
            let send = |address: [u8; 4], path: &str| {
                let mut stream = if has_proxy { connect(&server) } else { connect_from(address, &server) };
                let [a, b, c, d] = address;
                write!(stream, "GET {path} HTTP/1.1\r\nX-Client: {a}.{b}.{c}.{d}\r\n{CLOSE}").unwrap();
                stream
            };
            let mut kept: Vec<TcpStream> = (0..clients).map(|index| send(from(index), &format!("/bytes?n={size}"))).collect();
            // Until then the loop is busy with making them.
            let start = Instant::now();
            while server.demo.handled.load(Ordering::SeqCst) < clients as u64 {
                assert!(start.elapsed() < Duration::from_secs(20));
                thread::sleep(Duration::from_millis(1));
            }
            let mut times = Vec::new();
            let mut refused = 0;
            for round in 0..40 {
                // By one of the slow ones, and by someone else
                let address = if round % 2 == 0 { from(round) } else { [127, 0, 9, 9] };
                let start = Instant::now();
                let answer = read_all(&mut send(address, "/hello"));
                refused += !answer.starts_with("HTTP/1.1 200 ") as usize;
                times.push(start.elapsed());
                thread::sleep(Duration::from_millis(20));
            }
            times.sort();
            let open = kept.iter().filter(|it| it.take_error().unwrap().is_none()).count();
            println!("{name}: a small request took {:?}, or once {:?}; {open} readers are left, and {} MiB in the process",
                times[20], times[39], resident() >> 20);
            // They take some milliseconds. One of them may meet with a machine that is busy with something else.
            if refused > 0 || times[38] > Duration::from_secs(1) {
                wrong.push(format!("{name}: {refused} of 40 small requests were refused, and two took {:?}", times[38]));
            }
            let most = if is_one { share } else { memory };
            if open > 1.max((most << 20) / size) {
                wrong.push(format!("{name}: {open} readers are left"));
            }
            // Whoever reads steadily gets all of an answer, though others have to go meanwhile.
            let mut steady = send([127, 0, 9, 10], "/bytes?n=3000000");
            let (mut last, mut longest) = (Instant::now(), Duration::ZERO);
            kept.extend((0..clients / 2).map(|index| send(from(index), &format!("/bytes?n={size}"))));
            let mut got = 0;
            let mut buffer = [0; 32 * 1024];
            while let Ok(1..) = steady.read(&mut buffer).inspect(|size| got += size) {
                longest = longest.max(last.elapsed());
                last = Instant::now();
                thread::sleep(Duration::from_millis(10));
            }
            // On a machine that let this thread wait it wasn't steady, and the server was right to end it.
            if got < 3_000_000 && longest < Duration::from_millis(500) {
                wrong.push(format!("{name}: a steady reader got only {got} bytes"));
            }
            if got < 3_000_000 {
                println!("{name}: the reader that was to be steady paused for {longest:?} and got {got} bytes");
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The connections of one client, or behind a proxy its requests, are as many as it may have and no more.
#[test]
fn connections_of_one_client() {
    let limit = |header: Option<&str>| {
        let header = header.map(str::to_string);
        server_with("127.0.0.1:1".parse().unwrap(), move |options| {
            options.client_connections = 20;
            options.connections = 100;
            options.client_header = header;
        })
    };
    let hello = |stream: &mut TcpStream| {
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        // A refused connection may break at once.
        let _ = stream.write_all(b"GET /hello HTTP/1.1\r\nHost: a\r\n\r\n");
        matches!(stream.read(&mut [0; 1000]), Ok(1..))
    };
    let server = limit(None);
    let mut kept: Vec<TcpStream> = (0..30).map(|_| connect_from([127, 0, 0, 5], &server)).collect();
    assert_eq!(kept.iter_mut().map(|it| hello(it) as usize).collect::<Vec<_>>(), [[1; 20].to_vec(), [0; 10].to_vec()].concat());
    assert!(hello(&mut connect_from([127, 0, 0, 6], &server)));
    // One that goes makes room for another.
    drop(kept.remove(0));
    thread::sleep(Duration::from_millis(50));
    kept.push(connect_from([127, 0, 0, 5], &server));
    assert!(hello(&mut kept[29]));
    // Those that were refused have no place any more.
    for _ in 0..120 {
        assert!(!hello(&mut connect_from([127, 0, 0, 5], &server)));
    }
    assert!(hello(&mut connect_from([127, 0, 0, 7], &server)));

    let server = limit(Some("CF-Connecting-IP"));
    let send = |client: &str, path: &str| {
        let mut stream = connect(&server);
        write!(stream, "GET {path} HTTP/1.1\r\nCF-Connecting-IP: {client}\r\nHost: a\r\n\r\n").unwrap();
        stream
    };
    // The addresses of a /64 are one client.
    let mut under_way: Vec<TcpStream> = (0..20).map(|index| send(&format!("2001:db8:1:2::{index:x}"), "/later?ms=700")).collect();
    thread::sleep(Duration::from_millis(100));
    assert!(read_head(&mut send("2001:db8:1:2:ffff::1", "/hello")).starts_with("HTTP/1.1 429 "));
    assert!(read_head(&mut send("2001:db8:1:3::1", "/hello")).starts_with("HTTP/1.1 200 "));
    assert!(read_head(&mut send("10.1.1.1", "/hello")).starts_with("HTTP/1.1 200 "));
    for stream in &mut under_way {
        assert!(read_response(stream).0.starts_with("HTTP/1.1 200 "));
    }
    // Their connections are still open, but nothing is under way.
    assert!(read_head(&mut send("2001:db8:1:2:ffff::1", "/hello")).starts_with("HTTP/1.1 200 "));
}

/// With no place left, whoever has been idle for longest makes room. Those that wait for their answer stay.
#[test]
fn idle_clients_make_room() {
    let server = server_with("127.0.0.1:1".parse().unwrap(), |options| options.connections = 32);
    let later = || {
        let mut stream = connect(&server);
        stream.write_all(b"GET /later?ms=2500 HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
        stream
    };
    let mut busy = vec![later()];
    let mut idle: Vec<TcpStream> = (0..29).map(|_| connect(&server)).collect();
    for stream in &mut idle {
        stream.write_all(b"GET /hello HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
        assert!(read_response(stream).0.starts_with("HTTP/1.1 200 "));
        thread::sleep(Duration::from_millis(5));
    }
    busy.extend([later(), later()]);
    // An idle connection could stay for 5 minutes.
    let start = Instant::now();
    assert!(ask(&server, &format!("GET /hello HTTP/1.1\r\n{CLOSE}")).starts_with("HTTP/1.1 200 "));
    assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
    for stream in &mut busy {
        assert!(read_response(stream).0.starts_with("HTTP/1.1 200 "));
    }
    let mut are_open = Vec::new();
    for stream in &mut idle {
        stream.set_read_timeout(Some(Duration::from_millis(1))).unwrap();
        are_open.push(!matches!(stream.read(&mut [0]), Ok(0)));
    }
    let ended = are_open.iter().filter(|&&it| !it).count();
    assert!((1..20).contains(&ended) && are_open.is_sorted(), "{are_open:?}");
}

/// What has come on a connection that the server has ended, or `None` if it goes on. Whoever takes nothing of an answer sees only a reset.
fn ended(stream: &TcpStream, reads: bool) -> Option<String> {
    if let Some(error) = stream.take_error().unwrap() {
        return Some(format!("<{:?}>", error.kind()));
    }
    let mut seen = [0; 2000];
    stream.set_nonblocking(true).unwrap();
    let there = if reads { stream.peek(&mut seen) } else { Err(ErrorKind::WouldBlock.into()) };
    stream.set_nonblocking(false).unwrap();
    match there {
        Ok(size) => Some(String::from_utf8_lossy(&seen[..size]).into_owned()),
        Err(error) if error.kind() == ErrorKind::WouldBlock => None,
        Err(error) => Some(format!("<{:?}>", error.kind())),
    }
}

/// With no place left, requests that don't get on make room for new clients. They get one answer that says so, and the end. An upload that is behind nobody
/// gets through, and so do whoever waits for a handler and whoever reads a WebSocket.
#[test]
fn unfinished_requests_make_room() {
    let kinds = [
        ("half a head", "POST /echo HTTP/1.1\r\nHost: a\r\nX-Client", 503),
        ("a body", "POST /echo HTTP/1.1\r\nHost: a\r\nX-Client: WHO\r\nContent-Length: 1000\r\n\r\nx", 503),
        ("chunks", "POST /echo HTTP/1.1\r\nHost: a\r\nX-Client: WHO\r\nTransfer-Encoding: chunked\r\n\r\n1\r\nx\r\n", 503),
        ("a streamed body", "POST /upload HTTP/1.1\r\nHost: a\r\nX-Client: WHO\r\nContent-Length: 1000\r\n\r\nx", 503),
        ("the rest of a body that has its answer", "POST /refuse HTTP/1.1\r\nHost: a\r\nX-Client: WHO\r\nContent-Length: 1000\r\n\r\nx", 401),
    ];
    let try_one = |name: &str, text: &str, status: u16| {
        let server = server_with("127.0.0.1:1".parse().unwrap(), |options| {
            options.connections = 32;
            options.client_header = Some("X-Client".to_string());
        });
        let mut busy = connect(&server);
        busy.write_all(b"GET /later?ms=8000 HTTP/1.1\r\nHost: a\r\nX-Client: 10.1.1.1\r\n\r\n").unwrap();
        let mut socket = connect(&server);
        socket.write_all(b"GET /events HTTP/1.1\r\nHost: a\r\nX-Client: 10.1.1.2\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
            Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n").unwrap();
        assert!(read_head(&mut socket).starts_with("HTTP/1.1 101 "), "{name}");
        let mut steady = connect(&server);
        steady.write_all(b"POST /echo HTTP/1.1\r\nHost: a\r\nX-Client: 10.1.1.3\r\nContent-Length: 30000\r\n\r\n").unwrap();
        let mut there = steady.try_clone().unwrap();
        let sent = thread::spawn(move || {
            // 5 KB a second, a little more than what is asked for
            for _ in 0..48 {
                there.write_all(&[b's'; 625]).unwrap();
                thread::sleep(Duration::from_millis(125));
            }
        });
        // Two places are left, so the answers that come early aren't the last ones on their connections.
        let mut slow: Vec<TcpStream> = Vec::new();
        for index in 0..27 {
            let mut stream = connect(&server);
            stream.write_all(text.replace("WHO", &format!("10.0.0.{}", index % 6)).as_bytes()).unwrap();
            slow.push(stream);
        }
        assert!(status != 401 || eventually(5, || slow.iter().all(|it| ended(it, true).is_some())));
        let _others = [(); 2].map(|_| {
            let mut stream = connect(&server);
            stream.write_all(b"GET /later?ms=8000 HTTP/1.1\r\nHost: a\r\nX-Client: 10.1.1.4\r\n\r\n").unwrap();
            stream
        });
        thread::sleep(Duration::from_millis(2_500));
        for _ in 0..10 {
            let start = Instant::now();
            let answer = ask(&server, &format!("GET /hello HTTP/1.1\r\nX-Client: 10.2.2.2\r\n{CLOSE}"));
            assert!(answer.starts_with("HTTP/1.1 200 "), "{name}: {answer}");
            assert!(start.elapsed() < Duration::from_secs(4), "{name}: a new client waited for {:?}", start.elapsed());
        }
        let mut count = 0;
        for stream in &mut slow {
            let Some(seen) = ended(stream, true) else { continue };
            if status == 401 && !seen.contains("Connection: close") && ended(stream, true).is_some_and(|it| it.len() == seen.len()) {
                // It has the answer that it would have had anyway. The connection is over only if the rest is an end.
                stream.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
                let mut all = Vec::new();
                let is_over = stream.read_to_end(&mut all).is_ok();
                assert_eq!(String::from_utf8_lossy(&all).matches("HTTP/1.1 ").count(), 1, "{name}");
                count += is_over as usize;
                continue;
            }
            let answer = read_all(stream);
            assert!(answer.starts_with(&format!("HTTP/1.1 {status} ")) && answer.contains("\r\nConnection: close\r\n"), "{name}: {answer}");
            assert_eq!(answer.matches("HTTP/1.1 ").count(), 1, "{name}: {answer}");
            count += 1;
        }
        assert!((1..=16).contains(&count), "{name}: {count} of 27 were ended for ten who came one after the other");
        sent.join().unwrap();
        assert_eq!(read_response(&mut steady).1.len(), 30_000, "{name}");
        assert_eq!(read_response(&mut busy).1, b"later", "{name}");
        server.demo.log.append([b"still here".to_vec()]);
        assert_eq!(read_frame(&mut socket).1, b"still here", "{name}");
    };
    thread::scope(|scope| {
        for (name, text, status) in kinds {
            scope.spawn(move || try_one(name, text, status));
        }
    });
}

/// Nobody has to go who gets on, or who waits for us, though a new client then waits. Nor who has only just begun.
#[test]
fn who_keeps_a_place() {
    let server = server_with("127.0.0.1:1".parse().unwrap(), |options| {
        options.connections = 8;
        options.client_header = Some("X-Client".to_string());
    });
    let send = |who: &str, text: &str| {
        let mut stream = connect(&server);
        stream.write_all(text.replace("WHO", who).as_bytes()).unwrap();
        stream
    };
    let young: Vec<TcpStream> = (0..8).map(|_| send("10.0.0.1", "POST /echo HTTP/1.1\r\nHost: a\r\nX-Client: WHO\r\nContent-Length: 1000\r\n\r\nx")).collect();
    let start = Instant::now();
    let mut new = send("10.0.0.9", "GET /hello HTTP/1.1\r\nHost: a\r\nX-Client: WHO\r\n\r\n");
    thread::sleep(Duration::from_millis(600));
    let gone = young.iter().filter(|it| ended(it, true).is_some()).count();
    // On a machine that let this thread wait they weren't young any more.
    assert!(gone == 0 || start.elapsed() > Duration::from_millis(900), "{gone} were ended after {:?}", start.elapsed());
    assert!(read_response(&mut new).0.starts_with("HTTP/1.1 200 "));
    drop((young, new));
    thread::sleep(Duration::from_millis(200));

    // Two of each, of one client
    let mut uploads = [(); 2].map(|_| send("10.0.0.1", "POST /echo HTTP/1.1\r\nHost: a\r\nX-Client: WHO\r\nContent-Length: 30000\r\n\r\n"));
    let mut there = uploads.each_ref().map(|it| it.try_clone().unwrap());
    let sent = thread::spawn(move || for _ in 0..48 {
        for stream in &mut there {
            stream.write_all(&[b's'; 625]).unwrap();
        }
        thread::sleep(Duration::from_millis(125));
    });
    // For one there is nothing, and one takes nothing of what there is.
    server.demo.log.append((0..3_000).map(|_| vec![b'e'; 1000]));
    let mut sockets = [("/events?cursor=3000", 0), ("/events", 4096)].map(|(path, room)| {
        let mut stream = connect_with([127, 0, 0, 1], room, &server);
        write!(stream, "GET {path} HTTP/1.1\r\nHost: a\r\nX-Client: 10.0.0.2\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
            Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n").unwrap();
        (stream, room > 0)
    });
    // Nothing comes for two seconds at a time.
    let mut hesitant = [(); 2].map(|_| send("10.0.0.3", "GET /hesitant?waits=3&ms=2000&last=10 HTTP/1.1\r\nHost: a\r\nX-Client: WHO\r\n\r\n"));
    let mut later = [(); 2].map(|_| send("10.0.0.4", "GET /later?ms=6000 HTTP/1.1\r\nHost: a\r\nX-Client: WHO\r\n\r\n"));
    thread::sleep(Duration::from_millis(2_500));
    let mut new = send("10.0.0.9", "GET /hello HTTP/1.1\r\nHost: a\r\nX-Client: WHO\r\n\r\n");
    for stream in &mut uploads {
        assert_eq!(read_response(stream).1.len(), 30_000);
    }
    sent.join().unwrap();
    for stream in &mut hesitant {
        assert!(read_head(stream).starts_with("HTTP/1.1 200 "));
        assert_eq!(read_chunks(stream), 13);
    }
    for stream in &mut later {
        assert_eq!(read_response(stream).1, b"later");
    }
    server.demo.log.append([b"still here".to_vec()]);
    for (stream, is_behind) in &mut sockets {
        assert!(read_head(stream).starts_with("HTTP/1.1 101 "));
        for _ in 0..if *is_behind { 3_000 } else { 0 } {
            assert_eq!(read_long_frame(stream).1.len(), 1000);
        }
        assert_eq!(read_frame(stream).1, b"still here");
    }
    assert!(read_response(&mut new).0.starts_with("HTTP/1.1 200 "));
}

/// Who has to go first: who has asked for nothing, and then requests before answers, of these who has the most places, and of one client's the slowest. Each new client keeps
/// its place here.
#[test]
fn who_makes_room_first() {
    let server = server_with("127.0.0.1:1".parse().unwrap(), |options| {
        options.connections = 26;
        options.client_header = Some("X-Client".to_string());
        // Everybody is slow.
        options.least_per_second = 1 << 40;
        options.send_buffer = 32 * 1024;
    });
    // In the order in which they have to go. Who has eight places has two of them for answers.
    let mut kept: Vec<(String, TcpStream, bool)> = Vec::new();
    let upload = |who: &str, sent: usize| {
        let mut stream = connect(&server);
        write!(stream, "POST /echo HTTP/1.1\r\nHost: a\r\nX-Client: {who}\r\nContent-Length: 90000\r\n\r\n{}", "u".repeat(sent)).unwrap();
        (format!("{who} sent {sent}"), stream, true)
    };
    let read = |who: &str, size: usize| {
        let mut stream = connect(&server);
        write!(stream, "GET /bytes?n={size} HTTP/1.1\r\nHost: a\r\nX-Client: {who}\r\n\r\n").unwrap();
        (format!("{who} reads"), stream, false)
    };
    kept.push(("idle".to_string(), connect(&server), true));
    // It has its answer, so it goes before those that have none, though its client has only this one.
    let mut refused = connect(&server);
    refused.write_all(b"POST /refuse HTTP/1.1\r\nHost: a\r\nX-Client: 10.0.0.2\r\nContent-Length: 9000\r\n\r\nu").unwrap();
    assert!(read_response(&mut refused).0.starts_with("HTTP/1.1 401 "));
    kept.push(("refused".to_string(), refused, true));
    // 8 places, and then 7, 6 and 5
    kept.extend([1000, 2000, 3000, 4000].map(|sent| upload("10.0.0.8", sent)));
    // Both have 4 now and then 3, and the slower one of the two is first each time.
    kept.push(upload("10.0.0.4", 500));
    kept.push(upload("10.0.0.8", 5000));
    kept.push(upload("10.0.0.4", 600));
    kept.push(upload("10.0.0.8", 6000));
    // Two with half a head count as one client's, since nobody knows whose they are. They have two places, as this one, and then all three have one.
    let nobodys = || {
        let mut stream = connect(&server);
        stream.write_all(b"POST /echo HTTP/1.1\r\nHost").unwrap();
        ("half a head".to_string(), stream, true)
    };
    kept.push(nobodys());
    kept.push(upload("10.0.0.4", 7000));
    kept.push(nobodys());
    // Whoever has a single place goes after those who had two, and before the one who was faster.
    kept.push(upload("10.0.0.1", 1000));
    kept.push(upload("10.0.0.4", 8000));
    let answers = [read("10.0.0.8", 4_000_000), read("10.0.0.8", 4_000_000)];
    kept.extend(answers);
    let first = kept.len();
    let mut new = Vec::new();
    let handled = |count: usize| server.demo.handled.load(Ordering::SeqCst) >= count as u64;
    assert!(eventually(5, || handled(2)));
    // One place stays free until all of these are slow. Otherwise whoever came first would be the only one that is, and would go for that.
    let busy: Vec<TcpStream> = (0..25 - first).map(|index| {
        let mut stream = connect(&server);
        write!(stream, "GET /later?ms=60000 HTTP/1.1\r\nHost: a\r\nX-Client: 10.0.1.{index}\r\n\r\n").unwrap();
        stream
    }).collect();
    thread::sleep(Duration::from_millis(2_200));

    let mut gone: Vec<bool> = vec![false; first];
    for round in 0..first {
        let mut stream = connect(&server);
        write!(stream, "GET /later?ms=60000 HTTP/1.1\r\nHost: a\r\nX-Client: 10.0.2.{round}\r\n\r\n").unwrap();
        new.push(stream);
        let start = Instant::now();
        while !handled(2 + busy.len() + round + 1) {
            assert!(start.elapsed() < Duration::from_secs(5), "new client {round} has no place, and of those before it are gone: {gone:?}");
            for (index, (_, stream, reads)) in kept.iter().enumerate() {
                if !gone[index] && ended(stream, *reads).is_some() {
                    gone[index] = true;
                    // As a proxy does with an answer that says so
                    let _ = stream.shutdown(Shutdown::Both);
                }
            }
            thread::sleep(Duration::from_millis(2));
        }
        let names: Vec<&str> = kept.iter().zip(&gone).map(|((name, ..), gone)| if *gone { "gone" } else { name.as_str() }).collect();
        // Of the two answers either may go first.
        let (requests, answers) = gone.split_at(first - 2);
        let is_right = requests.is_sorted_by(|one, other| one >= other) && (requests.iter().all(|it| *it) || answers == [false; 2]);
        assert!(is_right, "after {} new ones: {names:?}", round + 1);
    }
    // The last of them may have gone since.
    assert!(eventually(5, || kept.iter().zip(&gone).all(|((_, stream, reads), gone)| *gone || ended(stream, *reads).is_some())));
}

/// It waits for its handler for a minute, so it keeps its place.
fn later(server: &Server) -> TcpStream {
    let mut stream = connect(server);
    stream.write_all(b"GET /later?ms=60000 HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    stream
}

/// While places are short each answer is the last one on its connection, and is whole.
#[test]
fn answers_are_the_last_while_places_are_short() {
    let server = server_with(proxy(), |options| options.connections = 32);
    let mut busy: Vec<TcpStream> = (0..29).map(|_| later(&server)).collect();
    let mut one = connect(&server);
    one.write_all(b"GET /hello HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    assert!(!read_response(&mut one).0.contains("Connection: close"), "30 of 32 are taken");
    busy.push(later(&server));
    assert!(eventually(5, || server.demo.handled.load(Ordering::SeqCst) == 31));
    one.write_all(b"GET /bytes?n=3000000 HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    let (head, body) = read_response(&mut one);
    assert!(head.contains("\r\nConnection: close\r\n") && body.len() == 3_000_000, "31 are taken: {head}");
    assert_eq!(read_all(&mut one), "");
}

/// Whoever sends a small request now and then, and all of it, is never idle for long enough to have to go. More such clients than there are places don't keep others out.
#[test]
fn small_requests_make_room() {
    let server = server_with(proxy(), |options| {
        options.connections = 32;
        options.loops = 2;
        options.client_header = Some("X-Client".to_string());
    });
    let goes_on = AtomicBool::new(true);
    thread::scope(|scope| {
        for index in 0..40 {
            let (server, goes_on) = (&server, &goes_on);
            scope.spawn(move || while goes_on.load(Ordering::SeqCst) {
                let mut stream = connect(server);
                let mut is_kept = true;
                while is_kept && goes_on.load(Ordering::SeqCst) {
                    is_kept = write!(stream, "GET /hello HTTP/1.1\r\nHost: a\r\nX-Client: 10.0.0.{index}\r\n\r\n").is_ok()
                        && stream.peek(&mut [0]).is_ok_and(|it| it > 0) && !read_response(&mut stream).0.contains("Connection: close");
                    thread::sleep(Duration::from_millis(200));
                }
            });
        }
        thread::sleep(Duration::from_millis(1_500));
        let waited: Vec<Duration> = (0..5).map(|_| {
            let mut stream = connect(&server);
            let start = Instant::now();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            write!(stream, "GET /hello HTTP/1.1\r\nHost: a\r\nX-Client: 10.0.1.1\r\n{CLOSE}").unwrap();
            // `peek`, since a panic in here would leave the others going.
            let _ = stream.peek(&mut [0]);
            start.elapsed()
        }).collect();
        goes_on.store(false, Ordering::SeqCst);
        assert!(waited.iter().all(|it| *it < Duration::from_secs(4)), "{waited:?}");
    });
}

/// A client may ask for several answers at once and read them at its own pace. What it takes of the first ones counts for the last one, which can't get any further meanwhile.
#[test]
fn who_reads_earlier_answers_keeps_its_place() {
    let server = server_with(proxy(), |options| {
        options.connections = 2;
        options.send_buffer = 64 * 1024;
    });
    let mut stream = connect_with([127, 0, 0, 1], 16 * 1024, &server);
    stream.write_all([60_000, 60_000, 240_000].map(|size| format!("GET /bytes?n={size} HTTP/1.1\r\nHost: a\r\n\r\n")).concat().as_bytes()).unwrap();
    assert!(eventually(5, || server.demo.handled.load(Ordering::SeqCst) == 3));
    let _other = later(&server);
    let mut got = 0;
    while got < 360_000 {
        thread::sleep(Duration::from_millis(100));
        match stream.read(&mut [0; 4_000]) {
            Ok(size) if size > 0 => got += size,
            end => panic!("{got} bytes, then {end:?}"),
        }
    }
}

/// The loops share their places: nobody has to go before nearly all are taken, and then somebody has to, whichever loop has whom.
#[test]
fn loops_share_places() {
    let try_one = |loops: usize| {
        let server = server_with("127.0.0.1:1".parse().unwrap(), |options| {
            options.connections = 64;
            options.loops = loops;
            options.client_header = Some("X-Client".to_string());
        });
        let send = |who: String, text: &str| {
            let mut stream = connect(&server);
            stream.write_all(text.replace("WHO", &who).as_bytes()).unwrap();
            stream
        };
        let slow: Vec<TcpStream> = (0..12).map(|index| send(format!("10.0.0.{index}"), "POST /echo HTTP/1.1\r\nHost: a\r\nX-Client: WHO\r\nContent-Length: 1000\r\n\r\nx")).collect();
        let gone = || slow.iter().filter(|it| ended(it, true).is_some()).count();
        let mut busy = Vec::new();
        let mut come = |count: usize| for _ in 0..count {
            let who = format!("10.0.1.{}", busy.len());
            busy.push(send(who, "GET /later?ms=9000 HTTP/1.1\r\nHost: a\r\nX-Client: WHO\r\n\r\n"));
            assert!(eventually(10, || server.demo.handled.load(Ordering::SeqCst) == busy.len() as u64), "{loops} loops: number {} has no place, and {} are gone", busy.len(), gone());
        };
        // One in 16 is left.
        come(64 - 4 - 12);
        thread::sleep(Duration::from_millis(1_500));
        assert_eq!(gone(), 0, "{loops} loops");
        // All of those who come now get a place at once, though many loops have nobody to end.
        let start = Instant::now();
        come(12);
        assert!(start.elapsed() < Duration::from_secs(5), "{loops} loops: they waited for {:?}", start.elapsed());
        assert!(eventually(5, || gone() == 12), "{loops} loops: {} are gone", gone());
        drop(slow);
        for stream in &mut busy {
            assert_eq!(read_response(stream).1, b"later", "{loops} loops");
        }
    };
    thread::scope(|scope| {
        for loops in [1, 2, 4, 8] {
            scope.spawn(move || try_one(loops));
        }
    });
}

/// So many clients of each loop of this server.
fn clients_by_loop(server: &Server, loops: usize, each: usize) -> Vec<Vec<TcpStream>> {
    let mut found: std::collections::BTreeMap<Vec<u8>, Vec<TcpStream>> = Default::default();
    for _ in 0..loops * each {
        let mut stream = connect(server);
        stream.write_all(b"GET /where HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
        found.entry(read_response(&mut stream).1).or_default().push(stream);
    }
    assert!(found.len() == loops && found.values().all(|it| it.len() == each));
    found.into_values().collect()
}

/// Sends a body that the server keeps for so long. Ends once it has it all, or has refused it.
fn give(server: &Server, stream: &mut TcpStream, client: &str, size: usize, ms: usize) -> Option<String> {
    let kept = server.demo.kept.load(Ordering::SeqCst);
    let head = format!("POST /keep?ms={ms}&max=9000000 HTTP/1.1\r\nHost: a\r\nX-Client: {client}\r\nContent-Length: {size}\r\n\r\n");
    let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(&vec![7; size]));
    stream.set_nonblocking(true).unwrap();
    let mut refused = false;
    assert!(eventually(60, || {
        refused = stream.peek(&mut [0]).is_ok_and(|it| it > 0);
        refused || server.demo.kept.load(Ordering::SeqCst) > kept
    }));
    stream.set_nonblocking(false).unwrap();
    refused.then(|| read_head(stream)[9..12].to_string())
}

/// In milliseconds. No test waits for this.
const HOUR: usize = 3_600_000;

/// A loop may have what the others leave of the memory, and its even part for sure. Here are 32 MB, so 8 for each of four.
#[test]
fn loops_share_memory() {
    let server = server_with("127.0.0.1:1".parse().unwrap(), |options| {
        (options.loops, options.memory, options.client_memory) = (4, 32 << 20, 1 << 30);
        options.client_header = Some("X-Client".to_string());
    });
    let mut all = clients_by_loop(&server, 4, 24);
    let size = 2_000_000;
    // How many of these are taken until there is no room. While one comes it may take twice as much as it has in the end.
    let fill = |clients: &mut [TcpStream]| {
        let count = clients.len();
        let refused = clients.iter_mut().position(|stream| match give(&server, stream, "10.0.0.1", size, HOUR) {
            None => false,
            Some(refused) => refused == "503" || panic!("{refused}"),
        });
        refused.unwrap_or(count)
    };
    let (first, others) = all.split_first_mut().unwrap();
    let alone = fill(first);
    assert!((10..=16).contains(&alone), "{alone} on a loop that has all memory for itself, 32 MB");
    // Each of the others has its part all the same, at once, and no more.
    for (index, clients) in others.iter_mut().enumerate() {
        let taken = fill(&mut clients[..12]);
        assert!((2..=4).contains(&taken), "{taken} on loop {index}, which has 8 MB for sure");
    }
    server.demo.lets_go.store(true, Ordering::SeqCst);
    for stream in &mut first[..alone] {
        assert_eq!(read_response(stream).1, b"2000000");
    }
    // All of it is free again soon, for whoever needs it. A loop says within a second how much it still has.
    assert!(eventually(10, || server.demo.given_back.load(Ordering::SeqCst) == server.demo.kept.load(Ordering::SeqCst)));
    thread::sleep(Duration::from_millis(1_500));
    server.demo.lets_go.store(false, Ordering::SeqCst);
    let again = fill(&mut others[1][12..]);
    assert!(again >= 10, "{again} once nobody else has any");
    server.demo.lets_go.store(true, Ordering::SeqCst);
}

/// A loop has most of the memory with uploads that nobody reads yet, and nothing else happens there, so it sleeps without a time limit. The others want their parts, and it gives back what it has beyond
/// its own all the same.
#[test]
fn a_loop_that_sleeps_gives_memory_back() {
    let server = server_with("127.0.0.1:1".parse().unwrap(), |options| {
        (options.loops, options.memory, options.client_memory) = (4, 32 << 20, 1 << 30);
        (options.head_ms, options.idle_ms, options.pause_ms) = (1000, 1000, 1000);
        options.client_header = Some("X-Client".to_string());
    });
    // The other loops' clients are gone after a second, so those who come later are theirs.
    let mut waiting = clients_by_loop(&server, 4, 60).pop().unwrap();
    for stream in &mut waiting {
        stream.write_all(b"POST /hold-body HTTP/1.1\r\nHost: a\r\nX-Client: 10.0.0.1\r\nContent-Length: 5000000\r\n\r\n").unwrap();
        stream.set_nonblocking(true).unwrap();
        let _ = stream.write(&vec![7; 3_000_000]);
    }
    let refused = |waiting: &[TcpStream]| waiting.iter().filter(|it| !matches!(it.peek(&mut [0]), Err(error) if error.kind() == ErrorKind::WouldBlock)).count();
    thread::sleep(Duration::from_secs(4));
    assert_eq!(refused(&waiting), 0);
    let mut others: Vec<TcpStream> = (0..60).map(|_| connect(&server)).collect();
    for stream in &mut others {
        let _ = give(&server, stream, "10.0.0.2", 400_000, HOUR);
    }
    assert!(eventually(5, || refused(&waiting) > 10), "{} of 60 had to go", refused(&waiting));
    server.demo.lets_go.store(true, Ordering::SeqCst);
    server.demo.held.lock().unwrap().clear();
}

/// The more the other loops hold, the less a client may have in this one: all of `client_memory` while they hold nothing, and a quarter of it if a quarter is left.
#[test]
fn a_client_has_less_while_memory_is_short() {
    let taken = |is_short: bool| {
        let server = server_with("127.0.0.1:1".parse().unwrap(), |options| {
            (options.loops, options.memory, options.client_memory) = (4, 32 << 20, 8 << 20);
            options.client_header = Some("X-Client".to_string());
        });
        let mut all = clients_by_loop(&server, 4, 16);
        let (first, others) = all.split_first_mut().unwrap();
        if is_short {
            // Each from somebody else, until there is no room.
            for (index, stream) in others.iter_mut().flatten().enumerate() {
                let _ = give(&server, stream, &format!("10.0.1.{index}"), 2_000_000, HOUR);
            }
        }
        // While one comes it may take twice as much as it has in the end.
        let taken = first.iter_mut().position(|stream| give(&server, stream, "10.0.0.1", 1_000_000, HOUR).is_some_and(|refused| refused == "429"));
        server.demo.lets_go.store(true, Ordering::SeqCst);
        taken.expect("one client takes more than he may have")
    };
    let (alone, short) = (taken(false), taken(true));
    assert!((4..=9).contains(&alone), "{alone} of 1 MB, where he may have 8 MB");
    assert!((1..=3).contains(&short), "{short} of 1 MB, where he may have 2 MB");
}

/// Linux wakes the same loop for each client that comes while that one sleeps. Whoever comes and stays goes to the loop with the fewest all the same, also after others have left. A loop that the
/// machine keeps from running for 10 ms counts as busy and gets nobody, so this may take more than one try.
#[test]
fn loops_share_clients() {
    let try_one = || {
        let server = server_with("127.0.0.1:1".parse().unwrap(), |options| options.loops = 4);
        let place_of = |stream: &mut TcpStream| {
            stream.write_all(b"GET /where HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
            read_response(stream).1
        };
        let come = |count: usize| -> Vec<(Vec<u8>, TcpStream)> {
            let streams: Vec<TcpStream> = (0..count).map(|_| connect(&server)).collect();
            streams.into_iter().map(|mut stream| (place_of(&mut stream), stream)).collect()
        };
        let count = |all: &[(Vec<u8>, TcpStream)]| {
            let mut counts = std::collections::BTreeMap::new();
            all.iter().for_each(|(place, _)| *counts.entry(place.clone()).or_insert(0) += 1);
            counts.into_values().collect::<Vec<usize>>()
        };
        let mut all = come(20);
        let at_once = count(&all);
        // One at a time, each once the one before has its answer: the loops sleep in between.
        for _ in 0..4 {
            all.extend(come(1));
            thread::sleep(Duration::from_millis(20));
        }
        let one_by_one = count(&all);
        // All of one loop's leave, and those who come next are its.
        let left = all[0].0.clone();
        all.retain(|(place, _)| *place != left);
        thread::sleep(Duration::from_millis(300));
        let new = come(6).iter().filter(|(place, _)| *place == left).count();
        (at_once, one_by_one, new)
    };
    let mut tries = Vec::new();
    assert!((0..12).any(|_| {
        tries.push(try_one());
        *tries.last().unwrap() == (vec![5; 4], vec![6; 4], 6)
    }), "never even: {tries:?}");
}

/// A loop that is busy with one request for long can't take anybody. Others, who come meanwhile, get their answers from the loops that have time.
#[test]
fn nobody_waits_for_a_busy_loop() {
    let server = server_with("127.0.0.1:1".parse().unwrap(), |options| options.loops = 2);
    let mut busy = connect(&server);
    busy.write_all(b"GET /block?ms=3000 HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    assert!(eventually(5, || server.demo.blocked.load(Ordering::SeqCst) == 1));
    thread::sleep(Duration::from_millis(50));
    let mut others: Vec<TcpStream> = (0..10).map(|_| connect(&server)).collect();
    let start = Instant::now();
    for stream in &mut others {
        stream.write_all(b"GET /hello HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    }
    let waited: Vec<u128> = others.iter_mut().map(|stream| {
        read_response(stream);
        start.elapsed().as_millis()
    }).collect();
    assert!(waited.iter().all(|it| *it < 1000), "they waited so many ms: {waited:?}");
}

/// Connections end in every way that there is, many at once, and what the loops count comes out right: whoever comes afterwards is spread evenly, and there are as many places as before.
#[test]
fn counts_stay_right() {
    let server = server_with("127.0.0.1:1".parse().unwrap(), |options| {
        options.loops = 4;
        options.connections = 200;
        options.client_connections = 20;
        options.head_ms = 1000;
    });
    thread::scope(|scope| {
        for index in 0..16u64 {
            let server = &server;
            scope.spawn(move || {
                let mut random = index * 7919 + 1;
                for turn in 0..150u64 {
                    random ^= random << 13;
                    random ^= random >> 7;
                    random ^= random << 17;
                    // Some have more connections than a client may, and are refused.
                    let mut stream = connect_from([127, 0, (turn % 3) as u8, if random % 5 == 0 { 9 } else { 10 + index as u8 }], server);
                    stream.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
                    let request: &[u8] = match random % 8 {
                        0 => b"",
                        1 => b"GET /hello HTTP/1.1\r\nHost: a\r\n\r\n",
                        2 => b"GET /hello HTTP/1.1\r\nHo",
                        3 => b"nonsense\r\n\r\n",
                        4 => b"GET /later?ms=30 HTTP/1.1\r\nHost: a\r\n\r\n",
                        5 => b"GET /bytes?n=3000000 HTTP/1.1\r\nHost: a\r\n\r\n",
                        6 => b"GET /hello HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n",
                        _ => b"POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 50\r\n\r\nhalf",
                    };
                    let _ = stream.write_all(request);
                    if random % 3 == 0 {
                        let _ = stream.read(&mut [0; 100]);
                    }
                    if random % 11 == 0 {
                        thread::sleep(Duration::from_millis(50));
                    }
                }
            });
        }
    });
    // Time for those that have no request.
    thread::sleep(Duration::from_millis(2500));
    let mut all = Vec::new();
    let mut counts = std::collections::BTreeMap::new();
    for index in 0..180usize {
        let mut stream = connect_from([127, 1, (index / 10) as u8, 1], &server);
        stream.write_all(b"GET /where HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
        *counts.entry(read_response(&mut stream).1).or_insert(0) += 1;
        all.push(stream);
    }
    // A loop that the machine keeps from running for 10 ms gets nobody meanwhile.
    assert!(counts.len() == 4 && counts.values().all(|it| (40..=50).contains(it)), "{:?}", counts.values().collect::<Vec<_>>());
}

/// The server stops while clients come. Each gets an answer, or its connection ends, or nobody listens any more. Nobody is left without a word.
#[test]
fn nobody_is_forgotten_at_the_end() {
    for round in 0..30u64 {
        let server = server_with("127.0.0.1:1".parse().unwrap(), |options| {
            options.loops = 4;
            options.grace_ms = 500;
        });
        let goes_on = AtomicBool::new(true);
        let address = server.address;
        let forgotten = thread::scope(|scope| {
            let clients: Vec<_> = (0..8).map(|_| {
                let goes_on = &goes_on;
                scope.spawn(move || {
                    let mut forgotten = 0;
                    while goes_on.load(Ordering::SeqCst) {
                        let Ok(mut stream) = TcpStream::connect(address) else { break };
                        stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                        let _ = stream.write_all(b"GET /hello HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n");
                        match stream.read(&mut [0; 1000]) {
                            Err(error) if error.kind() == ErrorKind::WouldBlock => forgotten += 1,
                            _ => {}
                        }
                    }
                    forgotten
                })
            }).collect();
            thread::sleep(Duration::from_millis(20 + round));
            server.stop.stop();
            thread::sleep(Duration::from_millis(100));
            goes_on.store(false, Ordering::SeqCst);
            clients.into_iter().map(|it| it.join().unwrap()).sum::<usize>()
        });
        assert_eq!(forgotten, 0, "round {round}");
    }
}

/// An upload that has to wait since its handler does something else has its time for itself again after that.
/// What only Linux has of an answer is no merit of its client. New ones come all the time that read nothing, and whoever has read steadily for longer than any of them stays, whether places or
/// memory run out.
#[test]
fn who_reads_nothing_goes_first() {
    thread::scope(|scope| {
        for (connections, memory) in [(24, 1 << 30), (1_000, 6 << 20)] {
            scope.spawn(move || {
                let server = server_with("127.0.0.1:1".parse().unwrap(), |options| {
                    options.connections = connections;
                    options.memory = memory;
                    options.client_memory = memory;
                    options.client_header = Some("X-Client".to_string());
                    options.least_per_second = 16 * 1024;
                });
                let size = 3_000_000;
                let ask = |who: usize| {
                    let mut stream = connect_with([127, 0, 0, 1], 4096, &server);
                    write!(stream, "GET /file?n={size} HTTP/1.1\r\nHost: a\r\nX-Client: 10.0.{}.{}\r\nConnection: close\r\n\r\n", who / 250, who % 250 + 1).unwrap();
                    stream
                };
                let steady = scope.spawn({
                    let mut stream = ask(0);
                    move || {
                        // 20 KiB a second, and Linux takes more only when a third of what it has is gone
                        let mut some = vec![0; 2560];
                        for _ in 0..100 {
                            stream.read_exact(&mut some).unwrap();
                            thread::sleep(Duration::from_millis(125));
                        }
                        100 * some.len() + stream.read_to_end(&mut Vec::new()).unwrap()
                    }
                });
                let mut silent = Vec::new();
                let mut longest = Duration::ZERO;
                // Each is there for a second, and for half a one more for what its own kernel has taken.
                for index in 0..110 {
                    silent.push(ask(index + 1));
                    if index > 40 && index % 5 == 0 {
                        let start = Instant::now();
                        let mut stream = connect(&server);
                        write!(stream, "GET /hello HTTP/1.1\r\nHost: a\r\nX-Client: 10.9.9.9\r\nConnection: close\r\n\r\n").unwrap();
                        assert!(read_all(&mut stream).starts_with("HTTP/1.1 200 "));
                        longest = longest.max(start.elapsed());
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                let is_whole = steady.join().is_ok_and(|bytes| bytes > size);
                assert!(is_whole && longest < Duration::from_secs(3), "{connections} places, {memory} bytes: {is_whole} {longest:?}");
            });
        }
    });
}

/// Who sends something while we don't read has as long for the next bytes as that took: Linux may have thrown some away, and the client's tries again only then.
#[test]
fn who_was_not_read_has_time() {
    const HELLO: &str = "GET /hello HTTP/1.1\r\nHost: a\r\n\r\n";
    const ECHO: &str = "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 5\r\n\r\n";
    // What comes with a request that is answered after four seconds, what comes a little later, how many answers that gives, and what comes when nobody has read for so long
    let half = (format!("{ECHO}ab"), "c".to_string(), 0, "de");
    let whole = (HELLO.to_string(), HELLO.to_string(), 2, HELLO);
    thread::scope(|scope| {
        for (first, second, answers, last) in [half, whole] {
            scope.spawn(move || {
                let server = server_with("127.0.0.1:1".parse().unwrap(), |options| options.connections = 16);
                let mut stream = connect(&server);
                write!(stream, "GET /later?ms=4000 HTTP/1.1\r\nHost: a\r\n\r\n{first}").unwrap();
                thread::sleep(Duration::from_millis(500));
                stream.write_all(second.as_bytes()).unwrap();
                for _ in 0..1 + answers {
                    assert!(read_response(&mut stream).0.starts_with("HTTP/1.1 200 "));
                }
                // The last of them finds no place, so somebody has to go for it as soon as anybody may.
                let others: Vec<TcpStream> = (0..16).map(|_| later(&server)).collect();
                thread::sleep(Duration::from_millis(2_500));
                stream.write_all(last.as_bytes()).unwrap();
                let answer = read_response(&mut stream);
                assert!(answer.0.starts_with("HTTP/1.1 200 "), "{}", answer.0);
                assert!(answers > 0 || answer.1 == b"abcde");
                drop(others);
            });
        }
    });
}

/// A client that sends in pieces as small as a network's, and reads whenever there is something.
struct Sender {
    stream: TcpStream,
    bytes: Vec<u8>,
    sent: usize,
    /// It closes its side once all is sent.
    ends: bool,
    got: Vec<u8>,
    moved_at: Instant,
    has_ended: bool,
}

impl Sender {
    fn new(stream: TcpStream, bytes: Vec<u8>, ends: bool) -> Sender {
        stream.set_nonblocking(true).unwrap();
        Sender { stream, bytes, sent: 0, ends, got: Vec::new(), moved_at: Instant::now(), has_ended: false }
    }

    /// Does what there is to do of both. `false` if that was nothing.
    fn go_on(&mut self, input: &mut [u8]) -> bool {
        let mut has_moved = false;
        if self.sent < self.bytes.len() {
            if let Ok(count) = self.stream.write(&self.bytes[self.sent..self.bytes.len().min(self.sent + 878)]) {
                self.sent += count;
                has_moved = true;
                if self.sent == self.bytes.len() && self.ends {
                    self.stream.shutdown(Shutdown::Write).unwrap();
                }
            }
        }
        match self.stream.read(input) {
            Ok(count) => {
                self.got.extend_from_slice(&input[..count]);
                self.has_ended = count == 0;
                has_moved = true;
            }
            Err(error) => assert!(error.kind() == ErrorKind::WouldBlock, "{error} after {} bytes", self.got.len()),
        }
        if has_moved {
            self.moved_at = Instant::now();
        }
        has_moved
    }
}

/// Has them all go on in turn until the server has closed each, or nothing has moved for so long. Gives how many are left.
fn go_on_until_the_end(clients: &mut [Sender], longest: Duration) -> usize {
    let mut input = vec![0; 1 << 18];
    loop {
        let mut left = clients.iter_mut().filter(|it| !it.has_ended && it.moved_at.elapsed() < longest).peekable();
        if left.peek().is_none() {
            return clients.iter().filter(|it| !it.has_ended).count();
        }
        let mut has_moved = false;
        left.for_each(|it| has_moved |= it.go_on(&mut input));
        if !has_moved {
            thread::sleep(Duration::from_millis(1));
        }
    }
}

/// The body of an upload, and what the server says of it.
fn upload(size: usize) -> (Vec<u8>, String) {
    let body: Vec<u8> = (0..size).map(|it| (it / 97) as u8).collect();
    let sum = body.iter().fold(0u64, |sum, &it| sum.wrapping_mul(31).wrapping_add(it as u64));
    (body, format!("{size} {sum}"))
}

/// While an answer goes out nothing is read of what its client sends behind the request. If that is more than Linux has room for it throws the rest away, also the word that the client has some of
/// the answer, and then neither would get on. So it is read after all: the answer is whole, and what was read is answered once.
#[test]
fn who_sends_on_gets_the_answer() {
    const SIZE: usize = 1_000_000;
    let server = server();
    let (body, said) = upload(SIZE);
    let mut clients: Vec<Sender> = (0..60).map(|index| {
        let stream = connect(&server);
        // Linux may throw away what it had asked for before, and then it happens to many.
        assert_eq!(unsafe { c::setsockopt(stream.as_raw_fd(), 1, 8, &[5_000, 0], 4) }, 0);
        // The answer may be the last one, or all that the client asks for has come when it is still under way.
        let last = if index % 3 == 1 { "Connection: close\r\n" } else { "" };
        let head = format!("GET /stream?n=400000&length=400000 HTTP/1.1\r\nHost: a\r\n{last}\r\nPOST /upload HTTP/1.1\r\nHost: a\r\nContent-Length: {SIZE}\r\n\r\n");
        Sender::new(stream, [head.as_bytes(), &body, format!("GET /hello HTTP/1.1\r\n{CLOSE}").as_bytes()].concat(), index % 3 == 2)
    }).collect();
    let stuck = go_on_until_the_end(&mut clients, Duration::from_secs(20));
    assert_eq!(stuck, 0, "so many of 60 stood still");
    for (index, client) in clients.iter().enumerate() {
        let start = client.got.windows(4).position(|it| it == b"\r\n\r\n").unwrap() + 4;
        assert!(client.got[start..start + 400_000] == [b's'; 400_000]);
        let rest = String::from_utf8_lossy(&client.got[start + 400_000..]);
        if index % 3 == 1 {
            assert_eq!(rest, "");
        } else {
            assert!(rest.matches("HTTP/1.1 200 ").count() == 2 && rest.contains(&format!("\r\n\r\n{said}HTTP/1.1 ")) && rest.ends_with("0\"}"), "{index}: {rest}");
        }
    }
}

/// How many of the `sent` bytes the server has read: all that Linux doesn't hold on either side.
fn read_of(sent: usize, stream: &TcpStream, server: &Server) -> usize {
    let (here, there) = (stream.local_addr().unwrap().port(), server.address.port());
    let table = std::fs::read_to_string("/proc/net/tcp").unwrap();
    let held = |from: u16, to: u16, which: usize| {
        let line = table.lines().map(|it| it.split_whitespace().collect::<Vec<_>>()).find(|it| it[1].ends_with(&format!(":{from:04X}")) && it[2].ends_with(&format!(":{to:04X}")));
        usize::from_str_radix(line.unwrap()[4].split(':').nth(which).unwrap(), 16).unwrap()
    };
    sent - held(here, there, 0) - held(there, here, 1)
}

/// Linux has no more room for what these clients send either, but it hears of them, since they only pause. So they are left alone: no more is read than the one look ahead.
#[test]
fn who_only_pauses_is_not_read() {
    const SIZE: usize = 3_000_000;
    let server = server();
    let (body, said) = upload(SIZE);
    let mut clients: Vec<Sender> = (0..4).map(|_| {
        let head = format!("GET /stream?n=8000000&length=8000000 HTTP/1.1\r\nHost: a\r\n\r\nPOST /upload HTTP/1.1\r\nContent-Length: {SIZE}\r\n{CLOSE}");
        let mut client = Sender::new(connect(&server), [head.as_bytes(), &body].concat(), true);
        while let Ok(count) = client.stream.write(&client.bytes[client.sent..]) {
            client.sent += count;
            if client.sent == client.bytes.len() {
                client.stream.shutdown(Shutdown::Write).unwrap();
                break;
            }
        }
        client
    }).collect();
    thread::sleep(Duration::from_millis(7_000));
    for client in &clients {
        let read = read_of(client.sent, &client.stream, &server);
        assert!(read <= (64 << 10) + 200, "{read} bytes of {}", client.sent);
    }
    clients.iter_mut().for_each(|it| it.moved_at = Instant::now());
    assert_eq!(go_on_until_the_end(&mut clients, Duration::from_secs(20)), 0);
    assert!(clients.iter().all(|it| it.got.len() > 8_000_000 && it.got.ends_with(said.as_bytes())));
}

#[test]
fn a_late_handler_blames_nobody() {
    let server = server_with("127.0.0.1:1".parse().unwrap(), |options| {
        options.pause_ms = 3_000;
        options.bytes_per_second = 1 << 40;
    });
    let mut stream = connect(&server);
    let (size, piece) = (8_000_000, 100_000);
    write!(stream, "POST /upload?late=5000 HTTP/1.1\r\nHost: a\r\nContent-Length: {size}\r\n\r\n").unwrap();
    // It may take three seconds in all, and needs half of that once somebody reads.
    let sent = thread::spawn(move || {
        stream.write_all(&vec![b'u'; size - 15 * piece]).unwrap();
        for _ in 0..15 {
            thread::sleep(Duration::from_millis(100));
            stream.write_all(&vec![b'u'; piece]).unwrap();
        }
        stream
    });
    let start = Instant::now();
    let answer = read_response(&mut sent.join().unwrap());
    assert!(start.elapsed() > Duration::from_secs(6), "it didn't have to wait");
    assert!(answer.0.starts_with("HTTP/1.1 200 ") && answer.1.starts_with(b"8000000 "), "{}", answer.0);
}

#[test]
fn whom_a_request_is_from() {
    let ask = |server: &Server, fields: &str| {
        let answer = ask(server, &format!("GET /who HTTP/1.1\r\n{fields}{CLOSE}"));
        answer.split("\r\n\r\n").nth(1).unwrap().to_string()
    };
    let direct = server();
    assert_eq!(ask(&direct, "CF-Connecting-IP: 9.9.9.9\r\nX-Forwarded-For: 9.9.9.9\r\n"), "Some(127.0.0.1)");
    let behind = server_with("127.0.0.1:1".parse().unwrap(), |options| options.client_header = Some("cf-connecting-ip".into()));
    for (fields, client) in [
        ("CF-Connecting-IP: 9.9.9.9\r\nX-Forwarded-For: 8.8.8.8\r\n", "Some(9.9.9.9)"),
        ("CF-Connecting-IP: ::ffff:9.9.9.9\r\n", "Some(9.9.9.9)"),
        ("CF-Connecting-IP: 2001:db8:1:2:3:4:5:6\r\n", "Some(2001:db8:1:2::)"),
        // If there are two, nobody knows which one is the proxy's word.
        ("CF-Connecting-IP: 1.1.1.1\r\nCF-Connecting-IP: 9.9.9.9\r\n", "None"),
        ("CF-Connecting-IP: 9.9.9.9\r\ncf-connecting-ip: 9.9.9.9\r\n", "None"),
        ("CF-Connecting-IP: 1.1.1.1, 9.9.9.9\r\n", "None"),
        ("CF-Connecting-IP: 9.9.9.9,\r\n", "None"),
        ("CF-Connecting-IP: 9.9.9.9:443\r\n", "None"),
        ("X-Forwarded-For: 8.8.8.8\r\n", "None"),
        ("CF-Connecting-IP: someone\r\n", "None"),
        ("CF-Connecting-IP:\r\n", "None"),
        ("", "None"),
    ] {
        assert_eq!(ask(&behind, fields), client, "{fields}");
    }
}

/// A WebSocket whose reader is too slow gets no more events, but is told why it ends.
#[test]
fn slow_sockets_are_told() {
    let server = server_with("127.0.0.1:1".parse().unwrap(), |options| options.client_memory = 2 << 20);
    let event = |index: u32| [&index.to_be_bytes()[..], &[b'e'; 1000]].concat();
    server.demo.log.append((0..20_000).map(event));
    let mut streams: Vec<TcpStream> = (0..20).map(|_| open_socket(&server, "/events?cursor=0")).collect();
    let start = Instant::now();
    while server.demo.consumers_gone.load(Ordering::SeqCst) == 0 {
        assert!(start.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(1));
    }
    thread::sleep(Duration::from_millis(300));
    let gone = server.demo.consumers_gone.load(Ordering::SeqCst);
    let mut told = 0;
    for stream in &mut streams {
        // The events come one after another, and what follows the last one is the reason.
        let mut next = 0;
        loop {
            let (first, payload) = read_long_frame(stream);
            if first == 0x82 && payload == b"too slow" {
                assert_eq!(read_long_frame(stream), (0x88, [&1008u16.to_be_bytes()[..], b"ConsumerTooSlow"].concat()));
                told += 1;
                break;
            }
            assert_eq!((first, &payload[..4]), (0x82, &u32::to_be_bytes(next)[..]));
            next += 1;
            if next == 20_000 {
                break;
            }
        }
    }
    println!("{gone} of 20 consumers were too slow, and {told} were told");
    assert!(told == gone && gone < 20, "{told} of {gone}");
}

fn read_long_frame(stream: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut start = [0; 2];
    stream.read_exact(&mut start).unwrap();
    let mut length = start[1] as usize;
    if length == 126 {
        let mut long = [0; 2];
        stream.read_exact(&mut long).unwrap();
        length = u16::from_be_bytes(long) as usize;
    }
    let mut payload = vec![0; length];
    stream.read_exact(&mut payload).unwrap();
    (start[0], payload)
}

/// Goes as a client does that crashes: with a reset. After a mere close the server still answers, as only one side has ended.
fn reset(stream: TcpStream) {
    assert_eq!(unsafe { c::setsockopt(stream.as_raw_fd(), 1, 13, &[1, 0], 8) }, 0);
}

fn wait_for_held(server: &Server, count: usize) {
    let start = Instant::now();
    while server.demo.held.lock().unwrap().len() < count {
        assert!(start.elapsed() < Duration::from_secs(10), "{count} answers aren't held");
        thread::sleep(Duration::from_millis(1));
    }
}

/// An answer that comes late, when its client has gone and another has its place in the loop, is for nobody. Only the slot's
/// generation keeps it from the other, who waits for an answer too.
#[test]
fn late_answers_reach_nobody_else() {
    const CLIENTS: usize = 8;
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = upstream.local_addr().unwrap();
    // Its answers are streams, whose second half waits until the first has been passed on.
    thread::spawn(move || for stream in upstream.incoming() {
        thread::spawn(move || {
            let mut stream = stream.unwrap();
            let head = read_head(&mut stream);
            let name = head.split(['/', ' ']).find(|it| it.contains("-of-")).unwrap();
            write!(stream, "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{name}\r\n", name.len()).unwrap();
            thread::sleep(Duration::from_millis(100));
            write!(stream, "1\r\n.\r\n0\r\n\r\n").unwrap();
        });
    });
    let mut wrong = Vec::new();
    for how in ["bytes", "group", "stream", "dropped", "socket", "upstream", "upload"] {
        let server = server_with(address, |_| {});
        let ask = |name: String, sends_all: bool| {
            let mut stream = connect(&server);
            let request = match how {
                "upload" => {
                    let body = format!("the body {name}");
                    let sent = if sends_all { &body[..] } else { &body[..body.len() - 3] };
                    format!("POST /hold-upload?as={name} HTTP/1.1\r\nContent-Length: {}\r\n{CLOSE}{sent}", body.len())
                }
                "socket" => format!("GET /hold?how=socket&as={name} HTTP/1.1\r\nHost: a\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
                    Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"),
                _ => format!("GET /hold?how={how}&as={name} HTTP/1.1\r\n{CLOSE}"),
            };
            stream.write_all(request.as_bytes()).unwrap();
            stream
        };
        let gone: Vec<TcpStream> = (0..CLIENTS).map(|index| ask(format!("secret-of-a{index}"), false)).collect();
        if how != "upload" {
            wait_for_held(&server, CLIENTS);
        }
        // Their connections close at once, so the next ones take their slots.
        gone.into_iter().for_each(reset);
        if how == "upload" {
            wait_for_held(&server, CLIENTS);
        }
        let mut others: Vec<TcpStream> = (0..CLIENTS).map(|index| ask(format!("own-of-b{index}"), true)).collect();
        wait_for_held(&server, 2 * CLIENTS);
        let mut held = std::mem::take(&mut *server.demo.held.lock().unwrap());
        // The late ones first
        held.sort_by_key(|(name, _)| !name.contains("-of-a"));
        for (_, answer) in held {
            answer();
        }
        for (index, stream) in others.iter_mut().enumerate() {
            let mut got = Vec::new();
            let mut buffer = [0; 4096];
            while !String::from_utf8_lossy(&got).contains(&format!("own-of-b{index}")) {
                match stream.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(size) => got.extend_from_slice(&buffer[..size]),
                }
            }
            let got = String::from_utf8_lossy(&got).into_owned();
            let is_own = got.contains(&format!("own-of-b{index}")) && !got.contains("secret");
            if !is_own || !(got.starts_with("HTTP/1.1 200 ") || got.starts_with("HTTP/1.1 101 ")) {
                wrong.push(format!("{how}: b{index} got {:?}", got.split("\r\n\r\n").last().unwrap()));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// How a body ends whose last data is what fills the queue: what stands before it in the head, all up to its last data, how
/// long the rest waits, and the rest. The queue is emptied only after 300 ms.
struct Ending {
    name: String,
    field: String,
    data: Vec<u8>,
    size: usize,
    wait: u64,
    rest: &'static [u8],
}

fn endings() -> Vec<Ending> {
    let mut endings = Vec::new();
    // The queue is full with 262144 bytes, and pieces of up to 65536 come in.
    for sizes in [&[262_144][..], &[262_143, 1], &[262_143, 2], &[200_000, 100_000], &[65_536, 65_536, 65_536, 65_536], &[327_679]] {
        let size: usize = sizes.iter().sum();
        let field = format!("Content-Length: {size}");
        endings.push(Ending { name: format!("{sizes:?} with a length"), field, data: vec![b'x'; size], size, wait: 0, rest: b"" });
        let mut data = Vec::new();
        for (index, size) in sizes.iter().enumerate() {
            data.extend_from_slice(if index > 0 { b"\r\n" } else { b"" });
            data.extend_from_slice(format!("{size:x}\r\n").as_bytes());
            data.resize(data.len() + size, b'x');
        }
        // The rest is there already, comes while the queue is full, or after it has been emptied.
        for wait in [0, 100, 600] {
            for rest in [&b"\r\n0\r\n\r\n"[..], b"\r\n0\r\nX-Sum: 1\r\nX-More: 2\r\n\r\n"] {
                let name = format!("chunks of {sizes:?}, and {} bytes after {wait} ms", rest.len());
                endings.push(Ending { name, field: "Transfer-Encoding: chunked".into(), data: data.clone(), size, wait, rest });
            }
        }
    }
    endings
}

fn write_ending(stream: &mut TcpStream, ending: &Ending) {
    let mut bytes = ending.data.clone();
    if ending.wait == 0 {
        bytes.extend_from_slice(ending.rest);
        stream.write_all(&bytes).unwrap();
    } else {
        stream.write_all(&bytes).unwrap();
        thread::sleep(Duration::from_millis(ending.wait));
        stream.write_all(ending.rest).unwrap();
    }
}

#[test]
fn uploads_that_end_as_the_queue_fills() {
    let server = server_with("127.0.0.1:1".parse().unwrap(), |options| options.pause_ms = 5_000);
    thread::scope(|scope| for ending in endings() {
        let server = &server;
        scope.spawn(move || {
            let mut stream = connect(server);
            write!(stream, "POST /upload?late=300 HTTP/1.1\r\nHost: a\r\n{}\r\n\r\n", ending.field).unwrap();
            write_ending(&mut stream, &ending);
            let start = Instant::now();
            let (head, body) = read_response(&mut stream);
            assert!(head.starts_with("HTTP/1.1 200 ") && body.starts_with(format!("{} ", ending.size).as_bytes()), "{}: {head}", ending.name);
            assert!(start.elapsed() < Duration::from_secs(3), "{}: {:?}", ending.name, start.elapsed());
            // Nothing of it is left before the next request.
            stream.write_all(b"GET /hello HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
            assert!(read_response(&mut stream).0.starts_with("HTTP/1.1 200 "), "{}", ending.name);
        });
    });
}

/// A body that turns out to be longer than what is gathered is read as it comes, from its first byte on. One that isn't is there at once, as is one that says how long it is.
#[test]
fn bodies_that_turn_out_to_be_long() {
    let server = server_with("127.0.0.1:1".parse().unwrap(), |options| options.pause_ms = 5_000);
    thread::scope(|scope| for max in [1usize, 1000, 300_000] {
        for size in [max - 1, max, max + 1, max + 70_000, max + 400_000, 3 * max + 1_000_000] {
            for (chunk, wait, late) in [(size, 0, 0), (size, 0, 200), (max, 0, 0), (max, 20, 0), (max + 1, 20, 100), (777_777, 0, 50), (0, 0, 0)] {
                let server = &server;
                // Those are many, and each has a thread here.
                if chunk > 0 && size / chunk > 100 {
                    continue;
                }
                scope.spawn(move || {
                    let what = format!("{size} bytes in chunks of {chunk}, after {wait} ms each and read {late} ms later, of which {max} are gathered");
                    let (body, said) = upload(size);
                    let field = if chunk == 0 { format!("Content-Length: {size}") } else { "Transfer-Encoding: chunked".to_string() };
                    let mut bytes = Vec::new();
                    if chunk == 0 {
                        bytes.extend_from_slice(&body);
                    }
                    let mut stream = connect(server);
                    write!(stream, "POST /either?max={max}&late={late} HTTP/1.1\r\nHost: a\r\n{field}\r\n\r\n").unwrap();
                    for piece in body.chunks(chunk.max(1)).filter(|_| chunk > 0) {
                        bytes.extend_from_slice(format!("{:x}\r\n", piece.len()).as_bytes());
                        bytes.extend_from_slice(piece);
                        bytes.extend_from_slice(b"\r\n");
                        if wait > 0 {
                            stream.write_all(&bytes).unwrap();
                            bytes.clear();
                            thread::sleep(Duration::from_millis(wait));
                        }
                    }
                    if chunk > 0 {
                        bytes.extend_from_slice(b"0\r\n\r\n");
                    }
                    // The next request may stand right behind it.
                    bytes.extend_from_slice(b"GET /hello HTTP/1.1\r\nHost: a\r\n\r\n");
                    stream.write_all(&bytes).unwrap();
                    let (head, answer) = read_response(&mut stream);
                    let answer = String::from_utf8(answer).unwrap();
                    let wanted = if size <= max { format!("at once: {said}") } else { said };
                    assert!(head.starts_with("HTTP/1.1 200 ") && answer == wanted, "{what}: {head}{answer}, and not {wanted}");
                    assert!(read_response(&mut stream).0.starts_with("HTTP/1.1 200 "), "{what}");
                });
            }
        }
    });
    // One that is cut short after it has been handed on
    let mut stream = connect(&server);
    stream.write_all(format!("POST /either?max=1000 HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n7d0\r\n{}", "x".repeat(1500)).as_bytes()).unwrap();
    assert!(eventually(5, || server.demo.streamed.load(Ordering::SeqCst) >= 1500));
    let before = server.demo.failed_reads.load(Ordering::SeqCst);
    drop(stream);
    assert!(eventually(5, || server.demo.failed_reads.load(Ordering::SeqCst) == before + 1));
}

/// Whoever has a body that nobody reads yet hears once if it is cut short: by a reset, wherever that is, and by an end that isn't behind more than the server takes unasked. Somebody who has closed after much more
/// is only found out by reading. No time limit ends it meanwhile.
#[test]
fn a_body_that_nobody_reads_yet() {
    let server = server_with("127.0.0.1:1".parse().unwrap(), |options| (options.pause_ms, options.bytes_per_second) = (500, 100_000_000));
    let begin = |name: &str, sent: usize| {
        let mut stream = connect(&server);
        let count = server.demo.unread.lock().unwrap().len();
        write!(stream, "POST /not-yet?name={name} HTTP/1.1\r\nHost: a\r\nContent-Length: 9000000\r\n\r\n").unwrap();
        // What doesn't fit anywhere isn't sent.
        stream.set_nonblocking(true).unwrap();
        let mut left = sent;
        let start = Instant::now();
        while left > 0 && start.elapsed() < Duration::from_millis(300) {
            left -= stream.write(&vec![b'x'; left.min(100_000)]).unwrap_or(0);
        }
        stream.set_nonblocking(false).unwrap();
        assert!(eventually(5, || server.demo.unread.lock().unwrap().len() == count + 1));
        (stream, sent - left)
    };
    let broken = |name: &str| server.demo.broken.lock().unwrap().iter().filter(|one| *one == name).count();
    let (short, _) = begin("short", 100_000);
    let (long, sent) = begin("long", 8_000_000);
    let (gone, _) = begin("gone", 8_000_000);
    let (full, _) = begin("full", 8_000_000);
    assert!(sent > 300_000 && sent < 8_000_000, "{sent}");
    // Much longer than a body may pause whose server reads it. The short one has paused itself.
    thread::sleep(Duration::from_millis(1500));
    assert_eq!((broken("short"), broken("long"), broken("gone"), broken("full")), (1, 0, 0, 0));
    drop(short);
    let (ended, _) = begin("ended", 1000);
    drop(ended);
    assert!(eventually(5, || broken("ended") == 1));
    reset(gone);
    assert!(eventually(5, || broken("gone") == 1), "a reset is noticed");
    drop(full);
    // Linux still has what it had sent before that, and tells nobody that nothing comes after it.
    thread::sleep(Duration::from_millis(300));
    assert_eq!(broken("full"), 0);
    // Whoever reads finds out at once, and what the others send goes on.
    let mut bodies: Vec<_> = server.demo.unread.lock().unwrap().drain(..).collect();
    let read = |body: &mut Incoming| {
        let mut count = 0;
        loop {
            match body.read_within(Duration::from_secs(5)) {
                Ok(Some(piece)) => count += piece.len(),
                Ok(None) => return (count, true),
                Err(_) => return (count, false),
            }
        }
    };
    let (_reply, mut body) = bodies.remove(3);
    let (count, is_whole) = read(&mut body);
    assert!(count > 1_000_000 && !is_whole && eventually(5, || broken("full") == 1), "{count}");
    let rest = thread::spawn({
        let mut long = long.try_clone().unwrap();
        move || long.write_all(&vec![b'x'; 9_000_000 - sent]).is_ok()
    });
    let (reply, mut body) = bodies.remove(1);
    assert_eq!(read(&mut body), (9_000_000, true));
    assert!(rest.join().unwrap());
    reply.answer(Response::text(200, "all of it"));
    let mut long = long;
    assert!(read_response(&mut long).0.starts_with("HTTP/1.1 200 "));
    // One that is broken already says so at once, and one that nobody wants any more doesn't.
    let (_, body) = &bodies[0];
    let line = body.line();
    bodies.clear();
    let said = Arc::new(AtomicUsize::new(0));
    line.when_broken(Box::new({ let said = said.clone(); move || drop(said.fetch_add(1, Ordering::SeqCst)) }));
    assert_eq!((said.load(Ordering::SeqCst), broken("long"), broken("short"), broken("gone")), (1, 0, 1, 1));
}

/// The same for what the client reads.
#[test]
fn responses_that_end_as_the_queue_fills() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = server_with(listener.local_addr().unwrap(), |_| {});
    thread::spawn(move || for stream in listener.incoming() {
        thread::spawn(move || {
            let mut stream = stream.unwrap();
            let endings = endings();
            loop {
                let mut head = Vec::new();
                let mut byte = [0];
                while !head.ends_with(b"\r\n\r\n") {
                    if stream.read(&mut byte).unwrap_or(0) == 0 {
                        return;
                    }
                    head.push(byte[0]);
                }
                let head = String::from_utf8(head).unwrap();
                let which = head.split(['/', ' ']).find_map(|it| it.parse::<usize>().ok()).unwrap();
                write!(stream, "HTTP/1.1 200 OK\r\n{}\r\n\r\n", endings[which].field).unwrap();
                write_ending(&mut stream, &endings[which]);
            }
        });
    });
    thread::scope(|scope| for (index, ending) in endings().into_iter().enumerate() {
        let server = &server;
        scope.spawn(move || {
            let mut stream = connect(server);
            let start = Instant::now();
            write!(stream, "GET /through?to=/{index}&late=300&head_ms=60000&pause_ms=60000 HTTP/1.1\r\nHost: a\r\n\r\nGET /hello HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
            let head = read_head(&mut stream);
            assert!(head.starts_with("HTTP/1.1 200 "), "{}: {head}", ending.name);
            let size = if head.contains("chunked") { read_chunks(&mut stream) } else {
                stream.read_exact(&mut vec![0; ending.size]).unwrap();
                ending.size
            };
            assert_eq!(size, ending.size, "{}", ending.name);
            // The answer to the next request shows that this one has ended for the server too.
            assert!(read_response(&mut stream).0.starts_with("HTTP/1.1 200 "), "{}", ending.name);
            // It takes 1 s. An end that nobody noticed takes the 60 s of the limits.
            assert!(start.elapsed() < Duration::from_secs(15), "{}: {:?}", ending.name, start.elapsed());
        });
    });
}

/// Whether this process runs only this test. If not, it runs it in another that does.
fn is_alone(test: &str) -> bool {
    if std::env::var_os("ALONE").is_some() {
        return true;
    }
    let program = std::env::current_exe().unwrap();
    let output = std::process::Command::new(program).args(["--exact", test, "--nocapture"]).env("ALONE", "1").output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}{}", String::from_utf8_lossy(&output.stderr));
    print!("{text}");
    false
}

/// The most memory that this process has had since the last call, in bytes.
fn peak() -> usize {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find_map(|it| it.strip_prefix("VmHWM:")).unwrap();
    std::fs::write("/proc/self/clear_refs", "5").unwrap();
    line.trim().trim_end_matches(" kB").parse::<usize>().unwrap() * 1024
}

/// The kernel takes a known part of an answer that nobody reads. By itself it takes some 4 MB, and up to 32 MB from upstream.
#[test]
fn kernel_buffers() {
    let sent = Arc::new(AtomicUsize::new(0));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let theirs = sent.clone();
    thread::spawn(move || {
        let mut stream = listener.accept().unwrap().0;
        read_head(&mut stream);
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100000000\r\n\r\n").unwrap();
        while let Ok(size) = stream.write(&[b'x'; 10_000]) {
            theirs.fetch_add(size, Ordering::SeqCst);
        }
    });
    let server = server_with(address, |_| {});
    let mut streamed = connect(&server);
    write!(streamed, "GET /stream?n=100000000 HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    let mut passed_on = connect(&server);
    write!(passed_on, "GET /through?to=/x HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    thread::sleep(Duration::from_millis(1_000));
    // Twice what each of the ends takes that the server has set, the client's own 128 KiB, and what http holds.
    let taken = server.demo.taken.load(Ordering::SeqCst);
    assert!(taken > 100_000 && taken < 800_000, "{taken}");
    // Upstream the sender's own buffer is this test's, up to 4 MB.
    let sent = sent.load(Ordering::SeqCst);
    println!("{taken} bytes of a stream and {sent} from upstream are under way");
    assert!(sent > 100_000 && sent < 6_000_000, "{sent}");
}

/// Strangers have a server hold as much as they can. With each way it would be 50 MiB or more, if only one kind of buffer
/// weren't counted.
#[test]
fn memory_is_bounded() {
    if !is_alone("memory_is_bounded") {
        return;
    }
    let body = vec![b'x'; 1_000_000];
    let mut chunk = format!("Transfer-Encoding: chunked\r\n\r\n{:x}\r\n", body.len()).into_bytes();
    chunk.extend_from_slice(&body);
    let mut counted = b"Content-Length: 1000001\r\n\r\n".to_vec();
    counted.extend_from_slice(&body);
    let mut tiny = b"Transfer-Encoding: chunked\r\n\r\n".to_vec();
    tiny.extend(b"1\r\nx\r\n".repeat(200_000));
    let query = "ab=cd&".repeat(1000);
    let ways = [
        ("bodies in chunks", 200, "POST /echo?max=2000000", chunk.clone()),
        ("bodies with a length", 200, "POST /echo?max=2000000", counted),
        ("uploads that nobody reads yet", 300, "POST /upload?late=1500", chunk.clone()),
        ("uploads in chunks of one byte", 300, "POST /upload?late=1500", tiny),
        ("heads with a thousand parameters", 1000, &format!("POST /echo?{query}"), b"Content-Length: 1\r\n\r\n".to_vec()),
        ("bodies that a handler works on", 200, "POST /keep?max=2000000&ms=1500", {
            let mut whole = chunk;
            whole.extend_from_slice(b"\r\n0\r\n\r\n");
            whole
        }),
        ("answers that nobody reads", 200, "GET /bytes?n=1000000", b"\r\n".to_vec()),
        ("answers from upstream that nobody reads", 300, "GET /through?to=/big", b"\r\n".to_vec()),
    ];
    // It has all of its answer in one place.
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = proxy.local_addr().unwrap();
    let big: &'static [u8] = Vec::leak([&b"HTTP/1.1 200 OK\r\nContent-Length: 1000000\r\n\r\n"[..], &body].concat());
    thread::spawn(move || for stream in proxy.incoming() {
        thread::spawn(move || {
            let mut stream = stream.unwrap();
            read_head(&mut stream);
            let _ = stream.write_all(big);
        });
    });
    let mut wrong = Vec::new();
    for (name, clients, start, rest) in ways {
        let server = server_with(address, |options| {
            options.memory = 16 << 20;
            // Here one client may have all of it.
            options.client_connections = 10_000;
            options.pause_ms = 60_000;
            // Otherwise the kernel takes a quarter of an answer.
            options.send_buffer = 16 * 1024;
        });
        assert!(ask(&server, &format!("GET /hello HTTP/1.1\r\n{CLOSE}")).starts_with("HTTP/1.1 200 "));
        peak();
        let before = resident();
        let mut request = format!("{start} HTTP/1.1\r\nHost: a\r\n").into_bytes();
        request.extend_from_slice(&rest);
        let next = AtomicUsize::new(0);
        let kept = Mutex::new(Vec::new());
        let slowest = thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| while next.fetch_add(1, Ordering::SeqCst) < clients {
                    let mut stream = connect(&server);
                    stream.set_write_timeout(Some(Duration::from_millis(300))).unwrap();
                    // It may be cut off, or never read.
                    let _ = stream.write_all(&request);
                    kept.lock().unwrap().push(stream);
                });
            }
            // Someone else asks for something small all the while.
            let mut slowest = Duration::ZERO;
            let mut refused = 0;
            for _ in 0..30 {
                let start = Instant::now();
                let answer = ask(&server, &format!("GET /hello HTTP/1.1\r\n{CLOSE}"));
                refused += !answer.starts_with("HTTP/1.1 200 ") as usize;
                slowest = slowest.max(start.elapsed());
                thread::sleep(Duration::from_millis(50));
            }
            if refused > 0 {
                wrong.push(format!("{name}: {refused} of 30 small requests were refused"));
            }
            slowest
        });
        let grown = peak().saturating_sub(before) >> 20;
        println!("{clients} {name}: {grown} MiB more, and others waited at most {slowest:?}");
        if grown > 40 {
            wrong.push(format!("{name}: {grown} MiB"));
        }
        assert!(kept.lock().unwrap().len() == clients);
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Many answers get stuck in the same second (see `who_sends_on_gets_the_answer`), and what is then read of the next requests is no more than there may be for all.
#[test]
fn what_is_read_ahead_counts() {
    if !is_alone("what_is_read_ahead_counts") {
        return;
    }
    const CLIENTS: usize = 200;
    let server = server_with("127.0.0.1:1".parse().unwrap(), |options| {
        options.memory = 16 << 20;
        // So all of them may stay as long as nothing is read ahead.
        options.send_buffer = 16 * 1024;
        options.grace_ms = 100;
    });
    let piece = [b'x'; 64 << 10];
    let mut clients: Vec<TcpStream> = (0..CLIENTS).map(|_| {
        let mut stream = connect(&server);
        // Its own kernel needn't take much.
        assert_eq!(unsafe { c::setsockopt(stream.as_raw_fd(), 1, 7, &[64 << 10, 0], 4) }, 0);
        stream.write_all(b"GET /stream?n=100000000 HTTP/1.1\r\nHost: a\r\n\r\nPOST /upload HTTP/1.1\r\nHost: a\r\nContent-Length: 100000000\r\n\r\n").unwrap();
        stream.set_nonblocking(true).unwrap();
        stream
    }).collect();
    // Until neither kernel has any more room.
    for _ in 0..10 {
        for stream in &mut clients {
            while stream.write(&piece).is_ok() {}
        }
        thread::sleep(Duration::from_millis(50));
    }
    peak();
    let before = resident();
    for stream in &mut clients {
        // From now on its kernel throws away whatever comes, as if it had too short a way to live (`IP_MINTTL`). It has room for more of the answer, and nobody hears what became of that.
        assert_eq!(unsafe { c::setsockopt(stream.as_raw_fd(), 0, 21, &[255, 0], 4) }, 0);
        let _ = stream.read(&mut vec![0; 1 << 20]);
    }
    thread::sleep(Duration::from_millis(3_500));
    let grown = peak().saturating_sub(before) >> 20;
    println!("{CLIENTS} stuck answers: {grown} MiB more");
    // It was 30 to 34 MiB when nobody looked at the limit before all of them had been read.
    assert!((5..=20).contains(&grown), "{grown} MiB");
    assert!(ask(&server, &format!("GET /hello HTTP/1.1\r\n{CLOSE}")).starts_with("HTTP/1.1 200 "));
}

/// What an upstream sends to clients that read nothing counts for them as it comes, and not once there is much of it, or when
/// something else happens. So it is by `memory` and `client_memory` how many of them stay, and the others' connections with the
/// upstream close.
#[test]
fn what_is_passed_on_counts() {
    const CLIENTS: usize = 64;
    // The first half has the clients' connections wait, and the second isn't enough to have the upstream's wait, too.
    const HALVES: [usize; 2] = [200_000, 150_000];
    const LIMIT: usize = CLIENTS * 170_000;
    // An eighth more may be there, and each has all but what its own socket took, which is 64 KiB.
    const MOST: usize = LIMIT * 9 / 8 / (HALVES[0] + HALVES[1] - (64 << 10));
    for (name, memory, client_memory) in [("memory", LIMIT, 1 << 30), ("client_memory", 1 << 30, LIMIT)] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let upstream = listener.local_addr().unwrap();
        let open = Arc::new(AtomicUsize::new(0));
        let step = Arc::new(AtomicUsize::new(0));
        let theirs = (open.clone(), step.clone());
        thread::spawn(move || for stream in listener.incoming().take(CLIENTS) {
            let (open, step) = theirs.clone();
            thread::spawn(move || {
                let mut stream = stream.unwrap();
                read_head(&mut stream);
                open.fetch_add(1, Ordering::SeqCst);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000000\r\n\r\n");
                for (index, size) in HALVES.into_iter().enumerate() {
                    while step.load(Ordering::SeqCst) < index {
                        thread::sleep(Duration::from_millis(1));
                    }
                    let _ = stream.write_all(&vec![b'x'; size]);
                }
                // The rest never comes. This ends once the server has had enough of its client.
                let _ = stream.read(&mut [0]);
                open.fetch_sub(1, Ordering::SeqCst);
            });
        });
        let server = server_with(upstream, |options| {
            (options.memory, options.client_memory) = (memory, client_memory);
            options.send_buffer = 16 * 1024;
        });
        let mut clients: Vec<TcpStream> = (0..CLIENTS).map(|_| connect(&server)).collect();
        for stream in &mut clients {
            assert_eq!(unsafe { c::setsockopt(stream.as_raw_fd(), 1, 8, &[32 << 10, 0], 4) }, 0);
            // For the upstream's pause there is another limit, which must not be what ends them.
            stream.write_all(b"GET /through?to=/x&pause_ms=120000 HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
        }
        // Each has a head, or was cut off.
        for stream in &mut clients {
            let _ = stream.peek(&mut [0]);
        }
        // If something of the first half is still on its way after that, this shows less, but nothing wrong.
        thread::sleep(Duration::from_millis(200));
        let before = open.load(Ordering::SeqCst);
        step.store(1, Ordering::SeqCst);
        let start = Instant::now();
        while open.load(Ordering::SeqCst) > MOST {
            let left = open.load(Ordering::SeqCst);
            assert!(start.elapsed() < Duration::from_secs(20), "{name}: {left} of {before} stay, and at most {MOST} may");
            thread::sleep(Duration::from_millis(5));
        }
        println!("{name}: {} of {before} stay, at most {MOST} may", open.load(Ordering::SeqCst));
        drop(clients);
        drop(server);
        while open.load(Ordering::SeqCst) > 0 {
            assert!(start.elapsed() < Duration::from_secs(60), "{name}: the server is gone, and its upstream still has connections");
            thread::sleep(Duration::from_millis(5));
        }
    }
}

/// Answers count from the moment that they are made. The loop was busy while many asked, or while others answered many that have
/// asked for more already, so all of them come in one turn.
#[test]
fn answers_of_one_turn_count() {
    if !is_alone("answers_of_one_turn_count") {
        return;
    }
    const CLIENTS: usize = 15;
    const SIZE: usize = 8 << 20;
    for is_second in [false, true] {
        let server = server_with("127.0.0.1:1".parse().unwrap(), |options| {
            options.memory = 16 << 20;
            options.client_memory = 1 << 30;
            options.send_buffer = 16 * 1024;
        });
        let mut busy = connect(&server);
        let mut clients: Vec<TcpStream> = (0..CLIENTS).map(|_| connect(&server)).collect();
        if is_second {
            for stream in &mut clients {
                write!(stream, "GET /hold?as=x&how=bytes HTTP/1.1\r\nHost: a\r\n\r\nGET /shared?n={SIZE} HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
            }
            wait_for_held(&server, CLIENTS);
        }
        assert!(ask(&server, &format!("GET /hello HTTP/1.1\r\n{CLOSE}")).starts_with("HTTP/1.1 200 "));
        peak();
        let before = resident();
        busy.write_all(b"GET /block?ms=500 HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
        // If the rest takes longer than the loop is busy, this shows less, but nothing wrong.
        while server.demo.blocked.load(Ordering::SeqCst) == 0 {
            thread::sleep(Duration::from_millis(1));
        }
        for (_, answer) in server.demo.held.lock().unwrap().drain(..) {
            answer();
        }
        for stream in &mut clients {
            if !is_second {
                write!(stream, "GET /bytes?n={SIZE} HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
            }
        }
        assert_eq!(read_response(&mut busy).1, b"blocked");
        // Whoever comes now is served after all of them.
        ask(&server, &format!("GET /hello HTTP/1.1\r\n{CLOSE}"));
        // One more than fits, and an eighth. All of them have 120 MiB.
        let grown = peak().saturating_sub(before);
        println!("{CLIENTS} answers of {SIZE} bytes took {} KiB at most{}", grown / 1024, if is_second { ", as second ones" } else { "" });
        assert!(grown < 48 << 20, "{grown}");
        // Each was taken as soon as it was made, so there was room for the next request, too. In the other round no event comes in
        // between, and those that would be too much are refused.
        if !is_second {
            for stream in &mut clients {
                let mut start = [0; 12];
                assert!(stream.read(&mut start).unwrap_or(0) == 0 || &start == b"HTTP/1.1 200", "{:?}", String::from_utf8_lossy(&start));
            }
        }
    }
}

/// A client that leaves takes nothing along: what a handler has of its request, and what is left of a body on its way to an upstream,
/// count until they are gone. If the body was cut short they are gone at once. And the rest of a body counts, too, if the answer comes
/// before it.
#[test]
fn requests_of_leavers_count() {
    if !is_alone("requests_of_leavers_count") {
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    assert_eq!(unsafe { c::setsockopt(listener.as_raw_fd(), 1, 8, &[8 << 10, 0], 4) }, 0);
    let upstream = listener.local_addr().unwrap();
    let heads = Arc::new(AtomicUsize::new(0));
    let theirs = heads.clone();
    // It reads the head of each request and no more, and begins an answer to some.
    thread::spawn(move || {
        let mut kept = Vec::new();
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let is_answered = read_head(&mut stream).contains("/early ");
            theirs.fetch_add(1, Ordering::SeqCst);
            if is_answered {
                // Once all of the body has come, so that nothing but its length matters.
                thread::sleep(Duration::from_millis(5));
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\nearly");
            }
            kept.push(stream);
        }
    });
    let mut wrong = Vec::new();
    // More than the sockets on both sides take, and http hands to them. What is left waits in between.
    const SENT: usize = 450_000;
    for (name, start, length, leaves) in [
        ("requests that a handler has", "POST /keep?max=2000000&ms=10000", SENT, true),
        ("whole bodies for an upstream", "POST /through?to=/x&head_ms=60000&pause_ms=60000", SENT, true),
        ("cut bodies for an upstream", "POST /through?to=/x&head_ms=60000&pause_ms=60000", 1_000_000, true),
        ("bodies of answered requests", "POST /through?to=/early&head_ms=60000&pause_ms=60000", SENT, false),
    ] {
        // Otherwise the kernel's part, which counts, is as large as what waits in between.
        let client = ClientOptions { send_buffer: 8 * 1024, ..ClientOptions::new() };
        let server = server_and_client_with(upstream, &client, |options| {
            options.memory = 16 << 20;
            options.client_memory = 1 << 30;
        });
        let mut request = format!("{start} HTTP/1.1\r\nHost: a\r\nContent-Length: {length}\r\n\r\n").into_bytes();
        request.resize(request.len() + SENT, b'x');
        assert!(ask(&server, &format!("GET /hello HTTP/1.1\r\n{CLOSE}")).starts_with("HTTP/1.1 200 "));
        peak();
        let before = resident();
        let (mut refused, mut stay) = (0, Vec::new());
        let taken = || server.demo.kept.load(Ordering::SeqCst) + heads.load(Ordering::SeqCst);
        // Each group alone has less than `memory`.
        for _ in 0..20 {
            let there = taken();
            let mut group: Vec<TcpStream> = (0..16).map(|_| connect(&server)).collect();
            for stream in &mut group {
                // It may be refused before it has sent all.
                let _ = stream.write_all(&request);
                stream.set_read_timeout(Some(Duration::from_millis(1))).unwrap();
            }
            let start = Instant::now();
            let mut waiting: Vec<&mut TcpStream> = group.iter_mut().collect();
            while taken() - there < waiting.len() {
                let mut first = [0; 12];
                let all = waiting.len();
                waiting.retain_mut(|stream| stream.read(&mut first).is_err_and(|error| error.kind() == ErrorKind::WouldBlock));
                refused += all - waiting.len();
                assert!(start.elapsed() < Duration::from_secs(20), "{name}: neither taken nor refused");
            }
            // A reset throws away what the server hasn't read yet, so without this wait it shows less, but nothing wrong.
            thread::sleep(Duration::from_millis(100));
            if leaves {
                group.into_iter().for_each(reset);
            } else {
                stay.append(&mut group);
            }
        }
        // Whoever comes now is served after all of them have left, or refused as they were.
        ask(&server, &format!("GET /hello HTTP/1.1\r\n{CLOSE}"));
        let grown = peak().saturating_sub(before) >> 20;
        println!("320 {name}: {grown} MiB more, {refused} have an answer");
        // An eighth more than `memory`, and what else a server and a few hundred connections take
        if grown > 24 {
            wrong.push(format!("{name}: {grown} MiB"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Each request gives back what it took, whether its client stays or leaves. All of them have 40 MB, and at once there may be 4 MiB.
#[test]
fn memory_comes_back() {
    let server = server_with("127.0.0.1:1".parse().unwrap(), |options| options.memory = 4 << 20);
    let mut request = b"POST /keep?max=2000000&ms=1 HTTP/1.1\r\nHost: a\r\nContent-Length: 1000000\r\n\r\n".to_vec();
    request.resize(request.len() + 1_000_000, b'x');
    let mut stream = connect(&server);
    for index in 0..20 {
        let mut leaver = connect(&server);
        leaver.write_all(&request).unwrap();
        let start = Instant::now();
        while server.demo.kept.load(Ordering::SeqCst) <= 2 * index {
            assert!(start.elapsed() < Duration::from_secs(20), "the {index}th isn't taken");
            thread::sleep(Duration::from_millis(1));
        }
        reset(leaver);
        // As long as its handler has it, it counts. On a busy machine that may be for longer.
        assert!(eventually(20, || server.demo.given_back.load(Ordering::SeqCst) == 2 * index + 1));
        stream.write_all(&request).unwrap();
        assert_eq!(read_response(&mut stream).1, b"1000000");
    }
}

/// The reader of an upload is slower than its sender, who then has to wait.
#[test]
fn memory_slow_upload_reader() {
    let server = server();
    let before = resident();
    let mut stream = connect(&server);
    let size = 60_000_000;
    let body = vec![b'x'; size];
    let mut out = stream.try_clone().unwrap();
    let writer = thread::spawn(move || {
        out.write_all(format!("POST /upload?ms=1 HTTP/1.1\r\nHost: a\r\nContent-Length: {size}\r\n\r\n").as_bytes()).unwrap();
        out.write_all(&body).unwrap();
    });
    thread::sleep(Duration::from_millis(400));
    let grown = resident().saturating_sub(before);
    let so_far = server.demo.streamed.load(Ordering::Relaxed);
    assert!(read_response(&mut stream).1.starts_with(format!("{size} ").as_bytes()));
    writer.join().unwrap();
    assert!(so_far < size as u64 / 2, "{so_far}");
    println!("memory grew by {} KiB with the sender's own 58594 KiB, {} KiB read by then", grown / 1024, so_far / 1024);
}

/// A thread that gives up its read of a body and reads again gets all of it, whether the sender stalls or not, and hears of one that has gone.
#[test]
fn reads_that_give_up() {
    let server = server();
    let sum = |bytes: &[u8]| bytes.iter().fold(0u64, |sum, &it| sum.wrapping_mul(31).wrapping_add(it as u64));
    for (framing, wire) in [("Content-Length: 11", &b"hello again"[..]), ("Transfer-Encoding: chunked", b"6\r\nhello \r\n5\r\nagain\r\n0\r\n\r\n")] {
        let head = format!("POST /upload?within=5 HTTP/1.1\r\nHost: a\r\n{framing}\r\n\r\n");
        let mut stream = connect(&server);
        stream.write_all(head.as_bytes()).unwrap();
        for piece in wire.chunks(wire.len() / 3 + 1) {
            thread::sleep(Duration::from_millis(100));
            stream.write_all(piece).unwrap();
        }
        let answer = String::from_utf8(read_response(&mut stream).1).unwrap();
        let (all, gave_up) = answer.split_once(", gave up ").unwrap();
        assert_eq!(all, format!("11 {}", sum(b"hello again")), "{framing}");
        // 300 ms in reads of 5 are up to 60, and more if a busy machine makes the pauses longer. Reads that don't wait at all would be a hundred thousand.
        assert!((1..5000).contains(&gave_up.parse::<usize>().unwrap()), "{answer}");
        // The connection is as good as before.
        stream.write_all(b"GET /hello HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
        assert!(read_response(&mut stream).0.starts_with("HTTP/1.1 200 "));

        let failed = server.demo.failed_reads.load(Ordering::SeqCst);
        let mut stream = connect(&server);
        stream.write_all(head.as_bytes()).unwrap();
        stream.write_all(&wire[..4]).unwrap();
        thread::sleep(Duration::from_millis(50));
        drop(stream);
        let since = Instant::now();
        while server.demo.failed_reads.load(Ordering::SeqCst) == failed {
            assert!(since.elapsed() < Duration::from_secs(20), "the reader never hears that its sender has gone");
            thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn many_answers_at_once() {
    let server = server();
    let mut streams: Vec<TcpStream> = (0..200).map(|_| connect(&server)).collect();
    for _ in 0..20 {
        for stream in &mut streams {
            stream.write_all(b"GET /synced HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
        }
        for stream in &mut streams {
            assert_eq!(read_response(stream).1, b"{}");
        }
    }
}

#[test]
fn time_limits() {
    let server = server_with("127.0.0.1:1".parse().unwrap(), |options| {
        options.head_ms = 1_000;
        options.idle_ms = 2_000;
        options.pause_ms = 1_000;
        options.bytes_per_second = 1 << 20;
    });
    let time = |request: &str| {
        let start = Instant::now();
        let answer = ask(&server, request);
        (answer.lines().next().unwrap_or("").to_string(), start.elapsed().as_secs_f32())
    };
    let near = |time: f32, seconds: f32| time > seconds - 0.1 && time < seconds + 2.2;
    let (answer, passed) = time("");
    assert!(answer.is_empty() && near(passed, 1.0), "{answer} {passed}");
    let (answer, passed) = time("GET / HT");
    assert!(answer.starts_with("HTTP/1.1 408 ") && near(passed, 1.0), "{answer} {passed}");
    let (answer, passed) = time("POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 9\r\n\r\nabc");
    assert!(answer.starts_with("HTTP/1.1 408 ") && near(passed, 1.0), "{answer} {passed}");
    let (answer, passed) = time("GET /hello HTTP/1.1\r\nHost: a\r\n\r\n");
    assert!(answer.starts_with("HTTP/1.1 200 ") && near(passed, 2.0), "{answer} {passed}");
    // A client that sends a byte now and then is no better off.
    let mut stream = connect(&server);
    stream.write_all(b"POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 99\r\n\r\n").unwrap();
    let start = Instant::now();
    let mut out = stream.try_clone().unwrap();
    thread::spawn(move || while out.write_all(b"x").is_ok() { thread::sleep(Duration::from_millis(200)) });
    let answer = read_all(&mut stream);
    assert!(answer.starts_with("HTTP/1.1 408 ") && start.elapsed() < Duration::from_secs(5), "{answer}");
    // One that never reads is dropped.
    let mut stream = connect(&server);
    stream.write_all(b"GET /stream?n=100000000 HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    thread::sleep(Duration::from_millis(5_000));
    let mut bytes = Vec::new();
    let _ = stream.read_to_end(&mut bytes);
    assert!(bytes.len() < 100_000_000);
}

/// A request that was refused early has its answer. If the rest of its body never comes, a 408 would be one more, and a proxy would take it for
/// the answer to its next request.
#[test]
fn one_answer_for_each_request() {
    let server = server_with("127.0.0.1:1".parse().unwrap(), |options| options.pause_ms = 1_000);
    let mut stream = connect(&server);
    stream.write_all(b"POST /refuse HTTP/1.1\r\nHost: a\r\nContent-Length: 10\r\n\r\n12345").unwrap();
    assert!(read_response(&mut stream).0.starts_with("HTTP/1.1 401 "));
    assert_eq!(read_all(&mut stream), "");
}

/// An answer to HEAD never has a body, whoever gives it.
#[test]
fn refusals_of_head_requests() {
    let server = server_with("127.0.0.1:1".parse().unwrap(), |options| options.head_ms = 1_000);
    // Its head never ends.
    let mut stream = connect(&server);
    stream.write_all(b"HEAD /hello HTTP/1.1\r\n").unwrap();
    let refused = read_all(&mut stream);
    assert!(refused.starts_with("HTTP/1.1 408 ") && refused.contains("\r\nContent-Length: 19\r\n") && refused.ends_with("\r\n\r\n"), "{refused}");
    for (request, status) in [("HEAD /%zz", 400), ("HEAD /refuse", 401), ("HEAD /echo?max=1", 413)] {
        let body = if status == 413 { "Content-Length: 5\r\n" } else { "" };
        let refused = ask(&server, &format!("{request} HTTP/1.1\r\n{body}{CLOSE}"));
        assert!(refused.starts_with(&format!("HTTP/1.1 {status} ")) && refused.ends_with("\r\n\r\n"), "{refused}");
    }
    // The next request isn't one, though the one before it was.
    let answers = ask(&server, "HEAD /hello HTTP/1.1\r\nHost: a\r\n\r\nnonsense\r\n\r\n");
    assert!(answers.ends_with("\r\n\r\n400 Bad Request"), "{answers}");
}

/// If the loop itself was busy for longer than a client may take, whatever came in the meantime came in time.
#[test]
fn a_late_loop_blames_nobody() {
    let server = server_with("127.0.0.1:1".parse().unwrap(), |options| {
        options.pause_ms = 1_000;
        options.head_ms = 1_000;
    });
    let mut body = connect(&server);
    let mut head = connect(&server);
    let mut busy = connect(&server);
    body.write_all(b"POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 10\r\n\r\n12345").unwrap();
    head.write_all(b"GET /hello HTTP/1.1\r\n").unwrap();
    thread::sleep(Duration::from_millis(100));
    busy.write_all(b"GET /block?ms=2500 HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    thread::sleep(Duration::from_millis(100));
    body.write_all(b"67890").unwrap();
    head.write_all(b"Host: a\r\n\r\n").unwrap();
    assert_eq!(read_response(&mut body).1, b"1234567890");
    assert!(read_response(&mut head).0.starts_with("HTTP/1.1 200 "));
}

#[test]
fn stops() {
    let mut server = server();
    let mut idle = connect(&server);
    let mut busy = connect(&server);
    busy.write_all(b"GET /hold?as=later&how=bytes HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    wait_for_held(&server, 1);
    let mut socket = open_socket(&server, "/events");
    server.stop.stop();
    assert_eq!(read_all(&mut idle), "");
    // Another server may take new clients from now on, though this one is still at work: it closes its listener before all else.
    assert!(TcpStream::connect(server.address).is_err());
    let (_, answer) = server.demo.held.lock().unwrap().pop().unwrap();
    answer();
    let answer = read_all(&mut busy);
    assert!(answer.ends_with("\r\n\r\nlater") && answer.contains("\r\nConnection: close\r\n"));
    // The server waits for its clients to close, too.
    drop(busy);
    assert_eq!(read_frame(&mut socket), (0x88, vec![0x03, 0xe9]));
    socket.write_all(&frame(0x88, &[0x03, 0xe9])).unwrap();
    server.thread.take().unwrap().join().unwrap().unwrap();
}

/// Clients come and go while the server stops. One loop hears of the stop while another still accepts, and may hand it somebody. It ends all the same as soon as nobody is left, and not at the next
/// look at the clock, or once the time for the last requests is up. Which loop hears first is chance, so this takes many stops. Now and then the machine is late.
#[test]
fn a_stop_takes_no_longer_than_it_has_to() {
    let took: Vec<Duration> = (0..600).map(|_| {
        let mut server = server_with("127.0.0.1:1".parse().unwrap(), |options| {
            options.loops = 4;
            options.grace_ms = 3000;
        });
        let goes_on = AtomicBool::new(true);
        thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| while goes_on.load(Ordering::SeqCst) {
                    let Ok(mut stream) = TcpStream::connect(server.address) else { break };
                    let _ = stream.write_all(format!("GET /hello HTTP/1.1\r\n{CLOSE}").as_bytes());
                    let _ = stream.read(&mut [0; 1000]);
                });
            }
            thread::sleep(Duration::from_millis(3));
            let start = Instant::now();
            server.stop.stop();
            server.thread.take().unwrap().join().unwrap().unwrap();
            goes_on.store(false, Ordering::SeqCst);
            start.elapsed()
        })
    }).collect();
    let late: Vec<&Duration> = took.iter().filter(|it| **it > Duration::from_millis(150)).collect();
    assert!(late.len() <= 1, "{} of 600 stops took so long: {late:?}", late.len());
}

/// A handler's thread asks another server, and that takes a while. A stop in between lets the request have its answer, whichever loop has the client and whichever one the question.
#[test]
fn a_stop_waits_for_what_a_request_asks_of_others() {
    // What a thread asks goes over the first loop of the process. That has to be this server's, and not one of another test's.
    let alone = std::process::Command::new(std::env::current_exe().unwrap()).args(["--ignored", "--exact", "a_stop_in_a_process_of_its_own"]).output().unwrap();
    assert!(alone.status.success(), "{}{}", String::from_utf8_lossy(&alone.stdout), String::from_utf8_lossy(&alone.stderr));
    assert!(String::from_utf8_lossy(&alone.stdout).contains("1 passed"));
}

#[test]
#[ignore = "the test before this one runs it"]
fn a_stop_in_a_process_of_its_own() {
    struct Asks(Client);
    impl Handler for Asks {
        fn admit(&self, _head: &Head) -> Admit {
            Admit::Body { max: 0 }
        }
        fn handle(&self, _request: Request, reply: Reply) {
            let client = self.0.clone();
            thread::spawn(move || {
                let ask = |body: &str| {
                    let request = ClientRequest { method: Method::Post, url: "https://a/".into(), headers: Headers::new(), body: Body::Bytes(body.into()) };
                    client.send_and_wait(request, ClientLimits::new()).map(|answer| answer.status).map_err(|error| format!("{error:?}"))
                };
                // The second one begins after the stop.
                let all = format!("{:?} {:?}", ask("one"), ask("two"));
                reply.answer(Response::new(200, Body::Bytes(all.into_bytes())));
            });
        }
    }
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = upstream.local_addr().unwrap();
    let (heard, hears) = std::sync::mpsc::channel();
    thread::spawn(move || for stream in upstream.incoming() {
        let heard = heard.clone();
        thread::spawn(move || {
            let mut stream = stream.unwrap();
            let mut bytes = [0; 1000];
            // One read has the whole of such a small request, or its body comes with the next.
            let mut all = Vec::new();
            while let Ok(size @ 1..) = stream.read(&mut bytes) {
                all.extend_from_slice(&bytes[..size]);
                if all.ends_with(b"one") || all.ends_with(b"two") {
                    let _ = heard.send(());
                    thread::sleep(Duration::from_millis(200));
                    all.clear();
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
                }
            }
        });
    });
    // Which loop takes the client is chance.
    for _ in 0..12 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let stop = Stop::new();
        let mut options = ServerOptions::new();
        (options.stop, options.loops) = (Some(stop.clone()), 4);
        let handler = Arc::new(Asks(Client::new(proxy, &ClientOptions::new())));
        let running = thread::spawn(move || serve(listener, handler, &options));
        let mut client = TcpStream::connect(address).unwrap();
        client.write_all(b"GET / HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
        hears.recv_timeout(Duration::from_secs(10)).unwrap();
        let start = Instant::now();
        stop.stop();
        assert_eq!(read_response(&mut client).1, b"Ok(200) Ok(200)");
        drop(client);
        running.join().unwrap().unwrap();
        // It ends with the last connection, and not at the next look at the clock.
        assert!(start.elapsed() < Duration::from_millis(900), "{:?}", start.elapsed());
        while hears.try_recv().is_ok() {}
    }
}

/// Answers that come together once the loop has ended are thrown away. One of them has a body that wakes the same loop as it is dropped.
#[test]
fn answers_together_after_the_end() {
    struct Late(Arc<Mutex<Option<(Reply, Incoming)>>>, Client);
    impl Handler for Late {
        fn admit(&self, _head: &Head) -> Admit {
            Admit::Stream
        }
        fn handle(&self, request: Request, reply: Reply) {
            let RequestBody::Stream(body) = request.body else { return };
            if request.head.path == "/keep" {
                *self.0.lock().unwrap() = Some((reply, body));
                return;
            }
            // Ends when the loop does, while the other connection is still there. It passes that one's body on.
            let kept = self.0.clone();
            let request = ClientRequest { method: Method::Get, url: "https://a/".into(), headers: Headers::new(), body: Body::Empty };
            self.1.send(request, ClientLimits::new(), Box::new(move |_| {
                if let Some((kept, body)) = kept.lock().unwrap().take() {
                    answer_all(vec![(kept, Response::new(200, Body::Stream(Box::new(body))))]);
                }
                drop(reply);
            }));
        }
    }
    // It takes what comes, and says nothing.
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = upstream.local_addr().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let stop = Stop::new();
    let mut options = ServerOptions::new();
    options.stop = Some(stop.clone());
    options.grace_ms = 500;
    let handler = Arc::new(Late(Arc::new(Mutex::new(None)), Client::new(proxy, &ClientOptions::new())));
    let running = thread::spawn(move || serve(listener, handler, &options));
    // The upstream connection comes first in the loop's order.
    let mut one = TcpStream::connect(address).unwrap();
    one.write_all(b"GET /fetch HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    thread::sleep(Duration::from_millis(100));
    let mut two = TcpStream::connect(address).unwrap();
    two.write_all(b"POST /keep HTTP/1.1\r\nHost: a\r\nContent-Length: 100\r\n\r\nabc").unwrap();
    thread::sleep(Duration::from_millis(100));
    stop.stop();
    // The grace is half a second.
    let start = Instant::now();
    while !running.is_finished() {
        assert!(start.elapsed() < Duration::from_secs(10), "it never ends");
        thread::sleep(Duration::from_millis(10));
    }
}

// ---- WebSockets

fn open_socket(server: &Server, path: &str) -> TcpStream {
    let mut stream = connect(server);
    let request = format!("GET {path} HTTP/1.1\r\nHost: a\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
        Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n");
    stream.write_all(request.as_bytes()).unwrap();
    let head = read_head(&mut stream);
    // The key and the answer are RFC 6455's.
    assert!(head.starts_with("HTTP/1.1 101 ") && head.contains("\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n"), "{head}");
    stream
}

fn frame(first: u8, payload: &[u8]) -> Vec<u8> {
    assert!(payload.len() < 126);
    let mask = [0x11, 0x22, 0x33, 0x44];
    let mut frame = vec![first, 0x80 | payload.len() as u8];
    frame.extend_from_slice(&mask);
    frame.extend(payload.iter().zip(mask.iter().cycle()).map(|(a, b)| a ^ b));
    frame
}

fn read_frame(stream: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut head = [0; 2];
    stream.read_exact(&mut head).unwrap();
    let length = match head[1] {
        126 => {
            let mut length = [0; 2];
            stream.read_exact(&mut length).unwrap();
            u16::from_be_bytes(length) as usize
        }
        127 => {
            let mut length = [0; 8];
            stream.read_exact(&mut length).unwrap();
            u64::from_be_bytes(length) as usize
        }
        length => length as usize,
    };
    let mut payload = vec![0; length];
    stream.read_exact(&mut payload).unwrap();
    (head[0], payload)
}

#[test]
fn sockets() {
    let server = server();
    server.demo.log.append([b"one".to_vec(), vec![2; 200], vec![3; 70_000]]);
    let mut stream = open_socket(&server, "/events?most=5");
    assert_eq!(read_frame(&mut stream), (0x82, b"one".to_vec()));
    assert_eq!(read_frame(&mut stream), (0x82, vec![2; 200]));
    assert_eq!(read_frame(&mut stream), (0x82, vec![3; 70_000]));
    // A ping within a message in fragments, and all of it cut anywhere
    let said = [frame(0x01, b"ab"), frame(0x89, b"are you there"), frame(0x00, b""), frame(0x80, b"c"), frame(0x89, b"")].concat();
    for at in 0..said.len() {
        stream.write_all(&said[..at]).unwrap();
        thread::sleep(Duration::from_millis(1));
        stream.write_all(&said[at..]).unwrap();
        assert_eq!(read_frame(&mut stream), (0x8a, b"are you there".to_vec()));
        assert_eq!(read_frame(&mut stream), (0x8a, b"".to_vec()));
    }
    server.demo.log.append([b"four".to_vec()]);
    assert_eq!(read_frame(&mut stream), (0x82, b"four".to_vec()));
    // The source ends: its own code and reason
    server.demo.log.append([b"five".to_vec()]);
    assert_eq!(read_frame(&mut stream), (0x82, b"five".to_vec()));
    assert_eq!(read_frame(&mut stream), (0x88, [&[0x03, 0xf0][..], b"ConsumerTooSlow"].concat()));
    stream.write_all(&frame(0x88, &[0x03, 0xf0])).unwrap();
    assert_eq!(read_all(&mut stream), "");

    // The client closes: its code comes back.
    let mut stream = open_socket(&server, "/events?cursor=5");
    stream.write_all(&frame(0x88, &[0x03, 0xe8, b'b', b'y', b'e'])).unwrap();
    assert_eq!(read_frame(&mut stream), (0x88, vec![0x03, 0xe8]));
    assert_eq!(read_all(&mut stream), "");

    // So do all that a frame may have, as the reference's `ws` has it.
    for code in [999, 1000, 1003, 1004, 1005, 1006, 1007, 1014, 1015, 1016, 2999, 3000, 4999, 5000, 65535u16] {
        let is_right = [1000, 1003, 1007, 1014, 3000, 4999].contains(&code);
        let mut stream = open_socket(&server, "/events?cursor=5");
        stream.write_all(&frame(0x88, &code.to_be_bytes())).unwrap();
        assert_eq!(read_frame(&mut stream), (0x88, if is_right { code } else { 1002 }.to_be_bytes().to_vec()), "{code}");
        assert_eq!(read_all(&mut stream), "");
    }

    // What breaks the protocol gets a 1002.
    for wrong in [
        vec![0x81, 0x01, b'x'],
        frame(0xc1, b"x"),
        frame(0x80, b"nothing to continue"),
        [frame(0x01, b"a"), frame(0x81, b"b")].concat(),
        frame(0x09, b"in fragments"),
        frame(0x83, b""),
        frame(0x88, b"x"),
    ] {
        let mut stream = open_socket(&server, "/events?cursor=5");
        stream.write_all(&wrong).unwrap();
        assert_eq!(read_frame(&mut stream), (0x88, vec![0x03, 0xea]), "{wrong:x?}");
        assert_eq!(read_all(&mut stream), "");
    }
    let start = Instant::now();
    while server.demo.consumers_gone.load(Ordering::SeqCst) < 24 {
        assert!(start.elapsed() < Duration::from_secs(5), "a source is still held");
        thread::sleep(Duration::from_millis(1));
    }

    // No WebSocket, or a bad one
    let plain = ask(&server, &format!("GET /events HTTP/1.1\r\n{CLOSE}"));
    assert!(plain.starts_with("HTTP/1.1 426 Upgrade Required\r\n") && plain.contains("\r\nConnection: Upgrade, close\r\nUpgrade: websocket\r\n"));
    for fields in ["Sec-WebSocket-Version: 8\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==", "Sec-WebSocket-Version: 13",
        "Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: short"] {
        let mut stream = connect(&server);
        stream.write_all(format!("GET /events HTTP/1.1\r\nHost: a\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n{fields}\r\n\r\n").as_bytes()).unwrap();
        let (head, _) = read_response(&mut stream);
        assert!(head.starts_with("HTTP/1.1 400 ") && head.contains("\r\nSec-WebSocket-Version: 13\r\n"), "{head}");
    }
}

/// Once the server has said its last word, the client has 5 s to say its own, whatever else it says.
#[test]
fn sockets_that_go_on_after_the_close() {
    let server = server();
    for more in [frame(0x89, b""), b"a".to_vec()] {
        let mut stream = open_socket(&server, "/events?most=0");
        assert_eq!(read_frame(&mut stream).0, 0x88);
        if more.len() == 1 {
            // A frame of 16 MB, of which a byte comes at a time
            stream.write_all(&[0x82, 0xff, 0, 0, 0, 0, 1, 0, 0, 0, 1, 2, 3, 4]).unwrap();
        }
        stream.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
        let start = Instant::now();
        while stream.write_all(&more).is_ok() && !matches!(stream.read(&mut [0; 100]), Ok(0)) {
            assert!(start.elapsed() < Duration::from_secs(20), "it is still open");
        }
        assert!(start.elapsed() > Duration::from_secs(4), "{:?}", start.elapsed());
    }
}

#[test]
fn silent_sockets() {
    let server = server_with("127.0.0.1:1".parse().unwrap(), |options| {
        options.ping_ms = 1_000;
        options.pong_ms = 3_000;
    });
    let mut stream = open_socket(&server, "/events");
    let start = Instant::now();
    // It is kept as long as it answers.
    for _ in 0..4 {
        assert_eq!(read_frame(&mut stream), (0x89, vec![]));
        stream.write_all(&frame(0x8a, &[])).unwrap();
    }
    assert!(start.elapsed() > Duration::from_millis(3_500));
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        let mut byte = [0; 64];
        if stream.read(&mut byte).unwrap() == 0 {
            break;
        }
    }
    let passed = start.elapsed().as_secs_f32();
    assert!(passed > 2.0 && passed < 6.0, "{passed}");
}

/// A loop whose connections all keep still sleeps until the first of them is due, and doesn't look each second.
#[test]
fn a_still_loop_sleeps() {
    let server = server();
    let mut still = connect(&server);
    still.write_all(b"GET /task HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    let head = read_head(&mut still);
    let length = head.lines().find_map(|it| it.to_ascii_lowercase().strip_prefix("content-length: ").map(|it| it.parse().unwrap())).unwrap();
    let mut task = vec![0; length];
    still.read_exact(&mut task).unwrap();
    let status = format!("/proc/{}/status", String::from_utf8(task).unwrap());
    let sockets = [open_socket(&server, "/events"), open_socket(&server, "/events")];
    let sleeps = || {
        let text = std::fs::read_to_string(&status).unwrap();
        text.lines().find_map(|it| it.strip_prefix("voluntary_ctxt_switches:")).unwrap().trim().parse::<u64>().unwrap()
    };
    thread::sleep(Duration::from_millis(300));
    let before = sleeps();
    thread::sleep(Duration::from_secs(5));
    // None, or one if the time of a ping is just now.
    assert!(sleeps() - before <= 1, "{} times in 5 s", sleeps() - before);
    drop((still, sockets));
}

// ---- The client

/// A proxy that answers each request by what its URL says. It keeps connections open.
fn proxy() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    thread::spawn(move || for (index, stream) in listener.incoming().enumerate() {
        thread::spawn(move || {
            let mut stream = stream.unwrap();
            let mut served = 0;
            loop {
                let mut head = Vec::new();
                let mut byte = [0];
                while !head.ends_with(b"\r\n\r\n") {
                    if stream.read(&mut byte).unwrap_or(0) == 0 {
                        return;
                    }
                    head.push(byte[0]);
                }
                let head = String::from_utf8(head).unwrap();
                let length = head.lines().find_map(|it| it.strip_prefix("Content-Length: ")).map(|it| it.parse().unwrap());
                let mut body = vec![0; length.unwrap_or(0)];
                stream.read_exact(&mut body).unwrap();
                if head.contains("Transfer-Encoding: chunked") {
                    loop {
                        let mut line = Vec::new();
                        while !line.ends_with(b"\r\n") {
                            stream.read_exact(&mut byte).unwrap();
                            line.push(byte[0]);
                        }
                        let size = usize::from_str_radix(std::str::from_utf8(&line).unwrap().trim(), 16).unwrap();
                        let mut piece = vec![0; size + 2];
                        stream.read_exact(&mut piece).unwrap();
                        body.extend_from_slice(&piece[..size]);
                        if size == 0 {
                            break;
                        }
                    }
                }
                served += 1;
                let target = head.split(' ').nth(1).unwrap();
                let answer = match target.strip_prefix("https://up.example/") {
                    Some("size") => {
                        let text = format!("{index}.{served} {} {}", head.split(' ').next().unwrap(), body.len());
                        format!("HTTP/1.1 200 OK\r\nX-Up: yes\r\nContent-Length: {}\r\n\r\n{text}", text.len()).into_bytes()
                    }
                    Some("head") => format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{head}", head.len()).into_bytes(),
                    Some("big") => {
                        let mut bytes = b"HTTP/1.1 206 Partial\r\nContent-Length: 30000000\r\n\r\n".to_vec();
                        bytes.resize(bytes.len() + 30_000_000, b'B');
                        bytes
                    }
                    Some("chunks") => b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n".to_vec(),
                    Some("until-end") => {
                        stream.write_all(b"HTTP/1.1 200 OK\r\n\r\nto the end").unwrap();
                        return;
                    }
                    Some("reset") => {
                        stream.write_all(b"HTTP/1.1 200 OK\r\n\r\nthe first half").unwrap();
                        thread::sleep(Duration::from_millis(100));
                        return reset(stream);
                    }
                    Some("cut") => {
                        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100000\r\n\r\nshort").unwrap();
                        return;
                    }
                    Some("cut-chunks") => {
                        stream.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n").unwrap();
                        return;
                    }
                    Some("nothing") => return,
                    // Closes a connection that has served before, as if its time were up.
                    Some("fresh") => {
                        if served > 1 {
                            return;
                        }
                        b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nfresh".to_vec()
                    }
                    // An answer to HEAD
                    Some("announced") => b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\n".to_vec(),
                    Some("hop") => b"HTTP/1.1 200 OK\r\nX-Hop: 1\r\nX-All: 2\r\nConnection: x-hop\r\nContent-Length: 0\r\n\r\n".to_vec(),
                    Some("none") => b"HTTP/1.1 204 No Content\r\nContent-Length: 5\r\n\r\n".to_vec(),
                    Some("switch") => b"HTTP/1.1 101 Switching Protocols\r\nConnection: upgrade\r\nUpgrade: x\r\n\r\n".to_vec(),
                    Some("odd") => b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Length: 6\r\n\r\nhello".to_vec(),
                    Some("extra") => b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nokHTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nevil".to_vec(),
                    // With a pause, or with many that are short.
                    Some(name @ ("pause" | "trickle")) => {
                        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\nabc").unwrap();
                        let wait = if name == "pause" { 8_000 } else { 100 };
                        for _ in 0..80 {
                            thread::sleep(Duration::from_millis(wait));
                            if stream.write_all(b"d").is_err() {
                                return;
                            }
                        }
                        return;
                    }
                    Some("silent") => {
                        thread::sleep(Duration::from_secs(8));
                        return;
                    }
                    _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec(),
                };
                if stream.write_all(&answer).is_err() {
                    return;
                }
            }
        });
    });
    address
}

#[test]
fn through() {
    let server = server_with(proxy(), |_| {});
    let mut stream = connect(&server);
    let mut get = |path: &str| {
        stream.write_all(format!("GET /through?to={path} HTTP/1.1\r\nHost: a\r\nCookie: c\r\n\r\n").as_bytes()).unwrap();
        read_response(&mut stream)
    };
    let (head, body) = get("/size");
    assert!(head.contains("\r\nX-Up: yes\r\n"));
    assert_eq!(body, b"0.1 GET 0");
    // The connection is used again.
    assert_eq!(get("/size").1, b"0.2 GET 0");
    let sent = String::from_utf8(get("/head").1).unwrap();
    assert_eq!(sent, "GET https://up.example/head HTTP/1.1\r\nHost: up.example\r\nCookie: c\r\nVia: demo\r\n\r\n");
    // It was closed just then, so the request goes out again on another.
    assert_eq!(get("/fresh").1, b"fresh");
    assert_eq!(get("/size").1, b"1.2 GET 0");
    let (head, body) = get("/big");
    assert!(head.starts_with("HTTP/1.1 206 Partial Content\r\n") && body.len() == 30_000_000 && body.iter().all(|&it| it == b'B'));
    assert_eq!(get("/nothing").1, b"Broken");
    assert_eq!(get("/odd").1, b"Malformed");
    // An answer to nothing isn't taken for the next one's.
    assert_eq!(get("/extra").1, b"ok");
    let next = String::from_utf8(get("/size").1).unwrap();
    assert!(next.ends_with(".1 GET 0"), "{next}");
    assert_eq!(get("/size&gather=5").1, b"TooLarge");
    assert_eq!(get("/chunks&gather=5").1, b"abcde");
    let start = Instant::now();
    assert_eq!(get("/silent").1, b"Timeout");
    assert!(start.elapsed() < Duration::from_millis(5_500));

    let mut stream = connect(&server);
    let mut send = |method: &str, path: &str, fields: &str| {
        stream.write_all(format!("{method} /through?to={path} HTTP/1.1\r\nHost: a\r\n{fields}\r\n").as_bytes()).unwrap();
        read_response(&mut stream)
    };
    // What is only between a client and us stays here.
    let sent = String::from_utf8(send("GET", "/head", "TE: trailers\r\nKeep-Alive: 5\r\nA: b\r\n").1).unwrap();
    assert_eq!(sent, "GET https://up.example/head HTTP/1.1\r\nHost: up.example\r\nA: b\r\nVia: demo\r\n\r\n");
    // So does what `Connection` names, in each of its fields and however it is written, but not a field of the same name that was added here.
    let sent = String::from_utf8(send("GET", "/head", "X-One: 1\r\nConnection: Keep-Alive, x-one ,,X-Two\r\nx-two: 2\r\nX-Three: 3\r\nConnection: via\r\nVia: b\r\n").1).unwrap();
    assert_eq!(sent, "GET https://up.example/head HTTP/1.1\r\nHost: up.example\r\nX-Three: 3\r\nVia: demo\r\n\r\n");
    let (head, _) = send("GET", "/hop", "");
    assert!(head.contains("\r\nX-All: 2\r\n") && !head.contains("X-Hop"), "{head}");
    // A POST may have done something there, so it isn't sent again, not even without a body.
    assert_eq!(send("POST", "/fresh", "").1, b"Broken");
    assert_eq!(send("GET", "/switch", "").1, b"Malformed");
    // A 204 has no body, whatever its length says.
    let (head, _) = send("GET", "/none", "");
    assert!(head.starts_with("HTTP/1.1 204 No Content\r\n") && !head.contains("Content-Length"), "{head}");
    assert!(send("GET", "/size", "").1.ends_with(b".2 GET 0"));
    // Nor has an answer to HEAD, and the next one isn't taken for it.
    stream.write_all(b"HEAD /through?to=/announced HTTP/1.1\r\nHost: a\r\n\r\nGET /through?to=/size HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    assert!(read_head(&mut stream).contains("\r\nContent-Length: 500\r\n"));
    assert!(read_response(&mut stream).1.ends_with(b".4 GET 0"));

    let close = |path: &str| ask(&server, &format!("GET /through?to={path} HTTP/1.1\r\n{CLOSE}"));
    assert!(close("/chunks").ends_with("\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n") || close("/chunks").ends_with("\r\n\r\n5\r\nabcde\r\n0\r\n\r\n"));
    assert!(close("/until-end").contains("to the end\r\n0\r\n\r\n"));
    let cut = close("/reset");
    assert!(cut.contains("the first half") && !cut.contains("\r\n0\r\n\r\n"), "{cut}");
    // A body that was cut short there is cut short here.
    let cut = close("/cut");
    assert!(cut.contains("\r\nContent-Length: 100000\r\n") && cut.ends_with("\r\n\r\nshort"), "{cut}");
    let cut = close("/cut-chunks");
    assert!(cut.ends_with("5\r\nhello\r\n"), "{cut}");

    // Bodies go up as they come, with their length or in chunks.
    let body = "u".repeat(5_000_000);
    let sent = ask(&server, &format!("PUT /through?to=/size HTTP/1.1\r\nContent-Length: 5000000\r\n{CLOSE}{body}"));
    assert!(sent.ends_with(" PUT 5000000"), "{sent}");
    let sent = ask(&server, &format!("POST /through?to=/size HTTP/1.1\r\nTransfer-Encoding: chunked\r\n{CLOSE}4c4b40\r\n{body}\r\n0\r\n\r\n"));
    assert!(sent.ends_with(" POST 5000000"), "{sent}");

    // Nobody listens there.
    let server = self::server();
    assert!(ask(&server, &format!("GET /through?to=/size HTTP/1.1\r\n{CLOSE}")).ends_with("\r\n\r\nConnect"));
}

#[test]
fn gathered_later() {
    let server = server_with(proxy(), |_| {});
    let mut stream = connect(&server);
    let mut get = |path: &str| {
        write!(stream, "GET /gather?{path} HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
        read_response(&mut stream).1
    };
    assert_eq!(get("to=/chunks"), b"abcde");
    assert_eq!(get("to=/until-end"), b"to the end");
    assert_eq!(get("to=/size"), b"1.1 GET 0");
    let bytes = get("to=/big&most=30000000");
    assert!(bytes.len() == 30_000_000 && bytes.iter().all(|&it| it == b'B'));
    assert_eq!(get("to=/big&most=29999999"), b"TooLarge");
    assert_eq!(get("to=/chunks&most=5"), b"abcde");
    assert_eq!(get("to=/chunks&most=4"), b"TooLarge");
    assert_eq!(get("to=/reset"), b"Broken");
    assert_eq!(get("to=/cut"), b"Broken");
    assert_eq!(get("to=/cut-chunks"), b"Broken");
    for path in ["/pause", "/trickle"] {
        let start = Instant::now();
        assert_eq!(get(&format!("to={path}")), b"Timeout", "{path}");
        // They would take 8 seconds.
        assert!(start.elapsed() > Duration::from_millis(900) && start.elapsed() < Duration::from_secs(4), "{path}: {:?}", start.elapsed());
    }
    // From here.
    assert_eq!(get("of=nothing"), b"");
    for of in ["bytes", "shared", "source"] {
        assert_eq!(get(&format!("of={of}&n=25000")).len(), 25_000, "{of}");
        assert_eq!(get(&format!("of={of}&n=25000&most=25000")).len(), 25_000, "{of}");
        assert_eq!(get(&format!("of={of}&n=25000&most=24999")), b"TooLarge", "{of}");
    }
    assert_eq!(get("of=file&n=1000"), std::fs::read(&server.demo.file).unwrap()[10..1010]);
    assert_eq!(get("of=file&n=100000000&most=200000000"), b"Broken");
    assert_eq!(get("of=source&n=25000&fail=5000"), b"Broken");
}

/// Another thread wakes whoever asks this one just after it said that there is nothing.
struct Racing(usize, Option<Waker>);

impl Source for Racing {
    fn start(&mut self, waker: Waker) {
        self.1 = Some(waker);
    }

    fn next(&mut self, _room: usize) -> Next {
        self.0 += 1;
        match self.0 {
            1 | 3 => {
                thread::scope(|scope| scope.spawn(|| self.1.as_ref().unwrap().wake()).join().unwrap());
                Next::Wait
            }
            2 => Next::Data(Arc::new(b"there".to_vec())),
            _ => Next::End,
        }
    }
}

#[test]
fn a_wake_while_it_gathers() {
    let (sender, receiver) = std::sync::mpsc::channel();
    Body::Stream(Box::new(Racing(0, None))).gather(100, Box::new(move |result| sender.send(result).unwrap()));
    assert_eq!(receiver.recv_timeout(Duration::from_secs(5)).expect("the wake was lost"), Ok(b"there".to_vec()));
}

/// What of a request goes to the proxy if the client leaves in the middle, and which answer the client gets if one comes before
/// its body has gone up.
#[test]
fn bodies_that_break_off() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = server_with(listener.local_addr().unwrap(), |_| {});
    for (field, end) in [("Content-Length: 600000", &b""[..]), ("Transfer-Encoding: chunked", b"\r\n0\r\n\r\n")] {
        let mut client = connect(&server);
        write!(client, "POST /through?to=/x HTTP/1.1\r\nHost: a\r\n{field}\r\n\r\n").unwrap();
        client.write_all(if end.is_empty() { b"" } else { b"927c0\r\n" }).unwrap();
        client.write_all(&[b'x'; 300_000]).unwrap();
        let mut upstream = listener.accept().unwrap().0;
        upstream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        thread::sleep(Duration::from_millis(100));
        drop(client);
        let mut got = Vec::new();
        // A reset is as good as an end here.
        let _ = upstream.read_to_end(&mut got);
        let body = got.windows(4).position(|it| it == b"\r\n\r\n").unwrap() + 4;
        assert!(got[body..].iter().filter(|&&it| it == b'x').count() <= 300_000 && !got.ends_with(b"\r\n0\r\n\r\n"), "{field}");

        // It refuses the body after its head and reads no more.
        for closes in [false, true] {
            let mut client = connect(&server);
            write!(client, "POST /through?to=/x HTTP/1.1\r\nHost: a\r\n{field}\r\n\r\n").unwrap();
            let mut upstream = listener.accept().unwrap().0;
            read_head(&mut upstream);
            let mut sender = client.try_clone().unwrap();
            thread::scope(|scope| {
                scope.spawn(move || {
                    let _ = sender.write_all(if end.is_empty() { b"" } else { b"927c0\r\n" });
                    let _ = sender.write_all(&[b'x'; 600_000]);
                    let _ = sender.write_all(end);
                });
                // By now all is full up to here.
                thread::sleep(Duration::from_millis(100));
                write!(upstream, "HTTP/1.1 413 Payload Too Large\r\nContent-Length: 4\r\n\r\nmuch").unwrap();
                if closes {
                    drop(upstream);
                }
                let (head, body) = read_response(&mut client);
                assert!(head.starts_with("HTTP/1.1 413 ") && body == b"much", "{field} {closes}: {head}");
            });
        }
    }
}

/// The proxy answers before the client has sent the whole body: right after the last byte of it, or in the middle. The client gets all of the answer. The
/// connection has no other request after that unless the body was sent to its end, since the proxy would take the next request for the rest of it.
#[test]
fn answers_before_the_end_of_the_body() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = server_with(listener.local_addr().unwrap(), |_| {});
    listener.set_nonblocking(true).unwrap();
    let accept = || {
        let mut found = None;
        assert!(eventually(20, || {
            found = listener.accept().ok();
            found.is_some()
        }), "nobody asks upstream");
        let upstream = found.unwrap().0;
        upstream.set_nonblocking(false).unwrap();
        upstream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        upstream
    };
    // A long answer has the client read it while it comes. A short one is there at once, and here it waits for something before it goes on. So the
    // connection is done with it while the body still has its sender.
    let cases = [(200, 300_000, 3_000_000), (200, 300_000, 5), (413, 100_000, 3_000_000), (413, 100_000, 5)];
    for is_chunked in [false, true] {
        for (status, sent, size) in cases {
            let what = format!("{status} with {size} after {sent}, chunked: {is_chunked}");
            let mut client = connect(&server);
            let field = if is_chunked { "Transfer-Encoding: chunked\r\n\r\n493e0" } else { "Content-Length: 300000\r\n" };
            let late = if size == 5 { "&late=500" } else { "" };
            write!(client, "POST /through?to=/x{late} HTTP/1.1\r\nHost: a\r\n{field}\r\n").unwrap();
            client.write_all(&vec![b'x'; sent]).unwrap();
            let mut upstream = accept();
            let head = read_head(&mut upstream);
            assert_eq!(head.contains("Transfer-Encoding: chunked"), is_chunked, "{what}");
            let (mut seen, mut buffer) = (0, vec![0; 65536]);
            while seen < sent {
                let count = upstream.read(&mut buffer).unwrap();
                assert!(count > 0, "{what}");
                seen += buffer[..count].iter().filter(|&&it| it == b'x').count();
            }
            write!(upstream, "HTTP/1.1 {status} X\r\nContent-Length: {size}\r\n\r\n").unwrap();
            let mut there = upstream.try_clone().unwrap();
            let sender = thread::spawn(move || there.write_all(&vec![b'B'; size]).is_ok());
            let mut read = || {
                let (head, body) = read_response(&mut client);
                assert!(head.starts_with(&format!("HTTP/1.1 {status} ")), "{what}: {head}");
                assert!(body.len() == size && body.iter().all(|&it| it == b'B'), "{what}");
            };
            if late.is_empty() {
                read();
            } else {
                thread::sleep(Duration::from_millis(100));
            }

            let mut other = connect(&server);
            write!(other, "GET /through?to=/x HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
            if !is_chunked && sent == 300_000 {
                assert!(read_head(&mut upstream).starts_with("GET "), "{what}");
            } else {
                // Nothing more comes there, not even an end of the body.
                let mut rest = Vec::new();
                match upstream.read_to_end(&mut rest) {
                    Ok(_) => {}
                    Err(error) => assert_eq!(error.kind(), ErrorKind::ConnectionReset, "{what}"),
                }
                let rest = String::from_utf8_lossy(&rest);
                assert!(matches!(rest.as_ref(), "" | "\r\n"), "{what}: {rest:?}");
                upstream = accept();
                assert!(read_head(&mut upstream).starts_with("GET "), "{what}");
            }
            // It has to say so, or the next round's request may be on its way here before the server sees the end.
            write!(upstream, "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 2\r\n\r\nok").unwrap();
            assert_eq!(read_response(&mut other).1, b"ok", "{what}");
            if !late.is_empty() {
                read();
            }
            assert!(sender.join().unwrap(), "{what}");
            // The next round has a connection of its own.
            drop(upstream);
        }
    }
}

/// If the client leaves, nobody wants the rest of the response, and its connection closes. If it only waits, that isn't a
/// pause of upstream's.
#[test]
fn who_waits_for_whom() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = server_with(listener.local_addr().unwrap(), |_| {});
    for leaves_early in [true, false] {
        let mut client = connect(&server);
        write!(client, "GET /through?to=/x HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
        let mut upstream = listener.accept().unwrap().0;
        read_head(&mut upstream);
        let start = "HTTP/1.1 200 OK\r\nContent-Length: 100000\r\n\r\nabc";
        if leaves_early {
            reset(client);
            thread::sleep(Duration::from_millis(100));
            write!(upstream, "{start}").unwrap();
        } else {
            write!(upstream, "{start}").unwrap();
            read_head(&mut client);
            reset(client);
        }
        // Well before the 3 seconds that a pause may take.
        upstream.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        match upstream.read(&mut [0]) {
            Ok(0) => {}
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
            other => panic!("{leaves_early}: {other:?}"),
        }
    }
    let server = server_with(proxy(), |_| {});
    let mut client = connect(&server);
    // The head can take a while on a busy machine. The pause is what counts here.
    write!(client, "GET /through?to=/big&head_ms=60000 HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
    thread::sleep(Duration::from_secs(5));
    assert_eq!(read_response(&mut client).1.len(), 30_000_000);
}

/// An upstream may announce its answer as often as it likes, but not for ever.
#[test]
fn an_upstream_that_only_announces() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = server_with(listener.local_addr().unwrap(), |_| {});
    let interim = "HTTP/1.1 103 Early Hints\r\nLink: </x>\r\n\r\n";
    for (count, start) in [(1000, "HTTP/1.1 200 "), (usize::MAX, "HTTP/1.1 502 ")] {
        let mut client = connect(&server);
        // Longer than `connect` lets us wait for an answer, so it isn't this limit that ends it.
        write!(client, "GET /through?to=/x&head_ms=60000 HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
        let mut upstream = listener.accept().unwrap().0;
        read_head(&mut upstream);
        thread::spawn(move || {
            let mut left = count;
            while left > 0 && upstream.write_all(interim.repeat(100).as_bytes()).is_ok() {
                left -= 100;
            }
            let _ = write!(upstream, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        });
        let (head, body) = read_response(&mut client);
        assert!(head.starts_with(start), "{head}{}", String::from_utf8_lossy(&body));
        assert!(body == if count == 1000 { &b"ok"[..] } else { b"Malformed" });
    }
}

/// A byte each 100 ms, so there is never a long pause.
struct Trickle(Arc<AtomicUsize>);

impl Source for Trickle {
    fn start(&mut self, waker: Waker) {
        let there = Arc::downgrade(&self.0);
        thread::spawn(move || while there.upgrade().is_some() {
            thread::sleep(Duration::from_millis(100));
            waker.wake();
        });
    }

    fn next(&mut self, _room: usize) -> Next {
        let given = self.0.fetch_add(1, Ordering::SeqCst);
        if given % 2 == 1 { Next::Wait } else { Next::Data(Arc::new(b"t".to_vec())) }
    }
}

/// Whoever is slow, an exchange with an end by the clock is over by then, and its connection is closed.
#[test]
fn an_exchange_has_an_end() {
    if !is_alone("an_exchange_has_an_end") {
        return;
    }
    let get = |url: &str| ClientRequest { method: Method::Get, url: url.into(), headers: Headers::new(), body: Body::Empty };
    let limits = |gather| ClientLimits { head_ms: 60_000, pause_ms: 60_000, whole_ms: Some(1_000), gather };
    // The clock is looked at once a second. Without the limit, each of these takes more than 7 s or never ends.
    let is_in_time = |start: Instant| start.elapsed() > Duration::from_millis(900) && start.elapsed() < Duration::from_secs(4);

    // It can't be reached: Linux answers nobody once the listener's queue is full.
    let full = TcpListener::bind("127.0.0.1:0").unwrap();
    assert_eq!(unsafe { c::listen(full.as_raw_fd(), 0) }, 0);
    let _first = TcpStream::connect(full.local_addr().unwrap()).unwrap();
    let start = Instant::now();
    let client = Client::new(full.local_addr().unwrap(), &ClientOptions { connect_ms: 60_000, ..ClientOptions::new() });
    assert_eq!(client.send_and_wait(get("https://up.example/"), limits(None)).err(), Some(ClientError::Timeout));
    assert!(is_in_time(start), "connecting: {:?}", start.elapsed());

    // The source of the request's body is slow.
    let client = Client::new(proxy(), &ClientOptions::new());
    let left = Arc::new(AtomicUsize::new(0));
    let start = Instant::now();
    let request = ClientRequest { method: Method::Post, body: Body::Stream(Box::new(Trickle(left.clone()))), ..get("https://up.example/size") };
    assert_eq!(client.send_and_wait(request, limits(Some(1000))).err(), Some(ClientError::Timeout));
    assert!(is_in_time(start), "sending: {:?}", start.elapsed());
    thread::sleep(Duration::from_millis(100));
    assert_eq!(Arc::strong_count(&left), 1, "the source is still there");

    // The response's head doesn't come, or its body is slow while it is gathered.
    for path in ["silent", "trickle"] {
        let start = Instant::now();
        assert_eq!(client.send_and_wait(get(&format!("https://up.example/{path}")), limits(Some(1000))).err(), Some(ClientError::Timeout), "{path}");
        assert!(is_in_time(start), "{path}: {:?}", start.elapsed());
    }

    // Its body is slow and passed on, or its reader is slow, so that the connection waits for that one.
    for path in ["trickle", "big"] {
        let start = Instant::now();
        let Ok(Response { body: Body::Stream(mut body), .. }) = client.send_and_wait(get(&format!("https://up.example/{path}")), limits(None)) else { panic!("{path}") };
        let mut size = 0;
        if path == "big" {
            thread::sleep(Duration::from_millis(2_500));
        }
        let end = loop {
            assert!(start.elapsed() < Duration::from_secs(4), "{path} goes on");
            match body.next(100_000) {
                Next::Data(bytes) => size += bytes.len(),
                Next::Wait => thread::sleep(Duration::from_millis(5)),
                Next::End => break None,
                Next::Fail => break Some(body.failure()),
            }
        };
        assert_eq!(end, Some(ClientError::Timeout), "{path} after {size} bytes");
        assert!(is_in_time(start), "{path}: {:?}", start.elapsed());
    }

    // It ends with the exchange, and not with the connection, which is used again.
    let ask = || match client.send_and_wait(get("https://up.example/size"), limits(None)).ok().unwrap().body {
        Body::Bytes(bytes) => String::from_utf8(bytes).unwrap(),
        _ => panic!(),
    };
    let first = ask();
    thread::sleep(Duration::from_millis(2_500));
    let (connection, _) = first.split_once('.').unwrap();
    assert_eq!((first.as_str(), ask()), (format!("{connection}.1 GET 0").as_str(), format!("{connection}.2 GET 0")));
}

/// Outside of a loop, a client takes the oldest one that runs, and each loop has its own connections. Here that could be another
/// test's, which ends between two requests.
#[test]
fn client_alone() {
    if !is_alone("client_alone") {
        return;
    }
    let client = Client::new(proxy(), &ClientOptions::new());
    let request = |url: &str| ClientRequest { method: Method::Post, url: url.into(), headers: Headers::new(), body: Body::Bytes(b"abc".to_vec()) };
    for index in 1..4 {
        let answer = client.send_and_wait(request("https://up.example/size"), ClientLimits::new()).ok().unwrap();
        let Body::Bytes(bytes) = answer.body else { panic!() };
        assert_eq!(String::from_utf8(bytes).unwrap(), format!("0.{index} POST 3"));
    }
    for url in ["up.example/size", "ftp://up.example/", "https:///x", "https://a b/", "https://a/\r\nX: y", "https://user@a/", "https://a/#b"] {
        assert_eq!(client.send_and_wait(request(url), ClientLimits::new()).err(), Some(ClientError::Url), "{url}");
    }
}
