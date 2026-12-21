use super::*;
use crate::spec;

const START: State = State::Size(0, 0);

/// `after` in specs/Machine.antt
fn after_by_spec(state: State, byte: u8) -> State {
    let only = |is: bool, next: State| if is { next } else { State::Refused };
    match state {
        State::Size(value, digits) => match spec::hex_digit(byte) {
            Some(digit) => only(digits < 8, State::Size(value.wrapping_mul(16) + digit as u64, digits.wrapping_add(1))),
            None if digits == 0 => State::Refused,
            None if byte == b'\r' => State::SizeEnd(value),
            None => only(byte == b';', State::Extension(value)),
        },
        State::Extension(value) if byte == b'\r' => State::SizeEnd(value),
        State::Extension(value) => only(spec::is_value(byte), State::Extension(value)),
        State::SizeEnd(0) => only(byte == b'\n', State::Trailer),
        State::SizeEnd(value) => only(byte == b'\n', State::Data(value)),
        State::DataCr => only(byte == b'\r', State::DataLf),
        State::DataLf => only(byte == b'\n', START),
        State::Trailer if byte == b'\r' => State::LastLf,
        State::Trailer => only(spec::is_token(byte), State::TrailerName),
        State::TrailerName if byte == b':' => State::TrailerValue,
        State::TrailerName => only(spec::is_token(byte), State::TrailerName),
        State::TrailerValue if byte == b'\r' => State::TrailerLf,
        State::TrailerValue => only(spec::is_value(byte), State::TrailerValue),
        State::TrailerLf => only(byte == b'\n', State::Trailer),
        State::LastLf => only(byte == b'\n', State::Done),
        State::Data(_) | State::Done | State::Refused => State::Refused,
    }
}

/// `read` there, for bytes that no body's end stands before: the state, what is left of the limit, and the data
fn read(limit: u32, bytes: &[u8]) -> (State, u32, Vec<u8>) {
    let (mut state, mut spare, mut payload) = (START, limit, Vec::new());
    for byte in bytes {
        if let State::Data(left) = state {
            payload.push(*byte);
            state = State::Data(left - 1);
            if left == 1 {
                (state, spare) = (State::DataCr, limit);
            }
        } else if spare == 0 {
            return (State::Refused, 0, payload);
        } else {
            state = after_by_spec(state, *byte);
            if state != State::Done && state != State::Refused {
                spare -= 1;
            }
        }
    }
    (state, spare, payload)
}

/// `HasRead`
pub(crate) fn has_read(limit: u32, seen: &[u8], payload: &[u8], it: &Chunks) -> bool {
    it.limit == limit && it.state != State::Done && read(it.limit, seen) == (it.state, it.spare, payload.to_vec())
}

/// `WillHaveNoBody`, for some of what can come: enough to end any line and any data that is still short, and then the body.
pub(crate) fn will_have_no_body(limit: u32, bytes: &[u8]) -> bool {
    let data = [b'a'; 40];
    let ends = ["", "\n", "\r\n", "0\r\n", "a:\r\n", ":\r\n"].map(|it| [it, "\r\n"].concat());
    let ends = ends.iter().flat_map(|it| [it.clone(), [it, "0\r\n\r\n"].concat(), "\n".into(), "\n\r\n".into(), "\n0\r\n\r\n".into()]).collect::<Vec<_>>();
    spec::body(limit as usize, bytes).is_none()
        && (0..40).all(|count| ends.iter().all(|end| spec::body(limit as usize, &[bytes, &data[..count], end.as_bytes()].concat()).is_none()))
}

#[test]
fn new() {
    for limit in [0, 1, 7, u32::MAX] {
        let it = Chunks::new(limit);
        assert!(it.state == START && it.limit == limit && it.spare == limit, "limit = {limit}");
    }
}

#[test]
fn after() {
    let sizes = [(0, 0), (0, 1), (10, 1), (0xfff_ffff, 7), (0, 8), (0xffff_ffff, 8)].map(|(value, digits)| State::Size(value, digits));
    let others = [0, 1, 0xffff_ffff].iter().flat_map(|it| [State::Extension(*it), State::SizeEnd(*it), State::Data(*it + 1)]);
    let ends = [State::DataCr, State::DataLf, State::Trailer, State::TrailerName, State::TrailerValue, State::TrailerLf, State::LastLf, State::Done, State::Refused];
    for (number, state) in sizes.into_iter().chain(others).chain(ends).enumerate() {
        for byte in 0..=255 {
            assert!(super::after(state, byte) == after_by_spec(state, byte), "state = the one with number {number}, byte = {byte}");
        }
    }
}

/// Every call on this stream, cut into pieces that are so long.
fn calls(limit: u32, stream: &[u8], piece: usize) {
    let (mut it, mut seen, mut payload) = (Chunks::new(limit), Vec::new(), Vec::new());
    for bytes in stream.chunks(piece) {
        // From beyond the end, which reads nothing
        let beyond = it.step(bytes, bytes.len() + 1);
        let is = beyond == ChunkStep::More && has_read(limit, &seen, &payload, &it) && spec::body(limit as usize, &seen).is_none();
        assert!(is, "beyond: limit = {limit}, seen = {:?}, bytes = {:?}", String::from_utf8_lossy(&seen), String::from_utf8_lossy(bytes));
        let mut from = 0;
        loop {
            let case = format!("limit = {limit}, seen = {:?}, bytes = {:?}, from = {from}", String::from_utf8_lossy(&seen), String::from_utf8_lossy(bytes));
            let step = it.step(bytes, from);
            assert!(it.limit == limit, "keeps: {case}");
            match step {
                ChunkStep::More => {
                    seen.extend(&bytes[from..]);
                    assert!(has_read(limit, &seen, &payload, &it) && spec::body(limit as usize, &seen).is_none(), "more: {case}");
                    break;
                }
                ChunkStep::Data(start, end) => {
                    assert!(from <= start && start < end && end <= bytes.len(), "data: {case}, start = {start}, end = {end}");
                    seen.extend(&bytes[from..end]);
                    payload.extend(&bytes[start..end]);
                    assert!(has_read(limit, &seen, &payload, &it), "data: {case}, start = {start}, end = {end}");
                    from = end;
                }
                ChunkStep::Done(end) => {
                    assert!(from < end && end <= bytes.len() && it.state == State::Done, "done: {case}, end = {end}");
                    seen.extend(&bytes[from..end]);
                    assert!(spec::body(limit as usize, &seen) == Some((payload, seen.len())), "done: {case}, end = {end}");
                    let next = it.step(b"0\r\n\r\n", 0);
                    assert!(next == ChunkStep::Refused && it.state == State::Refused, "over: {case}");
                    return;
                }
                ChunkStep::Refused => {
                    seen.extend(&bytes[from..]);
                    assert!(it.state == State::Refused && will_have_no_body(limit, &seen), "refused: {case}");
                    let next = it.step(b"0\r\n\r\n", 0);
                    assert!(next == ChunkStep::Refused && it.state == State::Refused, "over: {case}");
                    return;
                }
            }
        }
    }
}

#[test]
fn step() {
    let bodies = [
        "0\r\n\r\nGET /", "3\r\nabc\r\n0\r\n\r\nGET /", "1;x\r\na\r\n2\r\nbc\r\n0\r\n\r\n", "00c\r\nabcdefghijkl\r\n000;y=z\r\na: b\r\nc:\r\n\r\n0\r\n", "3\r\nabc\r\n3\r\nde",
        "3\r\nabcd\r\n0\r\n\r\n", "3\r\nab\r\n0\r\n\r\n", "3\nabc\r\n0\r\n\r\n", "3\r\nabc\n0\r\n\r\n", "3 \r\nabc\r\n", "0x3\r\nabc\r\n", "\r\n", ";x\r\n", "000000003\r\nabc", "0\r\na\r\n\r\n", "0\r\n:\r\n\r\n",
        "0\r\n\n", "0\r\n\r\r", "3\r\nabcx\n0\r\n\r\n", "3\rxabc\r\n0\r\n\r\n", "0\r\na:b\rx\r\n\r\n",
    ];
    for body in bodies {
        for limit in [0, 1, 2, 4, 5, 6, 7, 8, 9, 10, 20, 100] {
            for piece in 1..=body.len() {
                calls(limit, body.as_bytes(), piece);
            }
        }
    }
}

#[test]
fn write_size() {
    for size in (0..=0x120).chain([0xabc, 0xffff, 0x10000, 0x9f_ffff, 0xfff_ffff, 0x1000_0000, 0xabcd_ef98, u32::MAX]) {
        let mut out = b"ab".to_vec();
        super::write_size(size, &mut out);
        let digits = out.strip_prefix(b"ab").and_then(|it| it.strip_suffix(b"\r\n"));
        assert!(digits.and_then(spec::size_of) == Some(size as u64), "size = {size}, out.old = \"ab\", out.new = {:?}", String::from_utf8_lossy(&out));
    }
}
