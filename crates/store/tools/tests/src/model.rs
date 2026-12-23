//! What a store should say, in plain maps: docs/INTERFACES.md, and DESIGN.md, "Where INTERFACES.md leaves a choice". It keeps the state after every
//! batch, so that a store can be compared with each state that a crash may leave.
//!
//! tools/rig/store is the other model. It is a store of its own, for the server, and checks what callers give it. This one takes CIDs on trust, as
//! the store does, and knows nothing of threads or disks.

use crate::sim::{Random, Sim};
use cbor::{Cid, Codec, Limits, Value};
use mst::{BlockError, Blocks};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use store::export::Export;
use store::view::View;
use store::{Batch, Commit, Engine, Gap, Head, Position, ReadError, Reads, SubmitError};
use syntax::Tid;

pub const LONGEST_KEY: usize = 1024;

/// Bytes that are shared by all states that have them.
pub type Bytes = Arc<Vec<u8>>;

#[derive(Clone)]
pub struct Stored {
    pub cid: Cid,
    /// Of the last commit that wrote this key.
    pub rev: u64,
    pub bytes: Bytes,
}

#[derive(Clone)]
pub struct Block {
    pub bytes: Bytes,
    /// Of the commit since which the repo has it.
    pub came: u64,
    /// Of the last commit that brought it, though it may have been there.
    pub last: u64,
}

#[derive(Clone, Default)]
pub struct Owner {
    pub did: String,
    pub head: Option<Head>,
    pub records: BTreeMap<Vec<u8>, Stored>,
    /// Those of the repo as it is now: the commit, its nodes, its records.
    pub blocks: BTreeMap<[u8; 36], Block>,
    pub rows: BTreeMap<Vec<u8>, Bytes>,
    /// After how many batches each row was written or deleted last.
    pub written: BTreeMap<Vec<u8>, usize>,
}

impl Blocks for &Owner {
    fn get(&self, cid: &Cid) -> Result<Vec<u8>, BlockError> {
        self.blocks.get(&cid.to_bytes()).map(|block| block.bytes.to_vec()).ok_or(BlockError::Missing)
    }
}

/// A node as the repository spec describes it: its keys with their records, and the nodes beneath it. Not by crates/mst, nor by the store.
pub fn node_of(bytes: &[u8]) -> Option<(Vec<(Vec<u8>, Cid)>, Vec<Cid>)> {
    let node = cbor::decode(bytes, &Limits::RECORD).ok()?;
    let (mut keys, mut below, mut key) = (Vec::new(), Vec::new(), Vec::new());
    if let Some(Value::Link(left)) = node.get("l") {
        below.push(*left);
    }
    let Some(Value::Array(entries)) = node.get("e") else { return None };
    for entry in entries {
        let (Some(Value::Int(shared)), Some(Value::Bytes(rest)), Some(Value::Link(value))) = (entry.get("p"), entry.get("k"), entry.get("v")) else {
            return None;
        };
        key.truncate(*shared as usize);
        key.extend(rest);
        keys.push((key.clone(), *value));
        if let Some(Value::Link(right)) = entry.get("t") {
            below.push(*right);
        }
    }
    Some((keys, below))
}

impl Owner {
    fn commit(&mut self, commit: &Commit) {
        let rev = commit.rev.as_u64();
        let mut known = self.blocks.clone();
        let mut bring = |cid: &Cid, bytes: &[u8]| {
            let block = known.entry(cid.to_bytes()).or_insert_with(|| Block { bytes: Arc::new(bytes.to_vec()), came: rev, last: rev });
            block.last = rev;
        };
        bring(&commit.cid, &commit.commit_block);
        for (cid, bytes) in &commit.new_nodes {
            bring(cid, bytes);
        }
        for change in &commit.changes {
            match &change.record {
                Some((cid, bytes)) => {
                    bring(cid, bytes);
                    let bytes = Arc::new(bytes.clone());
                    self.records.insert(change.key.clone(), Stored { cid: *cid, rev, bytes });
                }
                None => drop(self.records.remove(&change.key)),
            }
        }
        // What the tree has is what the repo has, and nothing else is in it any more.
        let mut keys: Vec<(Vec<u8>, Cid)> = Vec::new();
        let (mut live, mut ahead) = (BTreeSet::from([commit.cid.to_bytes()]), vec![commit.data]);
        while let Some(cid) = ahead.pop() {
            let block = known.get(&cid.to_bytes()).expect("the generator gives all nodes");
            let (found, below) = node_of(&block.bytes).expect("a node");
            live.insert(cid.to_bytes());
            keys.extend(found);
            ahead.extend(below);
        }
        keys.sort_by(|a, b| a.0.cmp(&b.0));
        assert!(keys.iter().map(|(key, cid)| (key, cid.to_bytes())).eq(self.records.iter().map(|(key, it)| (key, it.cid.to_bytes()))), "the generator's tree");
        live.extend(self.records.values().map(|record| record.cid.to_bytes()));
        known.retain(|cid, _| live.contains(cid));
        self.blocks = known;
        self.head = Some(Head { commit: commit.cid, rev: commit.rev, data: commit.data });
    }
}

/// An event that was submitted.
#[derive(Clone)]
pub struct Event {
    pub account: u32,
    pub time_ms: u64,
    pub bytes: Bytes,
    pub seq_at: usize,
    /// Once a consumer has seen it. From then on it can't change.
    pub position: Option<u64>,
}

/// All that a store has after some batches.
#[derive(Clone, Default)]
pub struct State {
    pub owners: BTreeMap<u32, Arc<Owner>>,
    /// The number of batches.
    pub batches: usize,
    /// How many events there were by then.
    pub events: usize,
    /// By account, how many events there were when it was deleted. Those of its own among them are hidden.
    pub deletions: Arc<BTreeMap<u32, usize>>,
    /// No account had this number or a higher one.
    pub unused: u32,
}

/// A row that the caller read in the state after some batches, and which must be as it was.
pub type Expected = (u32, Vec<u8>, usize);

impl State {
    pub fn new() -> State {
        State { owners: BTreeMap::from([(0, Arc::default())]), unused: 1, ..State::default() }
    }

    pub fn account(&self, did: &str) -> Option<u32> {
        self.owners.iter().skip(1).find(|(_, owner)| owner.did == did).map(|(number, _)| *number)
    }

    /// Everything that is wrong with a batch. The store may name any of it. `reserved`: no number from here on was given out.
    pub fn faults(&self, batch: &Batch, expect: &[Expected], reserved: u32) -> Vec<SubmitError> {
        let mut faults = Vec::new();
        let mut wrong = |is_wrong: bool, fault: SubmitError| {
            if is_wrong && !faults.contains(&fault) {
                faults.push(fault);
            }
        };
        use SubmitError::{Conflict, Malformed};
        let new: BTreeMap<u32, &str> = batch.accounts.iter().map(|(number, did)| (*number, did.as_str())).collect();
        let exists = |number: u32| self.owners.contains_key(&number) || new.contains_key(&number);

        for (owner, key, seen) in expect {
            wrong(*owner >= reserved, Malformed);
            wrong(!self.owners.contains_key(owner), Conflict);
            wrong(self.owners.get(owner).is_some_and(|owner| owner.written.get(key).is_some_and(|at| at > seen)), Conflict);
        }
        let mut dids = BTreeSet::new();
        for (number, did) in &batch.accounts {
            wrong(*number == 0 || *number >= reserved, Malformed);
            wrong(self.owners.contains_key(number) || self.deletions.contains_key(number), Conflict);
            wrong(self.account(did).is_some() || !dids.insert(did), Conflict);
        }
        wrong(new.len() < batch.accounts.len(), Conflict);
        let mut heads: BTreeMap<u32, (Cid, Tid)> = BTreeMap::new();
        for commit in &batch.commits {
            wrong(commit.account == 0 || commit.account >= reserved, Malformed);
            wrong(!exists(commit.account), Conflict);
            wrong(batch.deletions.contains(&commit.account), Malformed);
            let mut keys: Vec<_> = commit.changes.iter().map(|change| &change.key).collect();
            wrong(keys.iter().any(|key| key.len() > LONGEST_KEY), Malformed);
            keys.sort();
            wrong(keys.windows(2).any(|pair| pair[0] == pair[1]), Malformed);
            let before = self.owners.get(&commit.account).and_then(|owner| owner.head).map(|head| (head.commit, head.rev));
            let before = heads.get(&commit.account).copied().or(before);
            wrong(before.map(|it| it.0) != commit.prev, Conflict);
            wrong(before.is_some_and(|it| it.1 >= commit.rev), Malformed);
            heads.insert(commit.account, (commit.cid, commit.rev));
        }
        for (owner, key, _) in &batch.meta {
            wrong(*owner >= reserved, Malformed);
            wrong(!exists(*owner), Conflict);
            wrong(key.len() > LONGEST_KEY, Malformed);
            wrong(batch.deletions.contains(owner), Malformed);
        }
        for (i, number) in batch.deletions.iter().enumerate() {
            wrong(*number == 0 || *number >= reserved, Malformed);
            wrong(!exists(*number) || batch.deletions[..i].contains(number), Conflict);
        }
        for event in &batch.events {
            let has_room = event.seq_at > 0 && event.seq_at.checked_add(8).is_some_and(|end| end <= event.bytes.len());
            wrong(!has_room || event.bytes[event.seq_at - 1] != 0x1b, Malformed);
            wrong(event.account >= reserved, Malformed);
            wrong(event.account != 0 && !exists(event.account), Conflict);
        }
        faults
    }

    /// The state after a batch that has no faults.
    pub fn after(&self, batch: &Batch) -> State {
        let mut next = self.clone();
        next.batches += 1;
        for (number, did) in &batch.accounts {
            next.owners.insert(*number, Arc::new(Owner { did: did.clone(), ..Owner::default() }));
            next.unused = next.unused.max(number + 1);
        }
        for commit in &batch.commits {
            Arc::make_mut(next.owners.get_mut(&commit.account).unwrap()).commit(commit);
        }
        for (owner, key, value) in &batch.meta {
            let owner = Arc::make_mut(next.owners.get_mut(owner).unwrap());
            owner.written.insert(key.clone(), next.batches);
            match value {
                Some(value) => drop(owner.rows.insert(key.clone(), Arc::new(value.clone()))),
                None => drop(owner.rows.remove(key)),
            }
        }
        for number in &batch.deletions {
            next.owners.remove(number);
            Arc::make_mut(&mut next.deletions).insert(*number, next.events);
        }
        next.events += batch.events.len();
        next
    }
}

// ---- Comparing a store with it

/// What differs. The first thing is enough.
pub type Same = Result<(), String>;

macro_rules! same {
    ($is:expr, $($text:tt)*) => {
        if !$is {
            return Err(format!($($text)*));
        }
    };
}
pub(crate) use same;

fn show(key: &[u8]) -> String {
    format!("{:?}", String::from_utf8_lossy(&key[..key.len().min(40)]))
}

/// Asks a view that may not wait, and then one that may, as the server does. What the first one says has to be right too.
struct Asked<'a> {
    cached: &'a View<Sim>,
    patient: &'a View<Sim>,
}

impl Asked<'_> {
    fn get<T>(&self, what: &str, ask: impl Fn(&View<Sim>) -> Result<T, ReadError>) -> Result<T, String> {
        match ask(self.cached) {
            Ok(answer) => return Ok(answer),
            Err(ReadError::Cold) => {}
            Err(ReadError::Failed) => return Err(format!("{what} failed")),
        }
        ask(self.patient).map_err(|error| format!("{what}: {error:?} for a view that may wait"))
    }
}

/// How much to compare.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Depth {
    /// Everything that a scan gives, and some of the rest.
    Some,
    All,
}

/// Compares both views, which are of one state, with what `owner` should be. `dead`: blocks that the account had once, or nearly had.
pub fn compare_views(cached: &View<Sim>, patient: &View<Sim>, owner: &Owner, dead: &[Cid], random: &mut Random, depth: Depth) -> Same {
    let asked = Asked { cached, patient };
    same!(cached.head() == owner.head && patient.head() == owner.head, "the head is another");
    let count = |all: usize| if depth == Depth::All { all } else { all.min(4) };

    // The records, by scans and one by one.
    let mut scans: Vec<(Vec<u8>, Option<Vec<u8>>, usize, usize, bool)> = vec![(Vec::new(), None, usize::MAX, usize::MAX, false)];
    let keys: Vec<&Vec<u8>> = owner.records.keys().collect();
    let any_after = |random: &mut Random, keys: &[&Vec<u8>], prefix: &[u8]| match random.below(4) {
        0 | 1 if !keys.is_empty() => Some(random.pick(keys).to_vec()),
        2 => Some([prefix, &[random.next() as u8]].concat()),
        _ => None,
    };
    let any_prefix = |random: &mut Random, keys: &[&Vec<u8>]| {
        let mut prefix = if keys.is_empty() { b"a.b".to_vec() } else { random.pick(keys).to_vec() };
        prefix.truncate(random.below(prefix.len() + 2));
        prefix
    };
    for _ in 0..count(6) {
        let prefix = any_prefix(random, &keys);
        let after = any_after(random, &keys, &prefix);
        scans.push((prefix, after, *random.pick(&[0, 1, 3, 100, usize::MAX]), *random.pick(&[0, 1, 700, 5000, usize::MAX, usize::MAX]), random.one_in(2)));
    }
    for (prefix, after, limit, bytes, reverse) in &scans {
        let what = format!("list({}, {:?}, {limit}, {bytes}, {reverse})", show(prefix), after.as_deref().map(show));
        let listed = asked.get(&what, |view| view.list(prefix, after.as_deref(), *limit, *bytes, *reverse))?;
        let found = listed.records;
        let mut expected: Vec<_> = owner.records.iter().filter(|(key, _)| key.starts_with(prefix)).collect();
        if *reverse {
            expected.reverse();
        }
        expected.retain(|(key, _)| after.as_ref().is_none_or(|after| if *reverse { *key < after } else { *key > after }));
        // Up to the one that reaches the budget, and with that one.
        let mut left = *bytes;
        let within = expected.iter().position(|(_, stored)| {
            left = left.saturating_sub(stored.bytes.len());
            left == 0
        });
        let most = within.map_or(usize::MAX, |last| last + 1).min(*limit);
        same!(listed.is_full == (expected.len() >= most), "{what} says that it is full: {}", listed.is_full);
        expected.truncate(most);
        same!(found.len() == expected.len(), "{what} gives {} and not {}", found.len(), expected.len());
        for ((key, record), (expected, stored)) in found.iter().zip(expected) {
            same!(key == expected, "{what} gives {} and not {}", show(key), show(expected));
            let is = record.cid == stored.cid && record.bytes == *stored.bytes;
            same!(is, "{what}: another record at {}", show(key));
            same!(record.rev.as_u64() == stored.rev, "{what}: {} has the rev {} and not {}", show(key), record.rev.as_u64(), stored.rev);
        }
    }
    for _ in 0..count(10) {
        let mut key = if keys.is_empty() { b"a.b.c/d".to_vec() } else { random.pick(&keys).to_vec() };
        if random.one_in(3) {
            key.push(b'x');
        }
        let found = asked.get("record", |view| view.record(&key))?;
        let expected = owner.records.get(&key);
        let is = match (&found, expected) {
            (Some(found), Some(stored)) => found.cid == stored.cid && found.rev.as_u64() == stored.rev && found.bytes == *stored.bytes,
            (None, None) => true,
            _ => false,
        };
        same!(is, "record({}) is {:?}", show(&key), found.is_some());
    }

    // The rows.
    let keys: Vec<&Vec<u8>> = owner.rows.keys().collect();
    let mut scans: Vec<(Vec<u8>, Option<Vec<u8>>, usize)> = vec![(Vec::new(), None, usize::MAX)];
    for _ in 0..count(4) {
        let prefix = any_prefix(random, &keys);
        let after = any_after(random, &keys, &prefix);
        scans.push((prefix, after, *random.pick(&[0, 1, 3, usize::MAX])));
    }
    for (prefix, after, limit) in &scans {
        let what = format!("scan_meta({}, {:?}, {limit})", show(prefix), after.as_deref().map(show));
        let found = asked.get(&what, |view| view.scan_meta(prefix, after.as_deref(), *limit))?;
        let expected = owner.rows.iter().filter(|(key, _)| key.starts_with(prefix) && after.as_ref().is_none_or(|after| *key > after));
        let expected: Vec<(Vec<u8>, Vec<u8>)> = expected.take(*limit).map(|(key, value)| (key.clone(), value.to_vec())).collect();
        same!(found == expected, "{what} gives {} rows and not {}, or others", found.len(), expected.len());
    }
    // The same with the bounds that a list has, down as well as up. With dice of its own, so that the lives of the seeds that others name stay as they are.
    let mut own = random.clone();
    for _ in 0..count(4) {
        let prefix = any_prefix(&mut own, &keys);
        let after = any_after(&mut own, &keys, &prefix);
        let (limit, bytes, reverse) = (*own.pick(&[0, 1, 3, usize::MAX]), *own.pick(&[0, 1, 30, 700, usize::MAX]), own.one_in(2));
        let what = format!("scan_rows({}, {:?}, {limit}, {bytes}, {reverse})", show(&prefix), after.as_deref().map(show));
        let (found, is_full) = asked.get(&what, |view| view.scan_rows(&prefix, after.as_deref(), limit, bytes, reverse))?;
        let mut expected: Vec<(Vec<u8>, Vec<u8>)> = owner.rows.iter().filter(|(key, _)| key.starts_with(&prefix)).map(|(key, value)| (key.clone(), value.to_vec())).collect();
        if reverse {
            expected.reverse();
        }
        expected.retain(|(key, _)| after.as_ref().is_none_or(|after| if reverse { key < after } else { key > after }));
        let mut left = bytes;
        let within = expected.iter().position(|(_, value)| {
            left = left.saturating_sub(value.len());
            left == 0
        });
        let most = within.map_or(usize::MAX, |last| last + 1).min(limit);
        same!(is_full == (expected.len() >= most), "{what} says that it is full: {is_full}");
        expected.truncate(most);
        same!(found == expected, "{what} gives {} rows and not {}, or others", found.len(), expected.len());
    }
    for _ in 0..count(6) {
        let mut key = if keys.is_empty() { b"row".to_vec() } else { random.pick(&keys).to_vec() };
        if random.one_in(3) {
            key.pop();
        }
        let found = asked.get("meta", |view| view.meta(&key))?;
        same!(found.as_ref() == owner.rows.get(&key).map(|value| &**value), "meta({}) is another", show(&key));
    }

    // The blocks: all that there are, and none that there were.
    let live: Vec<_> = owner.blocks.iter().collect();
    let chosen: Vec<_> = if depth == Depth::All { live.clone() } else { (0..live.len().min(5)).map(|_| *random.pick(&live)).collect() };
    for (cid, block) in chosen {
        let cid = Cid::from_bytes(cid).unwrap();
        let found = asked.get("block", |view| view.block(&cid))?;
        same!(found.as_ref() == Some(&*block.bytes), "block({}) of the repo is {:?}", cid.to_text(), found.map(|it| it.len()));
        // For walks. One that isn't in the repo any more may be found here.
        let found = match cached.blocks().get(&cid) {
            Err(BlockError::Cold) => patient.blocks().get(&cid),
            other => other,
        };
        let name = || format!("blocks().get({})", cid.to_text());
        let found = found.map_err(|error| format!("{} {}", name(), if error == BlockError::Failed { "failed" } else { "finds nothing, or is cold" }))?;
        same!(found == *block.bytes, "{} is another block", name());
    }
    let mut dead: Vec<&Cid> = dead.iter().filter(|cid| !owner.blocks.contains_key(&cid.to_bytes())).collect();
    while dead.len() > count(40) {
        dead.swap_remove(random.below(dead.len()));
    }
    for cid in dead {
        same!(asked.get("block", |view| view.block(cid))?.is_none(), "block({}) isn't in the repo any more", cid.to_text());
    }

    compare_exports(&asked, owner, random, count(2))
}

/// A whole export, in pieces of any size. What is cold is asked for again, with the same `Export`.
fn whole(mut export: Export<Sim>, random: &mut Random) -> Result<Vec<u8>, String> {
    let (mut car, room) = (Vec::new(), *random.pick(&[1, 100, 5000, 1 << 20]));
    loop {
        let piece = match export.next(room, Reads::Cached) {
            Err(ReadError::Cold) => export.next(room, Reads::Wait),
            other => other,
        };
        match piece {
            Ok(Some(piece)) => {
                same!(!piece.is_empty(), "an export gives an empty piece");
                car.extend(piece);
                same!(car.len() < crate::ENDLESS, "an export without an end");
            }
            Ok(None) => return Ok(car),
            Err(error) => return Err(format!("an export: {error:?}")),
        }
    }
}

fn varint(bytes: &[u8]) -> Option<(usize, &[u8])> {
    let end = bytes.iter().position(|byte| byte & 0x80 == 0)?;
    let size = bytes[..=end].iter().rev().fold(0, |size, byte| size << 7 | (byte & 0x7f) as usize);
    Some((size, &bytes[end + 1..]))
}

/// A CAR's roots and blocks. Digests aren't checked, as some of ours are made up.
fn sections(car: &[u8]) -> Option<(Vec<Cid>, Vec<([u8; 36], &[u8])>)> {
    let (size, rest) = varint(car)?;
    let header = cbor::decode(rest.get(..size)?, &Limits::RECORD).ok()?;
    let Some(Value::Array(roots)) = header.get("roots") else { return None };
    let roots = roots.iter().filter_map(|root| if let Value::Link(cid) = root { Some(*cid) } else { None }).collect();
    let (mut rest, mut blocks) = (&rest[size..], Vec::new());
    while !rest.is_empty() {
        let (size, behind) = varint(rest)?;
        let (cid, bytes) = behind.get(..size)?.split_first_chunk::<36>()?;
        blocks.push((*cid, bytes));
        rest = &behind[size..];
    }
    Some((roots, blocks))
}

fn compare_exports(asked: &Asked<'_>, owner: &Owner, random: &mut Random, partly: usize) -> Same {
    let mut revs: Vec<u64> = owner.blocks.values().flat_map(|block| [block.came, block.last]).collect();
    revs.sort();
    revs.dedup();
    let mut asks = vec![None];
    for _ in 0..partly {
        let rev = if revs.is_empty() { 5 } else { *random.pick(&revs) };
        asks.push(Some(*random.pick(&[rev, rev - 1, rev + 1])));
    }
    asks.into_iter().try_for_each(|since| compare_export(asked.cached, owner, since, random))
}

/// What came after `since`, or all of it.
pub fn compare_export(cached: &View<Sim>, owner: &Owner, since: Option<u64>, random: &mut Random) -> Same {
    let car = whole(cached.export(since.map(Tid::from_u64)), random)?;
    let Some(head) = owner.head else {
        same!(car.is_empty(), "an export without a commit");
        return Ok(());
    };
    let Some((roots, blocks)) = sections(&car) else { return Err(format!("export({since:?}) isn't a CAR")) };
    same!(roots == [head.commit], "export({since:?}) has other roots");
    let is_new = since.is_none_or(|since| head.rev.as_u64() > since);
    same!(!is_new || blocks.first().is_some_and(|it| it.0 == head.commit.to_bytes()), "export({since:?}) doesn't begin with the commit");
    let mut found = BTreeSet::new();
    for (cid, bytes) in &blocks {
        let name = || Cid::from_bytes(cid).unwrap().to_text();
        // A record may look like a node, and then it is there as both.
        let is_new = found.insert(*cid);
        same!(is_new || node_of(bytes).is_some() && owner.records.values().any(|it| it.cid.to_bytes() == *cid), "export({since:?}) has {} twice", name());
        let Some(block) = owner.blocks.get(cid) else { return Err(format!("export({since:?}) has {}, which isn't in the repo", name())) };
        same!(**block.bytes == **bytes, "export({since:?}) has other bytes for {}", name());
        same!(since.is_none_or(|since| block.last > since), "export({since:?}) has {}, last brought at {}", name(), block.last);
    }
    for (cid, block) in &owner.blocks {
        let is_missing = since.is_none_or(|since| block.came > since) && !found.contains(cid);
        same!(!is_missing, "export({since:?}) lacks {}, which came at {}", Cid::from_bytes(cid).unwrap().to_text(), block.came);
    }
    Ok(())
}

/// Whether these are the bytes of this event, with `position` written into it.
fn is_event(event: &Event, position: u64, bytes: &[u8]) -> bool {
    let at = event.seq_at;
    bytes.len() == event.bytes.len()
        && bytes[..at] == event.bytes[..at]
        && bytes[at..at + 8] == position.to_be_bytes()
        && bytes[at + 8..] == event.bytes[at + 8..]
        && event.position.is_none_or(|known| known == position)
}

/// What a test knows of the events of a store.
pub struct Events<'a> {
    /// All that were ever submitted, in order. Positions are filled in as they are seen.
    pub all: &'a mut Vec<Event>,
    /// How many of them are durable: at least, and at most.
    pub durable: (usize, usize),
    /// The deletions that are durable, as `State` has them. The others hide nothing yet, as a crash could undo them.
    pub deletions: Arc<BTreeMap<u32, usize>>,
    /// Events from before this time may be forgotten, with all that came before them.
    pub kept_since: u64,
    /// Whether events may become durable or be forgotten while this runs: the store has its own threads.
    pub moving: bool,
}

/// Compares everything that isn't in a view. `dids`: all that were ever used.
pub fn compare_store(store: &Engine<Sim>, state: &State, dids: &BTreeSet<String>, events: &mut Events<'_>, random: &mut Random) -> Same {
    let accounts: Vec<(u32, String)> = state.owners.iter().skip(1).map(|(number, owner)| (*number, owner.did.clone())).collect();
    same!(store.accounts_after(None, usize::MAX) == accounts, "other accounts than {:?}", accounts.iter().map(|it| it.0).collect::<Vec<_>>());
    let (after, limit) = (random.below(state.unused as usize + 2) as u32, random.below(4));
    let some: Vec<_> = accounts.iter().filter(|it| it.0 > after).take(limit).cloned().collect();
    same!(store.accounts_after(Some(after), limit) == some, "accounts_after({after}, {limit})");
    for did in dids {
        same!(store.account(did) == state.account(did), "{did} is {:?}, and not {:?}", store.account(did), state.account(did));
    }
    for number in state.deletions.keys().chain(&[state.unused + 1000]) {
        same!(store.view(*number, Reads::Wait).is_none(), "the account {number} has a view");
    }
    compare_events(store, state, events, random)
}

fn events_from(store: &Engine<Sim>, from: u64, most: usize) -> Result<store::Events, String> {
    let answer = match store.events_after(Position(from), most, Reads::Cached) {
        Err(ReadError::Cold) => store.events_after(Position(from), most, Reads::Wait),
        other => other,
    };
    answer.map_err(|error| format!("events_after({from}, {most}): {error:?}"))
}

fn compare_events(store: &Engine<Sim>, state: &State, events: &mut Events<'_>, random: &mut Random) -> Same {
    let mut found: Vec<(u64, Bytes)> = Vec::new();
    let most = *random.pick(&[1, 1000, 100_000]);
    let (mut at, mut has_gap) = (0, false);
    let ended = loop {
        let more = events_from(store, at, most)?;
        // While the store moves, the oldest events may go between two calls.
        same!(more.gap == Gap::None || at == 0 || events.moving, "a gap behind {at}, and nothing was forgotten since the call before");
        has_gap |= more.gap != Gap::None;
        same!(more.events.is_empty() || more.next.0 > at, "the events behind {at} end at {}", more.next.0);
        at = more.next.0;
        if more.events.is_empty() {
            break more.gap;
        }
        found.extend(more.events.into_iter().map(|(position, bytes)| (position.0, bytes)));
    };
    // After those, as with threads there may be more by now.
    let last = store.last_event();
    same!(found.windows(2).all(|pair| pair[0].0 < pair[1].0), "the positions of events don't grow");

    let is_moving = events.moving || events.durable.0 < events.durable.1;
    // Which ones those are: the last durable ones that aren't hidden, without the oldest if those may go.
    let visible: Vec<usize> = (0..events.durable.1.min(state.events)).filter(|n| events.deletions.get(&events.all[*n].account).is_none_or(|before| n >= before)).collect();
    // Which ones these are: a walk along the visible ones. The oldest may be gone, and while the store moves they can go between two calls.
    let (mut at, mut matched, mut gone, mut holes) = (0, Vec::new(), 0, Vec::new());
    for (position, bytes) in &found {
        let mut skipped = Vec::new();
        let mut it = None;
        while let Some(&n) = visible.get(at) {
            at += 1;
            if is_event(&events.all[n], *position, bytes) {
                it = Some(n);
                break;
            }
            skipped.push(n);
        }
        let Some(n) = it else {
            let sizes: Vec<usize> = visible.iter().map(|n| events.all[*n].bytes.len()).collect();
            let theirs: Vec<(u64, usize)> = found.iter().map(|it| (it.0, it.1.len())).collect();
            return Err(format!("other events: {theirs:?}, and not those with the sizes {sizes:?}"));
        };
        if matched.is_empty() { gone = skipped.len() } else { holes.extend(skipped) };
        matched.push(n);
    }
    if matched.is_empty() {
        // They are all gone, or all still to come.
        gone = visible.len();
        at = visible.len();
    }
    // Whatever is older than an old one goes with it.
    let may_go = |n: usize| (n..events.all.len()).any(|n| events.all[n].time_ms < events.kept_since);
    if !holes.is_empty() {
        same!(is_moving, "{} events are missing between others that are there", holes.len());
        same!(has_gap, "the events {holes:?} went while somebody read, and he hears nothing of it");
        same!(holes.iter().all(|n| may_go(*n)), "of the events {holes:?}, which are missing between others, not all are old");
    }
    if gone > 0 {
        same!(has_gap, "{gone} events are gone, and nobody hears of it");
        same!(may_go(visible[gone - 1]), "{gone} events are gone, and the last of them isn't old");
    }
    // Only those that may still be to come are missing at the end. While the store moves, all that are left may have gone before the last question, and the answer says so.
    let mut left = visible[at..].iter().copied().filter(|n| *n < events.durable.0);
    let is_told = events.moving && ended != Gap::None;
    same!(left.clone().all(|n| is_told && may_go(n)), "the events {:?} are durable and not there, and the last answer said {ended:?}", left.next());
    let expected = matched;
    for (number, (position, _)) in expected.iter().zip(&found) {
        events.all[*number].position = Some(*position);
    }

    // The last one ever, also if it is hidden now. So it may be one whose position nobody was told.
    let durable = (events.durable.0..=events.durable.1.min(state.events)).rev();
    let is_last = durable.map(|n| n.checked_sub(1)).any(|n| match n {
        None => last.is_none(),
        Some(n) => last.is_some_and(|last| events.all[n].position.is_none_or(|position| position == last.0)),
    });
    same!(is_last, "last_event is {last:?}");
    same!(found.last().is_none_or(|it| last >= Some(Position(it.0))), "last_event is before the last one that is there");

    for _ in 0..3 {
        let time = match expected.is_empty() || random.one_in(4) {
            true => events.kept_since + random.below(100_000) as u64,
            false => events.all[*random.pick(&expected)].time_ms + random.below(3) as u64 - 1,
        };
        let first = expected.iter().find(|n| events.all[**n].time_ms >= time).map(|n| events.all[*n].position.unwrap());
        let theirs = store.first_event_since(time).map(|position| position.0);
        // With threads more may have become durable since, and old ones may have been forgotten. Only an older event than this is wrong.
        // One of a deleted account may come first if there are too many of those for one look, which takes thousands.
        let is_earlier = crate::has_small_limits() && theirs.is_some_and(|its| first.is_none_or(|first| its < first));
        let may_be = theirs == first || is_earlier || is_moving && (theirs.is_none() || first.is_none() || theirs >= first);
        same!(may_be, "first_event_since({time}) is {theirs:?}, and not {first:?}");
        if found.is_empty() {
            continue;
        }
        let at = random.below(found.len());
        let from = found[at].0 - *random.pick(&[0, 1]);
        let most = *random.pick(&[0, 1, 500, 5000]);
        let mut expected = Vec::new();
        for (position, bytes) in found.iter().filter(|it| it.0 > from) {
            let size: usize = expected.iter().map(|it: &(Position, Bytes)| it.1.len()).sum();
            if !expected.is_empty() && size + bytes.len() > most {
                break;
            }
            expected.push((Position(*position), bytes.clone()));
        }
        // Whoever has these goes on from `next`, so if a cold one ended them it has to be behind the last one that came.
        let store::Events { events: theirs, next, .. } = events_from(store, from, most)?;
        same!(theirs.last().is_none_or(|last| last.0 == next), "events_after({from}, {most}) goes on from {}, and not from its last event", next.0);
        // Those that are cold may be left for the next call, but not all.
        let is_part = expected.starts_with(&theirs) && theirs.is_empty() == expected.is_empty();
        let all = store.events_after(Position(from), most, Reads::Wait).map_err(|error| format!("events_after({from}, {most}): {error:?}"))?.events;
        // While the store moves, what it gives may begin behind the expected one, as the oldest events can go at any moment. Each of them is one
        // that was submitted, with its position in it.
        let is_known = |some: &[(Position, Bytes)]| {
            let grows = some.windows(2).all(|pair| pair[0].0.0 < pair[1].0.0);
            grows && some.iter().all(|(at, bytes)| at.0 > from && visible.iter().any(|n| is_event(&events.all[*n], at.0, bytes)))
        };
        // One answer goes over so many events at the most, however few bytes they have.
        let is_shorter = crate::has_small_limits() && expected.starts_with(&all) && !all.is_empty();
        let is_same = is_part && (all == expected || is_shorter) || is_moving && is_known(&theirs) && is_known(&all);
        same!(is_same, "events_after({from}, {most}) gives {}, {} and not {}", theirs.len(), all.len(), expected.len());
    }
    Ok(())
}

pub fn dag_cbor(bytes: &[u8]) -> Cid {
    Cid::of(Codec::DagCbor, bytes)
}
