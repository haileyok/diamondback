//! The syntax crate against atproto's interop files, the reference's verdicts, and a model of the clock.
use std::fs;
use syntax::*;

fn root() -> String {
    std::env::var("VECTORS").expect("VECTORS names the folder vectors/data")
}

fn lines(name: &str) -> Vec<String> {
    let path = format!("{}/interop/{name}.txt", root());
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    text.split('\n').filter(|line| !line.is_empty() && !line.starts_with('#')).map(String::from).collect()
}

fn check(format: &str, text: &[u8]) -> bool {
    match format {
        "at-identifier" => is_at_identifier(text),
        "at-uri" => is_at_uri(text),
        "cid" => is_cid_text(text),
        "datetime" => is_datetime(text),
        "did" => is_did(text),
        "handle" => is_handle(text),
        "language" => is_language(text),
        "nsid" => is_nsid(text),
        "record-key" => is_record_key(text),
        "space-ref" => is_space_ref(text),
        "tid" => Tid::from_bytes(text).is_some(),
        "uri" => is_uri(text),
        _ => panic!("format {format}"),
    }
}

#[test]
fn interop() {
    let files = [
        ("atidentifier", "at-identifier"),
        ("aturi", "at-uri"),
        ("datetime", "datetime"),
        ("did", "did"),
        ("handle", "handle"),
        ("language", "language"),
        ("nsid", "nsid"),
        ("recordkey", "record-key"),
        ("tid", "tid"),
    ];
    let mut read = 0;
    for (file, format) in files {
        for (kind, expected) in [("syntax_valid", true), ("syntax_invalid", false), ("parse_invalid", false)] {
            if kind == "parse_invalid" && file != "datetime" && file != "language" {
                continue;
            }
            let texts = lines(&format!("{file}_{kind}"));
            let wrong: Vec<_> = texts.iter().filter(|text| check(format, text.as_bytes()) != expected).collect();
            println!("{file}_{kind}: {} lines, {} wrong", texts.len(), wrong.len());
            assert!(wrong.is_empty(), "{wrong:?}");
            read += 1;
        }
    }
    assert_eq!(read, fs::read_dir(format!("{}/interop", root())).unwrap().count(), "a file was left out");
}

#[test]
fn as_the_reference() {
    let path = std::env::var("SYNTAX_TSV").unwrap_or_else(|_| format!("{}/syntax.tsv", root()));
    let (mut count, mut valid, mut wrong) = (0, 0, Vec::new());
    for line in fs::read_to_string(path).unwrap().lines() {
        let mut fields = line.split('\t');
        let (format, verdict, hex) = (fields.next().unwrap(), fields.next().unwrap(), fields.next().unwrap());
        let text: Vec<u8> = (0..hex.len() / 2).map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap()).collect();
        count += 1;
        valid += (verdict == "1") as usize;
        if check(format, &text) != (verdict == "1") {
            wrong.push(format!("{format} {verdict} {:?}", String::from_utf8_lossy(&text)));
        }
    }
    println!("{count} texts, {valid} of them valid, {} wrong", wrong.len());
    assert!(wrong.is_empty(), "{:#?}", &wrong[..wrong.len().min(40)]);
}

#[test]
fn types_keep_their_text() {
    assert_eq!(Did::parse("did:plc:abc").unwrap().as_str(), "did:plc:abc");
    assert!(Did::parse("did:plc:").is_none());
    assert_eq!(Handle::parse("Alice.Test").unwrap().normalized().as_str(), "alice.test");
    assert_eq!(Nsid::parse("a.b.c").unwrap().into_string(), "a.b.c");
    assert!(RecordKey::parse("..").is_none() && AtUri::parse("at://a.b/").is_none() && Datetime::parse("").is_none());
}

#[test]
fn tids() {
    let mut count = 0;
    let mut number = 1u64;
    let mut last: Option<(u64, String)> = None;
    let mut all = Vec::new();
    for _ in 0..20000 {
        number = number.wrapping_mul(0x5851f42d4c957f2d).wrapping_add(0x14057b7ef767814f);
        all.push(number);
    }
    all.extend([0, 1, 31, 32, 1023, 1024, u64::MAX, 1 << 63, (1 << 63) - 1]);
    all.sort();
    for number in all {
        let text = Tid::from_u64(number).to_text();
        assert_eq!(Tid::parse(&text).unwrap().as_u64(), number);
        // Greater numbers have greater texts.
        if let Some((before, earlier)) = &last {
            assert_eq!(before.cmp(&number), earlier.cmp(&text));
        }
        last = Some((number, text));
        count += 1;
    }
    println!("{count} TIDs there and back");
    // From the specification
    assert_eq!(Tid::from_u64(0).to_text(), "2222222222222");
    assert_eq!(Tid::parse("jzzzzzzzzzzzz").unwrap().as_u64(), u64::MAX);
    assert!(Tid::parse("kzzzzzzzzzzzz").is_none());
    assert_eq!(Tid::from_parts(1_766_000_000_000_000, 7).unwrap().as_u64(), 1_766_000_000_000_000 * 1024 + 7);
    assert!(Tid::from_parts(1 << 54, 0).is_none() && Tid::from_parts(0, 1024).is_none());
}

#[test]
fn the_clock_always_increases() {
    let mut clock = TidClock::new(0xffff);
    let readings = [100, 100, 50, 0, 101, 102, 1000, 1 << 53, u64::MAX, 999, 2000, 1999, 2000, 2000];
    let mut last = 0;
    let mut micros = Vec::new();
    for now in readings {
        let tid = clock.next(now);
        assert!(tid.as_u64() > last && tid.as_u64() % 1024 == 1023);
        last = tid.as_u64();
        micros.push(tid.micros());
    }
    assert_eq!(micros, [100, 101, 102, 103, 104, 105, 1000, 1001, 1002, 1003, 2000, 2001, 2002, 2003]);
    assert!(clock.pass(Tid::from_parts(5000, 1023).unwrap()));
    assert_eq!(clock.next(10).micros(), 5001);
    assert!(clock.pass(Tid::from_parts(4000, 0).unwrap()));
    assert_eq!(clock.next(10).micros(), 5002);
    // One that would bring it near its end is refused and changes nothing.
    for other in [Tid::parse("jzzzzzzzzzzzz").unwrap(), Tid::from_parts(1 << 53, 0).unwrap(), Tid::from_parts((1 << 54) - 1, 5).unwrap()] {
        assert!(!clock.pass(other));
    }
    assert_eq!([clock.next(10).micros(), clock.next(10).micros()], [5003, 5004]);
    // The last one that it takes, and there is room after it.
    let late = Tid::from_parts((1 << 53) - 1, 1023).unwrap();
    assert!(clock.pass(late));
    let (one, other) = (clock.next(10), clock.next(u64::MAX));
    assert!(late < one && one < other);
}

/// `rev_after` against the way that the server had before it: a clock of the last rev's own, which passes that and then gives the next.
#[test]
fn the_next_rev_is_the_one_of_a_clock() {
    let by_clock = |last: Tid, now: Tid| {
        if last < now {
            return Some(now);
        }
        let mut own = TidClock::new((last.as_u64() % 1024) as u16);
        own.pass(last).then(|| own.next(0))
    };
    let late = 1u64 << 63;
    let mut numbers = vec![0, 1, 1023, 1024, 1025, 2047, 2048, 1_766_000_000_000_000 * 1024 + 7, u64::MAX - 1, u64::MAX];
    numbers.extend([late - 1025, late - 1024, late - 1023, late - 1, late, late + 1, late + 1024]);
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    for shift in (0..64).cycle().take(1000) {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        numbers.push(state >> shift);
    }
    let (mut nows, mut nexts, mut nones) = (0, 0, 0);
    for &last in &numbers {
        for &now in &numbers {
            let (last, now) = (Tid::from_u64(last), Tid::from_u64(now));
            let rev = rev_after(last, now);
            assert!(rev == by_clock(last, now), "{} {}", last.as_u64(), now.as_u64());
            match rev {
                Some(rev) => {
                    assert!(last < rev && last.to_text() < rev.to_text());
                    if rev == now { nows += 1 } else { nexts += 1 }
                }
                None => {
                    assert!(last.as_u64() >= late && now <= last);
                    nones += 1;
                }
            }
        }
    }
    println!("{nows} times the clock's, {nexts} times the one after the last, {nones} times none");
    assert!(nows > 0 && nexts > 0 && nones > 0);
}

/// No check takes more than half a second for a megabyte, in a debug build on a busy machine. A client can send such a text in one record.
///
/// It is a limit and no ratio: with quadratic time in the count of a language's variants, a megabyte takes 3.5 s and a tenth of it 0.12 s, which is
/// a ratio of 29, while the right code can have one of 40 and more if something else runs beside it. It takes 13 to 50 ms.
#[test]
fn long_texts_take_no_longer_than_their_length() {
    let numbered = |start: &str, each: fn(usize) -> String| -> Box<dyn Fn(usize) -> String> {
        let start = start.to_string();
        Box::new(move |size| {
            let mut text = start.clone();
            let mut i = 0;
            while text.len() < size {
                text.push_str(&each(i));
                i += 1;
            }
            text
        })
    };
    // Five letters that no other number has
    fn letters(mut n: usize) -> String {
        (0..5).map(|_| { let c = b'a' + (n % 26) as u8; n /= 26; c as char }).collect()
    }
    let texts: Vec<Box<dyn Fn(usize) -> String>> = vec![
        numbered("en", |i| format!("-{}", letters(i))),
        numbered("en", |i| format!("-{}-{}", letters(i), letters(i).to_uppercase())),
        numbered("en-a", |i| format!("-{}", letters(i))),
        numbered("x", |i| format!("-{}", letters(i))),
        numbered("en", |i| format!("-{}-bb", (b'a' + (i % 23) as u8) as char)),
        numbered("a", |i| format!(".{}", letters(i))),
        numbered("did:web:a", |_| ":a%41".into()),
        numbered("at://did:plc:abc/a.b.c/d#", |_| "/%E2%82%AC".into()),
        numbered("at://a.b/", |i| format!("{}.", letters(i))),
        numbered("https://a", |_| "/%\u{a1}\u{2027}".into()),
        numbered("a:", |_| "\u{e000}".into()),
        numbered("2024-01-01T00:00:00.", |_| "1".into()),
        numbered("z", |_| "2".into()),
        numbered("b", |_| "a".into()),
        numbered("Q", |_| "m".into()),
    ];
    let formats = ["at-identifier", "at-uri", "cid", "datetime", "did", "handle", "language", "nsid", "record-key", "space-ref", "tid", "uri"];
    let time = |format: &str, text: &str| (0..3).map(|_| { let start = std::time::Instant::now(); check(format, text.as_bytes()); start.elapsed() }).min().unwrap();
    let mut slowest = std::time::Duration::ZERO;
    for make in &texts {
        let long = make(1_000_000);
        for format in formats {
            let ten = time(format, &long);
            assert!(ten < std::time::Duration::from_millis(500), "{format} takes {ten:?} for {}..", &long[..20]);
            slowest = slowest.max(ten);
        }
    }
    println!("a megabyte takes at most {slowest:?} in {} formats", formats.len());
}
