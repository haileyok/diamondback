//! What a commit costs: CPU time and bytes written, with one submitter and with 32 that wait at once.
//!
//!     bench FOLDER [COMMITS] [ACCOUNTS] [RECORDS]
//!
//! It makes a store in FOLDER, gives each account a repo of RECORDS records, and measures creates of one record. The commits are made before the
//! clock starts, so only the store is measured. Whoever submits is one thread, as in the server: it keeps so many commits waiting, and submits the
//! next ones when the sync thread has called back.
//!
//! Before that and after it the store's clock is put forward by more than a day, so that the housekeeper writes everything that the log has to the
//! accounts' files, first whole repos and then what is new. At the end the store is closed and opened again, and what takes a few microseconds is
//! measured by itself: reads from files and from the log, `submit`, and a create as the server does it, whose tree is in the store. These reads may wait for the disk: on a busy
//! machine a page that was written a minute ago may be out of the cache.

use mst::Tree;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use store::{Batch, Options, Reads, Store};
use tests::measure::{Account, batch, exact, measured, move_to_files, now_ms};

/// Submits everything, with at most `most` commits waiting at a time.
fn run(store: &Store, batches: Vec<Batch>, most: u64) {
    let done = Arc::new(AtomicU64::new(0));
    let mut sent = 0;
    for batch in batches {
        while sent - done.load(Ordering::Acquire) >= most {
            std::thread::park();
        }
        let ticket = store.submit(batch).unwrap();
        sent += 1;
        let (done, caller) = (done.clone(), std::thread::current());
        store.when_durable(
            ticket,
            Box::new(move |result| {
                result.unwrap();
                done.fetch_add(1, Ordering::Release);
                caller.unpark();
            }),
        );
    }
    while done.load(Ordering::Acquire) < sent {
        std::thread::park();
    }
}

/// How large the accounts' files are. Each is written once and never changed.
fn sizes_of(folder: &Path) {
    for ending in [".base", ".top"] {
        let (mut count, mut bytes) = (0, 0);
        for inner in std::fs::read_dir(folder.join("accounts")).unwrap() {
            for file in std::fs::read_dir(inner.unwrap().path()).unwrap() {
                let file = file.unwrap();
                // The housekeeper may be removing one.
                if let (true, Ok(data)) = (file.file_name().to_string_lossy().ends_with(ending), file.metadata()) {
                    count += 1;
                    bytes += data.len();
                }
            }
        }
        println!("{count} files with the ending {ending}, {} bytes each", bytes / count.max(1));
    }
}

fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    let number = |index: usize, default: usize| arguments.get(index).map_or(default, |text| text.parse().unwrap());
    let folder = Path::new(&arguments[1]);
    let (commits, accounts, records) = (number(2, 4000), number(3, 500), number(4, 270));
    // The clock can be put forward, for the housekeeper.
    let ahead = Arc::new(AtomicU64::new(0));
    let mut options = Options::new();
    let there = ahead.clone();
    options.mark_ms = 1000;
    options.report = Arc::new(|text| println!("the store says: {text}"));
    options.clock = Arc::new(move || now_ms() + there.load(Ordering::Relaxed));
    options.steady = tests::forwards(options.clock.clone());
    let store = Store::open(folder, &options).unwrap();
    let mut seed = 7;
    let mut rev = 1 << 32;
    let mut all = Vec::new();
    let mut sizes = (0, 0);
    for index in 0..accounts {
        let number = store.reserve_account();
        let mut account = Account::new(number);
        rev += 1;
        let (commit, event) = account.create(records, &mut seed, rev, None);
        let mut first = batch(commit, event);
        first.accounts.push((number, format!("did:plc:bench{index:020}")));
        first.meta.push((number, b"account".to_vec(), Some(vec![7; 200])));
        while let Err(error) = store.submit(first.clone()) {
            assert!(tests::is_for_later(error), "{error:?}");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        all.push(account);
    }
    println!("{accounts} accounts with {records} records each");
    measured("the first files of an account", accounts, || move_to_files(&store, &ahead));
    sizes_of(folder);
    // The commits' bytes are in memory before anything is measured.
    let mut make = |all: &mut Vec<Account>, count: usize, sizes: &mut (usize, usize)| {
        let mut batches = Vec::with_capacity(count);
        for index in 0..count {
            rev += 1;
            let at = index * 7919 % all.len();
            let (commit, event) = all[at].create(1, &mut seed, rev, None);
            sizes.0 += event.bytes.len();
            sizes.1 += 1;
            batches.push(batch(commit, event));
        }
        batches
    };
    std::thread::sleep(std::time::Duration::from_millis(500));
    measured("nobody submits, for a second", 1, || std::thread::sleep(std::time::Duration::from_secs(1)));
    for most in [1, 32, 1, 32] {
        let batches = make(&mut all, commits, &mut sizes);
        measured(&format!("{most:>2} waiting"), commits, || run(&store, batches, most));
    }
    println!("an event has {} bytes on average", sizes.0 / sizes.1);
    // Fewer than may wait for the disk at once.
    let few = commits.min(3000);
    let batches = make(&mut all, few, &mut sizes);
    measured("all at once, until submit is done", few, || {
        for batch in batches {
            store.submit(batch).unwrap();
        }
    });
    measured("an account's files after these", accounts, || move_to_files(&store, &ahead));
    sizes_of(folder);
    let batches = make(&mut all, commits, &mut sizes);
    measured("32 waiting", commits, || run(&store, batches, 32));
    measured("close", 1, || store.close().unwrap());
    drop(store);
    let store = measured("open", 1, || Store::open(folder, &options).unwrap());
    // The files have each account's first records, and the log its last one.
    let read = |name: &str, in_log: bool| {
        exact(&format!("a record in {name}"), 20_000, |index| {
            let account = &all[index % all.len()];
            let view = store.view(account.number, Reads::Wait).unwrap();
            let at = if in_log { account.count } else { 1 + index as u64 * 31 % records as u64 };
            assert!(matches!(view.record(&account.key(at)), Ok(Some(_))));
        });
        exact(&format!("the nodes on the way to a record in {name}"), 5_000, |index| {
            let account = &all[index % all.len()];
            let view = store.view(account.number, Reads::Wait).unwrap();
            let at = if in_log { account.count } else { 1 + index as u64 * 31 % records as u64 };
            let mut tree = Tree::open(account.head.unwrap().data);
            assert!(matches!(tree.get(&view.blocks(), &account.key(at)), Ok(Some(_))));
        });
    };
    let row = |name: &str| {
        exact(&format!("a row of 200 bytes from {name}"), 20_000, |index| {
            let view = store.view(all[index % all.len()].number, Reads::Wait).unwrap();
            assert!(matches!(view.meta(b"account"), Ok(Some(_))));
        });
    };
    read("a file", false);
    read("the log", true);
    row("a file");
    for account in &all {
        store.submit(Batch { meta: vec![(account.number, b"account".to_vec(), Some(vec![8; 200]))], ..Batch::empty() }).unwrap();
    }
    std::thread::sleep(std::time::Duration::from_millis(500));
    row("the log");
    let mut batches: Vec<Option<Batch>> = make(&mut all, 9 * 1000, &mut sizes).into_iter().map(Some).collect();
    exact("submit", 1000, |index| {
        store.submit(batches[index].take().unwrap()).unwrap();
    });
    exact("a create, with the tree from the store", 1000, |index| {
        rev += 1;
        let at = index * 7919 % all.len();
        let view = store.view(all[at].number, Reads::Wait).unwrap();
        let (commit, event) = all[at].create(1, &mut seed, rev, Some(&view));
        store.submit(batch(commit, event)).unwrap();
    });
    // Four accounts: a commit for each record, all in one commit, ten times as many, and the first one, which is in its files.
    let mut others = Vec::new();
    for (count, each) in [(1000, 1), (1, 1000), (1, 10_000)] {
        let mut account = Account::new(store.reserve_account());
        for index in 0..count {
            rev += 1;
            let (commit, event) = account.create(each, &mut seed, rev, None);
            let mut batch = batch(commit, event);
            if index == 0 {
                batch.accounts.push((account.number, format!("did:plc:other{}", account.number)));
            }
            run(&store, vec![batch], 1);
        }
        others.push(account);
    }
    let in_log = [("the log, a commit each", 1000), ("the log, one commit", 1000), ("the log, one commit", 10_000)];
    let in_log = in_log.iter().zip(&others).map(|((name, count), account)| (*name, account, *count));
    for (name, account, count) in [("its files", &all[0], records)].into_iter().chain(in_log) {
        exact(&format!("a list of 100 from {name}"), 500, |index| {
            let view = store.view(account.number, Reads::Wait).unwrap();
            let after = account.key(1 + (index as u64 * 37) % (count as u64 - 101));
            assert_eq!(view.list(b"app.bsky.feed.post/", Some(&after), 100, usize::MAX, false).unwrap().records.len(), 100);
        });
        exact(&format!("an export of {count} records from {name}"), 10, |_| {
            let mut export = store.view(account.number, Reads::Wait).unwrap().export(None);
            while export.next(1 << 16, Reads::Wait).unwrap().is_some() {}
        });
    }
    store.close().unwrap();
}
