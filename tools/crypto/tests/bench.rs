//! Rough times on one core, as the fastest of many short batches, since other programs may run beside it.
//!
//!   CRYPTO_CPUS=5 CRYPTO_RUSTFLAGS="-C target-cpu=x86-64-v3" tools/crypto/check.sh bench       (what Rattle's backend may use too)

use curve::{Curve, PublicKey, SecretKey};
use hash::{HmacKey, sha256};
use std::hint::black_box;
use std::time::Instant;

fn time<T>(name: &str, batch: u32, unit: f64, mut run: impl FnMut() -> T) {
    let mut best = f64::MAX;
    for _ in 0..400 {
        let start = Instant::now();
        for _ in 0..batch {
            black_box(run());
        }
        best = best.min(start.elapsed().as_nanos() as f64 / f64::from(batch));
    }
    println!("{name:34} {:9.1} ns", best / unit);
}

fn main() {
    let message = vec![7u8; 640 - 9];
    time("sha256, a block of ten", 200, 10.0, || sha256(black_box(&message)));
    time("sha256, 32 bytes", 1000, 1.0, || sha256(black_box(&message[..32])));
    let key = HmacKey::new(b"a key");
    time("hmac with a kept key, 32 bytes", 500, 1.0, || key.mac(black_box(&message[..32])));
    for (name, curve) in [("secp256k1", Curve::K256), ("P-256", Curve::P256)] {
        let key = SecretKey::from_bytes(curve, &sha256(b"a key")).unwrap();
        let (public, digest) = (key.public(), sha256(b"a message"));
        let signature = key.sign(&digest);
        let compressed = public.to_compressed();
        time(&format!("{name} sign"), 10, 1.0, || key.sign(black_box(&digest)));
        time(&format!("{name} verify"), 5, 1.0, || public.verify(black_box(&digest), &signature));
        time(&format!("{name} public key of a secret"), 10, 1.0, || black_box(&key).public().to_compressed());
        time(&format!("{name} parse a secret key"), 1000, 1.0, || SecretKey::from_bytes(curve, black_box(&[5; 32])));
        time(&format!("{name} parse a public key"), 10, 1.0, || PublicKey::from_compressed(curve, black_box(&compressed)));
    }
}
