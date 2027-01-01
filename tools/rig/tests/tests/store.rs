//! What docs/INTERFACES.md promises of a store, for any store. The numbers are those of crates/store/DESIGN.md, "Where INTERFACES.md leaves a
//! choice". Of its 14 points only the 4th has no test here (CIDs are taken on trust), as the model checks them.
use cbor::{Cid, Limits, Value};
use repo::Write;
use rig_tests::*;
use std::collections::BTreeMap;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use store::*;
use syntax::Tid;

const CONFLICT: Option<SubmitError> = Some(SubmitError::Conflict);
const MALFORMED: Option<SubmitError> = Some(SubmitError::Malformed);

type Map = BTreeMap<Vec<u8>, (Cid, Vec<u8>, u64)>;

/// Commits of a few random writes each, over few keys and fewer records, so that keys are deleted, rewritten with what they have, and share blocks.
fn follow_a_map(seed: u64) {
    let store = open(&format!("cold=0.3,sync_ms=0,seed={seed}"));
    let mut random = Random(seed);
    let mut account = Account::new(&store, "a");
    let mut map = Map::new();
    // When each block that the repo has now came to it.
    let mut came: BTreeMap<[u8; 36], u64> = BTreeMap::new();
    let mut views = Vec::new();
    for round in 0..120 {
        let mut chosen: BTreeMap<Vec<u8>, Option<Vec<u8>>> = BTreeMap::new();
        for _ in 0..1 + random.below(6) {
            let key = format!("a.b.c{}/k{}", random.below(3), random.below(60)).into_bytes();
            let is_deleted = map.contains_key(&key) && random.below(2) == 0;
            chosen.insert(key, if is_deleted { None } else { Some(record(random.below(40))) });
        }
        let writes = || {
            let write = |(key, value): (&Vec<u8>, &Option<Vec<u8>>)| match (value, map.contains_key(key)) {
                (None, _) => Write::Delete { key: key.clone() },
                (Some(record), true) => Write::Update { key: key.clone(), record: record.clone() },
                (Some(record), false) => Write::Create { key: key.clone(), record: record.clone() },
            };
            chosen.iter().map(write).collect()
        };
        let applied = account.write(&store, &writes).unwrap().1;
        for (key, value) in chosen {
            match value {
                Some(bytes) => map.insert(key, (cid(&bytes), bytes, account.rev)),
                None => map.remove(&key),
            };
        }

        let view = store.view(account.number, Reads::Wait).unwrap();
        let head = view.head().unwrap();
        assert!(head.commit == applied.commit.cid && head.data == applied.commit.data && head.rev == Tid::from_u64(account.rev));
        // 6.
        for reverse in [false, true] {
            let mut expected: Vec<_> = map.iter().filter(|it| it.0.starts_with(b"a.b.c1/")).collect();
            if reverse {
                expected.reverse();
            }
            let after = expected.get(3).map(|it| it.0.clone());
            let expected = &expected[if after.is_some() { 4 } else { 0 }..];
            let listed = view.list(b"a.b.c1/", after.as_deref(), 5, usize::MAX, reverse).unwrap().records;
            assert_eq!(listed.len(), expected.len().min(5));
            for ((key, record), (known, value)) in listed.iter().zip(expected) {
                assert!(key == *known && record.cid == value.0 && record.bytes == value.1 && record.rev.as_u64() == value.2);
            }
        }

        // The export has the commit, each record once and the nodes, all of which `block` gives too.
        let (roots, blocks) = blocks_of(&whole(view.export(None)));
        assert!(roots == [head.commit] && blocks[0].0 == head.commit);
        let mut cids: Vec<_> = blocks.iter().map(|block| block.0.to_bytes()).collect();
        cids.sort();
        cids.dedup();
        assert_eq!(cids.len(), blocks.len());
        assert_eq!(entries_of(&blocks, &head.data), map.iter().map(|it| (it.0.clone(), it.1.0.to_bytes())).collect::<Vec<_>>());
        for (cid, bytes) in &blocks {
            assert!(view.block(cid).unwrap().as_ref() == Some(bytes));
        }
        // 14. What came in after `since`, and nothing that isn't in the repo. It may have a record that a later commit wrote again.
        came.retain(|cid, _| cids.contains(cid));
        for cid in &cids {
            came.entry(*cid).or_insert(account.rev);
        }
        let since = (1 << 40) + 1024 * random.below(round + 2);
        let (roots, newer) = blocks_of(&whole(view.export(Some(Tid::from_u64(since)))));
        let newer: Vec<_> = newer.iter().map(|block| block.0.to_bytes()).collect();
        assert!(roots == [head.commit] && newer.iter().all(|cid| cids.contains(cid)));
        // The commit is a block like the others: with the current rev as `since` there is only the header, as from the reference.
        assert!(newer.first().is_some_and(|cid| *cid == head.commit.to_bytes()) == (head.rev.as_u64() > since));
        for since in [head.rev, Tid::from_u64(head.rev.as_u64() + 1024)] {
            let (roots, newer) = blocks_of(&whole(view.export(Some(since))));
            assert!(roots == [head.commit] && newer.is_empty());
        }
        assert!(came.iter().all(|(cid, rev)| *rev <= since || newer.contains(cid)));
        views.push((view, map.clone(), blocks));
    }
    // A view keeps its state, whatever came after it, and doesn't give what came later.
    for (view, map, blocks) in &views {
        assert_eq!(view.list(b"", None, 1000, usize::MAX, false).unwrap().records.len(), map.len());
        for (key, value) in map {
            assert!(view.record(key).unwrap().unwrap().bytes == value.1);
        }
        let mut again = blocks_of(&whole(view.export(None))).1;
        let mut blocks = blocks.clone();
        again.sort_by_key(|block| block.0.to_bytes());
        blocks.sort_by_key(|block| block.0.to_bytes());
        assert!(again == blocks);
    }
    // `block` never gives what a commit removed.
    let (last, _, now) = views.last().unwrap();
    for (_, _, blocks) in &views {
        for (cid, _) in blocks {
            assert_eq!(last.block(cid).unwrap().is_some(), now.iter().any(|block| block.0 == *cid));
        }
    }
}

/// The keys and values of a tree, read as the repository spec describes it, without crates/mst.
fn entries_of(blocks: &[(Cid, Vec<u8>)], root: &Cid) -> Vec<(Vec<u8>, [u8; 36])> {
    let bytes = &blocks.iter().find(|block| block.0 == *root).expect("a node").1;
    let Ok(node) = cbor::decode(bytes, &Limits::RECORD) else { panic!("a node") };
    let below = |link: Option<&Value>| match link {
        Some(Value::Link(cid)) => entries_of(blocks, cid),
        _ => Vec::new(),
    };
    let mut found = below(node.get("l"));
    let mut key = Vec::new();
    let Some(Value::Array(entries)) = node.get("e") else { panic!("entries") };
    for entry in entries {
        let (Some(Value::Int(shared)), Some(Value::Bytes(rest)), Some(Value::Link(value))) = (entry.get("p"), entry.get("k"), entry.get("v"))
        else {
            panic!("an entry")
        };
        key.truncate(*shared as usize);
        key.extend(rest);
        found.push((key.clone(), value.to_bytes()));
        found.extend(below(entry.get("t")));
    }
    found
}

#[test]
fn random_commits_agree_with_a_map() {
    for seed in 0..20 {
        follow_a_map(seed);
    }
}

/// The nodes of a tree: each before what is below it, from the left to the right
fn nodes_of(blocks: &[(Cid, Vec<u8>)], root: &Cid, into: &mut Vec<(Cid, Vec<u8>)>) {
    let block = blocks.iter().find(|block| block.0 == *root).expect("a node");
    into.push(block.clone());
    let Ok(node) = cbor::decode(&block.1, &Limits::RECORD) else { panic!("a node") };
    let Some(Value::Array(entries)) = node.get("e") else { panic!("entries") };
    for link in [node.get("l")].into_iter().chain(entries.iter().map(|entry| entry.get("t"))) {
        if let Some(Value::Link(cid)) = link {
            nodes_of(blocks, cid, into);
        }
    }
}

/// A repository that comes as a whole takes the place of the one that there is, with the account's rows. What others write meanwhile either stays or keeps it from its end.
#[test]
fn a_repository_that_comes_as_a_whole() {
    let store = open("sync_ms=0");
    let nobody = Account::new(&store, "nobody");
    let mut account = Account::new(&store, "a");
    for i in 0..30 {
        account.create(&store, &format!("a.b.c/old{i:02}"), i % 20);
    }
    let rows = [("r/kept", "1"), ("r/used", "2"), ("r/gone", "3"), ("u/used\0old", "4"), ("z/other", "5")];
    let put = |key: &str, value: Option<&str>| {
        let mut batch = batch();
        batch.meta.push(row(account.number, key, value));
        store.submit(batch).unwrap();
    };
    for (key, value) in rows {
        put(key, Some(value));
    }
    let was = store.view(account.number, Reads::Wait).unwrap();

    // Two keys name one record, and one key has what the old repository has there.
    let mut map: BTreeMap<Vec<u8>, Vec<u8>> = (0..500).map(|i| (format!("a.b.c/new{i:03}").into_bytes(), record(1000 + i / 2))).collect();
    map.insert(b"a.b.c/old07".to_vec(), record(7));
    let writes = map.iter().map(|(key, record)| Write::Create { key: key.clone(), record: record.clone() }).collect();
    let empty = store.view(nobody.number, Reads::Wait).unwrap();
    let rev = Tid::from_u64(account.rev + 2048);
    let Ok(applied) = repo::apply(account.number, &account.did, None, &empty.blocks(), writes, &account.key, rev) else { panic!("apply") };
    let head = Head { commit: applied.commit.cid, rev, data: applied.commit.data };
    let mut nodes = Vec::new();
    nodes_of(&applied.commit.new_nodes, &head.data, &mut nodes);

    fn done<T>(result: Result<T, Refused>) -> T {
        match result {
            Ok(value) => value,
            Err(Refused::Store(error)) => panic!("the store says {error:?}"),
            Err(Refused::Changed) => panic!("a row changed"),
            Err(Refused::Disk(error)) => panic!("{error}"),
        }
    }
    // The last one that begins is told of what somebody writes.
    for round in 0..3 {
        let mut load = loop {
            // The store has a file for its log that is empty so far, a moment after it was opened.
            match store.load(account.number, head) {
                Err(Refused::Store(SubmitError::NotYet)) => std::thread::sleep(Duration::from_millis(1)),
                other => break done(other),
            }
        };
        assert!(matches!(store.load(account.number, head), Err(Refused::Store(SubmitError::Conflict))));
        assert!(load.record(b"a.b.c/new", &cid(&record(1)), &record(1)).is_err(), "the commit comes first");
        assert!(load.block(&nodes[0].0, &nodes[0].1).is_err(), "and it is this one");
        load.block(&head.commit, &applied.commit.commit_block).unwrap();
        for (cid, bytes) in &nodes {
            load.block(cid, bytes).unwrap();
        }
        load.begin_kind(b"u/", b"new").unwrap();
        assert!(load.begin_kind(b"u/used", b"").is_err() && load.begin_kind(b"u", b"").is_err(), "one is a part of the other");
        assert!(load.row(b"v/", b"used").is_err() && load.row(b"u/", &[b'u'; 1023]).is_err(), "nobody has begun with it, or it is too long");
        let mut places = BTreeMap::new();
        for (key, bytes) in &map {
            let its = cid(bytes);
            match places.get(&its.to_bytes()) {
                Some(at) => load.again(key, &its, bytes, *at).unwrap(),
                None => drop(places.insert(its.to_bytes(), load.record(key, &its, bytes).unwrap())),
            }
        }
        if round == 0 {
            // Nothing comes of one that is dropped, and with one that was misused there is nothing else to do.
            assert!(load.record(b"a.b.c/aaa", &cid(&record(1)), &record(1)).is_err(), "keys come in their order");
            continue;
        }
        load.row(b"u/", b"used\0new").unwrap();
        load.row(b"u/", b"used\0again").unwrap();
        while !load.end_base(1000).unwrap() {}
        let mut top = |load: &mut Load| {
            done(load.begin_rows(Some((b"r/", b"u/"))));
            let mut seen = BTreeMap::new();
            let mut change = |old: Old| {
                assert!(seen.insert(old.key.to_vec(), old.is_used).is_none());
                match old.key {
                    b"r/gone" => None,
                    b"r/used" => Some([b"was ", &old.value[..]].concat()),
                    _ => Some(old.value),
                }
            };
            while !load.rows(1000, &mut change).unwrap() {}
            load.settle().unwrap();
            seen
        };
        let seen = top(&mut load);
        assert_eq!(seen.iter().filter(|row| *row.1).map(|row| row.0.as_slice()).collect::<Vec<_>>(), [b"r/used"]);
        assert!(!seen.contains_key(&b"u/used\0old"[..]), "it goes unasked");
        let end = |load: &mut Load, prev: Option<Cid>| {
            let mut batch = batch();
            batch.commits.push(Commit { prev, changes: vec![], new_nodes: vec![], ..applied.commit.clone() });
            batch.meta.push(row(account.number, "z/with", Some("it")));
            load.submit(batch, &[b"r/"])
        };
        let before = store.view(account.number, Reads::Wait).unwrap();
        assert!(before.head() == was.head() && before.meta(b"u/used\0old").unwrap().is_some());
        let now = before.head().map(|head| head.commit);
        if round == 1 {
            // It isn't made from what there is.
            assert!(matches!(end(&mut load, None), Err(Refused::Store(SubmitError::Conflict))));
            continue;
        }
        // A row that it doesn't watch stays as somebody has written it meanwhile. For one that it does watch it has to look again.
        put("z/other", Some("meanwhile"));
        put("r/kept", Some("meanwhile"));
        assert!(matches!(end(&mut load, now), Err(Refused::Changed)));
        top(&mut load);
        wait(&store, done(end(&mut load, now)));
    }
    let view = store.view(account.number, Reads::Wait).unwrap();
    assert!(view.head() == Some(head));
    let listed = view.list(b"", None, 1000, usize::MAX, false).unwrap().records;
    assert_eq!(listed.len(), map.len());
    assert!(listed.iter().zip(&map).all(|(is, should)| is.0 == *should.0 && is.1.bytes == *should.1 && is.1.rev == rev));
    let (roots, blocks) = blocks_of(&whole(view.export(None)));
    assert!(roots == [head.commit] && blocks.len() == 1 + nodes.len() + 251);
    assert_eq!(entries_of(&blocks, &head.data), map.iter().map(|it| (it.0.clone(), cid(it.1).to_bytes())).collect::<Vec<_>>());
    let has: Vec<_> = view.scan_meta(b"", None, 100).unwrap();
    let should = [("r/kept", "meanwhile"), ("r/used", "was 2"), ("u/used\0again", "new"), ("u/used\0new", "new"), ("z/other", "meanwhile"), ("z/with", "it")];
    assert_eq!(has, should.map(|(key, value)| (key.as_bytes().to_vec(), value.as_bytes().to_vec())));
    // Who had a view of the old one keeps it, and the next commit goes on from the new one.
    assert_eq!(was.list(b"", None, 1000, usize::MAX, false).unwrap().records.len(), 30);
    account.rev += 2048;
    account.create(&store, "a.b.c/after", 5);
    assert_eq!(store.view(account.number, Reads::Wait).unwrap().list(b"", None, 1000, usize::MAX, false).unwrap().records.len(), map.len() + 1);
}

#[test]
fn a_batch_happens_entirely_or_not_at_all() {
    let store = open("");
    let account = Account::new(&store, "a");
    let version = store.view(0, Reads::Wait).unwrap().version();
    let mut first = batch();
    first.expect.push((0, b"h/x".to_vec(), version));
    first.meta = vec![row(0, "h/x", Some("1")), row(account.number, "a/", Some("2"))];
    store.submit(first).unwrap();

    // The row was written since, so nothing of this happens.
    let number = store.reserve_account();
    let mut second = batch();
    second.accounts.push((number, "did:plc:b".to_string()));
    second.meta = vec![row(0, "h/y", Some("1")), row(number, "a/", Some("1")), row(0, "h/x", None)];
    second.events.push(event(number, 1));
    second.expect.push((0, b"h/x".to_vec(), version));
    assert_eq!(store.submit(second.clone()).err(), CONFLICT);
    // Nor of this, whose last part is wrong.
    second.expect.clear();
    for wrong in [0, 2, usize::MAX] {
        second.events[0].seq_at = wrong;
        assert_eq!(store.submit(second.clone()).err(), MALFORMED);
    }
    let ticket = store.submit(batch()).unwrap();
    wait(&store, ticket);
    assert!(store.account("did:plc:b").is_none() && store.view(number, Reads::Wait).is_none());
    assert!(store.last_event().is_none() && events(&store).is_empty());
    let view = store.view(0, Reads::Wait).unwrap();
    assert_eq!(view.scan_meta(b"h/", None, 9), Ok(vec![(b"h/x".to_vec(), b"1".to_vec())]));

    second.events[0].seq_at = 1;
    store.submit(second).unwrap();
    assert_eq!(store.account("did:plc:b"), Some(number));
    let view = store.view(0, Reads::Wait).unwrap();
    assert_eq!(view.scan_meta(b"h/", None, 9), Ok(vec![(b"h/y".to_vec(), b"1".to_vec())]));
}

#[test]
fn an_expectation_is_about_one_row_since_one_view() {
    let store = open("");
    let expect = |key: &str, version| {
        let mut batch = batch();
        batch.expect.push((0, key.into(), version));
        store.submit(batch).err()
    };
    let write = |key: &str, value| {
        let mut batch = batch();
        batch.meta.push(row(0, key, value));
        store.submit(batch).unwrap();
        store.view(0, Reads::Wait).unwrap().version()
    };
    let start = store.view(0, Reads::Wait).unwrap().version();
    let one = write("a", Some("1"));
    let two = write("b", Some("1"));
    assert_eq!([expect("a", start), expect("a", one), expect("b", one), expect("b", two)], [CONFLICT, None, CONFLICT, None]);
    // Also whoever saw that there is no row. A deletion is a write, and so is writing what was there.
    assert_eq!(expect("c", start), None);
    let three = write("a", None);
    assert_eq!([expect("a", two), expect("a", three)], [CONFLICT, None]);
    write("b", Some("1"));
    assert_eq!(expect("b", three), CONFLICT);
}

/// 1, 12.
#[test]
fn numbers_and_dids_are_taken_once() {
    let store = open("");
    assert_eq!(store.reserve_account(), 1);
    let one = Account::new(&store, "a");
    let free = store.reserve_account();
    assert_eq!((one.number, free), (2, 3));
    let did = one.did.as_str();
    let submit = |number, did: &str, deletions: &[u32]| {
        store.submit(Batch { accounts: vec![(number, did.to_string())], deletions: deletions.to_vec(), ..batch() }).err()
    };
    assert_eq!(submit(free, did, &[]), CONFLICT);
    assert_eq!(submit(one.number, "did:plc:b", &[]), CONFLICT);
    assert_eq!(submit(0, "did:plc:b", &[]), MALFORMED);
    assert_eq!(submit(4, "did:plc:b", &[]), MALFORMED);
    // Deletions come after accounts.
    assert_eq!(submit(free, did, &[one.number]), CONFLICT);
    assert_eq!(submit(free, "did:plc:b", &[]), None);
    assert_eq!(store.accounts_after(None, 9), [(one.number, did.to_string()), (free, "did:plc:b".to_string())]);
    assert_eq!(store.accounts_after(Some(one.number), 9), [(free, "did:plc:b".to_string())]);
    assert_eq!(store.accounts_after(None, 1).len(), 1);
    store.submit(Batch { deletions: vec![free], ..batch() }).unwrap();
    // Nor is a number that was used given out again.
    assert_eq!(store.reserve_account(), 4);
}

/// 2, 3.
#[test]
fn a_commit_follows_the_one_that_it_was_made_from() {
    let store = open("");
    let mut account = Account::new(&store, "a");
    account.create(&store, "a.b.c/1", 1);
    let make = |n: u64, rev: u64| {
        let applied = account.apply(&store, &|| vec![Write::Create { key: format!("a.b.c/{n}").into(), record: record(n) }], rev);
        Batch { commits: vec![applied.commit], ..batch() }
    };
    let (second, third) = (make(2, 1 << 41), make(3, 1 << 42));
    store.submit(second.clone()).unwrap();
    assert_eq!([store.submit(third).err(), store.submit(second).err()], [CONFLICT; 2]);
    // A rev that isn't later.
    assert_eq!(store.submit(make(3, 1 << 41)).err(), MALFORMED);
    assert_eq!(store.submit(make(3, 1 << 40)).err(), MALFORMED);

    // Two in one batch: the second is made on another store that has the first already.
    let other = open("");
    let mut twin = Account::new(&other, "b");
    let new = Account::new(&store, "b");
    let (one, two) = (twin.create(&other, "a.b.c/1", 1).1.commit, twin.create(&other, "a.b.c/2", 2).1.commit);
    let place = |commit: Commit| Commit { account: new.number, ..commit };
    let turned = Batch { commits: vec![place(two.clone()), place(one.clone())], ..batch() };
    assert_eq!(store.submit(turned).err(), CONFLICT);
    assert!(store.view(new.number, Reads::Wait).unwrap().head().is_none());
    store.submit(Batch { commits: vec![place(one), place(two.clone())], ..batch() }).unwrap();
    let view = store.view(new.number, Reads::Wait).unwrap();
    assert!(view.head().unwrap().commit == two.cid && view.list(b"", None, 9, usize::MAX, false).unwrap().records.len() == 2);
}

/// 3, 5.
#[test]
fn limits_of_a_batch() {
    let store = open("");
    let mut account = Account::new(&store, "a");
    account.create(&store, "a.b.c/1", 1);
    let long = |length| Batch { meta: vec![(0, vec![b'k'; length], Some(vec![1]))], ..batch() };
    assert_eq!([store.submit(long(1025)).err(), store.submit(long(1024)).err()], [MALFORMED, None]);
    let large = |megabytes: usize| Batch { meta: vec![row(0, "x", None), (0, b"y".to_vec(), Some(vec![1; megabytes << 20]))], ..batch() };
    assert_eq!([store.submit(large(33)).err(), store.submit(large(31)).err()], [MALFORMED, None]);
    let make = |rev| account.apply(&store, &|| vec![Write::Create { key: b"a.b.c/2".to_vec(), record: record(2) }], rev).commit;
    let mut twice = make(1 << 41);
    twice.changes.push(twice.changes[0].clone());
    assert_eq!(store.submit(Batch { commits: vec![twice], ..batch() }).err(), MALFORMED);
    // A key that isn't there may be deleted, in a repo and among the rows.
    let mut absent = make(1 << 41);
    absent.changes.push(Change { key: b"a.b.c/9".to_vec(), record: None });
    store.submit(Batch { commits: vec![absent], meta: vec![row(account.number, "nothing", None)], ..batch() }).unwrap();
    let view = store.view(account.number, Reads::Wait).unwrap();
    assert!(view.list(b"", None, 9, usize::MAX, false).unwrap().records.len() == 2 && view.record(b"a.b.c/9") == Ok(None));
}

/// 6. Keys that are prefixes of each other, an `after` that is no key, or outside of the prefix.
#[test]
fn scans_and_lists_are_by_bytes() {
    let store = open("");
    let keys = ["a", "a/", "a/1", "a/1\0", "a/2", "a0", "b/1"];
    let account = Account::new(&store, "a");
    store.submit(Batch { meta: keys.iter().map(|key| row(account.number, key, Some(key))).collect(), ..batch() }).unwrap();
    let view = store.view(account.number, Reads::Wait).unwrap();
    let scan = |prefix: &str, after: Option<&str>, limit| {
        let found = view.scan_meta(prefix.as_bytes(), after.map(str::as_bytes), limit).unwrap();
        assert!(found.iter().all(|(key, value)| key == value));
        found.into_iter().map(|it| String::from_utf8(it.0).unwrap()).collect::<Vec<_>>()
    };
    assert_eq!(scan("a/", None, 9), ["a/", "a/1", "a/1\0", "a/2"]);
    assert_eq!(scan("a/", Some("a/1"), 1), ["a/1\0"]);
    assert_eq!(scan("a/", Some("a/11"), 9), ["a/2"]);
    assert_eq!(scan("a/", Some("Z"), 9), ["a/", "a/1", "a/1\0", "a/2"]);
    assert_eq!(scan("a/", Some("b"), 9), [""; 0]);
    assert_eq!(scan("", None, 9), keys);
    assert_eq!(scan("a", None, 0), [""; 0]);

    // With a bound for the bytes of the values, which are as long as their keys here. The row that reaches it is the last.
    let bounded = |after: Option<&str>, limit, bytes, reverse| {
        let (found, is_full) = view.scan_rows(b"a/", after.map(str::as_bytes), limit, bytes, reverse).unwrap();
        (found.into_iter().map(|it| String::from_utf8(it.0).unwrap()).collect::<Vec<_>>(), is_full)
    };
    let all = |keys: &[&str], is_full| (keys.iter().map(|key| key.to_string()).collect::<Vec<_>>(), is_full);
    assert_eq!(bounded(None, 9, usize::MAX, false), all(&["a/", "a/1", "a/1\0", "a/2"], false));
    assert_eq!(bounded(None, 9, usize::MAX, true), all(&["a/2", "a/1\0", "a/1", "a/"], false));
    assert_eq!(bounded(Some("a/1\0"), 9, usize::MAX, true), all(&["a/1", "a/"], false));
    assert_eq!(bounded(None, 2, usize::MAX, true), all(&["a/2", "a/1\0"], true));
    assert_eq!(bounded(None, 9, 5, false), all(&["a/", "a/1"], true));
    assert_eq!(bounded(None, 9, 6, false), all(&["a/", "a/1", "a/1\0"], true));
    assert_eq!(bounded(Some("a/1\0"), 9, 0, false), all(&["a/2"], true));
    assert_eq!(bounded(Some("a/2"), 9, 0, false), all(&[], false));

    let mut account = Account::new(&store, "b");
    for (n, key) in ["a.b.c/1", "a.b.c/2", "a.b.c/3", "a.b.cd/1"].iter().enumerate() {
        account.create(&store, key, n as u64);
    }
    let view = store.view(account.number, Reads::Wait).unwrap();
    let list = |after: Option<&str>, reverse| {
        let found = view.list(b"a.b.c/", after.map(str::as_bytes), 9, usize::MAX, reverse).unwrap().records;
        found.into_iter().map(|it| it.0[6] - b'0').collect::<Vec<_>>()
    };
    assert_eq!([list(None, false), list(None, true)], [[1, 2, 3], [3, 2, 1]]);
    assert_eq!([list(Some("a.b.c/2"), false), list(Some("a.b.c/2"), true)], [[3], [1]]);
    assert_eq!([list(Some("a.b.c/25"), false), list(Some("z"), false)], [vec![3], vec![]]);
    assert_eq!([list(Some("a.b.c/25"), true), list(Some("z"), true)], [vec![2, 1], vec![3, 2, 1]]);
}

/// A page ends with the record with which it has `limit` records or `bytes` bytes, and says so. Every way to cut the list up gives all of it once.
#[test]
fn a_list_has_two_limits() {
    let store = open("");
    let mut account = Account::new(&store, "a");
    for n in 0..9 {
        account.create(&store, &format!("a.b.c/{n}"), n);
    }
    let view = store.view(account.number, Reads::Wait).unwrap();
    let whole = view.list(b"a.b.c/", None, 100, usize::MAX, false).unwrap();
    assert!(whole.records.len() == 9 && !whole.is_full);
    let sizes: Vec<usize> = whole.records.iter().map(|it| it.1.bytes.len()).collect();
    for reverse in [false, true] {
        let mut all: Vec<_> = whole.records.iter().map(|it| &it.0).collect();
        if reverse {
            all.reverse();
        }
        for limit in 1..11 {
            for bytes in [0, 1, sizes[0], sizes[0] + 1, 3 * sizes[0], usize::MAX] {
                let mut seen = Vec::new();
                loop {
                    let after = seen.last().cloned();
                    let page = view.list(b"a.b.c/", after.as_deref(), limit, bytes, reverse).unwrap();
                    let before: usize = page.records.iter().rev().skip(1).map(|it| it.1.bytes.len()).sum();
                    let size = before + page.records.last().map_or(0, |it| it.1.bytes.len());
                    // The last record is the one that reached a limit, and none before it did.
                    assert!(page.records.len() <= limit && (page.records.len() < 2 || before < bytes));
                    assert_eq!(page.is_full, page.records.len() == limit || !page.records.is_empty() && size >= bytes, "{limit} {bytes}");
                    seen.extend(page.records.into_iter().map(|it| it.0));
                    if !page.is_full {
                        break;
                    }
                }
                assert!(seen.iter().eq(all.iter().copied()), "{limit} {bytes} {reverse}");
            }
        }
    }
    for (cid, _) in blocks_of(&self::whole(view.export(None))).1 {
        assert!(view.has_block(&cid).unwrap() && view.block(&cid).unwrap().is_some());
    }
    assert!(!view.has_block(&Cid::of(cbor::Codec::Raw, b"nobody has this")).unwrap());
}

/// INTERFACES.md, Change: "Then its Record::rev becomes the commit's".
#[test]
fn a_record_that_is_written_again_as_it_is_has_a_new_rev() {
    let store = open("");
    let mut account = Account::new(&store, "a");
    account.create(&store, "a.b.c/1", 1);
    let before = Tid::from_u64(account.rev);
    let same = || vec![Write::Update { key: b"a.b.c/1".to_vec(), record: record(1) }];
    let applied = account.write(&store, &same).unwrap().1;
    assert!(applied.ops.is_empty() && applied.commit.changes.len() == 1);
    let view = store.view(account.number, Reads::Wait).unwrap();
    assert!(view.record(b"a.b.c/1").unwrap().unwrap().rev == Tid::from_u64(account.rev));
    // The node is the old one, so the commit came, and perhaps the record.
    let (_, newer) = blocks_of(&whole(view.export(Some(before))));
    assert!(newer[0].0 == applied.commit.cid && newer[1..].iter().all(|block| block.1 == record(1)));
}

/// 3. INTERFACES.md, SubmitError: "Conflict too for anything of an account that is gone", and what is Malformed instead.
#[test]
fn whatever_comes_after_a_deletion_is_a_conflict() {
    let store = open("");
    let mut account = Account::new(&store, "a");
    account.create(&store, "a.b.c/1", 1);
    let number = account.number;
    let version = store.view(number, Reads::Wait).unwrap().version();
    let commit = account.apply(&store, &|| vec![Write::Delete { key: b"a.b.c/1".to_vec() }], 1 << 41).commit;
    let old = store.view(number, Reads::Wait).unwrap();
    let make = |number: u32| {
        [
            Batch { commits: vec![Commit { account: number, ..commit.clone() }], ..batch() },
            Batch { meta: vec![row(number, "a/", Some("1"))], ..batch() },
            Batch { events: vec![event(number, 1)], ..batch() },
            Batch { expect: vec![(number, b"a/".to_vec(), version)], ..batch() },
            Batch { deletions: vec![number], ..batch() },
        ]
    };
    // With its own deletion in the same batch, a commit and a row make no sense.
    for part in make(number).into_iter().take(2) {
        assert_eq!(store.submit(Batch { deletions: vec![number], ..part }).err(), MALFORMED);
    }
    let never = store.reserve_account() + 1;
    for part in make(never) {
        assert_eq!(store.submit(part).err(), MALFORMED);
    }
    assert_eq!(store.submit(Batch { deletions: vec![0], ..batch() }).err(), MALFORMED);

    let last = Batch { expect: vec![(number, b"a/".to_vec(), version)], deletions: vec![number], events: vec![event(number, 1)], ..batch() };
    store.submit(last).unwrap();
    for part in make(number) {
        assert_eq!(store.submit(part).err(), CONFLICT);
    }
    assert!(store.view(number, Reads::Wait).is_none() && store.account(account.did.as_str()).is_none());
    // Who had a view before still has it.
    assert!(old.record(b"a.b.c/1").unwrap().unwrap().bytes == record(1));
    // The DID may come back, under another number and with nothing of what it had.
    store.submit(Batch { accounts: vec![(never - 1, account.did.as_str().to_string())], ..batch() }).unwrap();
    let view = store.view(never - 1, Reads::Wait).unwrap();
    assert!(view.head().is_none() && view.list(b"", None, 9, usize::MAX, false).unwrap().records.is_empty());
}

/// 13.
#[test]
fn an_account_without_a_commit_has_nothing_to_export() {
    let store = open("");
    let account = Account::new(&store, "a");
    for number in [0, account.number] {
        let view = store.view(number, Reads::Wait).unwrap();
        assert!(view.head().is_none() && view.record(b"a.b.c/1") == Ok(None) && view.block(&cid(&[1])) == Ok(None));
        assert_eq!(view.export(None).next(1000, Reads::Wait), Ok(None));
        assert_eq!(view.export(Some(Tid::from_u64(1))).next(1000, Reads::Wait), Ok(None));
    }
}

/// 7, 8, 9.
#[test]
fn events_come_in_order_and_carry_their_position() {
    let store = open("sync_ms=20");
    let mut one = Account::new(&store, "a");
    let mut two = Account::new(&store, "b");
    one.create(&store, "a.b.c/1", 1);
    two.create(&store, "a.b.c/1", 1);
    let ticket = one.create(&store, "a.b.c/2", 2).0;
    wait(&store, ticket);
    let all = events(&store);
    assert_eq!(all.len(), 3);
    assert!(all[0].0.0 >= 1 << 32 && all[2].0.0 < 1 << 53 && all.windows(2).all(|pair| pair[0].0 < pair[1].0));
    assert_eq!(store.last_event(), Some(all[2].0));
    for ((position, bytes), did) in all.iter().zip([&one.did, &two.did, &one.did]) {
        let Ok((header, used)) = cbor::decode_prefix(bytes, &Limits::RECORD) else { panic!("a header") };
        let Ok(body) = cbor::decode(&bytes[used..], &Limits::RECORD) else { panic!("a body") };
        assert!(matches!(header.get("t"), Some(Value::Text(kind)) if kind == "#commit"));
        assert!(matches!(body.get("seq"), Some(Value::Int(seq)) if *seq == position.0 as i64));
        assert!(matches!(body.get("repo"), Some(Value::Text(repo)) if repo == did.as_str()));
    }
    let after = |position, room| {
        let found = store.events_after(position, room, Reads::Wait).unwrap();
        let events: Vec<_> = found.events.iter().map(|it| it.0).collect();
        // Nothing was forgotten, and the next call goes on behind the last of these, or where this one began.
        assert_eq!((found.gap, found.next), (Gap::None, events.last().copied().unwrap_or(position)));
        events
    };
    assert_eq!(after(all[0].0, 1 << 20), [all[1].0, all[2].0]);
    assert_eq!(after(all[0].0, 0), [all[1].0]);
    assert_eq!(after(Position(all[0].0.0 + 1), 1), [all[1].0]);
    assert_eq!(after(Position(all[1].0.0 - 1), 1), [all[1].0]);
    assert_eq!(after(all[2].0, 1 << 20), []);
    assert_eq!(after(Position(u64::MAX), 1 << 20), []);
    // The times are the revs: 1024 for the first of each account, and 2048.
    let start = 1 << 40;
    assert_eq!(store.first_event_since(0), Some(all[0].0));
    assert_eq!(store.first_event_since(start + 1024), Some(all[0].0));
    assert_eq!(store.first_event_since(start + 1025), Some(all[2].0));
    assert_eq!(store.first_event_since(start + 2049), None);

    // A deletion hides the account's events but those of its own batch, and nobody else's.
    let ticket = store.submit(Batch { deletions: vec![one.number], events: vec![event(one.number, 9)], ..batch() }).unwrap();
    wait(&store, ticket);
    let left = events(&store);
    assert!(left.len() == 2 && left[0] == all[1] && left[1].0 > all[2].0);
    // The order is that of the positions, also when a clock went back.
    assert_eq!((store.first_event_since(9), store.first_event_since(start + 1025)), (Some(left[0].0), None));
    // Without events of its own it leaves none, but the last position stays what it was.
    let ticket = store.submit(Batch { deletions: vec![two.number], ..batch() }).unwrap();
    wait(&store, ticket);
    assert_eq!((events(&store).len(), store.last_event()), (1, Some(left[1].0)));
}

/// 10. At once and here for what is durable. Otherwise in the order of the tickets, by another thread.
#[test]
fn whoever_waits_is_called_in_order() {
    let store = open("sync_ms=50");
    let calls = Arc::new(Mutex::new(Vec::new()));
    let here = std::thread::current().id();
    let ask = |name: u32, ticket| {
        let calls = calls.clone();
        store.when_durable(ticket, Box::new(move |result| {
            assert!(result.is_ok());
            calls.lock().unwrap().push((name, std::thread::current().id() == here));
        }));
        name
    };
    let (one, two) = (store.submit(batch()).unwrap(), store.submit(batch()).unwrap());
    ask(2, two);
    ask(1, one);
    wait(&store, two);
    let made = calls.lock().unwrap().clone();
    let place = |name| made.iter().position(|call| call.0 == name).expect("a call");
    // If the first was still waiting when it was asked for, the second was too.
    assert!(made[place(1)].1 || place(1) < place(2));
    ask(3, one);
    assert_eq!(calls.lock().unwrap().last(), Some(&(3, true)));
}

/// 10. Whoever has read something waits for it with `now`, whoever submitted it, and doesn't if it is on disk.
#[test]
fn now_is_everything_so_far() {
    let store = open("sync_ms=50");
    let is_there = |ticket| {
        let (sender, called) = channel();
        store.when_durable(ticket, Box::new(move |result| sender.send(result.is_ok()).unwrap()));
        called.try_recv() == Ok(true)
    };
    // As at a start, before anybody has submitted anything
    assert!(is_there(store.now()));
    for _ in 0..3 {
        let before = store.now();
        let ticket = store.submit(batch()).unwrap();
        assert!(before < ticket && store.now() == ticket);
        wait(&store, store.now());
        assert!(is_there(ticket) && is_there(store.now()));
    }
    let ticket = store.submit(batch()).unwrap();
    store.close().unwrap();
    assert!(store.now() == ticket && is_there(ticket));
}

/// 10, 11. A callback may use the store: nobody holds a lock while it runs.
#[test]
fn callbacks_may_use_the_store() {
    let store: Arc<OnceLock<Store>> = Arc::new(OnceLock::new());
    let _ = store.set(open("sync_ms=5"));
    let (sender, seen) = channel();
    for listener in 0..2 {
        let (there, sender) = (Arc::downgrade(&store), sender.clone());
        let wake = move || {
            let Some(store) = there.upgrade() else { return };
            let store = store.get().unwrap();
            sender.send((listener, events(store).len(), store.submit(batch()).is_ok())).unwrap();
        };
        store.get().unwrap().on_events(Box::new(wake));
    }
    let it = store.get().unwrap();
    let ticket = it.submit(Batch { events: vec![event(0, 1)], ..batch() }).unwrap();
    let mut heard = [seen.recv_timeout(Duration::from_secs(10)).unwrap(), seen.recv_timeout(Duration::from_secs(10)).unwrap()];
    heard.sort();
    // The events were there already when it woke them.
    assert_eq!(heard, [(0, 1, true), (1, 1, true)]);
    let (sender, seen) = channel();
    let there = Arc::downgrade(&store);
    let last = it.submit(batch()).unwrap();
    assert!(last > ticket);
    it.when_durable(last, Box::new(move |_| {
        let is_free = there.upgrade().is_none_or(|store| store.get().unwrap().submit(batch()).is_ok());
        sender.send(is_free).unwrap();
    }));
    assert_eq!(seen.recv_timeout(Duration::from_secs(10)), Ok(true));
}

/// 15. Whoever waits for rows of the server's own hears of each batch that writes one, and can read it then. Of other batches it hears nothing.
#[test]
fn whoever_waits_for_rows_is_called() {
    let store: Arc<OnceLock<Store>> = Arc::new(OnceLock::new());
    let _ = store.set(open("sync_ms=5"));
    let it = store.get().unwrap();
    let account = Account::new(it, "a");
    let before = it.view(0, Reads::Wait).unwrap().version();
    let (sender, seen) = channel();
    let listen = |name: &'static str, beginnings: &[&[u8]]| {
        let (there, sender) = (Arc::downgrade(&store), sender.clone());
        let wake = move || {
            let Some(store) = there.upgrade() else { return };
            let root = store.get().unwrap().view(0, Reads::Wait).unwrap();
            sender.send((name, root.scan_meta(b"", None, 100).unwrap().len())).unwrap();
        };
        it.on_rows(beginnings, Box::new(wake));
    };
    listen("a or b", &[b"a/", b"b/"]);
    listen("b", &[b"b/"]);
    let row = |owner: u32, key: &[u8], value: Option<&[u8]>| (owner, key.to_vec(), value.map(|it| it.to_vec()));
    let heard = |rows: Vec<(u32, Vec<u8>, Option<Vec<u8>>)>| {
        // It's called before `submit` comes back.
        it.submit(Batch { meta: rows, ..batch() }).unwrap();
        seen.try_iter().collect::<Vec<_>>()
    };
    assert_eq!(heard(vec![row(0, b"a/1", Some(b"x"))]), [("a or b", 1)]);
    assert_eq!(heard(vec![row(0, b"b/1", Some(b"x")), row(0, b"b/2", Some(b"x")), row(0, b"a/1", None)]), [("a or b", 2), ("b", 2)]);
    // One that goes, other keys, and an account's
    assert_eq!(heard(vec![row(0, b"b/1", None), row(0, b"b", Some(b"x")), row(0, b"c/b/", Some(b"x")), row(account.number, b"a/1", Some(b"x"))]), []);
    // One that nobody takes
    let refused = Batch { expect: vec![(0, b"b/2".to_vec(), before)], meta: vec![row(0, b"b/3", Some(b"x"))], ..batch() };
    assert_eq!(it.submit(refused).err(), CONFLICT);
    assert_eq!(seen.try_iter().count(), 0);
}

/// INTERFACES.md, Store::close: "takes no more batches, waits for the last group, calls everybody who waits [..]. Everything after it is Closed."
#[test]
fn a_store_that_is_closed_has_finished_what_was_submitted() {
    let store = open("sync_ms=50");
    let mut account = Account::new(&store, "a");
    let ticket = account.create(&store, "a.b.c/1", 1).0;
    let (sender, called) = channel();
    store.when_durable(ticket, Box::new(move |result| sender.send(result.is_ok()).unwrap()));
    store.close().unwrap();
    // It was called before `close` came back.
    assert_eq!(called.try_recv(), Ok(true));
    assert_eq!(store.submit(batch()).err(), Some(SubmitError::Closed));
    wait(&store, ticket);
    store.close().unwrap();
}

#[test]
fn a_store_that_is_dropped_has_finished_too() {
    let store = open("sync_ms=50");
    let ticket = store.submit(batch()).unwrap();
    let (sender, called) = channel();
    store.when_durable(ticket, Box::new(move |result| sender.send(result.is_ok()).unwrap()));
    drop(store);
    assert_eq!(called.try_recv(), Ok(true));
}
