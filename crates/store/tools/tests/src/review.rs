//! The engine over a disk that crashes, against a model of what INTERFACES.md says. It was written without a look at the other tests.
//!
//! In half of the runs the housekeeper does its work, and here and there in the middle of it the test submits batches and syncs. In the others the
//! test does that work itself, piece by piece and at any time.

use crate::measure::{Account, Nodes};
use crate::node::Shelf;
use crate::sim::{Random, Sim};
use cbor::{Cid, Codec};
use mst::{BlockError, Blocks, Tree};
use std::cell::RefCell;
use std::rc::Rc;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use store::batch::{Files, Part};
use store::checkpoints::{self, Kept};
use store::disk::{Disk, DiskFile};
use store::engine::Shared;
use store::events::{Cursor, Feed, Look};
use store::fields::Fields;
use store::files::{Found, Kind, Stamp};
use store::index::Start;
use store::pair::{self, Block, State};
use store::pen::Synced;
use store::view::{Merged, Placed, Source, View};
use store::{Batch, Change, Commit, Engine, Event, Head, Options, Position, ReadError, Reads, SubmitError};
use syntax::Tid;

struct V(View<Sim>);

impl State for V {
    type Place = Placed;
    type Cursor = Merged<Sim>;
    fn head(&self) -> Option<Head> {
        self.0.head
    }
    fn cursor(&self, from: Vec<u8>, with_base: bool) -> Merged<Sim> {
        self.0.merged(from, false, with_base, 3)
    }
    fn step(&self, cursor: &mut Merged<Sim>) -> Result<Option<(Vec<u8>, Option<(Placed, u64)>)>, ReadError> {
        Ok(self.0.step(cursor)?.map(|(key, placed)| (key, placed.map(|placed| (placed, placed.rev)))))
    }
    fn skip(&self, _: &mut Merged<Sim>) {
        panic!()
    }
    fn has_holes(&self) -> bool {
        false
    }
    fn find_block(&self, cid: &Cid) -> Result<Option<Block>, ReadError> {
        Ok(self.0.find_block(cid)?.map(|(placed, bytes)| Block { bytes, rev: placed.rev, in_base: placed.source == Source::Base }))
    }
    fn fetch(&self, place: &Placed) -> Result<(Cid, Vec<u8>), ReadError> {
        self.0.fetch(place)
    }
    fn fetch_row(&self, place: &Placed) -> Result<Vec<u8>, ReadError> {
        self.0.fetch_row(place)
    }
    fn in_base(&self, key: &[u8]) -> Result<Option<Cid>, ReadError> {
        let Some(base) = self.0.pair()?.1 else { return Ok(None) };
        match base.find(key, Reads::Wait)? {
            Some(Found::At { at, length, sum, .. }) => Ok(Some(base.block(at, length, sum, Reads::Wait)?.0)),
            _ => Ok(None),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
struct Rec {
    cid: Cid2,
    rev: u64,
    bytes: Vec<u8>,
}
type Cid2 = [u8; 36];

#[derive(Clone, Default)]
struct Acc {
    did: String,
    records: BTreeMap<Vec<u8>, Rec>,
    rows: BTreeMap<Vec<u8>, Vec<u8>>,
    head: Option<Head>,
    commit: Vec<u8>,
    /// The nodes of the tree as it is.
    tree: BTreeMap<Cid2, Vec<u8>>,
}

#[derive(Clone, Default)]
struct Model {
    accounts: BTreeMap<u32, Acc>,
    /// Position, account, bytes.
    events: Vec<(u64, u32, Vec<u8>)>,
    last: Option<u64>,
}

struct World {
    sim: Sim,
    engine: Option<Arc<Engine<Sim>>>,
    has_house: bool,
    now: Model,
    /// Each state, with the ticket that says it is durable.
    history: Vec<(u64, Model)>,
    /// Told to be durable.
    acked: Arc<AtomicU64>,
    dice: Random,
    shelf: Shelf,
    rev: u64,
    time: Arc<AtomicU64>,
    kept: Vec<Kept>,
    forgotten: u64,
    seen_nodes: BTreeSet<Cid2>,
    log: RefCell<Vec<String>>,
}

thread_local! {
    /// The run whose housekeeper is at work.
    static INSIDE: RefCell<Option<Rc<RefCell<World>>>> = const { RefCell::new(None) };
}

/// Whenever the housekeeper asks for the time, others may do something. It asks often.
fn meanwhile() {
    let Some(world) = INSIDE.with(|inside| inside.borrow().clone()) else { return };
    // Otherwise it is the test that asks.
    let Ok(mut world) = world.try_borrow_mut() else { return };
    let shared = world.shared();
    if shared.state.try_lock().is_ok() && shared.log.queue.try_lock().is_ok() && world.dice.one_in(3) {
        world.others();
    }
}

fn keep(world: &Rc<RefCell<World>>) {
    let engine = world.borrow().engine.clone().unwrap();
    let before = world.borrow().sim.files();
    INSIDE.with(|inside| *inside.borrow_mut() = Some(world.clone()));
    engine.keep();
    INSIDE.with(|inside| *inside.borrow_mut() = None);
    let mut world = world.borrow_mut();
    world.has_forgotten();
    let after = world.sim.files();
    for (what, folder, one, other) in [
        ("house-files", "accounts/", &after, &before),
        ("house-checkpoint", "index/", &after, &before),
        ("house-drop", "log/0", &before, &after),
    ] {
        for (path, _) in one.iter().filter(|(path, _)| path.starts_with(folder) && !other.contains_key(*path)) {
            world.say(format!("{what} {path}"));
        }
    }
}

fn options(time: &Arc<AtomicU64>, has_house: bool) -> Options {
    let mut options = Options::new();
    if has_house {
        options.segment_age_ms = 30_000;
        options.keep_events_ms = 50_000;
        options.forget_after_ms = 100_000;
        options.base_bytes = 3_000;
        options.checkpoint_bytes = 100_000;
        options.checkpoint_age_ms = 40_000;
        options.tail_bytes = 100_000;
        options.mark_ms = 5_000;
        options.round = 3;
        options.open_files = 3;
    }
    options.by_hand = true;
    options.segment_bytes = 64 << 10;
    options.waiting_bytes = 40 << 10;
    let time = time.clone();
    options.clock = Arc::new(move || {
        meanwhile();
        time.load(Ordering::Relaxed)
    });
    options.steady = crate::forwards(options.clock.clone());
    options.report = Arc::new(|_| {});
    options
}

/// The blocks of a CAR.
fn blocks_in(car: &[u8]) -> BTreeMap<Cid2, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut at = 0;
    let mut is_first = true;
    while at < car.len() {
        let (size, used) = encoding::varint_decode(&car[at..]).unwrap();
        let section = &car[at + used..at + used + size as usize];
        at += used + size as usize;
        if !is_first {
            found.insert(section[..36].try_into().unwrap(), section[36..].to_vec());
        }
        is_first = false;
    }
    found
}

/// The longest that the store takes.
const LONG: [u8; 2048] = {
    let mut did = [b'd'; 2048];
    did.first_chunk_mut::<8>().unwrap().copy_from_slice(b"did:web:");
    did
};
const DIDS: [&str; 4] = ["did:plc:aaaa", "did:plc:bbbb", "did:plc:cccc", if let Ok(did) = str::from_utf8(&LONG) { did } else { "" }];

fn walk(root: &Cid, shelf: &Shelf, all: &mut BTreeMap<Cid2, Vec<u8>>) {
    let bytes = shelf.0[&root.to_bytes()].clone();
    let node = store::node::read(&bytes).unwrap();
    all.insert(root.to_bytes(), bytes);
    if let Some(left) = &node.left {
        walk(left, shelf, all);
    }
    for entry in &node.entries {
        if let Some(right) = &entry.right {
            walk(right, shelf, all);
        }
    }
}

impl World {
    fn new(seed: u64) -> World {
        let sim = Sim::new(seed);
        let time = Arc::new(AtomicU64::new(1_000_000));
        let has_house = seed % 2 == 1;
        let engine = Arc::new(Engine::open_on(sim.clone(), &options(&time, has_house)).ok().unwrap());
        if !has_house {
            // It first removes what no batch names, so that has to come before the test writes files.
            engine.keep();
        }
        let mut now = Model::default();
        now.accounts.insert(0, Acc::default());
        World {
            sim,
            engine: Some(engine),
            has_house,
            now: now.clone(),
            history: vec![(0, now)],
            acked: Arc::default(),
            dice: Random::new(seed ^ 0xabcdef),
            shelf: Shelf::default(),
            rev: 1000,
            time,
            kept: vec![],
            forgotten: 0,
            seen_nodes: BTreeSet::new(),
            log: RefCell::default(),
        }
    }

    fn engine(&self) -> &Engine<Sim> {
        self.engine.as_ref().unwrap()
    }

    fn shared(&self) -> Arc<Shared<Sim>> {
        self.engine().shared.clone()
    }

    fn say(&self, text: String) {
        self.log.borrow_mut().push(text);
    }

    fn commit(&mut self, model: &mut Model, number: u32) -> Commit {
        let dice = &mut self.dice;
        let account = model.accounts.get_mut(&number).unwrap();
        self.rev += 1 + dice.below(5) as u64;
        let mut tree = match &account.head {
            Some(head) => Tree::open(head.data),
            None => Tree::empty(),
        };
        let mut changes: BTreeMap<Vec<u8>, Option<(Cid, Vec<u8>)>> = BTreeMap::new();
        for _ in 0..1 + dice.below(4) {
            let key = format!("{}/{:03}", ["app.post", "app.like"][dice.below(2)], dice.below(30)).into_bytes();
            if dice.one_in(3) {
                tree.remove(&self.shelf, &key).ok().unwrap();
                account.records.remove(&key);
                changes.insert(key, None);
                continue;
            }
            let bytes = match dice.below(6) {
                0 => account.records.get(&key).map_or(vec![1], |it| it.bytes.clone()),
                1 => account.records.values().next().map_or(vec![2], |it| it.bytes.clone()),
                2 => { let n = dice.below(3000); dice.bytes(n) }
                _ => { let n = dice.below(9); dice.bytes(8).repeat(n) }
            };
            let cid = Cid::of(Codec::DagCbor, &bytes);
            tree.put(&self.shelf, &key, cid).ok().unwrap();
            account.records.insert(key.clone(), Rec { cid: cid.to_bytes(), rev: self.rev, bytes: bytes.clone() });
            changes.insert(key, Some((cid, bytes)));
        }
        let mut nodes = vec![];
        let data = tree.finish(&mut nodes);
        for (cid, block) in &nodes {
            self.shelf.0.insert(cid.to_bytes(), block.clone());
        }
        let before = std::mem::take(&mut account.tree);
        walk(&data, &self.shelf, &mut account.tree);
        self.seen_nodes.extend(account.tree.keys().copied());
        let new_nodes: Vec<(Cid, Vec<u8>)> = account
            .tree
            .iter()
            .filter(|(cid, _)| !before.contains_key(*cid))
            .map(|(cid, bytes)| (Cid::from_bytes(cid).unwrap(), bytes.clone()))
            .collect();
        let commit_block = format!("commit {} of {number}", self.rev).into_bytes();
        let cid = Cid::of(Codec::DagCbor, &commit_block);
        let prev = account.head.map(|head| head.commit);
        account.head = Some(Head { commit: cid, rev: Tid::from_u64(self.rev), data });
        account.commit = commit_block.clone();
        self.seen_nodes.insert(cid.to_bytes());
        Commit {
            account: number,
            cid,
            prev,
            rev: Tid::from_u64(self.rev),
            data,
            commit_block,
            changes: changes.into_iter().map(|(key, record)| Change { key, record }).collect(),
            new_nodes,
        }
    }

    fn event_of(&mut self, account: u32, commit: Option<&Commit>) -> Event {
        let mut car = vec![];
        if let Some(commit) = commit {
            car::write_header(&commit.cid, &mut car);
            car::write_block(&commit.cid, &commit.commit_block, &mut car);
            for (cid, bytes) in &commit.new_nodes {
                car::write_block(cid, bytes, &mut car);
            }
            for change in &commit.changes {
                if let Some((cid, bytes)) = &change.record {
                    if self.dice.one_in(4) {
                        continue;
                    }
                    car::write_block(cid, bytes, &mut car);
                }
            }
        }
        let before = self.dice.one_in(2);
        let mut bytes = vec![];
        let blocks = |bytes: &mut Vec<u8>| {
            bytes.push(0x5a);
            bytes.extend_from_slice(&(car.len() as u32).to_be_bytes());
            bytes.extend_from_slice(&car);
        };
        if before {
            blocks(&mut bytes);
        }
        bytes.push(0x1b);
        let seq_at = bytes.len();
        bytes.extend_from_slice(&[0xff; 8]);
        if !before {
            blocks(&mut bytes);
        }
        Event { account, bytes, seq_at, time_ms: self.time.load(Ordering::Relaxed) }
    }

    /// One batch of any kind.
    fn submit(&mut self) -> Result<(), SubmitError> {
        self.time.fetch_add(1000, Ordering::Relaxed);
        let mut model = self.now.clone();
        let mut batch = Batch::empty();
        let real: Vec<u32> = model.accounts.keys().copied().filter(|n| *n != 0).collect();
        let free: Vec<&str> = DIDS.iter().copied().filter(|did| !model.accounts.values().any(|it| it.did == *did)).collect();
        let mut text = String::new();
        let mut touched = vec![];
        if !free.is_empty() && self.dice.one_in(3) {
            let did = *self.dice.pick(&free);
            let number = self.engine().reserve_account();
            assert!(!model.accounts.contains_key(&number));
            batch.accounts.push((number, did.to_string()));
            model.accounts.insert(number, Acc { did: did.to_string(), ..Acc::default() });
            touched.push(number);
            text += &format!("new {number} {did}, ");
        }
        for number in &real {
            if self.dice.one_in(2) {
                touched.push(*number);
            }
        }
        let mut commits = vec![];
        for number in &touched {
            for _ in 0..self.dice.below(3) {
                commits.push(self.commit(&mut model, *number));
                text += &format!("commit {number}, ");
            }
        }
        for _ in 0..self.dice.below(4) {
            let all: Vec<u32> = model.accounts.keys().copied().collect();
            let number = *self.dice.pick(&all);
            let n = self.dice.below(3);
            let key = self.dice.bytes(1).repeat(n);
            let account = model.accounts.get_mut(&number).unwrap();
            if self.dice.one_in(3) {
                account.rows.remove(&key);
                batch.meta.push((number, key, None));
            } else {
                let n = self.dice.below(200);
                let value = self.dice.bytes(n);
                account.rows.insert(key.clone(), value.clone());
                batch.meta.push((number, key, Some(value)));
            }
        }
        let mut gone = None;
        if !real.is_empty() && self.dice.one_in(6) {
            let number = *self.dice.pick(&real);
            commits.retain(|commit| commit.account != number);
            batch.meta.retain(|row| row.0 != number);
            batch.deletions.push(number);
            model.accounts.remove(&number);
            gone = Some(number);
            text += &format!("delete {number}, ");
        }
        for commit in &commits {
            let event = self.event_of(commit.account, Some(commit));
            batch.events.push(event);
        }
        if let Some(number) = gone {
            model.events.retain(|event| event.1 != number);
            let event = self.event_of(number, None);
            batch.events.push(event);
        }
        batch.commits = commits;
        let encoded = store::batch::encode(&self.shared().log.secret, &batch, None).unwrap();
        let events = batch.events.clone();
        // With files of 64 KB for the log a few large commits together may be more than one of them holds.
        let options = options(&self.time, self.has_house);
        let has_room = encoded.bytes.len() <= store::log::Log::<<Sim as Disk>::File>::largest(&options.limits(), options.segment_bytes);
        let ticket = match self.engine().submit(batch) {
            Ok(ticket) => {
                assert!(has_room, "{} bytes in one batch", encoded.bytes.len());
                ticket.0
            }
            Err(error) => {
                if error == SubmitError::Conflict || error == SubmitError::Malformed && has_room {
                    self.fail(&format!("refused: {error:?} {text}"));
                }
                return Err(error);
            }
        };
        let start = ticket - encoded.bytes.len() as u64;
        for (event, seq) in events.into_iter().zip(&encoded.events) {
            let position = start + seq.event as u64;
            let mut bytes = event.bytes;
            bytes[event.seq_at..event.seq_at + 8].copy_from_slice(&position.to_be_bytes());
            model.events.push((position, event.account, bytes));
            model.last = Some(position);
        }
        self.say(format!("submit until {ticket}: {text}"));
        self.now = model.clone();
        self.history.push((ticket, model));
        let acked = self.acked.clone();
        self.engine().when_durable(store_ticket(ticket), Box::new(move |result| {
            if result.is_ok() {
                acked.fetch_max(ticket, Ordering::Relaxed);
            }
        }));
        Ok(())
    }

    fn write_files(&mut self) -> Option<()> {
        let shared = self.shared();
        let numbers: Vec<u32> = shared.needs().iter().filter(|it| it.from != u64::MAX).map(|it| it.account).collect();
        if numbers.is_empty() {
            return None;
        }
        let number = *self.dice.pick(&numbers);
        // As the housekeeper does: a name that no other file had, nor will have after a crash.
        shared.touch().ok()?;
        let view = shared.begin_files(number)?;
        shared.wait(store::Ticket(view.version)).ok()?;
        let position = view.version;
        if view.top.as_ref().is_some_and(|top| top.position == position) {
            return None;
        }
        let head = view.head;
        let old_base = view.base.as_ref().map_or(0, |base| base.position);
        let how = self.dice.below(3);
        self.say(format!("files of {number} at {position}, how {how}, base {old_base}"));
        let view = V(view);
        self.sim.make_folder(&store::names::folder(number)).ok()?;
        let secret = shared.secret();
        let mut base = 0;
        if how == 0 && head.is_some() {
            base = position;
            let file = checkpoints::create(&self.sim, &store::names::base(number, position)).ok()?;
            let stamp = Stamp { kind: Kind::Base, account: number, position, base: 0, head };
            self.took(pair::write_whole(&view, &file, None, secret, stamp, u64::MAX, false))?;
            file.sync().ok()?;
            self.others();
        }
        let file = checkpoints::create(&self.sim, &store::names::top(number, position)).ok()?;
        if how == 0 && head.is_some() {
            let stamp = Stamp { kind: Kind::Top, account: number, position, base, head };
            self.took(pair::write_rows_only(&view, &file, None, secret, stamp))?;
        } else if how == 1 && old_base != 0 {
            base = old_base;
            let stamp = Stamp { kind: Kind::Top, account: number, position, base, head };
            self.took(pair::write_top(&view, &file, None, secret, stamp, u64::MAX))?;
        } else {
            let stamp = Stamp { kind: Kind::Top, account: number, position, base: 0, head };
            self.took(pair::write_whole(&view, &file, None, secret, stamp, u64::MAX, true))?;
        }
        file.sync().ok()?;
        self.sim.sync_folder(&store::names::folder(number)).ok()?;
        self.others();
        let ticket = shared.submit_files(&Files { account: number, top: position, base, forget: 0 }).ok()?;
        self.others();
        shared.wait(ticket).ok()?;
        drop(view);
        for path in shared.retired() {
            self.sim.remove(&path).ok()?;
        }
        Some(())
    }

    /// The disk may refuse, but the state may not be wrong.
    fn took(&self, result: Result<pair::Written, pair::Fault>) -> Option<()> {
        match result {
            Ok(_) => Some(()),
            Err(fault) => {
                if !self.sim.is_dead() {
                    self.fail(&format!("{fault:?}"));
                }
                None
            }
        }
    }

    fn others(&mut self) {
        for _ in 0..self.dice.below(3) {
            if self.dice.one_in(3) {
                self.engine().sync();
            } else {
                let _ = self.submit();
            }
        }
    }

    fn checkpoint(&mut self) -> Option<()> {
        let shared = self.shared();
        let from = shared.figures().durable;
        self.say(format!("checkpoint from {from}"));
        let before = self.kept.clone();
        let disk = self.sim.clone();
        let (one, two, three) = (shared.clone(), shared.clone(), shared.clone());
        let kept = checkpoints::write(
            &disk,
            shared.secret(),
            from,
            1,
            |after| {
                self.others();
                one.image(after)
            },
            || two.outline(),
            |end| three.wait_for(end),
            &before,
        );
        match kept {
            Ok(kept) => {
                self.say("checkpoint done".into());
                self.kept = kept;
            }
            Err(_) => return None,
        }
        if let [one, two] = self.kept[..] {
            let before = one.from.min(two.from);
            while let Some(path) = shared.drop_segment(before) {
                self.say(format!("drop {path}"));
                self.sim.remove(&path).ok()?;
                self.sim.sync_folder("log").ok()?;
            }
        }
        Some(())
    }

    fn fail(&self, what: &str) -> ! {
        let log = self.log.borrow();
        println!("---- {what}");
        for line in &log[log.len().saturating_sub(40)..] {
            println!("  {line}");
        }
        println!("disk:\n{}", self.sim.trace().lines().rev().take(12).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n"));
        panic!("{what}");
    }

    fn same(&self, model: &Model, what: &str) {
        let is = |right: bool, text: &str| {
            if !right {
                self.fail(&format!("{what}: {text}"));
            }
        };
        let engine = self.engine();
        let all: Vec<(u32, String)> = model.accounts.iter().filter(|it| *it.0 != 0).map(|(n, it)| (*n, it.did.clone())).collect();
        is(engine.accounts_after(None, 100) == all, "the accounts");
        for did in DIDS {
            let wanted = all.iter().find(|it| it.1 == did).map(|it| it.0);
            is(engine.account(did) == wanted, &format!("the account of {did}: {:?} and not {wanted:?}", engine.account(did)));
        }
        for (number, account) in &model.accounts {
            let view = engine.view(*number, Reads::Wait).unwrap();
            is(view.head() == account.head, "a head");
            let Ok(list) = view.list(b"", None, 1000, usize::MAX, false) else { self.fail(&format!("{what}: list of {number}")) };
            is(!list.is_full, "a list that ended says that it didn't");
            let list = list.records;
            let wanted: Vec<_> = account.records.iter().map(|(key, it)| (key.clone(), it.cid, it.rev, it.bytes.clone())).collect();
            let found: Vec<_> = list.into_iter().map(|(key, it)| (key, it.cid.to_bytes(), it.rev.as_u64(), it.bytes)).collect();
            is(found == wanted, &format!("the records of {number}"));
            // The same in pages, each with a budget.
            let mut after: Option<Vec<u8>> = None;
            let mut keys = account.records.iter().peekable();
            loop {
                let page = view.list(b"", after.as_deref(), 3, 700, false).ok().unwrap();
                let (mut size, count) = (0, page.records.len());
                for (index, (key, record)) in page.records.iter().enumerate() {
                    is(size < 700 && index < 3, "a page that is too long");
                    size += record.bytes.len();
                    is(keys.next().is_some_and(|wanted| wanted.0 == key && wanted.1.bytes == record.bytes), "a page's record");
                }
                is(page.is_full == (size >= 700 || count == 3), "a page that ended for another reason than it says");
                if !page.is_full {
                    break;
                }
                after = page.records.last().map(|it| it.0.clone());
            }
            is(keys.next().is_none(), "the pages end too early");
            let mut down = view.list(b"", None, 1000, usize::MAX, true).ok().unwrap().records;
            down.reverse();
            is(down.iter().map(|it| &it.0).eq(account.records.keys()), "the records in reverse");
            let Ok(rows) = view.scan_meta(b"", None, 1000) else { self.fail(&format!("{what}: rows of {number}")) };
            is(rows.iter().map(|it| (&it.0, &it.1)).eq(account.rows.iter()), &format!("the rows of {number}"));
            let Some(head) = account.head else { continue };
            let alive: BTreeSet<Cid2> = account.records.values().map(|it| it.cid).collect();
            for cid in &self.seen_nodes {
                let found = view.block(&Cid::from_bytes(cid).unwrap());
                let there = account.tree.get(cid).or(if *cid == head.commit.to_bytes() { Some(&account.commit) } else { None });
                is(view.has_block(&Cid::from_bytes(cid).unwrap()).ok() == found.as_ref().ok().map(|it| it.is_some()), "has_block and block differ");
                match found {
                    Ok(found) => is(found.as_ref() == there || alive.contains(cid), &format!("a block of {number}: {} and not {}", found.is_some(), there.is_some())),
                    Err(error) => self.fail(&format!("{what}: a block of {number}: {error:?}")),
                }
            }
            for it in account.records.values() {
                is(view.block(&Cid::from_bytes(&it.cid).unwrap()).ok().flatten().as_ref() == Some(&it.bytes), "a record's block");
            }
            // The whole repo.
            let whole = self.export(&view, None, what);
            let mut wanted: BTreeMap<Cid2, Vec<u8>> = account.tree.clone();
            wanted.insert(head.commit.to_bytes(), account.commit.clone());
            wanted.extend(account.records.values().map(|it| (it.cid, it.bytes.clone())));
            is(whole == wanted, &format!("the export of {number}"));
            // What is new since an earlier state.
            for (_, before) in self.history.iter().rev().step_by(7).take(4) {
                let Some(old) = before.accounts.get(number) else { continue };
                let Some(old_head) = old.head else { continue };
                let part = self.export(&view, Some(old_head.rev), what);
                for (cid, bytes) in &wanted {
                    let had = old.tree.contains_key(cid) || old_head.commit.to_bytes() == *cid || old.records.values().any(|it| it.cid == *cid);
                    is(had || part.get(cid) == Some(bytes), &format!("since: a block of {number} is missing"));
                }
            }
        }
    }

    fn export(&self, view: &View<Sim>, since: Option<Tid>, what: &str) -> BTreeMap<Cid2, Vec<u8>> {
        let mut export = view.export(since);
        let mut car = vec![];
        loop {
            match export.next(1000, Reads::Wait) {
                Ok(Some(piece)) if car.len() < crate::ENDLESS => car.extend_from_slice(&piece),
                Ok(Some(_)) => self.fail(&format!("{what}: an export without an end")),
                Ok(None) => break,
                Err(error) => self.fail(&format!("{what}: export {since:?}: {error:?}", since = since.map(|it| it.as_u64()))),
            }
        }
        blocks_in(&car)
    }

    fn events(&self, model: &Model, durable: u64, what: &str) {
        let mut found = vec![];
        let mut after = Position(0);
        loop {
            let Ok(more) = self.engine().events_after(after, 3000, Reads::Wait) else { self.fail(&format!("{what}: events")) };
            if more.events.is_empty() {
                break;
            }
            // Or this would go on for ever, and take more and more memory.
            if more.next <= after {
                self.fail(&format!("{what}: the events behind {after:?} end at {:?}", more.next));
            }
            after = more.next;
            found.extend(more.events.iter().map(|(position, bytes)| (position.0, bytes.to_vec())));
        }
        let wanted: Vec<_> = model.events.iter().filter(|it| it.0 < durable).map(|it| (it.0, it.2.clone())).collect();
        // Those that are forgotten may be there or not.
        let must = wanted.iter().filter(|it| it.0 >= self.forgotten).count();
        if found.len() < must || !wanted.ends_with(&found) {
            self.fail(&format!("{what}: {} events, and {} to {} should be there", found.len(), must, wanted.len()));
        }
        if durable != u64::MAX {
            return;
        }
        if self.engine().last_event().map(|it| it.0) != model.last {
            self.fail(&format!("{what}: the last event"));
        }
    }

    /// The process ends, and another begins. `None`: it can't.
    fn again(&mut self, how: usize) {
        let acked = self.acked.load(Ordering::Relaxed);
        let clean = how == 0 && !self.sim.is_dead();
        if clean {
            self.say("closed".into());
            let result = self.engine.take().unwrap().close();
            if result.is_ok() {
                assert!(self.sim.is_dead() || self.history.last().unwrap().0 <= u64::MAX);
            }
            if self.sim.is_dead() {
                self.sim = self.sim.crash(self.dice.next());
            }
        } else {
            let next = if how == 1 { self.sim.kill() } else { self.sim.crash(self.dice.next()) };
            self.say(if how == 1 { "killed".into() } else { "crashed".into() });
            self.engine = None;
            self.sim = next;
        }
        loop {
            let limit = if self.dice.one_in(3) { Some(1 + self.dice.below(30) as u64) } else { None };
            self.sim.crash_at(limit);
            match Engine::open_on(self.sim.clone(), &options(&self.time, self.has_house)) {
                Ok(engine) => {
                    self.sim.crash_at(None);
                    self.engine = Some(Arc::new(engine));
                    break;
                }
                Err(error) => {
                    if !self.sim.is_dead() {
                        self.fail(&format!("can't open: {error}"));
                    }
                    self.say("crashed while opening".into());
                    self.sim = self.sim.crash(self.dice.next());
                }
            }
        }
        let shared = self.shared();
        let end = shared.figures().end;
        self.say(format!("opened, until {end}"));
        if end < acked {
            self.fail(&format!("it ends at {end}, and {acked} was durable"));
        }
        // What a start shows is durable.
        self.acked.fetch_max(end, Ordering::Relaxed);
        self.history.retain(|it| it.0 <= end);
        self.now = self.history.last().unwrap().1.clone();
        self.kept = checkpoints::kept(&self.sim, shared.secret()).unwrap();
        if !self.has_house {
            self.engine().keep();
        }
        let now = self.now.clone();
        self.same(&now, "after a start");
        self.events(&now, u64::MAX, "after a start");
    }

    /// Up to the last one that is older, whoever's it is.
    fn has_forgotten(&mut self) {
        let shared = self.shared();
        let oldest = shared.feed.lock().unwrap().oldest();
        self.forgotten = self.forgotten.max(oldest.unwrap_or(shared.figures().end));
    }

    fn step(&mut self) {
        match self.dice.below(20) {
            0..=8 => drop(self.submit()),
            9..=11 => drop(self.engine().sync()),
            // The housekeeper's own work is `keep`.
            12..=18 if self.has_house => drop(self.time.fetch_add(3000, Ordering::Relaxed)),
            12 | 13 => drop(self.engine().keep()),
            14 | 15 => drop(self.write_files()),
            16 => drop(self.checkpoint()),
            17 => drop(self.shared().roll()),
            18 => {
                let before = self.time.load(Ordering::Relaxed) - 1000 * self.dice.below(40) as u64;
                self.shared().forget_events(before);
                self.has_forgotten();
            }
            _ => {
                let now = self.now.clone();
                if !self.sim.is_dead() {
                    self.same(&now, "live");
                    // Consumers see what is durable, and a deletion hides nothing before it is.
                    let durable = self.shared().figures().durable;
                    let then = &self.history.iter().rev().find(|it| it.0 <= durable).unwrap().1;
                    self.events(then, durable, "live");
                }
            }
        }
    }
}

fn store_ticket(position: u64) -> store::Ticket {
    store::Ticket(position)
}

static COUNTS: std::sync::Mutex<BTreeMap<String, u64>> = std::sync::Mutex::new(BTreeMap::new());

#[test]
fn any_history_survives_crashes() {
    let mut failed = BTreeMap::<String, (usize, u64)>::new();
    let mut steps = 0u64;
    for seed in crate::seeds(0, 300) {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            INSIDE.with(|inside| *inside.borrow_mut() = None);
            let shared = Rc::new(RefCell::new(World::new(seed)));
            for _ in 0..4 {
                let mut world = shared.borrow_mut();
                let limit = world.dice.below(1200) as u64 + 1;
                let limit = if world.dice.one_in(4) { None } else { Some(limit) };
                world.sim.crash_at(limit);
                let steps = world.dice.below(150);
                drop(world);
                for _ in 0..steps {
                    let is_kept = {
                        let mut world = shared.borrow_mut();
                        world.has_house && world.dice.one_in(6)
                    };
                    if is_kept {
                        keep(&shared);
                    } else {
                        shared.borrow_mut().step();
                    }
                    if shared.borrow().sim.is_dead() {
                        break;
                    }
                }
                let mut world = shared.borrow_mut();
                let how = world.dice.below(3);
                world.again(how);
            }
            let world = shared.borrow();
            let log = world.log.borrow();
            let mut counts = COUNTS.lock().unwrap();
            for line in log.iter() {
                *counts.entry(line.split_whitespace().next().unwrap().to_string() + if line.contains("done") { " done" } else { "" }).or_insert(0u64) += 1;
            }
        }));
        steps += 1;
        if let Err(error) = result {
            let text = error.downcast_ref::<String>().cloned().or(error.downcast_ref::<&str>().map(|it| it.to_string())).unwrap_or_default();
            let kind: String = text.chars().filter(|c| !c.is_ascii_digit()).take(70).collect();
            failed.entry(kind).or_insert((0, seed)).0 += 1;
        }
    }
    println!("{:?}", COUNTS.lock().unwrap());
    println!("{steps} runs, failures: {failed:#?}");
    assert!(failed.is_empty());
}

fn put(engine: &Engine<Sim>, batch: Batch) -> u64 {
    let ticket = engine.submit(batch).ok().unwrap();
    while engine.sync() {}
    engine.keep();
    ticket.0
}

/// A DID that is made, deleted and made again while a checkpoint is written.
#[test]
fn a_did_made_again_during_a_checkpoint_leads_to_the_second_account() {
    let sim = Sim::new(1);
    let time = Arc::new(AtomicU64::new(1));
    let engine = Engine::open_on(sim.clone(), &options(&time, false)).ok().unwrap();
    let shared = engine.shared.clone();
    let new = |engine: &Engine<Sim>, did: &str| {
        let number = engine.reserve_account();
        put(engine, Batch { accounts: vec![(number, did.to_string())], ..Batch::empty() });
        number
    };
    let one = new(&engine, "did:plc:other");
    let mut second = 0;
    let (a, b, c) = (shared.clone(), shared.clone(), shared.clone());
    checkpoints::write(
        &sim,
        shared.secret(),
        shared.figures().durable,
        1,
        |after| {
            if after == Some(0) {
                let first = new(&engine, "did:plc:mine");
                put(&engine, Batch { deletions: vec![first], ..Batch::empty() });
                second = new(&engine, "did:plc:mine");
            }
            a.image(after)
        },
        || b.outline(),
        |end| c.wait_for(end),
        &[],
    )
    .unwrap();
    let accounts = engine.accounts_after(None, 9);
    engine.close().unwrap();
    drop(shared);
    let engine = Engine::open_on(sim.clone(), &options(&time, false)).ok().unwrap();
    assert_eq!(engine.account("did:plc:mine"), Some(second));
    assert_eq!(accounts, [(one, "did:plc:other".to_string()), (second, "did:plc:mine".to_string())]);
    assert_eq!(engine.accounts_after(None, 9), accounts);
    let third = engine.reserve_account();
    let again = engine.submit(Batch { accounts: vec![(third, "did:plc:mine".to_string())], ..Batch::empty() });
    assert!(again == Err(SubmitError::Conflict));
}

/// The replay starts before an account that was made while the checkpoint was written, but the account's image has all of it. If the log's part were
/// done again, the memory of its first map would count twice.
#[test]
fn what_a_checkpoint_has_is_not_done_again() {
    let sim = Sim::new(1);
    let time = Arc::new(AtomicU64::new(1));
    let engine = Engine::open_on(sim.clone(), &options(&time, false)).ok().unwrap();
    let shared = engine.shared.clone();
    let (a, b, c) = (shared.clone(), shared.clone(), shared.clone());
    let mut number = 0;
    checkpoints::write(
        &sim,
        shared.secret(),
        shared.figures().durable,
        1,
        |after| {
            if after == Some(0) {
                number = engine.reserve_account();
                let accounts = vec![(number, "did:plc:mine".to_string())];
                put(&engine, Batch { accounts, meta: vec![(number, b"key".to_vec(), Some(b"value".to_vec()))], ..Batch::empty() });
            }
            a.image(after)
        },
        || b.outline(),
        |end| c.wait_for(end),
        &[],
    )
    .unwrap();
    let before = engine.figures();
    engine.close().unwrap();
    drop(shared);
    let engine = Engine::open_on(sim.clone(), &options(&time, false)).ok().unwrap();
    assert!(engine.view(number, Reads::Wait).unwrap().meta(b"key").is_ok_and(|value| value == Some(b"value".to_vec())));
    assert!(before.tail > 0);
    assert_eq!(engine.figures().tail, before.tail);
}

/// Files are begun, the account gets a commit without a record, a checkpoint is written, and only then the files are named in the log. No key says that the last
/// commit came after the files, only where its map ends. So a start from that checkpoint may not let the map go when it comes to the files.
#[test]
fn a_commit_without_a_record_stays_after_older_files() {
    let sim = Sim::new(1);
    let time = Arc::new(AtomicU64::new(1));
    let engine = Engine::open_on(sim.clone(), &options(&time, false)).ok().unwrap();
    let shared = engine.shared.clone();
    let mut account = Account::new(engine.reserve_account());
    let number = account.number;
    put(&engine, Batch { accounts: vec![(number, "did:plc:mine".to_string())], ..Batch::empty() });
    let mut seed = 5;
    let records: Vec<_> = (0..9).map(|it| (format!("a.b.c/{it}").into_bytes(), vec![0x41, it])).collect();
    let written = records.iter().map(|(key, bytes)| (key.clone(), Some(bytes.clone()))).collect();
    let first = account.write(written, &mut seed, 1, None::<&Nodes>).0;
    put(&engine, Batch { commits: vec![first], ..Batch::empty() });
    let view = V(shared.begin_files(number).unwrap());
    let top = view.0.version;
    let last = account.write(vec![], &mut seed, 2, None::<&Nodes>).0;
    put(&engine, Batch { commits: vec![last.clone()], ..Batch::empty() });

    let (a, b, c) = (shared.clone(), shared.clone(), shared.clone());
    checkpoints::write(&sim, shared.secret(), shared.figures().durable, 1, |after| a.image(after), || b.outline(), |end| c.wait_for(end), &[]).unwrap();

    let folder = store::names::folder(number);
    sim.make_folder(&folder).unwrap();
    let file = checkpoints::create(&sim, &store::names::top(number, top)).unwrap();
    let stamp = Stamp { kind: Kind::Top, account: number, position: top, base: 0, head: view.0.head };
    assert!(pair::write_whole(&view, &file, None, shared.secret(), stamp, u64::MAX, true).is_ok());
    file.sync().unwrap();
    sim.sync_folder(&folder).unwrap();
    let ticket = shared.submit_files(&Files { account: number, top, base: 0, forget: 0 }).ok().unwrap();
    shared.wait(ticket).unwrap();
    drop(view);

    let has_all = |engine: &Engine<Sim>, when: &str| {
        let view = engine.view(number, Reads::Wait).unwrap();
        assert!(view.head().is_some_and(|it| it.commit == last.cid), "{when}");
        assert!(view.block(&last.cid).is_ok_and(|it| it.as_ref() == Some(&last.commit_block)), "the last commit, {when}");
        for (key, bytes) in &records {
            assert!(view.record(key).is_ok_and(|it| it.is_some_and(|it| it.bytes == *bytes)), "a record, {when}");
        }
    };
    has_all(&engine, "before the start");
    engine.close().unwrap();
    drop(shared);
    has_all(&Engine::open_on(sim.clone(), &options(&time, false)).ok().unwrap(), "after the start");
}

fn synced(position: u64) -> Synced {
    Synced::read(&mut Fields::new(&position.to_le_bytes())).unwrap()
}

/// The positions of the events that somebody gets who has none.
fn due(feed: &Feed) -> Vec<u64> {
    let Look::Answer(answer) = feed.answer(Cursor::new(0), usize::MAX) else { panic!("it isn't so many") };
    let answer = answer.read(|_| Ok(Vec::new())).unwrap();
    answer.events.iter().map(|event| event.0.0).collect()
}

/// At a start a deletion hides the account's events also if nobody has its number. The server's own checkpoints don't need it: they take the outline after
/// the images, so it knows each deletion that an image is missing for.
#[test]
fn a_deletion_hides_the_events_of_an_account_that_is_not_there() {
    let mut start = Start::<<Sim as Disk>::File>::new(0, 0);
    assert!(start.apply(10, 90, vec![Part::Event { time_ms: 1, account: 5, at: 40, length: 9 }]));
    assert!(start.apply(100, 200, vec![Part::Deletion { account: 5 }]));
    let (_, mut feed) = start.finish(200).ok().unwrap();
    assert!(feed.announce(synced(100)));
    assert_eq!(due(&feed), vec![50]);
    assert!(!feed.announce(synced(200)));
    assert_eq!(due(&feed), vec![]);
}

/// A batch that comes where another one was already, or an event outside of its batch, is refused. Somebody could miss it.
#[test]
fn a_start_takes_only_batches_that_come_behind_each_other() {
    let event = |at| vec![Part::Event { time_ms: 1, account: 5, at, length: 9 }];
    let begun = || {
        let mut start = Start::<<Sim as Disk>::File>::new(0, 0);
        assert!(start.apply(10, 90, event(40)));
        start
    };
    assert!(begun().apply(90, 200, event(1)));
    assert!(begun().apply(90, 90, vec![]));
    assert!(!begun().apply(10, 90, event(40)));
    assert!(!begun().apply(89, 200, event(40)));
    assert!(!begun().apply(100, 90, vec![]));
    assert!(!begun().apply(90, 200, event(0)));
    assert!(!begun().apply(90, 200, event(110)));
    assert!(!begun().apply(90, 200, [event(50), event(50)].concat()));
}

/// An account that one batch makes and deletes. Its number is used up then, and its DID isn't.
#[test]
fn a_batch_may_delete_the_account_that_it_makes() {
    let sim = Sim::new(1);
    let time = Arc::new(AtomicU64::new(1));
    let mut engine = Engine::open_on(sim.clone(), &options(&time, false)).ok().unwrap();
    let number = engine.reserve_account();
    let made = |number| vec![(number, "did:plc:brief".to_string())];
    put(&engine, Batch { accounts: made(number), deletions: vec![number], ..Batch::empty() });
    for _ in 0..2 {
        assert_eq!(engine.accounts_after(None, 9), []);
        assert_eq!(engine.account("did:plc:brief"), None);
        assert!(engine.view(number, Reads::Wait).is_none());
        assert!(engine.submit(Batch { accounts: made(number), ..Batch::empty() }) == Err(SubmitError::Conflict));
        engine.close().unwrap();
        engine = Engine::open_on(sim.clone(), &options(&time, false)).ok().unwrap();
    }
    let second = engine.reserve_account();
    assert!(second > number);
    put(&engine, Batch { accounts: made(second), ..Batch::empty() });
    assert_eq!(engine.account("did:plc:brief"), Some(second));
}

/// What a store says after one bit of its files has changed: each answer that isn't what was written.
fn wrong_answers(engine: &Engine<Sim>, model: &Model, failed: &mut usize) -> Vec<String> {
    let mut wrong = vec![];
    let mut is = |what: &str, answer: Result<bool, ReadError>| match answer {
        Ok(true) => {}
        Ok(false) => wrong.push(what.to_string()),
        Err(ReadError::Failed) => *failed += 1,
        Err(ReadError::Cold) => wrong.push(format!("{what}: Cold")),
    };
    let all: Vec<(u32, String)> = model.accounts.iter().filter(|it| *it.0 != 0).map(|(number, it)| (*number, it.did.clone())).collect();
    is("accounts", Ok(engine.accounts_after(None, 100) == all));
    for (number, account) in &model.accounts {
        let Some(view) = engine.view(*number, Reads::Wait) else { continue };
        is("the head", Ok(view.head() == account.head));
        let list = view.list(b"", None, 1000, usize::MAX, false).map(|list| {
            let found = list.records.iter().map(|(key, it)| (key, it.cid.to_bytes(), it.rev.as_u64(), &it.bytes));
            found.eq(account.records.iter().map(|(key, it)| (key, it.cid, it.rev, &it.bytes)))
        });
        is("list", list);
        for (key, record) in &account.records {
            is("record", view.record(key).map(|it| it.is_some_and(|it| it.bytes == record.bytes && it.cid.to_bytes() == record.cid)));
            is("record of no key", view.record(&[key, &b"x"[..]].concat()).map(|it| it.is_none()));
        }
        is("rows", view.scan_meta(b"", None, 1000).map(|rows| rows.iter().map(|it| (&it.0, &it.1)).eq(account.rows.iter())));
        for (key, value) in &account.rows {
            is("a row", view.meta(key).map(|it| it.as_ref() == Some(value)));
        }
        let records = account.records.values().map(|it| (&it.cid, &it.bytes));
        for (cid, bytes) in account.tree.iter().chain(records) {
            let cid = Cid::from_bytes(cid).unwrap();
            is("block", view.block(&cid).map(|it| it.as_ref() == Some(bytes)));
            is("has_block", view.has_block(&cid));
            let get = view.blocks().get(&cid).map_err(|error| match error {
                BlockError::Failed => ReadError::Failed,
                _ => ReadError::Cold,
            });
            is("the tree's get", get.map(|it| it == *bytes));
        }
        let mut export = view.export(None);
        let mut car = vec![];
        let end = loop {
            match export.next(1000, Reads::Wait) {
                Ok(Some(piece)) => car.extend(piece),
                Ok(None) => break Ok(()),
                Err(error) => break Err(error),
            }
        };
        let wanted: BTreeMap<Cid2, Vec<u8>> = match account.head {
            Some(head) => {
                let records = account.records.values().map(|it| (it.cid, it.bytes.clone()));
                account.tree.clone().into_iter().chain(records).chain([(head.commit.to_bytes(), account.commit.clone())]).collect()
            }
            None => BTreeMap::new(),
        };
        is("export", end.map(|()| blocks_in(&car) == wanted));
    }
    let events = engine.events_after(Position(0), usize::MAX, Reads::Wait).map(|found| {
        let wanted: Vec<_> = model.events.iter().map(|it| (it.0, &it.2)).collect();
        let found: Vec<_> = found.events.iter().map(|it| (it.0.0, &*it.1)).collect();
        // The oldest may be forgotten. If one can't be read, those before it are an answer.
        (0..=wanted.len()).any(|from| wanted[from..].starts_with(&found))
    });
    is("events", events);
    wrong
}

/// With one changed bit anywhere, a store doesn't open, or each of its answers is right or an error, and the owner hears of it.
#[test]
fn a_changed_bit_gives_no_wrong_answer() {
    let mut counts = BTreeMap::<String, u64>::new();
    let mut wrongs = vec![];
    for seed in crate::seeds(1_000_000, 100) {
        let mut world = World::new(seed);
        for _ in 0..60 + world.dice.below(60) {
            world.step();
        }
        while world.engine().sync() {}
        let end = world.shared().figures().end;
        let is_clean = world.dice.one_in(2);
        if is_clean {
            world.engine.take().unwrap().close().unwrap();
        } else {
            world.engine().keep();
        }
        let disk = if is_clean { world.sim.snapshot() } else { world.sim.crash(seed) };
        world.engine = None;
        let files: Vec<(String, usize)> = disk.files().into_iter().filter(|it| it.1 > 0).collect();
        for _ in 0..30 {
            let copy = disk.snapshot();
            let (path, length) = world.dice.pick(&files).clone();
            // Most of a segment is zeros behind its end.
            let bytes = copy.bytes(&path);
            let mut at = world.dice.below(length);
            for _ in 0..20 {
                if bytes[at] != 0 {
                    break;
                }
                at = world.dice.below(length);
            }
            copy.flip(&path, at, 1 << world.dice.below(8));
            let kind = path.split('/').next().unwrap().to_string() + path.rsplit_once('.').map_or("", |it| it.1);
            let lines = Arc::new(AtomicU64::new(0));
            let mut options = options(&world.time, false);
            let into = lines.clone();
            options.report = Arc::new(move |_| drop(into.fetch_add(1, Ordering::Relaxed)));
            let Ok(engine) = Engine::open_on(copy.clone(), &options) else {
                *counts.entry(format!("{kind}: refused")).or_insert(0) += 1;
                continue;
            };
            let before = lines.load(Ordering::Relaxed);
            let now = engine.shared.figures().end;
            let model = &world.history.iter().rev().find(|it| it.0 <= now).unwrap().1;
            let mut failed = 0;
            let wrong = wrong_answers(&engine, model, &mut failed);
            let is_told = failed == 0 || lines.load(Ordering::Relaxed) > before;
            if !wrong.is_empty() || !is_told {
                wrongs.push(format!("seed {seed}, {path} at {at}, {failed} failed, told: {is_told}: {wrong:?}"));
            }
            let state = if now < end { "an older state" } else { "opened" };
            *counts.entry(format!("{kind}: {state}, {}", if failed > 0 { "some answers fail" } else { "all answers right" })).or_insert(0) += 1;
        }
    }
    println!("{counts:#?}");
    assert!(wrongs.is_empty(), "{} wrong: {:#?}", wrongs.len(), &wrongs[..wrongs.len().min(12)]);
}
