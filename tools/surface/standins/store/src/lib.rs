//! Stands in for crates/store: its interface over maps in memory. Nothing survives the process.
//!
//! What a test can do to it is in `Store::standin`'s methods: make reads cold, make the next submit conflict.

mod load;

pub use load::{Load, Old, Refused};

use cbor::Cid;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use syntax::Tid;

/// So many bytes are free on the disk, for all that this thread asks from now on.
pub fn standin_free(bytes: u64) {
    linux_shim::FREE.set(Some(bytes));
}

/// Of the store's own, what a caller sets.
pub struct Options {
    pub keep_events_ms: u64,
    pub tail_bytes: usize,
    pub open_bytes: usize,
    pub steady: Arc<dyn Fn() -> u64 + Send + Sync>,
}
impl Options {
    pub fn new() -> Options {
        Options { keep_events_ms: 0, tail_bytes: 0, open_bytes: 0, steady: Arc::new(|| 0) }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Position(pub u64);
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Version(u64);
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reads {
    Cached,
    Wait,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReadError {
    Cold,
    Failed,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SubmitError {
    Conflict,
    Malformed,
    Full,
    NotYet,
    Closed,
}

#[derive(Clone)]
pub struct Change {
    pub key: Vec<u8>,
    pub record: Option<(Cid, Vec<u8>)>,
}
#[derive(Clone)]
pub struct Commit {
    pub account: u32,
    pub cid: Cid,
    pub prev: Option<Cid>,
    pub rev: Tid,
    pub data: Cid,
    pub commit_block: Vec<u8>,
    pub changes: Vec<Change>,
    pub new_nodes: Vec<(Cid, Vec<u8>)>,
}
#[derive(Clone)]
pub struct Event {
    pub account: u32,
    pub bytes: Vec<u8>,
    pub seq_at: usize,
    pub time_ms: u64,
}
#[derive(Clone)]
pub struct Batch {
    pub expect: Vec<(u32, Vec<u8>, Version)>,
    pub accounts: Vec<(u32, String)>,
    pub commits: Vec<Commit>,
    pub meta: Vec<(u32, Vec<u8>, Option<Vec<u8>>)>,
    pub deletions: Vec<u32>,
    pub events: Vec<Event>,
}
#[derive(Clone)]
pub struct Record {
    pub cid: Cid,
    pub rev: Tid,
    pub bytes: Vec<u8>,
}
pub struct Listed {
    pub records: Vec<(Vec<u8>, Record)>,
    pub is_full: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gap {
    None,
    Lost,
    Forgotten,
}
pub struct Events {
    pub events: Vec<(Position, Arc<Vec<u8>>)>,
    pub gap: Gap,
    pub next: Position,
}
#[derive(Clone, Copy)]
pub struct Head {
    pub commit: Cid,
    pub rev: Tid,
    pub data: Cid,
}
#[derive(Clone, Copy)]
pub struct Ticket(u64);
pub struct Figures {
    pub durable: u64,
    pub end: u64,
    pub tail: usize,
}

#[derive(Clone, Default)]
struct Owner {
    did: String,
    head: Option<Head>,
    records: BTreeMap<Vec<u8>, Record>,
    /// With the rev of the commit that first had each.
    blocks: BTreeMap<[u8; 36], (Vec<u8>, u64)>,
    meta: BTreeMap<Vec<u8>, Vec<u8>>,
    touched: BTreeMap<Vec<u8>, u64>,
}

#[derive(Clone)]
struct Kept {
    position: Position,
    bytes: Arc<Vec<u8>>,
    time_ms: u64,
    account: u32,
}

struct Inner {
    owners: BTreeMap<u32, Arc<Owner>>,
    numbers: HashMap<String, u32>,
    events: Vec<Kept>,
    /// The last one that there ever was
    last: Option<Position>,
    /// The last one that was forgotten for its age
    forgotten: Position,
    next_number: u32,
    next_event: u64,
    version: u64,
    start: Position,
    /// The events that can't be read any more.
    lost: BTreeSet<Position>,
    cold: Arc<Mutex<HashSet<u32>>>,
    conflicts: u32,
    full: bool,
    /// The log's next file isn't there yet.
    not_yet: bool,
    tail: usize,
    /// Set by `standin_fills`.
    tail_bytes: Option<usize>,
    fences: u64,
    submits: u64,
    /// Accounts for which a repository comes as a whole, and how many ever began to
    loading: BTreeSet<u32>,
    loads: u64,
    fails_loads: AtomicBool,
    /// Of the last batch with a commit
    sent: Vec<Cid>,
    stays_cold: bool,
    cold_exports: bool,
    cold_events: bool,
    fails: Arc<AtomicBool>,
    lists: Arc<AtomicU64>,
    read_at_once: Arc<AtomicU64>,
    /// What is on disk while the sync is held.
    durable: Option<u64>,
    waiting: Vec<(u64, Done)>,
    /// Whether there have been events since.
    untold: bool,
}

type Done = Box<dyn FnOnce(io::Result<()>) + Send>;

/// A batch that the store took, and what it rests on without expecting it.
#[derive(Debug)]
pub struct Taken {
    /// The rows that it sets, by owner and key.
    pub written: BTreeSet<(u32, Vec<u8>)>,
    pub expected: BTreeSet<(u32, Vec<u8>)>,
    /// Its thread had read this row, or all rows that begin like this (`true`), and somebody may have changed them since.
    pub unexpected: BTreeSet<(u32, Vec<u8>, bool)>,
}

#[derive(Default)]
struct Watch {
    is_on: bool,
    /// As in `Taken::unexpected`
    looked: BTreeSet<(u32, Vec<u8>, bool)>,
    taken: Vec<Taken>,
}

thread_local! {
    static WATCH: RefCell<Watch> = RefCell::default();
}

/// Runs this, and says what its batches should have expected perhaps. What another one inside it does isn't in that.
pub fn standin_watch<T>(what: impl FnOnce() -> T) -> (T, Vec<Taken>) {
    let before = WATCH.replace(Watch { is_on: true, ..Watch::default() });
    let result = what();
    (result, WATCH.replace(before).taken)
}

/// What a test does in the middle of something, which isn't part of that.
fn meanwhile(what: Box<dyn FnOnce() + Send>) {
    let before = WATCH.take();
    what();
    WATCH.set(before);
}

fn look(owner: u32, key: &[u8], is_scan: bool) {
    WATCH.with_borrow_mut(|watch| {
        if watch.is_on {
            watch.looked.insert((owner, key.to_vec(), is_scan));
        }
    });
}

/// For a batch that the store has taken. The next one has to look for itself.
fn compare(expected: BTreeSet<(u32, Vec<u8>)>, written: BTreeSet<(u32, Vec<u8>)>) {
    WATCH.with_borrow_mut(|watch| {
        if watch.is_on {
            let unexpected = std::mem::take(&mut watch.looked).into_iter().filter(|(owner, key, _)| !expected.contains(&(*owner, key.clone()))).collect();
            watch.taken.push(Taken { written, expected, unexpected });
        }
    });
}

/// All that have it have the same one.
#[derive(Clone)]
pub struct Store(Arc<Shared>);

impl std::ops::Deref for Store {
    type Target = Shared;

    fn deref(&self) -> &Shared {
        &self.0
    }
}

pub struct Shared {
    inner: Mutex<Inner>,
    meanwhile: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    after_events: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// After how many views of which owner's rows it happens.
    after_view: Mutex<Option<(u32, u32, Box<dyn FnOnce() + Send>)>>,
    wakes: Mutex<Vec<Box<dyn Fn() + Send + Sync>>>,
    watches: Mutex<Vec<(Vec<Vec<u8>>, Arc<dyn Fn() + Send + Sync>)>>,
}

impl Store {
    pub fn open(_directory: &Path, _options: &Options) -> io::Result<Store> {
        Ok(Store::standin())
    }

    pub fn standin() -> Store {
        let mut owners = BTreeMap::new();
        owners.insert(0, Arc::new(Owner::default()));
        Store(Arc::new(Shared {
            inner: Mutex::new(Inner {
                owners,
                numbers: HashMap::new(),
                events: Vec::new(),
                last: None,
                forgotten: Position(0),
                next_number: 1,
                next_event: 1 << 32,
                version: 1,
                start: Position(1),
                lost: BTreeSet::new(),
                cold: Arc::new(Mutex::new(HashSet::new())),
                conflicts: 0,
                full: false,
                not_yet: false,
                tail: 0,
                tail_bytes: None,
                fences: 0,
                submits: 0,
                loading: BTreeSet::new(),
                loads: 0,
                fails_loads: AtomicBool::new(false),
                sent: Vec::new(),
                stays_cold: false,
                cold_exports: false,
                cold_events: false,
                fails: Arc::new(AtomicBool::new(false)),
                lists: Arc::new(AtomicU64::new(0)),
                read_at_once: Arc::new(AtomicU64::new(0)),
                durable: None,
                waiting: Vec::new(),
                untold: false,
            }),
            meanwhile: Mutex::new(None),
            after_events: Mutex::new(None),
            after_view: Mutex::new(None),
            wakes: Mutex::new(Vec::new()),
            watches: Mutex::new(Vec::new()),
        }))
    }

    /// Another store with the same rows and events. From here on each goes its own way.
    pub fn standin_copy(&self) -> Store {
        let copy = Store::standin();
        {
            let (inner, mut other) = (self.inner.lock().unwrap(), copy.inner.lock().unwrap());
            other.owners = inner.owners.clone();
            other.numbers = inner.numbers.clone();
            other.events = inner.events.clone();
            (other.last, other.forgotten) = (inner.last, inner.forgotten);
            (other.next_number, other.next_event, other.version) = (inner.next_number, inner.next_event, inner.version);
        }
        copy
    }

    /// Reads of this owner say Cold until somebody waits for one, also those by Views that are there already and may not wait.
    pub fn standin_cold(&self, owner: u32) {
        self.inner.lock().unwrap().cold.lock().unwrap().insert(owner);
    }

    /// The same, and whoever waits for the disk brings nothing into memory. A server's own threads look at owner 0 when they like. Until `keeps` is false.
    pub fn standin_keep_cold(&self, owner: u32, keeps: bool) {
        let mut inner = self.inner.lock().unwrap();
        inner.stays_cold = keeps;
        if keeps {
            inner.cold.lock().unwrap().insert(owner);
        } else {
            inner.cold.lock().unwrap().remove(&owner);
        }
    }

    pub fn standin_conflicts(&self, count: u32) {
        self.inner.lock().unwrap().conflicts = count;
    }

    pub fn standin_full(&self, full: bool) {
        self.inner.lock().unwrap().full = full;
    }

    /// The log's next file isn't there yet, and nothing fits into the last one.
    pub fn standin_not_yet(&self, not_yet: bool) {
        self.inner.lock().unwrap().not_yet = not_yet;
    }

    /// So much of each account's files has to be in memory, and of each that comes.
    pub fn standin_fences(&self, bytes: u64) {
        self.inner.lock().unwrap().fences = bytes;
    }

    pub fn most_fences(&self) -> u64 {
        128 << 20
    }

    /// So much waits for the housekeeper now, as far as `figures` says.
    pub fn standin_tail(&self, bytes: usize) {
        self.inner.lock().unwrap().tail = bytes;
    }

    /// From here on what comes waits for the housekeeper, who does nothing unless `standin_tail` says so. With twice as much as this nobody's batch is taken, as with
    /// `Options::tail_bytes` of the real store.
    pub fn standin_fills(&self, tail_bytes: usize) {
        self.inner.lock().unwrap().tail_bytes = Some(tail_bytes);
    }

    /// Every other piece of an export that starts from here on says Cold until somebody waits for it.
    pub fn standin_cold_exports(&self) {
        self.inner.lock().unwrap().cold_exports = true;
    }

    /// Happens once, before the next batch is looked at: whoever made it has read what was there before.
    pub fn standin_meanwhile(&self, what: Box<dyn FnOnce() + Send>) {
        *self.meanwhile.lock().unwrap() = Some(what);
    }

    /// Happens once, when the next read of events has its answer but hasn't given it yet.
    pub fn standin_after_events(&self, what: Box<dyn FnOnce() + Send>) {
        *self.after_events.lock().unwrap() = Some(what);
    }

    /// From here on all events are only on disk.
    pub fn standin_cold_events(&self) {
        self.inner.lock().unwrap().cold_events = true;
    }

    /// Whether all reads fail from here on, also by Views and exports that are there already.
    pub fn standin_fail(&self, fails: bool) {
        self.inner.lock().unwrap().fails.store(fails, Ordering::Relaxed);
    }

    /// Happens once, right after somebody got the `nth` view of the server's rows from now on, and goes on with it.
    pub fn standin_after_view(&self, nth: u32, what: Box<dyn FnOnce() + Send>) {
        self.standin_after_view_of(0, nth, what);
    }

    /// The same with the views of an account's rows.
    pub fn standin_after_view_of(&self, owner: u32, nth: u32, what: Box<dyn FnOnce() + Send>) {
        *self.after_view.lock().unwrap() = Some((owner, nth, what));
    }

    /// How many repositories began to come as a whole.
    pub fn standin_loads(&self) -> u64 {
        self.inner.lock().unwrap().loads
    }

    /// Whether the disk has no room for one that comes, whatever it says before that.
    pub fn standin_fail_loads(&self, fails: bool) {
        self.inner.lock().unwrap().fails_loads.store(fails, Ordering::Relaxed);
    }

    pub fn standin_submits(&self) -> u64 {
        self.inner.lock().unwrap().submits
    }

    /// The nodes and the records that the last commit brought, as often as they were in it.
    pub fn standin_sent(&self) -> Vec<Cid> {
        self.inner.lock().unwrap().sent.clone()
    }

    /// What is submitted from here on isn't durable before `standin_sync`.
    pub fn standin_hold(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.durable = Some(inner.version);
    }

    /// How many wait for the sync.
    pub fn standin_waiting(&self) -> usize {
        self.inner.lock().unwrap().waiting.len()
    }

    /// All that was submitted is durable now, and nothing is held any more.
    pub fn standin_sync(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.durable = None;
        let waiting = std::mem::take(&mut inner.waiting);
        let has_events = std::mem::take(&mut inner.untold);
        drop(inner);
        for (_, done) in waiting {
            done(Ok(()));
        }
        if has_events {
            self.tell();
        }
    }

    /// How often a view was asked for a list of records.
    pub fn standin_lists(&self) -> u64 {
        self.inner.lock().unwrap().lists.load(Ordering::Relaxed)
    }

    /// How many bytes of blocks were read by Views that may not wait, as an event loop's.
    pub fn standin_read_at_once(&self) -> u64 {
        self.inner.lock().unwrap().read_at_once.load(Ordering::Relaxed)
    }

    /// For a store in which nothing has happened: its log begins there.
    pub fn standin_start(&self, start: Position) {
        let mut inner = self.inner.lock().unwrap();
        (inner.next_event, inner.start) = (start.0 + 1, start);
    }

    /// Drops all events up to this one, as the store does with those that are too old.
    pub fn standin_forget(&self, last: Position) {
        let mut inner = self.inner.lock().unwrap();
        let gone = inner.events.iter().take_while(|event| event.position <= last).count();
        if let Some(event) = inner.events.drain(..gone).last() {
            inner.forgotten = event.position;
        }
    }

    /// From here on this event can't be read any more, and the store passes over it.
    pub fn standin_lose(&self, event: Position) {
        self.inner.lock().unwrap().lost.insert(event);
    }

    /// So much time goes by for the events, and the store forgets those that are older than `keep_ms`.
    pub fn standin_pass(&self, by_ms: u64, keep_ms: u64) {
        self.standin_age(by_ms);
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64 - keep_ms;
        let last = self.inner.lock().unwrap().events.iter().take_while(|event| event.time_ms < since).last().map(|event| event.position);
        if let Some(last) = last {
            self.standin_forget(last);
        }
    }

    pub fn standin_age(&self, by_ms: u64) {
        for event in &mut self.inner.lock().unwrap().events {
            event.time_ms -= by_ms;
        }
    }

    /// What `standin_meanwhile` was given.
    fn standin_before(&self) {
        let what = self.meanwhile.lock().unwrap().take();
        if let Some(what) = what {
            meanwhile(what);
        }
    }

    pub fn submit(&self, batch: Batch) -> Result<Ticket, SubmitError> {
        self.standin_before();
        let expected = batch.expect.iter().map(|row| (row.0, row.1.clone())).collect();
        let written = batch.meta.iter().map(|row| (row.0, row.1.clone())).collect();
        let called = self.watching(&batch);
        let result = self.submit_now(batch);
        if result.is_ok() {
            for wake in called {
                (*wake)();
            }
        }
        match result {
            Ok(_) => compare(expected, written),
            // It begins anew, and reads all of it again.
            Err(_) => WATCH.with_borrow_mut(|watch| watch.looked.clear()),
        }
        result
    }

    /// Who waits for a row of the server's own that this batch writes.
    fn watching(&self, batch: &Batch) -> Vec<Arc<dyn Fn() + Send + Sync>> {
        let is_called = |beginning: &Vec<u8>| batch.meta.iter().any(|row| row.0 == 0 && row.2.is_some() && row.1.starts_with(beginning));
        self.watches.lock().unwrap().iter().filter(|(beginnings, _)| beginnings.iter().any(is_called)).map(|(_, wake)| wake.clone()).collect()
    }

    fn submit_now(&self, batch: Batch) -> Result<Ticket, SubmitError> {
        let mut inner = self.inner.lock().unwrap();
        inner.submits += 1;
        if inner.full || inner.tail_bytes.is_some_and(|most| inner.tail / 2 > most) {
            return Err(SubmitError::Full);
        }
        if inner.not_yet {
            return Err(SubmitError::NotYet);
        }
        // The real store never says it of a batch that expects nothing and only sets the server's own rows: those of an account
        // may come after its end.
        let can_conflict = !batch.expect.is_empty()
            || !batch.accounts.is_empty()
            || !batch.commits.is_empty()
            || !batch.deletions.is_empty()
            || batch.meta.iter().any(|row| row.0 != 0)
            || batch.events.iter().any(|event| event.account != 0);
        if inner.conflicts > 0 && can_conflict {
            inner.conflicts -= 1;
            return Err(SubmitError::Conflict);
        }
        for (owner, key, version) in &batch.expect {
            let Some(owner) = inner.owners.get(owner) else { return Err(SubmitError::Conflict) };
            if owner.touched.get(key).is_some_and(|at| *at > version.0) {
                return Err(SubmitError::Conflict);
            }
        }
        let is_key = |key: &Vec<u8>| key.len() <= 1024;
        let changes = batch.commits.iter().flat_map(|commit| &commit.changes);
        if !batch.meta.iter().all(|row| is_key(&row.1)) || !changes.into_iter().all(|change| is_key(&change.key)) {
            return Err(SubmitError::Malformed);
        }
        for (number, did) in &batch.accounts {
            if inner.numbers.contains_key(did) || inner.owners.contains_key(number) {
                return Err(SubmitError::Conflict);
            }
        }
        let is_known = |number: &u32| inner.owners.contains_key(number) || batch.accounts.iter().any(|a| a.0 == *number);
        for commit in &batch.commits {
            if !is_known(&commit.account) {
                return Err(SubmitError::Conflict);
            }
            let head = inner.owners.get(&commit.account).and_then(|owner| owner.head);
            if head.map(|head| head.commit) != commit.prev {
                return Err(SubmitError::Conflict);
            }
            if head.is_some_and(|head| head.rev >= commit.rev) || Cid::of(cbor::Codec::DagCbor, &commit.commit_block) != commit.cid {
                return Err(SubmitError::Malformed);
            }
        }
        for (owner, _, _) in &batch.meta {
            if !is_known(owner) {
                return Err(SubmitError::Conflict);
            }
        }
        if batch.deletions.iter().any(|number| !inner.owners.contains_key(number)) {
            return Err(SubmitError::Conflict);
        }
        for event in &batch.events {
            if event.account != 0 && !is_known(&event.account) {
                return Err(SubmitError::Conflict);
            }
            if event.seq_at < 1 || event.seq_at + 8 > event.bytes.len() || event.bytes[event.seq_at - 1] != 0x1b {
                return Err(SubmitError::Malformed);
            }
        }

        if inner.tail_bytes.is_some() {
            let nodes = batch.commits.iter().flat_map(|commit| &commit.new_nodes).map(|node| node.1.len());
            let changes = batch.commits.iter().flat_map(|commit| &commit.changes);
            let records = changes.map(|change| change.key.len() + change.record.as_ref().map_or(0, |record| record.1.len()));
            inner.tail += nodes.chain(records).sum::<usize>();
        }
        inner.version += 1;
        let version = inner.version;
        for (number, did) in batch.accounts {
            inner.numbers.insert(did.clone(), number);
            inner.owners.insert(number, Arc::new(Owner { did, ..Owner::default() }));
        }
        for commit in &batch.commits {
            let records = commit.changes.iter().filter_map(|change| change.record.as_ref()).map(|record| record.0);
            inner.sent = commit.new_nodes.iter().map(|node| node.0).chain(records).collect();
        }
        for commit in batch.commits {
            let owner = Arc::make_mut(inner.owners.get_mut(&commit.account).unwrap());
            let rev = commit.rev.as_u64();
            if let Some(head) = owner.head {
                owner.blocks.remove(&head.commit.to_bytes());
            }
            for (cid, bytes) in commit.new_nodes {
                owner.blocks.entry(cid.to_bytes()).or_insert((bytes, rev));
            }
            for change in commit.changes {
                let old = match change.record {
                    Some((cid, bytes)) => {
                        owner.blocks.entry(cid.to_bytes()).or_insert((bytes.clone(), rev));
                        owner.records.insert(change.key, Record { cid, rev: commit.rev, bytes })
                    }
                    None => owner.records.remove(&change.key),
                };
                if let Some(old) = old
                    && !owner.records.values().any(|record| record.cid == old.cid)
                {
                    owner.blocks.remove(&old.cid.to_bytes());
                }
            }
            owner.blocks.insert(commit.cid.to_bytes(), (commit.commit_block, rev));
            owner.head = Some(Head { commit: commit.cid, rev: commit.rev, data: commit.data });
        }
        for (owner, key, value) in batch.meta {
            let owner = Arc::make_mut(inner.owners.get_mut(&owner).unwrap());
            owner.touched.insert(key.clone(), version);
            match value {
                Some(value) => owner.meta.insert(key, value),
                None => owner.meta.remove(&key),
            };
        }
        for number in batch.deletions {
            if let Some(owner) = inner.owners.remove(&number) {
                inner.numbers.remove(&owner.did);
            }
            inner.events.retain(|event| event.account != number);
        }
        let has_events = !batch.events.is_empty();
        for mut event in batch.events {
            let position = inner.next_event;
            inner.next_event += 1;
            event.bytes[event.seq_at..event.seq_at + 8].copy_from_slice(&position.to_be_bytes());
            inner.last = Some(Position(position));
            inner.events.push(Kept {
                position: Position(position),
                bytes: Arc::new(event.bytes),
                time_ms: event.time_ms,
                account: event.account,
            });
        }
        let is_held = inner.durable.is_some();
        inner.untold |= has_events && is_held;
        drop(inner);
        if has_events && !is_held {
            self.tell();
        }
        Ok(Ticket(version))
    }

    /// There are events, and they are durable.
    fn tell(&self) {
        for wake in self.wakes.lock().unwrap().iter() {
            wake();
        }
    }

    pub fn when_durable(&self, ticket: Ticket, done: Done) {
        let mut inner = self.inner.lock().unwrap();
        if inner.durable.is_some_and(|durable| ticket.0 > durable) {
            inner.waiting.push((ticket.0, done));
            return;
        }
        drop(inner);
        done(Ok(()));
    }

    pub fn now(&self) -> Ticket {
        Ticket(self.inner.lock().unwrap().version)
    }

    pub fn figures(&self) -> Figures {
        let inner = self.inner.lock().unwrap();
        Figures { durable: inner.durable.unwrap_or(inner.version), end: inner.version, tail: inner.tail }
    }

    pub fn close(&self) -> io::Result<()> {
        Ok(())
    }

    pub fn on_events(&self, wake: Box<dyn Fn() + Send + Sync>) {
        self.wakes.lock().unwrap().push(wake);
    }

    pub fn on_rows(&self, beginnings: &[&[u8]], wake: Box<dyn Fn() + Send + Sync>) {
        let beginnings = beginnings.iter().map(|beginning| beginning.to_vec()).collect();
        self.watches.lock().unwrap().push((beginnings, Arc::from(wake)));
    }

    pub fn reserve_account(&self) -> u32 {
        let mut inner = self.inner.lock().unwrap();
        inner.next_number += 1;
        inner.next_number - 1
    }

    pub fn account(&self, did: &str) -> Option<u32> {
        self.inner.lock().unwrap().numbers.get(did).copied()
    }

    pub fn accounts_after(&self, account: Option<u32>, limit: usize) -> Vec<(u32, String)> {
        let first = account.unwrap_or(0).saturating_add(1);
        let inner = self.inner.lock().unwrap();
        inner.owners.range(first..).take(limit).map(|(number, owner)| (*number, owner.did.clone())).collect()
    }

    pub fn view_of(&self, did: &str, reads: Reads) -> Option<(u32, View)> {
        let number = self.account(did)?;
        Some((number, self.view(number, reads)?))
    }

    pub fn view(&self, owner: u32, reads: Reads) -> Option<View> {
        let view = self.view_now(owner, reads);
        let mut after = self.after_view.lock().unwrap();
        if after.as_ref().is_some_and(|after| after.0 == owner)
            && let Some((_, left, what)) = after.take()
        {
            if left > 1 {
                *after = Some((owner, left - 1, what));
            } else {
                drop(after);
                meanwhile(what);
            }
        }
        view
    }

    fn view_now(&self, owner: u32, reads: Reads) -> Option<View> {
        let inner = self.inner.lock().unwrap();
        let version = Version(inner.version);
        let data = inner.owners.get(&owner)?.clone();
        if reads == Reads::Wait && !inner.stays_cold {
            inner.cold.lock().unwrap().remove(&owner);
        }
        let (cold, fails, lists) = (inner.cold.clone(), inner.fails.clone(), inner.lists.clone());
        Some(View { owner, data, version, reads, cold, has_cold_exports: inner.cold_exports, fails, lists, read_at_once: inner.read_at_once.clone(), fences: inner.fences })
    }

    pub fn events_after(
        &self,
        position: Position,
        max_bytes: usize,
        reads: Reads,
    ) -> Result<Events, ReadError> {
        let found = self.read_events(position, max_bytes, reads);
        let what = self.after_events.lock().unwrap().take();
        if let Some(what) = what {
            what();
        }
        found
    }

    fn read_events(&self, position: Position, max_bytes: usize, reads: Reads) -> Result<Events, ReadError> {
        let inner = self.inner.lock().unwrap();
        let has_more = inner.events.last().is_some_and(|event| event.position > position);
        if inner.cold_events && has_more && reads == Reads::Cached {
            return Err(ReadError::Cold);
        }
        if inner.fails.load(Ordering::Relaxed) {
            return Err(ReadError::Failed);
        }
        let mut found = Vec::new();
        let mut size = 0;
        let mut lost = None;
        for event in &inner.events {
            if event.position > position && inner.lost.contains(&event.position) {
                // They are only ever in front of an answer.
                if !found.is_empty() {
                    break;
                }
                lost = Some(event.position);
            } else if event.position > position {
                size += event.bytes.len();
                if size > max_bytes && !found.is_empty() {
                    break;
                }
                found.push((event.position, event.bytes.clone()));
            }
        }
        let next = found.last().map(|event| event.0).or(lost).unwrap_or(position.max(inner.forgotten));
        let gap = if position < inner.forgotten {
            Gap::Forgotten
        } else if lost.is_some() {
            Gap::Lost
        } else {
            Gap::None
        };
        Ok(Events { events: found, gap, next })
    }

    pub fn log_start(&self) -> Position {
        self.inner.lock().unwrap().start
    }

    pub fn last_event(&self) -> Option<Position> {
        // Also one that is gone by now
        self.inner.lock().unwrap().last
    }

    pub fn first_event_since(&self, time_ms: u64) -> Option<Position> {
        let inner = self.inner.lock().unwrap();
        inner.events.iter().find(|event| event.time_ms >= time_ms).map(|event| event.position)
    }
}

#[derive(Clone)]
pub struct View {
    owner: u32,
    data: Arc<Owner>,
    version: Version,
    reads: Reads,
    cold: Arc<Mutex<HashSet<u32>>>,
    has_cold_exports: bool,
    fails: Arc<AtomicBool>,
    lists: Arc<AtomicU64>,
    read_at_once: Arc<AtomicU64>,
    fences: u64,
}

pub struct ViewBlocks<'a>(&'a View);

impl mst::Blocks for ViewBlocks<'_> {
    fn get(&self, cid: &Cid) -> Result<Vec<u8>, mst::BlockError> {
        match self.0.block(cid) {
            Ok(Some(bytes)) => Ok(bytes),
            Ok(None) => Err(mst::BlockError::Missing),
            Err(ReadError::Cold) => Err(mst::BlockError::Cold),
            Err(ReadError::Failed) => Err(mst::BlockError::Failed),
        }
    }
}

/// For a walk that goes through all of the tree. It has the state of its time, and may be `Cold` as any other read.
pub struct Nodes(View);

impl Nodes {
    pub fn view(&self) -> &View {
        &self.0
    }
}

impl mst::Blocks for Nodes {
    fn get(&self, cid: &Cid) -> Result<Vec<u8>, mst::BlockError> {
        self.0.blocks().get(cid)
    }
}

impl View {
    fn warm(&self) -> Result<(), ReadError> {
        if self.fails.load(Ordering::Relaxed) {
            return Err(ReadError::Failed);
        }
        if self.reads == Reads::Cached && self.cold.lock().unwrap().contains(&self.owner) { Err(ReadError::Cold) } else { Ok(()) }
    }

    /// Each block and each row with about what the real store has beside it
    pub fn size(&self) -> Result<u64, ReadError> {
        self.warm()?;
        let records = self.data.records.iter().map(|(key, record)| key.len() + record.bytes.len() + 110).sum::<usize>();
        let rows = self.data.meta.iter().map(|(key, value)| key.len() + value.len() + 34).sum::<usize>();
        Ok((records + rows) as u64)
    }

    pub fn fences(&self) -> Result<u64, ReadError> {
        self.warm()?;
        Ok(self.fences)
    }

    pub fn version(&self) -> Version {
        self.version
    }

    pub fn head(&self) -> Option<Head> {
        self.data.head
    }

    pub fn records(&self, keys: &[&[u8]], bytes: usize) -> Result<Vec<Option<Record>>, ReadError> {
        let (mut records, mut size) = (Vec::new(), 0);
        for key in keys {
            let record = self.record(key)?;
            size += record.as_ref().map_or(0, |record| record.bytes.len());
            if size > bytes && !records.is_empty() {
                break;
            }
            records.push(record);
        }
        Ok(records)
    }

    pub fn record(&self, key: &[u8]) -> Result<Option<Record>, ReadError> {
        self.warm()?;
        Ok(self.data.records.get(key).cloned())
    }

    pub fn list(
        &self,
        prefix: &[u8],
        after: Option<&[u8]>,
        limit: usize,
        bytes: usize,
        reverse: bool,
    ) -> Result<Listed, ReadError> {
        self.warm()?;
        self.lists.fetch_add(1, Ordering::Relaxed);
        let mut under: Vec<_> = self.data.records.iter().filter(|(key, _)| key.starts_with(prefix)).collect();
        if reverse {
            under.reverse();
        }
        let is_next = |key: &[u8]| after.is_none_or(|after| if reverse { key < after } else { key > after });
        let mut found = Listed { records: Vec::new(), is_full: limit == 0 };
        let mut left = bytes;
        for (key, record) in under.into_iter().filter(|(key, _)| is_next(key)) {
            if found.is_full {
                break;
            }
            left = left.saturating_sub(record.bytes.len());
            found.records.push((key.clone(), record.clone()));
            found.is_full = left == 0 || found.records.len() == limit;
        }
        Ok(found)
    }

    pub fn has_block(&self, cid: &Cid) -> Result<bool, ReadError> {
        self.warm()?;
        Ok(self.data.blocks.contains_key(&cid.to_bytes()))
    }

    pub fn block(&self, cid: &Cid) -> Result<Option<Vec<u8>>, ReadError> {
        self.warm()?;
        let block = self.data.blocks.get(&cid.to_bytes()).map(|block| block.0.clone());
        if self.reads == Reads::Cached {
            self.read_at_once.fetch_add(block.as_ref().map_or(0, |it| it.len() as u64), Ordering::Relaxed);
        }
        Ok(block)
    }

    pub fn blocks(&self) -> ViewBlocks<'_> {
        ViewBlocks(self)
    }

    pub fn nodes(&self) -> Nodes {
        Nodes(self.clone())
    }

    pub fn export(&self, since: Option<Tid>) -> Export {
Export { data: self.data.clone(), since: since.map(Tid::as_u64), left: None, has_cold: self.has_cold_exports, fails: self.fails.clone(), pieces: 0 }
    }

    pub fn meta(&self, key: &[u8]) -> Result<Option<Vec<u8>>, ReadError> {
        self.warm()?;
        look(self.owner, key, false);
        Ok(self.data.meta.get(key).cloned())
    }

    pub fn scan_meta(
        &self,
        prefix: &[u8],
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>, ReadError> {
        self.warm()?;
        look(self.owner, prefix, true);
        let under = self.data.meta.iter().filter(|(key, _)| key.starts_with(prefix));
        let after = under.filter(|(key, _)| after.is_none_or(|after| key.as_slice() > after));
        Ok(after.take(limit).map(|(key, value)| (key.clone(), value.clone())).collect())
    }

    pub fn scan_rows(&self, prefix: &[u8], after: Option<&[u8]>, limit: usize, bytes: usize, reverse: bool) -> Result<(Vec<(Vec<u8>, Vec<u8>)>, bool), ReadError> {
        self.warm()?;
        look(self.owner, prefix, true);
        let mut under: Vec<(Vec<u8>, Vec<u8>)> = self.data.meta.iter().filter(|(key, _)| key.starts_with(prefix)).map(|(key, value)| (key.clone(), value.clone())).collect();
        if reverse {
            under.reverse();
        }
        under.retain(|(key, _)| after.is_none_or(|after| if reverse { key.as_slice() < after } else { key.as_slice() > after }));
        let (mut rows, mut left) = (Vec::new(), bytes);
        for row in under {
            if rows.len() >= limit {
                break;
            }
            left = left.saturating_sub(row.1.len());
            rows.push(row);
            if left == 0 {
                return Ok((rows, true));
            }
        }
        let is_full = rows.len() >= limit;
        Ok((rows, is_full))
    }
}

pub struct Export {
    data: Arc<Owner>,
    since: Option<u64>,
    /// The blocks that are still to come, the next one last.
    left: Option<Vec<[u8; 36]>>,
    has_cold: bool,
    fails: Arc<AtomicBool>,
    pieces: u32,
}

impl Export {
    pub fn next(&mut self, room: usize, reads: Reads) -> Result<Option<Vec<u8>>, ReadError> {
        let Some(head) = self.data.head else { return Ok(None) };
        if self.has_cold && self.pieces % 2 == 1 && reads == Reads::Cached {
            return Err(ReadError::Cold);
        }
        if self.fails.load(Ordering::Relaxed) {
            return Err(ReadError::Failed);
        }
        self.pieces += 1;
        let mut out = Vec::new();
        if self.left.is_none() {
            car::write_header(&head.commit, &mut out);
            let commit = head.commit.to_bytes();
            // Nodes that no commit has any more are still in `blocks`, so walk from the root.
            let mut keep = HashSet::new();
            self.reach(&head.data, &mut keep);
            let blocks = self.data.blocks.iter().rev();
            let kept = blocks.filter(|(cid, (_, rev))| {
                **cid != commit && keep.contains(*cid) && self.since.is_none_or(|since| *rev > since)
            });
            let mut left: Vec<[u8; 36]> = kept.map(|(cid, _)| *cid).collect();
            left.push(commit);
            self.left = Some(left);
        }
        while out.len() < room.max(1)
            && let Some(cid) = self.left.as_mut().unwrap().pop()
        {
            car::write_block(&Cid::from_bytes(&cid).unwrap(), &self.data.blocks[&cid].0, &mut out);
        }
        Ok(if out.is_empty() { None } else { Some(out) })
    }

    pub fn held(&self) -> usize {
        self.left.as_ref().map_or(0, |left| left.len() * 36)
    }

    fn reach(&self, node: &Cid, keep: &mut HashSet<[u8; 36]>) {
        keep.insert(node.to_bytes());
        let bytes = &self.data.blocks[&node.to_bytes()].0;
        let node = cbor::decode(bytes, &cbor::Limits::RECORD).unwrap_or_else(|_| panic!("a node"));
        if let Some(cbor::Value::Link(left)) = node.get("l") {
            self.reach(left, keep);
        }
        if let Some(cbor::Value::Array(entries)) = node.get("e") {
            for entry in entries {
                if let Some(cbor::Value::Link(value)) = entry.get("v") {
                    keep.insert(value.to_bytes());
                }
                if let Some(cbor::Value::Link(right)) = entry.get("t") {
                    self.reach(right, keep);
                }
            }
        }
    }
}
