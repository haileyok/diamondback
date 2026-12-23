//! Many clients at once that send good, broken, cut, pipelined, half-closed and reset traffic at random speeds, WebSocket frames,
//! and requests that go on to an evil upstream. Each client knows which answer each of its good requests has to get, byte for byte.
//!
//!     rt -Cpanic=abort --crate-name fuzz --extern http tools/net/attack/fuzz.rs -o $S/out/fuzz
//!     $S/out/fuzz SEED SECONDS CLIENTS [MEMORY]
//!
//! With `ONLY=CLIENT.ROUND` it repeats that conversation alone, SECONDS times.
//!
//! It ends with 1 if an answer was wrong, came to the wrong request or never came, if `/hello` took over 3 s, or if a source, a
//! callback or a descriptor was left at the end. The seed fixes what each client does, but not how the threads interleave.
//! MEMORY is `ServerOptions::memory`: with 0, a request is refused while anything at all is held, so a count that is never
//! given back shows at the end. The server is a process of its own, which any panic aborts.

#![allow(unused_assignments)]

mod attacked;
mod kit;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use http::*;
use kit::*;
pub use kit::handler;

// ---- Chance

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut it = self.0;
        it = (it ^ it >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        it = (it ^ it >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        it ^ it >> 31
    }

    fn below(&mut self, most: usize) -> usize {
        (self.next() % most.max(1) as u64) as usize
    }

    fn one_in(&mut self, many: usize) -> bool {
        self.below(many) == 0
    }

    /// Mostly small, and sometimes up to `most`.
    fn size(&mut self, most: usize) -> usize {
        let most = match self.below(4) {
            0 => most.min(3),
            1 => most.min(300),
            2 => most.min(20_000),
            _ => most,
        };
        self.below(most + 1)
    }

    fn pick<'a, T>(&mut self, from: &'a [T]) -> &'a T {
        &from[self.below(from.len())]
    }
}

// ---- What went wrong

/// After so long without anything it isn't the machine that is slow. The server's own limits are 20 s at most.
const PATIENCE: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Report {
    wrong: Mutex<Vec<String>>,
    kinds: Mutex<BTreeMap<String, u64>>,
    spoiled: Mutex<HashSet<String>>,
    issued: Mutex<HashSet<String>>,
    /// When the upstream had read a request's head, and when it had sent its answer. A machine that is busy with other things may
    /// let it wait for longer than our client does.
    upstream: Mutex<HashMap<String, (Instant, Option<Instant>)>>,
}

impl Report {
    fn wrong(&self, what: String) {
        let mut wrong = self.wrong.lock().unwrap();
        if wrong.len() < 40 {
            println!("WRONG: {}", what.chars().take(700).collect::<String>());
        }
        wrong.push(what);
    }

    /// More than the server allows a peer is the machine's doing, if something comes after all.
    fn late(&self, after: Duration) {
        if after > Duration::from_secs(8) {
            self.count(&format!("nothing for {} s, and then it went on", after.as_secs()));
        }
    }

    fn count(&self, kind: &str) {
        *self.kinds.lock().unwrap().entry(kind.to_string()).or_default() += 1;
    }
}

// ---- Requests, and what has to come back

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Then {
    Goes,
    MayClose,
    Closes,
}

struct Ask {
    bytes: Vec<u8>,
    kind: &'static str,
    id: String,
    to_head: bool,
    statuses: Vec<u16>,
    /// With the first of the statuses. `None` if it isn't known.
    body: Option<Vec<u8>>,
    /// The body may break off.
    may_cut: bool,
    /// To HTTP/1.0 a body that breaks off looks like one that ended.
    is_old: bool,
    then: Then,
}

fn chunked(rng: &mut Rng, body: &[u8], tiny: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < body.len() {
        let most = if tiny { 1 } else { body.len() - at };
        let size = 1 + rng.below(most);
        let zeros = if rng.one_in(5) { "00" } else { "" };
        let extension = *rng.pick(&["", "", "", ";a=b", ";", ";\"q\"; x"]);
        out.extend_from_slice(format!("{zeros}{size:x}{extension}\r\n").as_bytes());
        out.extend_from_slice(&body[at..at + size]);
        out.extend_from_slice(b"\r\n");
        at += size;
    }
    out.extend_from_slice(*rng.pick(&[&b"0\r\n\r\n"[..], b"000;x\r\n\r\n", b"0\r\nX-T: 1\r\nContent-Length: 9\r\n\r\n"]));
    out
}

fn ask(rng: &mut Rng, id: String, last: bool) -> Ask {
    let mut it = Ask { bytes: vec![], kind: "", id, to_head: false, statuses: vec![200], body: None, may_cut: false, is_old: false, then: Then::Goes };
    let id = it.id.clone();
    let (mut method, mut path, mut body) = ("GET", String::new(), None);
    match rng.below(22) {
        0 | 1 => {
            it.kind = "hello";
            path = format!("/hello?id={id}");
            it.body = Some(b"hello".to_vec());
        }
        2 | 3 => {
            it.kind = "echo";
            method = *rng.pick(&["POST", "PUT", "PATCH", "DELETE", "PURGE"]);
            path = format!("/echo?id={id}");
            let sent = pattern(&id, rng.size(200_000));
            body = Some(sent.clone());
            it.body = Some(sent);
        }
        4 => {
            it.kind = "too-large";
            (method, path) = ("POST", format!("/echo?id={id}&max=50"));
            body = Some(pattern(&id, 51 + rng.size(400_000)));
            it.statuses = vec![413];
            it.then = Then::MayClose;
        }
        5 => {
            it.kind = "refused";
            (method, path) = ("POST", format!("/refuse?id={id}"));
            let size = rng.size(400_000);
            body = Some(pattern(&id, size));
            it.statuses = vec![401];
            it.body = Some(b"no".to_vec());
            it.then = Then::MayClose;
        }
        6 => {
            it.kind = "later";
            path = format!("/later?id={id}&ms={}", rng.below(30));
            it.body = Some(b"later".to_vec());
        }
        7 => {
            it.kind = "grouped";
            path = format!("/grouped?id={id}");
            it.body = Some(b"grouped".to_vec());
        }
        8 => {
            it.kind = "bytes";
            let size = rng.size(600_000);
            path = format!("/bytes?id={id}&n={size}");
            it.body = Some(pattern(&id, size));
        }
        9 => {
            it.kind = "file";
            let (offset, size) = (rng.below(2_000_000), rng.size(900_000));
            path = format!("/file?id={id}&offset={offset}&n={size}");
            it.body = Some(FILE.with(|file| file[offset..offset + size].to_vec()));
        }
        10 | 11 => {
            it.kind = "stream";
            let size = rng.size(700_000);
            path = format!("/stream?id={id}&n={size}&piece={}&waits={}", 1 + size / 3_000 + rng.below(1 + size / 5), rng.below(5));
            if rng.one_in(3) {
                path += &format!("&length={size}");
            }
            it.body = Some(pattern(&id, size));
            if rng.one_in(5) && size > 0 {
                path += &format!("&fail={}", rng.below(size));
                it.may_cut = true;
                it.then = Then::Closes;
            }
        }
        12 | 13 => {
            it.kind = "upload";
            (method, path) = ("POST", format!("/upload?id={id}&ms={}", rng.below(8) / 7));
            let sent = pattern(&id, rng.size(1_000_000));
            it.body = Some(format!("{} {}", sent.len(), sum(&sent, 0)).into_bytes());
            body = Some(sent);
        }
        14 => {
            it.kind = "half-upload";
            (method, path) = ("POST", format!("/upload?id={id}&most={}", rng.below(100_000)));
            body = Some(pattern(&id, rng.size(1_000_000)));
            it.then = Then::MayClose;
        }
        15 => {
            it.kind = "dropped-upload";
            (method, path) = ("POST", format!("/drop?id={id}"));
            body = Some(pattern(&id, rng.size(600_000)));
            it.body = Some(b"dropped".to_vec());
            it.then = Then::MayClose;
        }
        16 => {
            it.kind = "no-reply";
            path = format!("/ignore?id={id}");
            it.statuses = vec![500];
        }
        _ => {
            it.kind = "through";
            let mode = *rng.pick(&MODES);
            let size = match mode {
                "tiny" => rng.size(3_000),
                "extra" => rng.size(5_000),
                _ => rng.size(500_000),
            };
            path = format!("/through?id={id}&to=/{id}/{mode}/{size}");
            if rng.one_in(3) {
                method = "POST";
                body = Some(pattern(&id, rng.size(500_000)));
            }
            it.body = Some(pattern(&id, size));
            match mode {
                "cut" | "cutchunks" | "reset" => {
                    it.may_cut = true;
                    it.then = Then::MayClose;
                    it.statuses.push(502);
                }
                "silent" | "none" | "garbage" | "101" | "bighead" => (it.statuses, it.body) = (vec![502], None),
                "204" | "304" => (it.statuses, it.body) = (vec![if mode == "204" { 204 } else { 304 }], Some(vec![])),
                "noread" | "early" | "earlyclose" => {
                    it.may_cut = true;
                    it.then = Then::MayClose;
                    it.statuses.push(502);
                }
                _ => {}
            }
            // An upload that the upstream has no use for ends the connection there.
            if body.is_some() {
                it.then = Then::MayClose;
                it.statuses.push(502);
                it.may_cut = true;
            }
            if rng.one_in(4) {
                path += "&gather=600000";
            }
        }
    }
    if method == "GET" && !path.contains("/early") && rng.one_in(8) {
        method = "HEAD";
        it.to_head = true;
        it.body = it.body.map(|_| vec![]);
        if it.may_cut && it.kind == "stream" {
            (it.may_cut, it.then) = (false, Then::Goes);
        }
    }

    let minor = if rng.one_in(8) { 0 } else { 1 };
    it.is_old = minor == 0;
    let mut head = format!("{method} {path} HTTP/1.{minor}\r\n");
    let mut fields = vec!["Host: a.example".to_string(), format!("X-Filler: {}", "f".repeat(rng.size(3_000)))];
    if (last && rng.one_in(3)) || minor == 0 {
        fields.push(rng.pick(&["Connection: close", "connection: x, CLOSE ,,"]).to_string());
        it.then = Then::Closes;
    }
    let mut tail = Vec::new();
    if let Some(body) = &body {
        if minor == 1 && rng.one_in(2) {
            fields.push(rng.pick(&["Transfer-Encoding: chunked", "transfer-encoding:Chunked  "]).to_string());
            let tiny = body.len() < 3_000 && rng.one_in(2);
            tail = chunked(rng, body, tiny);
            if it.kind == "refused" {
                it.then = Then::Closes;
            }
        } else {
            fields.push(format!("Content-Length: {}", body.len()));
            tail = body.clone();
        }
        // The client doesn't wait for the 100, as is allowed.
        if minor == 1 && rng.one_in(6) {
            fields.push("Expect: 100-continue".into());
        }
    }
    while !fields.is_empty() {
        head += &fields.remove(rng.below(fields.len()));
        head += "\r\n";
    }
    it.bytes = format!("{head}\r\n").into_bytes();
    it.bytes.extend_from_slice(&tail);
    it
}

thread_local! {
    static FILE: Vec<u8> = pattern("file", 3_000_000);
}

// ---- Answers

struct Answer {
    status: u16,
    id: Option<String>,
    body: Vec<u8>,
    is_whole: bool,
    closes: bool,
}

/// Reads one answer from `bytes`, strictly. `None` if there isn't enough yet and more may come.
fn read_answer(bytes: &[u8], to_head: bool, has_ended: bool) -> Result<Option<(Answer, usize)>, String> {
    let shown = |bytes: &[u8]| String::from_utf8_lossy(&bytes[..bytes.len().min(200)]).into_owned();
    let Some(end) = bytes.windows(4).take(70_000).position(|it| it == b"\r\n\r\n") else {
        return if has_ended || bytes.len() > 70_000 { Err(format!("no head in {:?}", shown(bytes))) } else { Ok(None) };
    };
    let head = std::str::from_utf8(&bytes[..end]).map_err(|_| format!("a head that isn't text: {:?}", shown(bytes)))?;
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap();
    let status: u16 = first.strip_prefix("HTTP/1.1 ").and_then(|it| it.get(..3)).and_then(|it| it.parse().ok())
        .ok_or_else(|| format!("a wrong first line: {first:?}"))?;
    let mut answer = Answer { status, id: None, body: vec![], is_whole: true, closes: false };
    let (mut length, mut is_chunked, mut dates) = (None, false, 0);
    for line in lines {
        let (name, value) = line.split_once(": ").ok_or_else(|| format!("a wrong line {line:?}"))?;
        if line.contains(['\r', '\n', '\0']) {
            return Err(format!("control characters in {line:?}"));
        }
        match name.to_ascii_lowercase().as_str() {
            "content-length" => {
                if length.replace(value.parse::<usize>().map_err(|_| format!("a wrong length {value:?}"))?).is_some() {
                    return Err("two lengths".into());
                }
            }
            "transfer-encoding" => is_chunked = true,
            "x-id" => if answer.id.replace(value.to_string()).is_some() {
                return Err("two ids".into());
            },
            "connection" => answer.closes = value.eq_ignore_ascii_case("close"),
            "date" => dates += 1,
            _ => {}
        }
    }
    let mut at = end + 4;
    if status < 200 {
        return if status == 100 { Ok(Some((answer, at))) } else { Err(format!("{first:?}")) };
    }
    if dates != 1 || (length.is_some() && is_chunked) {
        return Err(format!("dates: {dates}, a length and chunks: {}", length.is_some()));
    }
    if to_head || status == 204 || status == 304 {
        if status == 204 && (length.is_some() || is_chunked) {
            return Err("a 204 with a length".into());
        }
        return Ok(Some((answer, at)));
    }
    let cut = |mut answer: Answer, from: &[u8]| {
        answer.body.extend_from_slice(from);
        answer.is_whole = false;
        Ok(Some((answer, bytes.len())))
    };
    if is_chunked {
        loop {
            let Some(line) = bytes[at..].windows(2).take(12).position(|it| it == b"\r\n") else {
                return if has_ended { cut(answer, b"") } else if bytes.len() - at > 12 { Err("a wrong chunk".into()) } else { Ok(None) };
            };
            let size = std::str::from_utf8(&bytes[at..at + line]).ok().and_then(|it| usize::from_str_radix(it, 16).ok())
                .ok_or_else(|| format!("a wrong chunk size {:?}", shown(&bytes[at..])))?;
            at += line + 2;
            if bytes.len() < at + size + 2 {
                return if has_ended { cut(answer, &bytes[at..bytes.len().min(at + size)]) } else { Ok(None) };
            }
            answer.body.extend_from_slice(&bytes[at..at + size]);
            if &bytes[at + size..at + size + 2] != b"\r\n" {
                return Err("no CRLF after a chunk".into());
            }
            at += size + 2;
            if size == 0 {
                return Ok(Some((answer, at)));
            }
        }
    }
    match length {
        Some(length) if bytes.len() - at >= length => {
            answer.body.extend_from_slice(&bytes[at..at + length]);
            Ok(Some((answer, at + length)))
        }
        Some(_) => if has_ended { cut(answer, &bytes[at..]) } else { Ok(None) },
        // Up to the end, for HTTP/1.0
        None => if has_ended {
            answer.body.extend_from_slice(&bytes[at..]);
            Ok(Some((answer, bytes.len())))
        } else if answer.closes { Ok(None) } else { Err("no length, and no close".into()) },
    }
}

// ---- One client's connection

/// How fast the client writes and reads.
struct Pace {
    write: usize,
    write_pause: u64,
    read: usize,
    read_pause: u64,
}

fn pace(rng: &mut Rng, total: usize) -> Pace {
    let slow = rng.one_in(3);
    // No more than about a second in all, as the server has limits.
    let least = 1 + total / 400;
    Pace {
        write: if slow { least + rng.below(least * 4) } else { 1 << 20 },
        write_pause: if slow { rng.below(3_000) as u64 } else { 0 },
        read: if rng.one_in(4) { 2_000 + rng.below(60_000) } else { 1 << 18 },
        read_pause: if rng.one_in(4) { rng.below(4_000) as u64 } else { 0 },
    }
}

fn converse(rng: &mut Rng, address: SocketAddr, name: &str, report: &Report) {
    let count = 1 + rng.below(8);
    let mut asks: Vec<Ask> = (0..count).map(|index| ask(rng, format!("{name}-{index}"), index + 1 == count)).collect();
    let mut sent: Vec<u8> = asks.iter().flat_map(|it| it.bytes.clone()).collect();
    // What the client does to it all: nothing, a change somewhere, a cut, or a reset
    let trouble = match rng.below(10) {
        0 | 1 => {
            let last = asks.pop().unwrap();
            let method = last.bytes[..5].to_vec();
            let start = sent.len() - last.bytes.len();
            let mut bytes = last.bytes;
            for _ in 0..1 + rng.below(3) {
                spoil(rng, &mut bytes);
            }
            // The upstream may then get another body than the one that belongs to the id, or this body under the id of one of the requests before it.
            let is_in = |id: &str| bytes.windows(id.len()).any(|it| it == id.as_bytes());
            report.spoiled.lock().unwrap().extend(asks.iter().map(|it| it.id.clone()).filter(|it| is_in(it)).chain([last.id]));
            bytes.extend_from_slice(b"GET /hello?id=after HTTP/1.1\r\nHost: a\r\n\r\n");
            // Whether the answer has a body has to be known.
            if method == b"HEAD " || bytes.starts_with(b"HEAD ") {
                bytes.splice(..bytes.iter().position(|&it| it == b' ').unwrap_or(0), *b"GET");
            }
            sent.truncate(start);
            sent.extend_from_slice(&bytes);
            "spoiled"
        }
        2 => {
            let at = rng.below(sent.len());
            sent.truncate(at);
            // The requests that are still whole, and the one that isn't
            let mut end = 0;
            asks.retain(|it| {
                let start = end;
                end += it.bytes.len();
                start < at
            });
            "cut"
        }
        3 => "reset",
        4 => "left",
        5 => "half-closed",
        _ => "good",
    };
    if std::env::var("SHOW").is_ok() {
        for it in &asks {
            println!("{} {:?} {} bytes, {:?}, old {}, head {}", it.kind, it.then, it.bytes.len(), it.statuses, it.is_old, it.to_head);
        }
    }
    let stop_at = if trouble == "reset" || trouble == "left" { rng.below(sent.len()) } else { usize::MAX };
    let pace = pace(rng, sent.len());
    let mut stream = if rng.one_in(3) { connect_with_little(address, 5_000) } else { TcpStream::connect(address).unwrap() };
    stream.set_nodelay(true).unwrap();
    stream.set_nonblocking(true).unwrap();
    let start = Instant::now();
    let (mut at, mut got, mut has_ended, mut was_reset) = (0, Vec::new(), false, false);
    let mut buffer = vec![0; pace.read];
    // The answers that were read already
    let (mut read, mut index) = (0, 0);
    let mut may_end = trouble != "good" && trouble != "half-closed";
    // No reset is an excuse for what is missing. One says to HTTP/1.0 that an answer is cut, but only once the client has all that was before it. And a server that closes while there is
    // still something to read resets too, which it never may.
    let mut last_write = Instant::now() - Duration::from_secs(1);
    let mut last_read = last_write;
    let mut has_shut = false;
    let mut last_moved = Instant::now();
    let mut can_write = true;
    let who = |asks: &[Ask], index: usize| match asks.get(index) {
        Some(it) => format!("{} ({}, {}, number {index} of {}) {:?}", it.id, it.kind, trouble, asks.len(),
            String::from_utf8_lossy(&it.bytes[..it.bytes.len().min(250)])),
        None => format!("{name} ({trouble}) after its {} requests", asks.len()),
    };
    loop {
        let mut has_moved = false;
        if at < sent.len() && at < stop_at && can_write && last_write.elapsed().as_micros() as u64 >= pace.write_pause {
            let end = (at + pace.write).min(sent.len()).min(stop_at);
            match stream.write(&sent[at..end]) {
                Ok(size) => {
                    at += size;
                    has_moved = true;
                    last_write = Instant::now();
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                // Whoever comes first, this or the read, gets to know of a reset, and the other sees a plain end.
                Err(_) => (can_write, was_reset) = (false, true),
            }
        }
        if at >= stop_at {
            // It goes away in the middle.
            if trouble == "reset" {
                reset_on_close(&stream);
            }
            report.count(trouble);
            return;
        }
        if at == sent.len() && !has_shut && (trouble == "half-closed" || trouble == "cut") {
            has_shut = true;
            let _ = stream.shutdown(Shutdown::Write);
        }
        if !has_ended && last_read.elapsed().as_micros() as u64 >= pace.read_pause {
            match stream.read(&mut buffer) {
                Ok(0) => has_ended = true,
                Ok(size) => {
                    got.extend_from_slice(&buffer[..size]);
                    has_moved = true;
                    last_read = Instant::now();
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                Err(_) => (has_ended, was_reset) = (true, true),
            }
        }
        while (has_moved || has_ended) && read < got.len() {
            let to_head = asks.get(index).is_some_and(|it| it.to_head);
            let (answer, size) = match read_answer(&got[read..], to_head, has_ended) {
                Ok(Some(it)) => it,
                Ok(None) => break,
                Err(what) => {
                    let is_cut = has_ended && what.starts_with("no head") && may_end;
                    if !is_cut {
                        report.wrong(format!("{what}, for {}", who(&asks, index)));
                    }
                    return report.count("broken off");
                }
            };
            read += size;
            if answer.status == 100 {
                continue;
            }
            let Some(it) = asks.get(index) else {
                // The changed request may have got any answer, but not one that belongs to someone else.
                let whose = answer.id.as_ref().and_then(|it| it.split_once('-')).map(|it| it.0.to_string());
                if answer.id.as_deref() == Some("poison") || whose.is_some_and(|it| it != name && report.issued.lock().unwrap().contains(&it)) {
                    report.wrong(format!("an answer for {:?} came to {}", answer.id, who(&asks, index)));
                }
                index += 1;
                continue;
            };
            index += 1;
            let mut it_is_late = false;
            let is_core = answer.id.is_none() && matches!(answer.status, 503 | 408 | 413);
            let mut wrong = Vec::new();
            if answer.status == 502 && !it.statuses.contains(&502) && (it.to_head || answer.body == b"Timeout") {
                let now = Instant::now();
                let seen = report.upstream.lock().unwrap().get(&it.id).copied();
                let since = |it: Instant| format!("{} ms ago", now.duration_since(it).as_millis());
                match seen {
                    Some((_, Some(sent))) if now.duration_since(sent).as_millis() > 1_000 => wrong.push(format!("the upstream had answered {}", since(sent))),
                    Some((read, _)) => {
                        report.count(&format!("the upstream was late, by {} s", now.duration_since(read).as_secs()));
                        it_is_late = true;
                    }
                    None => wrong.push("the upstream never saw it".into()),
                }
            }
            // An upload that the client itself cut short, or that it changed
            let is_own_cut = trouble == "cut" && index == asks.len() && answer.status == 400 && it.kind.contains("upload");
            if !is_core && !is_own_cut && !it_is_late && !it.statuses.contains(&answer.status) {
                wrong.push(format!("status {} {:?} after {:?}", answer.status, String::from_utf8_lossy(&answer.body[..answer.body.len().min(40)]), start.elapsed()));
            }
            if !is_core && answer.id.as_deref() != Some(&it.id) && answer.status != 500 {
                wrong.push(format!("the answer is for {:?}", answer.id));
            }
            if answer.status == 408 {
                wrong.push(format!("408 after {:?}", start.elapsed()));
            }
            if let (Some(body), true) = (&it.body, answer.status == it.statuses[0]) {
                let is_right = if answer.is_whole && !(it.is_old && it.may_cut) { *body == answer.body } else { body.starts_with(&answer.body) };
                if !is_right {
                    wrong.push(format!("a wrong body of {} for {} bytes, whole: {}", answer.body.len(), body.len(), answer.is_whole));
                }
            }
            if !answer.is_whole && !it.may_cut && !may_end {
                wrong.push(format!("cut after {} bytes and {:?}, reset: {was_reset}", answer.body.len(), start.elapsed()));
            }
            if !wrong.is_empty() {
                report.wrong(format!("{} for {}", wrong.join(", "), who(&asks, index - 1)));
            }
            report.count(&format!("{} {}", it.kind, answer.status));
            may_end |= it.then != Then::Goes || answer.closes || !answer.is_whole;
        }
        if index >= asks.len() && !matches!(trouble, "spoiled" | "cut") {
            let must_close = asks.last().is_some_and(|it| it.then == Then::Closes) || trouble == "half-closed";
            if !must_close || has_ended {
                if read < got.len() {
                    report.wrong(format!("{} bytes too many: {}", got.len() - read, who(&asks, index)));
                }
                if rng.one_in(4) {
                    reset_on_close(&stream);
                }
                return report.count(trouble);
            }
        }
        if has_ended {
            if index < asks.len() && !may_end {
                report.wrong(format!("closed after {index} of {} answers, reset: {was_reset}, after {:?}, sent {at} of {}: {}", asks.len(),
                    start.elapsed(), sent.len(), who(&asks, index)));
            }
            return report.count(trouble);
        }
        if has_moved {
            report.late(last_moved.elapsed());
            last_moved = Instant::now();
        }
        if last_moved.elapsed() > PATIENCE {
            report.wrong(format!("nothing for {PATIENCE:?}, sent {at} of {}, got {} bytes: {}", sent.len(), got.len(), who(&asks, index)));
            return;
        }
        if !has_moved {
            thread::sleep(Duration::from_micros(300));
        }
    }
}

/// Changes something, by preference where it hurts.
fn spoil(rng: &mut Rng, bytes: &mut Vec<u8>) {
    let head = bytes.windows(4).position(|it| it == b"\r\n\r\n").map_or(bytes.len(), |it| it + 4);
    let at = if rng.one_in(4) { rng.below(bytes.len()) } else { rng.below(head) };
    let odd = b"\r\n\0 :,;\t\x7f\x80\xff%#?/0123456789aAxX\"\\+-";
    match rng.below(7) {
        0 => drop(bytes.remove(at)),
        1 => bytes.insert(at, *rng.pick(odd)),
        2 => bytes[at] = *rng.pick(odd),
        3 => bytes[at] ^= 1 << rng.below(8),
        4 => {
            let line = rng.pick(&["Content-Length: 5\r\n", "Transfer-Encoding: chunked\r\n", "Transfer-Encoding: identity\r\n", "Host: b\r\n", "Expect: x\r\n",
                "Connection: close, upgrade\r\n", "Upgrade: websocket\r\n", " folded\r\n", "Content-Length: 99999999999999\r\n", "Content-Length: 99999999999999999999\r\n", "X\r\n", "\r\n"]);
            let start = bytes[..head].windows(2).position(|it| it == b"\r\n").map_or(0, |it| it + 2);
            bytes.splice(start..start, line.bytes());
        }
        5 => {
            let end = (at + 1 + rng.below(40)).min(bytes.len());
            let copy = bytes[at..end].to_vec();
            bytes.splice(at..at, copy);
        }
        _ => {
            let end = (at + 1 + rng.below(40)).min(bytes.len());
            bytes.drain(at..end);
        }
    }
}

// ---- One WebSocket

fn socket(rng: &mut Rng, address: SocketAddr, name: &str, report: &Report) {
    let size = rng.size(900_000);
    let id = format!("{name}-ws");
    let body = pattern(&id, size);
    let path = format!("/events?id={id}&n={size}&piece={}&waits={}", 1 + size / 3_000 + rng.below(1 + size / 5), rng.below(4));
    let mut out = format!("GET {path} HTTP/1.1\r\nHost: a\r\n{UPGRADE}\r\n").into_bytes();
    let (mut pings, mut breaks, mut closes) = (Vec::new(), false, false);
    for _ in 0..rng.below(12) {
        match rng.below(8) {
            0 | 1 => {
                let payload = pattern(&id, rng.below(126));
                out.extend(frame(0x89, &payload));
                pings.push(payload);
            }
            2 => out.extend(frame(0x8a, b"x")),
            3 | 4 => {
                // A message in parts, with a ping between them
                let size = rng.size(100_000);
                out.extend(frame(0x01, &pattern("m", size)));
                out.extend(frame(0x89, b"mid"));
                pings.push(b"mid".to_vec());
                out.extend(frame(0x00, b""));
                out.extend(frame(0x80, b"end"));
            }
            5 => out.extend(frame(0x82, &pattern("m", rng.size(200_000)))),
            6 if rng.one_in(3) => {
                closes = true;
                out.extend(frame(0x88, &1000u16.to_be_bytes()));
                break;
            }
            7 if rng.one_in(3) => {
                breaks = true;
                out.extend(match rng.below(6) {
                    0 => frame(0x80, b"nothing to go on with"),
                    1 => frame(0x09, b"a ping in parts"),
                    2 => frame(0x89, &[b'x'; 126]),
                    3 => frame(0xc2, b"a bit that isn't ours"),
                    4 => vec![0x82, 0x03, 1, 2, 3],
                    _ => vec![0x82, 0xff, 0xff, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4],
                });
                break;
            }
            _ => {}
        }
    }
    let leaves_at = if rng.one_in(5) { rng.below(out.len()) } else { usize::MAX };
    if rng.one_in(6) {
        // The end of a frame never comes.
        out.extend_from_slice(&[0x82]);
    }
    let pace = pace(rng, out.len());
    let mut stream = TcpStream::connect(address).unwrap();
    stream.set_nodelay(true).unwrap();
    stream.set_nonblocking(true).unwrap();
    let mut last_moved = Instant::now();
    let (mut at, mut got, mut buffer) = (0, Vec::new(), vec![0; pace.read]);
    let mut can_write = true;
    let mut has_ended = false;
    while !has_ended {
        if at >= leaves_at {
            if rng.one_in(2) {
                reset_on_close(&stream);
            }
            return report.count("socket left");
        }
        let mut has_moved = false;
        if at < out.len() && can_write {
            match stream.write(&out[at..(at + pace.write).min(out.len()).min(leaves_at)]) {
                Ok(size) => (at, has_moved) = (at + size, true),
                Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                Err(_) => can_write = false,
            }
            thread::sleep(Duration::from_micros(pace.write_pause));
        }
        match stream.read(&mut buffer) {
            Ok(0) => has_ended = true,
            Ok(size) => {
                got.extend_from_slice(&buffer[..size]);
                has_moved = true;
                // Our half of the close, once the server's frame is there
                if got.ends_with(b"\x88\x08\x03\xf0enough") && can_write && !closes && !breaks && at == out.len() {
                    out.extend(frame(0x88, &1008u16.to_be_bytes()));
                    closes = true;
                }
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => {}
            Err(_) => has_ended = true,
        }
        if has_moved {
            report.late(last_moved.elapsed());
            last_moved = Instant::now();
        }
        if last_moved.elapsed() > PATIENCE {
            return report.wrong(format!("a WebSocket that never ends: {path}, sent {at} of {}, got {}", out.len(), got.len()));
        }
        if !has_moved {
            thread::sleep(Duration::from_micros(300));
        }
    }
    let Some(head) = got.windows(4).position(|it| it == b"\r\n\r\n") else {
        // `memory` is used up, or it was reset.
        return report.count("socket without a head");
    };
    if got.starts_with(b"HTTP/1.1 503 ") {
        return report.count("socket 503");
    }
    if !got.starts_with(b"HTTP/1.1 101 ") {
        return report.wrong(format!("{path}: {:?}", String::from_utf8_lossy(&got[..head])));
    }
    let (mut at, mut events, mut pongs, mut close) = (head + 4, Vec::new(), 0, None);
    while at + 2 <= got.len() && close.is_none() {
        let (first, short) = (got[at], got[at + 1] as usize);
        let extra = match short {
            0..126 => 0,
            126 => 2,
            127 => 8,
            _ => return report.wrong(format!("{path}: a masked frame at {at}")),
        };
        if got.len() < at + 2 + extra {
            break;
        }
        let length = if extra == 0 { short } else { got[at + 2..at + 2 + extra].iter().fold(0, |it, &byte| it << 8 | byte as usize) };
        let from = at + 2 + extra;
        if got.len() < from + length {
            break;
        }
        let payload = &got[from..from + length];
        match first {
            0x82 => events.extend_from_slice(payload),
            0x89 => {}
            0x8a => match pings.iter().skip(pongs).position(|it| it == payload) {
                Some(skipped) => pongs += skipped + 1,
                None => return report.wrong(format!("{path}: a pong for nothing, {payload:?}")),
            },
            0x88 => close = Some(payload.to_vec()),
            _ => return report.wrong(format!("{path}: a frame that starts with {first:x}")),
        }
        at = from + length;
    }
    if !body.starts_with(&events) {
        return report.wrong(format!("{path}: wrong events, {} bytes", events.len()));
    }
    let code = close.as_ref().map(|it| u16::from_be_bytes([it[0], it[1]]));
    match code {
        Some(1008) if events.len() != size => report.wrong(format!("{path}: closed after {} of {size}", events.len())),
        Some(1002) if !breaks => report.wrong(format!("{path}: 1002 for nothing")),
        Some(1000) if !closes => report.wrong(format!("{path}: 1000 for nothing")),
        Some(1000 | 1002 | 1008) | None => report.count(&format!("socket {code:?}")),
        Some(_) => report.wrong(format!("{path}: {code:?}")),
    }
}

// ---- The evil upstream

const MODES: [&str; 22] = ["len", "len", "chunks", "tiny", "end", "cut", "cutchunks", "reset", "interim", "extra", "early", "earlyclose", "silent", "none",
    "garbage", "noread", "slow", "204", "304", "bighead", "101", "chunks"];

/// Reads what our client sends as strictly as it should have been written.
struct Incoming2 {
    stream: TcpStream,
    bytes: Vec<u8>,
    at: usize,
}

impl Incoming2 {
    fn more(&mut self) -> Option<()> {
        let mut buffer = [0; 40_000];
        if self.at > 0 {
            self.bytes.drain(..self.at);
            self.at = 0;
        }
        match self.stream.read(&mut buffer) {
            Ok(0) | Err(_) => None,
            Ok(size) => {
                self.bytes.extend_from_slice(&buffer[..size]);
                Some(())
            }
        }
    }

    fn line(&mut self) -> Option<Result<String, String>> {
        loop {
            if let Some(end) = self.bytes[self.at..].iter().position(|&it| it == b'\n') {
                let line = String::from_utf8_lossy(&self.bytes[self.at..self.at + end]).into_owned();
                self.at += end + 1;
                return Some(line.strip_suffix('\r').filter(|it| !it.contains('\r')).map(str::to_string).ok_or(line));
            }
            self.more()?;
        }
    }

    fn exactly(&mut self, size: usize) -> Option<Vec<u8>> {
        while self.bytes.len() - self.at < size {
            self.more()?;
        }
        self.at += size;
        Some(self.bytes[self.at - size..self.at].to_vec())
    }
}

/// Notes the time when the upstream is done with a request.
struct Sent<'a>(&'a Report, String);

impl Drop for Sent<'_> {
    fn drop(&mut self) {
        if let Some(it) = self.0.upstream.lock().unwrap().get_mut(&self.1) {
            it.1 = Some(Instant::now());
        }
    }
}

/// Serves one connection of our client. `None` when it is over.
fn misbehave(it: &mut Incoming2, rng: &mut Rng, report: &Report, stopped: &AtomicBool) -> Option<()> {
    let bad = |what: String| {
        report.wrong(format!("our client sent {what}"));
        None
    };
    let first = match it.line()? {
        Ok(line) => line,
        Err(line) => return bad(format!("{line:?}")),
    };
    let parts: Vec<&str> = first.split(' ').collect();
    let (Some(&method), Some(target)) = (parts.first(), parts.get(1).and_then(|it| it.strip_prefix("https://up.example/"))) else {
        return bad(format!("{first:?}"));
    };
    if parts.len() != 3 || parts[2] != "HTTP/1.1" {
        return bad(format!("{first:?}"));
    }
    let (mut length, mut is_chunked, mut hosts) = (None, false, 0);
    loop {
        let line = match it.line()? {
            Ok(line) => line,
            Err(line) => return bad(format!("{line:?}")),
        };
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(": ") else { return bad(format!("{line:?}")) };
        match name.to_ascii_lowercase().as_str() {
            "content-length" => length = Some(value.parse::<usize>().unwrap()),
            "transfer-encoding" => is_chunked = true,
            "host" => hosts += 1,
            "connection" | "upgrade" | "keep-alive" | "te" => return bad(format!("{line:?}")),
            _ => {}
        }
    }
    if hosts != 1 || (length.is_some() && is_chunked) {
        return bad(format!("{hosts} hosts, a length and chunks: {}", length.is_some()));
    }
    let mut target = target.split('/');
    let (id, mode) = (target.next().unwrap().to_string(), target.next().unwrap_or("len").to_string());
    let size: usize = target.next().and_then(|it| it.parse().ok()).unwrap_or(0);
    let _sent = Sent(report, id.clone());
    report.upstream.lock().unwrap().insert(id.clone(), (Instant::now(), None));
    let body = pattern(&id, size);
    let sends_body = method != "HEAD";
    let shown = if sends_body { &body[..] } else { b"" };
    let head = |fields: &str| format!("HTTP/1.1 200 OK\r\nX-Id: {id}\r\n{fields}\r\n").into_bytes();
    let whole = |fields: &str| {
        let mut out = head(&format!("{fields}Content-Length: {size}\r\n"));
        out.extend_from_slice(shown);
        out
    };
    let has_body = length.is_some() || is_chunked;
    if mode.starts_with("early") {
        it.stream.write_all(&whole("")).ok()?;
        if mode == "earlyclose" {
            return None;
        }
    }
    if mode == "noread" && has_body {
        // It will never read another request, and says so.
        if rng.one_in(2) {
            it.stream.write_all(&whole("Connection: close\r\n")).ok()?;
        }
        while !stopped.load(SeqCst) && it.stream.peek(&mut [0]).is_ok_and(|it| it > 0) && rng.below(400) > 0 {
            thread::sleep(Duration::from_millis(10));
        }
        return None;
    }
    let mut sent = Vec::new();
    if let Some(length) = length {
        sent = it.exactly(length)?;
    } else if is_chunked {
        loop {
            let line = match it.line()? {
                Ok(line) => line,
                Err(line) => return bad(format!("a chunk's size {line:?}")),
            };
            let Ok(size) = usize::from_str_radix(&line, 16) else { return bad(format!("a chunk's size {line:?}")) };
            sent.extend(it.exactly(size)?);
            if it.exactly(2)? != b"\r\n" {
                return bad("no CRLF after a chunk".into());
            }
            if size == 0 {
                break;
            }
        }
    }
    if has_body && sent != pattern(&id, sent.len()) && !report.spoiled.lock().unwrap().contains(&id)
        && id.split_once('-').is_some_and(|it| it.1.len() == 1 && report.issued.lock().unwrap().contains(it.0)) {
        return bad(format!("another body for {id}, {} bytes", sent.len()));
    }
    let out = &mut it.stream;
    let in_chunks = |rng: &mut Rng, tiny: bool| {
        let mut bytes = head("Transfer-Encoding: chunked\r\n");
        if sends_body {
            bytes.extend(chunked(rng, &body, tiny));
        }
        bytes
    };
    match mode.as_str() {
        "early" => {}
        "chunks" | "tiny" => out.write_all(&in_chunks(rng, mode == "tiny")).ok()?,
        "end" => {
            out.write_all(&head("")).ok()?;
            out.write_all(shown).ok()?;
            return None;
        }
        "cut" | "reset" => {
            let mut bytes = whole("");
            if size > 0 && sends_body {
                bytes.truncate(bytes.len() - 1 - rng.below(size));
            }
            out.write_all(&bytes).ok()?;
            if mode == "reset" {
                reset_on_close(out);
            }
            return None;
        }
        "cutchunks" => {
            let mut bytes = in_chunks(rng, false);
            let least = head("Transfer-Encoding: chunked\r\n").len();
            bytes.truncate(least + rng.below(bytes.len() - least + 1).min(bytes.len() - least).saturating_sub(1));
            out.write_all(&bytes).ok()?;
            return None;
        }
        "interim" => {
            out.write_all(b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 103 Early Hints\r\nLink: x\r\nContent-Length: 9\r\n\r\n").ok()?;
            thread::sleep(Duration::from_micros(rng.below(2_000) as u64));
            out.write_all(&whole("")).ok()?;
        }
        "extra" => {
            let mut bytes = whole("");
            bytes.extend_from_slice(b"HTTP/1.1 200 OK\r\nX-Id: poison\r\nContent-Length: 6\r\n\r\npoison");
            out.write_all(&bytes).ok()?;
        }
        "silent" => {
            while !stopped.load(SeqCst) && out.read(&mut [0; 100]).is_ok_and(|it| it > 0) {}
            return None;
        }
        "none" => return None,
        "garbage" => {
            let mut bytes = pattern(&id, 1 + rng.below(3_000));
            if rng.one_in(2) {
                bytes = whole("");
                let end = bytes.len().min(16);
                bytes[rng.below(end.min(8))] ^= 0x15;
            }
            out.write_all(&bytes).ok()?;
            out.write_all(b"\r\n\r\n").ok()?;
            return None;
        }
        "slow" => {
            let bytes = whole("");
            let piece = 1 + bytes.len() / (1 + rng.below(60));
            for piece in bytes.chunks(piece) {
                out.write_all(piece).ok()?;
                thread::sleep(Duration::from_micros(rng.below(6_000) as u64));
            }
        }
        "204" | "304" => out.write_all(format!("HTTP/1.1 {mode} X\r\nX-Id: {id}\r\nContent-Length: 0\r\n\r\n").as_bytes()).ok()?,
        "bighead" => {
            out.write_all(&whole(&format!("X-Big: {}\r\n", "b".repeat(70_000)))).ok()?;
            return None;
        }
        "101" => out.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: x\r\nConnection: upgrade\r\n\r\n").ok()?,
        _ => out.write_all(&whole("")).ok()?,
    }
    Some(())
}

fn evil(seed: u64, report: Arc<Report>, stopped: Arc<AtomicBool>, answered: Arc<AtomicU64>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    thread::spawn(move || for (index, stream) in listener.incoming().enumerate() {
        let Ok(stream) = stream else { continue };
        let (report, stopped, answered) = (report.clone(), stopped.clone(), answered.clone());
        thread::spawn(move || {
            stream.set_nodelay(true).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            stream.set_write_timeout(Some(Duration::from_secs(20))).unwrap();
            let mut rng = Rng(seed ^ (index as u64) << 20);
            let mut it = Incoming2 { stream, bytes: vec![], at: 0 };
            while misbehave(&mut it, &mut rng, &report, &stopped).is_some() {
                answered.fetch_add(1, SeqCst);
            }
        });
    });
    address
}

// ---- All of it

struct Child {
    process: std::process::Child,
    address: SocketAddr,
}

impl Child {
    fn read(&self, what: &str) -> String {
        std::fs::read_to_string(format!("/proc/{}/{what}", self.process.id())).unwrap_or_default()
    }

    fn resident(&self) -> usize {
        self.read("statm").split(' ').nth(1).map_or(0, |it| it.parse::<usize>().unwrap() * 4 / 1024)
    }

    fn descriptors(&self) -> usize {
        std::fs::read_dir(format!("/proc/{}/fd", self.process.id())).map_or(0, |it| it.count())
    }

    /// In hundredths of a second
    fn cpu(&self) -> u64 {
        let text = self.read("stat");
        text.rsplit(") ").next().unwrap().split(' ').skip(11).take(2).filter_map(|it| it.parse::<u64>().ok()).sum()
    }

    fn get(&self, path: &str, quiet: u64) -> (String, String, Duration) {
        let begin = Instant::now();
        let Ok(mut stream) = TcpStream::connect(self.address) else { return ("none".into(), String::new(), begin.elapsed()) };
        let _ = stream.write_all(format!("GET {path} HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n").as_bytes());
        let (answer, _) = read_for(&mut stream, Duration::from_secs(quiet));
        let body = answer.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
        (answer.get(9..12).unwrap_or("none").to_string(), body, begin.elapsed())
    }

    fn stats(&self) -> Vec<i64> {
        let mut stats: Vec<i64> = self.get("/stats", 5).1.split(' ').filter_map(|it| it.parse().ok()).collect();
        stats.resize(8, -1);
        stats
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args[0] == "serve" {
        return attacked::serve_alone(args[1].parse().unwrap(), args[2].parse().unwrap());
    }
    kit::alone::go_alone();
    let args: Vec<u64> = args.iter().map(|it| it.parse().unwrap()).collect();
    let (seed, seconds, clients) = (args[0], args[1], args[2]);
    let memory = args.get(3).map_or(512 << 20, |it| *it as usize);
    let report = Arc::new(Report::default());
    let stopped = Arc::new(AtomicBool::new(false));
    let answered = Arc::new(AtomicU64::new(0));
    let proxy = evil(seed, report.clone(), stopped.clone(), answered.clone());
    let mut process = std::process::Command::new(std::env::var_os("SERVER").map_or_else(|| std::env::current_exe().unwrap(), Into::into))
        .args(["serve", &proxy.port().to_string(), &memory.to_string()])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(process.stdout.take().unwrap()), &mut line).unwrap();
    let server = Child { process, address: line.trim().parse().unwrap() };
    let address = server.address;
    assert_eq!(server.get("/hello", 5).0, "200");
    thread::sleep(Duration::from_millis(100));
    let (descriptors_before, resident_before) = (server.descriptors(), server.resident());

    let start = Instant::now();
    let ends = start + Duration::from_secs(seconds);
    let conversations = Arc::new(AtomicU64::new(0));
    // One conversation alone, again and again
    if let Ok(only) = std::env::var("ONLY") {
        let (client, round) = only.split_once('.').unwrap();
        let (client, round): (u64, u64) = (client.parse().unwrap(), round.parse().unwrap());
        for time in 0..seconds {
            let mut rng = Rng(seed << 40 ^ client << 24 ^ round);
            let name = format!("{client}.{round}.{time:08x}");
            if rng.one_in(6) { socket(&mut rng, address, &name, &report) } else { converse(&mut rng, address, &name, &report) }
        }
        let wrong = report.wrong.lock().unwrap().len();
        println!("{wrong} of {seconds} wrong");
        std::process::exit((wrong > 0) as i32);
    }
    let threads: Vec<_> = (0..clients).map(|client| {
        let (report, conversations) = (report.clone(), conversations.clone());
        thread::spawn(move || {
            let mut round = 0;
            while Instant::now() < ends {
                let mut rng = Rng(seed << 40 ^ client << 24 ^ round);
                let name = format!("{client}.{round}.{:08x}", Rng(seed ^ client << 32 ^ round).next() as u32);
                report.issued.lock().unwrap().insert(name.clone());
                if rng.one_in(6) {
                    socket(&mut rng, address, &name, &report);
                } else {
                    converse(&mut rng, address, &name, &report);
                }
                conversations.fetch_add(1, SeqCst);
                round += 1;
            }
        })
    }).collect();
    let (mut slowest, mut hellos, mut most_resident, mut most_descriptors) = (Duration::ZERO, 0, 0, 0);
    while Instant::now() < ends {
        let (status, _, time) = server.get("/hello", 20);
        if status != "200" && !(memory < 1 << 24 && status == "503") {
            report.wrong(format!("/hello: {status}"));
            if status == "none" {
                break;
            }
        }
        slowest = slowest.max(time);
        hellos += 1;
        most_resident = most_resident.max(server.resident());
        most_descriptors = most_descriptors.max(server.descriptors());
        thread::sleep(Duration::from_millis(50));
    }
    for thread in threads {
        thread.join().unwrap();
    }
    stopped.store(true, SeqCst);
    let took = start.elapsed();

    // Everything has to be given back. The pool keeps connections for 2 s, and the last stages last up to 6.
    let mut left = Vec::new();
    if !eventually("no source is left", 15, || server.stats()[0] == 0) {
        left.push(format!("{} sources", server.stats()[0]));
    }
    if !eventually("no callback is left", 15, || server.stats()[3] == 0) {
        left.push(format!("{} callbacks", server.stats()[3]));
    }
    if !eventually("no descriptor is left", 25, || server.descriptors() <= descriptors_before) {
        left.push(format!("{} descriptors", server.descriptors() as i64 - descriptors_before as i64));
    }
    let status = server.get("/hello", 5).0;
    if status != "200" {
        left.push(format!("held memory (/hello gives {status})"));
    }
    let before = server.cpu();
    thread::sleep(Duration::from_secs(3));
    let idle = server.cpu() - before;
    if idle > 15 {
        left.push(format!("a loop that spins ({idle} hundredths of a second in 3 s)"));
    }
    let stats = server.stats();
    if stats[5] != 0 {
        left.push(format!("{} callbacks dropped and never called", stats[5]));
    }
    for (kind, count) in report.kinds.lock().unwrap().iter() {
        print!("{kind}: {count}; ");
    }
    println!();
    println!(
        "seed {seed}: {} conversations of {clients} clients in {:.0} s, {} requests handled, {} sources, {} fetches, {} answers of the upstream, {} reads that gave up",
        conversations.load(SeqCst), took.as_secs_f32(), stats[6], stats[1], stats[4], answered.load(SeqCst), stats[7]
    );
    println!("{hellos} times /hello, the slowest {slowest:?}; calls of `next` before the wake: {}", stats[2]);
    println!("resident: {resident_before} MiB before, {most_resident} at most, {} after; descriptors: {descriptors_before} before, {most_descriptors} at most, {} after; {idle} hundredths of a second of CPU in 3 idle s",
        server.resident(), server.descriptors());
    println!("left at the end: {}", if left.is_empty() { "nothing".into() } else { left.join(", ") });
    let wrong = report.wrong.lock().unwrap().len();
    println!("{wrong} wrong");
    if slowest > Duration::from_secs(3) {
        left.push("slow".into());
    }
    let mut process = server.process;
    drop(process.stdin.take());
    let status = process.wait().unwrap();
    if !status.success() {
        println!("WRONG: the server ended with {status}");
        left.push("its status".into());
    }
    // A client does more than one in a second, also on a busy machine.
    if conversations.load(SeqCst) < clients * seconds / 8 {
        println!("WRONG: that's less than {clients} clients do in {seconds} s, so something kept them from it");
        left.push("conversations".into());
    }
    std::process::exit((wrong > 0 || !left.is_empty()) as i32);
}
