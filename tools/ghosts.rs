//! For rustc: what `std::algebra`, `std::cell` and `std::sync` have in Rattle for ghost state and the locks that it stands behind. Nothing of it takes room or time but the
//! lock itself, which is Rust's `Mutex`.

use std::marker::PhantomData;
use std::sync::Mutex;

/// # Safety
/// In Rattle it has to say how the parts compose. Here it says nothing.
pub unsafe trait Algebra {}

pub trait HasKey {}

/// One owner's part of some ghost state.
pub struct Element<A>(PhantomData<fn() -> A>);

impl<A: Algebra> Element<A> {
    #[allow(clippy::new_without_default)]
    #[inline]
    pub fn new() -> Self {
        Element(PhantomData)
    }

    #[inline]
    pub fn split(self) -> (Self, Self) {
        (Element(PhantomData), Element(PhantomData))
    }

    #[inline]
    pub fn join(self, _: Self) -> Self {
        Element(PhantomData)
    }
}

/// What a value was, for the proofs.
pub struct Seen<T>(PhantomData<fn() -> T>);

impl<T> Seen<T> {
    #[inline]
    pub fn of(_: &T) -> Self {
        Seen(PhantomData)
    }
}

impl<T> Clone for Seen<T> {
    #[inline]
    fn clone(&self) -> Self {
        Seen(PhantomData)
    }
}

/// A lock without a guard. In Rattle a panic ends the process, so nobody finds it poisoned.
pub struct KeyedMutex<T>(Mutex<T>);

impl<T: HasKey> KeyedMutex<T> {
    #[inline]
    pub fn new(value: T) -> Self {
        KeyedMutex(Mutex::new(value))
    }

    #[inline]
    pub fn with<R, F: FnOnce(&mut T) -> R>(&self, work: F) -> R {
        work(&mut self.0.lock().unwrap())
    }
}
