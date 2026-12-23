//! Many values at once give what each of them gives by itself, wherever they stand: in the log in any order, in several of its files, in a top or a base.

use crate::measure::{Account, Nodes, batch, text};
use crate::sim::{Random, Sim, What};
use cbor::{Cid, Codec};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use store::table::HEADER;
use store::{Change, Engine, Listed, Options, ReadError, Reads, SubmitError};
use syntax::Tid;

type View = store::view::View<Sim>;
type Export = store::export::Export<Sim>;
type Map = BTreeMap<Vec<u8>, Vec<u8>>;

const HOUR: u64 = 3_600_000;

struct World {
    random: Random,
    seed: u64,
    disk: Sim,
    clock: Arc<AtomicU64>,
    reports: Arc<Mutex<Vec<String>>>,
    engine: Engine<Sim>,
    account: Account,
    rev: u64,
    records: Map,
    rows: Map,
}

impl World {
    fn new(seed: u64) -> World {
        World::with(seed, Options::new())
    }

    fn with(seed: u64, mut options: Options) -> World {
        // Here it is about what is read from the disk.
        options.recent_bytes = 0;
        let clock = Arc::new(AtomicU64::new(1_780_000_000_000));
        let reports: Arc<Mutex<Vec<String>>> = Arc::default();
        let (time, told) = (clock.clone(), reports.clone());
        options.by_hand = true;
        options.segment_bytes = 1 << 20;
        options.base_bytes = 16 << 10;
        options.clock = Arc::new(move || time.load(Ordering::Relaxed));
        options.steady = crate::forwards(options.clock.clone());
        options.report = Arc::new(move |text| told.lock().unwrap().push(text.to_string()));
        let disk = Sim::new(seed);
        let engine = Engine::open_on(disk.clone(), &options).unwrap();
        let account = Account::new(engine.reserve_account());
        let (records, rows) = (Map::new(), Map::new());
        let mut world = World { random: Random::new(seed), seed, disk, clock, reports, engine, account, rev: 1 << 20, records, rows };
        world.write(Vec::new(), Vec::new());
        world
    }

    fn write(&mut self, records: Vec<(Vec<u8>, Option<Vec<u8>>)>, rows: Vec<(Vec<u8>, Option<Vec<u8>>)>) {
        self.rev += 1;
        for (map, changes) in [(&mut self.records, &records), (&mut self.rows, &rows)] {
            for (key, value) in changes {
                match value {
                    Some(value) => map.insert(key.clone(), value.clone()),
                    None => map.remove(key),
                };
            }
        }
        let is_first = self.account.head.is_none();
        let (commit, mut event) = self.account.write(records, &mut self.seed, self.rev, None::<&Nodes>);
        event.time_ms = self.clock.load(Ordering::Relaxed);
        let mut batch = batch(commit, event);
        batch.meta = rows.into_iter().map(|(key, value)| (self.account.number, key, value)).collect();
        if is_first {
            batch.accounts.push((self.account.number, format!("did:plc:many{}", self.account.number)));
        }
        while let Err(error) = self.engine.submit(batch.clone()) {
            // The next file of the log is the housekeeper's to make.
            assert_eq!(error, SubmitError::NotYet);
            self.engine.keep();
        }
        // Some still wait for the disk when they are asked for.
        while !self.random.one_in(8) && self.engine.sync() {}
    }

    /// Records whose keys and places follow on each other.
    fn neighbours(&mut self, count: usize) {
        for first in (0..count).step_by(1000) {
            let mut records = Vec::new();
            for number in first..count.min(first + 1000) {
                let mut value = Vec::new();
                cbor::write_bytes(&text(&mut self.seed, 200), &mut value);
                records.push((format!("app.bsky.feed.like/{number:05}").into_bytes(), Some(value)));
            }
            self.write(records, Vec::new());
        }
        while self.engine.sync() {}
    }

    /// A record as large as most are, or one that is much larger, or hardly anything.
    fn value(&mut self) -> Vec<u8> {
        let length = match self.random.below(30) {
            0 => self.random.below(90_000),
            1 => 0,
            _ => 100 + self.random.below(500),
        };
        let mut value = Vec::new();
        cbor::write_bytes(&text(&mut self.seed, length), &mut value);
        value
    }

    /// Some of 400 keys, in any order, and now and then many neighbours.
    fn step(&mut self) {
        let (count, first) = if self.random.one_in(6) { (100, Some(self.random.below(300))) } else { (1 + self.random.below(4), None) };
        let mut keys: Vec<usize> = (0..count).map(|index| first.map_or_else(|| self.random.below(400), |first| first + index)).collect();
        keys.sort();
        keys.dedup();
        let mut records = Vec::new();
        for key in keys {
            let key = format!("app.bsky.feed.{}/{key:05}", if key < 200 { "like" } else { "post" }).into_bytes();
            if !self.random.one_in(5) {
                records.push((key, Some(self.value())));
            } else if self.records.contains_key(&key) {
                records.push((key, None));
            }
        }
        let mut rows = Vec::new();
        for _ in 0..self.random.below(3) {
            let key = format!("row/{:03}", self.random.below(100)).into_bytes();
            let value = if self.random.one_in(5) { None } else { Some(text(&mut self.seed, 40)) };
            // Empty rows take no place.
            let value = if self.random.one_in(10) { Some(Vec::new()) } else { value };
            if rows.iter().all(|(other, _)| *other != key) {
                rows.push((key, value));
            }
        }
        self.write(records, rows);
    }

    /// Lets the housekeeper write what the log has.
    fn to_files(&mut self) {
        while self.engine.sync() {}
        let mut hours = 0;
        while self.engine.figures().tail > 0 {
            hours += 1;
            assert!(hours < 1000, "the log's part never becomes less: {:?}", self.engine.figures());
            self.clock.fetch_add(HOUR, Ordering::Relaxed);
            self.engine.keep();
            while self.engine.sync() {}
        }
    }

    fn view(&self, reads: Reads) -> View {
        self.engine.view(self.account.number, reads).unwrap()
    }
}

/// What a list has to be, from what the test knows.
fn listed(all: &Map, prefix: &[u8], after: Option<&[u8]>, limit: usize, bytes: usize, reverse: bool) -> (Vec<(Vec<u8>, Vec<u8>)>, bool) {
    let mut wanted: Vec<_> = all.iter().filter(|(key, _)| key.starts_with(prefix)).collect();
    if reverse {
        wanted.reverse();
    }
    wanted.retain(|(key, _)| after.is_none_or(|after| if reverse { key.as_slice() < after } else { key.as_slice() > after }));
    let mut found = Vec::new();
    let mut size = 0;
    for (key, value) in wanted {
        found.push((key.clone(), value.clone()));
        size += value.len();
        if found.len() == limit || size >= bytes {
            return (found, true);
        }
    }
    (found, false)
}

fn values(listed: Listed) -> (Vec<(Vec<u8>, Vec<u8>)>, bool) {
    (listed.records.into_iter().map(|(key, record)| (key, record.bytes)).collect(), listed.is_full)
}

/// Asks for some lists, and for each key by itself.
fn check(view: &View, records: &Map, rows: &Map, random: &mut Random, is_cold: bool) -> usize {
    let mut count = 0;
    for (key, value) in records {
        match view.record(key) {
            Ok(record) => assert_eq!(record.map(|record| record.bytes).as_ref(), Some(value)),
            error => assert!(is_cold && error.is_err_and(|error| error == ReadError::Cold)),
        }
    }
    for _ in 0..12 {
        let prefix: &[u8] = *random.pick(&[b"".as_slice(), b"app.bsky.feed.like/", b"app.bsky.feed.post/", b"app.bsky.feed.post/003"]);
        let after = format!("app.bsky.feed.{}/{:05}", random.pick(&["like", "post"]), random.below(400));
        let after = if random.one_in(2) { Some(after.as_bytes()) } else { None };
        let (limit, reverse) = (1 + random.below(200), random.one_in(2));
        let bytes = if random.one_in(3) { random.below(60_000) } else { usize::MAX };
        match view.list(prefix, after, limit, bytes, reverse) {
            Ok(found) => {
                let found = values(found);
                assert!(found == listed(records, prefix, after, limit, bytes, reverse), "{prefix:?} {after:?} {limit} {bytes} {reverse}");
                count += found.0.len();
            }
            Err(error) => assert!(is_cold && error == ReadError::Cold),
        }
    }
    match view.scan_meta(b"row/", None, 60) {
        Ok(found) => assert_eq!(found, listed(rows, b"row/", None, 60, usize::MAX, false).0),
        Err(error) => assert!(is_cold && error == ReadError::Cold),
    }
    count
}

#[test]
fn the_same_as_one_by_one() {
    let (mut found, mut cold) = (0, 0);
    for seed in crate::seeds(0, 6) {
        let mut world = World::new(seed);
        let mut old = Vec::new();
        for round in 0..90 {
            world.step();
            if round % 40 == 39 {
                world.to_files();
            }
            if round % 5 == 0 {
                found += check(&world.view(Reads::Cached), &world.records, &world.rows, &mut world.random, false);
            }
            if round % 25 == 24 {
                old.push((world.view(Reads::Wait), world.records.clone(), world.rows.clone()));
            }
        }
        for (view, records, rows) in &old {
            found += check(view, records, rows, &mut world.random, false);
        }
        // If anything isn't in memory, the answer is the whole one or `Cold`, and never a part.
        world.disk.cold(3);
        cold += check(&world.view(Reads::Cached), &world.records, &world.rows, &mut world.random, true);
        assert_eq!(*world.reports.lock().unwrap(), Vec::<String>::new());
    }
    println!("{found} records in lists that may read, {cold} in lists that sometimes couldn't");
    crate::enough!(found > 10_000 && cold > 0);
}

/// Neighbours come with few reads, and no read gives much more than what was asked for.
#[test]
fn reads_that_are_saved() {
    let mut world = World::new(1);
    world.neighbours(300);
    let count = |world: &World| {
        let view = world.view(Reads::Cached);
        view.list(b"", None, 1, usize::MAX, false).ok().unwrap();
        let before = world.disk.reads();
        assert_eq!(view.list(b"", None, 100, usize::MAX, true).ok().unwrap().records.len(), 100);
        world.disk.reads() - before
    };
    // 100 records with their CIDs and keys in 28 KB.
    assert_eq!(count(&world), 1, "from the log");
    world.to_files();
    // Two or three pages of keys come first.
    assert!(count(&world) <= 4, "from a file: {}", count(&world));
}

/// Of a hundred that come with one read, one is damaged. It takes no other with it, and the owner hears of that place alone.
#[test]
fn a_damaged_one_among_good_ones() {
    for is_in_file in [false, true] {
        let mut world = World::new(2);
        world.neighbours(100);
        if is_in_file {
            world.to_files();
        }
        let (bad, value) = world.records.iter().nth(50).map(|(key, value)| (key.clone(), value.clone())).unwrap();
        let folder = if is_in_file { "accounts/" } else { "log/" };
        let mut places = Vec::new();
        for path in world.disk.files().into_keys().filter(|path| path.starts_with(folder)) {
            let bytes = world.disk.bytes(&path);
            // The event has it as well.
            places.extend(bytes.windows(value.len()).position(|part| part == value).map(|at| (path, at)));
        }
        assert_eq!(places.len(), 1);
        world.disk.flip(&places[0].0, places[0].1 + 100, 1);

        let view = world.view(Reads::Cached);
        for (key, value) in &world.records {
            let there = view.record(key).map(|record| record.map(|record| record.bytes));
            assert_eq!(there, if *key == bad { Err(ReadError::Failed) } else { Ok(Some(value.clone())) });
        }
        world.reports.lock().unwrap().clear();
        let view = world.view(Reads::Cached);
        let up = view.list(b"", None, 50, usize::MAX, false).map(values);
        assert_eq!(up, Ok(listed(&world.records, b"", None, 50, usize::MAX, false)));
        let down = view.list(b"", None, 49, usize::MAX, true).map(values);
        assert_eq!(down, Ok(listed(&world.records, b"", None, 49, usize::MAX, true)));
        assert_eq!(world.reports.lock().unwrap().len(), 0);
        assert!(matches!(view.list(b"", None, 51, usize::MAX, false), Err(ReadError::Failed)));
        // An export gives all that is in front of it.
        let mut export = view.export(None);
        let mut car = Vec::new();
        let end = loop {
            match export.next(1000, Reads::Cached) {
                Ok(Some(bytes)) => {
                    car.extend(bytes);
                    assert!(car.len() < crate::ENDLESS, "an export without an end");
                }
                end => break end,
            }
        };
        assert!(matches!(end, Err(ReadError::Failed)));
        if !is_in_file {
            let given = world.records.iter().take_while(|(_, value)| car.windows(value.len()).any(|part| part == value.as_slice())).count();
            assert_eq!(given, 50);
        }
    }
}

/// A node that isn't there is damage for whoever may wait, also if others had the account's files closed during the search for it. Told as `Cold` it would look as if one only had to
/// ask again.
#[test]
fn a_missing_node_in_files_that_close() {
    let mut options = Options::new();
    options.recent_bytes = 0;
    options.open_files = 2;
    let mut world = World::with(6, options);
    let mut accounts = Vec::new();
    for _ in 0..5 {
        world.neighbours(50);
        accounts.push(std::mem::replace(&mut world.account, Account::new(world.engine.reserve_account())));
    }
    world.to_files();
    world.account = accounts.remove(0);
    world.rev += 1;
    let key = b"app.bsky.feed.like/00007".to_vec();
    let (mut commit, event) = world.account.write(vec![(key.clone(), None)], &mut world.seed, world.rev, None::<&Nodes>);
    commit.data = Cid::of(Codec::DagCbor, b"nowhere");
    world.engine.submit(batch(commit, event)).unwrap();

    let mut export = world.view(Reads::Cached).export(None);
    assert!(matches!(export.next(1, Reads::Wait), Ok(Some(_))), "the commit");
    let others: Vec<View> = accounts.iter().map(|account| world.engine.view(account.number, Reads::Wait).unwrap()).collect();
    let was_there = Arc::new(AtomicU64::new(0));
    let there = was_there.clone();
    // From now on nothing can be opened without waiting.
    world.disk.cold(256);
    world.disk.at_read(&store::names::folder(world.account.number), move || {
        for view in &others {
            there.fetch_add(view.record(&key).unwrap().is_some() as u64, Ordering::Relaxed);
        }
    });
    assert_eq!(export.next(1, Reads::Wait), Err(ReadError::Failed));
    assert_eq!(was_there.load(Ordering::Relaxed), 4, "the others' files weren't opened");
}

fn whole(mut export: Export, reads: Reads) -> Result<usize, ReadError> {
    let mut length = 0;
    while let Some(piece) = export.next(1 << 16, reads)? {
        length += piece.len();
    }
    Ok(length)
}

/// A repo without a block that its tree needs, or with a tree that doesn't say what the tables say, is told to the owner by the account's number and the CID or the key. Each
/// once, whoever asks for it and how often, and never by a search that didn't come to its end.
#[test]
fn what_a_tree_needs_is_told_once() {
    let key = b"app.bsky.feed.like/00007".to_vec();
    let last = b"app.bsky.feed.post/00001".to_vec();
    let nowhere = Cid::of(Codec::DagCbor, b"nowhere");
    let record = || (Cid::of(Codec::DagCbor, b"\x41a"), b"\x41a".to_vec());
    for (case, says) in [
        ("no root", format!("its tree needs the block {}, and that isn't there", nowhere.to_text())),
        ("no record", "its tree and its list of records differ at app.bsky.feed.post/00001".to_string()),
        ("one record more", "its tree and its list of records differ at app.bsky.feed.post/00001".to_string()),
        ("another record", "its tree and its list of records differ at app.bsky.feed.like/00007".to_string()),
    ] {
        for in_files in [false, true] {
            let mut world = World::new(8);
            world.neighbours(50);
            if in_files {
                world.to_files();
            }
            world.rev += 1;
            let change = match case {
                "no record" => (last.clone(), Some(record().1)),
                "another record" => (key.clone(), Some(record().1)),
                _ => (key.clone(), None),
            };
            let (mut commit, event) = world.account.write(vec![change], &mut world.seed, world.rev, None::<&Nodes>);
            match case {
                "no root" => commit.data = nowhere,
                "no record" => commit.changes.clear(),
                "one record more" => commit.changes.push(Change { key: last.clone(), record: Some(record()) }),
                _ => commit.changes[0].record = Some((Cid::of(Codec::DagCbor, b"\x41b"), b"\x41b".to_vec())),
            }
            world.engine.submit(batch(commit, event)).unwrap();
            while world.engine.sync() {}
            let (told, number) = (world.reports.clone(), world.account.number);
            let told = || std::mem::take(&mut *told.lock().unwrap());
            assert_eq!(told(), [""; 0]);

            world.disk.cold(256);
            assert_eq!(whole(world.view(Reads::Cached).export(None), Reads::Cached), Err(ReadError::Cold), "{case}");
            assert_eq!(told(), [""; 0], "{case}: nobody has looked everywhere yet");
            world.disk.cold(0);
            // What came after a rev, or the whole of it. The one that is asked first tells the owner, and the other one has nothing to add.
            let before = Some(Tid::from_u64(world.rev - 1));
            let mut is_told = false;
            for since in if in_files { [before, None] } else { [None, before] } {
                for round in 0..50 {
                    let reads = if round % 2 == 0 { Reads::Wait } else { Reads::Cached };
                    let answer = whole(world.view(reads).export(since), reads);
                    // The tree doesn't lead to a record that only the tables have.
                    let is_seen = since.is_none() || case != "one record more";
                    assert_eq!(answer.err(), is_seen.then_some(ReadError::Failed), "{case}");
                    let news = if is_seen && !is_told { vec![format!("account {number} is damaged: {says}")] } else { Vec::new() };
                    assert_eq!(told(), news, "{case}, in files: {in_files}");
                    is_told |= is_seen;
                }
            }
        }
    }
}

/// A read of several that fails is made again for each of them.
#[test]
fn a_read_that_fails_once() {
    let mut world = World::new(3);
    world.neighbours(20);
    let wanted = listed(&world.records, b"", None, 200, usize::MAX, false);
    let view = world.view(Reads::Wait);
    world.disk.fail(What::Read, "log/", 0, 1);
    assert!(view.list(b"", None, 200, usize::MAX, false).map(values) == Ok(wanted));
    assert!(!world.disk.is_about_to_fail());
}

/// The blocks of a CAR in their order, without what is in front of them.
fn blocks(car: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    let next = |at: usize| encoding::varint_decode(&car[at..]).map(|(size, used)| (at + used, at + used + size as usize));
    let mut at = next(0).unwrap().1;
    let mut found = Vec::new();
    while let Some((start, end)) = next(at) {
        found.push((car[start..start + 36].to_vec(), car[start + 36..end].to_vec()));
        at = end;
    }
    found
}

/// Sorted, as a file has all nodes first, and a walk gives each record where it meets it.
fn export(view: &View) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut export = view.export(None);
    let mut car = Vec::new();
    while let Some(bytes) = export.next(10_000, Reads::Wait).ok().unwrap() {
        car.extend(bytes);
        assert!(car.len() < crate::ENDLESS, "an export without an end");
    }
    let mut blocks = blocks(&car);
    blocks.sort();
    blocks
}

/// A whole export after a change goes along the file, and is what it would be from the log.
#[test]
fn an_export_along_the_files() {
    let mut world = World::new(4);
    let mut twin = World::new(4);
    // The other one never writes a file.
    for step in 0..60 {
        for world in [&mut world, &mut twin] {
            if step == 0 {
                world.neighbours(1000);
            } else {
                world.step();
            }
        }
        if step == 0 || step == 40 {
            world.to_files();
        }
        assert!(export(&world.view(Reads::Wait)) == export(&twin.view(Reads::Wait)), "step {step}");
    }

    // One commit after the files were written.
    let mut world = World::new(5);
    world.neighbours(3000);
    world.to_files();
    let root = world.account.head.unwrap().data;
    let key = world.records.keys().nth(1500).unwrap().clone();
    let value = world.value();
    world.write(vec![(key, Some(value))], Vec::new());
    let view = world.view(Reads::Cached);
    let before = world.disk.reads();
    let whole = export(&view);
    let reads = world.disk.reads() - before;
    println!("{} blocks with {reads} reads", whole.len());
    assert!(whole.len() > 3700 && reads < 150);

    // The old root is damaged. Nobody needs it, though it stands among those that are read together.
    let path = world.disk.files().into_keys().find(|path| path.starts_with("accounts/")).unwrap();
    // The header has its CID too.
    let at = HEADER + world.disk.bytes(&path)[HEADER..].windows(36).position(|part| part == root.to_bytes()).unwrap();
    world.disk.flip(&path, at + 50, 1);
    assert!(export(&world.view(Reads::Cached)) == whole);
    assert_eq!(*world.reports.lock().unwrap(), Vec::<String>::new());
}

/// However long the keys are, and however many accounts somebody looks at, open files have only so much in memory. Those that somebody reads all the time stay, and one that has more than
/// all may have is opened once and not for each read.
#[test]
fn what_open_files_have_in_memory() {
    let mut world = World::new(7);
    let mut accounts = Vec::new();
    // Each is larger than the one before.
    for i in 0..30u32 {
        let rows: Vec<_> = (0..100 + 50 * i).map(|n| (format!("x/{:08x}/{}", n.wrapping_mul(0x9e37_79b9), "k".repeat(900)).into_bytes(), Some(vec![1; 5]))).collect();
        for some in rows.chunks(300) {
            let record = text(&mut world.seed, 50);
            world.write(vec![(b"app.bsky.feed.like/1".to_vec(), Some(record))], some.to_vec());
        }
        accounts.push(std::mem::replace(&mut world.account, Account::new(world.engine.reserve_account())));
        (world.records, world.rows) = (Map::new(), Map::new());
    }
    world.to_files();
    let one = |options: &Options, account: &Account| {
        let engine = Engine::open_on(world.disk.kill(), options).unwrap();
        look(&engine, account);
        engine.open_files().1
    };
    fn look(engine: &Engine<Sim>, account: &Account) {
        assert!(engine.view(account.number, Reads::Wait).unwrap().meta(b"nothing").unwrap().is_none());
    }
    let mut options = Options::new();
    options.recent_bytes = 0;
    options.by_hand = true;
    options.segment_bytes = 1 << 20;
    let sizes: Vec<usize> = accounts.iter().map(|account| one(&options, account)).collect();
    assert!(sizes.is_sorted() && sizes[0] > 1000 && sizes[29] > 8 * sizes[0], "{sizes:?}");

    options.open_bytes = sizes[27] + sizes[28] + sizes[29] - 1;
    let disk = world.disk.kill();
    let engine = Engine::open_on(disk.clone(), &options).unwrap();
    for _ in 0..3 {
        for (number, account) in accounts.iter().enumerate() {
            look(&engine, account);
            // Somebody reads this one all the time.
            let before = disk.reads();
            look(&engine, &accounts[3]);
            assert!(number < 3 || disk.reads() == before, "it is still open");
            let (count, bytes) = engine.open_files();
            assert!(bytes <= options.open_bytes && count >= 2, "{count} have {bytes}");
        }
    }

    options.open_bytes = sizes[0];
    let disk = world.disk.kill();
    let engine = Engine::open_on(disk.clone(), &options).unwrap();
    look(&engine, &accounts[1]);
    look(&engine, &accounts[29]);
    assert_eq!(engine.open_files(), (1, sizes[29]));
    let before = disk.reads();
    for _ in 0..10 {
        look(&engine, &accounts[29]);
    }
    assert!(disk.reads() - before < 40, "{}", disk.reads() - before);
}

/// Somebody who writes one record with each commit, into three collections by turns. What an export wants of the log stands all over it then, and it takes that with few reads.
/// It gives the blocks in the order of a walk from the root, whether it reads them this way or another, and says of a damaged one what it says of any.
#[test]
fn an_export_of_single_commits() {
    let mut options = Options::new();
    options.recent_bytes = 0;
    options.segment_bytes = 2 << 20;
    options.node_bytes = 0;
    let mut world = World::with(9, options);
    let write = |world: &mut World, number: usize| {
        let kind = ["like", "like", "post", "like", "follow"][number % 5];
        let value = world.value();
        world.write(vec![(format!("app.bsky.feed.{kind}/{number:05}").into_bytes(), Some(value))], Vec::new());
    };
    for number in 0..1500 {
        write(&mut world, number);
        // Some are changed or deleted, so that not all that a commit brought is still wanted.
        if number % 7 == 3 {
            let key = world.records.keys().nth(world.random.below(world.records.len())).unwrap().clone();
            let value = if number % 2 == 0 { Some(world.value()) } else { None };
            world.write(vec![(key, value)], Vec::new());
        }
        // The same record under two keys is given once.
        if number % 100 == 50 {
            let value = world.records.values().next().unwrap().clone();
            world.write(vec![(format!("app.bsky.feed.twin/{number:05}").into_bytes(), Some(value))], Vec::new());
        }
    }
    while world.engine.sync() {}
    let view = world.view(Reads::Cached);
    let whole = |view: &View, room: usize| {
        let (mut export, mut car) = (view.export(None), Vec::new());
        while let Some(piece) = export.next(room, Reads::Wait)? {
            car.extend(piece);
        }
        Ok::<_, ReadError>(car)
    };
    let before = world.disk.reads();
    let car = whole(&view, 1 << 16).unwrap();
    let reads = world.disk.reads() - before;

    let mut wanted = vec![view.head().unwrap().commit];
    let mut given = std::collections::BTreeSet::new();
    fn walk(view: &View, cid: Cid, wanted: &mut Vec<Cid>, given: &mut std::collections::BTreeSet<[u8; 32]>) {
        wanted.push(cid);
        let node = store::node::read(&view.block(&cid).unwrap().unwrap()).unwrap();
        node.left.into_iter().for_each(|cid| walk(view, cid, wanted, given));
        for entry in node.entries {
            if given.insert(entry.value.digest) {
                wanted.push(entry.value);
            }
            entry.right.into_iter().for_each(|cid| walk(view, cid, wanted, given));
        }
    }
    walk(&view, view.head().unwrap().data, &mut wanted, &mut given);
    let blocks_in_order = blocks(&car);
    println!("{} blocks with {reads} reads", blocks_in_order.len());
    assert!(wanted.len() > 1500 && reads < 250, "{} blocks with {reads} reads", wanted.len());
    assert!(blocks_in_order.iter().map(|(cid, _)| cid.clone()).eq(wanted.iter().map(|cid| cid.to_bytes().to_vec())));
    assert!(blocks_in_order.iter().all(|(cid, block)| Cid::of(Codec::DagCbor, block).to_bytes()[..] == cid[..]));
    for room in [1, 1000, 1 << 20] {
        assert!(whole(&view, room).unwrap() == car, "with room for {room}");
    }
    // An event loop leaves that to a thread that may take its time.
    let mut export = view.export(None);
    assert!(matches!(export.next(1, Reads::Cached), Ok(Some(_))), "the commit");
    assert_eq!(export.next(1 << 16, Reads::Cached), Err(ReadError::Cold));

    // Only four at a time have so much in memory, and all give the same.
    let begun = || {
        let mut export = view.export(None);
        assert!(matches!(export.next(1, Reads::Wait), Ok(Some(_))) && matches!(export.next(1, Reads::Wait), Ok(Some(_))));
        export
    };
    let mut open: Vec<Export> = (0..6).map(|_| begun()).collect();
    let held: Vec<usize> = open.iter().map(|export| export.held()).collect();
    println!("{held:?} bytes held");
    assert!(held[..4].iter().all(|size| *size == held[0]) && held[4] == held[5] && held[4] < held[0] * 9 / 10);
    let mut rest = Vec::new();
    while let Some(piece) = open[5].next(1 << 20, Reads::Wait).unwrap() {
        rest.extend(piece);
    }
    assert!(car.ends_with(&rest) && car.len() - rest.len() < 5000);
    open.remove(0);
    assert_eq!(begun().held(), held[0]);

    // One of them is damaged. What is in front of it still comes, and it doesn't.
    let nodes: Vec<Cid> = wanted[1..].iter().filter(|cid| !given.contains(&cid.digest)).copied().collect();
    for bad in [nodes[nodes.len() / 2], *wanted[1..].iter().rfind(|cid| given.contains(&cid.digest)).unwrap()] {
        // Behind its CID. That alone stands in other blocks too, as a link.
        let block = [&bad.to_bytes()[..], &view.block(&bad).unwrap().unwrap()].concat();
        let mut places = Vec::new();
        for path in world.disk.files().into_keys().filter(|path| path.starts_with("log/")) {
            let bytes = world.disk.bytes(&path);
            let mut from = 0;
            while let Some(at) = bytes[from..].windows(block.len()).position(|part| part == block) {
                places.push((path.clone(), from + at));
                from += at + 1;
            }
        }
        assert!(!places.is_empty());
        for (path, at) in &places {
            world.disk.flip(path, at + 40, 1);
        }
        assert_eq!(whole(&world.view(Reads::Cached), 1000), Err(ReadError::Failed));
        let mut export = world.view(Reads::Cached).export(None);
        let mut found = Vec::new();
        while let Ok(Some(piece)) = export.next(1000, Reads::Wait) {
            found.extend(piece);
        }
        let there = blocks(&found);
        let index = wanted.iter().position(|cid| *cid == bad).unwrap();
        assert!(there[..] == blocks_in_order[..index], "{} of {index} blocks in front of a damaged one", there.len());
        for (path, at) in &places {
            world.disk.flip(path, at + 40, 1);
        }
    }
}
