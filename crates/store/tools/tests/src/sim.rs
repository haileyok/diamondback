//! A disk in memory that crashes on request. What a crash may leave is what DESIGN.md says in "The crash model": all of that, and nothing more.
//!
//! - Bytes that were written since the last `sync` that succeeded may be old, new, something from in between, a mixture, or garbage. All others are
//!   as they were. A file that grew has any length in between.
//! - Each change of a name since the last `sync_folder` that succeeded has happened or not, each on its own. A rename is one change, so its file has
//!   the old name or the new one, never both and never neither.
//! - After a `sync` that failed, what it should have written may be lost, and a later one that succeeds says nothing about it.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use store::disk::{Disk, DiskFile, OpenError};
use store::{ReadError, Reads};

pub const SECTOR: usize = 512;

const NO_ENTRY: i32 = 2;
const IO: i32 = 5;
const EXISTS: i32 = 17;
const NO_SPACE: i32 = 28;

fn error(number: i32) -> io::Error {
    io::Error::from_raw_os_error(number)
}

/// Whether a write failed for lack of space.
pub fn is_full(error: &io::Error) -> bool {
    error.raw_os_error() == Some(NO_SPACE)
}

// ---- Dice

/// Numbers that look random and are the same in each run.
#[derive(Clone)]
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Random {
        // Neighbouring seeds have to give different numbers from the first one on.
        let mut random = Random(seed.wrapping_add(1).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        random.next();
        random.next();
        random
    }

    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// Below `end`, which isn't 0.
    pub fn below(&mut self, end: usize) -> usize {
        ((self.next() >> 32) * end as u64 >> 32) as usize
    }

    /// True once in `n` times.
    pub fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    pub fn bytes(&mut self, length: usize) -> Vec<u8> {
        (0..length).map(|_| (self.next() >> 56) as u8).collect()
    }

    pub fn pick<'a, T>(&mut self, from: &'a [T]) -> &'a T {
        &from[self.below(from.len())]
    }
}

// ---- Files

/// A sector with bytes that were written since the last sync.
#[derive(Clone)]
struct Sector {
    /// One bit for each of its bytes: was it written?
    written: [u64; SECTOR / 64],
    /// What stood here after earlier writes. The disk may have taken any of them.
    between: Vec<Arc<[u8; SECTOR]>>,
}

impl Sector {
    fn is_written(&self, at: usize) -> bool {
        self.written[at / 64] >> (at % 64) & 1 == 1
    }
}

#[derive(Clone)]
struct Content {
    /// What reads see.
    now: Arc<Vec<u8>>,
    /// What the disk has for sure.
    safe: Arc<Vec<u8>>,
    unsynced: BTreeMap<usize, Sector>,
}

/// The bytes of a sector, with zeros behind the end.
fn sector(bytes: &[u8], number: usize) -> [u8; SECTOR] {
    let mut out = [0; SECTOR];
    if let Some(rest) = bytes.get(number * SECTOR..) {
        let length = rest.len().min(SECTOR);
        out[..length].copy_from_slice(&rest[..length]);
    }
    out
}

impl Content {
    fn new() -> Content {
        Content { now: Arc::default(), safe: Arc::default(), unsynced: BTreeMap::new() }
    }

    fn is_synced(&self) -> bool {
        self.unsynced.is_empty() && self.safe.len() == self.now.len()
    }

    fn write(&mut self, at: usize, bytes: &[u8]) {
        let end = at + bytes.len();
        let mut from = at;
        while from < end {
            let number = from / SECTOR;
            let to = end.min((number + 1) * SECTOR);
            let before = &self.now;
            let entry = self
                .unsynced
                .entry(number)
                .and_modify(|it| {
                    if it.between.len() == 4 {
                        it.between.remove(1);
                    }
                    it.between.push(Arc::new(sector(before, number)));
                })
                .or_insert_with(|| Sector { written: [0; SECTOR / 64], between: Vec::new() });
            for i in from % SECTOR..from % SECTOR + (to - from) {
                entry.written[i / 64] |= 1 << (i % 64);
            }
            from = to;
        }
        let now = Arc::make_mut(&mut self.now);
        if now.len() < end {
            now.resize(end, 0);
        }
        now[at..end].copy_from_slice(bytes);
    }

    fn sync(&mut self) {
        if self.is_synced() {
            return;
        }
        let safe = Arc::make_mut(&mut self.safe);
        safe.resize(self.now.len(), 0);
        for number in std::mem::take(&mut self.unsynced).into_keys() {
            let at = number * SECTOR;
            let end = self.now.len().min(at + SECTOR);
            safe[at..end].copy_from_slice(&self.now[at..end]);
        }
    }

    /// Each sector has arrived, or never will although it looks as if, or is still to come.
    fn fail_to_sync(&mut self, random: &mut Random) {
        let mut disk = self.safe.to_vec();
        if random.one_in(2) {
            disk.resize(self.now.len(), 0);
        }
        let mood = Mood::any(random);
        let special = random.below(self.unsynced.len().max(1));
        let mut left = BTreeMap::new();
        for (i, (&number, unsynced)) in self.unsynced.iter().enumerate() {
            let at = number * SECTOR;
            let is_there = mood.arrives(i, special, random);
            if !is_there && random.one_in(4) {
                left.insert(number, unsynced.clone());
            } else if at < disk.len() {
                let bytes = if is_there { sector(&self.now, number) } else { self.torn(number, random) };
                let end = disk.len().min(at + SECTOR);
                disk[at..end].copy_from_slice(&bytes[..end - at]);
            }
        }
        self.unsynced = left;
        self.safe = Arc::new(disk);
    }

    /// A sector as the disk may have it if it was being written.
    fn torn(&self, number: usize, random: &mut Random) -> [u8; SECTOR] {
        let unsynced = &self.unsynced[&number];
        let (old, new) = (sector(&self.safe, number), sector(&self.now, number));
        let mut out = old;
        match random.below(8) {
            0 | 1 => {}
            2 => {
                if !unsynced.between.is_empty() {
                    out = **random.pick(&unsynced.between);
                }
            }
            3 => {
                let cut = random.below(SECTOR + 1);
                out[..cut].copy_from_slice(&new[..cut]);
            }
            4 => {
                let cut = random.below(SECTOR + 1);
                out[cut..].copy_from_slice(&new[cut..]);
            }
            5 => {
                // By bytes, or by words.
                let width = *random.pick(&[1, 4, 8, 64]);
                for at in (0..SECTOR).step_by(width) {
                    if random.one_in(2) {
                        out[at..at + width].copy_from_slice(&new[at..at + width]);
                    }
                }
            }
            6 => out.fill(*random.pick(&[0, 0, 0xff])),
            _ => {
                // Garbage: what stands somewhere else in the file, or noise.
                let elsewhere = random.below(self.now.len().div_ceil(SECTOR).max(1));
                out = if random.one_in(2) { sector(&self.now, elsewhere) } else { random.bytes(SECTOR).try_into().unwrap() };
            }
        }
        for (at, byte) in out.iter_mut().enumerate() {
            if !unsynced.is_written(at) {
                *byte = old[at];
            }
        }
        out
    }

    fn after_a_crash(&self, mood: Mood, random: &mut Random) -> Arc<Vec<u8>> {
        if self.is_synced() {
            // Also if a failed sync has lost something: then the two differ, and nothing says so.
            return self.safe.clone();
        }
        let (old, new) = (self.safe.len(), self.now.len());
        let length = match (mood, random.below(4)) {
            (Mood::Old, _) => old,
            (Mood::New, _) => new,
            (_, 0) => old,
            (_, 1 | 2) => new,
            _ => old + random.below(new - old + 1),
        };
        let mut disk = self.safe.to_vec();
        disk.resize(new.next_multiple_of(SECTOR), 0);
        let special = random.below(self.unsynced.len().max(1));
        for (i, &number) in self.unsynced.keys().enumerate() {
            let bytes = if mood.arrives(i, special, random) {
                sector(&self.now, number)
            } else if mood == Mood::Old || mood == Mood::First && i > special {
                sector(&self.safe, number)
            } else {
                self.torn(number, random)
            };
            disk[number * SECTOR..][..SECTOR].copy_from_slice(&bytes);
        }
        disk.truncate(length);
        Arc::new(disk)
    }
}

/// How much of what wasn't synced a crash leaves. Were each sector on its own always, no group would ever arrive whole.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Mood {
    Old,
    New,
    /// Each on its own.
    Each,
    /// All but one.
    AllBut,
    /// None but one.
    One,
    /// Those before one.
    First,
    /// Those behind one.
    Last,
}

impl Mood {
    fn any(random: &mut Random) -> Mood {
        *random.pick(&[Mood::Old, Mood::New, Mood::New, Mood::Each, Mood::Each, Mood::AllBut, Mood::AllBut, Mood::One, Mood::First, Mood::Last])
    }

    /// Whether the `i`th of the changes arrives, in order. The one at `special` is the exception, or the border.
    fn arrives(self, i: usize, special: usize, random: &mut Random) -> bool {
        match self {
            Mood::Old => false,
            Mood::New => true,
            Mood::Each => random.one_in(2),
            Mood::AllBut => i != special,
            Mood::One => i == special,
            Mood::First => i < special,
            Mood::Last => i > special,
        }
    }
}

// ---- Names

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Node {
    File(u64),
    Folder(u64),
}

/// What happened to one file's name. It had `from`, unless it is new, and has `to`, unless it was removed.
#[derive(Clone)]
struct Change {
    node: Node,
    from: Option<String>,
    to: Option<String>,
}

type Names = BTreeMap<String, Node>;

impl Change {
    fn happen(&self, names: &mut Names) {
        match (&self.from, &self.to) {
            (_, Some(to)) => {
                // Wherever it is: an earlier rename may not have happened.
                names.retain(|_, node| *node != self.node);
                names.insert(to.clone(), self.node);
            }
            (Some(from), None) if names.get(from) == Some(&self.node) => drop(names.remove(from)),
            _ => {}
        }
    }
}

#[derive(Clone, Default)]
struct Folder {
    now: Names,
    safe: Names,
    unsynced: Vec<Change>,
}

impl Folder {
    fn change(&mut self, change: Change) {
        change.happen(&mut self.now);
        self.unsynced.push(change);
    }

    /// Which of the changes happen. If one takes a name that a rename had freed, that rename has happened too: otherwise its file would have no name.
    fn choose(&self, mood: Mood, random: &mut Random) -> Vec<bool> {
        let special = random.below(self.unsynced.len().max(1));
        let mut chosen: Vec<bool> = (0..self.unsynced.len()).map(|i| mood.arrives(i, special, random)).collect();
        for i in (0..chosen.len()).rev() {
            if chosen[i] && self.unsynced[i].to.is_some() {
                for j in 0..i {
                    chosen[j] |= self.unsynced[j].to.is_some() && self.unsynced[j].from == self.unsynced[i].to;
                }
            }
        }
        chosen
    }

    fn after_a_crash(&self, mood: Mood, random: &mut Random) -> Names {
        let mut names = self.safe.clone();
        for (change, _) in self.unsynced.iter().zip(self.choose(mood, random)).filter(|it| it.1) {
            change.happen(&mut names);
        }
        names
    }

    /// Each change has happened, or is still to come. A later sync that succeeds is good for all of them, unlike one of a file: a file system that
    /// can't write its journal doesn't go on.
    fn fail_to_sync(&mut self, random: &mut Random) {
        let mood = Mood::any(random);
        let chosen = self.choose(mood, random);
        for (change, happens) in std::mem::take(&mut self.unsynced).into_iter().zip(chosen) {
            if happens {
                change.happen(&mut self.safe);
                // A file's earlier changes are over with that. Otherwise one could still come, and take the file back to the name that it had before.
                self.unsynced.retain(|earlier| earlier.node != change.node);
            } else {
                self.unsynced.push(change);
            }
        }
    }
}

// ---- The disk

/// What became of a sector in `Sim::torn`.
pub enum Piece {
    New,
    Old,
    Garbage(Box<[u8; SECTOR]>),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum What {
    Create,
    Write,
    Sync,
    Rename,
    Remove,
    MakeFolder,
    SyncFolder,
    /// Not an operation at which a crash can happen. For faults only.
    Read,
}

/// Operations that fail although the disk goes on.
#[derive(Clone)]
struct Fault {
    what: What,
    /// How the path begins.
    path: String,
    /// How many go well before.
    after: usize,
    /// How many fail then.
    times: usize,
}

const ROOT: u64 = 0;

#[derive(Clone)]
struct State {
    is_dead: bool,
    is_locked: bool,
    operations: u64,
    reads: u64,
    crash_at: Option<u64>,
    fail_at: Option<u64>,
    /// From this operation on, files may only grow by so much together.
    full_at: Option<(u64, usize)>,
    faults: Vec<Fault>,
    /// How many bytes all files may have together.
    room: Option<usize>,
    /// Of 256 reads and opens that may not wait, how many say `Cold`.
    cold: usize,
    /// How long a sync takes at most.
    slow: Duration,
    folders: BTreeMap<u64, Folder>,
    files: BTreeMap<u64, Content>,
    /// Folders that nobody may sync.
    closed: BTreeSet<String>,
    /// How often each file is open.
    handles: HashMap<u64, usize>,
    next: u64,
    random: Random,
    trace: VecDeque<String>,
    /// How many operations there were of each kind in each top folder, also before crashes.
    tally: BTreeMap<(What, String), usize>,
    /// The names of accounts' files that were whole once, and synced. Somebody may have a copy of one, so no other file may ever have its name, whatever became of it.
    spent: BTreeSet<String>,
}

/// What an operation has to do.
#[derive(Clone, Copy, PartialEq)]
enum Turn {
    Go,
    Fail,
    /// The power goes while it runs. It may have had its effect, or a part of it.
    Crash,
}

impl State {
    fn folder(&self, path: &str) -> Option<u64> {
        let mut at = ROOT;
        for part in path.split('/').filter(|part| !part.is_empty()) {
            let Some(Node::Folder(next)) = self.folders[&at].now.get(part) else { return None };
            at = *next;
        }
        Some(at)
    }

    fn split<'a>(&self, path: &'a str) -> io::Result<(u64, &'a str)> {
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        assert!(!name.is_empty(), "no name in {path:?}");
        Ok((self.folder(folder).ok_or_else(|| error(NO_ENTRY))?, name))
    }

    fn file(&self, path: &str) -> Option<u64> {
        let (folder, name) = self.split(path).ok()?;
        match self.folders[&folder].now.get(name) {
            Some(Node::File(file)) => Some(*file),
            _ => None,
        }
    }

    fn change(&mut self, folder: u64, node: Node, from: Option<&str>, to: Option<&str>) {
        let change = Change { node, from: from.map(str::to_string), to: to.map(str::to_string) };
        self.folders.get_mut(&folder).unwrap().change(change);
    }

    fn number(&mut self) -> u64 {
        self.next += 1;
        self.next - 1
    }

    fn turn(&mut self, what: What, path: &str, note: String) -> Turn {
        let mut turn = Turn::Go;
        if what == What::Read {
            self.reads += 1;
        } else {
            self.operations += 1;
            *self.tally.entry((what, path.split('/').next().unwrap().to_string())).or_default() += 1;
            if self.crash_at == Some(self.operations) {
                self.is_dead = true;
                turn = Turn::Crash;
            } else if self.fail_at == Some(self.operations) {
                turn = Turn::Fail;
            }
            if let Some((_, more)) = self.full_at.take_if(|it| it.0 == self.operations) {
                self.room = Some(self.held() + more);
            }
        }
        if turn == Turn::Go {
            for fault in self.faults.iter_mut().filter(|it| it.what == what && path.starts_with(&it.path)) {
                if fault.after > 0 {
                    fault.after -= 1;
                } else if fault.times > 0 {
                    fault.times -= 1;
                    turn = Turn::Fail;
                }
            }
        }
        if what != What::Read || turn != Turn::Go {
            let ending = match turn {
                Turn::Go => "",
                Turn::Fail => ": fails",
                Turn::Crash => ": crash",
            };
            self.note(format!("{} {what:?} {path}{note}{ending}", self.operations));
        }
        turn
    }

    fn note(&mut self, line: String) {
        if self.trace.len() == 400 {
            self.trace.pop_front();
        }
        self.trace.push_back(line);
    }

    /// The bytes of all files, also of those that only a crash would bring back.
    fn held(&self) -> usize {
        self.files.values().map(|content| content.now.len()).sum()
    }

    /// How much files may grow. A disk with a journal keeps the room of a removed file until the removal can't be undone. If that is what is missing, it
    /// brings all changes of names to the disk first.
    fn left(&mut self, growth: usize) -> usize {
        let Some(room) = self.room else { return usize::MAX };
        if self.held() + growth > room && self.used() < self.held() {
            for folder in self.folders.values_mut() {
                for change in std::mem::take(&mut folder.unsynced) {
                    change.happen(&mut folder.safe);
                }
            }
            self.tidy();
        }
        room.saturating_sub(self.held())
    }

    /// The bytes of all files that have a name or are open.
    fn used(&self) -> usize {
        let named = self.folders.values().flat_map(|folder| folder.now.values()).filter_map(|node| match node {
            Node::File(file) => Some(*file),
            Node::Folder(_) => None,
        });
        let all: BTreeSet<u64> = named.chain(self.handles.keys().copied()).collect();
        all.iter().map(|file| self.files[file].now.len()).sum()
    }

    /// Forgets files that nobody can reach any more, also not after a crash.
    fn tidy(&mut self) {
        let mut kept: BTreeSet<u64> = self.handles.keys().copied().collect();
        for folder in self.folders.values() {
            for node in folder.now.values().chain(folder.safe.values()).chain(folder.unsynced.iter().map(|change| &change.node)) {
                if let Node::File(file) = node {
                    kept.insert(*file);
                }
            }
        }
        self.files.retain(|file, _| kept.contains(file));
    }

    /// For the next process: nobody has anything open, and nothing is about to fail.
    fn begin_again(&mut self) {
        self.is_dead = false;
        self.is_locked = false;
        self.operations = 0;
        self.crash_at = None;
        self.fail_at = None;
        self.full_at = None;
        self.faults.clear();
        self.handles.clear();
        self.tidy();
    }

    fn crash(&mut self, random: &mut Random) {
        // Often everything has the same fate, and as often each file and folder has its own.
        let common = if random.one_in(2) { Some(Mood::any(random)) } else { None };
        for folder in self.folders.values_mut() {
            let names = folder.after_a_crash(common.unwrap_or_else(|| Mood::any(random)), random);
            *folder = Folder { safe: names.clone(), now: names, unsynced: Vec::new() };
        }
        for content in self.files.values_mut() {
            let bytes = content.after_a_crash(common.unwrap_or_else(|| Mood::any(random)), random);
            *content = Content { safe: bytes.clone(), now: bytes, unsynced: BTreeMap::new() };
        }
        self.random = Random::new(random.next());
        self.note(format!("---- crash, {common:?}"));
        self.begin_again();
    }
}

/// Gets the kind of the operation, the path, and what makes a snapshot.
type Watch = Box<dyn FnMut(What, &str, &dyn Fn() -> Sim) + Send>;
type AtRead = (String, Box<dyn FnOnce() + Send>);

struct Shared {
    state: Mutex<State>,
    watch: Mutex<Option<Watch>>,
    at_read: Mutex<Option<AtRead>>,
}

/// A folder on the disk. Clones are the same disk, so that a test can keep one while the store has the other.
pub struct Sim {
    shared: Arc<Shared>,
    has_lock: AtomicBool,
    /// Which folder on the disk it is. A store's paths are relative to it, and those that a test names begin at the disk's root.
    home: String,
}

impl Clone for Sim {
    fn clone(&self) -> Sim {
        self.at(&self.home)
    }
}

impl Drop for Sim {
    fn drop(&mut self) {
        self.unlock();
    }
}

pub struct SimFile {
    shared: Arc<Shared>,
    file: u64,
    path: String,
}

impl Drop for SimFile {
    fn drop(&mut self) {
        let mut state = lock(&self.shared);
        if let Some(count) = state.handles.get_mut(&self.file) {
            *count -= 1;
            if *count == 0 {
                state.handles.remove(&self.file);
            }
        }
    }
}

/// A thread that panicked with it doesn't spoil what the others say.
fn lock(shared: &Shared) -> MutexGuard<'_, State> {
    shared.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn begin<'a>(shared: &'a Shared, what: What, path: &str, note: impl FnOnce() -> String) -> io::Result<(MutexGuard<'a, State>, Turn)> {
    let mut state = lock(shared);
    if state.is_dead {
        return Err(error(IO));
    }
    if what != What::Read
        && let Some(watch) = &mut *shared.watch.lock().unwrap()
    {
        watch(what, path, &|| Sim::of(state.clone()));
    }
    let turn = state.turn(what, path, note());
    Ok((state, turn))
}

impl Sim {
    pub fn new(seed: u64) -> Sim {
        Sim::of(State {
            is_dead: false,
            is_locked: false,
            operations: 0,
            reads: 0,
            crash_at: None,
            fail_at: None,
            full_at: None,
            faults: Vec::new(),
            room: None,
            cold: 0,
            slow: Duration::ZERO,
            folders: BTreeMap::from([(ROOT, Folder::default())]),
            files: BTreeMap::new(),
            closed: BTreeSet::new(),
            handles: HashMap::new(),
            next: 1,
            random: Random::new(seed),
            trace: VecDeque::new(),
            tally: BTreeMap::new(),
            spent: BTreeSet::new(),
        })
    }

    fn of(mut state: State) -> Sim {
        // Whoever has a file open has it on the disk that this is a copy of.
        state.handles.clear();
        Sim { shared: Arc::new(Shared { state: Mutex::new(state), watch: Mutex::new(None), at_read: Mutex::new(None) }), has_lock: AtomicBool::new(false), home: String::new() }
    }

    /// Another folder of the same disk, which needn't be there.
    pub fn at(&self, home: &str) -> Sim {
        Sim { shared: self.shared.clone(), has_lock: AtomicBool::new(false), home: home.to_string() }
    }

    fn full(&self, path: &str) -> String {
        if self.home.is_empty() || path.is_empty() { format!("{}{path}", self.home) } else { format!("{}/{path}", self.home) }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.shared)
    }

    // ---- The end of a process

    /// The power goes. What the next start may find. Everything on this disk fails from now on.
    pub fn crash(&self, seed: u64) -> Sim {
        let mut next = {
            let mut state = self.state();
            state.is_dead = true;
            state.clone()
        };
        next.crash(&mut Random::new(seed));
        Sim::of(next).at(&self.home)
    }

    /// The power goes, and everything has arrived but some of this file's sectors. `arrives` decides for each that wasn't synced, by its number.
    pub fn torn(&self, path: &str, mut arrives: impl FnMut(usize) -> Piece) -> Sim {
        let mut next = self.state().clone();
        let file = next.file(path).unwrap_or_else(|| panic!("no file {path}"));
        for (number, content) in &mut next.files {
            let mut disk = content.now.to_vec();
            if *number == file {
                for &at in content.unsynced.keys() {
                    let bytes = match arrives(at) {
                        Piece::New => continue,
                        Piece::Old => sector(&content.safe, at),
                        Piece::Garbage(bytes) => *bytes,
                    };
                    let from = at * SECTOR;
                    let end = disk.len().min(from + SECTOR);
                    disk[from..end].copy_from_slice(&bytes[..end - from]);
                }
            }
            let disk = Arc::new(disk);
            *content = Content { safe: disk.clone(), now: disk, unsynced: BTreeMap::new() };
        }
        for folder in next.folders.values_mut() {
            *folder = Folder { safe: folder.now.clone(), now: folder.now.clone(), unsynced: Vec::new() };
        }
        next.note(format!("---- torn {path}"));
        next.begin_again();
        Sim::of(next).at(&self.home)
    }

    /// The process is killed, and the machine goes on. The next one sees all that was written, and what wasn't synced still isn't.
    pub fn kill(&self) -> Sim {
        let mut next = {
            let mut state = self.state();
            state.is_dead = true;
            state.clone()
        };
        next.note("---- killed".to_string());
        next.begin_again();
        Sim::of(next).at(&self.home)
    }

    /// A disk of its own that is as this one is now.
    pub fn snapshot(&self) -> Sim {
        Sim::of(self.state().clone()).at(&self.home)
    }

    // ---- What a test asks for

    /// The power goes at the `n`th operation from now on, the first being 1. Only those that change something count.
    pub fn crash_at(&self, n: Option<u64>) {
        let mut state = self.state();
        state.crash_at = n.map(|n| state.operations + n);
    }

    /// Whether everything fails here because the process is over.
    pub fn is_dead(&self) -> bool {
        self.state().is_dead
    }

    pub fn operations(&self) -> u64 {
        self.state().operations
    }

    /// How many times somebody has read.
    pub fn reads(&self) -> u64 {
        self.state().reads
    }

    /// Like `crash_at`, but this operation only fails, and the disk goes on.
    pub fn fail_at(&self, n: Option<u64>) {
        let mut state = self.state();
        state.fail_at = n.map(|n| state.operations + n);
    }

    /// Like `crash_at`, but from this operation on there is only so much room.
    pub fn full_at(&self, n: u64, more: usize) {
        let mut state = self.state();
        state.full_at = Some((state.operations + n, more));
    }

    /// Of the operations of this kind on paths that begin like this, `after` go well, and then `times` fail.
    pub fn fail(&self, what: What, path: &str, after: usize, times: usize) {
        self.state().faults.push(Fault { what, path: path.to_string(), after, times });
    }

    /// Nobody may sync this folder.
    pub fn close(&self, folder: &str) {
        self.state().closed.insert(folder.to_string());
    }

    pub fn stop_failing(&self) {
        self.state().faults.clear();
    }

    /// Whether a failure that was asked for hasn't happened yet.
    pub fn is_about_to_fail(&self) -> bool {
        self.state().faults.iter().any(|fault| fault.times > 0)
    }

    /// Files may grow by this much together before the disk is full. Removing some makes room again.
    pub fn room(&self, more: Option<usize>) {
        let mut state = self.state();
        state.room = more.map(|more| state.held() + more);
    }

    /// How much the files take together, also those whose removal a crash may still undo.
    pub fn taken(&self) -> usize {
        self.state().held()
    }

    pub fn cold(&self, of_256: usize) {
        self.state().cold = of_256;
    }

    /// How long a sync takes at most.
    pub fn slow(&self, longest: Duration) {
        self.state().slow = longest;
    }

    /// Runs `then` once, after the next read of a file whose path begins like this. It may use the disk.
    pub fn at_read(&self, path: &str, then: impl FnOnce() + Send + 'static) {
        *self.shared.at_read.lock().unwrap() = Some((path.to_string(), Box::new(then)));
    }

    /// Called before each operation that changes something. It must not use this disk itself.
    pub fn watch(&self, watch: Option<Watch>) {
        *self.shared.watch.lock().unwrap() = watch;
    }

    /// Changes a byte that was synced, as a disk that forgets does.
    pub fn flip(&self, path: &str, at: usize, change: u8) {
        let mut state = self.state();
        let file = state.file(path).unwrap_or_else(|| panic!("no file {path}"));
        let content = state.files.get_mut(&file).unwrap();
        assert!(!content.unsynced.contains_key(&(at / SECTOR)), "{at} of {path} isn't synced");
        Arc::make_mut(&mut content.now)[at] ^= change;
        Arc::make_mut(&mut content.safe)[at] ^= change;
    }

    // ---- What a test may look at

    /// All files with their lengths.
    pub fn files(&self) -> BTreeMap<String, usize> {
        let state = self.state();
        let mut found = BTreeMap::new();
        let mut folders = vec![(String::new(), ROOT)];
        while let Some((path, folder)) = folders.pop() {
            for (name, node) in &state.folders[&folder].now {
                let path = if path.is_empty() { name.clone() } else { format!("{path}/{name}") };
                match node {
                    Node::File(file) => drop(found.insert(path, state.files[file].now.len())),
                    Node::Folder(folder) => folders.push((path, *folder)),
                }
            }
        }
        found
    }

    /// The newest checkpoint and its length, if a start can do without it: there is an older one, and the log from there on. A crash may bring back the names of others that were
    /// removed, and what the log had for those can be gone.
    pub fn spare_checkpoint(&self) -> Option<(String, usize)> {
        let files = self.files();
        let from = |path: &str| store::names::parse_checkpoint(path.strip_prefix("index/")?).filter(|it| it.1).map(|it| it.0);
        // By their names, so the newest one is the last.
        let mut checkpoints = files.iter().rev().filter_map(|(path, length)| Some((from(path)?, path, *length)));
        let ((_, newest, length), (older, ..)) = (checkpoints.next()?, checkpoints.next()?);
        let oldest = files.keys().filter_map(|path| store::names::parse_segment(path.strip_prefix("log/")?)).min()?;
        if older >= oldest { Some((newest.clone(), length)) } else { None }
    }

    pub fn bytes(&self, path: &str) -> Arc<Vec<u8>> {
        let state = self.state();
        let file = state.file(path).unwrap_or_else(|| panic!("no file {path}"));
        state.files[&file].now.clone()
    }

    /// The sectors of a file that were written since its last sync.
    pub fn unsynced(&self, path: &str) -> Vec<usize> {
        let state = self.state();
        state.file(path).map_or(Vec::new(), |file| state.files[&file].unsynced.keys().copied().collect())
    }

    /// Whether nothing waits for a sync: no byte, no length and no name.
    pub fn is_synced(&self) -> bool {
        let state = self.state();
        state.files.values().all(Content::is_synced) && state.folders.values().all(|folder| folder.unsynced.is_empty())
    }

    /// Adds how many operations of each kind there were in the life of this disk.
    pub fn add_tally(&self, to: &mut BTreeMap<String, usize>) {
        for ((what, folder), count) in &self.state().tally {
            *to.entry(format!("{what:?} {folder}")).or_default() += count;
        }
    }

    /// The last operations, for a test that fails. `STORE_TRACE=n` has more of them.
    pub fn trace(&self) -> String {
        let most = std::env::var("STORE_TRACE").map_or(60, |text| text.parse().unwrap());
        let state = self.state();
        state.trace.iter().skip(state.trace.len().saturating_sub(most)).map(|line| format!("  {line}\n")).collect()
    }
}

impl Disk for Sim {
    type File = SimFile;

    fn above(&self) -> Option<Sim> {
        let above = self.home.rsplit_once('/').map_or("", |(above, _)| above);
        if self.home.is_empty() { None } else { Some(self.at(above)) }
    }

    fn is_there(&self) -> io::Result<bool> {
        let state = self.state();
        if state.is_dead { Err(error(IO)) } else { Ok(state.folder(&self.home).is_some()) }
    }

    fn create_folder(&self, folder: &str) -> io::Result<()> {
        let path = self.full(folder);
        if self.state().folder(&path).is_some() {
            return Ok(());
        }
        let (mut state, turn) = begin(&self.shared, What::MakeFolder, &path, String::new)?;
        let (above, name) = state.split(&path)?;
        if turn == Turn::Fail {
            return Err(error(IO));
        }
        let id = state.number();
        state.folders.insert(id, Folder::default());
        state.change(above, Node::Folder(id), None, Some(name));
        if turn == Turn::Crash { Err(error(IO)) } else { Ok(()) }
    }

    fn lock(&self) -> io::Result<()> {
        let mut state = self.state();
        if state.is_dead {
            return Err(error(IO));
        }
        if state.folder(&self.home).is_none() {
            return Err(error(NO_ENTRY));
        }
        if state.is_locked {
            return Err(io::Error::new(io::ErrorKind::WouldBlock, "another process has the store open"));
        }
        state.is_locked = true;
        self.has_lock.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn unlock(&self) {
        if self.has_lock.swap(false, Ordering::Relaxed) {
            self.state().is_locked = false;
        }
    }

    fn random(&self) -> io::Result<u64> {
        Ok(self.state().random.next())
    }

    fn list(&self, folder: &str) -> io::Result<Vec<String>> {
        let mut state = self.state();
        if state.is_dead {
            return Err(error(IO));
        }
        let Some(folder) = state.folder(&self.full(folder)) else { return Ok(Vec::new()) };
        let mut names: Vec<String> = state.folders[&folder].now.keys().cloned().collect();
        for i in 1..names.len() {
            let other = state.random.below(i + 1);
            names.swap(i, other);
        }
        Ok(names)
    }

    fn create(&self, path: &str) -> io::Result<SimFile> {
        let path = &self.full(path);
        let (mut state, turn) = begin(&self.shared, What::Create, path, String::new)?;
        assert!(!state.spent.contains(path), "{path} was the name of another file");
        let (folder, name) = state.split(path)?;
        if state.folders[&folder].now.contains_key(name) {
            return Err(error(EXISTS));
        }
        if turn == Turn::Fail {
            return Err(error(IO));
        }
        let file = state.number();
        state.files.insert(file, Content::new());
        state.change(folder, Node::File(file), None, Some(name));
        if turn == Turn::Crash {
            return Err(error(IO));
        }
        *state.handles.entry(file).or_default() += 1;
        Ok(SimFile { shared: self.shared.clone(), file, path: path.to_string() })
    }

    fn open(&self, path: &str, reads: Reads) -> Result<SimFile, OpenError> {
        let path = &self.full(path);
        let (mut state, turn) = begin(&self.shared, What::Read, path, String::new).map_err(OpenError::Failed)?;
        if reads == Reads::Cached && state.random.below(256) < state.cold {
            return Err(OpenError::Cold);
        }
        if turn == Turn::Fail {
            return Err(OpenError::Failed(error(IO)));
        }
        let Some(file) = state.file(path) else { return Err(OpenError::Missing) };
        *state.handles.entry(file).or_default() += 1;
        Ok(SimFile { shared: self.shared.clone(), file, path: path.to_string() })
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        let (from, to) = (&self.full(from), &self.full(to));
        let (mut state, turn) = begin(&self.shared, What::Rename, from, || format!(" to {to}"))?;
        let ((folder, old), (other, new)) = (state.split(from)?, state.split(to)?);
        assert_eq!(folder, other, "a rename from one folder to another needs two syncs, and the crash model doesn't say what is left of it");
        let node = *state.folders[&folder].now.get(old).ok_or_else(|| error(NO_ENTRY))?;
        if turn == Turn::Fail {
            return Err(error(IO));
        }
        state.change(folder, node, Some(old), Some(new));
        if turn == Turn::Crash { Err(error(IO)) } else { Ok(()) }
    }

    fn remove(&self, path: &str) -> io::Result<()> {
        let path = &self.full(path);
        let (mut state, turn) = begin(&self.shared, What::Remove, path, String::new)?;
        let (folder, name) = state.split(path)?;
        let node = *state.folders[&folder].now.get(name).ok_or_else(|| error(NO_ENTRY))?;
        if turn == Turn::Fail {
            return Err(error(IO));
        }
        state.change(folder, node, Some(name), None);
        if turn == Turn::Crash { Err(error(IO)) } else { Ok(()) }
    }

    fn sync_folder(&self, path: &str) -> io::Result<()> {
        let path = &self.full(path);
        if self.state().closed.contains(path) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let (mut state, turn) = begin(&self.shared, What::SyncFolder, path, String::new)?;
        let id = state.folder(path).ok_or_else(|| error(NO_ENTRY))?;
        if turn == Turn::Crash {
            return Err(error(IO));
        }
        let mut random = Random::new(state.random.next());
        let folder = state.folders.get_mut(&id).unwrap();
        if turn == Turn::Fail {
            folder.fail_to_sync(&mut random);
            return Err(error(IO));
        }
        for change in std::mem::take(&mut folder.unsynced) {
            change.happen(&mut folder.safe);
        }
        state.tidy();
        Ok(())
    }
}

impl SimFile {
    fn begin(&self, what: What, note: impl FnOnce() -> String) -> io::Result<(MutexGuard<'_, State>, Turn)> {
        begin(&self.shared, what, &self.path, note)
    }
}

impl DiskFile for SimFile {
    fn length(&self) -> io::Result<u64> {
        let state = lock(&self.shared);
        if state.is_dead {
            return Err(error(IO));
        }
        Ok(state.files[&self.file].now.len() as u64)
    }

    fn read(&self, at: u64, buffer: &mut [u8], reads: Reads) -> Result<(), ReadError> {
        let (mut state, turn) = self.begin(What::Read, String::new).map_err(|_| ReadError::Failed)?;
        if reads == Reads::Cached && state.random.below(256) < state.cold {
            // What a file that is in the cache in part would do.
            buffer.fill(0xee);
            return Err(ReadError::Cold);
        }
        if turn == Turn::Fail {
            buffer.fill(0xee);
            return Err(ReadError::Failed);
        }
        let bytes = &state.files[&self.file].now;
        let part = usize::try_from(at).ok().and_then(|at| bytes.get(at..at.checked_add(buffer.len())?));
        let answer = match part {
            Some(part) => Ok(buffer.copy_from_slice(part)),
            // Who may not wait isn't told that the file ends here.
            None => Err(if reads == Reads::Cached { ReadError::Cold } else { ReadError::Failed }),
        };
        drop(state);
        let next = self.shared.at_read.lock().unwrap().take_if(|(path, _)| self.path.starts_with(path.as_str()));
        if let Some((_, then)) = next {
            then();
        }
        answer
    }

    fn write(&self, at: u64, bytes: &[u8]) -> io::Result<()> {
        let (mut state, turn) = self.begin(What::Write, || format!(" {at}+{}", bytes.len()))?;
        let at = at as usize;
        let length = state.files[&self.file].now.len();
        let growth = (at + bytes.len()).saturating_sub(length);
        let left = if growth > 0 { state.left(growth) } else { usize::MAX };
        let (mut done, mut result) = (bytes.len(), Ok(()));
        if growth > left {
            // What has a place already may have been written, and the file may have grown by a part.
            done = state.random.below((length + left).saturating_sub(at).min(bytes.len()) + 1);
            result = Err(error(NO_SPACE));
        } else if turn == Turn::Fail {
            done = state.random.below(bytes.len() + 1);
            result = Err(error(IO));
        } else if turn == Turn::Crash {
            result = Err(error(IO));
        }
        if done > 0 {
            state.files.get_mut(&self.file).unwrap().write(at, &bytes[..done]);
        }
        result
    }

    /// The disk may begin at any time anyway, and `crash` knows that.
    fn begin_sync(&self) {}

    fn sync(&self) -> io::Result<()> {
        let slow = {
            let mut state = lock(&self.shared);
            let longest = state.slow.as_micros() as usize;
            if longest == 0 { 0 } else { state.random.below(longest) }
        };
        std::thread::sleep(Duration::from_micros(slow as u64 / 2));
        {
            let (mut state, turn) = self.begin(What::Sync, String::new)?;
            if turn == Turn::Crash {
                return Err(error(IO));
            }
            let mut random = Random::new(state.random.next());
            let content = state.files.get_mut(&self.file).unwrap();
            if turn == Turn::Fail {
                content.fail_to_sync(&mut random);
                return Err(error(IO));
            }
            content.sync();
            if self.path.rsplit_once('/').is_some_and(|(_, name)| store::names::parse_file(name).is_some()) {
                state.spent.insert(self.path.clone());
            }
        }
        std::thread::sleep(Duration::from_micros(slow as u64 / 2));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUNS: u64 = 4000;

    fn file(sim: &Sim, path: &str, bytes: &[u8]) -> SimFile {
        let file = sim.create(path).unwrap();
        file.write(0, bytes).unwrap();
        file
    }

    /// What `of` says of the disk after each of many crashes, and how often.
    fn outcomes(sim: &Sim, of: impl Fn(&Sim) -> String) -> BTreeMap<String, usize> {
        let mut seen = BTreeMap::new();
        for seed in 0..RUNS {
            let after = sim.crash(seed);
            assert!(after.is_synced() && !after.is_dead());
            *seen.entry(of(&after)).or_default() += 1;
        }
        seen
    }

    fn keys(seen: &BTreeMap<String, usize>) -> Vec<&str> {
        seen.keys().map(String::as_str).collect()
    }

    fn all_of(bytes: &[u8], value: u8) -> bool {
        bytes.iter().all(|byte| *byte == value)
    }

    #[test]
    fn bytes_that_were_not_synced() {
        let sim = Sim::new(1);
        let f = file(&sim, "f", &[1; 4 * SECTOR]);
        f.sync().unwrap();
        sim.sync_folder("").unwrap();
        f.write(SECTOR as u64, &[2; SECTOR]).unwrap();
        f.write(SECTOR as u64, &[3; SECTOR]).unwrap();
        // 100 bytes in the middle of a sector.
        f.write(2 * SECTOR as u64 + 50, &[4; 100]).unwrap();
        assert!(!sim.is_synced());
        let seen = outcomes(&sim, |after| {
            let bytes = after.bytes("f");
            assert!(bytes.len() == 4 * SECTOR && all_of(&bytes[..SECTOR], 1) && all_of(&bytes[3 * SECTOR..], 1));
            let partly = &bytes[2 * SECTOR..3 * SECTOR];
            assert!(all_of(&partly[..50], 1) && all_of(&partly[150..], 1));
            let whole = &bytes[SECTOR..2 * SECTOR];
            let is = |allowed: &[u8]| whole.iter().all(|byte| allowed.contains(byte));
            for (name, values) in [("old", &[1][..]), ("between", &[2]), ("new", &[3]), ("a mixture", &[1, 3]), ("filled", &[0, 0xff])] {
                if is(values) {
                    return name.to_string();
                }
            }
            "garbage".to_string()
        });
        assert_eq!(keys(&seen), ["a mixture", "between", "filled", "garbage", "new", "old"], "{seen:?}");
        assert!(seen.values().all(|count| *count > 50), "{seen:?}");
    }

    #[test]
    fn a_file_that_grew() {
        let sim = Sim::new(1);
        let f = file(&sim, "f", &[1; 100]);
        f.sync().unwrap();
        sim.sync_folder("").unwrap();
        f.write(100, &[2; 3 * SECTOR]).unwrap();
        let seen = outcomes(&sim, |after| {
            let bytes = after.bytes("f");
            assert!(all_of(&bytes[..100], 1), "what was synced is there");
            let more = &bytes[100..];
            let length = match more.len() {
                0 => return "nothing more".to_string(),
                length if length == 3 * SECTOR => "all",
                length if length < 3 * SECTOR => "a part",
                _ => panic!("longer than it ever was"),
            };
            let what = if all_of(more, 2) {
                ""
            } else if all_of(more, 0) {
                " of zeros"
            } else {
                " mixed"
            };
            format!("{length}{what}")
        });
        assert_eq!(keys(&seen), ["a part", "a part mixed", "a part of zeros", "all", "all mixed", "all of zeros", "nothing more"], "{seen:?}");
    }

    fn names(after: &Sim) -> String {
        let one = |path: &String| format!("{path}={}", after.bytes(path)[0]);
        after.files().keys().map(one).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn names_that_were_not_synced() {
        let synced = || {
            let sim = Sim::new(1);
            for (path, byte) in [("a", 1), ("b", 2)] {
                file(&sim, path, &[byte]).sync().unwrap();
            }
            sim.sync_folder("").unwrap();
            sim
        };
        let check = |sim: Sim, allowed: &[&str]| assert_eq!(keys(&outcomes(&sim, names)), allowed);

        let sim = synced();
        file(&sim, "c", &[3]).sync().unwrap();
        check(sim, &["a=1 b=2", "a=1 b=2 c=3"]);
        // Never neither, and never both.
        let sim = synced();
        sim.rename("a", "c").unwrap();
        check(sim, &["a=1 b=2", "b=2 c=1"]);
        let sim = synced();
        sim.rename("a", "b").unwrap();
        check(sim, &["a=1 b=2", "b=1"]);
        // Also not after two, or if the old name is used again.
        let sim = synced();
        sim.rename("a", "c").unwrap();
        sim.rename("c", "d").unwrap();
        check(sim, &["a=1 b=2", "b=2 c=1", "b=2 d=1"]);
        let sim = synced();
        sim.rename("a", "c").unwrap();
        file(&sim, "a", &[4]).sync().unwrap();
        check(sim, &["a=1 b=2", "a=4 b=2 c=1", "b=2 c=1"]);
        // Two changes, each on its own.
        let sim = synced();
        sim.remove("a").unwrap();
        sim.remove("b").unwrap();
        check(sim, &["", "a=1", "a=1 b=2", "b=2"]);
        let sim = synced();
        file(&sim, "c", &[3]).sync().unwrap();
        sim.rename("c", "a").unwrap();
        check(sim, &["a=1 b=2", "a=1 b=2 c=3", "a=3 b=2"]);
        let sim = synced();
        sim.remove("a").unwrap();
        file(&sim, "a", &[4]).sync().unwrap();
        check(sim, &["a=1 b=2", "a=4 b=2", "b=2"]);
        // After a sync there is no choice.
        let sim = synced();
        sim.rename("a", "b").unwrap();
        sim.sync_folder("").unwrap();
        check(sim, &["b=1"]);
    }

    #[test]
    fn folders() {
        let sim = Sim::new(1);
        sim.make_folder("x/y").unwrap();
        assert!(sim.is_synced());
        assert_eq!(sim.operations(), 4);
        file(&sim, "x/y/f", &[1]).sync().unwrap();
        assert_eq!(keys(&outcomes(&sim, names)), ["", "x/y/f=1"]);

        // Killed between making a folder and syncing the one above: the next one finds it, and it isn't durable until it is asked for again.
        let sim = Sim::new(1);
        sim.crash_at(Some(2));
        assert!(sim.make_folder("x").is_err());
        let sim = sim.kill();
        file(&sim, "x/f", &[1]).sync().unwrap();
        sim.sync_folder("x").unwrap();
        assert_eq!(keys(&outcomes(&sim, names)), ["", "x/f=1"]);
        let sim = sim.kill();
        sim.make_folder("x").unwrap();
        assert_eq!(keys(&outcomes(&sim, names)), ["x/f=1"]);
    }

    #[test]
    fn a_sync_that_fails() {
        let mut seen: BTreeMap<String, usize> = BTreeMap::new();
        for seed in 0..RUNS {
            let sim = Sim::new(seed);
            let f = file(&sim, "f", &[1; SECTOR]);
            f.sync().unwrap();
            sim.sync_folder("").unwrap();
            sim.fail(What::Sync, "f", 0, 1);
            f.write(0, &[2; SECTOR]).unwrap();
            assert!(f.sync().is_err() && !sim.is_about_to_fail());
            // It looks as if all were well, and the next sync says so too.
            let mut now = [0; SECTOR];
            f.read(0, &mut now, Reads::Wait).unwrap();
            assert!(all_of(&now, 2));
            f.sync().unwrap();
            let bytes = sim.crash(seed).bytes("f");
            let what = if all_of(&bytes, 1) {
                "lost"
            } else if all_of(&bytes, 2) {
                "there"
            } else {
                "torn"
            };
            *seen.entry(what.to_string()).or_default() += 1;

            // Written again, it is as good as anything.
            let sim = sim.kill();
            let f = sim.open("f", Reads::Wait).ok().unwrap();
            f.write(0, &[3; SECTOR]).unwrap();
            f.sync().unwrap();
            assert!(all_of(&sim.crash(seed).bytes("f"), 3));

            let sim = Sim::new(seed);
            sim.fail(What::SyncFolder, "", 0, 1);
            file(&sim, "g", &[1]).sync().unwrap();
            assert!(sim.sync_folder("").is_err());
            let what = if sim.snapshot().crash(seed).files().is_empty() { "no name" } else { "a name" };
            *seen.entry(what.to_string()).or_default() += 1;
            // Names aren't forgotten.
            sim.sync_folder("").unwrap();
            assert_eq!(sim.crash(seed).files().len(), 1);
        }
        assert_eq!(keys(&seen), ["a name", "lost", "no name", "there", "torn"], "{seen:?}");
    }

    #[test]
    fn a_disk_without_room() {
        let sim = Sim::new(1);
        let f = file(&sim, "f", &[1; 1000]);
        file(&sim, "g", &[1; 1000]);
        sim.room(Some(100));
        f.write(1000, &[2; 100]).unwrap();
        assert!(is_full(&f.write(1100, &[2; 100]).unwrap_err()));
        // What has a place can be written.
        f.write(0, &[2; 1000]).unwrap();
        // An open file takes its room until it is closed.
        let g = sim.open("g", Reads::Wait).ok().unwrap();
        sim.remove("g").unwrap();
        sim.sync_folder("").unwrap();
        assert!(f.write(1100, &[2; 100]).is_err());
        assert!(g.read(999, &mut [0], Reads::Wait).is_ok());
        drop(g);
        f.write(1100, &[2; 100]).unwrap();
        sim.room(None);
        f.write(1100, &[2; 10_000]).unwrap();
        assert_eq!(f.length().unwrap(), 11_100);
    }

    #[test]
    fn a_crash_ends_everything() {
        let sim = Sim::new(1);
        sim.lock().unwrap();
        let other = sim.clone();
        assert!(other.lock().is_err());
        sim.unlock();
        assert!(other.lock().is_ok() && sim.lock().is_err());
        let f = file(&sim, "f", &[1; 10]);
        sim.crash_at(Some(2));
        f.write(0, &[2; 10]).unwrap();
        assert!(f.write(0, &[3; 10]).is_err() && sim.is_dead());
        assert!(f.sync().is_err() && f.length().is_err() && f.read(0, &mut [0], Reads::Wait).is_err());
        assert!(sim.create("g").is_err() && sim.list("").is_err() && sim.open("f", Reads::Wait).is_err());
        assert!(sim.remove("f").is_err() && sim.rename("f", "g").is_err() && sim.sync_folder("").is_err() && sim.make_folder("x").is_err());
        // The last write was running, so it may have happened.
        let after = sim.kill();
        assert!(after.lock().is_ok() && all_of(&after.bytes("f"), 3));
    }

    #[test]
    fn snapshots() {
        let sim = Sim::new(1);
        let f = file(&sim, "f", &[1; 10]);
        let copy = sim.snapshot();
        f.write(0, &[2; 10]).unwrap();
        assert!(all_of(&copy.bytes("f"), 1) && all_of(&sim.bytes("f"), 2));
        sim.crash(1);
        copy.create("g").unwrap();
        // One before each operation.
        let count = Arc::new(Mutex::new(0));
        let there = count.clone();
        copy.watch(Some(Box::new(move |_, _, snapshot| *there.lock().unwrap() += snapshot().files().len())));
        copy.create("h").unwrap().sync().unwrap();
        assert_eq!(*count.lock().unwrap(), 2 + 3);
        copy.crash_at(Some(1));
        assert!(copy.remove("h").is_err());
    }

    #[test]
    fn cold_reads_and_rot() {
        let sim = Sim::new(1);
        let f = file(&sim, "f", &[1; 10]);
        f.sync().unwrap();
        sim.sync_folder("").unwrap();
        sim.cold(128);
        let colds = (0..1000).filter(|_| f.read(0, &mut [0], Reads::Cached) == Err(ReadError::Cold)).count();
        let opens = (0..1000).filter(|_| matches!(sim.open("f", Reads::Cached), Err(OpenError::Cold))).count();
        assert!((400..600).contains(&colds) && (400..600).contains(&opens));
        assert!((0..1000).all(|_| f.read(0, &mut [0], Reads::Wait).is_ok() && sim.open("f", Reads::Wait).is_ok()));
        assert!(f.read(5, &mut [0; 6], Reads::Wait) == Err(ReadError::Failed));
        assert!(matches!(sim.open("g", Reads::Wait), Err(OpenError::Missing)));
        sim.flip("f", 3, 0x80);
        assert_eq!(**sim.crash(1).bytes("f"), [1, 1, 1, 0x81, 1, 1, 1, 1, 1, 1]);
    }

    /// What may be found of each byte and name, noted in a second, simpler way while random operations run.
    #[derive(Default)]
    struct Allowed {
        /// By file: for each byte what is surely there, or `None` if anything may be.
        bytes: BTreeMap<u64, Vec<Option<u8>>>,
        synced_length: BTreeMap<u64, usize>,
        now: BTreeMap<String, u64>,
        safe: BTreeMap<String, u64>,
        /// By name, what it may lead to besides what is safe.
        may_be: BTreeMap<String, BTreeSet<Option<u64>>>,
        /// Files that were removed or replaced since the last sync. All others that were synced have some name.
        may_be_gone: BTreeSet<u64>,
    }

    #[test]
    fn random_programs_see_what_is_allowed() {
        let mut crashes = 0;
        for seed in 0..1500 {
            let mut random = Random::new(seed);
            let sim = Sim::new(seed);
            let mut allowed = Allowed::default();
            // The first byte of each file is its number, and synced before anything else.
            let mut next = 1u64;
            for _ in 0..random.below(60) {
                let name = format!("n{}", random.below(5));
                let there = allowed.now.get(&name).copied();
                match (random.below(8), there) {
                    (0 | 1, None) => {
                        file(&sim, &name, &[next as u8]).sync().unwrap();
                        allowed.bytes.insert(next, vec![Some(next as u8)]);
                        allowed.synced_length.insert(next, 1);
                        allowed.may_be.entry(name.clone()).or_default().insert(Some(next));
                        allowed.now.insert(name, next);
                        next += 1;
                    }
                    (2 | 3, Some(id)) => {
                        let f = sim.open(&name, Reads::Wait).ok().unwrap();
                        let (at, length) = (1 + random.below(3 * SECTOR), 1 + random.below(2 * SECTOR));
                        f.write(at as u64, &random.bytes(length)).unwrap();
                        let bytes = allowed.bytes.get_mut(&id).unwrap();
                        if bytes.len() < at + length {
                            // Where nobody wrote there are zeros.
                            bytes.resize(at + length, Some(0));
                        }
                        bytes[at..at + length].fill(None);
                    }
                    (4, Some(id)) => {
                        sim.open(&name, Reads::Wait).ok().unwrap().sync().unwrap();
                        allowed.bytes.insert(id, sim.bytes(&name).iter().map(|byte| Some(*byte)).collect());
                        allowed.synced_length.insert(id, sim.bytes(&name).len());
                    }
                    (5, Some(id)) => {
                        sim.remove(&name).unwrap();
                        allowed.now.remove(&name);
                        allowed.may_be.entry(name).or_default().insert(None);
                        allowed.may_be_gone.insert(id);
                    }
                    (6, Some(id)) => {
                        let to = format!("n{}", random.below(5));
                        if to == name {
                            continue;
                        }
                        sim.rename(&name, &to).unwrap();
                        allowed.now.remove(&name);
                        allowed.may_be_gone.extend(allowed.now.insert(to.clone(), id));
                        allowed.may_be.entry(name).or_default().insert(None);
                        allowed.may_be.entry(to).or_default().insert(Some(id));
                    }
                    (7, _) => {
                        sim.sync_folder("").unwrap();
                        allowed.safe = allowed.now.clone();
                        allowed.may_be.clear();
                        allowed.may_be_gone.clear();
                    }
                    _ => {}
                }
            }
            for (name, id) in &allowed.now {
                assert_eq!(sim.bytes(name)[0] as u64, *id);
            }
            for round in 0..20 {
                let after = sim.crash(seed * 100 + round);
                crashes += 1;
                let (files, mut found) = (after.files(), BTreeSet::new());
                for name in (0..5).map(|n| format!("n{n}")) {
                    let bytes = files.contains_key(&name).then(|| after.bytes(&name));
                    let id = bytes.as_ref().map(|bytes| bytes[0] as u64);
                    let may = allowed.may_be.get(&name).is_some_and(|may| may.contains(&id));
                    assert!(may || id == allowed.safe.get(&name).copied(), "seed {seed}: {name} is {id:?}");
                    let (Some(id), Some(bytes)) = (id, bytes) else { continue };
                    assert!(found.insert(id), "seed {seed}: file {id} has two names");
                    let known = &allowed.bytes[&id];
                    assert!((allowed.synced_length[&id]..=known.len()).contains(&bytes.len()), "seed {seed}: the length of {id}");
                    for (at, byte) in bytes.iter().enumerate() {
                        assert!(known[at].is_none_or(|known| known == *byte), "seed {seed}: byte {at} of {id}");
                    }
                }
                for id in allowed.safe.values() {
                    assert!(found.contains(id) || allowed.may_be_gone.contains(id), "seed {seed}: file {id} has no name");
                }
            }
        }
        assert_eq!(crashes, 30_000);
    }
}
