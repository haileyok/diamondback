//! Tests of crates/gzip that check.sh puts into the crate, since some set its tables. Under rustc they check the logic, and
//! say nothing of the contracts. VECTORS is vectors/gzip, and what the writer makes goes to WRITTEN for others to decode.

use super::*;
use std::path::PathBuf;

fn vectors(name: &str) -> PathBuf {
    PathBuf::from(std::env::var("VECTORS").unwrap()).join(name)
}

fn lines(name: &str) -> Vec<String> {
    let text = std::fs::read_to_string(vectors(name)).unwrap_or_else(|error| panic!("{name}: {error}"));
    text.lines().map(String::from).collect()
}

fn base64(text: &str) -> Vec<u8> {
    let (mut out, mut word, mut count) = (vec![], 0u32, 0);
    for c in text.bytes() {
        let digit = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        word = word << 6 | digit as u32;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((word >> count) as u8);
        }
    }
    out
}

struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % n
    }

    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.below(256) as u8).collect()
    }
}

fn crc(bytes: &[u8]) -> u32 {
    !crc32::update(crc32::START, bytes)
}

fn says(result: &Result<Vec<u8>, InflateError>) -> String {
    match result {
        Ok(content) if content.len() > 200 => format!("# {} {:08x}", content.len(), crc(content)),
        Ok(content) => format!("= {content:?}"),
        Err(InflateError::TooLarge) => ">".into(),
        Err(InflateError::Invalid(words)) => format!("! {words}"),
    }
}

/// Checks each line of a file against what node, zlib or Go said of it.
fn bodies(name: &str) {
    let (mut wrong, all) = (0, lines(name));
    assert!(all.len() > 50, "{name} has only {} lines", all.len());
    for (i, line) in all.iter().enumerate() {
        let parts: Vec<&str> = line.splitn(4, ' ').collect();
        let (limit, body) = (parts[1].parse().unwrap(), base64(if parts[2] == "-" { "" } else { parts[2] }));
        let found = says(&match parts[0] {
            "gzip" => gunzip(&body, limit),
            "deflate" => inflate(&body, limit),
            _ => inflate_raw(&body, limit),
        });
        let want = match parts[3].split_once(' ') {
            Some(("=", content)) => format!("= {:?}", base64(content)),
            _ => parts[3].into(),
        };
        if found != want {
            wrong += 1;
            if wrong < 10 {
                println!("{name}:{}: {} with limit {limit}: {found}, not {want}", i + 1, parts[0]);
            }
        }
        // The same stream without its header.
        let frame = ["incorrect header", "unknown", "window size", "dictionary", "data check", "end of file"];
        if parts[0] == "deflate" && body.len() > 2 && !frame.iter().any(|words| want.contains(words)) && says(&inflate_raw(&body[2..], limit)) != want {
            wrong += 1;
            println!("{name}:{}: raw differs", i + 1);
        }
    }
    assert_eq!(wrong, 0, "of {} in {name}", all.len());
    println!("{name}: {} bodies give what they should", all.len());
}

#[test]
fn reads_what_node_reads() {
    bodies("bodies.txt");
}

#[test]
fn reads_what_zlib_writes() {
    bodies("zlib.txt");
}

#[test]
fn reads_what_go_writes() {
    bodies("go.txt");
}

/// More of the same as bodies.txt, from a file that isn't kept.
#[test]
fn reads_more() {
    if let Ok(path) = std::env::var("MORE") {
        bodies(&path);
    }
}

#[test]
fn crcs() {
    let mut state = Random(1);
    let data: Vec<u8> = (0..100_100)
        .map(|_| {
            state.below(1);
            (state.0 >> 40) as u8
        })
        .collect();
    let all = lines("crc32.txt");
    for line in &all {
        let parts: Vec<&str> = line.split(' ').collect();
        let (from, n) = (parts[0].parse::<usize>().unwrap(), parts[1].parse::<usize>().unwrap());
        let bytes = &data[from..from + n];
        assert_eq!(format!("{:08x}", crc(bytes)), parts[2], "{n} bytes at {from}");
        let (one, two) = bytes.split_at(n * 2 / 5);
        assert_eq!(!crc32::update(crc32::update(crc32::START, one), two), crc(bytes), "{n} bytes at {from} in two parts");
    }
    println!("{} CRCs are zlib's", all.len());
}

/// Data of many kinds: answers, a repo, and what is hard for a compressor.
fn contents() -> Vec<(String, Vec<u8>)> {
    let mut all: Vec<(String, Vec<u8>)> = vec![];
    let mut random = Random(11);
    for entry in std::fs::read_dir(vectors("inputs")).unwrap() {
        let path = entry.unwrap().path();
        all.push((path.file_name().unwrap().to_str().unwrap().into(), std::fs::read(path).unwrap()));
    }
    all.sort();
    let answers: Vec<u8> = all.iter().flat_map(|(_, content)| content.clone()).collect();
    all.push(("repo.car".into(), std::fs::read(vectors("../codec/cars/greenground.repo.car")).unwrap()));
    all.push(("answers".into(), answers.repeat(5)));
    all.push(("noise".into(), random.bytes(200_000)));
    all.push(("zeros".into(), vec![0; 300_000]));
    all.push(("letters".into(), (0..150_000).map(|_| b'a' + random.below(4) as u8).collect()));
    // Literals only, with many more tokens than a block holds.
    all.push(("bytes".into(), (0..100_000).map(|_| 33 + random.below(90) as u8).collect()));
    // Matches at the greatest distance, and one farther.
    let far = random.bytes(32768);
    all.push(("far".into(), [&far[..], &far[..], &[7], &far[..]].concat()));
    all.push(("run in noise".into(), [random.bytes(3000), vec![9; 1000], random.bytes(3000)].concat()));
    for period in [1, 2, 3, 7, 8, 15, 16, 31, 32, 33, 257, 258, 259] {
        let unit = random.bytes(period);
        all.push((format!("period {period}"), unit.iter().cycle().take(5000 + period).copied().collect()));
    }
    for n in (0..70).chain([255, 256, 257, 258, 259, 260, 599, 600, 601, 1023, 1024, 1025, 2047, 2048, 2049, 8191, 8192, 8193, 16383, 16384, 16385, 32767, 32768, 32769]) {
        all.push((format!("answers to {n}"), answers[1000..1000 + n].to_vec()));
        all.push((format!("noise to {n}"), random.bytes(n)));
    }
    all
}

fn packed(compressor: &mut Compressor, content: &[u8]) -> Vec<u8> {
    let mut out = b"before".to_vec();
    compressor.gzip(content, &mut out);
    assert_eq!(&out[..6], b"before");
    out.split_off(6)
}

/// The member gives this content, and is all that there is.
fn holds(member: &[u8], content: &[u8]) -> bool {
    let used = member.len() - 8;
    gunzip(member, content.len()).as_deref() == Ok(content)
        && member[used..] == [crc(content).to_le_bytes(), (content.len() as u32).to_le_bytes()].concat()
        && member.len() <= content.len() + 6 * (content.len() / 30_000 + 1) + 18
}

#[test]
fn writes_what_it_reads() {
    let mut compressor = Compressor::new();
    let folder = PathBuf::from(std::env::var("WRITTEN").unwrap());
    let all = contents();
    for (name, content) in &all {
        let member = packed(&mut compressor, content);
        assert!(holds(&member, content), "{name}");
        let path = folder.join(name.replace(' ', "-"));
        std::fs::write(&path, content).unwrap();
        std::fs::write(path.with_extension(match path.extension() {
            Some(old) => format!("{}.gz", old.to_str().unwrap()),
            None => "gz".into(),
        }), &member).unwrap();
    }
    println!("{} members give what went in", all.len());
}

#[test]
fn writes_in_parts() {
    let (mut compressor, mut random) = (Compressor::new(), Random(5));
    let folder = PathBuf::from(std::env::var("WRITTEN").unwrap());
    let mut ends = String::new();
    for (i, (name, content)) in contents().iter().enumerate() {
        let (mut stream, mut out, mut at) = (Stream::new(), vec![], 0);
        // A second one at the same time, as another connection of the same thread has.
        let (mut other, mut other_out) = (Stream::new(), vec![]);
        while at < content.len() {
            let n = (1 + random.below(if i % 2 == 0 { 3000 } else { 70_000 })).min(content.len() - at);
            compressor.part(&mut stream, &content[at..at + n], false, &mut out);
            compressor.part(&mut other, &content[at..at + n], false, &mut other_out);
            compressor.part(&mut stream, &[], false, &mut out);
            at += n;
            ends += &format!("{} {} {at}\n", name.replace(' ', "-"), out.len());
        }
        compressor.part(&mut stream, &[], true, &mut out);
        compressor.part(&mut other, b"end", true, &mut other_out);
        assert_eq!(gunzip(&out, content.len()).as_ref(), Ok(content), "{name}");
        assert_eq!(gunzip(&other_out, content.len() + 3), Ok([&content[..], b"end"].concat()), "{name}");
        std::fs::write(folder.join(name.replace(' ', "-") + ".parts"), &out).unwrap();
    }
    std::fs::write(folder.join("ends"), ends).unwrap();
}

/// Whatever is in the tables, the content comes out, and nothing else.
#[test]
fn any_tables() {
    let (mut random, all) = (Random(3), contents());
    let mut fresh = 0;
    let mut runs = 0;
    for (i, (name, content)) in all.iter().enumerate() {
        let clean = packed(&mut Compressor::new(), content);
        for kind in 0..6 {
            let mut compressor = Compressor::new();
            compressor.base = random.0 as u32;
            compressor.tokens.iter_mut().for_each(|token| *token = random.0 as u32 ^ 0xaaaa_aaaa);
            compressor.buffer.fill(0xee);
            match kind {
                // After another answer, with its places in reach.
                0 | 1 => {
                    let other = &all[(i + 1 + kind * 7) % all.len()].1;
                    packed(&mut compressor, other);
                    compressor.base = compressor.base.wrapping_sub(random.below(40_000) as u32);
                }
                // The same answer but for some bytes, and its places are taken for this one's.
                2 => {
                    let (mut other, base) = (content.clone(), compressor.base);
                    other.iter_mut().step_by(13).for_each(|byte| *byte ^= 1);
                    packed(&mut compressor, &other);
                    compressor.base = base;
                }
                // Each entry says that the last place is a few bytes back, or up to the greatest distance.
                3 | 4 => {
                    let most = if kind == 3 { 20 } else { 40_000 };
                    let base = compressor.base;
                    let factor = 0x9E37_79B1_85EB_CA87u64 << if content.len() <= 32768 { 24 } else { 16 };
                    let shift = match content.len() {
                        0..=2048 => 53,
                        2049..=8192 => 51,
                        _ => 50,
                    };
                    for at in (0..content.len().saturating_sub(7)).rev() {
                        let word = u64::from_le_bytes(content[at..at + 8].try_into().unwrap());
                        let hash = word.wrapping_mul(factor);
                        let entry = (hash as u32).wrapping_add(base).wrapping_add(at as u32);
                        compressor.entries[(hash >> shift) as usize] = entry.wrapping_sub(random.below(most) as u32);
                    }
                }
                _ => compressor.entries.iter_mut().for_each(|entry| *entry = random.below(1 << 31) as u32 * 2),
            }
            let member = packed(&mut compressor, content);
            assert!(holds(&member, content), "{name}, tables of kind {kind}");
            fresh += (member == clean) as usize;
            runs += 1;
        }
    }
    println!("{runs} members from other tables give what went in, and {fresh} are the same as from new ones");
}

/// Our members are not much longer than zlib's of level 6. A code that is chosen badly makes no wrong member, only a long one.
#[test]
fn sizes() {
    let mut compressor = Compressor::new();
    for (name, content) in contents().iter().filter(|(name, _)| name.ends_with(".json")) {
        let of_zlib = lines("zlib.txt").iter().filter_map(|line| {
            let parts: Vec<&str> = line.split(' ').collect();
            (parts[0] == "gzip" && parts[5] == format!("{:08x}", crc(content))).then(|| base64(parts[2]).len())
        }).min().unwrap();
        let ours = packed(&mut compressor, content).len();
        println!("{name}: {} bytes, {ours} in our member, {of_zlib} in zlib's", content.len());
        assert!(ours * 100 <= of_zlib * 125, "{name}");
    }
}

/// After other answers, a member is what a new compressor writes. Tables that wrap may change that, which is allowed.
#[test]
fn same_after_others() {
    let mut compressor = Compressor::new();
    let all = contents();
    for round in 0..2 {
        for (name, content) in &all {
            assert!(packed(&mut compressor, content) == packed(&mut Compressor::new(), content), "{name}, round {round}");
        }
    }
}

/// Bodies that are cheap to send and dear to read.
#[test]
fn bombs() {
    let mut compressor = Compressor::new();
    let zeros = packed(&mut compressor, &vec![0; 100_000_000]);
    let before = std::time::Instant::now();
    assert_eq!(gunzip(&zeros, 1_000_000), Err(InflateError::TooLarge));
    assert_eq!(inflate_raw(&zeros[10..], 1_000_000), Err(InflateError::TooLarge));
    println!("a bomb of {} bytes for 100 MB is refused in {:?}, twice", zeros.len(), before.elapsed());
    // Node would take these. Ours refuses more members than 64 and one for each KB.
    let empty = packed(&mut compressor, b"");
    let some = |n: usize| gunzip(&empty.repeat(n), 100);
    assert_eq!(some(64), Ok(vec![]));
    assert_eq!(some(65), Ok(vec![]));
    assert_eq!(some(66), Err(InflateError::Invalid("too many members")));
    for limit in [0, 1, 16383, 16384, usize::MAX] {
        let result = gunzip(&packed(&mut compressor, b"ab"), limit);
        assert_eq!(result, if limit < 2 { Err(InflateError::TooLarge) } else { Ok(b"ab".to_vec()) });
    }
}
