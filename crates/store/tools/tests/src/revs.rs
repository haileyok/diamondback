//! Which rev a node has. What came after some rev is found by a walk that goes past each node which isn't newer, so a node that seems older than it is hides all
//! that is beneath it, and nobody hears of that.
//!
//! Anybody may write a record that has the bytes of a node, also of one of his own tree (an import takes any map for a record). Here such records come and go, and so do the nodes.

use crate::model::{Bytes, Depth, State, compare_export, compare_views};
use crate::node::Shelf;
use crate::sim::{Random, Sim};
use cbor::{Cid, Codec};
use mst::Tree;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use store::{Batch, Change, Commit, Engine, Options, Reads, checkpoints, node};
use syntax::Tid;

/// The rev of the first commit. Each one after it has the next one.
const FIRST: u64 = 10;

/// What comes between a commit and the next one.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Between {
    /// They are in one batch.
    Nothing,
    AnotherBatch,
    /// The housekeeper writes the account's files.
    Files,
    /// The process dies, and a start reads the log.
    Start,
    /// The same, but it reads most of it from a checkpoint.
    Checkpoint,
}

const BETWEEN: [Between; 5] = [Between::Nothing, Between::AnotherBatch, Between::Files, Between::Start, Between::Checkpoint];

struct World {
    disk: Sim,
    options: Options,
    clock: Arc<AtomicU64>,
    engine: Engine<Sim>,
    state: State,
    number: u32,
    nodes: Shelf,
    rev: u64,
    /// All blocks that there ever were.
    ever: Vec<Cid>,
    /// It isn't submitted yet.
    batch: Batch,
}

type Records = Vec<(Vec<u8>, Option<Vec<u8>>)>;

impl World {
    /// `base_bytes`: whether the account gets a base.
    fn new(base_bytes: u64) -> World {
        let clock = Arc::new(AtomicU64::new(1_790_000_000_000));
        let time = clock.clone();
        let mut options = Options::new();
        options.by_hand = true;
        options.segment_bytes = 64 << 10;
        options.segment_age_ms = 1000;
        options.keep_events_ms = 0;
        options.base_bytes = base_bytes;
        options.clock = Arc::new(move || time.load(Ordering::Relaxed));
        options.steady = crate::forwards(options.clock.clone());
        options.report = Arc::new(|text| panic!("{text}"));
        let disk = Sim::new(1);
        let engine = Engine::open_on(disk.clone(), &options).unwrap();
        let number = engine.reserve_account();
        let batch = Batch { accounts: vec![(number, "did:plc:revs".to_string())], ..Batch::empty() };
        let mut world = World { disk, options, clock, engine, state: State::new(), number, nodes: Shelf::default(), rev: FIRST, ever: Vec::new(), batch };
        world.commit((0..60).map(|it| (key(it), Some(vec![0x18, 100 + it as u8]))).collect());
        world.submit();
        world
    }

    /// Puts a commit into the batch, on what the account has with those that are in it already.
    fn commit(&mut self, records: Records) {
        let state = if self.batch.commits.is_empty() { self.state.clone() } else { self.state.after(&self.batch) };
        let head = state.owners.get(&self.number).and_then(|owner| owner.head);
        let mut tree = head.map_or_else(Tree::empty, |head| Tree::open(head.data));
        let changes: Vec<Change> = records.into_iter().map(|(key, bytes)| Change { key, record: bytes.map(|bytes| (Cid::of(Codec::DagCbor, &bytes), bytes)) }).collect();
        for Change { key, record } in &changes {
            match record {
                Some((cid, _)) => assert!(tree.put(&self.nodes, key, *cid).is_ok()),
                None => assert!(tree.remove(&self.nodes, key).is_ok()),
            }
        }
        let mut new_nodes = Vec::new();
        let data = tree.finish(&mut new_nodes);
        self.nodes.0.extend(new_nodes.iter().map(|(cid, bytes)| (cid.to_bytes(), bytes.clone())));
        let mut commit_block = Vec::new();
        cbor::write_text(&format!("the commit {}", self.rev), &mut commit_block);
        let cid = Cid::of(Codec::DagCbor, &commit_block);
        self.ever.extend(new_nodes.iter().map(|node| node.0).chain(changes.iter().filter_map(|it| Some(it.record.as_ref()?.0))).chain([cid]));
        let rev = Tid::from_u64(self.rev);
        self.rev += 1;
        self.batch.commits.push(Commit { account: self.number, cid, prev: head.map(|head| head.commit), rev, data, commit_block, changes, new_nodes });
    }

    fn submit(&mut self) {
        let batch = std::mem::replace(&mut self.batch, Batch::empty());
        self.engine.submit(batch.clone()).ok().unwrap();
        while self.engine.sync() {}
        self.state = self.state.after(&batch);
    }

    fn go_on(&mut self, between: Between) {
        if between == Between::Nothing {
            return;
        }
        self.submit();
        match between {
            Between::Nothing | Between::AnotherBatch => {}
            Between::Files => {
                for _ in 0..3 {
                    self.clock.fetch_add(2000, Ordering::Relaxed);
                    self.engine.keep();
                }
                assert_eq!(self.engine.figures().tail, 0, "everything is in the files");
            }
            Between::Checkpoint => {
                let shared = &self.engine.shared;
                let kept = checkpoints::kept(&self.disk, shared.secret()).unwrap();
                checkpoints::write(&self.disk, shared.secret(), shared.figures().durable, 1, |after| shared.image(after), || shared.outline(), |end| shared.wait_for(end), &kept).unwrap();
                self.start();
            }
            Between::Start => self.start(),
        }
    }

    fn start(&mut self) {
        self.disk = self.disk.kill();
        self.engine = Engine::open_on(self.disk.clone(), &self.options).unwrap();
    }

    /// Whether the store says what it should: what came after each rev, and all blocks one by one, those that are gone too.
    fn check(&self, depth: Depth, what: &dyn Fn() -> String) {
        let owner = &self.state.owners[&self.number];
        let view = |reads| self.engine.view(self.number, reads).unwrap();
        let mut random = Random::new(self.rev);
        let same = compare_views(&view(Reads::Cached), &view(Reads::Wait), owner, &self.ever, &mut random, depth);
        assert_eq!(same, Ok(()), "{}", what());
        for since in FIRST - 1..=self.rev {
            assert_eq!(compare_export(&view(Reads::Cached), owner, Some(since), &mut random), Ok(()), "{}", what());
        }
    }
}

fn key(number: usize) -> Vec<u8> {
    format!("a.b.c/{number:03}").into_bytes()
}

/// The nodes on the way from the root to a key, the root first.
fn way(world: &World, key: &[u8]) -> Vec<Bytes> {
    let mut at = world.state.owners[&world.number].head.unwrap().data;
    let mut found = Vec::new();
    loop {
        let bytes = world.nodes.0[&at.to_bytes()].clone();
        let its = node::read(&bytes).unwrap();
        found.push(Arc::new(bytes));
        let after = its.entries.partition_point(|entry| entry.key.as_slice() < key);
        let below = if after == 0 { its.left } else { its.entries[after - 1].right };
        match below {
            Some(below) if its.entries.get(after).is_none_or(|entry| entry.key != key) => at = below,
            _ => return found,
        }
    }
}

/// A new key whose way through the tree is long, so that nodes come back beneath the one that it is about.
fn far(world: &World) -> Vec<u8> {
    let keys = (0..600).map(|number| format!("a.b.c/{:03}-{number}", number % 60).into_bytes());
    keys.max_by_key(|key| way(world, key).len()).unwrap()
}

/// Commits that write the bytes of one of the tree's own nodes as a record, and take it away again, so that the node comes back. Between any two of them anything may happen.
#[test]
fn a_record_that_is_a_node_of_the_same_tree() {
    let mut stories = 0;
    for base_bytes in [500, 1 << 20] {
        for depth in 0..2 {
            for code in 0..BETWEEN.len().pow(4) {
                let between: Vec<Between> = (0..4).map(|place| BETWEEN[code / BETWEEN.len().pow(place) % BETWEEN.len()]).collect();
                let mut world = World::new(base_bytes);
                // Half of them begin with files, so that the node is older than all that follows.
                if code % 2 == 0 {
                    world.go_on(Between::Files);
                }
                let (one, other) = (far(&world), key(777));
                let way = way(&world, &one);
                assert!(way.len() > 2);
                let node = Some(way[depth].to_vec());
                let commits: [Records; 5] = [
                    vec![(one.clone(), node.clone())],
                    // The tree is as it was.
                    vec![(one.clone(), None)],
                    vec![(one.clone(), node.clone()), (other.clone(), node.clone())],
                    vec![(one.clone(), None), (key(5), node.clone())],
                    vec![(other.clone(), None), (key(5), Some(vec![0x18, 105]))],
                ];
                let what = || format!("base_bytes {base_bytes}, the node {depth} from the root, {between:?}, code {code}");
                for (number, records) in commits.into_iter().enumerate() {
                    world.commit(records);
                    if let Some(between) = between.get(number) {
                        world.go_on(*between);
                    } else {
                        world.go_on(Between::AnotherBatch);
                    }
                    if world.batch.commits.is_empty() {
                        world.check(Depth::Some, &what);
                    }
                }
                let root = world.state.owners[&world.number].head.unwrap().data;
                assert_eq!(world.nodes.0[&root.to_bytes()], *way[0], "the tree is as it was in the beginning");
                // What the files have of that.
                world.go_on(Between::Files);
                world.check(Depth::All, &what);
                stories += 1;
            }
        }
    }
    println!("{stories} stories");
}
