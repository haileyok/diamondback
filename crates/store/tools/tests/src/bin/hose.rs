//! What the firehose costs in the store: a commit that 100 consumers wait for, what one of them asks, and one that is behind and catches up.
//!
//!     hose FOLDER [COMMITS] [CONSUMERS]
//!
//! It makes a store in FOLDER. As in the server, whoever is woken asks again and again until there is nothing more. All consumers are one thread here, so the
//! cost of waking a thread for each isn't in it, nor what the sockets cost.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use store::{Batch, Gap, Options, Position, Reads, Store};
use tests::measure::{batch, exact, measured, Account};

const ACCOUNTS: usize = 100;
const ROOM: usize = 1 << 20;

/// All that there is behind `at`. Gives how many events that were.
fn catch_up(store: &Store, at: &mut Position) -> u64 {
    let mut count = 0;
    loop {
        let found = store.events_after(*at, ROOM, Reads::Wait).unwrap();
        assert!(found.gap == Gap::None);
        *at = found.next;
        if found.events.is_empty() {
            return count;
        }
        count += found.events.len() as u64;
    }
}

/// Each commit is durable before the next one is submitted, and each consumer has its event.
fn run(store: &Store, batches: Vec<Batch>, consumers: &mut [Position], woken: &AtomicU64) {
    for batch in batches {
        let before = woken.load(Ordering::Acquire);
        let ticket = store.submit(batch).unwrap();
        let caller = std::thread::current();
        let done = Arc::new(AtomicU64::new(0));
        let is_done = done.clone();
        store.when_durable(
            ticket,
            Box::new(move |result| {
                result.unwrap();
                is_done.store(1, Ordering::Release);
                caller.unpark();
            }),
        );
        while done.load(Ordering::Acquire) == 0 || woken.load(Ordering::Acquire) == before {
            std::thread::park_timeout(std::time::Duration::from_millis(1));
        }
        for at in consumers.iter_mut() {
            assert_eq!(catch_up(store, at), 1);
        }
    }
}

fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    let number = |index: usize, default: usize| arguments.get(index).map_or(default, |text| text.parse().unwrap());
    let (commits, consumers) = (number(2, 4000), number(3, 100));
    let mut options = Options::new();
    options.report = Arc::new(|text| println!("the store says: {text}"));
    let folder = Path::new(&arguments[1]);
    let store = Store::open(folder, &options).unwrap();
    let woken = Arc::new(AtomicU64::new(0));
    let (wakes, caller) = (woken.clone(), std::thread::current());
    store.on_events(Box::new(move || {
        wakes.fetch_add(1, Ordering::Release);
        caller.unpark();
    }));

    let (mut seed, mut rev) = (7, 1 << 32);
    let mut all = Vec::new();
    for index in 0..ACCOUNTS {
        let number = store.reserve_account();
        let mut account = Account::new(number);
        rev += 1;
        let (commit, event) = account.create(270, &mut seed, rev, None);
        let mut first = batch(commit, event);
        first.accounts.push((number, format!("did:plc:bench{index:020}")));
        run(&store, vec![first], &mut [], &woken);
        all.push(account);
    }
    let mut make = |count: usize| {
        let mut batches = Vec::with_capacity(count);
        for index in 0..count {
            rev += 1;
            let at = index * 7919 % all.len();
            let (commit, event) = all[at].create(1, &mut seed, rev, None);
            batches.push(batch(commit, event));
        }
        batches
    };
    let last = || store.last_event().unwrap();
    for round in 0..4 {
        let count = if round % 2 == 0 { 0 } else { consumers };
        let batches = make(commits);
        let mut places = vec![last(); count];
        measured(&format!("a commit for {count:>3} consumers"), commits, || run(&store, batches, &mut places, &woken));
    }
    let mut start = Position(0);
    catch_up(&store, &mut start);
    // Of the last one, and that there is nothing more.
    let before = last();
    run(&store, make(1), &mut [], &woken);
    exact("the event that just came", 100_000, |_| {
        assert_eq!(store.events_after(before, ROOM, Reads::Cached).unwrap().events.len(), 1);
    });
    let end = last();
    exact("nothing", 100_000, |_| assert!(store.events_after(end, ROOM, Reads::Cached).unwrap().events.is_empty()));
    let count = (ACCOUNTS + 4 * commits + 1) as f64;
    exact("a consumer that begins with the first event", 20, |_| assert_eq!(catch_up(&store, &mut Position(0)) as f64, count));
    println!("that is for {count} events");
    store.close().unwrap();
}
