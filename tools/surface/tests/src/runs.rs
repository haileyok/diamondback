//! Whoever waits for the last request hears of it.

use server::Runs;
use std::hint;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// Longer than any request of a test, and than this thread stands still on a busy machine.
const LONG: Duration = Duration::from_secs(20);

#[test]
fn it_says_how_many_are_left() {
    let runs = Runs::new();
    assert_eq!(runs.wait(LONG), 0);
    let (first, second) = (runs.begin(), runs.begin());
    assert_eq!(runs.wait(Duration::ZERO), 2);
    drop(first);
    assert_eq!(runs.wait(Duration::from_millis(5)), 1);
    drop(second);
    assert_eq!(runs.wait(LONG), 0);
}

/// Two threads are asleep, and the second of three requests ends without waking them for good.
#[test]
fn all_who_sleep_are_woken() {
    let runs = Runs::new();
    let started = Instant::now();
    thread::scope(|scope| {
        let mut going = vec![runs.begin(), runs.begin(), runs.begin()];
        for _ in 0..2 {
            scope.spawn(|| assert_eq!(runs.wait(LONG), 0));
        }
        while let Some(one) = going.pop() {
            thread::sleep(Duration::from_millis(50));
            drop(one);
        }
    });
    assert!(started.elapsed() < LONG / 2, "somebody slept on");
}

/// The last request ends while somebody begins to wait, some nanoseconds sooner or later each time. If its look and what it tells the
/// request weren't one step, a round where the request ends in between would sleep until the limit.
#[test]
fn a_request_that_ends_meanwhile_is_not_missed() {
    const EACH: usize = 1000;
    let limit = Instant::now() + LONG / 4;
    let mut tried = 0;
    while tried < 1000 * EACH && Instant::now() < limit {
        let all: Vec<Runs> = (0..EACH).map(|_| Runs::new()).collect();
        let tokens: Vec<_> = all.iter().map(Runs::begin).collect();
        let started = &AtomicUsize::new(0);
        let longest = thread::scope(|scope| {
            scope.spawn(move || {
                for (round, token) in tokens.into_iter().enumerate() {
                    while started.load(Ordering::Acquire) <= round {}
                    pause(round % 32 * 8);
                    drop(token);
                }
            });
            // The other thread needs every round, so nothing here may panic. After one that slept on, the rest don't sleep.
            let mut longest = Duration::ZERO;
            for (round, runs) in all.iter().enumerate() {
                started.store(round + 1, Ordering::Release);
                pause(round / 32 % 32 * 8);
                let began = Instant::now();
                runs.wait(if longest < LONG / 2 { LONG } else { Duration::ZERO });
                longest = longest.max(began.elapsed());
            }
            longest
        });
        tried += EACH;
        assert!(longest < LONG / 2, "somebody slept on, among the first {tried} rounds");
    }
    println!("{tried} rounds");
}

/// Some cycles for each step
fn pause(steps: usize) {
    for step in 0..steps {
        hint::black_box(step);
    }
}
