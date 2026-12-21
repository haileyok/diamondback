//! What crates/http_wire/specs defines, put into Rust by hand, to see on values whether a contract holds. tools/tree-specs/planted/noticed.py builds
//! it into a copy of the crate, with each FILE.rs here as a module `contract` of src/FILE.rt. Each test there is one function's contract.

fn is_between(least: u8, most: u8, byte: u8) -> bool {
    least <= byte && byte <= most
}

fn is_digit(byte: u8) -> bool {
    is_between(b'0', b'9', byte)
}

fn is_letter(byte: u8) -> bool {
    is_between(b'A', b'Z', byte) || is_between(b'a', b'z', byte)
}

pub fn is_token(byte: u8) -> bool {
    is_letter(byte) || is_digit(byte) || [33, 35, 36, 37, 38, 39, 42, 43, 45, 46, 94, 95, 96, 124, 126].contains(&byte)
}

pub fn is_blank(byte: u8) -> bool {
    byte == 32 || byte == 9
}

pub fn is_value(byte: u8) -> bool {
    byte == 9 || is_between(32, 126, byte) || is_between(128, 255, byte)
}

pub fn is_target(byte: u8) -> bool {
    is_between(33, 34, byte) || is_between(36, 126, byte) || is_between(128, 255, byte)
}

pub fn is_host(byte: u8) -> bool {
    is_letter(byte)
        || is_digit(byte)
        || [33, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 58, 59, 61, 91, 93, 95, 126].contains(&byte)
}

pub fn lower(byte: u8) -> u8 {
    if is_between(b'A', b'Z', byte) { byte + 32 } else { byte }
}

pub fn hex_digit(byte: u8) -> Option<u8> {
    if is_digit(byte) {
        Some(byte - b'0')
    } else if is_between(b'a', b'f', byte) {
        Some(byte - b'a' + 10)
    } else if is_between(b'A', b'F', byte) {
        Some(byte - b'A' + 10)
    } else {
        None
    }
}

pub fn is_run(test: impl Fn(u8) -> bool, bytes: &[u8], from: usize, end: usize) -> bool {
    from <= end && end <= bytes.len() && bytes[from..end].iter().all(|it| test(*it)) && (end == bytes.len() || !test(bytes[end]))
}

pub fn is_first(byte: u8, bytes: &[u8], from: usize, end: usize) -> bool {
    is_run(|other| other != byte, bytes, from, end)
}

pub fn is_trimmed(bytes: &[u8], from: usize, to: usize, end: usize) -> bool {
    bytes[end..to].iter().all(|it| is_blank(*it)) && (from == end || !is_blank(bytes[end - 1]))
}

pub fn same_name(one: &[u8], other: &[u8]) -> bool {
    one.len() == other.len() && one.iter().zip(other).all(|(a, b)| lower(*a) == lower(*b))
}

/// A size's digits as `IsSize` takes them.
pub fn size_of(digits: &[u8]) -> Option<u64> {
    if digits.is_empty() || digits.len() > 8 {
        return None;
    }
    digits.iter().try_fold(0, |sum, byte| Some(sum * 16 + hex_digit(*byte)? as u64))
}

/// The line up to a CRLF. Nothing in a size line or a field may be a CR or an LF, so it is the first.
fn line(bytes: &[u8]) -> Option<&[u8]> {
    let end = bytes.windows(2).position(|it| it == b"\r\n")?;
    Some(&bytes[..end])
}

/// The body that the bytes start with, in the grammar's words (`IsBody`): its data, and where it ends.
pub fn body(limit: usize, bytes: &[u8]) -> Option<(Vec<u8>, usize)> {
    let (mut at, mut before, mut payload) = (0, 0, Vec::new());
    loop {
        let size_line = line(&bytes[at..])?;
        let digits = size_line.iter().position(|it| *it == b';').unwrap_or(size_line.len());
        let size = size_of(&size_line[..digits])? as usize;
        if !size_line[digits..].iter().all(|it| is_value(*it)) {
            return None;
        }
        at += size_line.len() + 2;
        before += size_line.len() + 2;
        if size == 0 {
            break;
        }
        if before > limit || bytes.len() - at < size + 2 || &bytes[at + size..at + size + 2] != b"\r\n" {
            return None;
        }
        payload.extend(&bytes[at..at + size]);
        at += size + 2;
        before = 2;
    }
    loop {
        let field = line(&bytes[at..])?;
        at += field.len() + 2;
        before += field.len() + 2;
        if field.is_empty() {
            return (before <= limit).then_some((payload, at));
        }
        let colon = field.iter().position(|it| *it == b':')?;
        if colon == 0 || !field[..colon].iter().all(|it| is_token(*it)) || !field[colon + 1..].iter().all(|it| is_value(*it)) {
            return None;
        }
    }
}

pub fn big_endian(count: u32, n: u64) -> Vec<u8> {
    (0..count).rev().map(|it| (n >> (8 * it)) as u8).collect()
}

pub fn write_length(mask_bit: u8, length: u64) -> Vec<u8> {
    if length < 126 {
        vec![mask_bit + length as u8]
    } else if length < 65536 {
        [vec![mask_bit + 126], big_endian(2, length)].concat()
    } else {
        [vec![mask_bit + 127], big_endian(8, length)].concat()
    }
}

pub fn decode_percent(text: &[u8]) -> Option<Vec<u8>> {
    match text {
        [] => Some(Vec::new()),
        [b'%', high, low, rest @ ..] => Some([vec![hex_digit(*high)? * 16 + hex_digit(*low)?], decode_percent(rest)?].concat()),
        [b'%', ..] => None,
        [byte, rest @ ..] => Some([vec![*byte], decode_percent(rest)?].concat()),
    }
}

pub fn decode_query(text: &[u8]) -> Vec<u8> {
    match text {
        [] => Vec::new(),
        [b'%', high, low, rest @ ..] if hex_digit(*high).is_some() && hex_digit(*low).is_some() => {
            [vec![hex_digit(*high).unwrap() * 16 + hex_digit(*low).unwrap()], decode_query(rest)].concat()
        }
        [byte, rest @ ..] => [vec![if *byte == b'+' { b' ' } else { *byte }], decode_query(rest)].concat(),
    }
}

pub fn pairs(query: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    let parts = query.split(|it| *it == b'&').filter(|it| !it.is_empty());
    parts
        .map(|part| match part.iter().position(|it| *it == b'=') {
            Some(mark) => (part[..mark].to_vec(), part[mark + 1..].to_vec()),
            None => (part.to_vec(), Vec::new()),
        })
        .collect()
}

/// All texts of these bytes that aren't longer.
pub fn texts(alphabet: &[u8], most: usize) -> Vec<Vec<u8>> {
    let mut all = vec![Vec::new()];
    let mut from = 0;
    for _ in 0..most {
        let to = all.len();
        for at in from..to {
            for byte in alphabet {
                let text = [all[at].as_slice(), &[*byte]].concat();
                all.push(text);
            }
        }
        from = to;
    }
    all
}
