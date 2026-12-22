//! How long a start takes, and how much memory it needs.
//!
//!     start make FOLDER ACCOUNTS RECORDS COMMITS [log]     makes a store, and ends without closing it
//!     start open FOLDER [close]                       opens it, and closes it or not
//!
//! `make` gives each account a repo of RECORDS records, lets the housekeeper write them to the accounts' files, and then submits COMMITS commits of one
//! record each, which stay in the log. The records are small, as their size doesn't matter for a start. With `log` nothing is written to files, but for
//! what the limit of the memory asks for, so the next start has as much to read as it can come to.

use cbor::{Cid, Codec};
use mst::Tree;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use store::{Batch, Change, Commit, Event, Options, Position, Reads, Store};
use syntax::Tid;
use tests::measure::{cpu, measured, memory, move_to_files, now_ms, text};

/// `ahead`: by how much the clock is.
fn options(ahead: &Arc<AtomicU64>) -> Options {
    let mut options = Options::new();
    options.mark_ms = 1000;
    options.report = Arc::new(|text| println!("the store says: {text}"));
    let ahead = ahead.clone();
    options.clock = Arc::new(move || now_ms() + ahead.load(Ordering::Relaxed));
    options.steady = tests::forwards(options.clock.clone());
    options
}

/// A commit of `count` new records of an account that has `from` of them.
fn commit(store: &Store, account: u32, from: usize, count: usize, seed: &mut u64) -> Batch {
    let view = store.view(account, Reads::Wait);
    let head = view.as_ref().and_then(|view| view.head());
    let mut tree = head.map_or_else(Tree::empty, |head| Tree::open(head.data));
    let mut changes = Vec::with_capacity(count);
    let mut put = |key: &[u8], cid: Cid| match &view {
        Some(view) => tree.put(&view.blocks(), key, cid).ok().unwrap(),
        None => tree.put(&Nothing, key, cid).ok().unwrap(),
    };
    for index in from..from + count {
        let key = format!("app.bsky.feed.like/{}", Tid::from_u64((1 << 50) + index as u64 * 1_000_003).to_text()).into_bytes();
        let mut record = Vec::new();
        cbor::write_bytes(&text(seed, 40), &mut record);
        let cid = Cid::of(Codec::DagCbor, &record);
        put(&key, cid);
        changes.push(Change { key, record: Some((cid, record)) });
    }
    let mut new_nodes = Vec::new();
    let data = tree.finish(&mut new_nodes);
    let mut commit_block = Vec::new();
    cbor::write_bytes(&text(seed, 200), &mut commit_block);
    let cid = Cid::of(Codec::DagCbor, &commit_block);
    let rev = Tid::from_u64((1 << 45) + ((from + count) as u64) * 1024);
    let mut bytes = vec![0x1b, 0, 0, 0, 0, 0, 0, 0, 0];
    bytes.extend_from_slice(&text(seed, 1500));
    Batch {
        commits: vec![Commit { account, cid, prev: head.map(|head| head.commit), rev, data, commit_block, changes, new_nodes }],
        events: vec![Event { account, bytes, seq_at: 1, time_ms: now_ms() }],
        ..Batch::empty()
    }
}

struct Nothing;

impl mst::Blocks for Nothing {
    fn get(&self, _: &Cid) -> Result<Vec<u8>, mst::BlockError> {
        Err(mst::BlockError::Missing)
    }
}

fn submit(store: &Store, batch: Batch) {
    while let Err(error) = store.submit(batch.clone()) {
        assert!(tests::is_for_later(error), "{error:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn make(folder: &Path, accounts: usize, records: usize, commits: usize, in_log: bool) {
    let ahead = Arc::new(AtomicU64::new(0));
    let store = Store::open(folder, &options(&ahead)).unwrap();
    let mut seed = 7;
    let mut numbers = Vec::with_capacity(accounts);
    measured("an account", accounts, || {
        for index in 0..accounts {
            let number = store.reserve_account();
            let mut first = commit(&store, number, 0, records, &mut seed);
            first.accounts.push((number, format!("did:plc:start{index:019}")));
            submit(&store, first);
            numbers.push(number);
            if index % 2500 == 2499 && !in_log {
                // So that the log doesn't get larger than all files together.
                move_to_files(&store, &ahead);
            }
        }
    });
    if !in_log {
        measured("the last files", accounts, || move_to_files(&store, &ahead));
    }
    // A checkpoint is due by its age too.
    std::thread::sleep(Duration::from_secs(3));
    measured("a commit", commits, || {
        for index in 0..commits {
            let which = index * 7919 % accounts;
            submit(&store, commit(&store, numbers[which], records + index / accounts, 1, &mut seed));
        }
    });
    println!("{:?}", store.figures());
    std::fs::write(folder.with_extension("ahead"), ahead.load(Ordering::Relaxed).to_string()).unwrap();
    std::thread::sleep(Duration::from_secs(1));
    // Without closing it.
    std::process::exit(0);
}

fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    let folder = Path::new(&arguments[2]);
    if arguments[1] == "make" {
        let number = |index: usize| arguments[index].parse().unwrap();
        return make(folder, number(3), number(4), number(5), arguments.len() > 6);
    }
    let ahead = std::fs::read_to_string(folder.with_extension("ahead")).unwrap().parse().unwrap();
    let before = (cpu(), memory(), Instant::now());
    let store = Store::open(folder, &options(&Arc::new(AtomicU64::new(ahead)))).unwrap();
    let time = before.2.elapsed();
    let after = (cpu(), memory());
    println!(
        "open: {:.2} s; CPU {:.2} s in user code and {:.2} s in the kernel; memory {} MB, and {} MB before; {:?}",
        time.as_secs_f64(),
        (after.0.0 - before.0.0) / 1e6,
        (after.0.1 - before.0.1) / 1e6,
        after.1,
        before.1,
        store.figures(),
    );
    let accounts = store.accounts_after(None, usize::MAX);
    let start = Instant::now();
    let mut records = 0;
    for (number, _) in accounts.iter().step_by(accounts.len() / 100 + 1) {
        let view = store.view(*number, Reads::Wait).unwrap();
        records += view.list(b"", None, 100, usize::MAX, true).ok().unwrap().records.len();
    }
    println!("{} accounts; the last {records} records of some of them in {} ms", accounts.len(), start.elapsed().as_millis());
    println!("events: {} in the first MB", store.events_after(Position(0), 1 << 20, Reads::Wait).ok().unwrap().events.len());
    if arguments.get(3).is_some_and(|argument| argument == "close") {
        store.close().unwrap();
    } else {
        std::process::exit(0);
    }
}
