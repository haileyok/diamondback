//! Tests of crates/store under rustc.

#[cfg(test)]
mod accounts;
#[cfg(test)]
mod again;
#[cfg(test)]
mod aside;
#[cfg(test)]
mod batch;
#[cfg(test)]
mod checkpoint;
#[cfg(test)]
mod crashes;
#[cfg(test)]
mod files;
#[cfg(test)]
mod folders;
#[cfg(test)]
mod group;
#[cfg(test)]
mod heads;
#[cfg(test)]
mod house;
#[cfg(test)]
mod keeper;
#[cfg(test)]
mod limits;
#[cfg(test)]
mod lives;
#[cfg(test)]
mod lost;
#[cfg(test)]
mod many;
#[cfg(test)]
mod model;
#[cfg(test)]
mod names;
#[cfg(test)]
mod node;
#[cfg(test)]
mod nodes;
#[cfg(test)]
mod old_events;
#[cfg(test)]
mod policy;
#[cfg(test)]
mod positions;
#[cfg(test)]
mod readers;
#[cfg(test)]
mod recent;
#[cfg(test)]
mod review;
#[cfg(test)]
mod revs;
#[cfg(test)]
mod rows;
#[cfg(test)]
mod shared;
#[cfg(test)]
mod sim;
#[cfg(test)]
mod sum;
#[cfg(test)]
mod tail;
#[cfg(test)]
mod tails;
#[cfg(test)]
mod waits;
#[cfg(test)]
mod waking;
#[cfg(test)]
mod world;

/// For the programs in bin.
pub mod measure;

/// No repo in these tests has so many bytes. An export that gives more has no end, and would take the machine's memory.
#[cfg(test)]
const ENDLESS: usize = 1 << 28;

/// Numbers that look random and are the same in each run.
pub fn random(seed: u64) -> impl FnMut() -> u64 {
    let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
}

/// Whether the store was built with small_limits.py.
pub fn has_small_limits() -> bool {
    std::env::var("STORE_LIMITS").is_ok_and(|it| it == "small")
}

/// The dice of a test: `count` seeds from `first` on, which are the same in each run, and then some that nobody has tried before, a quarter as many. If the test fails, it says which
/// one it was. `STORE_SEED=n` has only this one, `STORE_RUNS=n` so many that are always the same, and `STORE_NEW=n` so many new ones.
pub fn seeds(first: u64, count: u64) -> Dice<u64> {
    Dice::new(numbers(first, count))
}

/// The same as a list.
pub fn numbers(first: u64, count: u64) -> Vec<u64> {
    let number = |name: &str| std::env::var(name).ok().map(|text| text.parse::<u64>().unwrap());
    if let Some(seed) = number("STORE_SEED") {
        return vec![seed];
    }
    // All tests of a run begin at the same one. It's above all that are written down somewhere.
    static NEW: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let new = *NEW.get_or_init(|| {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
        (1 << 32) + random(now.as_nanos() as u64 ^ std::process::id() as u64)() % (1 << 48)
    });
    let known = number("STORE_RUNS").unwrap_or(count);
    (first..first + known).chain(new..new + number("STORE_NEW").unwrap_or(count.div_ceil(4))).collect()
}

/// Whether there are all of the seeds that a test always has. With fewer not everything happens that it is for.
pub fn has_all_seeds() -> bool {
    ["STORE_SEED", "STORE_RUNS"].iter().all(|name| std::env::var(name).is_err())
}

/// As `assert!`, for how much a test has seen in all its seeds together.
#[macro_export]
macro_rules! enough {
    ($is:expr $(, $($text:tt)+)?) => {
        assert!(!$crate::has_all_seeds() || $is $(, $($text)+)?)
    };
}

/// Gives one after the other. If the test panics meanwhile, it says with which.
pub struct Dice<T: std::fmt::Debug> {
    left: std::vec::IntoIter<T>,
    /// In words, as whoever has it may change it.
    now: Option<String>,
}

impl<T: std::fmt::Debug> Dice<T> {
    pub fn new(all: Vec<T>) -> Dice<T> {
        Dice { left: all.into_iter(), now: None }
    }
}

impl<T: std::fmt::Debug> Iterator for Dice<T> {
    type Item = T;

    fn next(&mut self) -> Option<T> {
        let next = self.left.next();
        self.now = next.as_ref().map(|next| format!("{next:?}"));
        next
    }
}

impl<T: std::fmt::Debug> Drop for Dice<T> {
    fn drop(&mut self) {
        if let Some(now) = &self.now
            && std::thread::panicking()
        {
            eprintln!("It failed with the seed {now}: STORE_SEED=.. has it again");
        }
    }
}

/// For `Options::steady`, from a clock that a test moves: the time that has passed on it, however often it was set back. Whoever sets it back asks this one before it goes on.
pub fn forwards(clock: store::log::Clock) -> store::log::Clock {
    let seen = std::sync::Mutex::new((clock(), 0));
    std::sync::Arc::new(move || {
        let now = clock();
        let mut seen = seen.lock().unwrap();
        *seen = (now, seen.1 + now.saturating_sub(seen.0));
        seen.1
    })
}

/// Whether the store may take the same batch later: it is full, or the log's next file isn't there yet.
pub fn is_for_later(error: store::SubmitError) -> bool {
    matches!(error, store::SubmitError::Full | store::SubmitError::NotYet)
}
