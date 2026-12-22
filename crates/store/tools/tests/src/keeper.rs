//! The housekeeper's parts: what it writes, when, and in which order.

use crate::node::Shelf;
use cbor::{Cid, Codec};
use mst::Tree;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::io::{self, ErrorKind};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use store::disk::{Disk, DiskFile, OpenError};
use store::files::{Found, Kind, NO_KEY, RECORD, ROW, Stamp, Table};
use store::pair::{self, Block, Fault, State};
use store::table::prefix_of;
use store::{Change, Commit, Head, ReadError, Reads};
use syntax::Tid;

// ---- A folder in memory. It doesn't crash (`sim` does), but every operation can fail, and it remembers them all.

/// Clones are the same folder.
#[derive(Clone, Default)]
pub struct Memory {
    names: Arc<Mutex<BTreeMap<String, Arc<Content>>>>,
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Content {
    name: Mutex<String>,
    bytes: Mutex<Vec<u8>>,
    /// It has become longer since the last sync.
    has_grown: AtomicBool,
}

#[derive(Default)]
struct Shared {
    /// Once so many changes were made, each further one fails. 0: none does.
    room: AtomicI64,
    /// Only those fail that take room.
    is_full: AtomicBool,
    /// No file is made whose path has this in it.
    refused: Mutex<Option<String>>,
    done: Mutex<Vec<String>>,
}

impl Shared {
    fn change(&self, what: &str, name: &str, takes_room: bool) -> io::Result<()> {
        let can_fail = takes_room || !self.is_full.load(Ordering::Relaxed);
        if can_fail && self.room.load(Ordering::Relaxed) > 0 && self.room.fetch_sub(1, Ordering::Relaxed) == 1 {
            self.room.store(1, Ordering::Relaxed);
            return Err(io::Error::from_raw_os_error(28));
        }
        self.done.lock().unwrap().push(format!("{what} {name}"));
        Ok(())
    }
}

pub struct MemoryFile {
    content: Arc<Content>,
    shared: Arc<Shared>,
}

impl Memory {
    /// Lets `changes` changes succeed and no more, or all of them again.
    pub fn allow(&self, changes: Option<i64>) {
        self.shared.is_full.store(false, Ordering::Relaxed);
        self.shared.room.store(changes.map_or(0, |changes| changes + 1), Ordering::Relaxed);
    }

    /// Lets `changes` more changes succeed that take room. Bytes that replace others take none, and neither do names.
    pub fn fill(&self, changes: i64) {
        self.allow(Some(changes));
        self.shared.is_full.store(true, Ordering::Relaxed);
    }

    /// Makes no more files whose path has this in it.
    pub fn refuse(&self, part: Option<&str>) {
        *self.shared.refused.lock().unwrap() = part.map(String::from);
    }

    /// What was done since the last time.
    pub fn done(&self) -> Vec<String> {
        std::mem::take(&mut *self.shared.done.lock().unwrap())
    }

    pub fn names(&self) -> Vec<String> {
        self.names.lock().unwrap().keys().cloned().collect()
    }

    pub fn bytes(&self, path: &str) -> Vec<u8> {
        self.names.lock().unwrap()[path].bytes.lock().unwrap().clone()
    }

    /// A new file of this name. Whoever has the old one open still reads that.
    pub fn put(&self, path: &str, bytes: Vec<u8>) {
        let content = Content { name: Mutex::new(path.to_string()), bytes: Mutex::new(bytes), ..Content::default() };
        self.names.lock().unwrap().insert(path.to_string(), Arc::new(content));
    }

    /// Changes a byte where it is.
    pub fn damage(&self, path: &str, at: usize) {
        self.names.lock().unwrap()[path].bytes.lock().unwrap()[at] ^= 0x55;
    }

    /// The same files, each on its own from now on.
    pub fn copy(&self) -> Memory {
        let copy = Memory::default();
        for (name, file) in self.names.lock().unwrap().iter() {
            copy.put(name, file.bytes.lock().unwrap().clone());
        }
        copy
    }

    fn file(&self, content: &Arc<Content>) -> MemoryFile {
        MemoryFile { content: content.clone(), shared: self.shared.clone() }
    }
}

impl Disk for Memory {
    type File = MemoryFile;

    fn above(&self) -> Option<Memory> {
        None
    }

    fn is_there(&self) -> io::Result<bool> {
        Ok(true)
    }

    fn create_folder(&self, folder: &str) -> io::Result<()> {
        self.shared.change("folder", folder, true)
    }

    fn lock(&self) -> io::Result<()> {
        Ok(())
    }

    fn unlock(&self) {}

    fn random(&self) -> io::Result<u64> {
        Ok(SECRET)
    }

    fn list(&self, folder: &str) -> io::Result<Vec<String>> {
        let start = format!("{folder}/");
        let names = self.names.lock().unwrap();
        Ok(names.keys().filter_map(|name| name.strip_prefix(&start)).filter(|name| !name.contains('/')).map(String::from).collect())
    }

    fn create(&self, path: &str) -> io::Result<MemoryFile> {
        let mut names = self.names.lock().unwrap();
        if names.contains_key(path) {
            return Err(ErrorKind::AlreadyExists.into());
        }
        if self.shared.refused.lock().unwrap().as_ref().is_some_and(|part| path.contains(part)) {
            return Err(io::Error::from_raw_os_error(28));
        }
        self.shared.change("create", path, true)?;
        let content = Arc::new(Content { name: Mutex::new(path.to_string()), ..Content::default() });
        names.insert(path.to_string(), content.clone());
        Ok(self.file(&content))
    }

    fn open(&self, path: &str, _: Reads) -> Result<MemoryFile, OpenError> {
        self.names.lock().unwrap().get(path).map(|content| self.file(content)).ok_or(OpenError::Missing)
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        let mut names = self.names.lock().unwrap();
        if !names.contains_key(from) {
            return Err(ErrorKind::NotFound.into());
        }
        self.shared.change(&format!("rename {from}"), to, false)?;
        let file = names.remove(from).unwrap();
        *file.name.lock().unwrap() = to.to_string();
        names.insert(to.to_string(), file);
        Ok(())
    }

    fn remove(&self, path: &str) -> io::Result<()> {
        // It costs no room.
        self.names.lock().unwrap().remove(path).ok_or(ErrorKind::NotFound)?;
        self.shared.done.lock().unwrap().push(format!("remove {path}"));
        Ok(())
    }

    fn sync_folder(&self, folder: &str) -> io::Result<()> {
        self.shared.change("sync", folder, false)
    }
}

impl DiskFile for MemoryFile {
    fn length(&self) -> io::Result<u64> {
        Ok(self.content.bytes.lock().unwrap().len() as u64)
    }

    fn read(&self, at: u64, buffer: &mut [u8], _: Reads) -> Result<(), ReadError> {
        let bytes = self.content.bytes.lock().unwrap();
        let part = bytes.get(at as usize..at as usize + buffer.len()).ok_or(ReadError::Failed)?;
        buffer.copy_from_slice(part);
        Ok(())
    }

    fn write(&self, at: u64, new: &[u8]) -> io::Result<()> {
        let mut bytes = self.content.bytes.lock().unwrap();
        let end = at as usize + new.len();
        self.shared.change("write", &self.content.name.lock().unwrap(), bytes.len() < end)?;
        self.content.has_grown.fetch_or(bytes.len() < end, Ordering::Relaxed);
        if bytes.len() < end {
            bytes.resize(end, 0);
        }
        bytes[at as usize..end].copy_from_slice(new);
        Ok(())
    }

    fn begin_sync(&self) {}

    fn sync(&self) -> io::Result<()> {
        self.shared.change("sync", &self.content.name.lock().unwrap(), self.content.has_grown.load(Ordering::Relaxed))?;
        self.content.has_grown.store(false, Ordering::Relaxed);
        Ok(())
    }
}

// ---- An account, as a view would have it, and what it should have

pub const SECRET: u64 = 0x1234_5678_9abc_def0;

#[derive(Clone, PartialEq)]
pub struct Value {
    pub cid: Cid,
    pub rev: u64,
    pub bytes: Vec<u8>,
}

/// What an account has, from the changes that were made to it. Keys have `ROW` or `RECORD` in front.
#[derive(Clone, Default)]
pub struct Truth {
    pub records: BTreeMap<Vec<u8>, Value>,
    pub rows: BTreeMap<Vec<u8>, Vec<u8>>,
    /// Every node that any commit made. The tree is read from here.
    pub nodes: Shelf,
    pub head: Option<Head>,
    pub commit: Vec<u8>,
}

impl Truth {
    /// Makes a commit with some changes, and gives it as the store gets it. `keys` is how many keys there can be.
    pub fn commit(&mut self, account: u32, rev: u64, random: &mut impl FnMut() -> u64, changes: usize, keys: u64) -> Commit {
        let mut made = BTreeMap::new();
        for _ in 0..changes {
            let mut key = format!("{}/{:05}", ["app.post", "app.like"][random() as usize % 2], random() % keys).into_bytes();
            if random() % 50 == 0 {
                key.resize(1024, b'k');
            }
            let inside = [&[RECORD], &key[..]].concat();
            let bytes = match random() % 32 {
                // Also if there is none.
                0..8 => None,
                // One that it has already, or that another key has.
                8..11 => Some(self.records.get(&inside).map_or(vec![1], |value| value.bytes.clone())),
                11..14 => Some(self.records.values().next().map_or(vec![2], |value| value.bytes.clone())),
                14..17 => Some(vec![random() as u8; random() as usize % 3000]),
                _ => Some(random().to_le_bytes().repeat(random() as usize % 20)),
            };
            made.insert(key, bytes);
        }
        self.commit_these(account, rev, made)
    }

    /// The same with these changes.
    pub fn commit_these(&mut self, account: u32, rev: u64, made: BTreeMap<Vec<u8>, Option<Vec<u8>>>) -> Commit {
        let mut tree = match &self.head {
            Some(head) => Tree::open(head.data),
            None => Tree::empty(),
        };
        let mut changes = vec![];
        for (key, bytes) in made {
            let inside = [&[RECORD], &key[..]].concat();
            let record = bytes.map(|bytes| (Cid::of(Codec::DagCbor, &bytes), bytes));
            match &record {
                None => {
                    tree.remove(&self.nodes, &key).ok().unwrap();
                    self.records.remove(&inside);
                }
                Some((cid, bytes)) => {
                    tree.put(&self.nodes, &key, *cid).ok().unwrap();
                    self.records.insert(inside, Value { cid: *cid, rev, bytes: bytes.clone() });
                }
            }
            changes.push(Change { key, record });
        }
        let mut new_nodes = vec![];
        let data = tree.finish(&mut new_nodes);
        for (cid, block) in &new_nodes {
            self.nodes.0.insert(cid.to_bytes(), block.clone());
        }
        let commit_block = format!("commit {rev} of {account}").into_bytes();
        let cid = Cid::of(Codec::DagCbor, &commit_block);
        let prev = self.head.map(|head| head.commit);
        let rev = Tid::from_u64(rev);
        self.commit = commit_block.clone();
        self.head = Some(Head { commit: cid, rev, data });
        Commit { account, cid, prev, rev, data, commit_block, changes, new_nodes }
    }

    /// Changes a few rows, and gives what the store gets.
    pub fn change_rows(&mut self, random: &mut impl FnMut() -> u64, changes: usize) -> BTreeMap<Vec<u8>, Option<Vec<u8>>> {
        let mut made = BTreeMap::new();
        for _ in 0..changes {
            let key = random().to_le_bytes()[..1].repeat(random() as usize % 2);
            let inside = [&[ROW], &key[..]].concat();
            if random() % 3 == 0 {
                self.rows.remove(&inside);
                made.insert(key, None);
            } else {
                let value = random().to_le_bytes().repeat(random() as usize % 9);
                self.rows.insert(inside, value.clone());
                made.insert(key, Some(value));
            }
        }
        made
    }
}

/// What came after the files.
#[derive(Clone, Default)]
struct Tail {
    /// The value, or `None`: deleted.
    keys: BTreeMap<Vec<u8>, Option<Value>>,
    blocks: HashMap<[u8; 36], (u64, Vec<u8>)>,
    /// Keys whose values can't be read.
    broken: BTreeSet<Vec<u8>>,
}

struct Account {
    truth: Truth,
    tail: Tail,
    top: Option<Table<MemoryFile>>,
    base: Option<Table<MemoryFile>>,
    /// Larger with each commit.
    rev: u64,
}

enum Place {
    Tail(Vec<u8>),
    Top(u64, u32, u64),
    Base(u64, u32, u64),
}

/// What a way through the keys meets.
enum Met {
    Broken,
    Key(Vec<u8>, Option<(Place, u64)>),
}

impl Account {
    fn new() -> Account {
        Account { truth: Truth::default(), tail: Tail::default(), top: None, base: None, rev: 1000 }
    }

    fn commit(&mut self, random: &mut impl FnMut() -> u64, changes: usize, keys: u64) {
        self.rev += 1 + random() % 5;
        let rev = self.rev;
        let commit = self.truth.commit(7, rev, random, changes, keys);
        for change in commit.changes {
            let value = change.record.map(|(cid, bytes)| Value { cid, rev, bytes });
            self.tail.keys.insert([vec![RECORD], change.key].concat(), value);
        }
        for (cid, block) in commit.new_nodes {
            self.tail.blocks.insert(cid.to_bytes(), (rev, block));
        }
        self.tail.blocks.insert(commit.cid.to_bytes(), (rev, commit.commit_block));
    }

    fn change_rows(&mut self, random: &mut impl FnMut() -> u64, changes: usize) {
        for (key, value) in self.truth.change_rows(random, changes) {
            let value = value.map(|bytes| Value { cid: Cid::of(Codec::Raw, b""), rev: 0, bytes });
            self.tail.keys.insert([vec![ROW], key].concat(), value);
        }
    }

    /// What one table says, with a mark where a page can't be read.
    fn list(table: &Table<MemoryFile>, from: &[u8], place: fn(u64, u32, u64) -> Place, all: &mut BTreeMap<Vec<u8>, Met>) {
        let (mut cursor, mut last) = (table.cursor(from, false), from.to_vec());
        loop {
            match table.next(&mut cursor, Reads::Wait) {
                Ok(None) => return,
                Ok(Some((key, found))) => {
                    last = [&key[..], &[0]].concat();
                    let value = match found {
                        Found::Gone => None,
                        Found::At { at, length, rev, sum } => Some((place(at, length, sum), rev)),
                    };
                    all.insert(key.clone(), Met::Key(key, value));
                }
                Err(_) => {
                    table.skip(&mut cursor);
                    last.push(0);
                    all.insert(last.clone(), Met::Broken);
                }
            }
        }
    }

    fn block_in(table: &Option<Table<MemoryFile>>, cid: &Cid) -> Result<Option<(u64, Vec<u8>)>, ReadError> {
        let Some(table) = table else { return Ok(None) };
        let mut newest = None;
        for copy in table.digests(prefix_of(cid), 0, usize::MAX, Reads::Wait)?.0 {
            let (found, bytes) = table.block(copy.at, copy.length, copy.sum, Reads::Wait)?;
            if found == *cid && newest.as_ref().is_none_or(|(rev, _)| *rev < copy.rev) {
                newest = Some((copy.rev, bytes));
            }
        }
        Ok(newest)
    }

    fn place(&self, key: &[u8]) -> Result<Option<(Place, u64)>, ReadError> {
        if let Some(value) = self.tail.keys.get(key) {
            return Ok(value.as_ref().map(|value| (Place::Tail(key.to_vec()), value.rev)));
        }
        for (table, place) in [(&self.top, Place::Top as fn(u64, u32, u64) -> Place), (&self.base, Place::Base)] {
            let Some(table) = table else { continue };
            match table.find(key, Reads::Wait)? {
                Some(Found::Gone) => return Ok(None),
                Some(Found::At { at, length, rev, sum }) => return Ok(Some((place(at, length, sum), rev))),
                None => {}
            }
        }
        Ok(None)
    }

    /// Everything that it says is what it should say.
    fn check(&self) {
        let mut met = vec![];
        let mut cursor = self.cursor(vec![], true);
        while let Some((key, value)) = self.step(&mut cursor).unwrap() {
            if value.is_some() {
                met.push(key.clone());
            }
            assert_eq!(value.is_some(), self.truth.records.contains_key(&key) || self.truth.rows.contains_key(&key));
        }
        assert!(met.iter().eq(self.truth.rows.keys().chain(self.truth.records.keys())));
        for (key, value) in &self.truth.records {
            let (place, rev) = self.place(key).unwrap().unwrap();
            assert!((value.cid, value.bytes.clone()) == self.fetch(&place).unwrap() && value.rev == rev);
        }
        for (key, value) in &self.truth.rows {
            assert!(*value == self.fetch_row(&self.place(key).unwrap().unwrap().0).unwrap());
        }
        let Some(head) = &self.truth.head else { return };
        assert!(self.find_block(&head.commit).unwrap().unwrap().bytes == self.truth.commit);
        let mut walk = mst::Walk::strict(head.data);
        let mut keys = self.truth.records.iter();
        while let Some(step) = walk.next(self).ok().unwrap() {
            if let mst::Step::Record { key, value } = step {
                let (wanted, record) = keys.next().unwrap();
                assert!(wanted[1..] == key && record.cid == value);
            }
        }
        assert!(keys.next().is_none());
    }

    /// Everything that it says is right, or an error, or bytes that anybody can see are damaged. Gives how many answers weren't right.
    fn check_damaged(&self) -> usize {
        let mut wrong = 0;
        for (key, value) in &self.truth.records {
            let found = self.place(key).and_then(|place| self.fetch(&place.expect("a record is gone in silence").0));
            match found {
                // A read doesn't hash what it gives.
                Ok((cid, bytes)) if Cid::of(cid.codec, &bytes) == cid => assert!(cid == value.cid && bytes == value.bytes),
                _ => wrong += 1,
            }
        }
        for (key, value) in &self.truth.rows {
            match self.place(key).and_then(|place| self.fetch_row(&place.expect("a row is gone in silence").0)) {
                Ok(bytes) => assert!(bytes == *value),
                Err(_) => wrong += 1,
            }
        }
        // Nothing that was deleted comes back.
        for i in 0..400 {
            for collection in ["app.post", "app.like"] {
                let key = [&[RECORD], format!("{collection}/{i:05}").as_bytes()].concat();
                assert!(self.truth.records.contains_key(&key) || !matches!(self.place(&key), Ok(Some(_))));
            }
        }
        for key in 0..=255 {
            assert!(self.truth.rows.contains_key(&[ROW, key][..]) || !matches!(self.place(&[ROW, key]), Ok(Some(_))));
        }
        wrong
    }

    /// Damages one thing that this account has, and says what.
    fn damage(&mut self, random: &mut impl FnMut() -> u64, disk: &Memory) -> &'static str {
        let what = random() % 6;
        let any = random() as usize;
        let count = (self.tail.keys.len(), self.tail.blocks.len());
        match what {
            0 if count.0 > 0 => {
                self.tail.broken.insert(self.tail.keys.keys().nth(any % count.0).unwrap().clone());
                return "a value in the log";
            }
            1 if count.0 > 0 => {
                if let Some(value) = self.tail.keys.values_mut().nth(any % count.0).unwrap() && value.rev != 0 {
                    value.bytes.push(7);
                }
                return "a record's bytes in the log";
            }
            2 if count.1 > 0 => {
                // The order of a HashMap differs from run to run.
                let mut cids: Vec<[u8; 36]> = self.tail.blocks.keys().copied().collect();
                cids.sort_unstable();
                self.tail.blocks.remove(&cids[any % count.1]);
                return "a node in the log";
            }
            _ => {}
        }
        // Mostly in the top, if there are both.
        let names = disk.names();
        let index = if any % 4 == 0 { 0 } else { names.len() - 1 };
        let name = &names[index];
        let length = disk.bytes(name).len();
        disk.damage(name, random() as usize % length);
        if name.ends_with("base") { "a byte of the base" } else { "a byte of the top" }
    }

    /// Whether the base has a record that the repo doesn't.
    fn is_stale(&self) -> bool {
        self.base.as_ref().is_some_and(|base| {
            let mut cursor = base.cursor(&[], false);
            while let Some((key, _)) = base.next(&mut cursor, Reads::Wait).unwrap() {
                if self.truth.records.get(&key).map(|value| value.cid) != self.in_base(&key).unwrap() {
                    return true;
                }
            }
            false
        })
    }

    /// The top has only what the base lacks.
    fn has_nothing_twice(&self) {
        let (top, base) = (self.top.as_ref().unwrap(), self.base.as_ref().unwrap());
        let mut cursor = top.cursor(&[RECORD], false);
        while let Some((key, found)) = top.next(&mut cursor, Reads::Wait).unwrap() {
            match (found, base.find(&key, Reads::Wait).unwrap()) {
                (Found::Gone, there) => assert!(there.is_some()),
                (Found::At { rev, .. }, Some(Found::At { rev: before, .. })) => assert!(rev > before),
                _ => {}
            }
        }
        let head = self.truth.head.as_ref();
        for (cid, block) in &self.truth.nodes.0 {
            let cid = Cid::from_bytes(cid).unwrap();
            let entries = top.digests(prefix_of(&cid), 0, usize::MAX, Reads::Wait).unwrap().0;
            if entries.iter().any(|entry| entry.page == NO_KEY) {
                // The same node may come back with a newer rev.
                let rev = Account::block_in(&self.top, &cid).unwrap().unwrap().0;
                let before = Account::block_in(&self.base, &cid).unwrap();
                assert!(before.is_none_or(|before| before.0 < rev && before.1 == *block) && head.is_some());
            }
        }
    }

    /// From now on the account has these files and nothing else.
    fn use_files(&mut self, top: MemoryFile, base: Option<MemoryFile>) {
        self.top = Some(Table::open(top, SECRET, Reads::Wait).unwrap());
        if let Some(base) = base {
            self.base = Some(Table::open(base, SECRET, Reads::Wait).unwrap());
        }
        if self.top.as_ref().unwrap().stamp().base == 0 {
            self.base = None;
        }
        self.tail = Tail::default();
    }

    fn stamp(&self, kind: Kind, base: u64) -> Stamp {
        Stamp { kind, account: 7, position: self.rev, base, head: self.truth.head }
    }

    fn base_position(&self) -> u64 {
        self.base.as_ref().map_or(0, |base| base.stamp().position)
    }
}

impl mst::Blocks for Account {
    fn get(&self, cid: &Cid) -> Result<Vec<u8>, mst::BlockError> {
        match self.find_block(cid) {
            Ok(Some(block)) => Ok(block.bytes),
            _ => Err(mst::BlockError::Missing),
        }
    }
}

impl State for Account {
    type Place = Place;
    type Cursor = VecDeque<Met>;

    fn head(&self) -> Option<Head> {
        self.truth.head
    }

    fn cursor(&self, from: Vec<u8>, with_base: bool) -> VecDeque<Met> {
        let mut all = BTreeMap::new();
        if let Some(base) = &self.base && with_base {
            Account::list(base, &from, Place::Base, &mut all);
        }
        if let Some(top) = &self.top {
            Account::list(top, &from, Place::Top, &mut all);
        }
        for (key, value) in self.tail.keys.range(from..) {
            let value = value.as_ref().map(|value| (Place::Tail(key.clone()), value.rev));
            all.insert(key.clone(), Met::Key(key.clone(), value));
        }
        all.into_values().collect()
    }

    fn step(&self, cursor: &mut VecDeque<Met>) -> Result<Option<(Vec<u8>, Option<(Place, u64)>)>, ReadError> {
        match cursor.pop_front() {
            None => Ok(None),
            Some(Met::Key(key, value)) => Ok(Some((key, value))),
            Some(Met::Broken) => {
                cursor.push_front(Met::Broken);
                Err(ReadError::Failed)
            }
        }
    }

    fn skip(&self, cursor: &mut VecDeque<Met>) {
        assert!(matches!(cursor.pop_front(), Some(Met::Broken)));
    }

    fn has_holes(&self) -> bool {
        self.top.as_ref().is_some_and(|top| top.stamp().kind == Kind::Holed)
    }

    fn find_block(&self, cid: &Cid) -> Result<Option<Block>, ReadError> {
        if let Some((rev, bytes)) = self.tail.blocks.get(&cid.to_bytes()) {
            return Ok(Some(Block { bytes: bytes.clone(), rev: *rev, in_base: false }));
        }
        if let Some((rev, bytes)) = Account::block_in(&self.top, cid)? {
            return Ok(Some(Block { bytes, rev, in_base: false }));
        }
        Ok(Account::block_in(&self.base, cid)?.map(|(rev, bytes)| Block { bytes, rev, in_base: true }))
    }

    fn fetch(&self, place: &Place) -> Result<(Cid, Vec<u8>), ReadError> {
        match place {
            Place::Tail(key) => {
                if self.tail.broken.contains(key) {
                    return Err(ReadError::Failed);
                }
                let value = self.tail.keys[key].as_ref().unwrap();
                Ok((value.cid, value.bytes.clone()))
            }
            Place::Top(at, length, sum) => self.top.as_ref().unwrap().block(*at, *length, *sum, Reads::Wait),
            Place::Base(at, length, sum) => self.base.as_ref().unwrap().block(*at, *length, *sum, Reads::Wait),
        }
    }

    fn fetch_row(&self, place: &Place) -> Result<Vec<u8>, ReadError> {
        match place {
            Place::Tail(key) if self.tail.broken.contains(key) => Err(ReadError::Failed),
            Place::Tail(key) => Ok(self.tail.keys[key].as_ref().unwrap().bytes.clone()),
            Place::Top(at, length, sum) => self.top.as_ref().unwrap().row(*at, *length, *sum, Reads::Wait),
            Place::Base(..) => unreachable!("rows are never in a base"),
        }
    }

    fn in_base(&self, key: &[u8]) -> Result<Option<Cid>, ReadError> {
        let Some(base) = &self.base else { return Ok(None) };
        match base.find(key, Reads::Wait)? {
            Some(Found::At { at, length, sum, .. }) => Ok(Some(base.block(at, length, sum, Reads::Wait)?.0)),
            _ => Ok(None),
        }
    }
}

/// An account goes through many generations of files, and says what it should after each.
#[test]
fn generations() {
    let (mut bases, mut tops, mut wholes, mut stale) = (0, 0, 0, 0);
    for seed in crate::seeds(0, 60) {
        let mut random = crate::random(100 + seed);
        let keys = [3, 30, 400, 3000][seed as usize % 4];
        let disk = Memory::default();
        let mut account = Account::new();
        for generation in 0..12 {
            for _ in 0..random() % 4 {
                let changes = random() as usize % (keys as usize / 4 + 2);
                account.commit(&mut random, changes, keys);
            }
            let rows = random() as usize % 6;
            account.change_rows(&mut random, rows);
            account.check();
            // A state of its own, also without a commit.
            account.rev += 1;
            let file = |name: &str| disk.create(&format!("{generation}.{name}")).unwrap();
            let (top, old) = (file("top"), account.base_position());
            match random() % 4 {
                0 => {
                    let stamp = account.stamp(Kind::Top, 0);
                    let written = pair::write_whole(&account, &top, None, SECRET, stamp, u64::MAX, true).unwrap();
                    assert!(!written.is_stale && written.lost == 0);
                    account.use_files(top, None);
                    let table = account.top.as_ref().unwrap();
                    assert_eq!(table.car_length(), written.repo);
                    wholes += 1;
                }
                1 => {
                    let base = file("base");
                    let written = pair::write_whole(&account, &base, None, SECRET, account.stamp(Kind::Base, 0), u64::MAX, false);
                    let stamp = account.stamp(Kind::Top, account.rev);
                    pair::write_rows_only(&account, &top, None, SECRET, stamp).unwrap();
                    account.use_files(top, Some(base));
                    let table = account.base.as_ref().unwrap();
                    assert_eq!(table.car_length(), written.unwrap().repo);
                    assert!(!account.is_stale());
                    bases += 1;
                }
                _ if old == 0 => continue,
                _ => {
                    let written = pair::write_top(&account, &top, None, SECRET, account.stamp(Kind::Top, old), u64::MAX).unwrap();
                    assert_eq!(written.is_stale, account.is_stale());
                    account.use_files(top, None);
                    account.has_nothing_twice();
                    tops += 1;
                    stale += written.is_stale as usize;
                }
            }
            account.check();
        }
    }
    println!("{wholes} whole tops, {bases} bases, {tops} tops that continue one, {stale} of them with something to forget");
    crate::enough!(wholes > 100 && bases > 100 && tops > 100 && stale > 50);
}

/// Something in an account is damaged. What is written of it as usual is right, or isn't written at all. What is written as it is says of each key that it
/// has the right value or that it is lost, and never that there is none.
#[test]
fn damage() {
    let (mut refused, mut fine, mut holed, mut lost) = (0, 0, 0, 0);
    let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
    for seed in crate::seeds(0, 1500) {
        let mut random = crate::random(7000 + seed);
        let keys = [3, 30, 400][seed as usize % 3];
        let disk = Memory::default();
        let mut account = Account::new();
        for _ in 0..3 {
            let changes = 1 + random() as usize % (keys as usize / 2);
            account.commit(&mut random, changes, keys);
        }
        account.change_rows(&mut random, 9);
        // The names' order is that of `damage`.
        let has_base = random() % 3 != 0;
        let base = has_base.then(|| disk.create("1.base").unwrap());
        if let Some(base) = &base {
            pair::write_whole(&account, base, None, SECRET, account.stamp(Kind::Base, 0), u64::MAX, false).unwrap();
        }
        let top = disk.create("2.top").unwrap();
        if has_base {
            pair::write_rows_only(&account, &top, None, SECRET, account.stamp(Kind::Top, account.rev)).unwrap();
        } else {
            pair::write_whole(&account, &top, None, SECRET, account.stamp(Kind::Top, 0), u64::MAX, true).unwrap();
        }
        account.use_files(top, base);
        if random() % 2 == 0 && has_base {
            // A top with records too.
            account.commit(&mut random, 5, keys);
            let top = disk.create("3.top").unwrap();
            pair::write_top(&account, &top, None, SECRET, account.stamp(Kind::Top, account.base_position()), u64::MAX).unwrap();
            account.use_files(top, None);
            disk.remove("2.top").unwrap();
        }
        for _ in 0..random() % 3 {
            account.commit(&mut random, 4, keys);
            account.change_rows(&mut random, 2);
        }
        account.check();
        *kinds.entry(account.damage(&mut random, &disk)).or_default() += 1;
        // The store opens its files again at some time.
        let open = |name: &str| Table::open(disk.open(name, Reads::Wait).ok()?, SECRET, Reads::Wait).ok();
        let top_name = disk.names().last().unwrap().clone();
        let tables = (open(&top_name), if has_base { open("1.base") } else { None });
        if tables.0.is_none() || has_base && tables.1.is_none() {
            // The header, or the list of pages. The whole store has a test of that.
            continue;
        }
        (account.top, account.base) = tables;
        account.check_damaged();
        account.rev += 1;

        let file = disk.create("4.top").unwrap();
        let old = account.base_position();
        let written = if old == 0 || random() % 3 == 0 {
            pair::write_whole(&account, &file, None, SECRET, account.stamp(Kind::Top, 0), u64::MAX, true)
        } else {
            pair::write_top(&account, &file, None, SECRET, account.stamp(Kind::Top, old), u64::MAX)
        };
        match written {
            Ok(written) => {
                fine += 1;
                // The base may still be damaged. Its nodes and records aren't read for a top.
                assert_eq!(written.lost, 0);
                account.use_files(file, None);
                let wrong = account.check_damaged();
                assert!(wrong == 0 || account.base.is_some());
                if wrong == 0 && old == 0 {
                    account.check();
                }
                continue;
            }
            Err(Fault::Unread | Fault::Damaged(_)) => refused += 1,
            Err(other) => panic!("{other:?}"),
        }
        let before = account.check_damaged();
        for generation in 5..8 {
            let kind = if pair::is_holed(&account) { Kind::Holed } else { Kind::AsIs };
            holed += (kind == Kind::Holed) as usize;
            let file = disk.create(&format!("{generation}.top")).unwrap();
            let written = pair::write_as_is(&account, &file, None, SECRET, account.stamp(kind, old)).unwrap();
            lost += written.lost;
            account.use_files(file, None);
            let after = account.check_damaged();
            // Nothing else is lost, but for the other keys of a damaged page.
            assert!(after == before || kind == Kind::Holed || old != 0, "{before} {after}");
            if kind == Kind::Holed {
                // A usual top would forget that keys are missing.
                let file = disk.create("no.top").unwrap();
                let stamp = account.stamp(Kind::Top, 0);
                assert!(matches!(pair::write_whole(&account, &file, None, SECRET, stamp, u64::MAX, true), Err(Fault::Damaged(_))));
                disk.remove("no.top").unwrap();
            }
            // Life goes on.
            account.rev += 1;
        }
    }
    println!("{kinds:?}: {refused} refused, {fine} not in the way, {holed} times keys were missing, {lost} blocks and values lost");
    crate::enough!(refused > 300 && fine > 200 && holed > 50);
}

/// A repo that passes the limit is given up, and one that just doesn't isn't.
#[test]
fn limits() {
    let mut random = crate::random(77);
    for round in 0..60 {
        let disk = Memory::default();
        let mut account = Account::new();
        account.commit(&mut random, 40, 100);
        let file = |name: &str| {
            let _ = disk.remove(name);
            disk.create(name).unwrap()
        };
        let whole = |account: &Account, limit| {
            pair::write_whole(account, &file("whole"), None, SECRET, account.stamp(Kind::Top, 0), limit, true)
        };
        let repo = whole(&account, u64::MAX).unwrap().repo;
        assert_eq!(whole(&account, repo).unwrap().repo, repo);
        assert!(matches!(whole(&account, repo - 1), Err(Fault::TooLarge)));
        assert!(matches!(whole(&account, random() % repo), Err(Fault::TooLarge)));

        let base = disk.create("base").unwrap();
        pair::write_whole(&account, &base, None, SECRET, account.stamp(Kind::Base, 0), repo, false).unwrap();
        let top = disk.create("top").unwrap();
        pair::write_rows_only(&account, &top, None, SECRET, account.stamp(Kind::Top, account.rev)).unwrap();
        account.use_files(top, Some(base));
        account.commit(&mut random, 1 + round % 7, 100);
        let on_top = |limit| {
            let stamp = account.stamp(Kind::Top, account.base_position());
            pair::write_top(&account, &file("again"), None, SECRET, stamp, limit)
        };
        let repo = on_top(u64::MAX).unwrap().repo;
        assert_eq!(on_top(repo).unwrap().repo, repo);
        assert!(matches!(on_top(repo - 1), Err(Fault::TooLarge)));
        assert!(matches!(on_top(random() % repo), Err(Fault::TooLarge)));
    }
}
