//! What one batch with a whole repo in it costs the others.
//!
//!     import FOLDER RECORDS BYTES ROWS
//!
//! One account gets RECORDS records of BYTES bytes and ROWS rows in a single batch, which the event that tells of it doesn't contain. Meanwhile
//! another thread creates a record in other accounts every two milliseconds, and waits until each is on the disk.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use store::{Options, Reads, Store, Ticket};
use tests::measure::{Account, batch, memory, move_to_files, now_ms, own_cpu, text};

/// What the housekeeper's thread has used of the CPU, in seconds.
fn keeper() -> f64 {
    let mut found = 0.0;
    for entry in std::fs::read_dir("/proc/self/task").unwrap().flatten() {
        let read = |name: &str| std::fs::read_to_string(entry.path().join(name)).unwrap_or_default();
        if read("comm").trim() == "store-keep" {
            found += read("schedstat").split_whitespace().next().unwrap().parse::<f64>().unwrap() / 1e9;
        }
    }
    found
}

fn wait(store: &Store, ticket: Ticket) {
    let (tell, told) = std::sync::mpsc::channel();
    store.when_durable(ticket, Box::new(move |result| tell.send(result).unwrap()));
    told.recv().unwrap().unwrap();
}

fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    let number = |index: usize, default: u64| arguments.get(index).map_or(default, |text| text.parse().unwrap());
    let (records, bytes, rows) = (number(2, 60_000), number(3, 200), number(4, 60_000));
    let ahead = Arc::new(AtomicU64::new(0));
    let later = ahead.clone();
    let mut options = Options::new();
    options.clock = Arc::new(move || now_ms() + later.load(Ordering::Relaxed));
    options.steady = tests::forwards(options.clock.clone());
    let store = Arc::new(Store::open(Path::new(&arguments[1]), &options).unwrap());
    let mut seed = 7;
    let mut start = |count: usize, seed: &mut u64| {
        let mut account = Account::new(store.reserve_account());
        let (commit, event) = account.create(count, seed, 1 << 32, None);
        let mut first = batch(commit, event);
        first.accounts.push((account.number, format!("did:plc:import{:018}", account.number)));
        let ticket = store.submit(first).unwrap();
        wait(&store, ticket);
        account
    };
    let mut others: Vec<Account> = (0..100).map(|_| start(100, &mut seed)).collect();
    let mut account = start(1, &mut seed);
    move_to_files(&store, &ahead);

    let mut wanted = Vec::new();
    for _ in 0..records {
        account.count += 1;
        let mut record = Vec::new();
        cbor::write_bytes(&text(&mut seed, bytes as usize), &mut record);
        wanted.push((account.key(account.count), Some(record)));
    }
    let (commit, _) = account.write::<tests::measure::Nodes>(wanted, &mut seed, 1 << 33, None);
    let nodes: usize = commit.new_nodes.iter().map(|node| node.1.len()).sum();
    let count = commit.new_nodes.len();
    // The new commit alone, as a `#sync` has it.
    let (_, mut event) = Account::new(account.number).create(1, &mut seed, 1, None);
    event.time_ms = now_ms();
    let mut import = batch(commit, event);
    for row in 0..rows {
        import.meta.push((account.number, format!("x/app.bsky.feed.post/{row:013}").into_bytes(), Some(text(&mut seed, 60))));
    }

    let (is_over, is_there) = (Arc::new(AtomicBool::new(false)), store.clone());
    let done = is_over.clone();
    let begin = Instant::now();
    let other = std::thread::spawn(move || {
        let (mut seed, mut waits) = (99, Vec::new());
        for index in 0.. {
            if done.load(Ordering::Relaxed) {
                break;
            }
            let (commit, event) = others[index % 100].create(1, &mut seed, (1 << 34) + index as u64, None);
            let next = batch(commit, event);
            let start = Instant::now();
            let ticket = is_there.submit(next).unwrap();
            let submitted = start.elapsed();
            wait(&is_there, ticket);
            waits.push((start.duration_since(begin), submitted, start.elapsed()));
            std::thread::sleep(Duration::from_millis(2));
        }
        waits
    });
    std::thread::sleep(Duration::from_secs(2));
    let (from, cpu) = (begin.elapsed(), own_cpu());
    let before = store.figures().end;
    let ticket = store.submit(import).unwrap();
    let (submitted, cpu) = (begin.elapsed() - from, own_cpu() - cpu);
    let size = store.figures().end - before;
    wait(&store, ticket);
    let durable = begin.elapsed() - from;
    std::thread::sleep(Duration::from_secs(2));
    is_over.store(true, Ordering::Relaxed);
    let waits = other.join().unwrap();
    println!("{records} records of {bytes} bytes, {rows} rows, {count} nodes of {nodes} bytes; {:.1} MB in the log", size as f64 / 1e6);
    println!("submit: {submitted:.1?}, {:.1} ms of CPU; on the disk after {durable:.1?}; {} MB of memory", cpu as f64 / 1e6, memory());
    let is_near = |at: &Duration| *at + Duration::from_millis(500) > from && *at < from + durable;
    for (name, near) in [("else", false), ("around the import", true)] {
        let mut part: Vec<_> = waits.iter().filter(|wait| is_near(&wait.0) == near).collect();
        part.sort_by_key(|wait| wait.1);
        let submit = (part[part.len() / 2].1, part.last().unwrap().1);
        part.sort_by_key(|wait| wait.2);
        println!("another create, {name}: submit {:.2?}, at most {:.2?}; on the disk {:.2?}, at most {:.2?}; {} of them",
            submit.0, submit.1, part[part.len() / 2].2, part.last().unwrap().2, part.len());
    }
    let (used, tail) = (keeper(), store.figures().tail);
    move_to_files(&store, &ahead);
    println!("the housekeeper needs {:.2} s of CPU to move {:.0} MB of tail to files", keeper() - used, tail as f64 / 1e6);
    let view = store.view(account.number, Reads::Wait).unwrap();
    assert!(view.record(&account.key(1)).ok().flatten().is_some() && view.record(&account.key(account.count)).ok().flatten().is_some());
    store.close().unwrap();
}
