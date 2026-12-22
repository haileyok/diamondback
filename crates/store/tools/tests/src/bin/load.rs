//! How many commits the store takes for as long as one likes, when the housekeeper has to keep up.
//!
//!     load FOLDER ACCOUNTS RECORDS COMMITS TAIL_MB [WRITERS] [PER_SECOND]
//!
//! ACCOUNTS accounts get RECORDS records each, and their files. Then WRITERS threads create one record after the other, each in an account that is drawn
//! at random, as fast as they can or PER_SECOND together. TAIL_MB is `Options::tail_bytes`, whose default is 256: with a tenth of that and a tenth of the
//! accounts each account's part of it is the same, and the state that lasts is there ten times sooner. When the store is full, a writer waits a
//! millisecond and tries again.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use store::{Options, Store};
use tests::measure::{Account, batch, memory, move_to_files, now_ms, written};

/// How many commits of one writer may wait for the disk, like the requests that a server has open.
const OPEN: u64 = 64;

/// What each of the store's threads has used of the CPU, in seconds, and how long it was ready and got none.
fn threads() -> BTreeMap<String, (f64, f64)> {
    let mut found = BTreeMap::new();
    for entry in std::fs::read_dir("/proc/self/task").unwrap().flatten() {
        let read = |name: &str| std::fs::read_to_string(entry.path().join(name)).unwrap_or_default();
        let name = read("comm").trim().to_string();
        let times: Vec<f64> = read("schedstat").split_whitespace().map(|text| text.parse::<f64>().unwrap() / 1e9).collect();
        let sum = found.entry(name).or_insert((0.0, 0.0));
        sum.0 += times.first().unwrap_or(&0.0);
        sum.1 += times.get(1).unwrap_or(&0.0);
    }
    found
}

fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    let number = |index: usize, default: u64| arguments.get(index).map_or(default, |text| text.parse().unwrap());
    let (accounts, records, commits, tail) = (number(2, 10_000), number(3, 20), number(4, 300_000), number(5, 26));
    let (writers, per_second) = (number(6, 2), number(7, 0));
    let ahead = Arc::new(AtomicU64::new(0));
    let there = ahead.clone();
    let mut options = Options::new();
    options.mark_ms = 1000;
    options.clock = Arc::new(move || now_ms() + there.load(Ordering::Relaxed));
    options.steady = tests::forwards(options.clock.clone());
    let start = Store::open(Path::new(&arguments[1]), &options).unwrap();
    let mut seed = 7;
    let mut all: Vec<Vec<Account>> = (0..writers).map(|_| Vec::new()).collect();
    for index in 0..accounts {
        let mut account = Account::new(start.reserve_account());
        let (commit, event) = account.create(records as usize, &mut seed, (1 << 32) + index, None);
        let mut first = batch(commit, event);
        first.accounts.push((account.number, format!("did:plc:load{index:020}")));
        while let Err(error) = start.submit(first.clone()) {
            assert!(tests::is_for_later(error), "{error:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
        all[(index % writers) as usize].push(account);
    }
    move_to_files(&start, &ahead);
    start.close().unwrap();
    drop(start);
    // From here on with the limits that are to be tried, and a clock that goes as clocks do.
    options.tail_bytes = (tail as usize) << 20;
    options.mark_ms = 10_000;
    let store = Arc::new(Store::open(Path::new(&arguments[1]), &options).unwrap());
    println!("{accounts} accounts with {records} records, a tail of {tail} MB, {writers} writers, {} MB of memory", memory());

    let (taken, refused, is_over) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)));
    let begin = Instant::now();
    let mut handles = Vec::new();
    for (writer, mut mine) in all.into_iter().enumerate() {
        let (store, taken, refused) = (store.clone(), taken.clone(), refused.clone());
        let is_over = is_over.clone();
        let write = move || {
            let mut seed = 1000 + writer as u64;
            let mut random = tests::random(77 + writer as u64);
            let done = Arc::new(AtomicU64::new(0));
            let mut sent = 0;
            for index in 0..commits / writers {
                if per_second > 0 {
                    let due = Duration::from_secs_f64((index * writers) as f64 / per_second as f64);
                    std::thread::sleep(due.saturating_sub(begin.elapsed()));
                }
                let at = random() as usize % mine.len();
                let (commit, event) = mine[at].create(1, &mut seed, (1 << 40) + index, None);
                let mut next = batch(commit, event);
                let ticket = loop {
                    let again = next.clone();
                    match store.submit(next) {
                        Ok(ticket) => break ticket,
                        Err(error) if tests::is_for_later(error) => {
                            refused.fetch_add(1, Ordering::Relaxed);
                            std::thread::sleep(Duration::from_millis(1));
                            next = again;
                        }
                        Err(error) => panic!("{error:?}"),
                    }
                };
                taken.fetch_add(1, Ordering::Relaxed);
                sent += 1;
                let (count, caller) = (done.clone(), std::thread::current());
                store.when_durable(
                    ticket,
                    Box::new(move |result| {
                        result.unwrap();
                        count.fetch_add(1, Ordering::Release);
                        caller.unpark();
                    }),
                );
                while sent - done.load(Ordering::Acquire) >= OPEN {
                    std::thread::park();
                }
            }
            is_over.store(true, Ordering::Relaxed);
        };
        handles.push(std::thread::Builder::new().name("writer".to_string()).spawn(write).unwrap());
    }
    println!("  second   taken/s   refused/s   tail MB  CPU: housekeeper             sync          writers   MB/s written");
    let step = Duration::from_secs(2);
    let mut last = (Instant::now(), 0, 0, threads(), written());
    while !is_over.load(Ordering::Relaxed) {
        std::thread::sleep(step);
        let now = (Instant::now(), taken.load(Ordering::Relaxed), refused.load(Ordering::Relaxed), threads(), written());
        let seconds = (now.0 - last.0).as_secs_f64();
        // Of a second, how much it ran, and how much it was kept waiting by others on this machine.
        let used = |name: &str| {
            let of = |all: &BTreeMap<String, (f64, f64)>| all.get(name).copied().unwrap_or((0.0, 0.0));
            let (is, was) = (of(&now.3), of(&last.3));
            format!("{:3.0} % ({:.0} %)", (is.0 - was.0) / seconds * 100.0, (is.1 - was.1) / seconds * 100.0)
        };
        println!(
            "{:8.0} {:9.0} {:11.0} {:9.1} {:>16} {:>16} {:>16} {:9.1}",
            begin.elapsed().as_secs_f64(),
            (now.1 - last.1) as f64 / seconds,
            (now.2 - last.2) as f64 / seconds,
            store.figures().tail as f64 / (1 << 20) as f64,
            used("store-keep"),
            used("store-sync"),
            used("writer"),
            (now.4 - last.4) as f64 / seconds / 1e6,
        );
        last = now;
    }
    for handle in handles {
        handle.join().unwrap();
    }
    println!("{} commits in {:.0} s, {} MB of memory", taken.load(Ordering::Relaxed), begin.elapsed().as_secs_f64(), memory());
}
