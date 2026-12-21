//! SHA-256, SHA-1, HMAC and PBKDF2 against vectors/crypto/hash.txt, whose lines come from the standards and from Go.

use hash::{HmacKey, Sha256, hmac_sha256, pbkdf2_sha256, sha1, sha256};

#[path = "common/mod.rs"]
mod common;
use common::{hex, lines, unhex};

#[path = "tag.rs"]
mod tag;

#[test]
fn vectors() {
    let mut counts = std::collections::BTreeMap::new();
    for line in lines("hash.txt") {
        let words: Vec<&str> = line.split(' ').collect();
        let bytes = |i: usize| unhex(words[i]);
        match words[0] {
            "sha256" => {
                assert_eq!(hex(&sha256(&bytes(1))), words[2], "{line:.100}");
                // The same in pieces, cut wherever this comes to.
                let (message, mut hash, mut at) = (bytes(1), Sha256::new(), 0);
                let mut step = 1;
                while at < message.len() {
                    let end = message.len().min(at + step);
                    hash.update(&message[at..end]);
                    (at, step) = (end, step * 7 % 131);
                }
                assert_eq!(hex(&hash.finish()), words[2], "in pieces: {line:.100}");
            }
            "sha1" => assert_eq!(hex(&sha1(&bytes(1))), words[2], "{line:.100}"),
            "hmac" => {
                assert_eq!(hex(&hmac_sha256(&bytes(1), &bytes(2))), words[3], "{line:.100}");
                assert_eq!(hex(&HmacKey::new(&bytes(1)).mac(&bytes(2))), words[3], "{line:.100}");
            }
            // RFC 4231's fifth case, which cuts its tag to 16 bytes.
            "hmac16" => assert_eq!(hex(&hmac_sha256(&bytes(1), &bytes(2))[..16]), words[3]),
            "pbkdf2" => {
                let mut out = vec![0; words[4].len() / 2];
                pbkdf2_sha256(&bytes(1), &bytes(2), words[3].parse().unwrap(), &mut out);
                assert_eq!(hex(&out), words[4], "{line:.100}");
            }
            "zeros" => {
                let message = vec![0; words[1].parse().unwrap()];
                assert_eq!(hex(&sha256(&message)), words[2]);
                assert_eq!(hex(&sha1(&message)), words[3]);
                let mut hash = Sha256::new();
                message.chunks(1 << 20 | 1).for_each(|piece| hash.update(piece));
                assert_eq!(hex(&hash.finish()), words[2]);
            }
            other => panic!("unknown kind {other}"),
        }
        *counts.entry(words[0].to_string()).or_insert(0) += 1;
    }
    println!("{counts:?}");
    assert!(["sha256", "sha1", "hmac", "hmac16", "pbkdf2", "zeros"].iter().all(|kind| counts.contains_key(*kind)));
}

/// As its comment says. The RFC wants at least one round.
#[test]
fn no_rounds_count_as_one() {
    let mut out = [[0; 40]; 2];
    pbkdf2_sha256(b"password", b"salt", 0, &mut out[0]);
    pbkdf2_sha256(b"password", b"salt", 1, &mut out[1]);
    assert_eq!(out[0], out[1]);
}

#[test]
fn a_million_letters() {
    let mut hash = Sha256::new();
    for _ in 0..1000 {
        hash.update(&[b'a'; 1000]);
    }
    assert_eq!(hex(&hash.finish()), "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
}
