//! Whether the time that a wrong signature takes says where its first wrong byte is. Run it in release:
//!
//!     tools/token/check.sh release time
//!
//! It is about what rustc made of the source, on the machine where it runs. Rattle's compiler has to be asked again. Other programs may run beside it, so
//! this compares the lower halves of both samples. Both tokens are read from one buffer: from two, even equal ones differ by some cycles. tools/token/mutants.py has the control, a comparison that stops early.

mod common;

use common::*;
use hash::HmacKey;
use std::arch::x86_64::{__rdtscp, _mm_lfence};
use token::*;

const TOKENS: usize = 300_000;

#[test]
fn time_says_nothing_about_the_signature() {
    let secret = b"a secret of some length";
    let key = HmacKey::new(secret);
    let token = sign_hs256(&HmacKey::new(secret), &hs256_header("at+jwt"), &parsed("{\"sub\":\"did:plc:x\"}"));
    let (signed, signature) = token.rsplit_once('.').unwrap();
    let wrong = |at: usize| {
        let mut bytes = encoding::base64url_decode(signature).unwrap();
        bytes[at] ^= 0x55;
        format!("{signed}.{}", encoding::base64url_encode(&bytes))
    };
    let tokens = [wrong(0), wrong(31)];
    let mut random = Random(5);
    let mut cycles = [Vec::new(), Vec::new()];
    let mut token = String::with_capacity(tokens[0].len());
    for _ in 0..TOKENS {
        let which = random.below(2);
        token.clear();
        token.push_str(&tokens[which]);
        let mut core = 0;
        unsafe {
            _mm_lfence();
            let start = __rdtscp(&mut core);
            _mm_lfence();
            let refused = std::hint::black_box(verify_hs256(&key, &token)).is_err();
            let end = __rdtscp(&mut core);
            assert!(refused);
            cycles[which].push((end - start) as f64);
        }
    }
    let [(first, first_error), (last, last_error)] = cycles.map(|mut them| {
        them.sort_by(f64::total_cmp);
        them.truncate(them.len() / 2);
        let count = them.len() as f64;
        let mean = them.iter().sum::<f64>() / count;
        (mean, them.iter().map(|it| (it - mean).powi(2)).sum::<f64>() / count / count)
    });
    let t = (last - first) / (first_error + last_error).sqrt();
    println!("wrong in the first byte: {first:.1} cycles, in the last: {last:.1}, t = {t:.1}");
    // On a busy machine, 40 runs each: up to 5 cycles as it is, and from 67 with a comparison that stops early.
    assert!((last - first).abs() < 25.0, "the last byte takes {:.1} cycles more", last - first);
}
