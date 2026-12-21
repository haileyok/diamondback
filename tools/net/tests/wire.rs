//! crates/http_wire under rustc.

use http_wire::chars::{lower, same_name};
use http_wire::chunks::write_size;
use http_wire::frames::{parse_frame, server_frame, unmask};
use http_wire::head::may_end;
use http_wire::target::{decode_percent, decode_query, next_pair, split_target};
use http_wire::*;

const LIMITS: HeadLimits = HeadLimits { bytes: 2048, fields: 20 };

/// What a request comes to, in a form that can be compared.
#[derive(Debug, PartialEq, Clone)]
enum Found {
    More,
    Refused(&'static str),
    Whole { size: usize, method: String, target: String, minor: u8, fields: Vec<(String, String)>, framing: String,
        keeps_alive: bool, waits: bool, upgrades: bool },
}

fn name(refusal: Refusal) -> &'static str {
    match refusal {
        Refusal::Line => "line",
        Refusal::Version => "version",
        Refusal::Field => "field",
        Refusal::TooLarge => "too large",
        Refusal::Host => "host",
        Refusal::Length => "length",
        Refusal::Coding => "coding",
        Refusal::Expectation => "expectation",
    }
}

fn text(bytes: &[u8], span: Span) -> String {
    String::from_utf8_lossy(&bytes[span.start..span.end]).into_owned()
}

fn framing(it: Framing) -> String {
    match it {
        Framing::Empty => "empty".into(),
        Framing::Length(length) => format!("{length}"),
        Framing::Chunked => "chunked".into(),
        Framing::Close => "close".into(),
    }
}

fn parse(bytes: &[u8]) -> Found {
    match parse_request(bytes, &LIMITS) {
        RequestStart::More => Found::More,
        RequestStart::Refused(refusal) => Found::Refused(name(refusal)),
        RequestStart::Whole(head) => Found::Whole {
            size: head.size,
            method: text(bytes, head.name),
            target: text(bytes, head.target),
            minor: head.minor,
            fields: head.fields.iter().map(|it| (text(bytes, it.name), text(bytes, it.value))).collect(),
            framing: framing(head.framing),
            keeps_alive: head.keeps_alive,
            waits: head.waits,
            upgrades: head.upgrades,
        },
    }
}

/// The answer to all prefixes agrees with the answer to the whole: nothing that was said early is taken back.
fn check_splits(bytes: &[u8]) -> Found {
    let whole = parse(bytes);
    let size = if let Found::Whole { size, .. } = &whole { *size } else { bytes.len() };
    let mut scanned = 0;
    for end in 0..=bytes.len() {
        let found = parse(&bytes[..end]);
        match &whole {
            Found::More => assert_eq!(found, Found::More),
            Found::Refused(_) => assert!(found == Found::More || found == whole, "{found:?} at {end} of {whole:?}"),
            Found::Whole { .. } => assert_eq!(found, if end < size { Found::More } else { whole.clone() }, "at {end}"),
        }
        // The shortcut for heads that drip in never hides the end of one.
        if end == size && whole != Found::More && matches!(whole, Found::Whole { .. }) {
            assert!(may_end(&bytes[..end], scanned) || scanned == 0);
        }
        if end < size {
            scanned = end;
        }
    }
    // What follows changes nothing.
    if whole != Found::More {
        for more in [&b"GET / HTTP/1.1\r\n\r\n"[..], b"\0", b"\r\n", b" x: y\r\n\r\n"] {
            assert_eq!(parse(&[bytes, more].concat()), whole);
        }
    }
    whole
}

const REFUSED: &[(&str, &str)] = &[
    // The first line
    ("\r\nGET / HTTP/1.1\r\nHost: a\r\n\r\n", "line"),
    (" GET / HTTP/1.1\r\nHost: a\r\n\r\n", "line"),
    ("GET  / HTTP/1.1\r\nHost: a\r\n\r\n", "line"),
    ("GET /  HTTP/1.1\r\nHost: a\r\n\r\n", "line"),
    ("GET / HTTP/1.1 \r\nHost: a\r\n\r\n", "line"),
    ("GET\t/ HTTP/1.1\r\nHost: a\r\n\r\n", "line"),
    ("GET / HTTP/1.1\nHost: a\r\n\r\n", "line"),
    ("GET / HTTP/1.1\rHost: a\r\n\r\n", "line"),
    ("GET /\r\nHost: a\r\n\r\n", "line"),
    ("GET http://a/ HTTP/1.1\r\nHost: a\r\n\r\n", "line"),
    ("CONNECT a:443 HTTP/1.1\r\nHost: a\r\n\r\n", "line"),
    ("GET * HTTP/1.1\r\nHost: a\r\n\r\n", "line"),
    ("OPTIONS *x HTTP/1.1\r\nHost: a\r\n\r\n", "line"),
    ("GET x HTTP/1.1\r\nHost: a\r\n\r\n", "line"),
    ("GET /a#b HTTP/1.1\r\nHost: a\r\n\r\n", "line"),
    ("GET /a\x01b HTTP/1.1\r\nHost: a\r\n\r\n", "line"),
    ("GET /a\x7f HTTP/1.1\r\nHost: a\r\n\r\n", "line"),
    ("G(T / HTTP/1.1\r\nHost: a\r\n\r\n", "line"),
    ("GET / http/1.1\r\nHost: a\r\n\r\n", "line"),
    ("GET / HTTP/11\r\nHost: a\r\n\r\n", "line"),
    ("GET / HTTP/1.10\r\nHost: a\r\n\r\n", "line"),
    ("GET / HTTP/1.2\r\nHost: a\r\n\r\n", "version"),
    ("GET / HTTP/2.0\r\nHost: a\r\n\r\n", "version"),
    ("GET / HTTP/0.9\r\nHost: a\r\n\r\n", "version"),
    // Fields
    ("GET / HTTP/1.1\r\nHost : a\r\n\r\n", "field"),
    ("GET / HTTP/1.1\r\nHost\t: a\r\n\r\n", "field"),
    ("GET / HTTP/1.1\r\n Host: a\r\n\r\n", "field"),
    ("GET / HTTP/1.1\r\nHost: a\r\n b\r\n\r\n", "field"),
    ("GET / HTTP/1.1\r\nHost: a\r\nX: 1\r\n\t2\r\n\r\n", "field"),
    ("GET / HTTP/1.1\r\nHost: a\nX: 1\r\n\r\n", "field"),
    ("GET / HTTP/1.1\r\nHost: a\rX: 1\r\n\r\n", "field"),
    ("GET / HTTP/1.1\r\nHost: a\r\r\n\r\n", "field"),
    ("GET / HTTP/1.1\r\nHost: a\r\n\n", "field"),
    ("GET / HTTP/1.1\r\nHost: a\r\n\rx", "field"),
    ("GET / HTTP/1.1\r\n: a\r\n\r\n", "field"),
    ("GET / HTTP/1.1\r\nHost\r\n\r\n", "field"),
    ("GET / HTTP/1.1\r\nHost: a\r\nX[]: 1\r\n\r\n", "field"),
    ("GET / HTTP/1.1\r\nHost: a\r\nX: a\0b\r\n\r\n", "field"),
    // The host
    ("GET / HTTP/1.1\r\n\r\n", "host"),
    ("GET / HTTP/1.1\r\nHost: a\r\nHost: a\r\n\r\n", "host"),
    ("GET / HTTP/1.1\r\nHost: a\r\nhost: b\r\n\r\n", "host"),
    ("GET / HTTP/1.1\r\nHost: a/b\r\n\r\n", "host"),
    ("GET / HTTP/1.1\r\nHost: a b\r\n\r\n", "host"),
    ("GET / HTTP/1.1\r\nHost: a@b\r\n\r\n", "host"),
    ("GET / HTTP/1.0\r\nHost: a\r\nHost: a\r\n\r\n", "host"),
    // The body's length
    ("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n", "length"),
    ("POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\nContent-Length: 5\r\n\r\n", "length"),
    ("POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: gzip\r\nContent-Length: 5\r\n\r\n", "length"),
    ("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 5\r\nContent-Length: 5\r\n\r\n", "length"),
    ("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 5\r\nContent-Length: 6\r\n\r\n", "length"),
    ("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 5, 5\r\n\r\n", "length"),
    ("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: +5\r\n\r\n", "length"),
    ("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: -5\r\n\r\n", "length"),
    ("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 05\r\n\r\n", "length"),
    ("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 0x5\r\n\r\n", "length"),
    ("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 5 5\r\n\r\n", "length"),
    ("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 5_0\r\n\r\n", "length"),
    ("POST / HTTP/1.1\r\nHost: a\r\nContent-Length:\r\n\r\n", "length"),
    ("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 1000000000000000\r\n\r\n", "length"),
    ("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 18446744073709551621\r\n\r\n", "length"),
    ("POST / HTTP/1.0\r\nTransfer-Encoding: chunked\r\n\r\n", "length"),
    ("POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: gzip, chunked\r\n\r\n", "coding"),
    ("POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked, chunked\r\n\r\n", "coding"),
    ("POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\nTransfer-Encoding: chunked\r\n\r\n", "coding"),
    ("POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: identity\r\n\r\n", "coding"),
    ("POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: \"chunked\"\r\n\r\n", "coding"),
    ("POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: xchunked\r\n\r\n", "coding"),
    ("POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding:\r\n\r\n", "coding"),
    // What we don't promise
    ("POST / HTTP/1.1\r\nHost: a\r\nExpect: 200-ok\r\nContent-Length: 1\r\n\r\n", "expectation"),
];

#[test]
fn refusals() {
    for (request, refusal) in REFUSED {
        assert_eq!(check_splits(request.as_bytes()), Found::Refused(refusal), "{request:?}");
    }
    println!("{} refused requests, each split at every byte", REFUSED.len());
}

#[test]
fn limits() {
    let long = format!("GET /{} HTTP/1.1\r\nHost: a\r\n\r\n", "a".repeat(3000));
    assert_eq!(check_splits(long.as_bytes()), Found::Refused("too large"));
    let mut many = "GET / HTTP/1.1\r\nHost: a\r\n".to_string();
    many.push_str(&"x: y\r\n".repeat(20));
    many.push_str("\r\n");
    assert_eq!(check_splits(many.as_bytes()), Found::Refused("too large"));
    // Just as long as may be, and one byte longer
    for (extra, is_whole) in [(0, true), (1, false)] {
        let start = "GET / HTTP/1.1\r\nHost: a\r\nX: ";
        let request = format!("{start}{}\r\n\r\n", "b".repeat(2048 - start.len() - 4 + extra));
        assert_eq!(matches!(check_splits(request.as_bytes()), Found::Whole { .. }), is_whole);
    }
}

#[test]
fn requests() {
    let request = b"POST /a%20b?c=d HTTP/1.1\r\nhOST:a.example:80\r\nX:\t one two \t\r\nEmpty:\r\nContent-Length: 12\r\n\
        Expect: 100-Continue\r\n\r\n";
    assert_eq!(check_splits(request), Found::Whole {
        size: request.len(), method: "POST".into(), target: "/a%20b?c=d".into(), minor: 1,
        fields: [("hOST", "a.example:80"), ("X", "one two"), ("Empty", ""), ("Content-Length", "12"),
            ("Expect", "100-Continue")].map(|(a, b)| (a.to_string(), b.to_string())).to_vec(),
        framing: "12".into(), keeps_alive: true, waits: true, upgrades: false,
    });
    let facts = |request: &str| match check_splits(request.as_bytes()) {
        Found::Whole { framing, keeps_alive, waits, upgrades, .. } => (framing, keeps_alive, waits, upgrades),
        other => panic!("{other:?} for {request:?}"),
    };
    let say = |a: &str, b, c, d| (a.to_string(), b, c, d);
    assert_eq!(facts("GET / HTTP/1.0\r\n\r\n"), say("empty", false, false, false));
    assert_eq!(facts("GET / HTTP/1.0\r\nConnection: Keep-Alive\r\n\r\n"), say("empty", true, false, false));
    assert_eq!(facts("GET / HTTP/1.1\r\nHost:\r\n\r\n"), say("empty", true, false, false));
    assert_eq!(facts("OPTIONS * HTTP/1.1\r\nHost: a\r\n\r\n"), say("empty", true, false, false));
    assert_eq!(facts("GET / HTTP/1.1\r\nHost: a\r\nConnection: x,, close ,y\r\n\r\n"), say("empty", false, false, false));
    assert_eq!(facts("GET / HTTP/1.1\r\nHost: a\r\nConnection: x\r\nConnection: close\r\n\r\n"), say("empty", false, false, false));
    assert_eq!(facts("GET / HTTP/1.1\r\nHost: a\r\nConnection: closed\r\n\r\n"), say("empty", true, false, false));
    assert_eq!(facts("POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: Chunked\r\n\r\n"), say("chunked", true, false, false));
    assert_eq!(facts("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 0\r\nExpect: 100-continue\r\n\r\n"), say("0", true, false, false));
    assert_eq!(facts("GET / HTTP/1.1\r\nHost: a\r\nConnection: keep-alive, Upgrade\r\nUpgrade: WebSocket\r\n\r\n"), say("empty", true, false, true));
    assert_eq!(facts("POST / HTTP/1.1\r\nHost: a\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n"), say("empty", true, false, false));
    assert_eq!(facts("GET / HTTP/1.1\r\nHost: a\r\nUpgrade: websocket\r\n\r\n"), say("empty", true, false, false));
    assert_eq!(facts("GET / HTTP/1.1\r\nHost: a\r\nConnection: upgrade\r\n\r\n"), say("empty", true, false, false));
    assert_eq!(facts("GET / HTTP/1.0\r\nConnection: upgrade\r\nUpgrade: websocket\r\n\r\n"), say("empty", false, false, false));
    // A client of HTTP/1.0 doesn't know what a 100 is.
    assert_eq!(facts("POST / HTTP/1.0\r\nContent-Length: 5\r\nExpect: 100-continue\r\n\r\n"), say("5", false, false, false));
}

/// Each method that has a name of its own, and some that haven't, with both versions
#[test]
fn methods() {
    for (name, is) in [("GET", Method::Get), ("HEAD", Method::Head), ("POST", Method::Post), ("PUT", Method::Put), ("DELETE", Method::Delete),
        ("OPTIONS", Method::Options), ("PATCH", Method::Patch), ("get", Method::Other), ("GETS", Method::Other), ("GE", Method::Other), ("PURGE", Method::Other)] {
        for minor in [0, 1] {
            let request = format!("{name} / HTTP/1.{minor}\r\nHost: a\r\n\r\n");
            match parse_request(request.as_bytes(), &LIMITS) {
                RequestStart::Whole(head) => assert!(head.method == is && head.minor == minor, "{request:?}"),
                _ => panic!("{request:?} is refused"),
            }
        }
    }
}

/// A generator that needs no crate.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit as u64) as usize
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len())]
    }
}

/// These bytes with one to three of them, or of their lines, changed.
fn changed(bytes: &[u8], random: &mut Random) -> Vec<u8> {
    let bytes_that_matter = b"\r\n\t :;,/*?#%0159azAZ\0\x7f\x80\xff\"()HTP.+-_";
    let mut bytes = bytes.to_vec();
    for _ in 0..=random.below(3) {
        let at = random.below(bytes.len());
        let byte = random.pick(bytes_that_matter);
        match random.below(4) {
            0 => bytes[at] = byte,
            1 => bytes.insert(at, byte),
            2 => {
                bytes.remove(at);
            }
            // One line twice, or somewhere else
            _ => {
                let mut lines: Vec<Vec<u8>> = bytes.split_inclusive(|&it| it == b'\n').map(|it| it.to_vec()).collect();
                let line = lines[random.below(lines.len())].clone();
                let to = random.below(lines.len() + 1);
                lines.insert(to, line);
                bytes = lines.concat();
            }
        }
    }
    bytes
}

/// Changes one to three bytes of good requests, and asks an independent and plain reading of the rules whether the result is
/// still a request.
#[test]
fn mutations() {
    let bases: [&[u8]; 5] = [
        b"GET /xrpc/a.b?c=d&e=%20 HTTP/1.1\r\nHost: a.example\r\nAccept: */*\r\n\r\n",
        b"POST / HTTP/1.1\r\nHost: a:1\r\nContent-Length: 10\r\nX: y z\r\n\r\n",
        b"POST /a HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n",
        b"PUT /a HTTP/1.1\r\nHost: a\r\nContent-Length: 1\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n",
        b"GET / HTTP/1.0\r\nConnection: keep-alive\r\n\r\n",
    ];
    let mut random = Random(0x9e3779b97f4a7c15);
    let (mut whole, mut refused, mut more) = (0, 0, 0);
    for _ in 0..400_000 {
        let bytes = changed(random.pick(&bases), &mut random);
        let expected = plain_reading(&bytes);
        match parse(&bytes) {
            Found::Whole { size, framing, target, fields, .. } => {
                whole += 1;
                assert_eq!(Some((size, framing, target, fields)), expected, "{:?}", String::from_utf8_lossy(&bytes));
            }
            Found::Refused(_) => {
                refused += 1;
                assert_eq!(None, expected, "{:?}", String::from_utf8_lossy(&bytes));
            }
            Found::More => {
                more += 1;
                assert_eq!(None, expected, "{:?}", String::from_utf8_lossy(&bytes));
            }
        }
    }
    println!("400000 changed requests: {whole} whole, {refused} refused, {more} not at their end");
}

type Reading = (usize, String, String, Vec<(String, String)>);

type Fields = Vec<(Vec<u8>, Vec<u8>)>;

/// The lines of the head that starts these bytes, without their ends, and where it ends.
fn plain_lines(bytes: &[u8]) -> Option<(Vec<&[u8]>, usize)> {
    let end = (0..bytes.len()).find(|&at| bytes[at..].starts_with(b"\r\n\r\n"))?;
    let mut lines = Vec::new();
    let mut rest = &bytes[..end];
    while let Some(at) = (0..rest.len()).find(|&at| rest[at..].starts_with(b"\r\n")) {
        lines.push(&rest[..at]);
        rest = &rest[at + 2..];
    }
    lines.push(rest);
    Some((lines, end + 4))
}

fn is_token(text: &[u8]) -> bool {
    !text.is_empty() && text.iter().all(|it| it.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(it))
}

fn is_value(text: &[u8]) -> bool {
    text.iter().all(|&it| (it >= 32 || it == 9) && it != 127)
}

fn plain_fields(lines: &[&[u8]]) -> Option<Fields> {
    let mut fields = Vec::new();
    for line in lines {
        let colon = line.iter().position(|&it| it == b':')?;
        let (name, value) = (&line[..colon], &line[colon + 1..]);
        if !is_token(name) || !is_value(value) {
            return None;
        }
        let is_blank = |it: &u8| *it == 32 || *it == 9;
        let start = value.iter().position(|it| !is_blank(it)).unwrap_or(value.len());
        let end = value.iter().rposition(|it| !is_blank(it)).map_or(start, |it| it + 1);
        fields.push((name.to_vec(), value[start..end].to_vec()));
    }
    Some(fields)
}

fn values(fields: &Fields, name: &str) -> Vec<Vec<u8>> {
    fields.iter().filter(|it| it.0.eq_ignore_ascii_case(name.as_bytes())).map(|it| it.1.clone()).collect()
}

/// `neither` if the fields have no length and no coding, and nothing if they have what is refused.
fn plain_framing(fields: &Fields, minor: u8, neither: &str) -> Option<String> {
    match (&values(fields, "content-length")[..], &values(fields, "transfer-encoding")[..]) {
        ([], []) => Some(neither.to_string()),
        ([length], []) => {
            let text = String::from_utf8(length.clone()).ok()?;
            let is_plain = !text.is_empty() && text.len() <= 15 && text.bytes().all(|it| it.is_ascii_digit())
                && (text == "0" || !text.starts_with('0'));
            is_plain.then_some(text)
        }
        ([], [coding]) if minor == 1 && coding.eq_ignore_ascii_case(b"chunked") => Some("chunked".to_string()),
        _ => None,
    }
}

fn lossy(fields: &Fields) -> Vec<(String, String)> {
    let text = |it: &[u8]| String::from_utf8_lossy(it).into_owned();
    fields.iter().map(|it| (text(&it.0), text(&it.1))).collect()
}

/// The rules of specs/Request.antt, written line by line and without a thought for speed.
fn plain_reading(bytes: &[u8]) -> Option<Reading> {
    let (lines, size) = plain_lines(bytes)?;
    let parts: Vec<&[u8]> = lines[0].split(|&byte| byte == b' ').collect();
    let [method, target, version] = parts[..] else { return None };
    let is_path = target.first() == Some(&b'/') || (target == b"*" && method == b"OPTIONS");
    if !is_token(method) || !is_path || target.iter().any(|&it| it <= 32 || it == 127 || it == b'#') {
        return None;
    }
    let minor = match version {
        b"HTTP/1.0" => 0,
        b"HTTP/1.1" => 1,
        _ => return None,
    };
    let fields = plain_fields(&lines[1..])?;
    if fields.len() > LIMITS.fields || size > LIMITS.bytes {
        return None;
    }
    let hosts = values(&fields, "host");
    let is_host = |it: &u8| it.is_ascii_alphanumeric() || b"!$%&'()*+,-.:;=[]_~".contains(it);
    if hosts.len() > 1 || (hosts.is_empty() && minor == 1) || hosts.iter().any(|it| !it.iter().all(is_host)) {
        return None;
    }
    if values(&fields, "expect").iter().any(|it| !it.eq_ignore_ascii_case(b"100-continue")) {
        return None;
    }
    let framing = plain_framing(&fields, minor, "empty")?;
    Some((size, framing, String::from_utf8_lossy(target).into_owned(), lossy(&fields)))
}

// ---- Responses

fn response(bytes: &str, to_head: bool) -> Result<(u16, String, bool), String> {
    match parse_response(bytes.as_bytes(), &LIMITS, to_head) {
        ResponseStart::Whole(head) => Ok((head.status, framing(head.framing), head.keeps_alive)),
        ResponseStart::More => Err("more".into()),
        ResponseStart::Refused(refusal) => Err(name(refusal).into()),
    }
}

#[test]
fn responses() {
    for (bytes, to_head, expected) in [
        ("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n", false, Ok((200, "5", true))),
        ("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n", true, Ok((200, "empty", true))),
        ("HTTP/1.1 200\r\nTransfer-Encoding: chunked\r\n\r\n", false, Ok((200, "chunked", true))),
        ("HTTP/1.1 200 \r\n\r\n", false, Ok((200, "close", false))),
        ("HTTP/1.0 200 OK\r\nContent-Length: 1\r\n\r\n", false, Ok((200, "1", false))),
        ("HTTP/1.1 304 Not Modified\r\nContent-Length: 9\r\n\r\n", false, Ok((304, "empty", true))),
        ("HTTP/1.1 100 Continue\r\n\r\n", false, Ok((100, "empty", true))),
        ("HTTP/1.1 199 Early\r\nContent-Length: 9\r\n\r\n", false, Ok((199, "empty", true))),
        ("HTTP/1.1 205 Reset Content\r\nContent-Length: 9\r\n\r\n", false, Ok((205, "9", true))),
        ("HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\n", false, Ok((200, "5", false))),
        ("HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Length: 5\r\n\r\n", false, Err("length")),
        ("HTTP/1.1 200 OK\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n", false, Err("length")),
        ("HTTP/1.1 200 OK\nContent-Length: 5\n\n", false, Err("line")),
        ("HTTP/1.1 099 No\r\n\r\n", false, Err("line")),
        ("HTTP/1.1 20 OK\r\n\r\n", false, Err("line")),
        ("HTTP/1.1  200 OK\r\n\r\n", false, Err("line")),
        ("HTTP/2.0 200 OK\r\n\r\n", false, Err("version")),
        ("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n", false, Err("more")),
    ] {
        let expected = expected.map(|(a, b, c)| (a, b.to_string(), c)).map_err(|it: &str| it.to_string());
        assert_eq!(response(bytes, to_head), expected, "{bytes:?}");
    }
}

/// Size, status, minor version, where the body ends, whether another answer may follow, and the fields.
type Answer = (usize, u16, u8, String, bool, Vec<(String, String)>);

/// The rules of specs/Response.antt, written like `plain_reading`.
fn plain_answer(bytes: &[u8], limits: &HeadLimits, to_head: bool) -> Option<Answer> {
    let (lines, size) = plain_lines(bytes)?;
    let minor = match lines[0].get(..9)? {
        b"HTTP/1.0 " => 0,
        b"HTTP/1.1 " => 1,
        _ => return None,
    };
    let (digits, reason) = (lines[0].get(9..12)?, &lines[0][12..]);
    let is_reason = reason.is_empty() || (reason[0] == b' ' && is_value(reason));
    if !digits.iter().all(|it| it.is_ascii_digit()) || digits[0] == b'0' || !is_reason {
        return None;
    }
    let status: u16 = std::str::from_utf8(digits).unwrap().parse().unwrap();
    let fields = plain_fields(&lines[1..])?;
    if fields.len() > limits.fields || size > limits.bytes {
        return None;
    }
    let by_fields = plain_framing(&fields, minor, "close")?;
    let end = if to_head || matches!(status, 100..200 | 204 | 304) { "empty".to_string() } else { by_fields };
    let options = values(&fields, "connection").join(&b',');
    let options = String::from_utf8_lossy(&options).to_ascii_lowercase();
    let lists = |name: &str| options.split(',').any(|it| it.trim_matches([' ', '\t']) == name);
    let keeps_alive = !lists("close") && (minor == 1 || lists("keep-alive")) && end != "close";
    Some((size, status, minor, end, keeps_alive, lossy(&fields)))
}

/// What `parse_response`'s contract says, tried on good answers that were changed: what it finds is what the plain reading finds,
/// a refusal stands whatever comes, and `more` is only said when there is no whole head and room for one.
#[test]
fn changed_responses() {
    let bases: [&[u8]; 7] = [
        b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nDate: x y\r\n\r\n",
        b"HTTP/1.1 200\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
        b"HTTP/1.0 404 Not Found\r\nConnection: a, keep-alive\r\nContent-Length: 0\r\n\r\n",
        b"HTTP/1.1 304 Not Modified\r\nContent-Length: 5\r\n\r\n",
        b"HTTP/1.1 204 \r\nETag: \"a\"\r\n\r\n",
        b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\n\r\n",
        b"HTTP/1.0 200 OK\r\n\r\nHTTP/1.1 200 OK\r\n\r\n",
    ];
    // What could still make a head of what came: ends of its first line, of a field and of the whole
    let endings: [&[u8]; 10] = [
        b"", b"\n", b"\r\n", b"\n\r\n", b"\r\n\r\n", b":\r\n\r\n", b"a:\r\n\r\n", b"0\r\n\r\n", b" 200\r\n\r\n",
        b"HTTP/1.1 200\r\n\r\n",
    ];
    let mut random = Random(0x2545f4914f6cdd1d);
    let (mut whole, mut refused, mut more, mut hidden) = (0, 0, 0, 0);
    for _ in 0..400_000 {
        let mut bytes = changed(random.pick(&bases), &mut random);
        if random.below(3) == 0 {
            bytes.truncate(random.below(bytes.len() + 1));
        }
        let to_head = random.below(3) == 0;
        let limits = HeadLimits {
            bytes: random.pick(&[2048, bytes.len(), bytes.len().saturating_sub(1)]),
            fields: random.pick(&[20, 2, 1]),
        };
        let expected = plain_answer(&bytes, &limits, to_head);
        let shown = String::from_utf8_lossy(&bytes);
        match parse_response(&bytes, &limits, to_head) {
            ResponseStart::Whole(it) => {
                whole += 1;
                let fields = it.fields.iter().map(|field| (text(&bytes, field.name), text(&bytes, field.value))).collect();
                let found = (it.size, it.status, it.minor, framing(it.framing), it.keeps_alive, fields);
                assert_eq!(Some(found), expected, "{shown:?}");
            }
            ResponseStart::Refused(_) => {
                refused += 1;
                for ending in endings {
                    let longer = [&bytes, ending].concat();
                    assert_eq!(None, plain_answer(&longer, &limits, to_head), "{shown:?} with {ending:?}");
                }
            }
            ResponseStart::More => {
                more += 1;
                assert_eq!(None, expected, "{shown:?}");
                assert!(bytes.len() < limits.bytes, "{shown:?} fills all that it may, and more is waited for");
            }
        }
        // `may_end`'s contract, for answers and for requests
        let from = random.below(bytes.len() + 2);
        if !may_end(&bytes, from) && plain_answer(&bytes[..from.min(bytes.len())], &limits, to_head).is_none() {
            hidden += 1;
            assert_eq!(None, expected, "{shown:?} from {from}");
        }
    }
    println!("400000 changed answers: {whole} whole, {refused} refused, {more} not at their end, {hidden} not looked at");
    assert!(whole > 40_000 && refused > 40_000 && more > 10_000 && hidden > 40_000);
}

// ---- Chunks

/// Reads a chunked body that comes in pieces of the given sizes. Gives the data and where the body ended.
fn read_chunks(bytes: &[u8], piece: usize, limit: u32) -> Result<(Vec<u8>, usize), &'static str> {
    let mut chunks = Chunks::new(limit);
    let mut data = Vec::new();
    let mut start = 0;
    while start < bytes.len() {
        let here = &bytes[start..(start + piece).min(bytes.len())];
        let mut at = 0;
        loop {
            match chunks.step(here, at) {
                ChunkStep::More => break,
                ChunkStep::Data(from, to) => {
                    assert!(from < to && to <= here.len() && from >= at);
                    data.extend_from_slice(&here[from..to]);
                    at = to;
                }
                ChunkStep::Done(end) => return Ok((data, start + end)),
                ChunkStep::Refused => return Err("refused"),
            }
        }
        start += here.len();
    }
    Err("more")
}

#[test]
fn chunks() {
    let good: &[(&str, &str)] = &[
        ("0\r\n\r\n", ""),
        ("5\r\nhello\r\n0\r\n\r\n", "hello"),
        ("05;a=b;c=\"d\"\r\nhello\r\n1\r\n \r\n000\r\nX: y\r\nZ:\r\n\r\n", "hello "),
        ("a\r\n0\r\n\r\n12345\r\n0\r\n\r\n", "0\r\n\r\n12345"),
        ("A\r\n0123456789\r\n0;x\r\n\r\n", "0123456789"),
        ("10\r\n0123456789abcdef\r\n0000001\r\n!\r\n0\r\n\r\n", "0123456789abcdef!"),
    ];
    for (body, data) in good {
        for piece in 1..=body.len() + 1 {
            assert_eq!(read_chunks(format!("{body}GET").as_bytes(), piece, 100), Ok((data.as_bytes().to_vec(), body.len())));
        }
        for end in 0..body.len() {
            assert_eq!(read_chunks(&body.as_bytes()[..end], 3, 100), Err("more"));
        }
    }
    let bad = ["\r\n", " 5\r\nhello\r\n", "5 \r\nhello\r\n", "0x5\r\nhello\r\n", "+5\r\nhello\r\n", "5\nhello\r\n", "5\r\nhello\n0\r\n\r\n",
        "5\r\nhello0\r\n\r\n", "5\r\nhellox\r\n", "123456789\r\n", "000000005\r\nhello\r\n", "g\r\n", ";\r\n", "5;\n\r\nhello\r\n", "5;\rx",
        "0\r\nX : y\r\n\r\n", "0\r\n x: y\r\n\r\n", "0\r\nx: y\n\r\n", "0\r\nx\r\n\r\n", "0\r\n\rx", "-1\r\n", "5\r\r\n", "0\r\n: y\r\n\r\n"];
    for body in bad {
        for piece in 1..=body.len() {
            assert_eq!(read_chunks(body.as_bytes(), piece, 100), Err("refused"), "{body:?} in pieces of {piece}");
        }
    }
    // What isn't data is limited, in one place and not in all.
    let long = format!("5;{}\r\nhello\r\n0\r\n\r\n", "x".repeat(200));
    assert_eq!(read_chunks(long.as_bytes(), 7, 100), Err("refused"));
    let many = format!("{}0\r\n\r\n", "1\r\nx\r\n".repeat(1000));
    assert_eq!(read_chunks(many.as_bytes(), 7, 100), Ok((vec![b'x'; 1000], many.len())));
    println!("{} good and {} bad bodies, in pieces of every size", good.len(), bad.len());
}


/// Requests one after another, as a connection reads them that gets the stream in such pieces: each one's method and body, and what was left.
fn read_requests(stream: &[u8], piece: usize) -> Result<(Vec<(Vec<u8>, Vec<u8>)>, Vec<u8>), &'static str> {
    let (mut inbox, mut body, mut all) = (Inbox::new(), None, Vec::new());
    for new in stream.chunks(piece) {
        let bytes = inbox.show(new);
        let mut at = 0;
        loop {
            if body.is_none() {
                match parse_request(&bytes[at..], &LIMITS) {
                    RequestStart::More => break,
                    RequestStart::Refused(_) => return Err("refused"),
                    RequestStart::Whole(it) => {
                        all.push((bytes[at + it.name.start..at + it.name.end].to_vec(), Vec::new()));
                        body = Some(BodyReader::new(it.framing));
                        at += it.size;
                    }
                }
            }
            match body.as_mut().unwrap().part(bytes, &mut at) {
                Part::More => break,
                Part::Data(piece) => all.last_mut().unwrap().1.extend_from_slice(piece),
                Part::Done => body = None,
                Part::Refused => return Err("not a body"),
            }
        }
        inbox.keep(new, at);
    }
    Ok((all, inbox.show(&[]).to_vec()))
}

/// Whatever stands in a body, also what looks like a request or like a body's end, the next request begins behind it, however the stream is cut.
#[test]
fn one_request_after_another() {
    let bodies = ["", "a", "hello", "GET /admin HTTP/1.1\r\nHost: a\r\n\r\n", "0\r\n\r\n", "\r\n", "3\r\nabc\r\n0\r\n\r\nGET / HTTP/1.1\r\n"];
    let heads = ["GET / HTTP/1.1\r\nHost: a\r\n\r\n", "PUT /b HTTP/1.1\r\nHost: a\r\nContent-Length: 0\r\n\r\n"];
    let sized = |body: &str| format!("POST /c HTTP/1.1\r\nHost: a\r\nContent-Length: {}\r\n\r\n{body}", body.len());
    let chunked = |body: &str, size: usize| {
        let chunks: String = body.as_bytes().chunks(size).map(|it| format!("{:x};x=y\r\n{}\r\n", it.len(), std::str::from_utf8(it).unwrap())).collect();
        format!("DELETE /d HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n{chunks}0\r\nmore: of it\r\n\r\n")
    };
    for body in bodies {
        let pair = |method: &str, body: &str| (method.as_bytes().to_vec(), body.as_bytes().to_vec());
        let stream = [heads[0], &sized(body), &chunked(body, 4), heads[1], &chunked(body, 100), &sized(body), heads[0], "GET /"].concat();
        let all = vec![pair("GET", ""), pair("POST", body), pair("DELETE", body), pair("PUT", ""), pair("DELETE", body), pair("POST", body), pair("GET", "")];
        for piece in (1..40).chain([100, stream.len() - 1, stream.len()]) {
            assert_eq!(read_requests(stream.as_bytes(), piece), Ok((all.clone(), b"GET /".to_vec())), "{body:?} in pieces of {piece}");
        }
    }
}

/// Reads of any size, of which any part is used, against a list that does the same: no byte is lost, none comes twice, and none overtakes another.
#[test]
fn what_is_left_over() {
    let mut random = Random(23);
    let (mut inbox, mut left, mut next) = (Inbox::new(), Vec::new(), 0);
    for round in 0..200_000 {
        let new: Vec<u8> = (0..random.pick(&[0, 0, 1, 2, 5, 300])).map(|it| (next + it) as u8).collect();
        next += new.len();
        left.extend_from_slice(&new);
        assert!(inbox.show(&new) == left, "round {round}");
        let used = random.pick(&[0, 0, 1, 2, left.len().saturating_sub(1), left.len(), left.len() + 1]);
        inbox.keep(&new, used);
        left.drain(..used.min(left.len()));
        assert!(inbox.is_empty() == left.is_empty() && inbox.held() >= left.len(), "round {round}");
        // It gives back its memory as soon as nothing is left.
        assert!(!left.is_empty() || inbox.held() == 0, "round {round}");
    }
}

/// A head that comes one byte at a time isn't moved each time: the bytes that wait stay where they are until their memory has to grow, which then doubles.
#[test]
fn one_byte_at_a_time() {
    let mut inbox = Inbox::new();
    let (mut place, mut moves) = (std::ptr::null(), 0);
    for count in 1..=65536 {
        let bytes = inbox.show(b"a");
        assert_eq!(bytes.len(), count);
        moves += (bytes.as_ptr() != place) as usize;
        place = bytes.as_ptr();
        inbox.keep(b"a", 0);
    }
    assert!(moves <= 18 && inbox.held() <= 2 * 65536, "{moves} moves, {} bytes", inbox.held());
}

/// What one body is, where it ends, and when a connection may end: with no length it goes on, and a length that isn't there yet is no end.
#[test]
fn a_body_of_each_kind() {
    let read = |framing: Framing, stream: &[u8], piece: usize| {
        let (mut reader, mut found, mut used) = (BodyReader::new(framing), Vec::new(), 0);
        for bytes in stream.chunks(piece) {
            let mut at = 0;
            loop {
                match reader.part(bytes, &mut at) {
                    Part::More => break,
                    Part::Data(piece) => found.extend_from_slice(piece),
                    Part::Done => return (found, used + at, "done", reader.may_end(), reader.left()),
                    Part::Refused => return (found, used + at, "refused", reader.may_end(), reader.left()),
                }
            }
            assert_eq!(at, bytes.len());
            used += at;
        }
        (found, used, "more", reader.may_end(), reader.left())
    };
    let stream = b"5\r\nhello\r\n0\r\n\r\nGET /";
    for piece in 1..=stream.len() {
        assert_eq!(read(Framing::Empty, stream, piece), (vec![], 0, "done", true, Some(0)));
        for length in 0..stream.len() {
            assert_eq!(read(Framing::Length(length as u64), stream, piece), (stream[..length].to_vec(), length, "done", true, Some(0)));
        }
        assert_eq!(read(Framing::Length(u64::MAX), stream, piece), (stream.to_vec(), stream.len(), "more", false, Some(u64::MAX - stream.len() as u64)));
        assert_eq!(read(Framing::Chunked, stream, piece), (b"hello".to_vec(), stream.len() - 5, "done", false, None));
        assert_eq!(read(Framing::Close, stream, piece), (stream.to_vec(), stream.len(), "more", true, None));
        assert_eq!(read(Framing::Chunked, &stream[..12], piece), (b"hello".to_vec(), 12, "more", false, None));
    }
    // Its last byte came, but its end is said only when it is asked again, also with nothing left to look at.
    let (mut reader, mut at) = (BodyReader::new(Framing::Length(3)), 0);
    assert!(matches!(reader.part(b"abc", &mut at), Part::Data(b"abc")) && at == 3 && reader.may_end());
    assert!(matches!(reader.part(b"abc", &mut at), Part::Done) && at == 3);
    // A place beyond the end
    let (mut reader, mut at) = (BodyReader::new(Framing::Length(3)), 4);
    assert!(matches!(reader.part(b"abc", &mut at), Part::More) && reader.left() == Some(3));
    assert!(matches!(BodyReader::new(Framing::Close).part(b"abc", &mut at), Part::More));
    // More than 8 KiB of what isn't data
    let long = |count: usize| format!("5;{}\r\nhello\r\n0\r\n\r\n", "x".repeat(count)).into_bytes();
    assert_eq!(read(Framing::Chunked, &long(8188), 1000).2, "done");
    assert_eq!(read(Framing::Chunked, &long(8189), 1000).2, "refused");
}

/// Where a CR or an LF has to stand, no other byte does. If one did, we would end a body elsewhere than whoever reads it before or after us, and
/// that makes two requests of one.
#[test]
fn line_ends_of_chunks() {
    let body = b"5;a\r\nhello\r\n1\r\nx\r\n0\r\nb: c\r\nd:\r\n\r\n";
    assert_eq!(read_chunks(body, 1, 100), Ok((b"hellox".to_vec(), body.len())));
    let mut count = 0;
    for at in (0..body.len()).filter(|at| b"\r\n".contains(&body[*at])) {
        for other in (0..=255).filter(|other| *other != body[at]) {
            let mut changed = body.to_vec();
            changed[at] = other;
            // What would end a body that isn't at its end yet
            changed.extend_from_slice(b"\r\n0\r\n\r\n");
            for piece in [1, 4, changed.len()] {
                assert_eq!(read_chunks(&changed, piece, 100), Err("refused"), "{other} at {at}, in pieces of {piece}");
            }
            count += 1;
        }
    }
    assert_eq!(count, 16 * 255);
}

/// The most bytes that stand in one place and aren't data, with a limit of as many and of each fewer.
#[test]
fn limits_of_chunks() {
    for (body, longest) in [("0\r\n\r\n", 5), ("0;abc\r\na:\r\n\r\n", 13), ("1;ab\r\nx\r\n0\r\n\r\n", 7), ("1\r\nx\r\n2;abcdef\r\nxy\r\n0\r\n\r\n", 12)] {
        for piece in 1..=body.len() {
            for limit in 0..longest {
                assert_eq!(read_chunks(body.as_bytes(), piece, limit), Err("refused"), "{body:?} with {limit}, in pieces of {piece}");
            }
            assert!(read_chunks(body.as_bytes(), piece, longest).is_ok_and(|it| it.1 == body.len()), "{body:?} with {longest}, in pieces of {piece}");
        }
    }
}

/// A place beyond the end is as good as the end: nothing is read, nothing changes, and nobody has to promise anything.
#[test]
fn beyond_the_end() {
    let body = b"5\r\nhello\r\n0\r\n\r\n";
    let mut reader = Chunks::new(100);
    for from in [3, 4, 5, 1000, usize::MAX] {
        assert!(reader.step(b"5\r\n", from) == ChunkStep::More, "{from}");
    }
    assert!(reader.step(body, 0) == ChunkStep::Data(3, 8));
    assert!(reader.step(body, usize::MAX) == ChunkStep::More);
    assert!(reader.step(body, 8) == ChunkStep::Done(body.len()));
    for from in [usize::MAX, 3, 4, 1000] {
        assert!(next_pair(b"a=1", from).is_none(), "{from}");
    }
    let mut out = Vec::new();
    write_size(0, &mut out);
    assert_eq!(out, b"0\r\n");
}

#[test]
fn sizes() {
    for size in [1, 9, 10, 15, 16, 255, 256, 4095, 65536, 0xabcdef, 0x7fff_ffff, u32::MAX] {
        let mut out = b"x".to_vec();
        write_size(size, &mut out);
        assert_eq!(String::from_utf8(out).unwrap(), format!("x{size:x}\r\n"));
    }
}

// ---- Names and blanks

#[test]
fn names_and_blanks() {
    for byte in 0..=255u8 {
        assert_eq!(lower(byte), byte.to_ascii_lowercase());
        for other in 0..=255u8 {
            assert_eq!(same_name(&[b'a', byte], &[b'A', other]), byte.eq_ignore_ascii_case(&other), "{byte} and {other}");
        }
    }
    assert!(!same_name(b"Host", b"Hos") && !same_name(b"", b"x") && same_name(b"", b""));
    for (text, start, end) in [("", 0, 0), (" ", 1, 1), ("\t \t", 3, 3), ("a", 0, 1), ("a ", 0, 1), (" a b \t", 1, 4), ("\t\ta\t\tb", 2, 6)] {
        let head = format!("GET / HTTP/1.1\r\nHost: a\r\nX:{text}\r\n\r\n");
        let RequestStart::Whole(it) = parse_request(head.as_bytes(), &LIMITS) else { panic!("{text:?}") };
        let colon = head.find("X:").unwrap() + 2;
        assert_eq!((it.fields[1].value.start, it.fields[1].value.end), (colon + start, colon + end), "{text:?}");
    }
}

// ---- Targets

#[test]
fn targets() {
    let decode = |text: &str| {
        let mut out = b"-".to_vec();
        if decode_percent(text.as_bytes(), &mut out) { Some(String::from_utf8_lossy(&out[1..]).into_owned()) } else { None }
    };
    assert_eq!(decode("/a%2Fb%20+").unwrap(), "/a/b +");
    for bad in ["%", "%4", "a%4", "%zz", "%4g", "%g4", "100%"] {
        assert_eq!(decode(bad), None);
    }
    let pairs = |target: &str| {
        let bytes = target.as_bytes();
        let (path, query) = split_target(bytes);
        let query = &bytes[query.start..query.end];
        let (mut found, mut at) = (vec![text(bytes, path)], 0);
        while let Some((name, value, next)) = next_pair(query, at) {
            found.push(format!("{}={}", text(query, name), text(query, value)));
            at = next;
        }
        found.join(" ")
    };
    assert_eq!(pairs("/a"), "/a");
    assert_eq!(pairs("/a?"), "/a");
    assert_eq!(pairs("/a?b"), "/a b=");
    assert_eq!(pairs("/a?&&b=c?d=e&=&f=&"), "/a b=c?d=e = f=");
    // The next pair's `=` isn't this one's.
    assert_eq!(pairs("/a?b&=c&d&e=f"), "/a b= =c d= e=f");
}

/// Against what Node read in them.
#[test]
fn queries() {
    let hex = |part: &[u8]| {
        let mut out = b"-".to_vec();
        decode_query(part, &mut out);
        String::from_utf8_lossy(&out[1..]).bytes().map(|it| format!("{it:02x}")).collect::<String>()
    };
    let lines: Vec<&str> = include_str!("queries.txt").lines().collect();
    for line in &lines {
        let (query, expected) = line.split_once('\t').unwrap();
        let query = query.as_bytes();
        let (mut found, mut at) = (Vec::new(), 0);
        while let Some((name, value, next)) = next_pair(query, at) {
            found.push(format!("{}={}", hex(&query[name.start..name.end]), hex(&query[value.start..value.end])));
            at = next;
        }
        assert_eq!(found.join(" "), expected, "{line}");
    }
    assert_eq!(lines.len(), 400);
}

/// 5000 pairs with no `=` before 2 MB of one more. Searching the whole rest for each takes seconds, and this takes milliseconds. It is this
/// thread's own time that counts, so a busy machine doesn't make it fail.
#[test]
fn queries_without_equals_signs() {
    let query = ["a&".repeat(5000), "b".repeat(2_000_000)].concat().into_bytes();
    let begin = thread_time();
    let (mut at, mut count) = (0, 0);
    while let Some((_, _, next)) = next_pair(&query, at) {
        (at, count) = (next, count + 1);
    }
    let took = thread_time() - begin;
    assert_eq!(count, 5001);
    assert!(took < std::time::Duration::from_secs(1), "{took:?}");
}

fn thread_time() -> std::time::Duration {
    let mut time = [0; 16];
    assert_eq!(linux_shim::clock_gettime(3, &mut time), 0); // CLOCK_THREAD_CPUTIME_ID
    let part = |from: usize| u64::from_le_bytes(time[from..from + 8].try_into().unwrap());
    std::time::Duration::new(part(0), part(8) as u32)
}

// ---- Frames

fn client_frame(first: u8, payload: &[u8], mask: [u8; 4]) -> Vec<u8> {
    let mut frame = vec![first];
    match payload.len() {
        size @ 0..126 => frame.push(0x80 | size as u8),
        size @ 126..0x1_0000 => {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(size as u16).to_be_bytes());
        }
        size => {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(size as u64).to_be_bytes());
        }
    }
    frame.extend_from_slice(&mask);
    frame.extend(payload.iter().zip(mask.iter().cycle()).map(|(a, b)| a ^ b));
    frame
}

#[test]
fn frames() {
    for size in [0, 1, 125, 126, 127, 65535, 65536, 70000] {
        let payload: Vec<u8> = (0..size).map(|it| it as u8).collect();
        let frame = client_frame(0x82, &payload, [1, 2, 3, 0xff]);
        let FrameStart::Whole(head) = parse_frame(&frame) else { panic!("{size}") };
        assert!(head.is_last && head.opcode == Opcode::Binary && head.length == size as u64);
        for end in 0..head.size {
            assert!(parse_frame(&frame[..end]) == FrameStart::More);
        }
        let mut got = frame[head.size..].to_vec();
        // In pieces
        let middle = got.len() / 3;
        unmask(&mut got[..middle], &head.mask, 0);
        unmask(&mut got[middle..], &head.mask, middle);
        assert_eq!(got, payload);

        let (start, used) = server_frame(Opcode::Binary, size);
        let mut plain = client_frame(0x82, &payload, [0; 4]);
        plain[1] &= 0x7f;
        // `plain` has four bytes of a mask behind its head.
        assert_eq!(start[..used], plain[..plain.len() - size - 4]);
    }
    for (bits, opcode) in [(0, Opcode::Continuation), (1, Opcode::Text), (2, Opcode::Binary), (8, Opcode::Close), (9, Opcode::Ping), (10, Opcode::Pong)] {
        let FrameStart::Whole(head) = parse_frame(&client_frame(0x80 | bits, b"x", [1, 2, 3, 4])) else { panic!("{bits}") };
        assert!(head.opcode == opcode, "{bits}");
        let (start, used) = server_frame(opcode, 5);
        assert_eq!(start[..used], [0x80 | bits, 5]);
    }
    let mask = [0; 4];
    let refused: Vec<Vec<u8>> = vec![
        vec![0x82, 0x05],                             // no mask
        client_frame(0xc2, b"x", mask),               // a reserved bit
        client_frame(0x83, b"x", mask),               // an opcode that isn't one
        client_frame(0x8b, b"x", mask),
        client_frame(0x09, b"x", mask),               // a ping in fragments
        client_frame(0x89, &[0; 126], mask),          // a ping that is too long
        [&[0x82, 0xfe, 0, 125][..], &mask].concat(),  // a length that isn't in its shortest form
        [&[0x82, 0xff, 0, 0, 0, 0, 0, 0, 0xff, 0xff][..], &mask].concat(),
        [&[0x82, 0xff, 0x80, 0, 0, 0, 0, 0, 0, 0][..], &mask].concat(),
    ];
    for frame in &refused {
        assert!(parse_frame(frame) == FrameStart::Refused, "{frame:x?}");
    }
    println!("{} refused frames", refused.len());
}
