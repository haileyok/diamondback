//! What crates/gzip and rattle/examples/zlib use of Rattle's library and Rust's doesn't have, for tests under rustc.

/// A type whose zero is all zero bytes.
pub trait Zeroable: Copy {
    const ZERO: Self;
}

macro_rules! zeroable {
    ($($t:ty)*) => { $(impl Zeroable for $t { const ZERO: $t = 0; })* };
}
zeroable!(u8 u16 u32 u64 usize);

pub trait ExtendZeroed {
    fn extend_zeroed(&mut self, len: usize);
}

impl<T: Zeroable> ExtendZeroed for Vec<T> {
    fn extend_zeroed(&mut self, len: usize) {
        if self.is_empty() && self.capacity() == 0 {
            *self = zeroed(len);
        } else {
            self.resize(self.len() + len, T::ZERO);
        }
    }
}

pub fn zeroed<T: Zeroable>(len: usize) -> Vec<T> {
    vec![T::ZERO; len]
}

#[inline(always)]
pub fn chunk_at_mut<T, const N: usize>(slice: &mut [T], start: usize) -> &mut [T; N] {
    (&mut slice[start..start + N]).try_into().unwrap()
}

#[inline(always)]
pub fn copy_chunk_at<T: Copy, const N: usize>(slice: &[T], start: usize) -> [T; N] {
    slice[start..start + N].try_into().unwrap()
}
