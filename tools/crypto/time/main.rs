//! Handles secrets of very different sizes, for trace.rs to watch. Each run stands between two writes to standard error, which name
//! its group. The runs of one group have to look the same from outside.

use curve::open::sign_with_nonce;
use curve::{Curve, SecretKey};
use std::hint::black_box;
use std::io::Write;

fn mark(text: &str) {
    std::io::stderr().write_all(text.as_bytes()).unwrap();
}

/// `n`, less a small number.
fn less(n: [u8; 32], small: u8) -> [u8; 32] {
    let mut out = n;
    out[31] -= small;
    out
}

fn half(n: [u8; 32], more: u8) -> [u8; 32] {
    let mut out = [0; 32];
    let mut carry = 0;
    for i in 0..32 {
        out[i] = n[i] >> 1 | carry << 7;
        carry = n[i] & 1;
    }
    out[31] += more;
    out
}

fn power_of_two(at: usize) -> [u8; 32] {
    let mut out = [0; 32];
    out[31 - at / 8] = 1 << (at % 8);
    out
}

fn main() {
    let some = |text: &str| hash::sha256(text.as_bytes());
    let orders: [[u8; 32]; 2] = [
        [
            0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xfe, 0xba, 0xae, 0xdc, 0xe6, 0xaf,
            0x48, 0xa0, 0x3b, 0xbf, 0xd2, 0x5e, 0x8c, 0xd0, 0x36, 0x41, 0x41,
        ],
        [
            0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xbc, 0xe6, 0xfa, 0xad, 0xa7, 0x17, 0x9e,
            0x84, 0xf3, 0xb9, 0xca, 0xc2, 0xfc, 0x63, 0x25, 0x51,
        ],
    ];
    for (curve, name, n) in [(Curve::K256, "secp256k1", orders[0]), (Curve::P256, "P-256", orders[1])] {
        let mut numbers = vec![power_of_two(0), power_of_two(1), less(n, 1), half(n, 0), half(n, 1), power_of_two(254), [0x88; 32]];
        numbers.extend((0..2).map(|i| some(&format!("number {i}"))));
        let [key, digest] = ["key", "digest"].map(some);
        // The nonces that `sign` makes are all of ordinary size, so only this group shows a shortcut for small ones. An early end that
        // I planted in the inversion went unnoticed in secp256k1's `sign`. Each number is handed over in the same place.
        let mut number;
        for nonce in &numbers {
            number = *nonce;
            mark(&format!("begin {name} with a chosen nonce\n"));
            black_box(sign_with_nonce(curve, black_box(&key), &digest, black_box(&number)));
            mark("end\n");
        }
        // Whom a secret is shared with is no secret, so it is the same each time.
        let other = SecretKey::from_bytes(curve, &some("other")).unwrap().public();
        for (i, secret) in numbers.iter().enumerate() {
            number = *secret;
            mark(&format!("begin {name} parse a secret key\n"));
            let key = SecretKey::from_bytes(curve, black_box(&number));
            mark("end\n");
            let key = key.unwrap();
            let digest = [digest, [0; 32], [0xff; 32], n, some(&format!("digest {i}"))][i % 5];
            mark(&format!("begin {name} sign\n"));
            black_box(black_box(&key).sign(black_box(&digest)));
            mark("end\n");
            mark(&format!("begin {name} public key of a secret\n"));
            black_box(black_box(&key).public());
            mark("end\n");
            mark(&format!("begin {name} share with a key\n"));
            black_box(black_box(&key).shared_x(black_box(&other)));
            mark("end\n");
        }
    }
}
