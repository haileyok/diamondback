use super::*;
use crate::chunks::contract::{has_read, will_have_no_body};
use crate::spec;

const KINDS: [Framing; 9] = [
    Framing::Empty, Framing::Length(0), Framing::Length(1), Framing::Length(3), Framing::Length(7), Framing::Length(1 << 32), Framing::Length(u64::MAX),
    Framing::Chunked, Framing::Close,
];

fn name(kind: Framing) -> String {
    match kind {
        Framing::Empty => "framing = Empty".into(),
        Framing::Length(length) => format!("framing = Length({length})"),
        Framing::Chunked => "framing = Chunked".into(),
        Framing::Close => "framing = Close".into(),
    }
}

fn length(kind: Framing) -> Option<u64> {
    match kind {
        Framing::Empty => Some(0),
        Framing::Length(length) => Some(length),
        _ => None,
    }
}

/// `HasTaken` in specs/Bodies.antt
fn has_taken(kind: Framing, seen: &[u8], payload: &[u8], it: &BodyReader) -> bool {
    match (it, length(kind)) {
        (BodyReader::Length(left), Some(count)) => seen.len() as u64 + left == count && payload == seen,
        (BodyReader::Chunked(it), None) => kind == Framing::Chunked && has_read(8192, seen, payload, it),
        (BodyReader::Close, None) => kind == Framing::Close && payload == seen,
        _ => false,
    }
}

/// `IsBodyTo`
fn is_body(kind: Framing, bytes: &[u8], payload: &[u8]) -> bool {
    match length(kind) {
        Some(count) => bytes.len() as u64 == count && payload == bytes,
        None => kind == Framing::Chunked && spec::body(8192, bytes) == Some((payload.to_vec(), bytes.len())),
    }
}

/// `HasNoneYet`
fn has_none_yet(kind: Framing, bytes: &[u8]) -> bool {
    match length(kind) {
        Some(count) => (bytes.len() as u64) < count,
        None => kind == Framing::Close || spec::body(8192, bytes).is_none(),
    }
}

/// `Promises`, at every call on this stream, cut into pieces that are so long.
fn calls(kind: Framing, stream: &[u8], piece: usize, check: impl Fn(Framing, &[u8], &[u8], &BodyReader)) {
    let (mut it, mut seen, mut payload) = (BodyReader::new(kind), Vec::new(), Vec::new());
    for bytes in stream.chunks(piece) {
        // The contract says nothing of a place beyond the end, but that `part` comes back.
        it.part(bytes, &mut (bytes.len() + 1));
        let mut at = 0;
        loop {
            check(kind, &seen, &payload, &it);
            let from = at;
            let part = it.part(bytes, &mut at);
            let case = format!("{}, seen = {:?}, bytes = {:?}, at.old = {from}, at.new = {at}", name(kind), String::from_utf8_lossy(&seen), String::from_utf8_lossy(bytes));
            assert!(from <= at && at <= bytes.len(), "place: {case}");
            let before = seen.clone();
            seen.extend(&bytes[from..at]);
            match part {
                Part::More => {
                    assert!(at == bytes.len() && has_taken(kind, &seen, &payload, &it) && has_none_yet(kind, &seen), "more: {case}");
                    break;
                }
                Part::Data(found) => {
                    payload.extend(found);
                    assert!(!found.is_empty() && has_taken(kind, &seen, &payload, &it), "data: {case}, found = {:?}", String::from_utf8_lossy(found));
                }
                Part::Done => return assert!(is_body(kind, &seen, &payload), "done: {case}"),
                Part::Refused => return assert!(kind == Framing::Chunked && will_have_no_body(8192, &[&before, &bytes[from..]].concat()), "refused: {case}"),
            }
        }
    }
}

const STREAMS: [&str; 9] = [
    "0\r\n\r\nGET /", "3\r\nabc\r\n0\r\n\r\nGET /", "1;x\r\na\r\n2\r\nbc\r\n0\r\n\r\n", "00c\r\nabcdefghijkl\r\n000;y=z\r\na: b\r\nc:\r\n\r\n0\r\n", "3\r\nabc\r\n3\r\nde", "3\r\nabcx\n0\r\n\r\n",
    "abcdefg", "GET / HTTP/1.1\r\n", "abc",
];

fn all_calls(check: impl Fn(Framing, &[u8], &[u8], &BodyReader) + Copy) {
    for kind in KINDS {
        for stream in STREAMS {
            for piece in 1..=stream.len() {
                calls(kind, stream.as_bytes(), piece, check);
            }
        }
    }
}

#[test]
fn new() {
    for kind in KINDS {
        assert!(has_taken(kind, b"", b"", &BodyReader::new(kind)), "{}", name(kind));
    }
}

#[test]
fn part() {
    all_calls(|_, _, _, _| {});
}

#[test]
fn may_end() {
    all_calls(|kind, seen, payload, it| {
        let is_whole = if kind == Framing::Close { payload == seen } else { is_body(kind, seen, payload) };
        assert!(it.may_end() == is_whole, "{}, seen = {:?}, result = {}", name(kind), String::from_utf8_lossy(seen), it.may_end());
    });
}

#[test]
fn left() {
    all_calls(|kind, seen, _, it| {
        let left = length(kind).map(|count| count - seen.len() as u64);
        assert!(it.left() == left, "{}, seen = {:?}, result = {:?}", name(kind), String::from_utf8_lossy(seen), it.left());
    });
}
