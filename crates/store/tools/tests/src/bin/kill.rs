//! Kills a process that writes to a store, again and again, and looks whether everything is there that it was told is durable.
//!
//!     kill FOLDER ROUNDS [SEED] [quiet] [slow]
//!
//! It makes a store in FOLDER, and starts itself as the writer: some threads that submit batches for twelve streams, without waiting for one before
//! the next. The writer prints each batch that the store calls durable, and each event that a subscriber gets. After a random time it is killed with
//! SIGKILL. Then the next writer goes on, or this process opens the store and compares all of it with what it should be.
//!
//! What the `k`th batch of a stream does follows from the two numbers and from the keys that there are, so one number for each stream says everything:
//! how many of its batches happened. Each batch also writes that number to a row of owner 0, so a batch that happened in part shows.
//!
//! This has the real files, threads and syscalls that the simulated disk stands in for. It can't show what a power failure leaves: a killed process has
//! handed everything to the kernel. With `quiet` the housekeeper has nothing to do. Otherwise a second is a long time for it.
//!
//! What the store forgets of old events is only in memory until the next checkpoint. So some may be back after a start, and that is right: as many as
//! there are, none is missing between them, and none is of an account that was deleted. The last line says how often that happened.
//!
//! The store may also forget events that a reader hasn't come to yet, and then it says so. Readers are the writer's subscriber and this process, which
//! reads all events of a store that it has just opened. Each time that one jumps in a stream, the store must have told it of a gap right there, or the
//! events that it passed over are of a deleted account. With `slow` both take small pages and pause after each, so that the housekeeper overtakes them.
//! With `quiet` nothing is forgotten, so there must be no gap at all. The two go together.

use cbor::{Cid, Codec};
use mst::{BlockError, Blocks, Step, Tree, Walk};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use store::{Batch, Change, Commit, Event, Gap, Head, Options, Position, Reads, Store};
use syntax::Tid;
use tests::random;

const STREAMS: usize = 12;
const THREADS: usize = 3;
/// How many batches of a stream may wait for the disk at once.
const AHEAD: u64 = 12;
/// A block of a repo is larger than this only if it is one of the few large records.
const PIECE: usize = 100_000;
/// Where an event has its `seq`.
const SEQ: usize = 13;

fn options(quiet: bool) -> Options {
    let mut options = Options::new();
    options.report = Arc::new(|text| eprintln!("the store says: {text}"));
    if quiet {
        options.segment_bytes = 8 << 20;
        return options;
    }
    options.segment_bytes = 1 << 20;
    options.segment_age_ms = 700;
    options.keep_events_ms = 1500;
    options.event_bytes = 200_000;
    options.tail_bytes = 2 << 20;
    options.base_bytes = 8_000;
    options.forget_after_ms = 3000;
    options.checkpoint_bytes = 3 << 20;
    options.checkpoint_age_ms = 500;
    options.mark_ms = 50;
    options.round = 5;
    options.open_files = 8;
    options
}

/// How a reader takes its events: the bytes of a page, and the pause after it.
fn pace(slow: bool, page: usize) -> (usize, Duration) {
    if slow { (1 << 14, Duration::from_millis(3)) } else { (page, Duration::ZERO) }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64
}

// ---- What a stream does

/// An account and those that follow on it, as each may be deleted.
struct Stream {
    index: usize,
    /// How many batches there were.
    count: u64,
    /// The account that there is now, and the batch that made it.
    did: Option<String>,
    /// The batch that deleted the last one before it.
    deleted: u64,
    /// All batches that deleted one, since this process has it.
    deletions: Vec<u64>,
    records: BTreeMap<Vec<u8>, (Cid, Vec<u8>, Tid)>,
    rows: BTreeMap<Vec<u8>, Vec<u8>>,
    head: Option<Head>,
}

/// What the next batch does. `number` is for the account's.
struct Next {
    makes: Option<String>,
    deletes: bool,
    commit: Option<Commit>,
    rows: Vec<(Vec<u8>, Option<Vec<u8>>)>,
}

fn noise(next: &mut impl FnMut() -> u64, length: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(length + 8);
    while out.len() < length {
        out.extend_from_slice(&next().to_le_bytes());
    }
    out.truncate(length);
    out
}

fn block(next: &mut impl FnMut() -> u64, length: usize) -> (Cid, Vec<u8>) {
    let mut out = Vec::new();
    cbor::write_bytes(&noise(next, length), &mut out);
    (Cid::of(Codec::DagCbor, &out), out)
}

fn event(index: usize, count: u64) -> Vec<u8> {
    let mut next = random(count * 1000 + index as u64 + 500);
    let length = SEQ + 8 + (next() % 3000) as usize;
    let mut out = noise(&mut next, length);
    out[..4].copy_from_slice(&(index as u32).to_le_bytes());
    out[4..12].copy_from_slice(&count.to_le_bytes());
    // The number that follows is the event's `seq`, in CBOR.
    out[SEQ - 1] = 0x1b;
    out[SEQ..SEQ + 8].fill(0);
    out
}

fn row_of(index: usize) -> Vec<u8> {
    format!("last/{index}").into_bytes()
}

impl Stream {
    fn new(index: usize) -> Stream {
        Stream { index, count: 0, did: None, deleted: 0, deletions: Vec::new(), records: BTreeMap::new(), rows: BTreeMap::new(), head: None }
    }

    /// Goes on by one batch. `blocks` has the nodes of the tree as it was.
    fn step<B: Blocks>(&mut self, blocks: &B, number: u32) -> Next {
        self.count += 1;
        let mut next = random(self.count * 1000 + self.index as u64);
        if self.did.is_some() && next() % 200 == 0 {
            self.did = None;
            self.deleted = self.count;
            self.deletions.push(self.count);
            self.records.clear();
            self.rows.clear();
            self.head = None;
            return Next { makes: None, deletes: true, commit: None, rows: Vec::new() };
        }
        let mut makes = None;
        if self.did.is_none() {
            makes = Some(format!("did:plc:stream{}batch{}", self.index, self.count));
            self.did = makes.clone();
        }
        let rev = Tid::from_u64((1 << 40) + (self.count << 10));
        let mut tree = self.head.map_or_else(Tree::empty, |head| Tree::open(head.data));
        let mut changes: BTreeMap<Vec<u8>, Option<(Cid, Vec<u8>)>> = BTreeMap::new();
        for _ in 0..1 + next() % 5 {
            let key = format!("app.bsky.feed.post/{:04}", next() % 60).into_bytes();
            let length = if next() % 80 == 0 { 300_000 } else { next() % if next() % 5 == 0 { 9000 } else { 500 } };
            let is_there = self.records.contains_key(&key);
            changes.insert(key, if is_there && next() % 2 == 0 { None } else { Some(block(&mut next, length as usize)) });
        }
        for (key, record) in &changes {
            match record {
                Some((cid, bytes)) => {
                    tree.put(blocks, key, *cid).unwrap_or_else(|_| panic!("stream {}: the tree can't be read", self.index));
                    self.records.insert(key.clone(), (*cid, bytes.clone(), rev));
                }
                None => {
                    tree.remove(blocks, key).unwrap_or_else(|_| panic!("stream {}: the tree can't be read", self.index));
                    self.records.remove(key);
                }
            }
        }
        let mut new_nodes = Vec::new();
        let data = tree.finish(&mut new_nodes);
        let (cid, commit_block) = block(&mut next, 200);
        let prev = self.head.map(|head| head.commit);
        self.head = Some(Head { commit: cid, rev, data });
        let mut rows = BTreeMap::new();
        for _ in 0..next() % 3 {
            let key = format!("row/{:02}", next() % 20).into_bytes();
            let length = (next() % 2000) as usize;
            rows.insert(key, if next() % 3 == 0 { None } else { Some(noise(&mut next, length)) });
        }
        for (key, value) in &rows {
            match value {
                Some(value) => drop(self.rows.insert(key.clone(), value.clone())),
                None => drop(self.rows.remove(key)),
            }
        }
        let changes = changes.into_iter().map(|(key, record)| Change { key, record }).collect();
        let commit = Commit { account: number, cid, prev, rev, data, commit_block, changes, new_nodes };
        Next { makes, deletes: false, commit: Some(commit), rows: rows.into_iter().collect() }
    }

    /// Whether the event of this batch can be read, if it isn't too old: those of a deleted account can't, but for the one that says so.
    fn shows(&self, count: u64) -> bool {
        count > self.deleted || self.deletions.contains(&count)
    }

    /// The row of owner 0 after this batch.
    fn row(&self) -> Vec<u8> {
        let mut row = self.count.to_le_bytes().to_vec();
        row.extend_from_slice(&self.deleted.to_le_bytes());
        row.extend_from_slice(self.did.as_deref().unwrap_or("").as_bytes());
        row
    }
}

/// What the row of a stream says: its count, its last deletion, and its DID.
fn read_row(store: &Store, index: usize) -> (u64, u64, Option<String>) {
    let rows = store.view(0, Reads::Wait).unwrap();
    let Some(row) = rows.meta(&row_of(index)).ok().unwrap() else { return (0, 0, None) };
    let number = |at: usize| u64::from_le_bytes(row[at..at + 8].try_into().unwrap());
    let did = String::from_utf8(row[16..].to_vec()).unwrap();
    (number(0), number(8), if did.is_empty() { None } else { Some(did) })
}

// ---- The writer

fn say(line: &str) {
    // One write for each line, so that a kill can't lose one that was said.
    let mut out = std::io::stdout().lock();
    if out.write_all(format!("{line}\n").as_bytes()).and_then(|()| out.flush()).is_err() {
        std::process::exit(3);
    }
}

fn load(store: &Store, index: usize) -> Stream {
    let (count, deleted, did) = read_row(store, index);
    let mut stream = Stream { count, deleted, did, ..Stream::new(index) };
    if let Some(did) = &stream.did {
        let view = store.view(store.account(did).unwrap(), Reads::Wait).unwrap();
        stream.head = view.head();
        for (key, record) in view.list(b"", None, usize::MAX, usize::MAX, false).ok().unwrap().records {
            stream.records.insert(key, (record.cid, Vec::new(), record.rev));
        }
    }
    stream
}

fn write(folder: &Path, seed: u64, quiet: bool, slow: bool) {
    // In Rattle a panic ends the process.
    let show = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        show(panic);
        std::process::exit(5);
    }));
    let store = Arc::new(Store::open(folder, &options(quiet)).unwrap());
    say("open");
    // The store may only be dropped on this thread, and nobody waits for these ever.
    let wake = Arc::new((Mutex::new(0_u64), Condvar::new()));
    let waker = wake.clone();
    store.on_events(Box::new(move || {
        *waker.0.lock().unwrap() += 1;
        waker.1.notify_all();
    }));
    let reader = store.clone();
    let mut at = store.last_event().unwrap_or(Position(0));
    std::thread::spawn(move || {
        let mut first = Position(0);
        let (page, pause) = pace(slow, 50_000);
        loop {
            let seen = *wake.0.lock().unwrap();
            if let Some(now) = reader.first_event_since(0)
                && now > first
            {
                first = now;
                say(&format!("first {}", now.0));
            }
            loop {
                let answer = reader.events_after(at, page, Reads::Wait).ok().unwrap();
                assert!(answer.next > at || answer.events.is_empty(), "the events behind {} end at {}", at.0, answer.next.0);
                at = answer.next;
                if answer.gap != Gap::None {
                    say("gap");
                }
                if answer.events.is_empty() {
                    break;
                }
                for (position, bytes) in &answer.events {
                    let index = u32::from_le_bytes(bytes[..4].try_into().unwrap());
                    let count = u64::from_le_bytes(bytes[4..12].try_into().unwrap());
                    say(&format!("event {} {index} {count}", position.0));
                }
                std::thread::sleep(pause);
            }
            let mut now = wake.0.lock().unwrap();
            while *now == seen {
                now = wake.1.wait(now).unwrap();
            }
        }
    });
    for thread in 0..THREADS {
        let store = store.clone();
        std::thread::spawn(move || {
            let mut next = random(seed * 31 + thread as u64);
            let mut streams: Vec<(Stream, Arc<AtomicU64>)> = (thread..STREAMS)
                .step_by(THREADS)
                .map(|index| load(&store, index))
                .map(|stream| {
                    let durable = Arc::new(AtomicU64::new(stream.count));
                    (stream, durable)
                })
                .collect();
            loop {
                let which = next() as usize % streams.len();
                let (stream, durable) = &mut streams[which];
                if stream.count - durable.load(Ordering::Acquire) >= AHEAD || next() % 3 == 0 {
                    std::thread::sleep(Duration::from_micros(next() % 1500));
                    continue;
                }
                let before = stream.did.as_ref().map(|did| store.account(did).unwrap());
                let number = before.unwrap_or_else(|| store.reserve_account());
                // Its own last batch may still wait for the disk. The view has it all the same.
                let view = before.map(|number| store.view(number, Reads::Wait).unwrap());
                let does = match &view {
                    Some(view) => stream.step(&view.blocks(), number),
                    None => stream.step(&Nowhere, number),
                };
                let mut batch = Batch::empty();
                batch.accounts.extend(does.makes.map(|did| (number, did)));
                batch.commits.extend(does.commit);
                batch.meta.extend(does.rows.into_iter().map(|(key, value)| (number, key, value)));
                batch.meta.push((0, row_of(stream.index), Some(stream.row())));
                batch.deletions.extend(does.deletes.then_some(number));
                batch.events.push(Event { account: number, bytes: event(stream.index, stream.count), seq_at: SEQ, time_ms: now_ms() });
                let ticket = loop {
                    match store.submit(batch.clone()) {
                        Ok(ticket) => break ticket,
                        Err(error) if tests::is_for_later(error) => std::thread::sleep(Duration::from_micros(300)),
                        Err(error) => panic!("stream {}, batch {}: {error:?}", stream.index, stream.count),
                    }
                };
                let (index, count, durable) = (stream.index, stream.count, durable.clone());
                let done = move |result: std::io::Result<()>| {
                    result.unwrap();
                    say(&format!("durable {index} {count}"));
                    durable.store(count, Ordering::Release);
                };
                store.when_durable(ticket, Box::new(done));
            }
        });
    }
    // Should nobody kill it.
    std::thread::sleep(Duration::from_secs(20));
    std::process::exit(4);
}

struct Nowhere;

impl Blocks for Nowhere {
    fn get(&self, _: &Cid) -> Result<Vec<u8>, BlockError> {
        Err(BlockError::Missing)
    }
}

// ---- The one who looks

struct Nodes(HashMap<[u8; 36], Vec<u8>>);

impl Blocks for Nodes {
    fn get(&self, cid: &Cid) -> Result<Vec<u8>, BlockError> {
        self.0.get(&cid.to_bytes()).cloned().ok_or(BlockError::Missing)
    }
}

/// What the writers have said.
#[derive(Default)]
struct Said {
    durable: [u64; STREAMS],
    events: BTreeMap<u64, (usize, u64)>,
    lines: usize,
    opened: usize,
}

struct Model {
    streams: Vec<(Stream, Nodes)>,
    said: Said,
    /// Some store had no event before this any more.
    forgotten: u64,
    is_quiet: bool,
    is_slow: bool,
    came_back: CameBack,
    /// Two events of a stream that a reader got one after the other, without being told of a gap: their batches.
    pairs: Vec<(usize, u64, u64)>,
    /// How many times the writers' subscribers were told of a gap, and this process.
    gaps: [usize; 2],
    /// The first round with one.
    first_gap: Option<u64>,
}

/// What a store had forgotten, and the next one knows again.
#[derive(Default)]
struct CameBack {
    /// How often that were events.
    times: usize,
    /// Events from before `forgotten` that are only hidden, since their account was deleted.
    hidden: usize,
    /// Of these: the store had forgotten the deletion too.
    unmarked: usize,
}

impl Model {
    /// Compares the whole store with what it should be. Gives how many batches happened.
    fn compare(&mut self, store: &Store) -> u64 {
        // Before the housekeeper's first round, as that forgets the old ones again.
        let there = self.read_events(store);
        let mut accounts = 0;
        for (stream, nodes) in &mut self.streams {
            let index = stream.index;
            let (count, deleted, did) = read_row(store, index);
            assert!(count >= self.said.durable[index], "stream {index}: {} batches are durable, and {count} are there", self.said.durable[index]);
            assert!(count >= stream.count, "stream {index}: {} were there, and {count} are now", stream.count);
            while stream.count < count {
                let does = stream.step(nodes, 1);
                if does.deletes {
                    nodes.0.clear();
                }
                for (cid, bytes) in does.commit.into_iter().flat_map(|commit| commit.new_nodes) {
                    nodes.0.insert(cid.to_bytes(), bytes);
                }
            }
            assert_eq!((stream.deleted, &stream.did), (deleted, &did), "stream {index} after {count}");
            let Some(did) = did else { continue };
            accounts += 1;
            let view = store.view(store.account(&did).unwrap_or_else(|| panic!("no {did}")), Reads::Wait).unwrap();
            assert!(view.head() == stream.head, "stream {index}: another head after {count}");
            let records = view.list(b"", None, usize::MAX, usize::MAX, false).ok().unwrap().records;
            assert_eq!(records.len(), stream.records.len(), "stream {index}: records after {count}");
            for ((key, record), (as_key, (cid, bytes, rev))) in records.iter().zip(&stream.records) {
                assert!(key == as_key && record.cid == *cid && record.bytes == *bytes && record.rev == *rev, "stream {index}: a record after {count}");
            }
            let rows = view.scan_meta(b"", None, usize::MAX).ok().unwrap();
            assert!(rows.into_iter().eq(stream.rows.iter().map(|(key, value)| (key.clone(), value.clone()))), "stream {index}: rows after {count}");
            compare_export(&view, stream);
        }
        assert_eq!(store.accounts_after(None, 1000).len(), accounts, "accounts");
        self.compare_events(there);
        for (index, before, after) in std::mem::take(&mut self.pairs) {
            let stream = &self.streams[index].0;
            for count in before + 1..after {
                assert!(!stream.shows(count), "stream {index}: a reader had {before} and then {after}, and wasn't told that {count} is missing");
            }
        }
        if let Some(first) = store.first_event_since(0) {
            self.forgotten = self.forgotten.max(first.0);
        }
        self.streams.iter().map(|(stream, _)| stream.count).sum()
    }

    fn compare_events(&mut self, there: BTreeMap<u64, (usize, u64)>) {
        let mut seen: Vec<Vec<u64>> = vec![Vec::new(); STREAMS];
        for (index, count) in there.values() {
            seen[*index].push(*count);
        }
        for ((stream, _), seen) in self.streams.iter().zip(&seen) {
            // None is missing between the first that is still there and the last.
            let from = if self.is_quiet { 1 } else { seen.first().map_or(stream.count + 1, |first| *first) };
            let right = (from..=stream.count).filter(|count| stream.shows(*count));
            assert!(seen.iter().copied().eq(right), "stream {}: events {seen:?}, {} batches, deletions {:?}", stream.index, stream.count, stream.deletions);
        }
        let first = there.first_key_value().map_or(u64::MAX, |(position, _)| *position);
        for (position, said) in &self.said.events {
            assert!(said.1 <= self.streams[said.0].0.count, "a subscriber had {said:?}, which is gone");
            if *position >= first && self.streams[said.0].0.shows(said.1) {
                assert_eq!(there.get(position), Some(said), "a subscriber had {said:?} at {position}");
            }
        }

        if first >= self.forgotten {
            return;
        }
        self.came_back.times += 1;
        let places: HashMap<(usize, u64), u64> = self.said.events.iter().map(|(position, said)| (*said, *position)).collect();
        for (_, (index, count)) in self.said.events.range(first..self.forgotten) {
            let stream = &self.streams[*index].0;
            if stream.shows(*count) {
                continue;
            }
            self.came_back.hidden += 1;
            // The deletion's own event comes right after the deletion.
            let deletion = stream.deletions.iter().find(|deletion| *deletion > count);
            let place = deletion.and_then(|deletion| places.get(&(*index, *deletion)));
            self.came_back.unmarked += place.is_some_and(|place| *place < self.forgotten) as usize;
        }
    }

    /// All events that can be read, by their positions: the stream and the batch of each.
    fn read_events(&mut self, store: &Store) -> BTreeMap<u64, (usize, u64)> {
        let mut there = BTreeMap::new();
        let mut at = Position(0);
        let mut last = [None; STREAMS];
        let (page, pause) = pace(self.is_slow, 1 << 20);
        loop {
            let answer = store.events_after(at, page, Reads::Wait).ok().unwrap();
            if answer.gap != Gap::None {
                assert!(!self.is_quiet, "told of a gap behind {}, and nothing is forgotten here", at.0);
                // Unless it was told so at once, the housekeeper's first round came between two pages. The first of these don't count then, as some may
                // be missing behind them.
                self.gaps[1] += (at > Position(0)) as usize;
                there.clear();
                last = [None; STREAMS];
            }
            if answer.events.is_empty() {
                return there;
            }
            assert!(answer.next > at, "the events behind {} end at {}", at.0, answer.next.0);
            at = answer.next;
            for (position, bytes) in answer.events {
                let index = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
                let count = u64::from_le_bytes(bytes[4..12].try_into().unwrap());
                let mut right = event(index, count);
                right[SEQ..SEQ + 8].copy_from_slice(&position.0.to_be_bytes());
                assert!(*bytes == right, "event {} of stream {index}, batch {count}", position.0);
                there.insert(position.0, (index, count));
                self.pairs.extend(last[index].replace(count).map(|before| (index, before, count)));
            }
            std::thread::sleep(pause);
        }
    }
}

fn compare_export(view: &store::View, stream: &Stream) {
    let mut car = Vec::new();
    let mut export = view.export(None);
    while let Some(part) = export.next(PIECE, Reads::Wait).ok().unwrap() {
        car.extend_from_slice(&part);
    }
    let mut reader = car::Reader::new(&car).ok().unwrap();
    let head = stream.head.unwrap();
    assert!(reader.roots() == [head.commit], "stream {}: the root of the export", stream.index);
    let mut blocks = Nodes(HashMap::new());
    while let Some((cid, bytes)) = reader.next().ok().unwrap() {
        assert!(blocks.0.insert(cid.to_bytes(), bytes.to_vec()).is_none(), "stream {}: a block twice", stream.index);
    }
    let mut used = 1;
    assert!(blocks.0.contains_key(&head.commit.to_bytes()));
    let mut walk = Walk::strict(head.data);
    let mut records = stream.records.iter();
    while let Some(step) = walk.next(&blocks).ok().unwrap() {
        used += 1;
        if let Step::Record { key, value } = step {
            let (as_key, (cid, bytes, _)) = records.next().unwrap();
            assert!(key == *as_key && value == *cid && blocks.0.get(&value.to_bytes()) == Some(bytes), "stream {}: the export", stream.index);
        }
    }
    // The contents of all records differ but for empty ones, so no block counts for two.
    assert!(records.next().is_none() && used >= blocks.0.len(), "stream {}: the export has {} blocks, and {used} are used", stream.index, blocks.0.len());
}

fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    let folder = Path::new(&arguments[1]);
    let rounds: u64 = arguments[2].parse().unwrap();
    let seed: u64 = arguments.get(3).map_or(1, |text| text.parse().unwrap());
    let has = |word: &str| arguments.iter().any(|argument| argument == word);
    let (quiet, slow) = (has("quiet"), has("slow"));
    if has("write") {
        return write(folder, seed * 1000 + rounds, quiet, slow);
    }
    let mut next = random(seed);
    let streams = (0..STREAMS).map(|index| (Stream::new(index), Nodes(HashMap::new()))).collect();
    let mut model = Model {
        streams,
        said: Said::default(),
        forgotten: 0,
        is_quiet: quiet,
        is_slow: slow,
        came_back: CameBack::default(),
        pairs: Vec::new(),
        gaps: [0; 2],
        first_gap: None,
    };
    let (mut looked, mut batches, mut unlooked) = (0, 0, 0);
    let mut slowest = Duration::ZERO;
    for round in 0..rounds {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.arg(folder).arg(round.to_string()).arg(seed.to_string()).arg("write");
        command.args(["quiet", "slow"].iter().filter(|word| has(word)));
        let mut writer = command.stdout(Stdio::piped()).spawn().unwrap();
        let out = writer.stdout.take().unwrap();
        let (is_open, open) = std::sync::mpsc::channel();
        let listener = std::thread::spawn(move || {
            let mut lines = Vec::new();
            for line in BufReader::new(out).split(b'\n') {
                lines.push(String::from_utf8(line.unwrap()).unwrap());
                if lines.len() == 1 {
                    let _ = is_open.send(());
                }
            }
            lines
        });
        let mut last = [None; STREAMS];
        // One of three while the store is being opened, or soon after that.
        if next() % 3 == 0 {
            std::thread::sleep(Duration::from_micros(next() % 100_000));
        } else {
            let _ = open.recv();
            std::thread::sleep(Duration::from_micros(next() % 300_000));
        }
        writer.kill().unwrap();
        let status = writer.wait().unwrap();
        assert!(status.code().is_none(), "round {round}: the writer ended by itself: {status}");
        for line in listener.join().unwrap() {
            let words: Vec<&str> = line.split(' ').collect();
            let number = |index: usize| words[index].parse::<u64>().unwrap();
            model.said.lines += 1;
            match words[0] {
                "open" => model.said.opened += 1,
                "first" => model.forgotten = model.forgotten.max(number(1)),
                "durable" => model.said.durable[number(1) as usize] = number(2),
                "event" => {
                    let before = model.said.events.insert(number(1), (number(2) as usize, number(3)));
                    assert!(before.is_none(), "round {round}: two events at {}", words[1]);
                    let (index, count) = (number(2) as usize, number(3));
                    model.pairs.extend(last[index].replace(count).map(|before| (index, before, count)));
                }
                "gap" => {
                    assert!(!quiet, "round {round}: told of a gap, and nothing is forgotten here");
                    model.gaps[0] += 1;
                    model.first_gap.get_or_insert(round);
                    last = [None; STREAMS];
                }
                _ => panic!("{line}"),
            }
        }
        unlooked += 1;
        if unlooked > 3 || next() % 2 == 0 || round + 1 == rounds {
            unlooked = 0;
            looked += 1;
            let start = Instant::now();
            let store = Store::open(folder, &options(quiet)).unwrap();
            slowest = slowest.max(start.elapsed());
            batches = model.compare(&store);
            if model.gaps[1] > 0 {
                model.first_gap.get_or_insert(round);
            }
            // The next one finds a store that was closed, or one that was left as it is.
            if next() % 2 == 0 {
                store.close().unwrap();
            }
        }
    }
    println!(
        "{rounds} writers were killed, {} of them after the store was open. {batches} batches happened, and the writers said {} lines. The store was compared {looked} times and was right each time. The slowest start here took {} ms. {} times events were back that a store had forgotten, and with them {} hidden ones, {} of them with a forgotten deletion. Gaps: the \
         writers' subscribers were told of {} and this process of {}, first in round {:?}.",
        model.said.opened,
        model.said.lines,
        slowest.as_millis(),
        model.came_back.times,
        model.came_back.hidden,
        model.came_back.unmarked,
        model.gaps[0],
        model.gaps[1],
        model.first_gap,
    );
}
