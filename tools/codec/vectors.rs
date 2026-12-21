//! Runs encoding, cbor and car against vectors/codec, which other implementations wrote. See check.sh.

use std::fmt::Debug;

use car::{CarError, Reader, write_block, write_header, write_header_of};
use cbor::{CborError, Cid, Codec, Cursor, Item, Limits, Value, decode, decode_prefix, encode, key_follows, map};
use encoding::*;

fn file(name: &str) -> Vec<u8> {
    let folder = std::env::var("VECTORS").expect("VECTORS is the folder vectors/codec");
    std::fs::read(format!("{folder}/{name}")).unwrap()
}

/// The words of each line but the first, which is a comment.
fn lines(name: &str) -> Vec<Vec<String>> {
    let text = String::from_utf8(file(name)).unwrap();
    text.lines().skip(1).map(|line| line.split(' ').map(String::from).collect()).collect()
}

fn hex(text: &str) -> Vec<u8> {
    let digit = |it: u8| char::from(it).to_digit(16).unwrap() as u8;
    text.as_bytes().chunks(2).map(|it| digit(it[0]) * 16 + digit(it[1])).collect()
}

fn same<T: PartialEq + Debug>(one: T, other: T, what: &dyn Debug) {
    if one != other {
        panic!("{one:?} is not {other:?}, of {what:?}");
    }
}

/// Small steps, each of which an input may go wrong by.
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

    /// The bytes with one to three changes: another byte, a bit, one more or one fewer.
    fn damage(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut it = bytes.to_vec();
        for _ in 0..1 + self.below(3) {
            let at = self.below(it.len() + 1);
            match self.below(4) {
                0 if at < it.len() => it[at] = self.next() as u8,
                1 if at < it.len() => it[at] ^= 1 << self.below(8),
                2 if at < it.len() => drop(it.remove(at)),
                _ => it.insert(at, self.next() as u8),
            }
        }
        it
    }
}

/// Base32 as this crate had it before it went by blocks: a symbol at a time, and as plain as RFC 4648 says it.
mod model {
    const SYMBOLS: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";

    pub fn write(bytes: &[u8], out: &mut Vec<u8>) {
        let (mut waiting, mut held) = (0u32, 0);
        for &byte in bytes {
            waiting = waiting * 256 + byte as u32;
            held += 8;
            while held >= 5 {
                held -= 5;
                out.push(SYMBOLS[(waiting >> held) as usize]);
                waiting %= 1 << held;
            }
        }
        if held > 0 {
            out.push(SYMBOLS[(waiting << (5 - held)) as usize]);
        }
    }

    pub fn read(text: &[u8]) -> Option<Vec<u8>> {
        let (mut out, mut waiting, mut held) = (Vec::new(), 0u32, 0);
        for symbol in text {
            waiting = (waiting << 5) + SYMBOLS.iter().position(|it| it == symbol)? as u32;
            held += 5;
            if held >= 8 {
                held -= 8;
                out.push((waiting >> held) as u8);
                waiting %= 1 << held;
            }
        }
        (held < 5 && waiting == 0).then_some(out)
    }
}

#[test]
fn base32_in_blocks() {
    let mut random = Random(32);
    let (mut written, mut taken, mut refused) = (0, 0, 0);
    let mut read = |text: &[u8]| {
        let Ok(text) = std::str::from_utf8(text) else { return };
        let given = model::read(text.as_bytes());
        same(base32_decode(text), given.clone(), &text);
        if given.is_some() { taken += 1 } else { refused += 1 }
    };
    for size in 0..=100 {
        for turn in 0..40 {
            let bytes: Vec<u8> = match turn {
                0 => vec![0; size],
                1 => vec![255; size],
                _ => (0..size).map(|_| random.next() as u8).collect(),
            };
            // What the caller has stays in front.
            let mut ours = bytes[..turn % 4 * size / 4].to_vec();
            let mut its = ours.clone();
            base32_write(&bytes, &mut ours);
            model::write(&bytes, &mut its);
            same(&ours, &its, &bytes);
            let mut text = Vec::new();
            model::write(&bytes, &mut text);
            same(base32_encode(&bytes).as_bytes(), &text[..], &bytes);
            same(base32_decode(std::str::from_utf8(&text).unwrap()), Some(bytes), &size);
            written += 1;

            // Every length, and so every number of symbols over, with whatever bits are left in the last one
            for end in 0..=text.len().min(turn) {
                read(&text[end..]);
                read(&text[..text.len() - end]);
            }
            read(&[&text[..], &b"======"[..turn % 7]].concat());
            read(&text.to_ascii_uppercase());
            for _ in 0..20 {
                read(&random.damage(&text));
            }
        }
    }
    // Every byte that a text can have, at every place of a block, of the block after it and of what is over
    let symbols: Vec<u8> = (0..23).map(|it| b"abyz2347"[it % 8]).collect();
    for size in [1, 2, 7, 8, 9, 10, 15, 16, 18, 21, 23] {
        for place in 0..size {
            let mut text = symbols[..size].to_vec();
            for byte in 0..128 {
                text[place] = byte;
                read(&text);
            }
            for longer in ["é", "ÿ", "ā", "€", "\u{ffff}", "𝄞"] {
                read(&[&symbols[..place], longer.as_bytes(), &symbols[place..size]].concat());
            }
        }
    }
    // All pairs of the symbols at the end, where only some leave zeros
    for front in ["", "aaaaaa", "aaaaaaaa", "abcdefgh234567"] {
        for pair in 0..1024 {
            let last = [pair / 32, pair % 32].map(|it| b"abcdefghijklmnopqrstuvwxyz234567"[it]);
            read(&[front.as_bytes(), &last].concat());
        }
    }
    println!("base32 in blocks: {written} written like the old loop does, {taken} texts read like it and {refused} refused like it");
}

#[test]
fn varints() {
    let (mut good, mut bad) = (0, 0);
    for line in lines("varints.txt") {
        let mut bytes = hex(&line[1]);
        if line[0] == "-" {
            same(varint_decode(&bytes), None, &line);
            bad += 1;
            continue;
        }
        let n: u64 = line[0].parse().unwrap();
        let mut out = vec![7];
        varint_encode(n, &mut out);
        same(&out[1..], &bytes[..], &line);
        same(varint_decode(&bytes), Some((n, bytes.len())), &line);
        for end in 0..bytes.len() {
            same(varint_decode(&bytes[..end]), None, &line);
        }
        bytes.extend([0, 255]);
        same(varint_decode(&bytes), Some((n, bytes.len() - 2)), &line);
        good += 1;
    }
    let mut out = Vec::new();
    varint_encode(u64::MAX, &mut out);
    same(varint_decode(&out), None, &out);
    println!("varints: {good} written and read, {bad} refused");
}

#[test]
fn bases() {
    let mut count = 0;
    for line in lines("bases.txt") {
        let bytes = hex(&line[0][1..]);
        let texts: Vec<&str> = line[1..].iter().map(|it| &it[1..]).collect();
        same(hex_encode(&bytes), line[0][1..].to_string(), &line);
        same(hex_decode(&line[0][1..]), Some(bytes.clone()), &line);
        same(base32_encode(&bytes), texts[0].to_string(), &line);
        same(base32_decode(texts[0]), Some(bytes.clone()), &line);
        same(base64_encode(&bytes), texts[1].to_string(), &line);
        same(base64_decode(texts[1]), Some(bytes.clone()), &line);
        same(base64url_encode(&bytes), texts[2].to_string(), &line);
        same(base64url_decode(texts[2]), Some(bytes.clone()), &line);
        same(base58_encode(&bytes), texts[3].to_string(), &line);
        same(base58_decode(texts[3]), Some(bytes.clone()), &line);
        if bytes.len() % 3 != 0 {
            let padded = format!("{}{}", texts[1], &"=="[bytes.len() % 3 - 1..]);
            same(base64_decode(&padded), Some(bytes.clone()), &line);
            same(base64_decode(&padded[..padded.len() - 1]).is_some(), bytes.len() % 3 == 2, &line);
        }
        count += 1;
    }

    let refused32 = ["a", "aaa", "aaaaaa", "ab", "aaab", "aaaab", "aaaaaab", "A", "AA", "a1", "aa======", "a ", "aa\n", "é"];
    let refused64 = ["A", "AB", "AAB", "AA=", "A=", "=", "==", "====", "A===", "AAAA=", "AAAA====", "AA==A", "AA-_", "A A=", "AA\n="];
    let refused58 = ["0", "O", "I", "l", "1 ", "+", "é"];
    for it in refused32 {
        same(base32_decode(it), None, &it);
    }
    for it in refused64 {
        same(base64_decode(it), None, &it);
        same(base64url_decode(&it.replace("AA-_", "AA+/")), None, &it);
    }
    for it in ["AAA=", "AA=="] {
        same(base64url_decode(it), None, &it);
    }
    for it in refused58 {
        same(base58_decode(it), None, &it);
    }
    for it in ["a", "0", "AB", "0g", "0 "] {
        same(hex_decode(it), None, &it);
    }
    same(base58_decode(&"1".repeat(BASE58_LIMIT)), Some(vec![0; BASE58_LIMIT]), &"1");
    same(base58_decode(&"1".repeat(BASE58_LIMIT + 1)), None, &"1");

    // Whatever a decoder takes, its encoder writes.
    let mut random = Random(99);
    let (mut taken, mut tried) = (0, 0);
    for line in lines("bases.txt").iter().filter(|it| it[1].len() < 20) {
        for _ in 0..200 {
            for (which, read, write) in [
                (1, base32_decode as fn(&str) -> Option<Vec<u8>>, base32_encode as fn(&[u8]) -> String),
                (2, base64_decode, base64_encode),
                (3, base64url_decode, base64url_encode),
                (4, base58_decode, base58_encode),
            ] {
                let Ok(text) = String::from_utf8(random.damage(&line[which].as_bytes()[1..])) else {
                    continue;
                };
                tried += 1;
                if let Some(bytes) = read(&text) {
                    let bare = if which == 2 { text.trim_end_matches('=') } else { &text };
                    same(write(&bytes), bare.to_string(), &text);
                    taken += 1;
                }
            }
        }
    }
    println!("bases: {count} inputs in 5 bases; of {tried} damaged texts, {taken} were read, and written back the same");
}

/// Reads the notation of values.txt, and reverses each map's entries, so that `map` has to sort them.
fn value(text: &mut &str) -> Value {
    let (kind, rest) = text.split_at(1);
    *text = rest;
    let mut word = || {
        let end = text.find([',', ':', ']', '}']).unwrap_or(text.len());
        let (word, rest) = text.split_at(end);
        *text = rest;
        word
    };
    match kind {
        "n" => Value::Null,
        "t" => Value::Bool(true),
        "f" => Value::Bool(false),
        "i" => Value::Int(word().parse().unwrap()),
        "s" => Value::Text(String::from_utf8(hex(word())).unwrap()),
        "b" => Value::Bytes(hex(word())),
        "l" => Value::Link(Cid::from_text(word()).unwrap()),
        "[" => {
            let mut values = Vec::new();
            while !text.starts_with(']') {
                values.push(value(text));
                *text = text.strip_prefix(',').unwrap_or(text);
            }
            *text = &text[1..];
            Value::Array(values)
        }
        "{" => {
            let mut entries = Vec::new();
            while !text.starts_with('}') {
                let Value::Text(key) = value(text) else { panic!() };
                *text = &text[1..];
                entries.push((key, value(text)));
                *text = text.strip_prefix(',').unwrap_or(text);
            }
            *text = &text[1..];
            entries.reverse();
            map(entries).unwrap()
        }
        _ => panic!("{kind}"),
    }
}

/// Reads with a `Cursor` alone, writes with `write_*` alone.
fn copy(cursor: &mut Cursor<'_>, out: &mut Vec<u8>) -> Result<(), CborError> {
    match cursor.next()? {
        Item::Null => cbor::write_null(out),
        Item::Bool(it) => cbor::write_bool(it, out),
        Item::Int(n) => cbor::write_int(n, out),
        Item::Text(it) => cbor::write_text(it, out),
        Item::Bytes(it) => cbor::write_bytes(it, out),
        Item::Link(it) => cbor::write_link(&it, out),
        Item::Array(count) => {
            cbor::write_array(count, out);
            for _ in 0..count {
                copy(cursor, out)?;
            }
        }
        Item::Map(count) => {
            cbor::write_map(count, out);
            let mut last = None;
            for _ in 0..count {
                let Item::Text(key) = cursor.next()? else { panic!() };
                assert!(last.is_none_or(|last| key_follows(last, key)));
                last = Some(key);
                cbor::write_text(key, out);
                copy(cursor, out)?;
            }
        }
    }
    Ok(())
}

/// Whether two values are the same, by their structure and not by what they encode to. `Value` itself needs no `==`.
fn is_same(one: &Value, other: &Value) -> bool {
    match (one, other) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(one), Value::Bool(other)) => one == other,
        (Value::Int(one), Value::Int(other)) => one == other,
        (Value::Text(one), Value::Text(other)) => one == other,
        (Value::Bytes(one), Value::Bytes(other)) => one == other,
        (Value::Link(one), Value::Link(other)) => one == other,
        (Value::Array(ones), Value::Array(others)) => ones.len() == others.len() && ones.iter().zip(others).all(|(one, other)| is_same(one, other)),
        (Value::Map(ones), Value::Map(others)) => {
            ones.len() == others.len() && ones.iter().zip(others).all(|(one, other)| one.0 == other.0 && is_same(&one.1, &other.1))
        }
        _ => false,
    }
}

#[test]
fn values() {
    let mut count = 0;
    let mut random = Random(5);
    let (mut tried, mut taken) = (0, 0);
    for line in lines("values.txt") {
        let bytes = hex(&line[0]);
        let mut text = &line[1][..];
        let made = value(&mut text);
        same(text, "", &line[1]);
        let mut out = vec![9];
        encode(&made, &mut out);
        assert!(out[1..] == bytes[..], "wrote {:?} for {}", out, line[1]);
        let read = decode(&bytes, &Limits::RECORD).unwrap();
        assert!(is_same(&read, &made) && is_same(&read.clone(), &made), "{}", line[1]);

        out.clear();
        let mut cursor = Cursor::new(&bytes);
        copy(&mut cursor, &mut out).unwrap();
        assert!(cursor.rest().is_empty() && out == bytes, "{}", line[1]);

        let mut more = bytes.clone();
        more.extend([0xff, 0]);
        let (read, size) = decode_prefix(&more, &Limits::RECORD).unwrap();
        assert!(is_same(&read, &made) && size == bytes.len());
        same(decode(&more, &Limits::RECORD).err(), Some(CborError::Trailing), &line[0]);

        // Bytes that decode are what their value encodes to, whatever was done to them.
        if bytes.len() < 2000 {
            for _ in 0..100 {
                let damaged = random.damage(&bytes);
                tried += 1;
                if let Ok(it) = decode(&damaged, &Limits::RECORD) {
                    out.clear();
                    encode(&it, &mut out);
                    assert!(out == damaged, "{damaged:?} was read, but {out:?} written");
                    taken += 1;
                }
            }
        }
        count += 1;
    }
    println!("values: {count} written, read and copied; of {tried} damaged ones, {taken} were read, and written back the same");
}

#[test]
fn refused() {
    let (mut count, mut alone, mut wrong) = (0, 0, 0);
    for line in lines("refused.txt") {
        let bytes = hex(&line[2][1..]);
        let short = &line[2][..line[2].len().min(100)];
        match decode(&bytes, &Limits::RECORD) {
            Ok(_) => panic!("read {short}, which is {}", line[0]),
            Err(error) if format!("{error:?}") == line[0] => {}
            Err(error) => {
                println!("{error:?} instead of {}: {short}", line[0]);
                wrong += 1;
            }
        }
        count += 1;
        alone += (line[1] == "false") as u32;
    }
    same(wrong, 0, &"reasons");
    println!("refused: {count}, each for the reason given; {alone} of them have floats, which only atproto's data model lacks");
}

#[test]
fn limits() {
    let nested = |depth: usize, end: &[u8]| [&vec![0x81; depth][..], end].concat();
    for (bytes, depth, items, error) in [
        (nested(0, &[0]), 0, 0, None),
        (nested(0, &[0x80]), 0, 0, Some(CborError::TooDeep)),
        (nested(0, &[0x80]), 1, 0, None),
        (nested(1, &[0]), 1, 0, Some(CborError::TooMany)),
        (nested(1, &[0]), 1, 1, None),
        (nested(5, &[0]), 5, 5, None),
        (nested(5, &[0]), 4, 5, Some(CborError::TooDeep)),
        (nested(5, &[0]), 5, 4, Some(CborError::TooMany)),
        (nested(260, &[0]), 260, 260, None),
        (hex("a2616182000061628100"), 2, 5, None),
        (hex("a2616182000061628100"), 2, 4, Some(CborError::TooMany)),
    ] {
        same(decode(&bytes, &Limits { depth, items }).err(), error, &(&bytes, depth, items));
    }
    // A million empty lists in one: the count is refused before anything is allocated for it.
    let mut wide = vec![0x9a, 0, 0x0f, 0x42, 0x40];
    wide.resize(5 + 1_000_000, 0x80);
    same(decode(&wide, &Limits::RECORD).err(), Some(CborError::TooMany), &"wide");
    // The most that a record may hold, and one more
    let list = |count: u32| [&[0x9a][..], &count.to_be_bytes(), &vec![0; count as usize]].concat();
    same(decode(&list(1 << 19), &Limits::RECORD).err(), None, &"2^19");
    same(decode(&list((1 << 19) + 1), &Limits::RECORD).err(), Some(CborError::TooMany), &"2^19 + 1");
    // A cursor promises that a container's values have room, which for a map is two bytes each.
    for (bytes, item) in [
        ("a2000000", Err(CborError::Ended)),
        ("a200000000", Ok(Item::Map(2))),
        ("8200", Err(CborError::Ended)),
        ("820000", Ok(Item::Array(2))),
    ] {
        assert!(Cursor::new(&hex(bytes)).next() == item, "{bytes}");
    }
    println!("limits: 18");
}

/// `decode`, `encode`, `clone` and drops call themselves once for each level. A quarter of a thread's usual 2 MB
/// is enough for all of them at the limit, in lists and in maps.
#[test]
fn deep() {
    let work = || {
        for (open, name) in [(&[0x81][..], "lists"), (&[0xa1, 0x61, b'a'][..], "maps")] {
            let nested = |depth: usize| [open.repeat(depth), vec![0]].concat();
            let bytes = nested(260);
            let value = decode(&bytes, &Limits::RECORD).unwrap();
            let mut out = Vec::new();
            encode(&value.clone(), &mut out);
            assert!(out == bytes && is_same(&value, &value.clone()));
            for depth in [261, 262, 1000, 1_000_000] {
                same(decode(&nested(depth), &Limits::RECORD).err(), Some(CborError::TooDeep), &(name, depth));
            }
        }
    };
    std::thread::Builder::new().stack_size(512 << 10).spawn(work).unwrap().join().unwrap();
    println!("deep: 260 levels of lists and of maps on a stack of 512 KB, and 261 refused");
}

#[test]
fn maps() {
    let entry = |key: &str| (key.to_string(), Value::Null);
    let sorted = Value::Map(vec![entry(""), entry("a"), entry("b"), entry("aa")]);
    assert!(is_same(&map(vec![entry("b"), entry("aa"), entry("a"), entry("")]).unwrap(), &sorted));
    assert!(is_same(&map(vec![]).unwrap(), &Value::Map(vec![])));
    assert!(map(vec![entry("b"), entry("aa"), entry("b")]).is_none());
    assert!(map(vec![entry(""), entry("")]).is_none());
    let it = map(vec![("b".into(), Value::Int(1)), ("aa".into(), Value::Int(2))]).unwrap();
    assert!(matches!(it.get("b"), Some(Value::Int(1))) && matches!(it.get("aa"), Some(Value::Int(2))) && it.get("a").is_none());
    assert!(Value::Null.get("a").is_none());
    assert!(key_follows("", "a") && key_follows("b", "aa") && key_follows("a", "b"));
    assert!(!key_follows("a", "a") && !key_follows("aa", "b") && !key_follows("b", "a") && !key_follows("é", "zz"));
    println!("maps: 14");
}

#[test]
fn cids() {
    let mut count = 0;
    for line in lines("reference.txt") {
        let bytes = hex(&line[0]);
        let cid = Cid::of(Codec::DagCbor, &bytes);
        same(cid.to_text(), line[1].clone(), &line);
        assert!(Cid::from_text(&line[1]) == Some(cid) && Cid::from_bytes(&cid.to_bytes()) == Some(cid));
        let mut out = Vec::new();
        encode(&decode(&bytes, &Limits::RECORD).unwrap(), &mut out);
        assert!(out == bytes);
        count += 1;
    }
    let cid = Cid::of(Codec::Raw, b"abc");
    let (bytes, text) = (cid.to_bytes(), cid.to_text());
    // echo -n abc | sha256sum
    same(hex_encode(&bytes), "01551220ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".to_string(), &text);
    for size in 0..36 {
        assert!(Cid::from_bytes(&bytes[..size]).is_none());
    }
    assert!(Cid::from_bytes(&[&bytes[..], &[0]].concat()).is_none());
    for (at, to) in [(0, 0), (0, 2), (1, 0x70), (1, 0), (2, 0x13), (3, 31), (3, 33)] {
        let mut other = bytes;
        other[at] = to;
        assert!(Cid::from_bytes(&other).is_none(), "{at} {to}");
    }
    let upper = text.to_uppercase();
    let odd = format!("{}b", &text[..58]); // a last digit with bits left over
    for it in ["", "b", &text[1..], &text[..58], &format!("{text}a"), &format!("z{}", &text[1..]), &upper, &odd,
        "QmYwAPJzv5CZsnA625s3Xf2nemtYgPpHdWEz79ojWnPbdG"] {
        assert!(Cid::from_text(it).is_none(), "{it}");
    }
    println!("cids: {count} of the reference's, and 54 refused");
}

fn read(bytes: &[u8]) -> Result<(Vec<Cid>, Vec<(Cid, Vec<u8>)>), CarError> {
    let mut reader = Reader::new(bytes)?;
    let mut blocks = Vec::new();
    while let Some((cid, content)) = reader.next()? {
        blocks.push((cid, content.to_vec()));
    }
    assert!(reader.next() == Ok(None));
    Ok((reader.roots().to_vec(), blocks))
}

fn write(roots: &[Cid], blocks: &[(Cid, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    match roots {
        [root] => write_header(root, &mut out),
        _ => write_header_of(roots, &mut out),
    }
    for (cid, content) in blocks {
        write_block(cid, content, &mut out);
    }
    out
}

#[test]
fn cars() {
    let inside = |text: &str| text[1..text.len() - 1].split(',').filter(|it| !it.is_empty()).map(String::from).collect::<Vec<_>>();
    let (mut files, mut blocks) = (0, 0);
    let mut random = Random(17);
    let (mut tried, mut taken) = (0, 0);
    for line in [lines("cars.txt"), lines("reference-cars.txt")].concat() {
        let bytes = hex(&line[0]);
        let roots: Vec<Cid> = inside(&line[1]).iter().map(|it| Cid::from_text(it).unwrap()).collect();
        let parts: Vec<(Cid, Vec<u8>)> = inside(&line[2])
            .iter()
            .map(|it| it.split_once('=').unwrap())
            .map(|(cid, content)| (Cid::from_text(cid).unwrap(), hex(content)))
            .collect();
        assert!(read(&bytes).unwrap() == (roots.clone(), parts.clone()), "{:?}", line[1]);
        assert!(write(&roots, &parts) == bytes, "{:?}", line[1]);
        for _ in 0..200 {
            let damaged = random.damage(&bytes);
            tried += 1;
            if let Ok((roots, parts)) = read(&damaged) {
                assert!(write(&roots, &parts) == damaged);
                assert!(parts.iter().all(|(cid, content)| *cid == Cid::of(cid.codec, content)));
                taken += 1;
            }
        }
        files += 1;
        blocks += parts.len();
    }
    println!("cars: {files} files of {blocks} blocks, read and written; of {tried} damaged ones, {taken} were read, and written back the same");

    // Repos that other servers exported
    for name in ["bafyreieovfuizojpw3zresz7sx3nk4trm2by23pt5rxbey3jme4uo5ogiu.car", "greenground.repo.car", "repo_slice.car"] {
        let bytes = file(&format!("cars/{name}"));
        let (roots, parts) = read(&bytes).unwrap();
        assert!(write(&roots, &parts) == bytes, "{name}");
        let mut values = 0;
        for (cid, content) in parts.iter().filter(|(cid, _)| cid.codec == Codec::DagCbor) {
            let mut out = Vec::new();
            encode(&decode(content, &Limits::RECORD).unwrap(), &mut out);
            assert!(out == *content, "{}", cid.to_text());
            values += 1;
        }
        println!("cars: {name}: {} roots, {} blocks, {values} of them DAG-CBOR", roots.len(), parts.len());
    }
}

#[test]
fn refused_cars() {
    let mut count = 0;
    for line in lines("refused-cars.txt") {
        match read(&hex(&line[1][1..])) {
            Ok(_) => panic!("read {line:?}"),
            Err(error) => same(format!("{error:?}"), line[0].clone(), &line[1]),
        }
        count += 1;
    }
    println!("refused cars: {count}, each for the reason given");
}
