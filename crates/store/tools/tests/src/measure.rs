//! What the benchmarks share.

use cbor::{Cid, Codec};
use mst::{BlockError, Blocks, Tree};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;
use store::{Batch, Change, Commit, Event, Head, Store, View};
use syntax::Tid;

/// The process's CPU time in microseconds, in user code and in the kernel, all threads.
pub fn cpu() -> (f64, f64) {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
    let fields: Vec<&str> = stat.rsplit(')').next().unwrap().split_whitespace().collect();
    // In hundredths of a second, so a run has to take some seconds of CPU.
    (fields[11].parse::<f64>().unwrap() * 1e4, fields[12].parse::<f64>().unwrap() * 1e4)
}

/// Bytes that this process handed to the kernel. (`write_bytes` in /proc/self/io is no use here: for 4 KB in a large folio Linux counts all of the
/// folio, up to 2 MB, though it writes only the 4 KB.)
pub fn written() -> u64 {
    let io = std::fs::read_to_string("/proc/self/io").unwrap();
    io.lines().find_map(|line| line.strip_prefix("wchar:")).unwrap().trim().parse().unwrap()
}

pub fn memory() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|line| line.starts_with("VmRSS")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse::<u64>().unwrap() / 1024
}

pub fn text(seed: &mut u64, length: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(length);
    while out.len() < length {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        out.extend_from_slice(&(*seed >> 16).to_le_bytes());
    }
    out.truncate(length);
    out
}

#[repr(C)]
struct Time {
    seconds: i64,
    nanoseconds: i64,
}

unsafe extern "C" {
    fn clock_gettime(clock: i32, time: *mut Time) -> i32;
}

/// This thread's CPU time in nanoseconds. (/proc/thread-self/schedstat has it too, but in steps of a millisecond.)
pub fn own_cpu() -> u64 {
    let mut time = Time { seconds: 0, nanoseconds: 0 };
    // 3 is CLOCK_THREAD_CPUTIME_ID.
    assert_eq!(unsafe { clock_gettime(3, &mut time) }, 0);
    time.seconds as u64 * 1_000_000_000 + time.nanoseconds as u64
}

/// What `act` costs this thread, for what takes a microsecond: many times in each of 9 rounds, and the fastest round counts, as others use the
/// same cores.
pub fn exact(name: &str, count: usize, mut act: impl FnMut(usize)) {
    let mut rounds: Vec<u64> = Vec::new();
    for round in 0..9 {
        let before = own_cpu();
        for index in 0..count {
            act(round * count + index);
        }
        rounds.push(own_cpu() - before);
    }
    rounds.sort();
    let each = |round: usize| rounds[round] as f64 / count as f64 / 1000.0;
    println!("{name}: {:.2} us of CPU, {:.2} in the middle round", each(0), each(4));
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64
}

pub fn measured<T>(name: &str, count: usize, act: impl FnOnce() -> T) -> T {
    let (cpu_before, io_before, start) = (cpu(), written(), Instant::now());
    let result = act();
    let (cpu_after, io_after, count_f) = (cpu(), written(), count as f64);
    println!(
        "{name}: {count} in {:.2} s; each: CPU {:.1} us (user {:.1}, kernel {:.1}), {:.0} B in write calls; {} MB of memory",
        start.elapsed().as_secs_f64(),
        (cpu_after.0 + cpu_after.1 - cpu_before.0 - cpu_before.1) / count_f,
        (cpu_after.0 - cpu_before.0) / count_f,
        (cpu_after.1 - cpu_before.1) / count_f,
        (io_after - io_before) as f64 / count_f,
        memory(),
    );
    result
}

/// Lets the housekeeper write what the log has to the accounts' files, by putting the clock forward. First the newest segment has to end, and then its
/// events have to be old enough.
pub fn move_to_files(store: &Store, ahead: &AtomicU64) {
    let start = Instant::now();
    while store.figures().tail > 0 {
        assert!(start.elapsed().as_secs() < 300, "still {:?}", store.figures());
        ahead.fetch_add(3_600_000, Ordering::Relaxed);
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

pub struct Nodes(HashMap<[u8; 32], Vec<u8>>);

impl Blocks for Nodes {
    fn get(&self, cid: &Cid) -> Result<Vec<u8>, BlockError> {
        self.0.get(&cid.digest).cloned().ok_or(BlockError::Missing)
    }
}

/// An account whose commits are made here.
pub struct Account {
    pub number: u32,
    pub tree: Tree,
    pub nodes: Nodes,
    pub head: Option<Head>,
    pub count: u64,
}

impl Account {
    pub fn new(number: u32) -> Account {
        Account { number, tree: Tree::empty(), nodes: Nodes(HashMap::new()), head: None, count: 0 }
    }

    pub fn key(&self, number: u64) -> Vec<u8> {
        format!("app.bsky.feed.post/{}", Tid::from_u64((1 << 50) + number * 1_000_003).to_text()).into_bytes()
    }

    /// A commit of `count` new posts, with its event. With a view, the tree is read from there.
    pub fn create(&mut self, count: usize, seed: &mut u64, rev: u64, view: Option<&View>) -> (Commit, Event) {
        if view.is_some() {
            self.tree = Tree::open(self.head.unwrap().data);
        }
        let mut changes = Vec::new();
        for _ in 0..count {
            self.count += 1;
            let mut record = Vec::new();
            cbor::write_bytes(&text(seed, 320), &mut record);
            changes.push((self.key(self.count), Some(record)));
        }
        let blocks = view.map(|view| view.blocks());
        self.write(changes, seed, rev, blocks.as_ref())
    }

    /// A commit with these records, or without them, and its event: a CAR with the commit, the new nodes and the records. The nodes come from `blocks`
    /// or from those that the account remembers.
    pub fn write<B: Blocks>(
        &mut self,
        wanted: Vec<(Vec<u8>, Option<Vec<u8>>)>,
        seed: &mut u64,
        rev: u64,
        blocks: Option<&B>,
    ) -> (Commit, Event) {
        let mut changes = Vec::new();
        for (key, record) in wanted {
            let record = record.map(|record| (Cid::of(Codec::DagCbor, &record), record));
            let result = match (&record, blocks) {
                (Some((cid, _)), Some(blocks)) => self.tree.put(blocks, &key, *cid),
                (Some((cid, _)), None) => self.tree.put(&self.nodes, &key, *cid),
                (None, Some(blocks)) => self.tree.remove(blocks, &key),
                (None, None) => self.tree.remove(&self.nodes, &key),
            };
            assert!(result.is_ok());
            changes.push(Change { key, record });
        }
        let mut new_nodes = Vec::new();
        let data = self.tree.finish(&mut new_nodes);
        for (cid, bytes) in &new_nodes {
            self.nodes.0.insert(cid.digest, bytes.clone());
        }
        let mut commit_block = Vec::new();
        cbor::write_bytes(&text(seed, 220), &mut commit_block);
        let cid = Cid::of(Codec::DagCbor, &commit_block);
        let mut car = Vec::new();
        car::write_header(&cid, &mut car);
        car::write_block(&cid, &commit_block, &mut car);
        for (cid, bytes) in &new_nodes {
            car::write_block(cid, bytes, &mut car);
        }
        for (cid, bytes) in changes.iter().filter_map(|change| change.record.as_ref()) {
            car::write_block(cid, bytes, &mut car);
        }
        let mut bytes = Vec::new();
        cbor::write_map(2, &mut bytes);
        cbor::write_text("seq", &mut bytes);
        bytes.push(0x1b);
        let seq_at = bytes.len();
        bytes.extend_from_slice(&[0; 8]);
        cbor::write_text("blocks", &mut bytes);
        cbor::write_bytes(&car, &mut bytes);
        let prev = self.head.map(|head| head.commit);
        let rev = Tid::from_u64(rev << 10);
        self.head = Some(Head { commit: cid, rev, data });
        let event = Event { account: self.number, bytes, seq_at, time_ms: now_ms() };
        (Commit { account: self.number, cid, prev, rev, data, commit_block, changes, new_nodes }, event)
    }
}

pub fn batch(commit: Commit, event: Event) -> Batch {
    Batch { commits: vec![commit], events: vec![event], ..Batch::empty() }
}
