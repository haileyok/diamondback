//! crates/cipher against what OpenSSL makes of the same (tools/backup/vectors.py).

use cipher::{TAG, open, seal};

const VECTORS: &str = include_str!("../../../../vectors/cipher/chacha20-poly1305.txt");

fn bytes(text: &str) -> Vec<u8> {
    if text == "-" { Vec::new() } else { encoding::hex_decode(text).unwrap() }
}

fn cases() -> Vec<[Vec<u8>; 5]> {
    VECTORS.lines().map(|line| line.split(' ').map(bytes).collect::<Vec<_>>().try_into().unwrap()).collect()
}

#[test]
fn seals_and_opens_as_openssl_does() {
    let cases = cases();
    assert_eq!(cases.len(), 67);
    for [key, nonce, beside, text, sealed] in cases {
        let (key, nonce) = (key.try_into().unwrap(), nonce.try_into().unwrap());
        let mut made = text.clone();
        let tag = seal(&key, &nonce, &beside, &mut made);
        assert!([&made[..], &tag].concat() == sealed, "{} bytes", text.len());
        assert!(open(&key, &nonce, &beside, &mut made, &tag) && made == text, "{} bytes", text.len());
    }
}

#[test]
fn any_change_is_noticed() {
    for [key, nonce, beside, text, sealed] in cases().into_iter().filter(|case| case[3].len() < 70) {
        let (key, nonce): ([u8; 32], [u8; 12]) = (key.try_into().unwrap(), nonce.try_into().unwrap());
        let is_refused = |key: &[u8; 32], nonce: &[u8; 12], beside: &[u8], sealed: &[u8]| {
            let (text, tag) = sealed.split_at(sealed.len().saturating_sub(TAG));
            let mut opened = text.to_vec();
            !open(key, nonce, beside, &mut opened, tag) && opened == text
        };
        for bit in 0..sealed.len() * 8 {
            let mut changed = sealed.clone();
            changed[bit / 8] ^= 1 << (bit % 8);
            assert!(is_refused(&key, &nonce, &beside, &changed), "bit {bit} of {}", text.len());
        }
        for length in 0..sealed.len() {
            assert!(is_refused(&key, &nonce, &beside, &sealed[..length]));
        }
        let longer = [&sealed[..sealed.len() - TAG], &[0], &sealed[sealed.len() - TAG..]].concat();
        assert!(is_refused(&key, &nonce, &beside, &longer));
        let mut other = beside.clone();
        other.push(0);
        assert!(is_refused(&key, &nonce, &other, &sealed));
        let (mut key, mut nonce_2) = (key, nonce);
        nonce_2[11] ^= 1;
        assert!(is_refused(&key, &nonce_2, &beside, &sealed));
        key[31] ^= 1;
        assert!(is_refused(&key, &nonce, &beside, &sealed));
    }
}
