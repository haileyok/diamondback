//! crates/hash, counting the calls of `sha256` and the blocks of 64 bytes that they compress.
pub use hash_itself::*;
use std::cell::Cell;

thread_local! {
    pub static CALLS: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
}

pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    CALLS.with(|c| c.set((c.get().0 + 1, c.get().1 + (bytes.len() as u64 + 9).div_ceil(64))));
    hash_itself::sha256(bytes)
}
