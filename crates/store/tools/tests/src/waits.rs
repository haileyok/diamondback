//! What waits in the store goes by the time that has passed, and not by the clock, which somebody may set. And who needs the log's next file doesn't wait for a
//! housekeeper that sleeps.

use crate::lives::Life;
use crate::sim::{Random, Sim, What};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use store::{Batch, Engine, Position, Reads, SubmitError};

const NOW: u64 = 1_790_000_000_000;
const SECOND: u64 = 1000;

fn row(bytes: usize) -> Batch {
    let mut batch = Batch::empty();
    batch.meta.push((0, b"a".to_vec(), Some(vec![7; bytes])));
    batch
}

/// A store that has a clock of its own for what has passed: one that is set forwards isn't one that went on.
fn with_two_clocks() -> (Life, Arc<AtomicU64>) {
    let life = Life::on(Sim::new(1), NOW, None);
    let passed = Arc::<AtomicU64>::default();
    let (steady, mut options) = (passed.clone(), life.options.clone());
    options.steady = Arc::new(move || steady.load(Ordering::Relaxed));
    let disk = life.disk.kill();
    (Life { engine: Engine::open_on(disk.clone(), &options).unwrap(), disk, options, ..life }, passed)
}

/// Batches until the log's file has no room for another one, and why the store doesn't take that.
fn fill(life: &Life) -> SubmitError {
    let error = loop {
        while life.engine.sync() {}
        if let Err(error) = life.engine.submit(row(6000)) {
            break error;
        }
    };
    while life.engine.sync() {}
    error
}

/// The housekeeper can't make the next file, waits, and can. Then the clock is set back to when he waited, and the next one is needed. Nothing is wrong with the disk
/// any more, so he makes it at once.
#[test]
fn a_clock_that_is_set_back_into_an_old_wait() {
    for back in [1, 3, 5, 6, 60] {
        let life = Life::on(Sim::new(1), NOW, None);
        life.engine.keep();
        assert_eq!(fill(&life), SubmitError::NotYet);
        life.disk.fail(What::Create, "log/next", 0, 1);
        life.engine.keep();
        assert_eq!(life.engine.submit(row(6000)).err(), Some(SubmitError::Full), "the disk doesn't take it");
        life.clock.fetch_add(6 * SECOND, Ordering::Relaxed);
        life.engine.keep();
        assert_eq!(fill(&life), SubmitError::NotYet, "the file was there, and is used up");
        life.clock.fetch_sub(back * SECOND, Ordering::Relaxed);
        life.engine.keep();
        assert_eq!(life.engine.submit(row(6000)).err(), None, "{back} seconds back");
    }
}

/// While the disk doesn't take it, he tries again every five seconds, whatever the clock says.
#[test]
fn a_clock_that_is_set_while_the_disk_takes_nothing() {
    for (is_back, by) in [(true, 1), (true, 4), (true, 3600), (false, 4), (false, 3600)] {
        let (life, passed) = with_two_clocks();
        life.disk.fail(What::Create, "log/next", 0, 3);
        let tries = || life.disk.trace().matches("Create log/next").count();
        life.engine.keep();
        assert_eq!(tries(), 1);
        if is_back {
            life.clock.fetch_sub(by * SECOND, Ordering::Relaxed);
        } else {
            life.clock.fetch_add(by * SECOND, Ordering::Relaxed);
        }
        for second in 1..=20 {
            passed.fetch_add(SECOND, Ordering::Relaxed);
            life.engine.keep();
            // The fourth one succeeds, and nobody needs another.
            assert_eq!(tries(), 1 + (second / 5).min(3), "after {second} seconds");
        }
    }
}

/// The mark comes every ten seconds, so that no more than that can be lost from the end of the log without anybody noticing. That is so also if the clock is set back meanwhile.
#[test]
fn the_mark_comes_as_often_as_it_should() {
    for (is_back, by) in [(true, 0), (true, 5), (true, 9), (true, 15), (true, 3600), (false, 5), (false, 3600)] {
        let (life, passed) = with_two_clocks();
        let marks = || life.disk.trace().matches("Write log/mark").count();
        life.engine.keep();
        for _ in 0..3 {
            life.engine.submit(row(10)).ok().unwrap();
            while life.engine.sync() {}
            let before = marks();
            if is_back {
                life.clock.fetch_sub(by * SECOND, Ordering::Relaxed);
            } else {
                life.clock.fetch_add(by * SECOND, Ordering::Relaxed);
            }
            for second in 1..=10 {
                passed.fetch_add(SECOND, Ordering::Relaxed);
                life.clock.fetch_add(SECOND, Ordering::Relaxed);
                life.engine.keep();
                assert_eq!(marks() - before, second / 10, "after {second} seconds, {by} back: {is_back}");
            }
        }
    }
}

/// A clock that is far ahead for a moment makes all events old, and they don't come back. So they stay for as long as they would have anyway, and go then, whether the clock is set right or not.
#[test]
fn events_outlast_a_clock_that_is_ahead_for_a_moment() {
    const HOUR: u64 = 3600 * SECOND;
    for (ahead, is_set_back) in [(30, true), (24 * 365, true), (30, false), (24 * 365, false)] {
        let (life, passed) = with_two_clocks();
        let mut random = Random::new(1);
        let keeps = life.options.keep_events_ms / HOUR;
        let pass = |hours: u64| {
            passed.fetch_add(hours * HOUR, Ordering::Relaxed);
            life.clock.fetch_add(hours * HOUR, Ordering::Relaxed);
            life.engine.keep();
        };
        let left = || life.engine.events_after(Position(0), usize::MAX, Reads::Wait).unwrap().events.iter().map(|event| event.0.0).collect::<Vec<u64>>();
        life.engine.keep();
        let first = life.write(&mut random);
        pass(5);
        let mut all = first.clone();
        all.extend(life.write(&mut random));
        life.clock.fetch_add(ahead * HOUR, Ordering::Relaxed);
        life.engine.keep();
        life.engine.keep();
        assert_eq!(left(), all, "{ahead} hours ahead");
        if is_set_back {
            pass(1);
            life.clock.fetch_sub(ahead * HOUR, Ordering::Relaxed);
            life.engine.keep();
            assert_eq!(left(), all);
        }
        // What isn't old yet by the time that has passed stays, and the rest goes.
        pass(keeps - 6 + if is_set_back { 0 } else { 1 });
        assert_eq!(left(), all, "{ahead} hours ahead, and back: {is_set_back}");
        pass(1);
        assert_eq!(left(), all[first.len()..], "{ahead} hours ahead, and back: {is_set_back}");
        pass(5);
        assert_eq!(left(), [0; 0]);
    }
}

/// Whoever hears `NotYet` asks again soon, and counts on it that the file is being made. So that wakes the housekeeper, whatever he sleeps for.
#[test]
fn who_needs_the_next_file_wakes_the_housekeeper() {
    let life = Life::on(Sim::new(1), NOW, None);
    assert_eq!(fill(&life), SubmitError::NotYet);
    life.engine.shared.pause(0);
    let sleeps = |ms| {
        let began = Instant::now();
        assert!(life.engine.shared.pause(ms));
        began.elapsed() >= Duration::from_millis(ms)
    };
    assert!(sleeps(50), "nobody has called");
    assert_eq!(life.engine.submit(row(6000)).err(), Some(SubmitError::NotYet));
    assert!(!sleeps(60_000));
    // What waits for the disk to have room is no reason to look at once.
    life.disk.fail(What::Create, "log/next", 0, 1);
    life.engine.keep();
    assert_eq!(life.engine.submit(row(6000)).err(), Some(SubmitError::Full));
    assert!(sleeps(50));
}
