//! curve against the reference's own code (noble), Go (atmos and crypto/ecdsa), RFC 6979 and atproto's fixtures.

use curve::{Curve, PreparedKey, PublicKey, SecretKey};
use hash::sha256;

#[path = "common/mod.rs"]
mod common;
use common::{hex, lines, unhex};

const K256_P: &str = "fffffffffffffffffffffffffffffffffffffffffffffffffffffffefffffc2f";
const K256_N: &str = "fffffffffffffffffffffffffffffffebaaedce6af48a03bbfd25e8cd0364141";
const P256_P: &str = "ffffffff00000001000000000000000000000000ffffffffffffffffffffffff";
const P256_N: &str = "ffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551";

fn curve(name: &str) -> Curve {
    match name {
        "k256" => Curve::K256,
        "p256" => Curve::P256,
        _ => panic!("unknown curve {name}"),
    }
}

fn fixed<const N: usize>(text: &str) -> [u8; N] {
    unhex(text).try_into().unwrap()
}

/// A big-endian number plus a small one, which may be negative.
fn plus(number: [u8; 32], small: i64) -> [u8; 32] {
    let (mut out, mut carry) = (number, small);
    for byte in out.iter_mut().rev() {
        let sum = i64::from(*byte) + carry;
        (*byte, carry) = (sum.rem_euclid(256) as u8, sum.div_euclid(256));
    }
    assert_eq!(carry, 0);
    out
}

/// noble signs as RFC 6979 says, so ours have to be the same bytes.
/// What the key says, which it says too with a table of its multiples.
fn malleable(key: &PublicKey, digest: &[u8; 32], signature: &[u8]) -> bool {
    let says = key.verify_malleable(digest, signature);
    let prepared = PreparedKey::new(key).unwrap();
    assert!(prepared.key() == key && prepared.verify_malleable(digest, signature) == says, "with a table it is {}", !says);
    says
}

#[test]
fn signs_as_the_reference_does() {
    let mut done = 0;
    for line in lines("reference-signatures.txt") {
        let words: Vec<&str> = line.split(' ').collect();
        let digest = sha256(&unhex(words[2]));
        let key = SecretKey::from_bytes(curve(words[0]), &fixed(words[1])).unwrap();
        let signature = key.sign(&digest);
        assert_eq!(hex(&signature), words[3], "{line}");
        let public = key.public();
        assert_eq!(hex(&public.to_compressed()), words[4], "{line}");
        assert_eq!(public.to_did_key(), words[5], "{line}");
        let again = PublicKey::from_did_key(words[5]).unwrap();
        assert!(again == public && again.curve() == key.curve() && key.to_bytes() == fixed(words[1]));
        assert!(public == PublicKey::from_compressed(key.curve(), &fixed(words[4])).unwrap());
        assert!(again.verify(&digest, &signature) && malleable(&again, &digest, &signature));
        done += 1;
    }
    println!("{done} signatures, the same bytes as the reference's");
    assert_eq!(done, 3000);
}

/// The first nonce isn't below the order here, so the second one has to be taken.
#[test]
fn tries_another_nonce() {
    let lines = lines("reference-retry.txt");
    let words: Vec<&str> = lines[0].split(' ').collect();
    let key = SecretKey::from_bytes(curve(words[0]), &fixed(words[1])).unwrap();
    assert_eq!(hex(&key.sign(&sha256(&unhex(words[2])))), words[3]);
    assert_eq!(key.public().to_did_key(), words[5]);
}

#[test]
fn verifies_what_go_signed() {
    let mut done = [0, 0];
    for line in lines("signed-by-go.txt") {
        let words: Vec<&str> = line.split(' ').collect();
        let digest = sha256(&unhex(words[2]));
        let public = PublicKey::from_compressed(curve(words[0]), &fixed(words[4])).unwrap();
        let signature: [u8; 64] = fixed(words[3]);
        assert!(public.verify(&digest, &signature), "{line}");
        assert_eq!(public.to_did_key(), words[5]);
        let mut other = digest;
        other[done[0] % 32] ^= 1 << (done[0] % 8);
        assert!(!public.verify(&other, &signature), "{line}");
        let mut other = signature;
        other[done[1] % 64] ^= 1 << (done[1] % 8);
        assert!(!public.verify(&digest, &other), "{line}");
        done[usize::from(words[0] == "p256")] += 1;
    }
    println!("{done:?} signatures of Go's (secp256k1, P-256)");
    assert_eq!(done, [2500, 2500]);
}

/// What the reference says of each signature, in its strict way and in the one that it uses for service tokens.
#[test]
fn agrees_with_the_reference() {
    let mut counts = std::collections::BTreeMap::new();
    for line in lines("reference-verdicts.txt") {
        let words: Vec<&str> = line.split(' ').collect();
        let public = PublicKey::from_did_key(words[1]).unwrap();
        let (digest, signature) = (sha256(&unhex(words[2])), unhex(words[3]));
        let strict = <&[u8; 64]>::try_from(signature.as_slice()).is_ok_and(|signature| public.verify(&digest, signature));
        assert_eq!(strict, words[4] == "1", "strict: {line}");
        assert_eq!(malleable(&public, &digest, &signature), words[5] == "1", "malleable: {line}");
        *counts.entry((strict, words[5] == "1")).or_insert(0) += 1;
    }
    println!("(strict, malleable): {counts:?}");
    assert_eq!(counts.len(), 4);
}

/// Digests at the edges of the order, an s that is just half of it, and sums that go through infinity or a doubling.
#[test]
fn agrees_on_chosen_digests() {
    let mut counts = std::collections::BTreeMap::new();
    for line in lines("reference-digests.txt") {
        let words: Vec<&str> = line.split(' ').collect();
        let digest = fixed(words[3]);
        let label = match words[0] {
            "sign" => {
                let key = SecretKey::from_bytes(curve(words[1]), &fixed(words[2])).unwrap();
                assert_eq!(hex(&key.sign(&digest)), words[4], "{line}");
                "signed".to_string()
            }
            "check" => {
                let key = PublicKey::from_compressed(curve(words[1]), &fixed(words[2])).unwrap();
                assert_eq!(key.verify(&digest, &fixed(words[4])), words[5] == "1", "strict: {line}");
                assert_eq!(malleable(&key, &digest, &unhex(words[4])), words[6] == "1", "malleable: {line}");
                words[5..].join(" ")
            }
            other => panic!("unknown kind {other}"),
        };
        *counts.entry(label).or_insert(0) += 1;
    }
    println!("{counts:?}");
    assert_eq!(counts["signed"], 160);
}

#[test]
fn opposite_keys_differ() {
    for (curve, other) in [(Curve::K256, Curve::P256), (Curve::P256, Curve::K256)] {
        let key = SecretKey::from_bytes(curve, &[7; 32]).unwrap().public();
        let mut bytes = key.to_compressed();
        bytes[0] ^= 1;
        let opposite = PublicKey::from_compressed(curve, &bytes).unwrap();
        assert!(key != opposite && opposite.to_compressed() == bytes);
        assert!(key == key.clone() && key != SecretKey::from_bytes(other, &[7; 32]).unwrap().public());
    }
}

/// RFC 6979, A.2.5: P-256 with SHA-256. We give the lower s of the two.
#[test]
fn rfc_6979() {
    let key = fixed("c9afa9d845ba75166b5c215767b1d6934e50c3db36e89b127b8a622b120f6721");
    let key = SecretKey::from_bytes(Curve::P256, &key).unwrap();
    let public = hex(&key.public().to_compressed());
    assert_eq!(public, "0360fed4ba255a9d31c961eb74c6356d68c049b8923b61fa6ce669622e60f29fb6");
    for (message, r, s) in [
        (
            "sample",
            "efd48b2aacb6a8fd1140dd9cd45e81d69d2c877b56aaf991c34d0ea84eaf3716",
            "f7cb1c942d657c41d436c7a1b6e29f65f3e900dbb9aff4064dc4ab2f843acda8",
        ),
        (
            "test",
            "f1abb023518351cd71d881567b1ea663ed3efcf6c5132b354f28d3b0b7d38367",
            "019f4113742a2b14bd25926b49c649155f267e60d3814b4c0cc84250e46f0083",
        ),
    ] {
        let digest = sha256(message.as_bytes());
        let signature = key.sign(&digest);
        assert_eq!(hex(&signature[..32]), r);
        let theirs = fixed(&[r, s].concat());
        assert!(malleable(&key.public(), &digest, &theirs));
        // `sample` has the higher s in the RFC, and `test` the lower.
        assert_eq!(key.public().verify(&digest, &theirs), message == "test");
        assert_eq!(hex(&signature[32..]) == s, message == "test");
    }
}

/// The fixtures that atproto gives to those who write another implementation, already turned into lines.
#[test]
fn interop() {
    let mut done = 0;
    for line in lines("interop.txt") {
        let words: Vec<&str> = line.split(' ').collect();
        match words[0] {
            "did-key" => {
                let key = SecretKey::from_bytes(curve(words[1]), &fixed(words[2])).unwrap();
                assert_eq!(key.public().to_did_key(), words[3]);
            }
            "signature" => {
                let public = PublicKey::from_did_key(words[1]).unwrap();
                let (digest, signature) = (sha256(&unhex(words[2])), unhex(words[3]));
                let verdict = <&[u8; 64]>::try_from(signature.as_slice()).is_ok_and(|bytes| public.verify(&digest, bytes));
                assert_eq!(verdict, words[4] == "1", "{line}");
            }
            other => panic!("unknown kind {other}"),
        }
        done += 1;
    }
    println!("{done} fixtures");
    assert!(done > 10);
}

#[test]
fn refuses_secrets_out_of_range() {
    for (curve, n) in [(Curve::K256, K256_N), (Curve::P256, P256_N)] {
        let n: [u8; 32] = fixed(n);
        for bad in [[0; 32], n, plus(n, 1), [0xff; 32]] {
            assert!(SecretKey::from_bytes(curve, &bad).is_none());
        }
        for good in [plus([0; 32], 1), plus(n, -1)] {
            let key = SecretKey::from_bytes(curve, &good).unwrap();
            assert!(key.public().verify(&[7; 32], &key.sign(&[7; 32])));
            // Digests that are 0 modulo the order, or above it.
            for digest in [[0; 32], n, plus(n, 1), [0xff; 32]] {
                assert!(key.public().verify(&digest, &key.sign(&digest)));
            }
        }
    }
}

#[test]
fn refuses_points_that_are_none() {
    let with = |first: u8, x: [u8; 32]| -> [u8; 33] { [&[first][..], &x].concat().try_into().unwrap() };
    for (curve, p, x) in [
        // x of each base point.
        (Curve::K256, K256_P, "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798"),
        (Curve::P256, P256_P, "6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296"),
    ] {
        let (p, x): ([u8; 32], [u8; 32]) = (fixed(p), fixed(x));
        for first in 0..=255 {
            assert_eq!(PublicKey::from_compressed(curve, &with(first, x)).is_some(), first == 2 || first == 3);
        }
        for more in 0..200 {
            assert!(PublicKey::from_compressed(curve, &with(2, plus([0xff; 32], -more))).is_none());
        }
        // Numbers from p up, whose remainder is some point's x.
        for more in 0..200 {
            assert!(PublicKey::from_compressed(curve, &with(2, plus(p, more))).is_none());
            assert!(PublicKey::from_compressed(curve, &with(3, plus(p, more))).is_none());
        }
    }
    let mut counts = std::collections::BTreeMap::new();
    for line in lines("reference-points.txt") {
        let words: Vec<&str> = line.split(' ').collect();
        let key = PublicKey::from_compressed(curve(words[0]), &fixed(words[1]));
        assert_eq!(key.is_some(), words[2] == "1", "{line}");
        if let Some(key) = key {
            assert_eq!(hex(&key.to_compressed()), words[1]);
        }
        *counts.entry((words[0].to_string(), words[2].to_string())).or_insert(0) += 1;
    }
    println!("{counts:?}");
    assert_eq!(counts.len(), 4);
    // P-256 has two points whose x is 0, and SEC 1 allows them. On secp256k1, 7 has no root.
    for first in [2, 3] {
        assert!(PublicKey::from_compressed(Curve::P256, &with(first, [0; 32])).is_some());
        assert!(PublicKey::from_compressed(Curve::K256, &with(first, [0; 32])).is_none());
    }
}

/// Keys as older DID documents have them, against how the reference's identity package reads those.
#[test]
fn reads_sec1_as_the_reference_does() {
    let mut counts = std::collections::BTreeMap::new();
    for line in lines("reference-sec1.txt") {
        let words: Vec<&str> = line.split(' ').collect();
        let bytes = unhex(words[1]);
        let key = PublicKey::from_sec1(curve(words[0]), &bytes);
        assert_eq!(key.map_or("-".into(), |key| key.to_did_key()), words[2], "{line}");
        *counts.entry((bytes.len(), key.is_some())).or_insert(0) += 1;
    }
    println!("(length, taken): {counts:?}");
    assert_eq!(counts[&(33, true)], 200);
    assert!(counts[&(65, true)] > 200 && counts[&(65, false)] > 100);
}

#[test]
fn refuses_malformed_did_keys() {
    let good = "did:key:zQ3shokFTS3brHcDQrn82RUDfCZESWL1ZdCEJwekUDPQiYBme";
    assert_eq!(PublicKey::from_did_key(good).unwrap().to_did_key(), good);
    let key = unhex("0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798");
    let encode = |front: &[u8], key: &[u8]| format!("did:key:z{}", encoding::base58_encode(&[front, key].concat()));
    assert!(PublicKey::from_did_key(&encode(&[0xe7, 1], &key)).is_some());
    let mut bad = vec![
        String::new(),
        "did:key:".into(),
        "did:key:z".into(),
        good[8..].into(),
        good.replace("did:key", "DID:KEY"),
        good.replace("did:key:z", "did:key:"),
        good.replace("did:key:z", "did:key:m"),
        good.replace("did:key:z", "did:key:z1"),
        good.replace("did:key", "did:web"),
        format!("{good} "),
        format!(" {good}"),
        format!("{good}#{}", &good[8..]),
        format!("{good}A"),
        good[..good.len() - 1].into(),
        good.replace('Q', "0"),
        good.replace('Q', "\u{e9}"),
        encode(&[0xe7], &key),
        encode(&[0xe7, 0], &key),
        encode(&[0xe7, 0x81, 0], &key),
        encode(&[0xed, 1], &key),
        encode(&[0x80, 0x25], &key),
        encode(&[0xe7, 1], &key[1..]),
        encode(&[0xe7, 1], &[&key[..], &[0]].concat()),
        encode(&[0xe7, 1], &[&[4], &key[1..]].concat()),
        encode(&[0xe7, 1], &[&[2][..], &[0xff; 32]].concat()),
        encode(&[0xe7, 1], &[0; 33]),
    ];
    bad.push("did:key:z".to_string() + &"z".repeat(5000));
    for text in &bad {
        assert!(PublicKey::from_did_key(text).is_none(), "{text:.80}");
    }
    println!("{} refused", bad.len());
}

/// The x of the shared point, for secrets and points at the edges, as noble and OpenSSL have it.
#[test]
fn shares_a_point() {
    let (mut done, mut keys) = (0, Vec::new());
    for line in lines("reference-shared.txt") {
        let words: Vec<&str> = line.split(' ').collect();
        let (secret, public) = (SecretKey::from_bytes(curve(words[0]), &fixed(words[1])).unwrap(), PublicKey::from_compressed(curve(words[0]), &fixed(words[2])).unwrap());
        assert_eq!(hex(&public.to_uncompressed()), words[3], "{line}");
        assert_eq!(secret.shared_x(&public).map(|x| hex(&x)).as_deref(), Some(words[4]), "{line}");
        keys.push((secret, public));
        done += 1;
    }
    // Both sides come to the same, and two curves to nothing.
    for pair in keys.windows(2) {
        let [(one, _), (other, _)] = pair else { unreachable!() };
        let x = one.shared_x(&other.public());
        assert!(x == other.shared_x(&one.public()) && x.is_some() == (one.curve() == other.curve()));
    }
    println!("{done} shared points");
    assert!(done > 1000);
}

/// Writes our own signatures for Go to verify. check.sh hands the file to `gen check`.
#[test]
fn signs_for_go() {
    let Ok(path) = std::env::var("SIGNED_BY_US") else { return };
    let mut text = String::new();
    let mut seed = [42; 32];
    for i in 0..6000 {
        seed = sha256(&seed);
        let (name, curve) = if i % 2 == 0 { ("k256", Curve::K256) } else { ("p256", Curve::P256) };
        let key = SecretKey::from_bytes(curve, &seed).unwrap();
        let message = &sha256(&key.to_bytes())[..i % 33];
        let signature = key.sign(&sha256(message));
        let public = key.public();
        let message = if message.is_empty() { "-".into() } else { hex(message) };
        let line = [name, &hex(&seed), &message, &hex(&signature), &hex(&public.to_compressed()), &public.to_did_key()];
        text += &(line.join(" ") + "\n");
    }
    std::fs::write(path, text).unwrap();
}
