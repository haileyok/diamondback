//! Batches that write a key more than once, or that are refused, mostly from cocoon (server/apply_writes_batch_ops_test.go).
use cbor::{Cid, Codec};
use curve::{Curve, SecretKey};
use mst::{BlockError, MstError};
use repo::{Action, Applied, MAX_SLICE, RepoError, Write, apply};
use store::Head;
use syntax::Did;
use tests::{Memory, record, sent};

struct Repo {
    store: Memory,
    head: Option<Head>,
    rev: u64,
}

const OLD: u64 = 1;

fn cid(n: u64) -> Cid {
    Cid::of(Codec::DagCbor, &record(n))
}

fn create(key: &str, n: u64) -> Write {
    Write::Create { key: format!("com.example.note/{key}").into(), record: record(n) }
}

fn update(key: &str, n: u64) -> Write {
    Write::Update { key: format!("com.example.note/{key}").into(), record: record(n) }
}

fn delete(key: &str) -> Write {
    Write::Delete { key: format!("com.example.note/{key}").into() }
}

fn copy(writes: &[Write]) -> Vec<Write> {
    let copy = |write: &Write| match write {
        Write::Create { key, record } => Write::Create { key: key.clone(), record: record.clone() },
        Write::Update { key, record } => Write::Update { key: key.clone(), record: record.clone() },
        Write::Delete { key } => Write::Delete { key: key.clone() },
    };
    writes.iter().map(copy).collect()
}

impl Repo {
    /// One with the record `OLD` at "old", and others around it.
    fn new() -> Repo {
        let mut repo = Repo { store: Memory::default(), head: None, rev: 1 << 40 };
        let mut writes = vec![create("old", OLD)];
        writes.extend((0..200).map(|i| create(&format!("{i:03}"), 1000 + i)));
        repo.commit(writes);
        repo
    }

    fn try_commit(&self, writes: Vec<Write>) -> Result<Applied, RepoError> {
        let key = SecretKey::from_bytes(Curve::K256, &[0x11; 32]).unwrap();
        let did = Did::parse("did:plc:ewvi7nxzyoun6zhxrhs64oiz").unwrap();
        apply(1, &did, self.head.as_ref(), &self.store, writes, &key, tests::tid(self.rev, 0))
    }

    fn commit(&mut self, writes: Vec<Write>) -> Applied {
        let applied = self.try_commit(writes).ok().unwrap();
        let commit = &applied.commit;
        self.store.blocks.extend(commit.new_nodes.iter().cloned());
        self.head = Some(Head { commit: commit.cid, rev: commit.rev, data: commit.data });
        self.rev += 1;
        applied
    }
}

type Ops<'a> = Vec<(Action, &'a str, Option<u64>, Option<u64>)>;

/// The batch's ops, and that its slice has these records and no others.
fn check(applied: &Applied, ops: Ops, sent: &[u64], cids: &[Option<u64>]) {
    assert_eq!(applied.ops.len(), ops.len());
    for (op, (action, key, prev, new)) in applied.ops.iter().zip(ops) {
        assert!(op.action == action && op.key == format!("com.example.note/{key}").as_bytes());
        assert!(op.prev == prev.map(cid) && op.cid == new.map(cid));
    }
    let blocks = tests::sent(applied);
    for n in 0..100 {
        assert_eq!(blocks.iter().filter(|(c, _)| *c == cid(n)).count(), sent.contains(&n) as usize, "{n}");
    }
    assert!(applied.cids.iter().copied().eq(cids.iter().map(|n| n.map(cid))));
}

#[test]
fn keys_written_twice() {
    use Action::*;
    let mut repo = Repo::new();
    let first = &repo.head.unwrap();
    let run = |writes| repo.try_commit(writes).ok().unwrap();
    let check = |writes, ops: Ops, sent: &[u64], cids: &[Option<u64>], same: bool| {
        let applied = run(writes);
        check(&applied, ops, sent, cids);
        assert!(applied.prev_data == Some(first.data) && applied.since == Some(first.rev));
        assert!(applied.commit.prev == Some(first.commit) && applied.commit.cid != first.commit);
        assert_eq!(applied.commit.data == first.data, same);
    };
    check(vec![create("new", 2), update("new", 3)], vec![(Create, "new", None, Some(3))], &[3], &[Some(2), Some(3)], false);
    let updated = vec![(Update, "old", Some(OLD), Some(3))];
    check(vec![update("old", 2), update("old", 3)], updated, &[3], &[Some(2), Some(3)], false);
    check(vec![update("old", 2), delete("old")], vec![(Delete, "old", Some(OLD), None)], &[], &[Some(2), None], false);
    let updated = vec![(Update, "old", Some(OLD), Some(2))];
    check(vec![delete("old"), create("old", 2)], updated, &[2], &[None, Some(2)], false);
    // These change nothing, and still commit. The record that a batch leaves written is sent.
    check(vec![update("old", 2), update("old", OLD)], vec![], &[OLD], &[Some(2), Some(OLD)], true);
    check(vec![update("old", OLD)], vec![], &[OLD], &[Some(OLD)], true);
    check(vec![delete("old"), create("old", OLD)], vec![], &[OLD], &[None, Some(OLD)], true);
    check(vec![create("new", 2), delete("new")], vec![], &[], &[Some(2), None], true);
    check(vec![delete("new")], vec![], &[], &[None], true);
    check(vec![], vec![], &[], &[], true);
    // The repository has the record already, at another key.
    check(vec![create("new", OLD)], vec![(Create, "new", None, Some(OLD))], &[OLD], &[Some(OLD)], false);
    let moved = vec![(Create, "new", None, Some(OLD)), (Delete, "old", Some(OLD), None)];
    check(vec![create("new", OLD), delete("old")], moved, &[OLD], &[Some(OLD), None], false);
    // One record at two new keys is sent once.
    let twice = vec![(Create, "z", None, Some(2)), (Create, "a", None, Some(2))];
    check(vec![create("z", 2), create("a", 2)], twice, &[2], &[Some(2), Some(2)], false);

    // What was replaced on the way, and what is at another key, doesn't matter to the next commit.
    repo.commit(vec![create("new", 2), update("new", 3), delete("old")]);
    let applied = repo.commit(vec![update("new", 4), create("old", OLD)]);
    self::check(&applied, vec![(Update, "new", Some(3), Some(4)), (Create, "old", None, Some(OLD))], &[OLD, 4], &[Some(4), Some(OLD)]);
}

#[test]
fn refused() {
    let repo = Repo::new();
    let refuse = |writes, error| assert!(repo.try_commit(writes).err() == Some(error));
    refuse(vec![create("old", 2)], RepoError::Exists(0));
    refuse(vec![update("new", 2)], RepoError::Absent(0));
    refuse(vec![create("new", 2), create("new", 3)], RepoError::Exists(1));
    refuse(vec![create("new", 2), update("old", 2), delete("old"), update("old", 3)], RepoError::Absent(3));
    refuse(vec![delete("old"), delete("old"), create("new", 1), create("b", 2), create("new", 1)], RepoError::Exists(4));
    refuse(vec![create("a", 2), create("a b", 2)], RepoError::BadKey(1));
    refuse(vec![Write::Create { key: b"note".to_vec(), record: record(1) }], RepoError::BadKey(0));
    // To delete what isn't there does nothing, whatever it is called.
    assert!(repo.try_commit(vec![Write::Delete { key: b"note".to_vec() }]).is_ok());
    // An empty repository.
    let none = Repo { store: Memory::default(), head: None, rev: 5 };
    assert!(none.try_commit(vec![update("old", 2)]).err() == Some(RepoError::Absent(0)));
    let first = none.try_commit(vec![create("old", 2)]).ok().unwrap();
    assert!(first.prev_data.is_none() && first.since.is_none() && first.commit.prev.is_none() && tests::sent(&first).len() == 3);
}

/// Commits that replace the only record: the tree is then as one in which nothing else ever was. See vectors/tree/emptied.mjs.
#[test]
fn replacing_the_only_record() {
    let text = std::fs::read_to_string(tests::vectors().join("emptied.json")).unwrap();
    let cases: serde_json::Value = serde_json::from_str(&text).unwrap();
    for case in cases.as_array().unwrap() {
        let key = |value: &serde_json::Value| value.as_str().unwrap().as_bytes().to_vec();
        let mut repo = Repo { store: Memory::default(), head: None, rev: 5 };
        repo.commit(vec![Write::Create { key: key(&case["before"][0]), record: record(case["before"][1].as_u64().unwrap()) }]);
        let writes = case["writes"].as_array().unwrap().iter().map(|write| match write[2].as_u64() {
            Some(n) => Write::Create { key: key(&write[1]), record: record(n) },
            None => Write::Delete { key: key(&write[1]) },
        });
        let applied = repo.commit(writes.collect());
        assert_eq!(applied.commit.data.to_text(), case["root"].as_str().unwrap());
        assert_eq!(applied.ops.len(), 2);
    }
    assert_eq!(cases.as_array().unwrap().len(), 18);
}

/// A record may be the block of a node that the slice has too, new or not. It is sent once, as any block.
#[test]
fn records_that_are_nodes() {
    let keys = |at| (0..).map(|i| format!("com.example.note/{i}").into_bytes()).filter(move |key| tests::layer(key) == at);
    let (low, high) = (keys(0).next().unwrap(), keys(1).next().unwrap());
    let (leaf, blocks) = tests::tree_of(&[(low.clone(), cid(1))].into());
    let both = || {
        let first = Write::Create { key: low.clone(), record: record(1) };
        vec![first, Write::Create { key: high.clone(), record: blocks[&leaf].clone() }]
    };
    for commits in [vec![both()], both().into_iter().map(|write| vec![write]).collect()] {
        let mut repo = Repo { store: Memory::default(), head: None, rev: 5 };
        let applied = commits.into_iter().map(|writes| repo.commit(writes)).last().unwrap();
        assert!(applied.ops.last().unwrap().cid == Some(leaf));
        let mut sent: Vec<Cid> = tests::sent(&applied).into_iter().map(|(cid, _)| cid).collect();
        assert!(sent.contains(&leaf) && sent.contains(&applied.commit.data) && sent.contains(&applied.commit.cid));
        let count = sent.len();
        sent.sort();
        sent.dedup();
        assert_eq!(sent.len(), count);
    }
}

/// An event's CAR may have `MAX_SLICE` bytes, whether two large blocks or many small ones fill it, and none more. What its
/// blocks have is less.
#[test]
fn slices_too_big() {
    let record = |i: usize, size: usize| {
        let mut out = Vec::new();
        cbor::encode(&cbor::Value::Bytes(vec![i as u8; size]), &mut out);
        out
    };
    for (count, size) in [(2, 990_000), (200, 9_700)] {
        let repo = Repo::new();
        let write = |extra: usize| {
            let create = |i: usize| Write::Create {
                key: format!("com.example.note/new{i:03}").into_bytes(),
                record: record(i, size + extra / count + usize::from(i < extra % count)),
            };
            (0..count).map(create).collect::<Vec<Write>>()
        };
        let left = MAX_SLICE - repo.try_commit(write(0)).ok().unwrap().car.len();
        let largest = repo.try_commit(write(left)).ok().unwrap();
        assert_eq!(largest.car.len(), MAX_SLICE);
        let contents = sent(&largest).iter().map(|(_, block)| block.len()).sum::<usize>();
        println!("{count} records: a CAR of {MAX_SLICE} bytes, whose blocks have {contents}");
        assert!(repo.try_commit(write(left + 1)).err() == Some(RepoError::TooBig));
    }
}

/// A store that fails at any of the gets fails the batch with its error, and the same batch works after that.
#[test]
fn failing_stores() {
    let mut repo = Repo::new();
    let removed: Vec<Write> = (0..200).filter(|i| i % 3 == 0).map(|i| delete(&format!("{i:03}"))).collect();
    let batches = [vec![create("new", 2)], vec![delete("old")], vec![update("100", 2), create("1000", 3)], vec![], removed];
    for writes in batches {
        repo.store.reset();
        let expected = repo.try_commit(copy(&writes)).ok().unwrap();
        let gets = repo.store.gets.get();
        for n in 0..gets {
            for error in [BlockError::Missing, BlockError::Cold, BlockError::Failed] {
                repo.store.reset();
                repo.store.fail.set(Some((n, error)));
                let found = repo.try_commit(copy(&writes)).err();
                assert!(found == Some(RepoError::Tree(MstError::Block(error, repo.store.asked.borrow()[n]))));
                assert_eq!(repo.store.gets.get(), n + 1);
            }
        }
        repo.store.reset();
        let again = repo.try_commit(copy(&writes)).ok().unwrap();
        assert!(again.car == expected.car && again.commit.cid == expected.commit.cid);
        println!("{} writes, {gets} gets", writes.len());
    }
    repo.commit(vec![create("new", 2)]);
}
