//! The switches, and chance.

use crate::{ReadError, Reads};
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};

pub struct Dice {
    cold: f64,
    conflict: f64,
    state: AtomicU64,
    was_cold: AtomicU64,
    was_conflict: AtomicU64,
}

/// Says now and then how often a die has struck, so that nobody takes a run for a test in which none did.
fn count(times: &AtomicU64, what: &str) {
    let times = times.fetch_add(1, Ordering::Relaxed) + 1;
    if times.is_power_of_two() {
        eprintln!("TEST STORE: {what} {times} times so far");
    }
}

pub struct Timing {
    pub sync_ms: u64,
    pub fail_at: u64,
}

pub fn read(switches: &str) -> io::Result<(Dice, Timing)> {
    let mut dice = Dice { cold: 0.0, conflict: 0.0, state: AtomicU64::new(1), was_cold: AtomicU64::new(0), was_conflict: AtomicU64::new(0) };
    let mut timing = Timing { sync_ms: 1, fail_at: u64::MAX };
    for switch in switches.split(',').filter(|it| !it.is_empty()) {
        let wrong = || io::Error::other(format!("DIAMONDBACK_MODEL_STORE: what is {switch}?"));
        let (name, value) = switch.split_once('=').ok_or_else(wrong)?;
        let whole = || value.parse::<u64>().map_err(|_| wrong());
        let share = || value.parse::<f64>().ok().filter(|it| (0.0..=1.0).contains(it)).ok_or_else(wrong);
        match name {
            "cold" => dice.cold = share()?,
            "conflict" => dice.conflict = share()?,
            "seed" => dice.state = AtomicU64::new(whole()?),
            "sync_ms" => timing.sync_ms = whole()?,
            "fail_at" => timing.fail_at = whole()?,
            _ => return Err(wrong()),
        }
    }
    Ok((dice, timing))
}

impl Dice {
    /// SplitMix64, from 0 to 1.
    fn roll(&self) -> f64 {
        const STEP: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut it = self.state.fetch_add(STEP, Ordering::Relaxed).wrapping_add(STEP);
        it = (it ^ it >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        it = (it ^ it >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((it ^ it >> 31) >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn read(&self, reads: Reads) -> Result<(), ReadError> {
        if reads == Reads::Cached && self.roll() < self.cold {
            count(&self.was_cold, "Cold by chance");
            return Err(ReadError::Cold);
        }
        Ok(())
    }

    pub fn conflict(&self) -> bool {
        let strikes = self.roll() < self.conflict;
        if strikes {
            count(&self.was_conflict, "Conflict by chance");
        }
        strikes
    }
}
