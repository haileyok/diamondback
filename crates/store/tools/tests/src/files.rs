//! A base or a top against sorted maps.

use cbor::{Cid, Codec};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::ops::Bound;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use store::disk::DiskFile;
use store::files::{Copy, Found, Kind, NO_KEY, RECORD, ROW, Stamp, Table, Writer};
use store::sum::Secret;
use store::table::{self, Broken, COPIES, Fences, PIECE, Pages, Regions, Seal, read_header};
use store::{Head, ReadError, Reads};
use syntax::Tid;

const SECRET: u64 = 0x1234_5678_9abc_def0;

thread_local! {
    /// How often this thread has read in a `Memory`.
    static READS: Cell<usize> = const { Cell::new(0) };
}

// ---- A file in memory

#[derive(Default)]
struct Memory {
    bytes: Mutex<Vec<u8>>,
    /// Of 256 reads that may not wait, how many say `Cold`.
    cold: u64,
    state: AtomicU64,
    /// How many writes succeed, if not all do.
    writes: Option<AtomicUsize>,
    /// This byte comes back as another one.
    damaged: Option<usize>,
}

impl Memory {
    fn of(bytes: Vec<u8>) -> Memory {
        Memory { bytes: Mutex::new(bytes), ..Memory::default() }
    }

    fn bytes(&self) -> Vec<u8> {
        self.bytes.lock().unwrap().clone()
    }
}

impl DiskFile for Memory {
    fn length(&self) -> io::Result<u64> {
        Ok(self.bytes.lock().unwrap().len() as u64)
    }

    fn read(&self, at: u64, buffer: &mut [u8], reads: Reads) -> Result<(), ReadError> {
        READS.set(READS.get() + 1);
        if reads == Reads::Cached && self.cold > 0 {
            let n = self.state.fetch_add(1, Ordering::Relaxed);
            if crate::random(n + 1)() >> 56 < self.cold {
                // What a file in the cache in part would do.
                buffer.fill(0xee);
                return Err(ReadError::Cold);
            }
        }
        let bytes = self.bytes.lock().unwrap();
        let at = at as usize;
        match bytes.get(at..at + buffer.len()) {
            Some(part) => {
                buffer.copy_from_slice(part);
                if let Some(byte) = self.damaged.and_then(|damaged| buffer.get_mut(damaged.checked_sub(at)?)) {
                    *byte ^= 0x10;
                }
                Ok(())
            }
            None => Err(ReadError::Failed),
        }
    }

    fn write(&self, at: u64, new: &[u8]) -> io::Result<()> {
        if let Some(left) = &self.writes {
            if left.load(Ordering::Relaxed) == 0 {
                return Err(io::Error::other("full"));
            }
            left.fetch_sub(1, Ordering::Relaxed);
        }
        let mut bytes = self.bytes.lock().unwrap();
        let end = at as usize + new.len();
        if bytes.len() < end {
            bytes.resize(end, 0);
        }
        bytes[at as usize..end].copy_from_slice(new);
        Ok(())
    }

    fn begin_sync(&self) {}

    fn sync(&self) -> io::Result<()> {
        Ok(())
    }
}

// ---- The model

#[derive(Clone)]
struct Block {
    cid: Cid,
    rev: u64,
    bytes: Vec<u8>,
}

/// What a file was written from. Keys have their first byte.
#[derive(Clone)]
struct Model {
    stamp: Stamp,
    /// The commit and the nodes.
    blocks: Vec<Block>,
    /// `None`: gone.
    records: BTreeMap<Vec<u8>, Option<Block>>,
    rows: BTreeMap<Vec<u8>, Vec<u8>>,
}

/// What a file says of a key.
#[derive(Clone, PartialEq)]
enum Said {
    Gone,
    Record(Cid, u64, Vec<u8>),
    Row(Vec<u8>),
}

impl std::fmt::Debug for Said {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Said::Gone => write!(f, "Gone"),
            Said::Record(cid, rev, bytes) => write!(f, "Record({}, {rev}, {} bytes)", cid.to_text(), bytes.len()),
            Said::Row(value) => write!(f, "Row({} bytes)", value.len()),
        }
    }
}

/// How the writer of a large account goes about it.
#[derive(Clone, Copy, Debug)]
struct Large {
    /// The caller knows where each record stands.
    has_places: bool,
    /// How much of the tables it writes at once
    room: usize,
}

impl Model {
    fn write(&self, file: &impl DiskFile) -> io::Result<u64> {
        self.write_with(Writer::new(file, SECRET, self.stamp)?)
    }

    /// The file by such a writer, and how much it had put aside
    fn large_file(&self, large: Large) -> (Vec<u8>, u64) {
        let file = Memory::default();
        let mut writer = Writer::large(&file, SECRET, self.stamp, Box::new(|| Ok(Memory::default()))).unwrap();
        if !large.has_places {
            let length = self.write_with(writer).unwrap();
            assert_eq!(length, file.length().unwrap());
            return (file.bytes(), 0);
        }
        for block in &self.blocks {
            writer.block(&block.cid, block.rev, &block.bytes).unwrap();
        }
        let mut places = BTreeMap::new();
        for (key, record) in &self.records {
            let Some(Block { cid, rev, bytes }) = record else {
                writer.gone(key);
                continue;
            };
            let place = *places.entry(cid.to_bytes()).or_insert_with(|| writer.end());
            if place == writer.end() {
                let at = writer.first(key, cid, *rev, bytes).unwrap();
                places.insert(cid.to_bytes(), at);
            } else {
                writer.again(key, cid, *rev, bytes, place).unwrap();
            }
            let at = places[&cid.to_bytes()];
            assert!(writer.read(at, 36 + bytes.len()).unwrap() == [&cid.to_bytes()[..], bytes].concat());
        }
        for (key, value) in &self.rows {
            writer.row(key, value).unwrap();
        }
        let mut ending = writer.end_here().unwrap();
        while !ending.go_on(large.room).unwrap() {}
        assert_eq!(ending.length(), file.length().unwrap());
        (file.bytes(), ending.aside())
    }

    fn write_with<F: DiskFile>(&self, mut writer: Writer<'_, F>) -> io::Result<u64> {
        for block in &self.blocks {
            writer.block(&block.cid, block.rev, &block.bytes)?;
        }
        for (key, record) in &self.records {
            match record {
                Some(block) => writer.record(key, &block.cid, block.rev, &block.bytes)?,
                None => writer.gone(key),
            }
        }
        for (key, value) in &self.rows {
            writer.row(key, value)?;
        }
        writer.finish()
    }

    fn file(&self) -> Vec<u8> {
        let file = Memory::default();
        let length = self.write(&file).unwrap();
        let bytes = file.bytes();
        assert_eq!(length, bytes.len() as u64);
        bytes
    }

    fn all(&self) -> BTreeMap<Vec<u8>, Said> {
        let rows = self.rows.iter().map(|(key, value)| (key.clone(), Said::Row(value.clone())));
        let records = self.records.iter().map(|(key, record)| {
            let said = match record {
                Some(block) => Said::Record(block.cid, block.rev, block.bytes.clone()),
                None => Said::Gone,
            };
            (key.clone(), said)
        });
        rows.chain(records).collect()
    }

    /// By prefix: each entry as (CID, rev, length, key), sorted.
    fn digests(&self) -> BTreeMap<u64, Vec<Entry>> {
        let mut all: BTreeMap<u64, Vec<Entry>> = BTreeMap::new();
        let blocks = self.blocks.iter().map(|block| (block, None));
        let records = self.records.iter().filter_map(|(key, block)| Some((block.as_ref()?, Some(key.clone()))));
        for (block, key) in blocks.chain(records) {
            let entry = (block.cid.to_bytes(), block.rev, block.bytes.len() as u32, key);
            all.entry(prefix(&block.cid)).or_default().push(entry);
        }
        all.values_mut().for_each(|entries| entries.sort());
        all
    }

    /// The blocks of the CAR, in order: a record that has several keys only once.
    fn car(&self) -> Vec<([u8; 36], Vec<u8>)> {
        let mut seen = BTreeSet::new();
        let mut car: Vec<_> = self.blocks.iter().map(|block| (block.cid.to_bytes(), block.bytes.clone())).collect();
        for block in self.records.values().flatten() {
            if seen.insert(block.cid.to_bytes()) {
                car.push((block.cid.to_bytes(), block.bytes.clone()));
            }
        }
        car
    }
}

type Entry = ([u8; 36], u64, u32, Option<Vec<u8>>);

fn prefix(cid: &Cid) -> u64 {
    u64::from_be_bytes(cid.digest[..8].try_into().unwrap())
}

#[derive(Clone, Copy, Debug)]
enum Keys {
    /// As a repo has them.
    Usual,
    /// Up to 1,024 bytes that share a long start, or a short one.
    Long,
    /// Any bytes, of any length from 0 on.
    Any,
}

#[derive(Clone, Copy, Debug)]
struct Plan {
    seed: u64,
    kind: Kind,
    head: bool,
    nodes: usize,
    records: usize,
    gone: usize,
    rows: usize,
    keys: Keys,
    /// How many bits of the first 8 bytes of a digest may be other than 0, or 64: CIDs are what they should be.
    bits: u32,
    /// Of 256 records, how many are the same as another one. With 0, no two blocks are the same.
    same: u64,
    /// Blocks have less than this many bytes, and 12.
    size: u64,
}

const USUAL: Plan = Plan {
    seed: 1,
    kind: Kind::Base,
    head: true,
    nodes: 5,
    records: 20,
    gone: 0,
    rows: 0,
    keys: Keys::Usual,
    bits: 64,
    same: 10,
    size: 600,
};

impl Plan {
    fn model(&self) -> Model {
        let mut random = crate::random(self.seed);
        let mut block = |codec, rev| {
            // Long enough to be different from each other, but for a few empty ones
            let length = if self.same > 0 && random() % 100 == 0 { 0 } else { 12 + random() % self.size };
            let bytes: Vec<u8> = (0..length).map(|_| random() as u8).collect();
            let mut cid = Cid::of(codec, &bytes);
            if self.bits < 64 {
                let start = if self.bits == 0 { 0 } else { prefix(&cid) >> (64 - self.bits) };
                cid.digest[..8].copy_from_slice(&start.to_be_bytes());
            }
            Block { cid, rev, bytes }
        };
        let mut random = crate::random(self.seed ^ 0xabcdef);
        let commit = block(Codec::DagCbor, 7);
        let head = Head { commit: commit.cid, rev: Tid::from_u64(self.seed), data: block(Codec::DagCbor, 0).cid };
        let mut blocks = Vec::new();
        if self.head {
            blocks.push(commit);
            blocks.extend((0..self.nodes).map(|i| block(Codec::DagCbor, 1000 + i as u64)));
        }
        let mut records = BTreeMap::new();
        let mut kept: Vec<Block> = Vec::new();
        while records.len() < self.records + self.gone {
            let key = key(RECORD, self.keys, &mut random);
            if records.contains_key(&key) {
                continue;
            }
            let rev = random() >> 1;
            let record = if records.len() < self.gone {
                None
            } else if !kept.is_empty() && random() % 256 < self.same {
                Some(Block { rev, ..kept[random() as usize % kept.len()].clone() })
            } else {
                let codec = if random() % 8 == 0 { Codec::Raw } else { Codec::DagCbor };
                let block = block(codec, rev);
                kept.push(block.clone());
                Some(block)
            };
            records.insert(key, record);
        }
        let mut rows = BTreeMap::new();
        while rows.len() < self.rows {
            let most = if random() % 20 == 0 { self.size } else { 100 };
            let value = (0..random() % most).map(|_| random() as u8).collect();
            rows.insert(key(ROW, self.keys, &mut random), value);
        }
        let stamp = Stamp {
            kind: self.kind,
            account: 42 + self.seed as u32,
            position: 0x1_0000_1000 + self.seed,
            base: if self.kind == Kind::Base { 0 } else { self.seed },
            head: self.head.then_some(head),
        };
        Model { stamp, blocks, records, rows }
    }
}

fn key(first: u8, keys: Keys, random: &mut impl FnMut() -> u64) -> Vec<u8> {
    let mut key = vec![first];
    match keys {
        Keys::Usual => {
            let collections = ["app.bsky.feed.like", "app.bsky.feed.post", "app.bsky.graph.follow", "app.bsky.feed.repost"];
            key.extend_from_slice(collections[(random() % 13 % 4) as usize].as_bytes());
            key.push(b'/');
            // Two years of times
            let micros = 1_700_000_000_000_000 + random() % 63_000_000_000_000;
            key.extend_from_slice(Tid::from_parts(micros, 5).unwrap().to_text().as_bytes());
        }
        Keys::Long => {
            let shares = [0, 3, 500, 1000, 1020][random() as usize % 5];
            let length = shares + random() as usize % (1025 - shares);
            key.resize(1 + shares, b'a' + (random() % 2) as u8);
            key.resize_with(1 + length, || b'a' + (random() % 3) as u8);
        }
        Keys::Any => {
            let length = random() % 1025 >> (random() % 11);
            key.resize_with(1 + length as usize, || [0, 1, 0x7f, 0xff, random() as u8][random() as usize % 5]);
        }
    }
    key
}

// ---- Asking

/// First without waiting, up to three times. What comes after `Cold` has to be the answer all the same.
fn ask<T>(mut call: impl FnMut(Reads) -> Result<T, ReadError>) -> Result<T, ReadError> {
    for _ in 0..3 {
        match call(Reads::Cached) {
            Err(ReadError::Cold) => {}
            answer => return answer,
        }
    }
    let answer = call(Reads::Wait);
    assert!(!matches!(answer, Err(ReadError::Cold)), "Cold, though it may wait");
    answer
}

/// A block. Whatever is given is right, also if the file is damaged.
fn block(table: &Table<Memory>, at: u64, length: u32, sum: u64, crafted: bool) -> Result<(Cid, Vec<u8>), ReadError> {
    let (cid, bytes) = ask(|reads| table.block(at, length, sum, reads))?;
    assert_eq!(bytes.len(), length as usize);
    assert!(crafted || Cid::of(cid.codec, &bytes) == cid, "a block that isn't what its CID says");
    let mut other = Cid { codec: if cid.codec == Codec::Raw { Codec::DagCbor } else { Codec::Raw }, ..cid };
    assert!(ask(|reads| table.starts_with(at, &cid, reads))? && !ask(|reads| table.starts_with(at, &other, reads))?);
    (other.codec, other.digest[31]) = (cid.codec, cid.digest[31] ^ 1);
    assert!(!ask(|reads| table.starts_with(at, &other, reads))?);
    Ok((cid, bytes))
}

fn said(table: &Table<Memory>, key: &[u8], found: Found, crafted: bool) -> Result<Said, ReadError> {
    Ok(match found {
        Found::Gone => Said::Gone,
        Found::At { at, length, rev, sum } if key[0] == RECORD => {
            let (cid, bytes) = block(table, at, length, sum, crafted)?;
            Said::Record(cid, rev, bytes)
        }
        Found::At { at, length, rev, sum } => {
            assert_eq!(rev, 0);
            Said::Row(ask(|reads| table.row(at, length, sum, reads))?)
        }
    })
}

/// Every answer has to be right, or `Failed` if `damaged`. Gives how many were `Failed`.
struct Check<'a> {
    table: &'a Table<Memory>,
    model: &'a Model,
    all: BTreeMap<Vec<u8>, Said>,
    digests: BTreeMap<u64, Vec<Entry>>,
    crafted: bool,
    damaged: bool,
    failed: usize,
    asked: usize,
}

impl<'a> Check<'a> {
    fn new(table: &'a Table<Memory>, model: &'a Model, crafted: bool) -> Check<'a> {
        let (all, digests) = (model.all(), model.digests());
        Check { table, model, all, digests, crafted, damaged: false, failed: 0, asked: 0 }
    }

    fn is<T: PartialEq + std::fmt::Debug>(&mut self, answer: Result<T, ReadError>, right: T, what: &str) {
        self.asked += 1;
        match answer {
            Ok(answer) => {
                let short = |value: &T| format!("{value:?}").chars().take(500).collect::<String>();
                assert!(answer == right, "{what}: {}, not {}", short(&answer), short(&right));
            }
            Err(error) => {
                assert!(self.damaged && error == ReadError::Failed, "{what}: {error:?}");
                self.failed += 1;
            }
        }
    }

    fn key(&mut self, key: &[u8]) {
        let answer = ask(|reads| self.table.find(key, reads))
            .and_then(|found| found.map(|found| said(self.table, key, found, self.crafted)).transpose());
        let right = self.all.get(key).cloned();
        self.is(answer, right, "find");
    }

    /// Goes up to `most` steps from a key.
    fn walk(&mut self, from: &[u8], reverse: bool, most: usize) {
        let right: Vec<(Vec<u8>, Said)> = if reverse {
            let before = self.all.range::<[u8], _>((Bound::Unbounded, Bound::Excluded(from)));
            before.rev().take(most).map(|(key, said)| (key.clone(), said.clone())).collect()
        } else {
            let after = self.all.range::<[u8], _>((Bound::Included(from), Bound::Unbounded));
            after.take(most).map(|(key, said)| (key.clone(), said.clone())).collect()
        };
        let mut cursor = self.table.cursor(from, reverse);
        for (key, right) in &right {
            let answer = ask(|reads| self.table.next(&mut cursor, reads)).and_then(|entry| {
                let Some((key, found)) = entry else { return Ok(None) };
                Ok(Some((said(self.table, &key, found, self.crafted), key)))
            });
            match answer {
                // The key is right, whatever became of its value.
                Ok(Some((answer, found))) => {
                    assert_eq!(&found, key);
                    self.is(answer, right.clone(), "a cursor's value");
                }
                Ok(None) => panic!("a cursor ended early"),
                Err(error) => {
                    self.is(Err(error), Said::Gone, "a cursor");
                    // It stays where it was.
                    assert!(self.table.next(&mut cursor, Reads::Wait).is_err());
                    return;
                }
            }
        }
        if right.len() < most {
            for _ in 0..2 {
                let end = ask(|reads| self.table.next(&mut cursor, reads));
                self.is(end, None, "a cursor's end");
            }
        }
    }

    fn digest(&mut self, prefix: u64, room: usize) {
        let answer = self.entries(prefix, room);
        let right = self.digests.get(&prefix).cloned().unwrap_or_default();
        self.is(answer, right, "digests");
    }

    fn entries(&self, prefix: u64, room: usize) -> Result<Vec<Entry>, ReadError> {
        let mut entries = Vec::new();
        let mut places = BTreeSet::new();
        let mut from = 0;
        loop {
            let (copies, next) = ask(|reads| self.table.digests(prefix, from, room, reads))?;
            assert!(copies.len() <= room.max(1));
            assert!(next.is_none() || copies.len() == room.max(1));
            for copy in &copies {
                assert!(places.insert((copy.at, copy.page)), "an entry came twice");
                let (cid, _) = block(self.table, copy.at, copy.length, copy.sum, self.crafted)?;
                let key = ask(|reads| self.table.key_of(copy, reads))?;
                entries.push((cid.to_bytes(), copy.rev, copy.length, key));
            }
            match next {
                None => break,
                Some(next) => {
                    assert!(next > from);
                    from = next;
                }
            }
        }
        entries.sort();
        Ok(entries)
    }

    fn car(&mut self) {
        let mut file = Vec::new();
        // As an export reads it
        let mut next = 0;
        loop {
            let room = [0, PIECE - 1, PIECE, 3 * PIECE + 5, 1 << 20][(next as usize + self.all.len()) % 5];
            match ask(|reads| self.table.pieces(next, room, reads)) {
                Ok(pieces) if pieces.is_empty() => break,
                Ok(pieces) => {
                    assert!(pieces.len() <= room.max(PIECE));
                    next += pieces.len().div_ceil(PIECE) as u64;
                    file.extend(pieces);
                }
                Err(error) => return self.is::<()>(Err(error), (), "pieces"),
            }
        }
        assert_eq!(file.len() as u64, self.table.car_length());
        let answer = match &self.model.stamp.head {
            None => Ok((file.is_empty(), Vec::new())),
            Some(head) => blocks_of(&file, self.crafted).map(|(roots, blocks)| (roots == [head.commit.to_bytes()], blocks)),
        };
        // What comes is right, or doesn't come.
        let (is_right, blocks) = answer.expect("a CAR with damage in it");
        assert!(is_right);
        self.is(Ok(blocks), self.model.car(), "the CAR");
    }

    fn everything(&mut self, random: &mut impl FnMut() -> u64) {
        assert!(*self.table.stamp() == self.model.stamp);
        self.car();
        let keys: Vec<Vec<u8>> = self.all.keys().cloned().collect();
        for key in &keys {
            self.key(key);
        }
        // Keys beside those that are there
        let mut starts = vec![vec![], vec![0], vec![1], vec![2], vec![255; 1025], vec![1; 1200]];
        for key in keys.iter().step_by(keys.len() / 1000 + 1) {
            starts.extend([key.clone(), [&key[..], &[0]].concat(), key[..key.len() - 1].to_vec()]);
            let mut other = key.clone();
            let at = random() as usize % key.len();
            other[at] = other[at].wrapping_add(if random() % 2 == 0 { 1 } else { 255 });
            starts.push(other);
        }
        for (i, start) in starts.iter().enumerate() {
            self.key(start);
            let steps = if i < 6 || keys.len() < 50 { usize::MAX } else { 1 + random() as usize % 20 };
            self.walk(start, false, steps);
            self.walk(start, true, steps);
        }
        let prefixes: Vec<u64> = self.digests.keys().copied().collect();
        let rooms = [1, 2, 3, 64, COPIES - 1, COPIES, COPIES + 1, 1000];
        for (i, prefix) in prefixes.iter().enumerate() {
            let many = self.digests[prefix].len() > 1000;
            self.digest(*prefix, if many { 64 + i % 100 } else { rooms[i % rooms.len()] });
            if i % (prefixes.len() / 1000 + 1) == 0 {
                self.digest(prefix.wrapping_add(1), 5);
                self.digest(prefix.wrapping_sub(1), 5);
            }
        }
        for prefix in [0, 1, u64::MAX, u64::MAX - 1, 1 << 63, random(), random()] {
            self.digest(prefix, 64);
        }
    }
}

/// A CAR's roots and blocks. If CIDs were chosen, `car::Reader` can't take it.
fn blocks_of(file: &[u8], crafted: bool) -> Result<(Vec<[u8; 36]>, Vec<([u8; 36], Vec<u8>)>), ReadError> {
    let mut reader = car::Reader::new(file).map_err(|_| ReadError::Failed)?;
    let roots = reader.roots().iter().map(|root| root.to_bytes()).collect();
    let mut blocks = Vec::new();
    if crafted {
        let mut rest = file;
        let mut is_header = true;
        while !rest.is_empty() {
            let (length, at) = encoding::varint_decode(rest).ok_or(ReadError::Failed)?;
            let part = rest.get(at..at + length as usize).ok_or(ReadError::Failed)?;
            if !std::mem::take(&mut is_header) {
                blocks.push((part[..36].try_into().unwrap(), part[36..].to_vec()));
            }
            rest = &rest[at + length as usize..];
        }
        return Ok((roots, blocks));
    }
    while let Some((cid, content)) = reader.next().map_err(|_| ReadError::Failed)? {
        blocks.push((cid.to_bytes(), content.to_vec()));
    }
    Ok((roots, blocks))
}

fn regions(bytes: &[u8]) -> Regions {
    read_header(&Secret::new(SECRET), &bytes[..256]).unwrap().1
}

fn try_all(plan: Plan) {
    let model = plan.model();
    try_file(plan, &model, model.file());
    if plan.records + plan.rows < 1000 || plan.seed % 4 == 1 {
        for large in [Large { has_places: false, room: usize::MAX }, Large { has_places: true, room: 1 + plan.seed as usize * 1000 }] {
            try_file(plan, &model, model.large_file(large).0);
        }
    }
}

fn try_file(plan: Plan, model: &Model, bytes: Vec<u8>) {
    let mut random = crate::random(plan.seed + 99);
    let mut asked = 0;
    for cold in [0, 100] {
        // Each time another read is the first that says `Cold`.
        let state = AtomicU64::new(1000 * plan.seed);
        let file = || {
            let state = AtomicU64::new(state.fetch_add(1, Ordering::Relaxed));
            Memory { cold, state, ..Memory::of(bytes.clone()) }
        };
        let table = ask(|reads| Table::open(file(), SECRET, reads)).ok().unwrap();
        let mut check = Check::new(&table, model, plan.bits < 64);
        check.everything(&mut random);
        asked += check.asked;
    }
    if model.records.len() + model.rows.len() < 1000 {
        return;
    }
    let r = regions(&bytes);
    println!(
        "{} bytes: car {}, rows {}, {} pages of keys {}, fences {}, {} digests {}. {asked} answers. {plan:?}",
        bytes.len(), r.car - 256, r.rows - r.car, r.pages, r.keys - r.rows, r.fences - r.keys, r.copies, r.digests - r.fences
    );
}

// ---- Tests

#[test]
fn small_ones() {
    let mut seed = 100;
    for kind in [Kind::Base, Kind::Top, Kind::AsIs] {
        for keys in [Keys::Usual, Keys::Long, Keys::Any] {
            for (records, gone, rows) in [(0, 0, 0), (1, 0, 0), (0, 0, 1), (0, 1, 0), (3, 2, 4), (200, 50, 100)] {
                for bits in [64, 0, 3] {
                    seed += 1;
                    try_all(Plan { seed, kind, keys, records, gone, rows, bits, ..USUAL });
                }
            }
        }
    }
    // Without a head there are only rows. A repo can be empty: a commit and an empty node.
    for rows in [0, 1, 7, 500] {
        try_all(Plan { seed: 7 + rows as u64, head: false, kind: Kind::Top, records: 0, rows, ..USUAL });
        try_all(Plan { seed: 88 + rows as u64, nodes: 1, kind: Kind::Top, records: 0, rows, ..USUAL });
    }
}

#[test]
fn large_ones() {
    try_all(Plan { seed: 1, nodes: 5_000, records: 50_000, ..USUAL });
    try_all(Plan { seed: 2, kind: Kind::Top, nodes: 100, records: 1_000, gone: 500, rows: 50_000, size: 50, ..USUAL });
    try_all(Plan { seed: 3, keys: Keys::Long, records: 20_000, same: 128, size: 40, ..USUAL });
    try_all(Plan { seed: 4, keys: Keys::Any, records: 20_000, size: 40, ..USUAL });
    // Crowded digests: about 200 and 12 for each prefix, in a small part of the numbers.
    try_all(Plan { seed: 5, records: 50_000, bits: 8, size: 40, ..USUAL });
    try_all(Plan { seed: 6, records: 50_000, bits: 12, size: 40, ..USUAL });
}

/// So many that all tables are sorted on the disk. They have to say the same.
#[test]
fn tables_that_are_put_aside() {
    let plan = Plan { seed: 31, kind: Kind::Top, records: 170_000, gone: 30_000, rows: 40_000, same: 40, size: 30, ..USUAL };
    let model = plan.model();
    for large in [Large { has_places: false, room: usize::MAX }, Large { has_places: true, room: 200_000 }] {
        let (bytes, aside) = model.large_file(large);
        assert!(!large.has_places || aside > 15_000_000, "{aside}");
        try_file(plan, &model, bytes);
    }
}

/// Whatever a byte becomes there while the file is written, nothing comes of the file.
#[test]
fn what_is_put_aside_is_as_it_was() {
    let model = Plan { seed: 32, kind: Kind::Top, records: 170_000, gone: 30_000, rows: 40_000, same: 40, size: 30, ..USUAL }.model();
    let (_, aside) = model.large_file(Large { has_places: true, room: usize::MAX });
    assert!(aside > 5_000_000, "{aside}");
    let mut random = crate::random(12);
    for i in 0..12 {
        // The first bytes and the last ones too
        let damaged = match i {
            0 | 1 => i,
            2 | 3 => aside as usize + 1 - i,
            _ => random() as usize % aside as usize,
        };
        let file = Memory::default();
        let writer = Writer::large(&file, SECRET, model.stamp, Box::new(move || Ok(Memory { damaged: Some(damaged), ..Memory::default() }))).unwrap();
        assert!(model.write_with(writer).is_err(), "{damaged} of {aside}");
    }
}

/// The beginnings of the pages stand among these, and are the smaller part unless many keys begin alike.
#[test]
fn beginnings_that_are_put_aside_are_as_they_were() {
    let mut model = Plan { seed: 33, kind: Kind::Top, records: 10, rows: 10, ..USUAL }.model();
    let begins = "k".repeat(600);
    model.rows = (0..8_000).map(|i| ([&[ROW][..], format!("{begins}{i:04}{}", "z".repeat(200)).as_bytes()].concat(), b"v".to_vec())).collect();
    let (_, aside) = model.large_file(Large { has_places: true, room: usize::MAX });
    // 257 pages take about a megabyte, and behind them stands what they begin with, 156 KB.
    assert!(aside > 2 * (1_100 << 10), "{aside}");
    for damaged in (0..aside as usize).step_by(100_000) {
        let file = Memory::default();
        let writer = Writer::large(&file, SECRET, model.stamp, Box::new(move || Ok(Memory { damaged: Some(damaged), ..Memory::default() }))).unwrap();
        assert!(model.write_with(writer).is_err(), "{damaged} of {aside}");
    }
}

/// Larger than the buffer, some of them several times
#[test]
fn large_values() {
    for seed in 20..23 {
        try_all(Plan { seed, kind: Kind::Top, records: 20, gone: 3, rows: 60, same: 100, size: 150_000, ..USUAL });
    }
}

/// All with the same first 8 bytes, but different digests.
#[test]
fn one_prefix() {
    try_all(Plan { seed: 9, records: 3_000, bits: 0, size: 40, ..USUAL });
}

#[test]
fn one_record_with_100_000_keys() {
    let mut model = Plan { records: 100_001, same: 0, size: 100, ..USUAL }.model();
    let records: Vec<Block> = model.records.values().take(2).map(|record| record.clone().unwrap()).collect();
    for (i, record) in model.records.values_mut().enumerate() {
        // All but one key
        let rev = record.as_ref().unwrap().rev;
        *record = Some(Block { rev, ..records[(i == 7) as usize].clone() });
    }
    let bytes = model.file();
    let r = regions(&bytes);
    assert!(r.car < 10_000, "it stands there more than once");
    let table = Table::open(Memory { cold: 20, ..Memory::of(bytes) }, SECRET, Reads::Wait).ok().unwrap();
    let mut check = Check::new(&table, &model, false);
    check.car();
    check.digest(prefix(&records[0].cid), 64);
    check.digest(prefix(&records[0].cid), 100_000);
    check.digest(prefix(&records[0].cid), usize::MAX);
    check.digest(prefix(&records[1].cid), 0);
    // What `Copy`s say of the place alone
    let (copies, end) = table.digests(prefix(&records[0].cid), 0, usize::MAX, Reads::Wait).unwrap();
    assert!(copies.len() == 100_000 && end.is_none() && copies.iter().all(|copy| copy.at == copies[0].at));
}

#[test]
fn every_byte_changed_and_every_length() {
    let plan = Plan { nodes: 2, records: 6, gone: 2, rows: 4, kind: Kind::Top, size: 40, same: 100, ..USUAL };
    let model = plan.model();
    let bytes = model.file();
    let r = regions(&bytes);
    let (mut unopened, mut failed, mut asked, mut unnoticed) = (0, 0, 0, Vec::new());
    let mut try_it = |changed: Vec<u8>, at: usize, random: &mut dyn FnMut() -> u64| {
        let table = match Table::open(Memory::of(changed), SECRET, Reads::Wait) {
            Ok(table) => table,
            Err(error) => {
                assert_eq!(error, ReadError::Failed);
                unopened += 1;
                return;
            }
        };
        let mut check = Check::new(&table, &model, false);
        check.damaged = true;
        check.everything(&mut || random());
        failed += check.failed;
        asked += check.asked;
        if check.failed == 0 {
            unnoticed.push(at);
        }
    };
    let mut random = crate::random(5);
    for at in 0..bytes.len() {
        for change in [1, 0x80, 0xff, random() as u8 | 1] {
            let mut changed = bytes.clone();
            changed[at] ^= change;
            try_it(changed, at, &mut random);
        }
    }
    println!("{} bytes, {r:?}: {unopened} not opened, {failed} of {asked} answers failed, unnoticed: {unnoticed:?}", bytes.len());
    assert!(unnoticed.is_empty());

    for length in (0..bytes.len()).chain([bytes.len() + 1, bytes.len() + 4096]) {
        let mut changed = bytes.clone();
        changed.resize(length, 0);
        assert!(matches!(Table::open(Memory::of(changed), SECRET, Reads::Wait), Err(ReadError::Failed)), "{length}");
    }
}

/// Whole parts that belong elsewhere: in the same file, or in the same place of another one.
#[test]
fn parts_that_belong_elsewhere() {
    let plan = Plan { records: 2_000, rows: 1_000, kind: Kind::Top, size: 60, ..USUAL };
    let model = plan.model();
    let bytes = model.file();
    let r = regions(&bytes);
    let page = COPIES * 40 + 8;
    let (one, two) = (r.fences as usize, r.fences as usize + page);
    let mut swapped = bytes.clone();
    swapped[one..one + page].copy_from_slice(&bytes[two..two + page]);
    swapped[two..two + page].copy_from_slice(&bytes[one..one + page]);

    // The same account at another position, with another record in one place.
    let mut later = model.clone();
    later.stamp.position += 4096;
    let other = later.file();
    assert_eq!(regions(&other), r);
    let mut mixed = Vec::new();
    for (start, end) in [(r.rows, r.keys), (r.keys, r.fences), (r.fences, r.digests), (r.digests, r.pieces)] {
        let mut changed = bytes.clone();
        changed[start as usize..end as usize].copy_from_slice(&other[start as usize..end as usize]);
        mixed.push(changed);
    }
    for (i, changed) in std::iter::once(swapped).chain(mixed).enumerate() {
        let table = match Table::open(Memory::of(changed), SECRET, Reads::Wait) {
            Ok(table) => table,
            Err(error) => {
                assert!(i == 2 && error == ReadError::Failed);
                continue;
            }
        };
        let mut check = Check::new(&table, &model, false);
        check.damaged = true;
        check.everything(&mut crate::random(3));
        println!("{} of {} answers failed", check.failed, check.asked);
        assert!(check.failed > 0);
    }
    assert!(matches!(Table::open(Memory::of(bytes), SECRET + 1, Reads::Wait), Err(ReadError::Failed)));
}

/// What a file says whose sums are right, though its writer had a bug, may be wrong. But nothing panics or goes on forever.
#[test]
fn wrong_bytes_with_right_sums() {
    let plan = Plan { nodes: 2, records: 150, gone: 20, rows: 100, kind: Kind::Top, size: 20, same: 100, ..USUAL };
    let model = plan.model();
    let bytes = model.file();
    let r = regions(&bytes);
    let secret = Secret::new(SECRET);
    let seal = Seal::new(&secret, &model.stamp);
    let mut fences = bytes[r.keys as usize..r.fences as usize - 8].to_vec();
    let pages = Fences::read(&r, std::mem::take(&mut fences)).unwrap();
    // Where each part starts and ends that has a sum behind it
    let mut parts = vec![(0, 248), (r.keys as usize, r.fences as usize - 8)];
    for i in 0..pages.len() {
        let (at, length) = pages.page(i).unwrap();
        parts.push((at as usize, at as usize + length));
    }
    for i in 0..r.copy_pages() {
        let (at, length) = r.copy_page(i).unwrap();
        parts.push((at as usize, at as usize + length));
    }
    let (at, length) = r.piece_page(0).unwrap();
    parts.push((at as usize, at as usize + length));
    assert!(pages.len() >= 3 && r.copy_pages() == 2);
    let mut random = crate::random(11);
    let (mut opened, mut answers) = (0, [0; 2]);
    for round in 0..10_000 {
        let (start, end) = parts[round % parts.len()];
        let mut changed = bytes.clone();
        for _ in 0..1 + random() % 3 {
            // Lengths and counts are at the start of a part more often than elsewhere.
            let at = start + random() as usize % if random() % 2 == 0 { (end - start).min(200) } else { end - start };
            changed[at] = [0, 1, 0x80, 0xff, changed[at].wrapping_add(1), random() as u8][random() as usize % 6];
        }
        let sum = if start == 0 {
            store::sum::checksum(&secret, &changed[..248])
        } else {
            seal.sum(start as u64, &changed[start..end])
        };
        changed[end..end + 8].copy_from_slice(&sum.to_le_bytes());
        let Ok(table) = Table::open(Memory::of(changed), SECRET, Reads::Wait) else { continue };
        opened += 1;
        let mut count = |is_ok: bool| answers[is_ok as usize] += 1;
        for key in model.records.keys().chain(model.rows.keys()).step_by(9) {
            let found = table.find(key, Reads::Wait);
            count(found.is_ok());
            if let Ok(Some(Found::At { at, length, sum, .. })) = found {
                count(table.block(at, length, sum, Reads::Wait).is_ok());
                count(table.row(at, length, sum, Reads::Wait).is_ok());
            }
            for reverse in [false, true] {
                let mut cursor = table.cursor(key, reverse);
                let mut steps = 0;
                while let Ok(Some(_)) = table.next(&mut cursor, Reads::Wait) {
                    steps += 1;
                }
                assert!(steps <= 124 * pages.len());
            }
        }
        for block in model.records.values().flatten().step_by(9) {
            let copies = table.digests(prefix(&block.cid), 0, usize::MAX, Reads::Wait);
            count(copies.is_ok());
            for copy in copies.map_or(Vec::new(), |(copies, _)| copies) {
                count(table.key_of(&copy, Reads::Wait).is_ok());
            }
        }
    }
    println!("{opened} of 10000 files opened, {} answers and {} errors", answers[1], answers[0]);
    assert!(opened > 5_000 && answers[0] > 10_000 && answers[1] > 10_000);
}

/// The functions on one page agree on what any bytes mean.
#[test]
fn any_page() {
    let model = Plan { records: 150, gone: 20, rows: 100, kind: Kind::Top, size: 20, ..USUAL }.model();
    let bytes = model.file();
    let r = regions(&bytes);
    let mut random = crate::random(12);
    let mut pages = Vec::new();
    for keys in [Keys::Usual, Keys::Long, Keys::Any] {
        let mut sorted = BTreeSet::new();
        sorted.extend((0..100).map(|_| key((random() % 2) as u8, keys, &mut random)));
        let mut built = Pages::new();
        for key in &sorted {
            let (at, rev) = if key[0] == ROW { (r.rows - 5, 0) } else { (300 + random() % 90, random()) };
            built.add(key, &Found::At { at, length: 5, rev, sum: random() }).unwrap();
        }
        pages.extend((0..built.len()).map(|i| built.get(i).unwrap().to_vec()));
    }
    let (mut whole, mut broken) = (0, 0);
    for round in 0..200_000 {
        let mut page = pages[round % pages.len()].clone();
        for _ in 0..random() % 3 {
            let at = random() as usize % page.len();
            page[at] = [0, 1, 0x80, 0xff, page[at].wrapping_add(1), random() as u8][random() as usize % 6];
        }
        if random() % 4 == 0 {
            page.truncate(random() as usize % page.len());
        }
        let Ok(mut all) = table::list(&r, &page, &[], false) else {
            broken += 1;
            assert_eq!(table::list(&r, &page, &[2], true), Err(Broken));
            // An answer is still possible, from what comes before the place that is broken.
            let _ = table::find(&r, &page, &[1, b'b']);
            assert_eq!(table::entry(&r, &page, 200), Err(Broken));
            continue;
        };
        whole += 1;
        all.reverse();
        assert!(all.is_sorted_by(|a, b| a.0 < b.0));
        assert_eq!(table::list(&r, &page, &[2], true).as_ref(), Ok(&all));
        if all.is_empty() {
            continue;
        }
        let number = random() as usize % all.len();
        let (key, found) = all[number].clone();
        assert_eq!(table::find(&r, &page, &key), Ok(Some(found)));
        assert_eq!(table::entry(&r, &page, number as u32), Ok((key.clone(), found)));
        assert_eq!(table::entry(&r, &page, all.len() as u32), Err(Broken));
        let next = [&key[..], &[0]].concat();
        assert_eq!(table::find(&r, &page, &next).unwrap().is_some(), all.iter().any(|(other, _)| *other == next));
        assert_eq!(table::list(&r, &page, &key, true).unwrap(), all[..number]);
        let mut after = table::list(&r, &page, &key, false).unwrap();
        after.reverse();
        assert_eq!(after, all[number..]);
    }
    println!("{whole} pages, and {broken} broken ones");
    assert!(whole > 10_000 && broken > 10_000);
}

/// The last value that is right, and the first that isn't
#[test]
fn limits() {
    let r = Regions { car: 1000, rows: 2000, keys: 6000, fences: 7000, digests: 8000, pieces: 8016, pages: 3, copies: 1 };
    let block = |at, length| r.holds_block(at, length);
    assert!(block(256, 708) && !block(256, 709) && !block(255, 1) && block(964, 0) && !block(965, 0) && !block(1001, 0));
    let row = |at, length| r.holds_row(at, length);
    assert!(row(1000, 1000) && !row(1000, 1001) && !row(999, 1) && row(2000, 0) && !row(2001, 0) && !row(0, 0));
    let all_of = |copies: &[Copy]| {
        let mut page = Vec::new();
        copies.iter().for_each(|copy| table::write_copy(5, copy, &mut page));
        table::read_copies(&r, &page).map(|copies| copies.len())
    };
    let copies = |copy: Copy| all_of(&[copy]);
    let copy = Copy { at: 256, length: 708, rev: 1, sum: 9, page: 2 * 256 + 255 };
    assert_eq!(copies(copy), Ok(1));
    assert_eq!(copies(Copy { page: NO_KEY, ..copy }), Ok(1));
    assert_eq!(copies(Copy { page: 3 * 256, ..copy }), Err(Broken));
    assert_eq!(copies(Copy { length: 709, ..copy }), Err(Broken));
    let next = Copy { page: NO_KEY, ..copy };
    assert_eq!([all_of(&[copy, next]), all_of(&[copy, copy]), all_of(&[next, copy])], [Ok(2), Err(Broken), Err(Broken)]);

    // One page, whose fence has the key `[1; count]`
    let fences = |length: u16, count: usize| {
        let mut bytes = (count as u16).to_le_bytes().to_vec();
        bytes.extend(length.to_le_bytes());
        bytes.resize(4 + count, 1);
        let keys = 2000 + length as u64 + 8;
        let opened = |pages, keys| Fences::read(&Regions { pages, keys, ..r }, bytes.clone()).is_some_and(|fences| !fences.is_empty());
        assert!(!opened(1, keys - 1) && !opened(1, keys + 1) && !opened(2, keys) && !opened(0, keys));
        assert!(Fences::read(&Regions { pages: 0, keys: 2000, ..r }, Vec::new()).is_some_and(|fences| fences.is_empty()));
        opened(1, keys)
    };
    assert!(fences(4096, 10) && !fences(4097, 10));
    assert!(fences(33, 1) && !fences(32, 1) && !fences(32, 0));
    assert!(fences(32 + 1025, 1025) && !fences(32 + 1026, 1026));

    // Pieces of the CAR, and the pages with their sums
    let with = |car: u64| Regions { car, rows: car, ..r };
    let count = |car| with(car).piece_count();
    let piece = PIECE as u64;
    assert_eq!([count(256), count(257), count(256 + piece), count(257 + piece)], [0, 1, 1, 2]);
    let last = with(256 + 513 * piece);
    assert_eq!([0, 511, 512, 513].map(|n| last.piece_page(n)), [Some((8000, 4096)), Some((8000, 4096)), Some((8000 + 4104, 8)), None]);

    // The entries by digest, 102 in a page of them
    let with = Regions { copies: COPIES as u64 + 2, ..r };
    let (start, page) = with.copy_page(0).unwrap();
    assert_eq!([1, 2].map(|n| with.copy_page(n)), [Some((start + page as u64 + 8, 2 * 40)), None]);
    let first = |prefix| table::first_copy(&[(5, copy), (5, copy), (7, copy)], prefix);
    assert_eq!([4, 5, 6, 7, 8].map(first), [0, 0, 2, 2, 3]);
    assert_eq!(table::first_copy(&[], 5), 0);
}

/// Places that a caller made up
#[test]
fn places_outside() {
    let model = Plan { records: 300, rows: 10, kind: Kind::Top, ..USUAL }.model();
    let bytes = model.file();
    let r = regions(&bytes);
    let table = Table::open(Memory::of(bytes), SECRET, Reads::Wait).ok().unwrap();
    for at in [0, 1, 255, 256, r.car - 40, r.car, r.rows - 1, r.rows, r.keys, r.digests, r.pieces - 1, r.pieces, u64::MAX - 7, u64::MAX] {
        for length in [0, 1, 5000, u32::MAX] {
            let fits = |most: u64| at >= 256 && at <= r.car && r.car - at >= most;
            // No CID starts at any of these.
            READS.set(0);
            assert!(table.block(at, length, 5, Reads::Wait).is_err());
            assert_eq!(READS.get() == 1, fits(36 + length as u64));
            assert!(table.row(at, length, 5, Reads::Wait).is_err());
            let cid = model.records.values().flatten().next().unwrap().cid;
            assert_eq!(table.starts_with(at, &cid, Reads::Wait), if fits(36) { Ok(false) } else { Err(ReadError::Failed) });
        }
    }
    for first in [r.piece_count(), 1 << 40, u64::MAX] {
        assert_eq!(table.pieces(first, usize::MAX, Reads::Wait), Ok(Vec::new()));
    }
    let copy = Copy { at: 256, length: 1, rev: 1, sum: 5, page: 0 };
    for page in [0, 124, 255, 256 * r.pages, 256 * r.pages - 1, NO_KEY - 1] {
        assert_eq!(table.key_of(&Copy { page, ..copy }, Reads::Wait), Err(ReadError::Failed));
    }
    assert_eq!(table.key_of(&Copy { page: NO_KEY, ..copy }, Reads::Wait), Ok(None));
    for from in [r.copies as usize, usize::MAX] {
        assert_eq!(table.digests(0, from, 5, Reads::Wait), Ok((Vec::new(), None)));
    }
    // To go on from an entry with a lower prefix
    assert_eq!(table.digests(u64::MAX, 1, 5, Reads::Wait), Ok((Vec::new(), None)));
    assert_eq!([r.car - 1, r.car].map(|at| table.reach(at)), [r.car, r.rows]);
}

/// Each of these pages has the right sum, but no writer makes them. Notices a reader that takes a deleted row, a block that goes over the CAR's end, or fences that aren't in order; an
/// entry by digest that gives the key of another block; and a file with holes that says that it has no such key, though it can't know that.
#[test]
fn what_no_writer_makes() {
    let r = Regions { car: 1000, rows: 2000, keys: 10_000, fences: 11_000, digests: 11_048, pieces: 11_064, pages: 2, copies: 1 };
    let page = |key: &[u8], found| {
        let mut pages = Pages::new();
        assert!(pages.is_empty());
        pages.add(key, &found).unwrap();
        assert!(!pages.is_empty());
        let page = pages.get(0).unwrap().to_vec();
        (table::list(&r, &page, &[], false).map(|all| all.len()), table::find(&r, &page, key).is_ok())
    };
    let block = |at, length| Found::At { at, length, rev: 7, sum: 8 };
    assert_eq!(page(&[RECORD, 5], Found::Gone), (Ok(1), true));
    assert_eq!(page(&[ROW, 5], Found::Gone), (Err(Broken), false));
    assert_eq!(page(&[RECORD, 5], block(900, 64)), (Ok(1), true));
    assert_eq!(page(&[RECORD, 5], block(900, 65)), (Err(Broken), false));

    let fences = |keys: [&[u8]; 2]| {
        let bytes = keys.map(|key| [&(key.len() as u16).to_le_bytes(), &3992u16.to_le_bytes(), key].concat()).concat();
        Fences::read(&r, bytes).map(|fences| fences.len())
    };
    assert_eq!([fences([&[0], &[1]]), fences([&[1], &[1]]), fences([&[1], &[0]])], [Some(2), None, None]);

    let model = Plan { records: 300, gone: 5, kind: Kind::Top, ..USUAL }.model();
    let table = Table::open(Memory::of(model.file()), SECRET, Reads::Wait).ok().unwrap();
    let mut asked = 0;
    for block in model.records.values().flatten() {
        for copy in table.digests(prefix(&block.cid), 0, 9, Reads::Wait).unwrap().0 {
            assert!(table.key_of(&copy, Reads::Wait).is_ok());
            let others = [Copy { at: copy.at + 1, ..copy }, Copy { length: copy.length + 1, ..copy }, Copy { rev: copy.rev + 1, ..copy }, Copy { sum: copy.sum ^ 1, ..copy }];
            if copy.page != NO_KEY {
                assert_eq!(others.map(|copy| table.key_of(&copy, Reads::Wait)), [const { Err(ReadError::Failed) }; 4]);
                asked += 1;
            }
        }
    }
    assert!(asked > 200);

    for kind in [Kind::Base, Kind::Top, Kind::AsIs, Kind::Holed] {
        let table = Table::open(Memory::of(Plan { kind, ..USUAL }.model().file()), SECRET, Reads::Wait).ok().unwrap();
        for key in [&[ROW, 1][..], &[RECORD, 0xff], &[RECORD]] {
            assert_eq!(table.find(key, Reads::Wait), if kind == Kind::Holed { Err(ReadError::Failed) } else { Ok(None) });
        }
    }
}

/// A page has 4096 bytes at most, and one of just as many is made and read. What is told of a page's bytes is without their sum.
#[test]
fn the_longest_page() {
    let r = Regions { car: 1000, rows: 2000, keys: 10_000, fences: 11_000, digests: 11_048, pieces: 11_064, pages: 2, copies: 1 };
    for (last, count, length) in [(994, 1, 4095), (995, 1, 4096), (996, 2, 3070)] {
        let mut pages = Pages::new();
        for (i, length) in [992, 992, 992, last].into_iter().enumerate() {
            pages.add(&[&[RECORD, i as u8][..], &vec![7; length - 2]].concat(), &Found::Gone).unwrap();
        }
        let page = pages.get(0).unwrap();
        assert_eq!((pages.len(), page.len()), (count, length));
        assert_eq!(table::list(&r, page, &[], false).unwrap().len(), 5 - count);
        let secret = Secret::new(SECRET);
        let stamp = Plan { ..USUAL }.model().stamp;
        let seal = Seal::new(&secret, &stamp);
        let whole = [page, &seal.sum(40, page).to_le_bytes()].concat();
        assert_eq!((seal.open(40, &whole), seal.open(41, &whole)), (Some(page), None));
    }
}

/// Going past a page leaves out its keys and no others.
#[test]
fn past_a_page() {
    let model = Plan { records: 400, rows: 100, size: 20, ..USUAL }.model();
    let table = Table::open(Memory::of(model.file()), SECRET, Reads::Wait).ok().unwrap();
    let rest = |mut cursor| {
        let mut keys = Vec::new();
        while let Some((key, _)) = table.next(&mut cursor, Reads::Wait).unwrap() {
            keys.push(key);
        }
        keys
    };
    let all: Vec<_> = rest(table.cursor(&[], false));
    for reverse in [false, true] {
        let all: Vec<_> = if reverse { all.iter().rev().cloned().collect() } else { all.clone() };
        let from: &[u8] = if reverse { &[0xff] } else { &[] };
        let (mut left, mut pages) = (all.len(), 0);
        loop {
            let mut cursor = table.cursor(from, reverse);
            (0..=pages).for_each(|_| table.skip(&mut cursor));
            pages += 1;
            let keys = rest(cursor);
            assert_eq!(keys, all[all.len() - keys.len()..]);
            // A page has 124 entries at most.
            assert!(keys.is_empty() && left <= 124 || (1..=124).contains(&(left - keys.len())), "{left} {}", keys.len());
            left = keys.len();
            if left == 0 {
                break;
            }
        }
        assert!(pages >= 4, "{pages}");
    }
}

/// How many pages it takes to find a digest.
#[test]
fn reads_for_a_digest() {
    // Digests as they are: three guesses, then hardly ever another read. Crowded ones: three guesses, then 981 pages halved,
    // and one more page if the entries go on there.
    for (bits, most, at_most) in [(64, 2.0, 5), (16, 12.0, 3 + 10 + 1)] {
        // 16 bits of 64: all in the lowest 2^-48 of the numbers, so no guess helps.
        let model = Plan { nodes: 10_000, records: 90_000, bits, size: 8, same: 0, ..USUAL }.model();
        let table = Table::open(Memory::of(model.file()), SECRET, Reads::Wait).ok().unwrap();
        let mut counts = Vec::new();
        for prefix in model.digests().keys().step_by(7) {
            let before = READS.get();
            table.digests(*prefix, 0, 64, Reads::Wait).unwrap();
            counts.push(READS.get() - before);
        }
        let (mean, max) = (counts.iter().sum::<usize>() as f64 / counts.len() as f64, *counts.iter().max().unwrap());
        println!("{bits} bits, {} digests: {mean:.2} reads on average, {max} at most", counts.len());
        assert!(mean < most && max <= at_most);
    }
}

/// What a caller does wrong, and a disk that fails, end in an error, and never in a file.
#[test]
fn writing_that_fails() {
    let model = Plan { records: 0, ..USUAL }.model();
    let cid = model.blocks[0].cid;
    let long = vec![1; 1026];
    type Act<'a> = &'a dyn Fn(&mut Writer<Memory>) -> io::Result<()>;
    let wrong: [Act; 9] = [
        &|w| w.record(b"\x01b", &cid, 1, b"x").and(w.record(b"\x01a", &cid, 1, b"x")),
        &|w| w.record(b"\x01b", &cid, 1, b"x").and(w.record(b"\x01b", &cid, 1, b"x")),
        &|w| w.record(b"\x00b", &cid, 1, b"x"),
        &|w| w.record(b"", &cid, 1, b"x"),
        &|w| w.record(&long, &cid, 1, b"x"),
        &|w| w.row(b"\x01b", b"x"),
        &|w| w.row(b"\x00b", b"x").and(w.row(b"\x00", b"x")),
        &|w| w.row(b"\x00b", b"x").and(w.block(&cid, 1, b"x")),
        &|w| w.row(b"\x00b", b"x").and(w.record(b"\x01b", &cid, 1, b"x")),
    ];
    for (i, act) in wrong.iter().enumerate() {
        let file = Memory::default();
        let mut writer = Writer::new(&file, SECRET, model.stamp).unwrap();
        assert_eq!(act(&mut writer).unwrap_err().kind(), io::ErrorKind::InvalidInput, "{i}");
        // Also what would have been right
        assert!(writer.block(&cid, 1, b"x").is_err() && writer.row(b"\x00z", b"").is_err());
        assert!(writer.finish().is_err());
        assert!(file.bytes().is_empty());
    }
    let file = Memory::default();
    let mut writer = Writer::new(&file, SECRET, model.stamp).unwrap();
    writer.gone(b"\x01b");
    writer.gone(b"\x01a");
    assert!(writer.finish().is_err());

    let model = Plan { records: 3_000, rows: 100, ..USUAL }.model();
    let file = Memory { writes: Some(AtomicUsize::new(usize::MAX)), ..Memory::default() };
    model.write(&file).unwrap();
    let writes = usize::MAX - file.writes.unwrap().into_inner();
    for count in 0..writes {
        let file = Memory { writes: Some(AtomicUsize::new(count)), ..Memory::default() };
        assert!(model.write(&file).is_err());
        assert!(Table::open(file, SECRET, Reads::Wait).is_err());
    }
    println!("{writes} writes, each failed once");
}

/// What can't be read any more keeps its key, and nothing else in the file changes.
#[test]
fn lost_values() {
    let model = Plan { records: 400, rows: 40, ..USUAL }.model();
    let file = Memory::default();
    let mut writer = Writer::new(&file, SECRET, Stamp { kind: Kind::AsIs, ..model.stamp }).unwrap();
    for block in &model.blocks {
        writer.block(&block.cid, block.rev, &block.bytes).unwrap();
    }
    let is_lost = |key: &[u8]| key.iter().map(|&byte| byte as usize).sum::<usize>() % 3 == 0;
    let mut lost = 0;
    for (key, record) in &model.records {
        match record {
            _ if is_lost(key) => writer.lost(key, 77).unwrap(),
            Some(block) => writer.record(key, &block.cid, block.rev, &block.bytes).unwrap(),
            None => writer.gone(key),
        }
        lost += is_lost(key) as usize;
    }
    for (key, value) in &model.rows {
        if is_lost(key) { writer.lost(key, 77).unwrap() } else { writer.row(key, value).unwrap() }
        lost += is_lost(key) as usize;
    }
    writer.finish().unwrap();
    let table = Table::open(file, SECRET, Reads::Wait).unwrap();
    for (key, said_before) in model.all() {
        let found = table.find(&key, Reads::Wait).unwrap().unwrap();
        if is_lost(&key) {
            let Found::At { at, length: 0, rev, sum } = found else { panic!() };
            assert_eq!(rev, if key[0] == ROW { 0 } else { 77 });
            let failed = Some(ReadError::Failed);
            assert_eq!(table.block(at, 0, sum, Reads::Wait).err(), failed);
            assert_eq!(table.row(at, 0, sum, Reads::Wait).err(), failed);
        } else {
            assert_eq!(said(&table, &key, found, false).unwrap(), said_before);
        }
    }
    let mut cursor = table.cursor(&[], false);
    let mut keys = vec![];
    while let Some((key, _)) = table.next(&mut cursor, Reads::Wait).unwrap() {
        keys.push(key);
    }
    assert!(keys.iter().eq(model.all().keys()));
    assert!(lost > 50, "{lost}");

    let file = Memory::default();
    let mut writer = Writer::new(&file, SECRET, model.stamp).unwrap();
    writer.lost(b"\x01b", 1).unwrap();
    writer.lost(b"\x00b", 1).unwrap();
    assert!(writer.lost(b"\x01c", 1).is_err() && writer.finish().is_err());
    for key in [&b"\x01b"[..], b"\x00b", b"\x02", b""] {
        let mut writer = Writer::new(&file, SECRET, model.stamp).unwrap();
        writer.lost(b"\x01b", 1).unwrap();
        writer.lost(b"\x00b", 1).unwrap();
        assert!(writer.lost(key, 1).is_err(), "a second time, or no key");
    }
}

// ---- Measuring: test -p tests --profile bench -- --ignored --nocapture measure

/// The CPU time of this thread so far, in ns.
fn cpu() -> u64 {
    let text = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap();
    text.split(' ').next().unwrap().parse().unwrap()
}

/// The least of several runs, for each of `count` things, in ns.
fn least(count: usize, mut run: impl FnMut()) -> f64 {
    let times = (0..5).map(|_| {
        let start = cpu();
        run();
        cpu() - start
    });
    times.min().unwrap() as f64 / count as f64
}

/// A line of /proc/self/status in KB.
fn status(name: &str) -> u64 {
    let text = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = text.lines().find(|line| line.starts_with(name)).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[test]
#[ignore = "measures"]
fn measure() {
    use store::disk::{Disk, OpenError};
    let folder = std::env::temp_dir().join(format!("files-{}", std::process::id()));
    let disk = store::linux::Linux::new(folder.clone());
    std::fs::create_dir_all(&folder).unwrap();
    for (nodes, records) in [(1, 9), (1_300, 20_000), (6_600, 100_000), (20_000, 300_000)] {
        let model = Plan { nodes, records, size: 350, same: 0, ..USUAL }.model();
        let length = model.file().len();
        let times = 100_000 / records + 1;
        let mb = length as f64 / 1e6;
        println!("{records} records and {nodes} nodes, {length} bytes");

        let write = least(times, || {
            for _ in 0..times {
                std::hint::black_box(model.write(&Nowhere).unwrap());
            }
        });
        let show = |what: &str, write: f64| {
            let (record, mb) = (write / records as f64, write / mb / 1e3);
            println!("  write, {what}: {record:8.0} ns a record, {mb:6.0} us a MB, {:.1} us a file", write / 1e3);
        };
        show("no file", write);
        let write = least(times, || {
            for _ in 0..times {
                let _ = disk.remove("one");
                model.write(&disk.create("one").unwrap()).unwrap();
            }
        });
        show("ext4", write);

        std::fs::write("/proc/self/clear_refs", "5").unwrap();
        let before = status("VmRSS");
        let _ = disk.remove("one");
        model.write(&disk.create("one").unwrap()).unwrap();
        println!("  memory while writing: {} KB at most", status("VmHWM").saturating_sub(before));

        let open = || match disk.open("one", Reads::Cached) {
            Ok(file) => Table::open(file, SECRET, Reads::Cached).ok().unwrap(),
            Err(OpenError::Cold | OpenError::Missing | OpenError::Failed(_)) => panic!("not cached"),
        };
        println!("  open:             {:8.0} ns", least(1000, || (0..1000).for_each(|_| drop(std::hint::black_box(open())))));
        let table = open();
        let mut random = crate::random(8);
        let keys: Vec<(&Vec<u8>, &Block)> = model.records.iter().map(|(key, block)| (key, block.as_ref().unwrap())).collect();
        let some: Vec<_> = (0..100_000).map(|_| keys[random() as usize % keys.len()]).collect();
        let time = least(some.len(), || {
            for (key, _) in &some {
                assert!(table.find(key, Reads::Cached).unwrap().is_some());
            }
        });
        println!("  find a key:       {time:8.0} ns");
        let time = least(some.len(), || {
            for (key, block) in &some {
                let Some(Found::At { at, length, sum, .. }) = table.find(key, Reads::Cached).unwrap() else { panic!() };
                assert!(table.block(at, length, sum, Reads::Cached).unwrap().0 == block.cid);
            }
        });
        println!("  and its record:   {time:8.0} ns");
        let time = least(some.len(), || {
            for (_, block) in &some {
                assert!(table.digests(prefix(&block.cid), 0, 64, Reads::Cached).unwrap().0.len() >= 1);
            }
        });
        println!("  find a digest:    {time:8.0} ns");
        let time = least(some.len(), || {
            for (_, block) in &some {
                let copy = table.digests(prefix(&block.cid), 0, 64, Reads::Cached).unwrap().0[0];
                assert!(table.key_of(&copy, Reads::Cached).unwrap().is_some());
            }
        });
        println!("  and its key:      {time:8.0} ns");
        for reverse in [false, true] {
            let time = least(records * times, || {
                for _ in 0..times {
                    let mut cursor = table.cursor(if reverse { &[2] } else { &[] }, reverse);
                    let mut count = 0;
                    while let Some(entry) = table.next(&mut cursor, Reads::Cached).unwrap() {
                        std::hint::black_box(entry);
                        count += 1;
                    }
                    assert_eq!(count, records);
                }
            });
            println!("  one step{}  {time:8.0} ns", if reverse { " back: " } else { ":      " });
        }
    }
    std::fs::remove_dir_all(folder).unwrap();
}

/// Takes what is written, and forgets it.
struct Nowhere;

impl DiskFile for Nowhere {
    fn length(&self) -> io::Result<u64> {
        Ok(0)
    }

    fn read(&self, _: u64, _: &mut [u8], _: Reads) -> Result<(), ReadError> {
        Err(ReadError::Failed)
    }

    fn write(&self, _: u64, bytes: &[u8]) -> io::Result<()> {
        std::hint::black_box(bytes);
        Ok(())
    }

    fn begin_sync(&self) {}

    fn sync(&self) -> io::Result<()> {
        Ok(())
    }
}
