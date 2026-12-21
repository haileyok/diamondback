//! How long `submit` waits while consumers ask from before many events of accounts that are gone.
//!
//!     crowd FOLDER [EVENTS] [CONSUMERS]
//!
//! It makes a store in FOLDER with one event that anybody gets, EVENTS of accounts that are deleted then, and one more. Each consumer asks what comes after the
//! first one, again and again, first without waiting for the disk and then with, as the server does. Each round is EACH batches, or as many as go in within LONGEST.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use store::{Batch, Event, Options, ReadError, Reads, Store};

const SEQ: usize = 5;
const ACCOUNTS: usize = 1000;
const EACH: usize = 3000;
const LONGEST: Duration = Duration::from_secs(30);

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64
}

fn event(account: u32) -> Event {
    Event { account, bytes: [vec![0; SEQ - 1], vec![0x1b], vec![0; 100]].concat(), seq_at: SEQ, time_ms: now_ms() }
}

fn show(what: &str, mut times: Vec<f64>) {
    times.sort_by(f64::total_cmp);
    let at = |part: f64| times[((times.len() - 1) as f64 * part) as usize];
    println!("{what}: middle {:.3} ms, 99% {:.3}, longest {:.3}, of {}", at(0.5), at(0.99), at(1.0), times.len());
}

fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    let number = |index: usize, default: usize| arguments.get(index).map_or(default, |text| text.parse().unwrap());
    let (events, consumers) = (number(2, 500_000), number(3, 10));
    let mut options = Options::new();
    options.report = Arc::new(|text| println!("the store says: {text}"));
    let store = Store::open(Path::new(&arguments[1]), &options).unwrap();
    // The next one, once a store that is full has room again.
    let submit = |batch: Batch| {
        while store.submit(batch.clone()).is_err() {
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let living = store.reserve_account();
    let accounts = vec![(living, "did:plc:living".to_string())];
    submit(Batch { accounts, events: vec![event(living)], ..Batch::empty() });
    let first = loop {
        match store.last_event() {
            Some(first) => break first,
            None => std::thread::sleep(Duration::from_millis(1)),
        }
    };
    let gone: Vec<u32> = (0..ACCOUNTS).map(|_| store.reserve_account()).collect();
    submit(Batch { accounts: gone.iter().map(|number| (*number, format!("did:plc:gone{number}"))).collect(), ..Batch::empty() });
    for from in (0..events).step_by(1000) {
        submit(Batch { events: (from..from + 1000).map(|index| event(gone[index * 79 % ACCOUNTS])).collect(), ..Batch::empty() });
    }
    submit(Batch { deletions: gone, ..Batch::empty() });
    submit(Batch { events: vec![event(living)], ..Batch::empty() });
    // Until the deletions are durable somebody still gets the others.
    let end = loop {
        match store.events_after(first, 1, Reads::Wait) {
            Ok(found) if found.events.len() == 1 && Some(found.next) == store.last_event() => break found.next,
            _ => std::thread::sleep(Duration::from_millis(20)),
        }
    };

    for count in [0, consumers, 0, consumers] {
        let (is_over, cold) = (AtomicBool::new(false), AtomicU64::new(0));
        let ask = || {
            let mut times = vec![];
            while !is_over.load(Ordering::Relaxed) {
                let start = Instant::now();
                let mut found = store.events_after(first, 1, Reads::Cached);
                if matches!(found, Err(ReadError::Cold)) {
                    cold.fetch_add(1, Ordering::Relaxed);
                    found = store.events_after(first, 1, Reads::Wait);
                }
                assert_eq!(found.ok().unwrap().next, end);
                times.push(start.elapsed().as_secs_f64() * 1000.0);
            }
            times
        };
        let (submits, answers) = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..count).map(|_| scope.spawn(ask)).collect();
            let (mut times, began) = (vec![], Instant::now());
            for index in (0..EACH).take_while(|_| began.elapsed() < LONGEST) {
                std::thread::sleep(Duration::from_micros(500));
                let batch = Batch { meta: vec![(0, vec![index as u8], Some(vec![1; 200]))], ..Batch::empty() };
                let start = Instant::now();
                store.submit(batch).unwrap();
                times.push(start.elapsed().as_secs_f64() * 1000.0);
            }
            is_over.store(true, Ordering::Relaxed);
            (times, threads.into_iter().flat_map(|thread| thread.join().unwrap()).collect::<Vec<f64>>())
        });
        println!("{count} consumers behind {events} events that nobody gets");
        show("  submit", submits);
        if count > 0 {
            show("  an answer", answers);
            println!("  {} times it was too much without the disk", cold.load(Ordering::Relaxed));
        }
    }
    store.close().unwrap();
}
