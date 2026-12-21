//! The json crate against V8's JSON.parse, body-parser and the reference's lex-json and lex-cbor.
use cbor::{Limits, Value, decode, encode};
use json::*;
use std::fs;

fn lines(name: &str) -> Vec<Vec<String>> {
    let path = format!("{}/{name}", std::env::var("VECTORS").expect("VECTORS names the folder vectors/data"));
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    text.lines().map(|line| line.split('\t').map(String::from).collect()).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len() / 2).map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap()).collect()
}

fn show(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).chars().take(300).collect()
}

const WIDE: Limits = Limits { depth: 1000, items: 1 << 20 };

fn written(json: &Json) -> Vec<u8> {
    let mut out = Vec::new();
    write(json, &mut out);
    out
}

/// The CBOR by both ways, which have to agree, and to leave alone what is there already.
fn stored(json: &Json) -> Result<Vec<u8>, JsonError> {
    let mut out = b"before".to_vec();
    let result = to_cbor(json, &mut out);
    let bytes = out.strip_prefix(b"before").expect("what was there").to_vec();
    match (result, to_value(json)) {
        (Ok(()), Ok(value)) => {
            let mut other = Vec::new();
            encode(&value, &mut other);
            assert_eq!(bytes, other);
            Ok(bytes)
        }
        (Err(error), Err(other)) => {
            assert!(bytes.is_empty() && error.message(&[]) == other.message(&[]));
            Err(error)
        }
        (ours, other) => panic!("to_cbor {:?}, to_value {:?}", ours.is_ok(), other.is_ok()),
    }
}

/// JSON.stringify's text with U+FFFD for each escaped half of a pair, since a message or a key can't hold one here.
fn without_halves(text: &[u8]) -> Vec<u8> {
    let mut text = String::from_utf8(text.to_vec()).unwrap();
    while let Some(at) = text.find("\\ud") {
        text.replace_range(at..at + 6, "\u{fffd}");
    }
    text.into_bytes()
}

fn compare(what: &str, name: &str, source: &[u8], ours: Result<Json, String>, verdict: &str, theirs: &[u8], wrong: &mut Vec<String>) {
    let (our_verdict, our_text) = match &ours {
        Ok(json) => ("ok", written(json)),
        Err(error) => ("no", error.clone().into_bytes()),
    };
    // Keys that are the same once U+FFFD replaces half of a pair, which `keys_with_halves` tests
    if our_verdict == "ok" && verdict == "ok" && our_text != theirs && has_half_in_key(theirs) {
        return;
    }
    let same = our_text == theirs || (verdict == "no" && our_text == without_message_halves(theirs));
    if our_verdict != verdict || !same {
        wrong.push(format!("{what} {name}: {:?}\n   ours   {our_verdict} {:?}\n   theirs {verdict} {:?}", show(source), show(&our_text), show(theirs)));
    }
}

fn has_half_in_key(text: &[u8]) -> bool {
    let text = String::from_utf8_lossy(text);
    text.match_indices("\\ud").any(|(at, _)| {
        let rest = text[at..].replace("\\\\", "").replace("\\\"", "");
        rest.find('"').is_some_and(|end| rest[end + 1..].trim_start().starts_with(':'))
    })
}

/// We keep U+FEFF at the start of a text or key in CBOR, as the CID stands for it. The vectors' JSON has none there.
fn without_leading_marks(text: &[u8]) -> Vec<u8> {
    String::from_utf8_lossy(text).replace("\"\u{feff}", "\"").into_bytes()
}

/// Node writes the halves in a message as U+FFFD already.
fn without_message_halves(text: &[u8]) -> Vec<u8> {
    String::from_utf8_lossy(text).into_owned().into_bytes()
}

#[test]
fn as_javascript_parses() {
    let mut wrong = Vec::new();
    let mut count = [0; 4];
    let lines = lines("json-parse.tsv");
    for line in &lines {
        let source = unhex(&line[1]);
        count[(line[2] == "ok") as usize] += 1;
        count[2 + (line[4] == "ok") as usize] += 1;
        compare("parse", &line[0], &source, parse(&source, &WIDE).map_err(|e| e.message(&source)), &line[2], &unhex(&line[3]), &mut wrong);
        compare("body", &line[0], &source, parse_body(&source, &WIDE), &line[4], &unhex(&line[5]), &mut wrong);
    }
    println!("{} documents: JSON.parse takes {} and refuses {}, body-parser takes {} and refuses {}; {} wrong", lines.len(), count[1], count[0], count[3], count[2], wrong.len());
    assert!(wrong.is_empty(), "{}", wrong[..wrong.len().min(25)].join("\n"));
}

#[test]
fn json_test_suite() {
    let (mut yes, mut no, mut either) = (0, 0, 0);
    for line in lines("json-parse.tsv") {
        let parsed = parse(&unhex(&line[1]), &WIDE).is_ok();
        if line[0].starts_with("y_") {
            assert!(parsed, "{}", line[0]);
            yes += 1;
        } else if line[0].starts_with("n_") {
            assert!(!parsed, "{}", line[0]);
            no += 1;
        } else if line[0].starts_with("i_") {
            either += 1;
        }
    }
    println!("JSONTestSuite: {yes} to accept, {no} to refuse, {either} up to the parser");
    assert!(yes > 80 && no > 150);
}

#[test]
fn as_the_reference_checks_and_stores() {
    let (mut wrong, mut good, mut bad, mut merged) = (Vec::new(), 0, 0, 0);
    let lines = lines("json-strict.tsv");
    for line in &lines {
        let source = match line[0].strip_prefix("zeros-") {
            Some(count) => format!("[{}0]", "0,".repeat(count.parse::<usize>().unwrap() - 1)).into_bytes(),
            None => unhex(&line[0]),
        };
        let json = parse(&source, &WIDE).unwrap_or_else(|_| panic!("{}", show(&source)));
        for (i, depth) in [0, 3, 256].into_iter().enumerate() {
            let (verdict, theirs) = (line[1 + 2 * i].as_str(), &line[2 + 2 * i]);
            match (check(&json, depth), verdict) {
                (Ok(()), "ok") => {
                    let bytes = stored(&json).unwrap_or_else(|e| panic!("{}: {}", show(&source), e.message(&source)));
                    if theirs != "long" && bytes != unhex(theirs) && decode(&unhex(theirs), &WIDE).is_ok() {
                        wrong.push(format!("{:?}: encodes otherwise", show(&source)));
                    }
                    good += 1;
                }
                (Err(error), "no") if error.message(&source).into_bytes() == unhex(theirs) => {
                    let _ = stored(&json);
                    bad += 1;
                }
                // Two keys may have become one, which `keys_with_halves` tests, and another error may be the first.
                _ if has_half_in_key(&source) => merged += 1,
                (ours, _) => wrong.push(format!(
                    "{:?} at {depth}\n   ours   {:?}\n   theirs {verdict} {:?}",
                    show(&source), ours.err().map(|e| e.message(&source)), show(&if theirs == "long" { vec![] } else { unhex(theirs) })
                )),
            }
        }
    }
    println!("{} documents at 3 depths: {good} stored as the same CBOR, {bad} refused with the same message, {merged} with keys that we merge, {} wrong", lines.len(), wrong.len());
    assert!(wrong.is_empty(), "{}", wrong[..wrong.len().min(25)].join("\n"));
}

/// A record in a body, at the limits of depth and size.
#[test]
fn bodies_at_the_limits() {
    // What the codec's `Limits::RECORD` is to be
    let limits = Limits { depth: 260, items: 1 << 19 };
    let (mut good, mut bad) = (0, 0);
    for line in lines("json-bodies.tsv") {
        let depth: usize = line[1].parse().unwrap();
        let body = match line[0].strip_prefix("zeros ").map(|counts| counts.split(' ').map(|n| "0,".repeat(n.parse().unwrap()))) {
            Some(mut zeros) => {
                let mut next = || zeros.next().unwrap().trim_end_matches(',').to_string();
                let record = format!("{{\"a\":[{}],\"b\":[{}]}}", next(), next());
                if depth == 1 { format!("{{\"record\":{record}}}") } else { format!("{{\"writes\":[{{\"value\":{record}}}]}}") }.into_bytes()
            }
            None if line[2].is_empty() => {
                let count: usize = line[0].strip_prefix("members ").unwrap().parse().unwrap();
                let record = format!("{{{}}}", (0..count).map(|i| format!("\"k{i}\":0")).collect::<Vec<_>>().join(","));
                if depth == 1 { format!("{{\"record\":{record}}}") } else { format!("{{\"writes\":[{{\"value\":{record}}}]}}") }.into_bytes()
            }
            None => unhex(&line[2]),
        };
        let ours = parse_body(&body, &limits).and_then(|json| check(&json, 256 + depth).map(|_| json).map_err(|e| e.message(&body)));
        match (ours, line[3].as_str()) {
            (Ok(json), "ok") => {
                let Json::Object(members) = &json else { panic!() };
                let record = match &members[0].1 {
                    Json::Array(writes) => writes[0].get("value").unwrap(),
                    record => record,
                };
                let bytes = stored(record).ok().unwrap();
                assert!(line[4] == "long" || bytes == unhex(&line[4]), "{}", line[0]);
                assert!(decode(&bytes, &limits).is_ok() && cbor_to_json(&bytes, &mut Vec::new()).is_ok(), "{}: can't read it back", line[0]);
                good += 1;
            }
            (Err(message), "no") if message.as_bytes() == unhex(&line[4]) => bad += 1,
            (ours, _) => panic!("{}: ours {:?}, theirs {} {:?}", line[0], ours.err(), line[3], show(&unhex(&line[4]))),
        }
    }
    println!("{good} bodies at the limits stored as the same CBOR, {bad} refused with the same message");
}

#[test]
fn cbor_as_the_reference_sends_it() {
    let (mut wrong, mut count, mut floats, mut unreadable) = (Vec::new(), 0, 0, 0);
    for line in lines("json-cbor.tsv").iter().chain(&lines("cbor-atmos.tsv")) {
        let bytes = unhex(&line[0]);
        let mut out = b"before".to_vec();
        let result = cbor_to_json(&bytes, &mut out);
        if line[1] == "no" {
            // Two keys are the same, so it isn't DAG-CBOR.
            assert!(result.is_err() && decode(&bytes, &WIDE).is_err());
            unreadable += 1;
            continue;
        }
        let expected = unhex(&line[2]);
        if result.is_err() || out.strip_prefix(b"before").map(without_leading_marks).as_ref() != Some(&expected) {
            wrong.push(format!("{}\n   ours   {:?}\n   theirs {:?}", line[0], show(&out), show(&expected)));
        }
        match decode(&bytes, &WIDE) {
            Ok(value) => {
                let mut again = Vec::new();
                write_value(&value, &mut again);
                assert_eq!(again, out[6..]);
            }
            Err(_) => floats += 1,
        }
        count += 1;
    }
    println!("{count} values from CBOR to the same JSON ({floats} with floats, which only cbor_to_json takes), {unreadable} refused, as they have a key twice, {} wrong", wrong.len());
    assert!(wrong.is_empty(), "{}", wrong[..wrong.len().min(25)].join("\n"));
}

/// JSON.stringify, a character at a time
fn quoted(text: &str) -> Vec<u8> {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{c}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            '\0'..='\x1f' => out.push_str(&format!("\\u{:04x}", c as u32)),
            _ => out.push(c),
        }
    }
    (out + "\"").into_bytes()
}

/// Texts are looked through sixteen bytes at a time. So this puts each character that needs care, or doesn't, at each place of
/// texts of each length, with more behind the text and with nothing.
#[test]
fn every_place_in_a_text() {
    let characters = ["\0", "\n", "\x1f", " ", "!", "\"", "#", "[", "\\", "]", "~", "\x7f", "\u{80}", "é", "하", "\u{d7ff}", "\u{e000}", "👩"];
    let mut count = 0;
    for length in 0..40 {
        for place in 0..=length {
            for (one, other) in characters.iter().flat_map(|one| ["", "\"", "é"].map(|other| (*one, other))) {
                let text = format!("{}{one}{}{other}", "a".repeat(place), "b".repeat(length - place));
                let expected = quoted(&text);
                let mut out = Vec::new();
                write_text(text.as_bytes(), &mut out);
                assert_eq!(out, expected);

                let mut bytes = Vec::new();
                encode(&Value::Array(vec![Value::Text(text.clone()), Value::Text("\u{1}".repeat(20))]), &mut bytes);
                let sent = [b"[", &expected[..], b",\"", "\\u0001".repeat(20).as_bytes(), b"\"]"].concat();
                out.clear();
                assert!(cbor_to_json(&bytes, &mut out).is_ok() && out == sent);
                assert!(matches!(parse(&sent, &WIDE), Ok(Json::Array(values)) if values[0] == Json::Text(text.clone())));
                bytes.clear();
                encode(&Value::Text(text.clone()), &mut bytes);
                out.clear();
                assert!(cbor_to_json(&bytes, &mut out).is_ok() && out == expected);
                assert!(matches!(parse(&expected, &WIDE), Ok(Json::Text(it)) if it == text));

                // A byte that is no character, in the same place
                let at = bytes.len() - text.len() + place;
                bytes[at] = 0xff;
                assert!(cbor_to_json(&bytes, &mut Vec::new()).is_err());
                count += 1;
            }
            // Half of a pair stays what it is, and a control character isn't taken.
            let half = [&b"a".repeat(place)[..], b"\xed\xb8\x80", &b"b".repeat(length - place)].concat();
            let mut out = Vec::new();
            write_text(&half, &mut out);
            assert_eq!(out, format!("\"{}\\ude00{}\"", "a".repeat(place), "b".repeat(length - place)).into_bytes());
            assert!(matches!(parse(&out, &WIDE), Ok(Json::Surrogates(it)) if it == half));
            for c in ["\0", "\n", "\x1f"] {
                let wrong = format!("\"{}{c}{}\"", "a".repeat(place), "b".repeat(length - place));
                assert!(matches!(parse(wrong.as_bytes(), &WIDE), Err(JsonError::Syntax(Syntax::ControlCharacter, at)) if at == place + 1));
            }
        }
    }
    println!("{count} texts written, sent and read as they should be");
}

fn object(json: &Json) -> Vec<(&str, String)> {
    let Json::Object(members) = json else { panic!() };
    members.iter().map(|(key, value)| (key.as_str(), String::from_utf8(written(value)).unwrap())).collect()
}

fn read(text: &str) -> Json {
    parse(text.as_bytes(), &WIDE).ok().unwrap()
}

/// U+FFFD replaces half of a pair in a key before keys are compared, so no object has a key twice and no map can.
#[test]
fn keys_with_halves() {
    let json = read(r#"{"\ud83d":1,"\ufffd":2}"#);
    assert_eq!(object(&json), [("\u{fffd}", "2".to_string())]);
    let json = read("{\"\\ud83d\":1,\"\\ude00\":2,\"a\":3,\"\u{fffd}\":4}");
    assert_eq!(object(&json), [("\u{fffd}", "4".to_string()), ("a", "3".to_string())]);
    let json = read(r#"{"x":[{"\ud83d":{"\ud801":1,"\ud802":2},"\ude00":{"b":1,"\udfff":2,"\udffe":3}}]}"#);
    assert_eq!(String::from_utf8(written(&json)).unwrap(), "{\"x\":[{\"\u{fffd}\":{\"b\":1,\"\u{fffd}\":3}}]}");
    assert!(decode(&stored(&json).ok().unwrap(), &WIDE).is_ok());
    // A pair isn't two halves.
    let json = read(r#"{"\ud83d\ude00":1,"\ud83d":2,"\ude00\ud83d":3}"#);
    assert_eq!(object(&json).iter().map(|it| it.0).collect::<Vec<_>>(), ["\u{1f600}", "\u{fffd}", "\u{fffd}\u{fffd}"]);
    // Neither takes what `parse` never gives.
    let twice = |place: usize| {
        let mut members: Vec<(String, Json)> = (0..40).map(|i| (format!("k{i}"), Json::Null)).collect();
        members[place].0 = "k7".into();
        Json::Object(vec![("a".into(), Json::Bool(true)), ("b".into(), Json::Object(members))])
    };
    assert!(stored(&twice(7)).is_ok());
    assert!([0, 6, 8, 39].iter().all(|&place| stored(&twice(place)).is_err_and(|e| e.message(&[]) == "Duplicate object key")));
}

#[test]
fn members_and_texts() {
    let json = read(r#"{"a":1,"b":"two","c":"\ud83d","d":["x"]}"#);
    assert!(matches!(json.get("a"), Some(Json::Number(one)) if one == "1"));
    assert_eq!(json.get("b").and_then(Json::text), Some("two"));
    assert!(json.get("").is_none() && json.get("ab").is_none() && read("[1]").get("0").is_none() && Json::Null.get("a").is_none());
    // Only a whole text, and neither a number nor half of a pair
    assert!(json.text().is_none() && ["a", "c", "d"].iter().all(|key| json.get(key).unwrap().text().is_none()));
}

/// Two members with one key, at any two places, are one at the first place with the last value. Up to sixteen keys are compared each with each, and
/// more are sorted first, so there each pair is next to each other at another place.
#[test]
fn one_key_twice() {
    for count in [2, 3, 15, 16, 17, 18, 41] {
        for second in 0..count {
            for first in 0..second {
                let key = |i: usize| format!("k{:02}", count - if i == second { first } else { i });
                let text: Vec<String> = (0..count).map(|i| format!("{:?}:{i}", key(i))).collect();
                let json = read(&format!("{{{}}}", text.join(",")));
                let ours: Vec<(String, String)> = object(&json).into_iter().map(|(key, value)| (key.to_string(), value)).collect();
                let right = (0..count).filter(|&i| i != second).map(|i| (key(i), if i == first { second } else { i }.to_string()));
                assert_eq!(ours, right.collect::<Vec<_>>(), "{first} and {second} of {count}");
            }
        }
    }
}

/// `text.slice(0, count)`
#[test]
fn first_units_of_a_text() {
    let text = "a\u{e9}\u{20ac}\u{1f600}b";
    let whole = text.as_bytes();
    for (count, expected) in [
        (0, &b""[..]),
        (1, b"a"),
        (2, "a\u{e9}".as_bytes()),
        (3, "a\u{e9}\u{20ac}".as_bytes()),
        (4, b"a\xc3\xa9\xe2\x82\xac\xed\xa0\xbd"),
        (5, "a\u{e9}\u{20ac}\u{1f600}".as_bytes()),
        (6, whole),
        (7, whole),
        (usize::MAX, whole),
    ] {
        assert_eq!(first_units(whole, count), expected, "{count}");
    }
    assert_eq!(first_units(b"\xed\xb8\x80x", 1), b"\xed\xb8\x80");
}

/// An object with one of the three keys that is not what the key says. `check` refuses it before anything is stored, and both ways to
/// store say the same about it if nobody asked `check`.
#[test]
fn neither_way_stores_a_wrong_object() {
    for (text, expected) in [
        (r#"{"$link":"x"}"#, "Invalid $link object"),
        (r#"{"$bytes":1}"#, "Invalid $bytes object"),
        (r#"[{"$bytes":"AA==","a":1}]"#, "Invalid $bytes object"),
        (r#"{"a":{"$type":5}}"#, "Invalid $type property (number)"),
        (r#"{"$type":""}"#, "Empty $type property"),
        (r#"{"$type":"blob"}"#, "Invalid blob object"),
    ] {
        let json = read(text);
        assert!(check(&json, 100).is_err_and(|e| e.message(&[]) == expected), "{text}");
        assert!(stored(&json).is_err_and(|e| e.message(&[]) == expected), "{text}");
    }
}

/// The type of a blob has to have a slash, also beside half of a pair.
#[test]
fn types_of_blobs() {
    let cid = "bafkreihdwdcefgh4dqkjv67uzcmw7ojee6xedzdetojuzjevtenxquvyku";
    for (mime, is_fine) in [("a/b", true), ("ab", false), ("/", true), ("", false), (r"\ud83d", false), (r"a/\ud83d", true), (r"\ud83d/", true)] {
        let json = read(&format!(r#"{{"$type":"blob","mimeType":"{mime}","ref":{{"$link":"{cid}"}},"size":1}}"#));
        assert_eq!(check(&json, 100).is_ok(), is_fine, "{mime}");
    }
}

#[test]
fn halves_are_kept_and_sent_back() {
    for text in [r#""\ud83d""#, r#""a\ude00b""#, r#"["\ude00\ud83d"]"#] {
        assert_eq!(String::from_utf8(written(&read(text))).unwrap(), text);
    }
    assert!(matches!(read(r#""\ud83dx""#), Json::Surrogates(bytes) if bytes == b"\xed\xa0\xbdx"));
    assert!(matches!(read(r#""\ud83d\ude00""#), Json::Text(text) if text == "\u{1f600}"));
    assert!(matches!(to_value(&read(r#""a\ud83d""#)), Ok(Value::Text(text)) if text == "a\u{fffd}"));
}

/// `String(Number(text))` of a text that is no number
#[test]
fn numbers_that_are_none() {
    for text in ["x", "1.5.3", "--1", "1e", "NaN"] {
        assert_eq!((number_text(text).as_str(), integer(text), is_whole(text)), ("NaN", None, false), "{text}");
    }
}

/// `Number.isSafeInteger` for the integers, and `Number.isInteger` for the rest: a fraction is no integer, and `-0.0` is 0.
#[test]
fn numbers_that_are_integers() {
    for (text, expected) in [
        ("0.0", 0),
        ("-0", 0),
        ("-0.0", 0),
        ("1e-999", 0),
        ("-1e-999", 0),
        ("1.0", 1),
        ("-1.0", -1),
        ("1e3", 1000),
        ("1500e-2", 15),
        ("9007199254740990.9", MAX_SAFE),
        ("9007199254740991.0", MAX_SAFE),
        ("9007199254740991.4", MAX_SAFE),
        ("-9007199254740991.0", -MAX_SAFE),
    ] {
        assert_eq!((integer(text), is_whole(text)), (Some(expected), true), "{text}");
    }
    for text in ["0.5", "-0.5", "5e-324", "0.1", "1.5", "-1.5", "15e-1", "123456789012345.5", "4503599627370495.5", "-4503599627370495.5", "1e999", "-1e999", "NaN"] {
        assert_eq!((integer(text), is_whole(text)), (None, false), "{text}");
    }
    for text in ["9007199254740992", "9007199254740993", "-9007199254740992", "9223372036854775807", "9223372036854775808", "-9223372036854775808", "18446744073709551616", "1e300"] {
        assert_eq!((integer(text), is_whole(text)), (None, true), "{text}");
    }
}

#[test]
fn limits() {
    let limits = Limits { depth: 2, items: 3 };
    // Two containers, and a blob in the inner one
    assert!(parse(b"[[1,2]]", &limits).is_ok());
    let deep = Limits { depth: 2, items: 30 };
    assert!(matches!(parse(b"[[[[[]]]]]", &deep), Err(JsonError::TooDeep)));
    assert!(matches!(parse_body(b"[[[[[]]]]]", &deep), Err(message) if message == "Input is too deeply nested"));
    assert!(matches!(parse(b"[1,2,3,4]", &limits), Err(JsonError::TooMany)));
    assert!(matches!(parse(br#"{"a":1,"b":{"c":1,"d":2}}"#, &limits), Err(JsonError::TooMany)));
    // Exactly as many as there may be. A member is one, a repeated one too.
    for body in ["[1,2,3]", "[[1,2]]", r#"{"a":1,"b":2,"c":3}"#, r#"{"a":1,"a":2,"a":3}"#, r#"{"a":[1],"b":2}"#, r#"[{"a":{}}, 1]"#] {
        assert!(parse(body.as_bytes(), &limits).is_ok(), "{body}");
        assert!(matches!(parse(body.as_bytes(), &Limits { depth: 2, items: 2 }), Err(JsonError::TooMany)), "{body}");
    }
    // What V8 takes and we don't
    assert!(matches!(parse(&b"[".repeat(100_000), &WIDE), Err(JsonError::TooDeep)));
    assert!(matches!(parse(&b"[{\"\":".repeat(50_000), &WIDE), Err(JsonError::TooDeep)));
}

/// Containers in CBOR up to the limit and one more, in arrays and in maps
#[test]
fn cbor_at_the_limit() {
    let mut out = Vec::new();
    for (levels, is_fine) in [(259, true), (260, true), (261, false), (2000, false), (900_000, false)] {
        for (open, inside) in [(&b"\x81"[..], &b"\x00"[..]), (b"\xa1\x61\x61", b"\x00"), (b"\x81", b"\x80")] {
            let containers = if inside == b"\x80" { levels - 1 } else { levels };
            let bytes = [&open.repeat(containers), inside].concat();
            out.clear();
            assert_eq!(cbor_to_json(&bytes, &mut out).is_ok(), is_fine, "{levels} levels of {open:?}");
        }
    }
}

/// Everything that codec's list says isn't DAG-CBOR, but for finite floats, which imported records may have
#[test]
fn refuses_what_is_no_dag_cbor() {
    let path = format!("{}/../codec/refused.txt", std::env::var("VECTORS").unwrap());
    let Ok(text) = fs::read_to_string(&path) else { return println!("{path} isn't here") };
    let (mut refused, mut floats) = (0, 0);
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        let bytes = unhex(line.rsplit(' ').next().unwrap().trim_start_matches('x'));
        assert!(decode(&bytes, &Limits::RECORD).is_err(), "{line}");
        if cbor_to_json(&bytes, &mut Vec::new()).is_ok() {
            assert!(bytes.contains(&0xfb), "{line}");
            floats += 1;
        } else {
            refused += 1;
        }
    }
    println!("codec's list: {refused} refused, {floats} finite floats taken");
    assert!(refused > 900 && floats < 10);
}

/// No input makes it panic, where rustc checks every index and every sum.
#[test]
fn total_on_damage() {
    let mut seed = 1u64;
    let mut next = |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % below as u64) as usize
    };
    let (mut runs, mut taken) = (0, 0);
    for line in lines("json-cbor.tsv").iter().chain(&lines("json-parse.tsv")) {
        let is_cbor = line.len() == 3;
        let whole = unhex(if is_cbor { &line[0] } else { &line[1] });
        for _ in 0..40 {
            let mut bytes = whole.clone();
            for _ in 0..1 + next(3) {
                if bytes.is_empty() {
                    break;
                }
                let at = next(bytes.len());
                match next(3) {
                    0 => bytes[at] = next(256) as u8,
                    1 => bytes.truncate(at),
                    _ => drop(bytes.remove(at)),
                }
            }
            runs += 1;
            let mut out = Vec::new();
            if is_cbor {
                let ours = cbor_to_json(&bytes, &mut out);
                match decode(&bytes, &Limits { depth: 260, items: 1 << 20 }) {
                    Ok(value) => {
                        assert!(ours.is_ok());
                        let mut again = Vec::new();
                        write_value(&value, &mut again);
                        assert!(out == again);
                        taken += 1;
                    }
                    // Which error comes first can differ, and only this takes floats.
                    Err(error) => assert!(ours.is_err() || error == cbor::CborError::Unsupported),
                }
            } else {
                match parse_body(&bytes, &WIDE) {
                    Ok(json) => {
                        taken += 1;
                        assert!(stored(&json).is_ok() || check(&json, 256).is_err());
                        assert!(parse(&written(&json), &WIDE).is_ok_and(|again| written(&again) == written(&json)));
                    }
                    Err(message) => assert!(!message.is_empty()),
                }
            }
        }
    }
    println!("{runs} damaged documents, {taken} of them still good");
}
