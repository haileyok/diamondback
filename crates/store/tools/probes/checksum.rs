// The first checksum misses a chosen change of two words under every secret. Does a polynomial mod 2^61-1, and what CPU does it need?
const P: u64 = (1 << 61) - 1;
#[repr(C)] struct Ts { s: i64, n: i64 }
extern "C" { fn clock_gettime(c: i32, t: *mut Ts) -> i32; }
fn cpu() -> f64 { let mut t = Ts { s: 0, n: 0 }; unsafe { clock_gettime(2, &mut t); } t.s as f64 + t.n as f64 / 1e9 }
#[inline] fn reduce(x: u128) -> u64 { let x = (x as u64 & P) as u128 + (x >> 61); let x = (x as u64 & P) + (x >> 61) as u64; if x >= P { x - P } else { x } }
#[inline] fn word(b: &[u8], i: usize) -> u64 { b[i] as u64 | (b[i + 1] as u64) << 8 | (b[i + 2] as u64) << 16 | (b[i + 3] as u64) << 24 }
#[inline(never)] fn fast8(r: u64, bytes: &[u8]) -> u64 {
    let mut p = [0u64; 9]; p[0] = 1; for i in 1..9 { p[i] = reduce(p[i - 1] as u128 * r as u128); }
    let mut h = 0u64; let mut chunks = bytes.chunks_exact(32);
    for c in &mut chunks {
        let sum = h as u128 * p[8] as u128 + word(c, 0) as u128 * p[7] as u128 + word(c, 4) as u128 * p[6] as u128 + word(c, 8) as u128 * p[5] as u128 + word(c, 12) as u128 * p[4] as u128 + word(c, 16) as u128 * p[3] as u128 + word(c, 20) as u128 * p[2] as u128 + word(c, 24) as u128 * p[1] as u128 + word(c, 28) as u128;
        h = reduce(sum); }
    for c in chunks.remainder().chunks_exact(4) { h = reduce(h as u128 * r as u128 + word(c, 0) as u128); } h }
#[inline(never)] fn plain(r: u64, bytes: &[u8]) -> u64 { let mut h = 0u64; for c in bytes.chunks_exact(4) { h = reduce(h as u128 * r as u128 + word(c, 0) as u128); } h }
// pairs of words: a * r^2 + b * r + c, reduced once
#[inline(never)] fn two(r: u64, bytes: &[u8]) -> u64 {
    let square = reduce(r as u128 * r as u128);
    let mut h = 0u64;
    for c in bytes.chunks_exact(8) { h = reduce(h as u128 * square as u128 + word(c, 0) as u128 * r as u128 + word(c, 4) as u128); } h }
fn old(secret: u64, words: &[u64]) -> u64 { let mut s = secret; for w in words { s = (s ^ w).wrapping_mul(0x9e37_79b9_7f4a_7c15); s ^= s >> 32; } s }
fn main() {
    let mut x = 88172645463325252u64; let mut next = || { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x.wrapping_mul(0x2545F4914F6CDD1D) };
    let (a, b) = (0x8000000000000000u64, 0x8000000080000000u64);
    let missed = (0..2000).filter(|_| { let s = next(); old(s, &[5, a, b, 9]) == old(s, &[5, 0, 0, 9]) }).count();
    println!("old checksum: {missed} of 2000 secrets miss the change");
    let bytes = |w: &[u64]| w.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
    let missed = (0..2000).filter(|_| { let r = next() % P; plain(r, &bytes(&[5, a, b, 9])) == plain(r, &bytes(&[5, 0, 0, 9])) }).count();
    println!("polynomial: {missed} of 2000");
    let data: Vec<u8> = (0..8184).map(|_| next() as u8).collect(); let r = next() % P; assert_eq!(plain(r, &data), fast8(r, &data)); assert_eq!(plain(r, &data), two(r, &data));
    for _ in 0..3 { for (name, f) in [("one word at a time", plain as fn(u64, &[u8]) -> u64), ("two", two), ("eight", fast8)] {
        let t = cpu(); let mut s = 0; for i in 0..50000 { s ^= f(r ^ (i & 1), &data); } let t = cpu() - t; println!("{name}: {:.2} us CPU for 8 KB, {:.1} GB/s ({s})", t * 1e6 / 50000.0, 8184.0 * 50000.0 / t / 1e9); } }
}
