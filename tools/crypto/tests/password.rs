//! password against vectors/crypto/reference-scrypt.txt, which the reference's own code made.

use hash::sha256;
use password::{hash_password, verify_password};

#[path = "common/mod.rs"]
mod common;
use common::{hex, lines, unhex};

fn first_16(bytes: &[u8]) -> [u8; 16] {
    bytes[..16].try_into().unwrap()
}

#[test]
fn as_the_reference_does() {
    let mut counts = std::collections::BTreeMap::new();
    for line in lines("reference-scrypt.txt") {
        let words: Vec<&str> = line.split(' ').collect();
        let bytes = |i: usize| unhex(words[i]);
        let kind = match words[0] {
            "hash" => {
                assert_eq!(hash_password(&bytes(1), &first_16(&bytes(2))), words[3], "{line}");
                "hash"
            }
            "verify" => {
                let stored = String::from_utf8(bytes(2)).unwrap();
                let verdict = match words[3] {
                    "1" => true,
                    "0" => false,
                    other => panic!("no verdict: {other}"),
                };
                assert_eq!(verify_password(&bytes(1), &stored), verdict, "{stored:?}: {line}");
                if verdict { "accepted" } else { "refused" }
            }
            "app" => {
                assert_eq!(hash_password(&bytes(2), &first_16(&sha256(&bytes(1)))), words[3], "{line}");
                "app"
            }
            other => panic!("unknown kind {other}"),
        };
        *counts.entry(kind).or_insert(0) += 1;
    }
    println!("{counts:?}");
    assert_eq!(counts, [("hash", 11), ("accepted", 27), ("refused", 77), ("app", 2)].into());
}

#[test]
fn one_wrong_digit() {
    let stored = hash_password(b"hunter2", &[7; 16]);
    assert!(verify_password(b"hunter2", &stored));
    // The salt's first and last digits, and the hash's.
    for at in [0, 31, 33, 160] {
        let mut wrong = stored.clone().into_bytes();
        wrong[at] = if wrong[at] == b'0' { b'1' } else { b'0' };
        assert!(!verify_password(b"hunter2", &String::from_utf8(wrong).unwrap()), "{at}");
    }
    assert_eq!(hex(&[7; 16]) + ":", stored[..33]);
}
