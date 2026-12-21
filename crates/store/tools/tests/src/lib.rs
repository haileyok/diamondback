//! Tests of crates/store under rustc.

#[cfg(test)]
mod accounts;
#[cfg(test)]
mod again;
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
mod node;
#[cfg(test)]
mod old_events;
#[cfg(test)]
mod policy;
#[cfg(test)]
mod positions;
#[cfg(test)]
mod readers;
#[cfg(test)]
mod review;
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

/// Whether the store may take the same batch later: it is full, or the log's next file isn't there yet.
pub fn is_for_later(error: store::SubmitError) -> bool {
    matches!(error, store::SubmitError::Full | store::SubmitError::NotYet)
}
