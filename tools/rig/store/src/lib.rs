//! A TEST TOOL AND NOT A STORE: the interface of crates/store over maps in memory. Everything is lost when the process ends.
//!
//! `Store::open` refuses unless $DIAMONDBACK_MODEL_STORE starts with `memory`. Switches may follow, as in `memory,cold=0.2,seed=7`:
//!
//!     cold=P       each read with `Reads::Cached` says Cold with probability P
//!     conflict=P   each submit is refused with Conflict with probability P, as if someone else had come first
//!     sync_ms=N    how long a sync takes (default 1)
//!     fail_at=N    the Nth sync fails, and the store is closed from then on
//!     seed=N       for the two dice (default 1)
//!
//! The real store has to answer as this one does, so this one is written to be read and not to be fast: a batch is applied to a copy of the
//! state, which then takes its place or is thrown away, and each commit walks its whole tree. What it does is what docs/INTERFACES.md says and
//! crates/store/DESIGN.md, "Where INTERFACES.md leaves a choice". tools/rig/tests/tests/store.rs tests both on any store.
//!
//! It is stricter in one thing. The store takes on trust that a CID is the digest of its bytes, that the changes of a commit are those of its tree, and
//! that the commit block says what the commit says. This checks it, answers Malformed if it isn't so, and says why on stderr: it is a mistake of
//! crates/repo or crates/server, and here is the place to find it.

mod dice;
mod load;
mod owner;
mod sync;
mod view;

pub use load::{Load, Old, Refused};
pub use view::{Export, Nodes, View, ViewBlocks};

use cbor::{Cid, Codec};
use dice::Dice;
use owner::Owner;
use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};
use sync::{Event as Kept, Shared};
use syntax::Tid;

/// Of the real store's options, those that a caller sets. This store forgets no event, however old, and has no files to write, so they change nothing here.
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
// The derives are those of crates/store/src/types.rt, so that nobody relies on more.

/// The end of what a view could see.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Version(u64);
/// The end of a batch in the log that there would be.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Ticket(u64);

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
#[derive(Clone, PartialEq)]
pub struct Record {
    pub cid: Cid,
    pub rev: Tid,
    pub bytes: Vec<u8>,
}
/// What is missing in front of the first event that somebody gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gap {
    None,
    Lost,
    Forgotten,
}
/// What `events_after` gives.
pub struct Events {
    pub events: Vec<(Position, Arc<Vec<u8>>)>,
    pub gap: Gap,
    pub next: Position,
}
/// What `View::list` gives. `is_full`: it ended because of a limit, so there may be more.
pub struct Listed {
    pub records: Vec<(Vec<u8>, Record)>,
    pub is_full: bool,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Head {
    pub commit: Cid,
    pub rev: Tid,
    pub data: Cid,
}
/// What `Store::figures` gives. `tail` is what the store still has to write from its log into the accounts' files.
pub struct Figures {
    pub durable: u64,
    pub end: u64,
    pub tail: usize,
}

const LARGEST_BATCH: usize = 32 << 20;
const LONGEST_KEY: usize = 1024;

/// What a batch changes, and all of it is copied for each. The copy is shallow: owners are shared until one is written to.
#[derive(Clone)]
struct Contents {
    owners: BTreeMap<u32, Arc<Owner>>,
    numbers: BTreeMap<String, u32>,
    /// In the order of their positions, without those that a deletion has hidden.
    events: Vec<Arc<Kept>>,
}

pub struct Store {
    shared: Arc<Shared>,
    /// Until somebody closes the store.
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Store {
    pub fn open(_directory: &Path, _options: &Options) -> io::Result<Store> {
        let settings = std::env::var("DIAMONDBACK_MODEL_STORE").unwrap_or_default();
        let Some(switches) = settings.strip_prefix("memory") else {
            return Err(io::Error::other(
                "this program was built with tools/rig/store, a test tool that keeps everything in memory and loses it. \
                 Set DIAMONDBACK_MODEL_STORE=memory if that is what you want",
            ));
        };
        let store = Store::with(switches.trim_start_matches(','))?;
        eprintln!("TEST STORE: in memory only, {settings}. Everything is lost when this process ends");
        Ok(store)
    }

    /// For tests of the model itself: the switches as they stand behind `memory,`.
    pub fn with(switches: &str) -> io::Result<Store> {
        let (dice, timing) = dice::read(switches)?;
        let shared = Arc::new(Shared::new(dice, timing));
        let there = shared.clone();
        let thread = std::thread::Builder::new().name("model-sync".to_string()).spawn(move || there.sync())?;
        Ok(Store { shared, thread: Mutex::new(Some(thread)) })
    }

    pub fn submit(&self, batch: Batch) -> Result<Ticket, SubmitError> {
        self.shared.submit(batch, LARGEST_BATCH, |_, _| Ok(()))
    }

    /// Here and now if there is nothing to wait for, and else on the sync thread.
    pub fn when_durable(&self, ticket: Ticket, done: Box<dyn FnOnce(io::Result<()>) + Send>) {
        let mut state = self.shared.state.lock().unwrap();
        let is_durable = ticket.0 <= state.durable;
        if is_durable || state.has_ended {
            drop(state);
            return done(if is_durable { Ok(()) } else { Err(sync::failed()) });
        }
        state.waiting.push((ticket.0, done));
        self.shared.work.notify_one();
    }

    /// The ticket of everything that was submitted so far.
    pub fn now(&self) -> Ticket {
        Ticket(self.shared.state.lock().unwrap().end)
    }

    pub fn most_fences(&self) -> u64 {
        128 << 20
    }

    /// It has no files, so nothing is ever left to be written to them.
    pub fn figures(&self) -> Figures {
        let state = self.shared.state.lock().unwrap();
        Figures { durable: state.durable, end: state.end, tail: 0 }
    }

    /// Reads go on after it, from memory. Closing it again gives the same answer.
    pub fn close(&self) -> io::Result<()> {
        // Whoever comes second waits for the first.
        let mut thread = self.thread.lock().unwrap();
        self.shared.state.lock().unwrap().is_closed = true;
        self.shared.work.notify_one();
        if let Some(thread) = thread.take() {
            thread.join().map_err(|_| io::Error::other("a callback panicked on the sync thread"))?;
        }
        let state = self.shared.state.lock().unwrap();
        if state.durable == state.end { Ok(()) } else { Err(sync::failed()) }
    }

    pub fn on_events(&self, wake: Box<dyn Fn() + Send + Sync>) {
        self.shared.wakes.lock().unwrap().push(Arc::from(wake));
    }

    pub fn on_rows(&self, beginnings: &[&[u8]], wake: Box<dyn Fn() + Send + Sync>) {
        let beginnings = beginnings.iter().map(|beginning| beginning.to_vec()).collect();
        self.shared.watches.lock().unwrap().push((beginnings, Arc::from(wake)));
    }

    pub fn reserve_account(&self) -> u32 {
        let mut state = self.shared.state.lock().unwrap();
        state.next_account += 1;
        state.next_account - 1
    }

    pub fn account(&self, did: &str) -> Option<u32> {
        self.shared.state.lock().unwrap().contents.numbers.get(did).copied()
    }

    /// In the order of their numbers.
    pub fn accounts_after(&self, account: Option<u32>, limit: usize) -> Vec<(u32, String)> {
        let first = account.unwrap_or(0).saturating_add(1);
        let state = self.shared.state.lock().unwrap();
        state.contents.owners.range(first..).take(limit).map(|(number, owner)| (*number, owner.did.clone())).collect()
    }

    pub fn view(&self, owner: u32, reads: Reads) -> Option<View> {
        let state = self.shared.state.lock().unwrap();
        let owner = state.contents.owners.get(&owner)?.clone();
        Some(View::new(owner, Version(state.end), reads, self.shared.dice.clone()))
    }

    pub fn view_of(&self, did: &str, reads: Reads) -> Option<(u32, View)> {
        let number = self.account(did)?;
        Some((number, self.view(number, reads)?))
    }

    /// Those behind `position`, as many as fit in `max_bytes`, but at least one if there is any. Nothing is ever forgotten here, so there is no gap.
    /// The real store hides a deleted account's events once the deletion is durable. Here they are gone as soon as it is submitted.
    pub fn events_after(
        &self,
        position: Position,
        max_bytes: usize,
        reads: Reads,
    ) -> Result<Events, ReadError> {
        self.shared.dice.read(reads)?;
        let state = self.shared.state.lock().unwrap();
        let (mut found, mut size) = (Vec::new(), 0);
        for event in &state.contents.events {
            if event.position <= position.0 || event.position >= state.durable {
                continue;
            }
            size += event.bytes.len();
            if size > max_bytes && !found.is_empty() {
                break;
            }
            found.push((Position(event.position), event.bytes.clone()));
        }
        let next = found.last().map_or(position, |event| event.0);
        Ok(Events { events: found, gap: Gap::None, next })
    }

    /// Also if that event is hidden now because its account was deleted: a consumer may have seen it, and its cursor isn't in the future.
    pub fn last_event(&self) -> Option<Position> {
        self.shared.state.lock().unwrap().last_durable_event.map(Position)
    }

    /// This store doesn't tell a cursor from an earlier life of the host apart.
    pub fn log_start(&self) -> Position {
        Position(0)
    }

    pub fn first_event_since(&self, time_ms: u64) -> Option<Position> {
        let state = self.shared.state.lock().unwrap();
        let mut durable = state.contents.events.iter().filter(|event| event.position < state.durable);
        durable.find(|event| event.time_ms >= time_ms).map(|event| Position(event.position))
    }
}

impl Shared {
    /// `last`: what is found out about the batch only now that nobody else can come before it.
    fn submit<E: From<SubmitError>>(&self, mut batch: Batch, most: usize, last: impl FnOnce(&Contents, &mut Batch) -> Result<(), E>) -> Result<Ticket, E> {
        let called = self.watching(&batch);
        let mut state = self.state.lock().unwrap();
        if state.is_closed {
            return Err(SubmitError::Closed.into());
        }
        last(&state.contents, &mut batch)?;
        check_shape(&batch, most)?;
        check_accounts(&batch, state.next_account)?;
        if self.dice.conflict() {
            return Err(SubmitError::Conflict.into());
        }
        let ticket = self.apply(&mut state, batch)?;
        drop(state);
        for wake in called {
            (*wake)();
        }
        Ok(ticket)
    }

    /// Who waits for a row of the server's own that this batch writes.
    fn watching(&self, batch: &Batch) -> Vec<Arc<dyn Fn() + Send + Sync>> {
        let is_called = |beginning: &Vec<u8>| batch.meta.iter().any(|row| row.0 == 0 && row.2.is_some() && row.1.starts_with(beginning));
        self.watches.lock().unwrap().iter().filter(|(beginnings, _)| beginnings.iter().any(is_called)).map(|(_, wake)| wake.clone()).collect()
    }

    fn apply(&self, state: &mut sync::State, batch: Batch) -> Result<Ticket, SubmitError> {
        let mut next = state.contents.clone();
        let start = state.end;

        for (number, key, version) in &batch.expect {
            let owner = next.owners.get(number).ok_or(SubmitError::Conflict)?;
            if owner.written.get(key).is_some_and(|at| *at > version.0) {
                return Err(SubmitError::Conflict);
            }
        }
        for (number, did) in batch.accounts {
            if next.owners.contains_key(&number) || next.numbers.contains_key(&did) {
                return Err(SubmitError::Conflict);
            }
            next.numbers.insert(did.clone(), number);
            next.owners.insert(number, Arc::new(Owner::new(did)));
        }
        // Positions behind the batch's start, so that a row which this batch writes is newer than all views that there are.
        let end = (start + 4096 + batch.events.iter().map(|event| 64 + event.bytes.len() as u64).sum::<u64>()).next_multiple_of(4096);
        for commit in batch.commits {
            let owner = next.owners.get_mut(&commit.account).ok_or(SubmitError::Conflict)?;
            if owner.head.map(|head| head.0) != commit.prev {
                return Err(SubmitError::Conflict);
            }
            if let Err(reason) = Arc::make_mut(owner).commit(commit) {
                return refuse(&reason);
            }
        }
        for (number, key, value) in batch.meta {
            let owner = Arc::make_mut(next.owners.get_mut(&number).ok_or(SubmitError::Conflict)?);
            owner.written.insert(key.clone(), end);
            match value {
                Some(value) => owner.rows.insert(key, value),
                None => owner.rows.remove(&key),
            };
        }
        for event in &batch.events {
            if event.account != 0 && !next.owners.contains_key(&event.account) {
                return Err(SubmitError::Conflict);
            }
        }
        for number in batch.deletions {
            let owner = next.owners.remove(&number).ok_or(SubmitError::Conflict)?;
            next.numbers.remove(&owner.did);
            next.events.retain(|event| event.account != number);
        }
        let mut position = start;
        for mut event in batch.events {
            position += 64;
            event.bytes[event.seq_at..event.seq_at + 8].copy_from_slice(&position.to_be_bytes());
            let length = event.bytes.len() as u64;
            let kept = Kept { position, account: event.account, time_ms: event.time_ms, bytes: Arc::new(event.bytes) };
            next.events.push(Arc::new(kept));
            position += length;
        }

        state.contents = next;
        state.end = end;
        self.work.notify_one();
        Ok(Ticket(end))
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

/// A caller's mistake. The interface can only say Malformed, so the reason goes to the log.
fn refuse<T>(reason: &str) -> Result<T, SubmitError> {
    eprintln!("TEST STORE: malformed batch: {reason}");
    Err(SubmitError::Malformed)
}

/// Numbers that no caller can have read or been given.
fn check_accounts(batch: &Batch, next_account: u32) -> Result<(), SubmitError> {
    let new = batch.accounts.iter().map(|it| it.0);
    let commits = batch.commits.iter().map(|it| it.account);
    for number in new.chain(commits.clone()).chain(batch.deletions.iter().copied()) {
        if number == 0 || number >= next_account {
            return refuse(&format!("the account {number} was never reserved"));
        }
    }
    let rows = batch.meta.iter().map(|it| it.0);
    // Of these, 0 is the server or nobody.
    for number in rows.clone().chain(batch.expect.iter().map(|it| it.0)).chain(batch.events.iter().map(|it| it.account)) {
        if number >= next_account {
            return refuse(&format!("the account {number} was never reserved"));
        }
    }
    for number in commits.chain(rows) {
        if batch.deletions.contains(&number) {
            return refuse(&format!("a commit or a row of the account {number}, which the batch deletes"));
        }
    }
    Ok(())
}

/// What can be said of a batch without looking at the state.
fn check_shape(batch: &Batch, most: usize) -> Result<(), SubmitError> {
    let blocks = |commit: &Commit| {
        let records = commit.changes.iter().map(|change| change.key.len() + change.record.as_ref().map_or(0, |record| record.1.len()));
        commit.commit_block.len() + records.sum::<usize>() + commit.new_nodes.iter().map(|node| node.1.len()).sum::<usize>()
    };
    let rows = batch.meta.iter().map(|(_, key, value)| key.len() + value.as_ref().map_or(0, Vec::len));
    let events = batch.events.iter().map(|event| event.bytes.len());
    if batch.commits.iter().map(blocks).chain(rows).chain(events).sum::<usize>() > most {
        return refuse("over 32 MB");
    }
    let keys = batch.commits.iter().flat_map(|commit| commit.changes.iter().map(|change| &change.key));
    if keys.chain(batch.meta.iter().map(|row| &row.1)).any(|key| key.len() > LONGEST_KEY) {
        return refuse("a key over 1,024 bytes");
    }
    for commit in &batch.commits {
        let records = commit.changes.iter().filter_map(|change| change.record.as_ref());
        for (cid, bytes) in records.chain(&commit.new_nodes) {
            if Cid::of(Codec::DagCbor, bytes) != *cid {
                return refuse(&format!("the block {} has another digest", cid.to_text()));
            }
        }
        if Cid::of(Codec::DagCbor, &commit.commit_block) != commit.cid {
            return refuse("the commit block has another digest");
        }
        let mut keys: Vec<_> = commit.changes.iter().map(|change| &change.key).collect();
        keys.sort();
        if keys.windows(2).any(|pair| pair[0] == pair[1]) {
            return refuse("a commit changes a key twice");
        }
    }
    for event in &batch.events {
        if event.seq_at < 1 || event.bytes.len().checked_sub(8).is_none_or(|last| event.seq_at > last) || event.bytes[event.seq_at - 1] != 0x1b {
            return refuse("an event has no room for its position at seq_at");
        }
    }
    Ok(())
}
