//! What the log keeps in memory of the batches that became durable last is what its files have, and the sync thread hears of every batch, whoever brought it.

use crate::sim::{Random, Sim};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use store::segment::HEADER;
use store::{Batch, Engine, Options, Reads, SubmitError};

fn options(by_hand: bool) -> Options {
    let mut options = Options::new();
    options.by_hand = by_hand;
    options.report = Arc::new(|_| {});
    options
}

fn row(bytes: Vec<u8>) -> Batch {
    let mut batch = Batch::empty();
    batch.meta.push((0, b"a".to_vec(), Some(bytes)));
    batch
}

/// Batches of all sizes, among them empty ones and some that aren't kept, more of them than fit into memory, and in several files of the log. Wherever somebody reads, he gets what the file has there, or
/// what waits for the disk.
#[test]
fn memory_says_what_the_files_say() {
    let mut saved = 0;
    for seed in crate::seeds(0, 12) {
        let mut random = Random::new(seed);
        let disk = Sim::new(seed);
        let mut options = options(true);
        options.segment_bytes = 3 << 20;
        let engine = Engine::open_on(disk.clone(), &options).unwrap();
        let shared = &engine.shared;
        // Where each batch begins and ends
        let mut all: Vec<(u64, u64)> = Vec::new();
        for _ in 0..250 {
            let length = match random.below(12) {
                0 => 500_000 + random.below(60_000),
                1 | 2 => random.below(200_000),
                _ => random.below(5_000),
            };
            let bytes = random.bytes(length);
            let end = loop {
                match engine.submit(row(bytes.clone())) {
                    Ok(ticket) => break ticket.0,
                    Err(SubmitError::NotYet | SubmitError::Full) => {
                        while engine.sync() {}
                        engine.keep();
                    }
                    Err(error) => panic!("{error:?}"),
                }
            };
            all.push((end - length as u64, end));
            if random.one_in(6) {
                let _ = if random.one_in(2) { shared.touch().map(|_| ()) } else { shared.roll() };
            }
            if random.one_in(3) {
                while engine.sync() {}
            }
            let segments = shared.log.segments();
            for _ in 0..12 {
                let from = all.len().saturating_sub(40);
                let (start, end) = all[from + random.below(all.len() - from)];
                let at = start + random.below((end - start).max(1) as usize) as u64;
                // Also over the end of a batch
                let most = if random.one_in(4) { 9000 } else { (end - at).max(1) as usize };
                let length = 1 + random.below(most);
                if at + length as u64 > shared.log.durable() {
                    continue;
                }
                let segment = segments.iter().rev().find(|segment| segment.first <= at).unwrap();
                if at + length as u64 > segment.end {
                    continue;
                }
                let reads = disk.reads();
                let got = shared.log.read(&segments, at, length, Reads::Wait).unwrap();
                saved += (disk.reads() == reads) as usize;
                let file = disk.bytes(&store::names::segment(segment.first));
                let place = HEADER + (at - segment.first) as usize;
                assert!(got == file[place..place + length], "{length} bytes at {at}, in a batch from {start} to {end}");
            }
        }
    }
    println!("{saved} reads came from memory");
    crate::enough!(saved > 1000);
}

/// Few at a time bring something, each waits until that is durable, and nobody else would wake the thread that syncs. Whatever they bring, and however they meet each other, none waits for ever.
#[test]
fn no_wake_is_lost() {
    for writers in [1u64, 2, 3, 8] {
        let mut options = options(false);
        options.segment_bytes = 1 << 20;
        let engine = Arc::new(Engine::open_on(Sim::new(writers), &options).unwrap());
        let (goes_on, done) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicU64::new(0)));
        let threads: Vec<_> = (0..writers).map(|index| {
            let (engine, goes_on, done) = (engine.clone(), goes_on.clone(), done.clone());
            std::thread::spawn(move || {
                let mut random = Random::new(1000 + index);
                while goes_on.load(Ordering::Relaxed) {
                    let shared = &engine.shared;
                    let ticket = match random.below(8) {
                        0 => shared.touch(),
                        1 => shared.roll().map(|_| engine.now()),
                        _ => engine.submit(row(vec![1; 10])),
                    };
                    if let Ok(ticket) = ticket {
                        shared.log.wait(ticket.0).unwrap();
                        done.fetch_add(1, Ordering::Relaxed);
                    }
                    for _ in 0..random.below(300) {
                        std::hint::spin_loop();
                    }
                }
            })
        }).collect();
        let began = Instant::now();
        let mut last = (0, Instant::now());
        while began.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(50));
            let now = done.load(Ordering::Relaxed);
            if now != last.0 {
                last = (now, Instant::now());
            }
            assert!(last.1.elapsed() < Duration::from_secs(3), "{writers} writers wait since {} were done", last.0);
        }
        goes_on.store(false, Ordering::Relaxed);
        threads.into_iter().for_each(|it| it.join().unwrap());
        println!("{writers} writers: {} were durable", done.load(Ordering::Relaxed));
    }
}

/// Until the store takes it. The log's next file may not be there yet, which is the housekeeper's to make.
fn taken<T>(mut what: impl FnMut() -> Result<T, SubmitError>) -> T {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        match what() {
            Ok(it) => return it,
            Err(error) => assert!(crate::is_for_later(error) && Instant::now() < until, "{error:?}"),
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Each way to bring a batch wakes the thread by itself, on a store where nothing else happens.
#[test]
fn each_way_wakes() {
    let engine = Engine::open_on(Sim::new(1), &options(false)).unwrap();
    let shared = &engine.shared;
    let account = engine.reserve_account();
    let mut batch = row(vec![1]);
    batch.accounts.push((account, "did:plc:one".to_string()));
    let is_durable = |what: &str, position: u64| {
        let until = Instant::now() + Duration::from_secs(5);
        while shared.log.durable() < position {
            assert!(Instant::now() < until, "{what}: nobody writes it");
            std::thread::sleep(Duration::from_millis(1));
        }
        // It sleeps again after that.
        std::thread::sleep(Duration::from_millis(50));
    };
    // The housekeeper has done what he does at a start.
    std::thread::sleep(Duration::from_millis(500));
    is_durable("a batch", taken(|| engine.submit(batch.clone())).0);
    is_durable("an empty one", taken(|| shared.touch()).0);
    taken(|| shared.roll());
    is_durable("a new file", engine.now().0);
    taken(|| shared.begin_alone(account));
    is_durable("an account by itself", engine.now().0);
    let position = engine.now().0;
    let files = store::batch::Files { account, top: 0, base: 0, forget: 0 };
    let _ = shared.submit_files(&files);
    assert!(engine.now().0 > position, "nothing was submitted");
    is_durable("an account's files", engine.now().0);
}
