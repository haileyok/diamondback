//! Records whose JSON is easy to get wrong. What we send has to be what the CID stands for: vectors/data/json-gaps.tsv.

use cbor::{Cid, Codec, Limits, encode};
use json::{cbor_to_json, check, parse_body, to_value};

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len() / 2).map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap()).collect()
}

#[test]
fn we_send_what_the_cid_stands_for() {
    let path = std::env::var("VECTORS").unwrap() + "/json-gaps.tsv";
    let (mut same, mut other, mut unreadable) = (0, 0, 0);
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let [name, source, stored, cid, verdict, theirs, right] = line.split('\t').collect::<Vec<_>>()[..] else { panic!("{line}") };
        let (source, stored, theirs, right) = (unhex(source), unhex(stored), unhex(theirs), unhex(right));
        let json = parse_body(&source, &Limits { depth: 260, items: 1 << 19 }).unwrap();
        assert!(check(&json, 257).is_ok(), "{name}");
        let mut bytes = Vec::new();
        encode(&to_value(&json).ok().unwrap(), &mut bytes);
        // Two keys are the same here once U+FFFD replaces halves of pairs. We merge them as we read them, and refuse CBOR that has both.
        if name == "keys that are the same without halves" {
            assert!(cbor_to_json(&stored, &mut Vec::new()).is_err());
            assert_eq!(bytes, unhex("a163efbfbd02"));
        } else {
            assert_eq!(bytes, stored, "{name}");
            assert_eq!(Cid::of(Codec::DagCbor, &bytes).to_text(), cid, "{name}");
        }
        let mut ours = Vec::new();
        assert!(cbor_to_json(&bytes, &mut ours).is_ok(), "{name}");
        assert_eq!(String::from_utf8(ours).unwrap(), String::from_utf8(right.clone()).unwrap(), "{name}");
        match verdict {
            "no" => unreadable += 1,
            _ if theirs == right => same += 1,
            _ => other += 1,
        }
    }
    println!("{} records sent as what their CIDs stand for", same + other + unreadable);
    assert_eq!((same, other, unreadable), (5, 5, 2));
}

/// CBOR that isn't canonical, or that atproto has no value for.
#[test]
fn cbor_that_we_refuse() {
    for (bytes, _why) in [
        ("a26162016161 02", "keys out of order"),
        ("a16161f7", "undefined"),
        ("a16161fa3fc00000", "a float of 32 bits"),
        ("a1616161ff", "a text that isn't UTF-8"),
        ("a2616101616102", "a key twice"),
        ("a16161fb7ff8000000000000", "NaN"),
        ("a161611801", "an integer in more bytes than necessary"),
    ] {
        assert!(cbor_to_json(&unhex(&bytes.replace(' ', "")), &mut Vec::new()).is_err(), "{bytes}");
    }
}

/// JavaScript has no such number. Here one that an imported repo has is sent with all its digits.
#[test]
fn integers_that_javascript_lacks() {
    for (bytes, right) in [
        ("a161611b0020000000000001", r#"{"a":9007199254740993}"#),
        ("a161611b7fffffffffffffff", r#"{"a":9223372036854775807}"#),
        ("a161613b7fffffffffffffff", r#"{"a":-9223372036854775808}"#),
    ] {
        let mut out = Vec::new();
        assert!(cbor_to_json(&unhex(bytes), &mut out).is_ok());
        assert_eq!(String::from_utf8(out).unwrap(), right);
    }
    assert!(cbor_to_json(&unhex("a161611b8000000000000000"), &mut Vec::new()).is_err());
}
