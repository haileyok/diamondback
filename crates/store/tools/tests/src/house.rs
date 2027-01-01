//! A whole store with its housekeeper, for days and weeks of a clock that a test moves.

use crate::keeper::{Memory, Truth};
use cbor::Cid;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use store::files::{RECORD, ROW};
use store::names;
use store::{Batch, Engine, Event, Options, ReadError, Reads, SubmitError};

mod loads;

const MINUTE: u64 = 60_000;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;
const START: u64 = 1_780_000_000_000;

type View = store::view::View<Memory>;

/// A store, and what should be in it.
struct World {
    disk: Memory,
    options: Options,
    clock: Arc<AtomicU64>,
    reports: Arc<Mutex<Vec<String>>>,
    engine: Engine<Memory>,
    truths: BTreeMap<u32, Truth>,
    rev: u64,
    random: Box<dyn FnMut() -> u64>,
}

/// Sizes at which something happens all the time.
fn small() -> Options {
    let mut options = Options::new();
    options.segment_bytes = 256 << 10;
    options.waiting_bytes = 256 << 10;
    options.group_bytes = 32 << 10;
    options.tail_bytes = 100 << 10;
    options.event_bytes = 10 << 10;
    options.base_bytes = 4 << 10;
    options.checkpoint_bytes = 400 << 10;
    options.round = 7;
    options.open_files = 5;
    options
}

impl World {
    fn new(seed: u64, mut options: Options) -> World {
        let clock = Arc::new(AtomicU64::new(START));
        let reports: Arc<Mutex<Vec<String>>> = Arc::default();
        let (time, told) = (clock.clone(), reports.clone());
        options.by_hand = true;
        options.clock = Arc::new(move || time.load(Ordering::Relaxed));
        options.steady = crate::forwards(options.clock.clone());
        options.report = Arc::new(move |text| told.lock().unwrap().push(text.to_string()));
        let disk = Memory::default();
        let engine = Engine::open_on(disk.clone(), &options).unwrap();
        let random = Box::new(crate::random(seed));
        World { disk, options, clock, reports, engine, truths: BTreeMap::new(), rev: 1000, random }
    }

    fn now(&self) -> u64 {
        self.clock.load(Ordering::Relaxed)
    }

    /// Submits a batch with an event. If the store is full, the housekeeper gets to work first.
    fn submit(&mut self, account: u32, batch: Batch) {
        assert!(self.try_submit(account, batch));
    }

    fn try_submit(&mut self, account: u32, mut batch: Batch) -> bool {
        let bytes = [vec![0x1b], vec![0; 8], vec![account as u8; (self.random)() as usize % 200]].concat();
        batch.events.push(Event { account, bytes, seq_at: 1, time_ms: self.now() });
        for _ in 0..20 {
            match self.engine.submit(batch.clone()) {
                Ok(_) => return true,
                Err(error) if crate::is_for_later(error) => {
                    self.engine.sync();
                    self.engine.keep();
                    self.clock.fetch_add(1000, Ordering::Relaxed);
                }
                Err(error) => panic!("{error:?}"),
            }
        }
        false
    }

    fn create(&mut self) -> u32 {
        let account = self.engine.reserve_account();
        let mut batch = Batch::empty();
        batch.accounts.push((account, format!("did:plc:{account}")));
        self.submit(account, batch);
        self.truths.insert(account, Truth::default());
        account
    }

    fn commit(&mut self, account: u32, changes: usize, keys: u64) {
        self.rev += 1;
        let truth = self.truths.get_mut(&account).unwrap();
        let commit = truth.commit(account, self.rev, &mut self.random, changes, keys);
        let mut batch = Batch::empty();
        batch.commits.push(commit);
        self.submit(account, batch);
    }

    fn commit_these(&mut self, account: u32, changes: &[(&str, Option<&str>)]) {
        self.rev += 1;
        let bytes = |text: &str| text.as_bytes().to_vec();
        let changes = changes.iter().map(|(key, value)| (bytes(key), value.map(bytes))).collect();
        let mut batch = Batch::empty();
        batch.commits.push(self.truths.get_mut(&account).unwrap().commit_these(account, self.rev, changes));
        self.submit(account, batch);
    }

    fn set_row(&mut self, account: u32, key: &str, value: Option<&str>) {
        let rows = &mut self.truths.get_mut(&account).unwrap().rows;
        match value {
            Some(value) => rows.insert(is(ROW, key.as_bytes()), value.into()),
            None => rows.remove(&is(ROW, key.as_bytes())),
        };
        let mut batch = Batch::empty();
        batch.meta.push((account, key.into(), value.map(Into::into)));
        self.submit(account, batch);
    }

    fn change_rows(&mut self, account: u32, changes: usize) {
        let rows = self.truths.get_mut(&account).unwrap().change_rows(&mut self.random, changes);
        let mut batch = Batch::empty();
        batch.meta = rows.into_iter().map(|(key, value)| (account, key, value)).collect();
        self.submit(account, batch);
    }

    fn delete(&mut self, account: u32) {
        self.truths.remove(&account);
        let mut batch = Batch::empty();
        batch.deletions.push(account);
        self.submit(account, batch);
    }

    fn any_account(&mut self) -> Option<u32> {
        let count = self.truths.len();
        let index = (self.random)() as usize % count.max(1);
        self.truths.keys().nth(index).copied()
    }

    /// Does one of the things that clients do.
    fn act(&mut self) {
        let (what, much) = ((self.random)() % 40, (self.random)() as usize);
        match (what, self.any_account()) {
            (0 | 1, _) | (_, None) => {
                self.create();
            }
            (2, Some(account)) if self.truths.len() > 3 => self.delete(account),
            // A few have most of the records.
            (3..30, Some(account)) => {
                let keys = [3, 10, 60, 400][account as usize % 4];
                // With more than this a commit may be larger than a file of the log here.
                self.commit(account, much % (keys as usize / 2).min(120), keys);
            }
            (_, Some(account)) => self.change_rows(account, much % 5),
        }
        if (self.random)() % 3 == 0 {
            self.engine.sync();
        }
    }

    /// Lets time pass, a few minutes at once, or as little as the housekeeper wants.
    fn pass(&mut self, ms: u64) {
        let until = self.now() + ms;
        loop {
            self.engine.sync();
            let pause = self.engine.keep();
            // For longer only if nothing waits for the disk. Whoever writes something calls.
            let figures = self.engine.figures();
            assert!(pause <= self.options.mark_ms || pause == 60 * self.options.mark_ms && figures.durable >= figures.end);
            if self.now() >= until {
                return;
            }
            if pause > 0 {
                self.clock.fetch_add((until - self.now()).min(10 * MINUTE), Ordering::Relaxed);
            }
        }
    }

    /// Stops the store and opens it again, or opens what a killed process would have left.
    fn restart(&mut self, is_clean: bool) {
        // One call writes one group.
        while self.engine.sync() {}
        if is_clean {
            self.engine.close().unwrap();
        } else {
            self.disk = self.disk.copy();
        }
        self.engine = Engine::open_on(self.disk.clone(), &self.options).unwrap();
    }

    fn check(&self) {
        let accounts = self.engine.accounts_after(None, usize::MAX);
        assert!(accounts.iter().map(|it| &it.0).eq(self.truths.keys()));
        for (account, truth) in &self.truths {
            check(&self.engine.view(*account, Reads::Wait).unwrap(), truth);
        }
        // Nobody waits for something that never comes, whatever the housekeeper has put into the log or a start has left out.
        while self.engine.sync() {}
        let (sender, called) = std::sync::mpsc::channel();
        self.engine.when_durable(self.engine.now(), Box::new(move |result| sender.send(result.is_ok()).unwrap()));
        assert_eq!(called.try_recv(), Ok(true));
    }

    /// Each account has at most one top and one base, and there is nothing else.
    fn is_tidy(&self) {
        let mut seen = BTreeSet::new();
        for path in self.disk.names() {
            if let Some(name) = path.strip_prefix("accounts/") {
                let (account, _, is_base) = names::parse_file(&name[3..]).unwrap();
                assert!(self.truths.contains_key(&account) && seen.insert((account, is_base)), "{path}");
                assert!(!is_base || path.starts_with(&names::folder(account)));
            }
        }
        for (account, is_base) in &seen {
            assert!(!is_base || seen.contains(&(*account, false)));
        }
    }

    fn count(&self, start: &str, end: &str) -> usize {
        self.disk.names().iter().filter(|name| name.starts_with(start) && name.ends_with(end)).count()
    }

    fn reports(&self) -> Vec<String> {
        std::mem::take(&mut *self.reports.lock().unwrap())
    }
}

fn is(kind: u8, key: &[u8]) -> Vec<u8> {
    [&[kind], key].concat()
}

/// Every answer about an account is the right one.
fn check(view: &View, truth: &Truth) {
    let rev = |head: Option<store::Head>| head.map(|head| head.rev.as_u64());
    assert_eq!(rev(view.head()), rev(truth.head));
    assert!(view.head() == truth.head);
    let records = view.list(b"", None, usize::MAX, usize::MAX, false).unwrap().records;
    assert_eq!(records.len(), truth.records.len());
    for ((key, found), (wanted, value)) in records.iter().zip(&truth.records) {
        assert!(is(RECORD, key) == *wanted && found.cid == value.cid && found.bytes == value.bytes);
        assert_eq!(found.rev.as_u64(), value.rev);
        assert!(*found == view.record(key).unwrap().unwrap());
    }
    let rows = view.scan_meta(b"", None, usize::MAX).unwrap();
    assert!(rows.iter().map(|(key, value)| (is(ROW, key), value.clone())).eq(truth.rows.clone()));
    let Some(head) = truth.head else { return };
    assert!(view.block(&head.commit).unwrap().unwrap() == truth.commit);
    let blocks = view.blocks();
    let (mut walk, mut keys) = (mst::Walk::strict(head.data), truth.records.iter());
    while let Some(step) = walk.next(&blocks).ok().unwrap() {
        if let mst::Step::Record { key, value } = step {
            let (wanted, record) = keys.next().unwrap();
            assert!(wanted[1..] == key && record.cid == value);
        }
    }
    assert!(keys.next().is_none());
}

/// Clients and time do what they like, and the store says at any moment what it should.
#[test]
fn a_store_and_its_housekeeper() {
    let (mut tops, mut bases, mut segments, mut checkpoints, mut accounts, mut most) = (0, 0, 0, 0, 0, 0);
    for seed in crate::seeds(0, 30) {
        let mut world = World::new(500 + seed, small());
        for _ in 0..60 {
            for _ in 0..(world.random)() % 40 {
                world.act();
            }
            let ms = match (world.random)() % 8 {
                0 => 3 * DAY,
                1 | 2 => (world.random)() % DAY,
                _ => (world.random)() % HOUR,
            };
            // Somebody still reads the old state meanwhile.
            let old = world.any_account().map(|account| {
                (world.engine.view(account, Reads::Wait).unwrap(), world.truths[&account].clone())
            });
            world.pass(ms);
            if let Some((view, truth)) = old {
                check(&view, &truth);
            }
            world.engine.keep();
            if ms > HOUR {
                world.check();
            }
            match (world.random)() % 12 {
                0 => world.restart(true),
                1 => world.restart(false),
                _ => continue,
            }
            world.check();
            most = most.max(world.count("log/", ".log"));
        }
        world.pass(HOUR);
        world.check();
        world.is_tidy();
        assert_eq!(world.reports(), [""; 0]);
        for done in world.disk.done() {
            tops += (done.starts_with("create accounts/") && done.ends_with(".top")) as usize;
            bases += (done.starts_with("create accounts/") && done.ends_with(".base")) as usize;
            checkpoints += (done.starts_with("rename index/")) as usize;
            segments += (done.starts_with("remove log/")) as usize;
        }
        accounts += world.truths.len();
    }
    println!("{accounts} accounts: {tops} tops and {bases} bases written, {checkpoints} checkpoints, {segments} segments removed, at most {most} there");
    crate::enough!(tops > 1000 && bases > 200 && checkpoints > 200 && segments > 200);
}

/// After the last write a store does what is left to do, and then nothing more.
#[test]
fn a_quiet_store_comes_to_rest() {
    let mut world = World::new(3, small());
    world.pass(DAY);
    let nothing = |world: &mut World| {
        world.disk.done();
        world.pass(30 * DAY);
        assert_eq!(world.disk.done(), [""; 0]);
    };
    // Also if nobody ever came.
    nothing(&mut world);
    for _ in 0..300 {
        world.act();
    }
    // The seven days, and what follows on them.
    world.pass(10 * DAY);
    nothing(&mut world);
    world.check();
    world.is_tidy();
    // The newest segment, the next one, the spare one and the mark.
    assert_eq!([world.count("log/", ""), world.count("log/", ".log"), world.count("index/", "")], [4, 1, 2]);
    world.restart(true);
    world.check();
    world.pass(DAY);
    nothing(&mut world);
    assert_eq!([world.count("log/", ""), world.count("log/", ".log"), world.count("index/", "")], [4, 1, 2]);
    assert_eq!(world.reports(), [""; 0]);
}

/// Once the log is at rest the mark says so. A process that is killed after that, or loses its power, starts as quickly as one that was stopped: it reads only what was written, and writes nothing. The
/// first group takes that back, and then a start writes the newest file again.
#[test]
fn a_killed_store_that_was_at_rest() {
    let mut world = World::new(11, small());
    for _ in 0..60 {
        world.act();
    }
    world.pass(DAY);
    let writes = |world: &mut World| world.disk.done().into_iter().filter(|it| ["create ", "write ", "remove ", "rename "].iter().any(|what| it.starts_with(what))).collect::<Vec<_>>();
    writes(&mut world);
    world.restart(false);
    assert_eq!(writes(&mut world), [""; 0]);
    world.check();
    // The log is as it was, and goes on.
    for _ in 0..5 {
        world.act();
    }
    while world.engine.sync() {}
    writes(&mut world);
    world.restart(false);
    let again = writes(&mut world);
    assert!(again.iter().any(|it| it == "write log/mark") && again.iter().any(|it| it.starts_with("write log/spare")), "{again:?}");
    world.check();
    world.pass(DAY);
    world.check();
}

/// How long bytes that were deleted or replaced can still be found in the folder, against the table in DESIGN.md, "How long do deleted bytes stay?".
#[test]
fn deleted_bytes_leave_the_disk() {
    for (is_busy, hours) in [(false, 0), (true, 0), (true, 3)] {
        let mut options = Options::new();
        options.segment_bytes = 1 << 20;
        let mut world = World::new(9, options);
        let (large, gone, other) = (world.create(), world.create(), world.create());
        let text = |i: usize| format!("{{\"text\":\"{i} {}\"}}", "words ".repeat(20 + i % 50));
        for i in 0..500 {
            world.commit_these(large, &[(&format!("app.post/{i:05}"), Some(&text(i)))]);
        }
        world.commit_these(large, &[("app.post/record-key", Some("the-record"))]);
        world.set_row(large, "password", Some("the-hash"));
        world.set_row(large, "handle/a-name", Some("x"));
        world.commit_these(gone, &[("app.post/its-key", Some("its-record"))]);
        world.set_row(gone, "email", Some("its-email"));
        // Until everything is in files, and then until some moment in the life of a segment.
        for _ in 0..3 * 24 + hours {
            if is_busy {
                world.commit(other, 3, 50);
            }
            world.pass(HOUR);
        }
        assert_eq!(world.count("accounts/", ".base"), 1);
        world.set_row(large, "password", Some("another"));
        world.set_row(large, "handle/a-name", None);
        world.commit_these(large, &[("app.post/record-key", None)]);
        world.delete(gone);

        let did = format!("did:plc:{gone}");
        // The hours that DESIGN.md allows.
        let mut marks = BTreeMap::from([
            ("the-hash", (31, 0)),
            ("a-name", (43, 0)),
            // Its key is in no checkpoint any more by then.
            ("the-record", (7 * 24, 0)),
            ("record-key", (7 * 24, 0)),
            ("its-record", (31, 0)),
            ("its-email", (31, 0)),
            ("its-key", (43, 0)),
            (&*did, (43, 0)),
        ]);
        let from = world.now();
        for hour in 0..8 * 24 {
            let names = world.disk.names();
            for name in names {
                let bytes = world.disk.bytes(&name);
                for (mark, (_, last)) in &mut marks {
                    if find(&bytes, mark.as_bytes()) {
                        *last = hour + 1;
                    }
                }
            }
            if is_busy {
                world.commit(other, 3, 50);
            }
            world.pass(HOUR);
            assert_eq!(world.now(), from + (hour + 1) * HOUR);
        }
        println!("hours until it is gone, others write: {is_busy}: {:?}", marks.iter().map(|(mark, (_, last))| (*mark, *last)).collect::<Vec<_>>());
        // That base would have been written again anyway, but not so soon.
        assert!(marks["the-record"].1 >= 6 * 24);
        for (mark, (allowed, last)) in marks {
            assert!(last <= allowed + 1, "{mark} was there for {last} hours");
        }
        world.check();
        world.is_tidy();
    }
}

fn find(bytes: &[u8], wanted: &[u8]) -> bool {
    let mut rest = bytes;
    while let Some(at) = rest.iter().position(|byte| *byte == wanted[0]) {
        if rest[at..].starts_with(wanted) {
            return true;
        }
        rest = &rest[at + 1..];
    }
    false
}

/// The disk is full at any moment and for any time. The store may refuse to write, but it stays open, forgets nothing, and has no rubbish afterwards.
#[test]
fn a_full_disk() {
    let (mut refused, mut full) = (0, 0);
    for seed in crate::seeds(0, 25) {
        let mut world = World::new(9000 + seed, small());
        for _ in 0..12 {
            for _ in 0..30 {
                world.act();
            }
            let room = (world.random)() as i64 & 63;
            world.disk.fill(room);
            for _ in 0..(world.random)() % 10 {
                let ms = (world.random)() % (8 * HOUR);
                world.pass(ms);
                for _ in 0..(world.random)() % 30 {
                    let Some(account) = world.any_account() else { break };
                    let kept = world.truths.clone();
                    world.rev += 1;
                    let commit = world.truths.get_mut(&account).unwrap().commit(account, world.rev, &mut world.random, 5, 60);
                    let mut batch = Batch::empty();
                    batch.commits.push(commit);
                    if !world.try_submit(account, batch) {
                        // Nothing of it happened.
                        world.truths = kept;
                        full += 1;
                        break;
                    }
                }
                world.check();
            }
            refused += world.reports().len();
            world.disk.allow(None);
            world.pass(2 * MINUTE);
            assert_eq!(world.reports(), [""; 0]);
            let what = (world.random)() % 6;
            if what < 2 {
                world.restart(what == 0);
                world.check();
            }
        }
        world.pass(3 * DAY);
        world.check();
        world.is_tidy();
        assert_eq!(world.count("log/", ".log"), 1);
        assert_eq!(world.count("index/", ".new"), 0);
    }
    println!("{refused} troubles were reported, and {full} commits were refused");
    crate::enough!(refused > 300 && full > 200);
}

/// So long that the end of a file, which has no room for such a row, has some for a short one.
const LARGE: usize = 40_000;

/// Submits batches that make accounts, until one doesn't go in. Gives that one, and what the store says to it.
fn fill_the_log(world: &mut World) -> (u32, Batch, SubmitError) {
    for _ in 0..1000 {
        let account = world.engine.reserve_account();
        let mut batch = Batch::empty();
        batch.accounts.push((account, format!("did:plc:{account}")));
        batch.meta.push((account, b"row".to_vec(), Some(vec![7; LARGE])));
        if let Err(error) = world.engine.submit(batch.clone()) {
            return (account, batch, error);
        }
        world.truths.insert(account, Truth { rows: BTreeMap::from([(is(ROW, b"row"), vec![7; LARGE])]), ..Truth::default() });
        while world.engine.sync() {}
    }
    panic!("it takes everything");
}

/// The options for `fill_the_log`: nothing but the log's room is short.
fn only_the_log() -> Options {
    Options { tail_bytes: 1 << 30, waiting_bytes: 1 << 30, ..small() }
}

/// After a start, and after a file of the log is full, the next one is the housekeeper's to make. Until then a batch that needs it isn't refused for good: nothing of it happens, and it goes
/// in as it is as soon as the file is there.
#[test]
fn the_next_file_comes_soon() {
    for is_clean in [true, false] {
        let mut world = World::new(11, only_the_log());
        world.create();
        world.engine.keep();
        world.restart(is_clean);
        for round in 0..3 {
            let (account, batch, error) = fill_the_log(&mut world);
            assert_eq!(error, SubmitError::NotYet, "{is_clean}, {round}");
            let before = (world.engine.now().0, world.engine.figures().tail);
            assert_eq!(world.engine.submit(batch.clone()).err(), Some(SubmitError::NotYet));
            assert_eq!((world.engine.now().0, world.engine.figures().tail), before);
            assert!(world.engine.view(account, Reads::Wait).is_none());
            // Whatever still fits does go in.
            let mut row = Batch::empty();
            row.meta.push((0, b"row".to_vec(), Some(vec![round])));
            assert!(world.engine.submit(row).is_ok());
            world.engine.keep();
            assert!(world.engine.submit(batch).is_ok(), "{is_clean}, {round}");
            world.truths.insert(account, Truth { rows: BTreeMap::from([(is(ROW, b"row"), vec![7; LARGE])]), ..Truth::default() });
            world.check();
            // The one that it took is the housekeeper's to replace, once it has its name.
            while world.engine.sync() {}
        }
        assert_eq!(world.reports(), [""; 0]);
    }
}

/// If too much waits for the disk or for the housekeeper, the store is full, also while the next file isn't there. Whoever is told `NotYet` asks again soon, and that would be more of it.
#[test]
fn too_much_that_waits_is_no_matter_of_a_file() {
    let large = Options { segment_bytes: 8 << 20, ..only_the_log() };
    // For the disk, which gets nothing done here.
    let world = World::new(13, Options { waiting_bytes: 200 << 10, ..large.clone() });
    let mut row = Batch::empty();
    row.meta.push((0, b"row".to_vec(), Some(vec![7; LARGE])));
    let taken = (0..100).take_while(|_| world.engine.submit(row.clone()).is_ok()).count();
    assert_eq!((taken, world.engine.submit(row).err()), (6, Some(SubmitError::Full)));
    // For the housekeeper, who has made no file for the log either. What waits for him are the rows that memory has.
    let world = World::new(14, Options { tail_bytes: 200 << 10, ..large });
    let mut error = None;
    for number in 0..10_000u32 {
        let mut rows = Batch::empty();
        rows.meta = (0..100u32).map(|row| (0, (number * 100 + row).to_be_bytes().to_vec(), Some(vec![7; 10]))).collect();
        error = world.engine.submit(rows).err();
        if error.is_some() {
            break;
        }
        while world.engine.sync() {}
    }
    assert_eq!(error, Some(SubmitError::Full));
    assert!((400 << 10..450 << 10).contains(&world.engine.figures().tail), "{}", world.engine.figures().tail);
}

/// If the disk doesn't take the next file, nobody hears that it comes soon, from the first try until one works.
#[test]
fn the_next_file_does_not_come() {
    let mut world = World::new(12, only_the_log());
    world.create();
    world.engine.keep();
    let (account, batch, error) = fill_the_log(&mut world);
    // There was one, and it is in use now.
    assert_eq!(error, SubmitError::NotYet);
    world.disk.fill(0);
    assert_eq!(world.engine.submit(batch.clone()).err(), Some(SubmitError::NotYet), "nobody has tried");
    for _ in 0..5 {
        world.engine.keep();
        assert_eq!(world.engine.submit(batch.clone()).err(), Some(SubmitError::Full));
        world.clock.fetch_add(3000, Ordering::Relaxed);
    }
    assert_eq!(world.reports().iter().filter(|report| report.contains("the next segment")).count(), 1);
    world.disk.allow(None);
    assert_eq!(world.engine.submit(batch.clone()).err(), Some(SubmitError::Full), "nobody has tried again");
    world.clock.fetch_add(6000, Ordering::Relaxed);
    world.engine.keep();
    assert!(world.engine.submit(batch).is_ok());
    world.truths.insert(account, Truth { rows: BTreeMap::from([(is(ROW, b"row"), vec![7; LARGE])]), ..Truth::default() });
    world.check();
    // And the one after that is as usual.
    let (_, batch, error) = fill_the_log(&mut world);
    assert_eq!(error, SubmitError::NotYet);
    world.engine.keep();
    assert!(world.engine.submit(batch).is_ok());
}

/// The disk is full before the next segment is whole, or the spare one, which comes first. What there is of it goes at once, as others need the room.
#[test]
fn half_of_the_next_segment() {
    let (mut whole, mut spares) = (0, 0);
    for changes in 0..24 {
        let world = World::new(8, small());
        world.disk.fill(changes);
        world.engine.keep();
        let is_told = world.reports().iter().any(|report| report.contains("the disk doesn't take the next segment"));
        if world.disk.names().contains(&"log/next".to_string()) {
            assert!(!is_told && world.disk.bytes("log/next").len() as u64 == world.options.segment_bytes);
            whole += 1;
        } else {
            assert!(is_told);
        }
        let names = world.disk.names();
        assert!(!names.contains(&"log/again".to_string()), "{changes}: {names:?}");
        let has_spare = names.contains(&"log/spare".to_string());
        assert!(!has_spare || world.disk.bytes("log/spare").len() as u64 == world.options.segment_bytes);
        spares += has_spare as usize;
    }
    assert!(0 < whole && whole < spares && spares < 24, "{whole}, {spares}");
}

/// The disk takes no file of one account, say since it is large and there isn't much room. The others get theirs all the same.
#[test]
fn one_that_doesnt_fit() {
    let mut world = World::new(6, small());
    for _ in 0..40 {
        let account = world.create();
        world.commit(account, 3, 10);
    }
    // The first one in the order in which they are written.
    world.disk.refuse(Some("/00000001-"));
    world.pass(2 * DAY);
    assert_eq!(world.count("accounts/", ".top"), 39);
    assert!(world.reports().iter().all(|report| report.contains("the disk doesn't take")));
    world.disk.refuse(None);
    world.pass(2 * HOUR);
    assert_eq!(world.count("accounts/", ".top"), 40);
    world.pass(DAY);
    assert_eq!(world.count("log/", ".log"), 1);
    world.check();
    world.is_tidy();
}

/// Most of a repo is deleted. What is left has no base any more.
#[test]
fn a_repo_that_became_small() {
    let mut world = World::new(7, small());
    let account = world.create();
    let keys: Vec<String> = (0..300).map(|i| format!("app.post/{i:05}")).collect();
    let text = |i: usize| format!("{{\"text\":\"{i} {}\"}}", "words ".repeat(20));
    let changes: Vec<(&str, Option<String>)> = keys.iter().enumerate().map(|(i, key)| (&key[..], Some(text(i)))).collect();
    world.commit_these(account, &changes.iter().map(|(key, text)| (*key, text.as_deref())).collect::<Vec<_>>());
    world.pass(2 * DAY);
    assert_eq!((world.count("accounts/", ".top"), world.count("accounts/", ".base")), (1, 1));
    world.commit_these(account, &keys[5..].iter().map(|key| (&key[..], None)).collect::<Vec<_>>());
    world.pass(9 * DAY);
    assert_eq!((world.count("accounts/", ".top"), world.count("accounts/", ".base")), (1, 0));
    world.check();
}

/// The blocks of a view whose digests are right. The store doesn't hash what it reads.
struct Checked<'a>(store::view::ViewBlocks<'a, Memory>);

impl mst::Blocks for Checked<'_> {
    fn get(&self, cid: &Cid) -> Result<Vec<u8>, mst::BlockError> {
        let block = self.0.get(cid);
        assert!(!matches!(block, Err(mst::BlockError::Missing)), "a node is gone in silence");
        let block = block?;
        if Cid::of(cid.codec, &block) == *cid { Ok(block) } else { Err(mst::BlockError::Failed) }
    }
}

/// Every answer is right, or an error, or a block that anybody can see is damaged. Whether all were right.
fn is_right(view: &View, truth: &Truth) -> bool {
    assert!(view.head() == truth.head);
    let mut is_right = true;
    for (key, value) in &truth.records {
        match view.record(&key[1..]) {
            Ok(None) => panic!("a record is gone in silence"),
            Ok(Some(found)) if Cid::of(found.cid.codec, &found.bytes) == found.cid => {
                assert!(found.cid == value.cid && found.bytes == value.bytes);
            }
            _ => is_right = false,
        }
        // It's in the repo, so if it isn't found by its digest, that's a loss, and not an answer.
        match (view.block(&value.cid), view.has_block(&value.cid)) {
            (Ok(None), _) | (_, Ok(false)) => panic!("a record's block is gone in silence"),
            (Ok(Some(found)), Ok(true)) if Cid::of(value.cid.codec, &found) == value.cid => assert!(found == value.bytes),
            _ => is_right = false,
        }
    }
    for (key, value) in &truth.rows {
        match view.meta(&key[1..]) {
            Ok(found) => assert!(found.expect("a row is gone in silence") == *value),
            Err(_) => is_right = false,
        }
    }
    match view.list(b"", None, usize::MAX, usize::MAX, false) {
        Ok(found) => assert!(found.records.iter().map(|(key, _)| is(RECORD, key)).eq(truth.records.keys().cloned())),
        Err(_) => is_right = false,
    }
    match view.scan_meta(b"", None, usize::MAX) {
        Ok(found) => assert!(found.iter().map(|(key, _)| is(ROW, key)).eq(truth.rows.keys().cloned())),
        Err(_) => is_right = false,
    }
    let Some(head) = truth.head else { return is_right };
    let blocks = Checked(view.blocks());
    let (mut walk, mut keys) = (mst::Walk::strict(head.data), truth.records.iter());
    loop {
        match walk.next(&blocks) {
            Ok(Some(mst::Step::Record { key, value })) => {
                let (wanted, record) = keys.next().unwrap();
                assert!(wanted[1..] == key && record.cid == value);
            }
            Ok(Some(_)) => {}
            Ok(None) => return is_right && keys.next().is_none(),
            Err(_) => return false,
        }
    }
}

impl World {
    /// The accounts of which not everything can be read. None says anything wrong.
    fn damaged(&self) -> Vec<u32> {
        let is_damaged = |(account, truth): (&u32, &Truth)| !is_right(&self.engine.view(*account, Reads::Wait).unwrap(), truth);
        self.truths.iter().filter(|it| is_damaged(*it)).map(|it| *it.0).collect()
    }

    fn some_time(&mut self, acts: u64, ms: u64) {
        for _ in 0..acts {
            self.act();
        }
        self.pass(ms);
    }
}

/// One byte of any file changes. That harms one account at most, and nobody else has to pay for it: the log goes on.
#[test]
fn a_damaged_byte() {
    let mut kinds: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    let mut as_is = 0;
    for seed in crate::seeds(0, 240) {
        // What stays in memory hides the damage until the next start.
        let mut options = small();
        (options.node_bytes, options.recent_bytes) = (0, 0);
        let mut world = World::new(20_000 + seed, options);
        for _ in 0..4 {
            let ms = (world.random)() % DAY;
            world.some_time(40, ms);
        }
        // Something is only in the log.
        world.some_time(40, 0);
        while world.engine.sync() {}
        let kind = [".top", ".base", ".log"][seed as usize % 3];
        let names: Vec<String> = world.disk.names().into_iter().filter(|name| name.ends_with(kind)).collect();
        // Of the log it is the newest file, as nobody reads the older ones.
        let index = if kind == ".log" { names.len() - 1 } else { (world.random)() as usize % names.len().max(1) };
        let Some(name) = names.get(index) else { continue };
        let bytes = world.disk.bytes(name);
        let length = bytes.iter().rposition(|byte| *byte != 0).unwrap() + 1;
        let from = (world.random)() as usize % length;
        let at = (from..length).find(|at| bytes[*at] != 0).unwrap();
        world.disk.damage(name, at);
        let old: Vec<String> = world.disk.names().into_iter().filter(|name| name.ends_with(".log")).collect();
        let mut harmed = BTreeSet::new();
        for _ in 0..12 {
            world.some_time(8, 12 * HOUR);
            harmed.extend(world.damaged());
        }
        assert!(harmed.len() <= 1, "{name} {at}: {harmed:?}");
        world.is_tidy();
        for name in world.disk.names() {
            assert!(!old.contains(&name), "{name} is still there");
        }
        let reports = world.reports();
        as_is += reports.iter().filter(|report| report.contains("as it is")).count();
        // Nobody is told of what isn't there, and nobody misses to be told of a loss.
        for report in &reports {
            if report.starts_with("account ") {
                continue;
            }
            // Damage is where it was done, or in the next file of the account that it harmed. Of the log, only the place is said.
            assert!(report.ends_with("can't be read, or isn't as it was written"), "{name}: {report}");
            let path = report.split(' ').find(|word| word.starts_with("accounts/"));
            let is_there = match path {
                Some(path) => path == name || harmed.contains(&names::parse_file(&path[12..]).unwrap().0),
                None => kind == ".log" && (report.starts_with("the log at ") || report.starts_with("the event at ")),
            };
            assert!(is_there, "{name}, harmed {harmed:?}: {report}");
        }
        let count = kinds.entry(kind).or_default();
        count.0 += 1;
        count.1 += harmed.len();
        world.restart(true);
        assert!(world.damaged().iter().all(|account| harmed.contains(account)));
    }
    println!("damaged files, and how many harmed an account: {kinds:?}; {as_is} were written as they are");
    crate::enough!(kinds.values().all(|(count, harmed)| *count > 40 && *harmed > 5) && as_is > 10);
}

/// An account has lost some of its keys, and nobody knows which. A repository that comes for it as a whole has the rows that are left, and mustn't say that there were no others.
#[test]
fn a_repository_for_an_account_that_has_lost_keys() {
    let (mut harmed, mut holed, mut came, mut refused) = (0, 0, 0, BTreeMap::<String, usize>::new());
    for seed in crate::seeds(0, 120) {
        let mut world = World::new(70_000 + seed, small());
        let account = world.create();
        for part in 0..5 {
            let mut batch = Batch::empty();
            for number in 0..100 {
                let (key, value) = (format!("r/{:04}", part * 100 + number), vec![number as u8; 30]);
                world.truths.get_mut(&account).unwrap().rows.insert(is(ROW, key.as_bytes()), value.clone());
                batch.meta.push((account, key.into_bytes(), Some(value)));
            }
            world.submit(account, batch);
        }
        world.pass(2 * DAY);
        let name = world.disk.names().into_iter().find(|name| name.contains(&names::top(account, 0)[..20]) && name.ends_with(".top")).unwrap();
        let bytes = world.disk.bytes(&name);
        let from = (world.random)() as usize % bytes.len();
        let Some(at) = (from..bytes.len()).find(|at| bytes[*at] != 0) else { continue };
        world.disk.damage(&name, at);
        // Until the housekeeper writes it as it is.
        for day in 0..12 {
            world.set_row(account, "another", Some(&day.to_string()));
            world.pass(DAY);
        }
        let truth = &world.truths[&account];
        let view = world.engine.view(account, Reads::Wait).unwrap();
        if is_right(&view, truth) {
            continue;
        }
        harmed += 1;
        let has_lost_keys = world.reports().iter().any(|report| report.contains("as it is")) && view.meta(b"no such row").is_err();
        holed += has_lost_keys as usize;
        drop(view);

        world.rev += 1;
        let commit = world.truths.get_mut(&account).unwrap().commit_these(account, world.rev, BTreeMap::new());
        let head = store::Head { commit: commit.cid, rev: commit.rev, data: commit.data };
        let result = world.engine.load(account, head).and_then(|mut load| {
            load.block(&commit.cid, &commit.commit_block)?;
            for (cid, node) in &commit.new_nodes {
                load.block(cid, node)?;
            }
            while !load.end_base(1 << 20)? {}
            load.begin_rows(None)?;
            while !load.rows(1 << 20, &mut |old| Some(old.value))? {}
            let mut batch = Batch::empty();
            batch.commits.push(store::Commit { changes: Vec::new(), new_nodes: Vec::new(), ..commit.clone() });
            load.submit(batch, &[])
        });
        match result {
            Ok(_) => {
                assert!(!has_lost_keys, "seed {seed}");
                came += 1;
                while world.engine.sync() {}
                // Each answer is right, or an error.
                println!("seed {seed}: a repository has come, and the account had lost keys: {has_lost_keys}");
                is_right(&world.engine.view(account, Reads::Wait).unwrap(), &world.truths[&account]);
            }
            Err(store::load::Refused::Disk(error)) => *refused.entry(error.to_string()).or_default() += 1,
            Err(_) => panic!("seed {seed}: it is refused"),
        }
    }
    println!("{harmed} were harmed, {holed} of them have lost keys, {came} repositories came, and these didn't: {refused:?}");
    crate::enough!(harmed > 20 && holed > 5 && refused.len() == 2);
}

/// A record in a base is damaged, and another one that is in it was removed. The base can't be written again, so it stays, and that is tried once a day and
/// not in each round. What it has to forget isn't forgotten: once the damage is gone, so is the removed record.
#[test]
fn a_base_that_cant_be_replaced() {
    // The account gets several tops a day, and so some between two attempts.
    let mut options = small();
    options.keep_events_ms = 3 * HOUR;
    let mut world = World::new(5, options);
    let account = world.create();
    let text = |i: usize| format!("{{\"text\":\"{i} {}\"}}", "words ".repeat(20 + i % 50));
    for i in 0..400 {
        world.commit_these(account, &[(&format!("app.post/{i:05}"), Some(&text(i)))]);
    }
    world.commit_these(account, &[("app.post/gone", Some("the-record"))]);
    world.pass(3 * DAY);
    let bases = |world: &World| world.disk.names().into_iter().filter(|name| name.ends_with(".base")).collect::<Vec<_>>();
    let base = bases(&world);
    assert_eq!(base.len(), 1);
    let has_it = |world: &World| world.disk.names().iter().any(|name| find(&world.disk.bytes(name), b"the-record"));
    let bytes = world.disk.bytes(&base[0]);
    let at = (0..bytes.len()).find(|at| bytes[*at..].starts_with(text(50).as_bytes())).unwrap();
    world.disk.damage(&base[0], at);
    world.commit_these(account, &[("app.post/gone", None)]);
    world.reports();

    let mut told = vec![];
    for hour in 0..10 * 24 {
        if hour % 6 == 0 {
            world.commit_these(account, &[("app.post/new", Some(&format!("hour {hour}")))]);
        }
        world.pass(HOUR);
        told.extend(world.reports().iter().filter(|report| report.contains("can't have a new base")).map(|_| hour / 24));
        assert!(world.count("log/", ".log") < 6);
    }
    assert_eq!(bases(&world), base);
    assert!(has_it(&world));
    println!("told on these days that there is no new base: {told:?}");
    assert!(told[0] >= 6 && told.is_sorted_by(|one, other| one < other));

    // The same byte once more puts it right.
    world.disk.damage(&base[0], at);
    world.pass(DAY + HOUR);
    assert!(bases(&world).len() == 1 && bases(&world) != base && !has_it(&world));
    world.check();
    assert_eq!(world.reports(), [""; 0]);
}

/// The owner puts the file back within a day, and nothing was lost.
#[test]
fn a_file_that_comes_back() {
    let mut told = 0;
    for seed in crate::seeds(0, 40) {
        let mut world = World::new(30_000 + seed, small());
        world.some_time(100, 2 * DAY);
        let mut names: Vec<String> = world.disk.names().into_iter().filter(|name| name.starts_with("accounts/")).collect();
        if seed % 4 < 2 {
            names.retain(|name| name.ends_with(".base"));
        }
        if names.is_empty() {
            // A few accounts with a few records each: they have a top, and no base yet.
            continue;
        }
        let name = &names[(world.random)() as usize % names.len()];
        let account = names::parse_file(&name[12..]).unwrap().0;
        let bytes = world.disk.bytes(name);
        world.disk.put(name, vec![0; bytes.len()]);
        // The store opens it again, and the account changes. Records go that are in that file, perhaps. If all go, the new tree needs nothing from it, but
        // it still has to be known that it has them.
        world.restart(true);
        world.change_rows(account, 3);
        let some: Vec<String> =
            world.truths[&account].records.keys().step_by([1, 3][seed as usize % 2]).map(|key| String::from_utf8(key[1..].to_vec()).unwrap()).collect();
        world.commit_these(account, &some.iter().map(|key| (&key[..], None)).collect::<Vec<_>>());
        world.pass(DAY + 12 * HOUR);
        told += world.reports().iter().filter(|report| report.contains("the log can't let go")).count();
        if !world.disk.names().contains(name) {
            // Nobody needed it any more.
            continue;
        }
        world.disk.put(name, bytes);
        world.restart(true);
        world.pass(3 * DAY);
        assert_eq!(world.reports(), [""; 0]);
        world.check();
        world.is_tidy();
    }
    println!("{told} of 40 were reported in time");
    crate::enough!(told > 15);
}

/// What a crash may leave among the files goes, and what counts stays.
#[test]
fn leftovers() {
    let mut world = World::new(5, small());
    let mut before: Vec<String> = Vec::new();
    while before.len() <= 10 {
        world.some_time(200, 2 * DAY);
        before = world.disk.names().into_iter().filter(|name| name.starts_with("accounts/")).collect();
    }
    let leftovers = [
        "accounts/00/00000100-0000000100000000.top",
        "accounts/01/00000001-0000000100000000.base",
        "accounts/01/00000001-ffffffffffffffff.top",
        "accounts/01/what is this",
        "accounts/ff/000000ff-0000000100000000.top",
        "index/00000001ffffffff.new",
        "log/next",
        "log/again",
    ];
    for path in leftovers {
        world.disk.put(path, b"half of a file".to_vec());
    }
    world.restart(true);
    world.engine.keep();
    let after = world.disk.names();
    assert!(after.iter().filter(|name| name.starts_with("accounts/")).eq(&before));
    assert_eq!([world.count("index/", ".new"), world.count("index/", ""), world.count("log/", "again")], [0, 2, 0]);
    assert_eq!(world.disk.bytes("log/next").len() as u64, world.options.segment_bytes);
    world.check();
}

/// The clock is a year ahead for some time, or a year behind.
#[test]
fn a_clock_that_jumps() {
    for (seed, is_ahead) in crate::seeds(0, 16).map(|seed| (seed, seed % 2 == 0)) {
        let mut world = World::new(40_000 + seed, small());
        let year = 365 * DAY;
        if !is_ahead {
            world.clock.fetch_add(year, Ordering::Relaxed);
        }
        for _ in 0..4 {
            world.some_time(40, 9 * HOUR);
        }
        if is_ahead {
            world.clock.fetch_add(year, Ordering::Relaxed);
        } else {
            world.clock.fetch_sub(year, Ordering::Relaxed);
        }
        for _ in 0..4 {
            world.some_time(20, HOUR);
        }
        if is_ahead {
            world.clock.fetch_sub(year, Ordering::Relaxed);
        } else {
            world.clock.fetch_add(year, Ordering::Relaxed);
        }
        world.check();
        for _ in 0..8 {
            world.some_time(20, 6 * HOUR);
        }
        world.check();
        // The log doesn't wait for that year.
        world.some_time(20, 3 * DAY);
        assert_eq!(world.count("log/", ".log"), 1);
        // And neither do records that were removed.
        world.pass(8 * DAY);
        world.disk.done();
        world.pass(30 * DAY);
        assert_eq!(world.disk.done(), [""; 0]);
        assert_eq!(world.reports(), [""; 0]);
        world.check();
        world.is_tidy();
    }
}

/// The threads of a store as it runs, with writers and readers of their own, and times so short that everything happens at once.
#[test]
fn threads() {
    let mut most = Duration::ZERO;
    let (mut commits, mut deleted, mut refused, mut files) = (0, 0, 0, 0);
    for round in 0..12 {
        let mut options = small();
        options.keep_events_ms = 40;
        options.segment_age_ms = 20;
        options.checkpoint_age_ms = 30;
        options.forget_after_ms = 100;
        options.mark_ms = 5;
        let reports: Arc<Mutex<Vec<String>>> = Arc::default();
        let told = reports.clone();
        options.report = Arc::new(move |text| told.lock().unwrap().push(text.to_string()));
        let disk = Memory::default();
        let engine = Engine::open_on(disk.clone(), &options).unwrap();
        let mut truths = BTreeMap::new();
        std::thread::scope(|scope| {
            let write = |seed: u64| {
                let engine = &engine;
                move || {
                    let mut random = crate::random(50_000 + 10 * round + seed);
                    let mut truths: BTreeMap<u32, Truth> = BTreeMap::new();
                    let (mut commits, mut deleted, mut refused) = (0, 0, 0);
                    let begun = Instant::now();
                    while begun.elapsed() < Duration::from_millis(500) {
                        let mut batch = Batch::empty();
                        if truths.len() < 6 {
                            let account = engine.reserve_account();
                            batch.accounts.push((account, format!("did:plc:{account}")));
                            truths.insert(account, Truth::default());
                        }
                        let account = *truths.keys().nth(random() as usize % truths.len()).unwrap();
                        if random() % 60 == 0 && batch.accounts.is_empty() {
                            truths.remove(&account);
                            batch.deletions.push(account);
                            deleted += 1;
                        } else {
                            commits += 1;
                            let truth = truths.get_mut(&account).unwrap();
                            let changes = random() as usize % 9;
                            batch.commits.push(truth.commit(account, 1000 + commits, &mut random, changes, 100));
                            let rows = truth.change_rows(&mut random, 2);
                            batch.meta = rows.into_iter().map(|(key, value)| (account, key, value)).collect();
                        }
                        while let Err(error) = engine.submit(batch.clone()) {
                            assert!(crate::is_for_later(error));
                            refused += 1;
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        if let Some(truth) = truths.get(&account) {
                            check(&engine.view(account, Reads::Wait).unwrap(), truth);
                        }
                    }
                    (truths, commits, deleted, refused)
                }
            };
            let writers = [1, 2].map(|seed| scope.spawn(write(seed)));
            for writer in writers {
                let (its, count, gone, full) = writer.join().unwrap();
                truths.extend(its);
                commits += count;
                deleted += gone;
                refused += full;
            }
        });
        let begun = Instant::now();
        engine.close().unwrap();
        most = most.max(begun.elapsed());
        assert_eq!(*reports.lock().unwrap(), [""; 0]);
        files += disk.done().iter().filter(|done| done.starts_with("create accounts/")).count();
        let engine = Engine::open_on(disk, &options).unwrap();
        for (account, truth) in &truths {
            check(&engine.view(*account, Reads::Wait).unwrap(), truth);
        }
    }
    println!("{commits} commits, {deleted} deletions, {refused} times full, {files} files, and at most {most:?} to close");
    assert!(commits > 500 && files > 300);
}

/// The newest checkpoint is damaged, and the log still goes back to the older one. Events are only kept for an hour here, so it is the checkpoints that
/// segments wait for. By default events are kept for longer than two checkpoints take, and that would hide a mistake.
#[test]
fn a_start_from_the_older_checkpoint() {
    let (mut starts, mut removed, mut waiting) = (0, 0, 0);
    for seed in crate::seeds(0, 12) {
        let mut options = small();
        options.keep_events_ms = HOUR;
        options.segment_age_ms = HOUR;
        options.checkpoint_bytes = 64 << 20;
        let mut world = World::new(80_000 + seed, options);
        for _ in 0..100 {
            for _ in 0..(world.random)() % 12 {
                world.act();
            }
            world.pass(HOUR);
            while world.engine.sync() {}
            removed += world.disk.done().iter().filter(|done| done.starts_with("remove log/")).count();
            // More than events need, which is the last two hours.
            waiting += (world.count("log/", ".log") > 5) as usize;
            let checkpoints: Vec<String> = world.disk.names().into_iter().filter(|name| name.ends_with(".index")).collect();
            if checkpoints.len() < 2 || (world.random)() % 8 > 0 {
                continue;
            }
            assert_eq!(world.reports(), [""; 0]);
            world.disk = world.disk.copy();
            let newest = checkpoints.last().unwrap();
            let length = world.disk.bytes(newest).len();
            world.disk.damage(newest, (world.random)() as usize % length);
            world.engine = Engine::open_on(world.disk.clone(), &world.options).unwrap();
            assert_eq!(world.reports(), ["1 checkpoints can't be read"]);
            world.check();
            starts += 1;
        }
    }
    println!("{starts} starts from the older checkpoint, {removed} segments removed, {waiting} times some waited for a checkpoint");
    crate::enough!(starts > 50 && removed > 300 && waiting > 300);
}

/// Whatever the housekeeper is doing when the store is closed, it stops soon, and what it had half done doesn't count.
#[test]
fn closed_in_the_middle() {
    let mut options = small();
    options.checkpoint_age_ms = 1;
    options.mark_ms = 1;
    options.segment_bytes = 4 << 20;
    options.tail_bytes = 1 << 20;
    let disk = Memory::default();
    let mut engine = Engine::open_on(disk.clone(), &options).unwrap();
    let mut random = crate::random(8);
    let mut truths: BTreeMap<u32, Truth> = BTreeMap::new();
    let submit = |engine: &Engine<Memory>, batch: Batch| {
        while let Err(error) = engine.submit(batch.clone()) {
            assert!(crate::is_for_later(error));
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    let (mut most, mut cut) = (Duration::ZERO, 0);
    for round in 0..40 {
        for _ in 0..if round == 0 { 6000 } else { 20 } {
            let mut batch = Batch::empty();
            let account = engine.reserve_account();
            batch.accounts.push((account, format!("did:plc:{account}")));
            let mut truth = Truth::default();
            batch.commits.push(truth.commit(account, 1, &mut random, 1, 10));
            truths.insert(account, truth);
            submit(&engine, batch);
        }
        std::thread::sleep(Duration::from_micros(random() % 20_000));
        let begun = Instant::now();
        engine.close().unwrap();
        most = most.max(begun.elapsed());
        let done = disk.done();
        let count = |start: &str, end: &str| done.iter().filter(|done| done.starts_with(start) && done.ends_with(end)).count();
        cut += count("create index/", ".new") - count("rename index/", ".index");
        engine = Engine::open_on(disk.clone(), &options).unwrap();
        assert!(engine.accounts_after(None, usize::MAX).iter().map(|it| &it.0).eq(truths.keys()));
        for (account, truth) in truths.iter().step_by(97) {
            check(&engine.view(*account, Reads::Wait).unwrap(), truth);
        }
    }
    println!("{cut} of 40 were closed during a checkpoint. It took {most:?} at most");
    assert!(cut > 5);
}
