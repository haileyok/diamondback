//! A repository that comes as a whole, among what else happens in the store. What crashes make of it is in `crashes.rs`.

use super::*;
use store::load::Refused;
use store::{Commit, Head};

type Load = store::load::Load<Memory>;

/// A first repository for this account, that isn't there yet.
fn repository(world: &mut World, account: u32, keys: &[&str]) -> Commit {
    world.rev += 1;
    let records = keys.iter().map(|key| (key.as_bytes().to_vec(), Some(format!("this is {key}").into_bytes()))).collect();
    world.truths.get_mut(&account).unwrap().commit_these(account, world.rev, records)
}

fn head(commit: &Commit) -> Head {
    Head { commit: commit.cid, rev: commit.rev, data: commit.data }
}

fn begin(world: &World, commit: &Commit) -> Load {
    world.engine.load(commit.account, head(commit)).unwrap_or_else(|_| panic!("it doesn't begin"))
}

fn blocks(load: &mut Load, commit: &Commit) {
    load.block(&commit.cid, &commit.commit_block).unwrap();
    for (cid, node) in &commit.new_nodes {
        load.block(cid, node).unwrap();
    }
}

/// All of them, but for the last `left`. Gives the place of the last one.
fn records(load: &mut Load, commit: &Commit, left: usize) -> u64 {
    let mut at = 0;
    for change in &commit.changes[..commit.changes.len() - left] {
        let (cid, bytes) = change.record.as_ref().unwrap();
        at = load.record(&change.key, cid, bytes).unwrap();
    }
    at
}

fn tables(load: &mut Load) {
    while !load.end_base(1 << 10).unwrap() {}
}

/// The rows that there are stay as they are.
fn rows(load: &mut Load) {
    assert!(load.begin_rows(None).is_ok());
    while !load.rows(1 << 10, &mut |old| Some(old.value)).unwrap() {}
}

fn last_batch(commit: &Commit) -> Batch {
    Batch { commits: vec![Commit { changes: vec![], new_nodes: vec![], ..commit.clone() }], ..Batch::empty() }
}

fn files_of(world: &World, account: u32) -> Vec<String> {
    let is_its = |name: &String| name.strip_prefix("accounts/").is_some_and(|name| names::parse_file(&name[3..]).unwrap().0 == account);
    world.disk.names().into_iter().filter(is_its).collect()
}

/// Whoever calls it has to keep to the order, and hears of it otherwise. What is wrong in a file nobody would notice before a lookup goes wrong.
#[test]
fn parts_in_a_wrong_order() {
    let mut world = World::new(1, small());
    let mut commits: Vec<Commit> = Vec::new();
    for _ in 0..12 {
        let account = world.create();
        commits.push(repository(&mut world, account, &["c/a", "c/b", "c/c"]));
    }
    world.engine.keep();
    let mut next = || commits.pop().unwrap();
    let record = |commit: &Commit, i: usize| {
        let change = &commit.changes[i];
        let (cid, bytes) = change.record.clone().unwrap();
        (change.key.clone(), cid, bytes)
    };

    // The commit is first, and then a record can come.
    let commit = next();
    let mut load = begin(&world, &commit);
    let (key, cid, bytes) = record(&commit, 0);
    assert!(load.block(&commit.new_nodes[0].0, &commit.new_nodes[0].1).is_err());
    assert!(load.record(&key, &cid, &bytes).is_err());
    assert!(load.begin_rows(None).is_err() && load.rows(1, &mut |_| None).is_err());

    // Each key comes once, and in its order.
    for (first, then) in [(1, 0), (1, 1)] {
        let commit = next();
        let mut load = begin(&world, &commit);
        blocks(&mut load, &commit);
        let (one, two) = (record(&commit, first), record(&commit, then));
        load.record(&one.0, &one.1, &one.2).unwrap();
        assert!(load.record(&two.0, &two.1, &two.2).is_err(), "{first} {then}");
    }

    // Another key has the record that stands at that place, and no other.
    let commit = next();
    let mut load = begin(&world, &commit);
    blocks(&mut load, &commit);
    let (one, two) = (record(&commit, 0), record(&commit, 1));
    let at = load.record(&one.0, &one.1, &one.2).unwrap();
    assert!(load.again(&two.0, &two.1, &two.2, at).is_err());

    // Rows are of one kind, and none of a kind that nobody has named.
    for kinds in [["m/", "m/x"], ["m/x", "m/"], ["m/", "m/"]] {
        let mut load = begin(&world, &next());
        load.begin_kind(kinds[0].as_bytes(), b"").unwrap();
        assert!(load.begin_kind(kinds[1].as_bytes(), b"").is_err(), "{kinds:?}");
        load.begin_kind(b"n/", b"").unwrap();
        assert!(load.row(b"o/", b"1").is_err());
    }

    // The last batch has this commit, whose records it leaves out, and no other.
    let commit = next();
    let mut load = begin(&world, &commit);
    blocks(&mut load, &commit);
    records(&mut load, &commit, 0);
    assert!(matches!(load.submit(last_batch(&commit), &[]), Err(Refused::Disk(_))), "without its tables");
    tables(&mut load);
    assert!(matches!(load.submit(last_batch(&commit), &[]), Err(Refused::Disk(_))), "without its rows");
    rows(&mut load);
    let other = next();
    let wrong: [fn(&mut Commit, &Commit); 5] = [
        |commit, other| commit.cid = other.cid,
        |commit, other| commit.rev = other.rev,
        |commit, _| commit.data = commit.cid,
        |commit, other| commit.account = other.account,
        |commit, other| commit.changes = other.changes.clone(),
    ];
    for (i, change) in wrong.iter().enumerate() {
        let mut batch = last_batch(&commit);
        change(&mut batch.commits[0], &other);
        assert!(matches!(load.submit(batch, &[]), Err(Refused::Store(SubmitError::Malformed))), "{i}");
    }
    assert!(matches!(load.submit(Batch::empty(), &[]), Err(Refused::Store(SubmitError::Malformed))));
    assert!(load.submit(last_batch(&commit), &[]).is_ok());
    drop(load);
    assert!(is_right(&world.engine.view(commit.account, Reads::Wait).unwrap(), &world.truths[&commit.account]));
}

/// A large file puts its pages of keys aside, 256 at a time. The order holds from one lot to the next.
#[test]
fn a_smaller_key_after_so_many_pages() {
    let mut world = World::new(2, Options::new());
    let account = world.create();
    let commit = repository(&mut world, account, &["c/a"]);
    let (cid, bytes) = commit.changes[0].record.clone().unwrap();
    world.engine.keep();
    // With keys of 800 bytes there are four or five on a page.
    for count in [4 * 256 - 1, 4 * 256, 4 * 256 + 1, 5 * 256 - 1, 5 * 256, 5 * 256 + 1] {
        let mut load = begin(&world, &commit);
        blocks(&mut load, &commit);
        let key = |i: usize| format!("{i:06}{}", "k".repeat(800)).into_bytes();
        let at = load.record(&key(1), &cid, &bytes).unwrap();
        for i in 2..=count {
            load.again(&key(i), &cid, &bytes, at).unwrap();
        }
        assert!(load.again(&key(0), &cid, &bytes, at).is_err(), "after {count}");
    }
}

/// A backup that never has a file
#[derive(Default)]
struct Slow(Mutex<Vec<String>>);

impl store::ship::Copier for Slow {
    fn may_begin(&self) -> bool {
        true
    }

    fn begin(&self, paths: &[String]) {
        self.0.lock().unwrap().extend(paths.iter().cloned());
    }

    fn is_there(&self, _: &[String]) -> bool {
        false
    }

    fn deleted(&self, _: store::Position) {}
}

/// It is done once it is on this disk. A backup hears of both files, of the first before the second is there, and nobody waits until it has them.
#[test]
fn it_waits_for_no_copies() {
    let slow = Arc::new(Slow::default());
    let mut world = World::new(5, Options { copier: Some(slow.clone()), ..Options::new() });
    let account = world.create();
    world.engine.keep();
    let commit = repository(&mut world, account, &["c/a"]);
    let mut load = begin(&world, &commit);
    let heard = || slow.0.lock().unwrap().len();
    let before = heard();
    blocks(&mut load, &commit);
    records(&mut load, &commit, 0);
    tables(&mut load);
    load.settle().unwrap();
    assert_eq!(heard(), before + 1);
    rows(&mut load);
    let now = world.now();
    assert!(load.submit(last_batch(&commit), &[]).is_ok());
    assert_eq!((heard(), world.now()), (before + 2, now));
    drop(load);
    assert!(is_right(&world.engine.view(account, Reads::Wait).unwrap(), &world.truths[&account]));
}

/// The beginnings of the pages go aside with them, and come together again behind all of them under one sum, whatever their lengths are. How much of them the open files have in memory is known before
/// the files count. What neighbours have in common makes them long, and here that is 500 bytes.
#[test]
fn beginnings_of_many_pages() {
    for length in [500, 501, 502, 503] {
        let mut world = World::new(4, Options::new());
        let account = world.create();
        world.engine.keep();
        let commit = repository(&mut world, account, &["c/a"]);
        let mut load = begin(&world, &commit);
        blocks(&mut load, &commit);
        records(&mut load, &commit, 0);
        load.begin_kind(b"m/", b"v").unwrap();
        // About thirteen stand on a page, and 256 pages go aside at once.
        let key = |i: u32| format!("{}{i:04}{}", "k".repeat(length), "z".repeat(290));
        for i in 0..8_000 {
            load.row(b"m/", key(i * 7 % 8_000).as_bytes()).unwrap();
        }
        tables(&mut load);
        rows(&mut load);
        let said = load.fences();
        assert!(load.submit(last_batch(&commit), &[]).is_ok());
        drop(load);
        let view = world.engine.view(account, Reads::Wait).unwrap();
        // Each of the two files has the sum of eight bytes beside them.
        assert_eq!(view.fences().unwrap(), said + 2 * 8);
        assert!(said > 2 * 256 * 500 && said < world.engine.most_fences(), "{said}");
        let (mut last, mut count) = (None, 0);
        loop {
            let page = view.scan_meta(b"m/", last.as_deref(), 500).unwrap();
            for (found, value) in &page {
                assert!(found == format!("m/{}", key(count)).as_bytes() && value == b"v", "{count}");
                count += 1;
            }
            let Some((key, _)) = page.last() else { break };
            last = Some(key.clone());
        }
        assert_eq!(count, 8_000);
        for i in [0, 1, 3_999, 7_999] {
            assert_eq!(view.meta(format!("m/{}", key(i)).as_bytes()).unwrap().as_deref(), Some(&b"v"[..]));
        }
    }
}

/// The rows that come stand between those that there are, and take the place of all of their kind. Some of the old ones are in files by then, and others aren't.
#[test]
fn rows_among_others() {
    for is_in_files in [false, true] {
        let mut world = World::new(3, small());
        let account = world.create();
        for key in ["a", "m/a", "m/old", "m/zz", "n", "o/0", "o/00", "oo", "zz"] {
            world.set_row(account, key, Some("old"));
        }
        world.set_row(account, "gone", Some("old"));
        world.set_row(account, "gone", None);
        if is_in_files {
            world.pass(2 * DAY);
            world.set_row(account, "b", Some("new"));
            world.set_row(account, "zz", None);
            world.set_row(account, "zzz", Some("new"));
        }
        world.engine.keep();
        let commit = repository(&mut world, account, &["c/a", "c/b"]);
        let mut load = begin(&world, &commit);
        blocks(&mut load, &commit);
        load.begin_kind(b"m/", b"one").unwrap();
        load.begin_kind(b"o/", b"two").unwrap();
        load.begin_kind(b"p/", b"none").unwrap();
        // In any order, and more than once
        for (kind, key) in [("m/", "c"), ("o/", "1"), ("m/", "a"), ("m/", "c"), ("o/", "0"), ("m/", "b"), ("m/", "c")] {
            load.row(kind.as_bytes(), key.as_bytes()).unwrap();
        }
        records(&mut load, &commit, 0);
        tables(&mut load);
        assert!(load.begin_rows(None).is_ok());
        let mut seen = Vec::new();
        let mut change = |old: store::Old| {
            seen.push(String::from_utf8(old.key.to_vec()).unwrap());
            match old.key {
                b"n" => None,
                b"oo" => Some(b"changed".to_vec()),
                _ => Some(old.value),
            }
        };
        while !load.rows(1, &mut change).unwrap() {}
        let stays: &[&str] = if is_in_files { &["a", "b", "n", "oo", "zzz"] } else { &["a", "n", "oo", "zz"] };
        assert_eq!(seen, stays);
        assert!(load.submit(last_batch(&commit), &[]).is_ok());
        drop(load);
        let truth = &mut world.truths.get_mut(&account).unwrap().rows;
        truth.retain(|key, _| !key[1..].starts_with(b"m/") && !key[1..].starts_with(b"o/") && key[1..] != *b"n");
        truth.insert(is(ROW, b"oo"), b"changed".to_vec());
        for (key, value) in [("m/a", "one"), ("m/b", "one"), ("m/c", "one"), ("o/0", "two"), ("o/1", "two")] {
            truth.insert(is(ROW, key.as_bytes()), value.into());
        }
        world.check();
        world.restart(false);
        world.check();
        world.pass(3 * DAY);
        world.check();
        world.is_tidy();
    }
}

/// Whatever ends it on the way, the files that it has begun go. The base of one that has come stays as it is for as long as nobody writes.
#[test]
fn files_that_it_leaves() {
    let mut world = World::new(4, small());
    let account = world.create();
    world.set_row(account, "a", Some("row"));
    world.pass(2 * DAY);
    let before = files_of(&world, account);
    assert_eq!(before.len(), 1);
    // So many that the housekeeper keeps a base for them.
    let keys: Vec<String> = (0..200).map(|i| format!("c/{i}")).collect();
    let commit = repository(&mut world, account, &keys.iter().map(String::as_str).collect::<Vec<_>>());
    let steps: [fn(&mut Load, &Commit); 5] = [
        blocks,
        |load, commit| drop(records(load, commit, 0)),
        |load, _| tables(load),
        |load, _| rows(load),
        |load, commit| assert!(load.submit(last_batch(commit), &[]).is_ok()),
    ];
    for count in 0..=steps.len() {
        let mut load = begin(&world, &commit);
        for step in &steps[..count] {
            step(&mut load, &commit);
        }
        assert!(files_of(&world, account).len() > before.len());
        drop(load);
        if count < steps.len() {
            assert_eq!(files_of(&world, account), before, "{count}");
            world.restart(count % 2 == 0);
            world.engine.keep();
        }
    }
    let come: Vec<String> = files_of(&world, account).into_iter().filter(|name| name.ends_with(".base")).collect();
    world.pass(HOUR);
    world.check();
    world.is_tidy();
    let after = files_of(&world, account);
    assert!(after.len() == 2 && !after.contains(&before[0]) && after[..1] == come);
    // Nothing in the new base has to be forgotten.
    world.pass(30 * DAY);
    assert_eq!(files_of(&world, account)[0], after[0]);
    world.check();
}

/// The housekeeper leaves the account alone meanwhile, or the rows would have to be written again. But he needs the memory in the end.
#[test]
fn the_housekeeper_waits_for_it() {
    let mut world = World::new(5, small());
    let account = world.create();
    let commit = repository(&mut world, account, &["c/a", "c/b"]);
    world.engine.keep();
    let mut load = begin(&world, &commit);
    blocks(&mut load, &commit);
    let begun = files_of(&world, account);
    world.set_row(account, "a", Some("row"));
    world.pass(3 * DAY);
    assert_eq!(files_of(&world, account), begun);
    // Another one of the same time has files by now.
    let other = world.create();
    world.set_row(other, "a", Some("row"));
    world.pass(3 * DAY);
    assert_eq!((files_of(&world, account), files_of(&world, other).len()), (begun.clone(), 1));

    // Nothing goes on if all that waits is this account's.
    for i in 0..2000 {
        world.set_row(account, &format!("r/{i:04}{}", "x".repeat(100)), Some(""));
    }
    world.pass(HOUR);
    let now = files_of(&world, account);
    assert!(now.len() > begun.len(), "{now:?}");
    records(&mut load, &commit, 0);
    tables(&mut load);
    rows(&mut load);
    assert!(load.submit(last_batch(&commit), &[]).is_ok());
    drop(load);
    world.pass(HOUR);
    world.check();
    world.is_tidy();
}
