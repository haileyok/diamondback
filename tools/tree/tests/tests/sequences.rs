//! The commits in vectors/tree/sequences.jsonl, which atmos and the reference ran as well (gen and ref.mjs there). Files
//! named in TREE_SEQUENCES are run too. With TREE_EVENTS, the events go to that folder for vectors/tree/check.
use cbor::{Cid, Codec};
use curve::{Curve, SecretKey};
use mst::{Tree, diff};
use repo::{Action, Applied, Write, apply, commit_event, sync_event};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet as Set};
use std::fs::File;
use std::io::{BufRead, BufReader};
use store::Head;
use syntax::{Datetime, Did, Tid};
use tests::{Map, Memory, digest, record, sent, sorted_digest, tree_of, vectors, walk};

/// The SHA-256 of all events of sequences.jsonl as they are in the file for vectors/tree/check, which accepts them.
const EVENTS: &str = "14db31ee26929de403b8a6717cd0885603bd12f62d31656e994359dfe7699099";

fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value[name].as_str().unwrap()
}

#[derive(Default, Debug)]
struct Totals {
    runs: usize,
    commits: usize,
    writes: usize,
    /// Commits that the reference has right.
    referenced: usize,
    /// New nodes that the tree had before the commit too.
    rewritten: usize,
    nodes: usize,
    most_bytes: usize,
    inverted_ops: usize,
    highest_root: usize,
}

struct Run {
    did: Did,
    key: SecretKey,
    store: Memory,
    /// Goes on after each commit.
    warm: Tree,
    /// Is finished once in a few commits.
    long: Tree,
    head: Option<Head>,
    map: Map,
    nodes: Set<Cid>,
    events: Vec<u8>,
}

#[test]
fn sequences() {
    let mut files = vec![vectors().join("sequences.jsonl")];
    if let Ok(more) = std::env::var("TREE_SEQUENCES") {
        files.extend(more.split_whitespace().map(|file| file.into()));
    }
    let threads: Vec<_> = files.into_iter().map(|file| std::thread::spawn(move || run_file(&file))).collect();
    for thread in threads {
        let totals = thread.join().unwrap();
        println!("{totals:?}");
        assert!(totals.referenced > 0);
    }
}

fn run_file(file: &std::path::Path) -> Totals {
    let mut totals = Totals::default();
    let mut events = Vec::new();
    for line in BufReader::new(File::open(file).unwrap()).lines() {
        let vector: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let mut key = [0; 32];
        for i in 0..32 {
            key[i] = u8::from_str_radix(&text(&vector, "key")[2 * i..2 * i + 2], 16).unwrap();
        }
        let mut run = Run {
            did: Did::parse(text(&vector, "did")).unwrap(),
            key: SecretKey::from_bytes(Curve::K256, &key).unwrap(),
            store: Memory::default(),
            warm: Tree::empty(),
            long: Tree::empty(),
            head: None,
            map: Map::new(),
            nodes: Set::new(),
            events,
        };
        let mut rev = Tid::parse(text(&vector, "rev")).unwrap();
        let first = run.commit(Vec::new(), rev, &mut totals);
        assert_eq!(first.commit.cid.to_text(), text(&vector, "commit"));
        for commit in vector["commits"].as_array().unwrap() {
            let writes = commit["writes"].as_array().unwrap();
            let writes = writes.iter().map(|write| {
                let (action, key) = (write[0].as_str().unwrap(), write[1].as_str().unwrap().into());
                (action.to_string(), key, record(write[2].as_u64().unwrap()))
            });
            rev = match commit["rev"].as_str() {
                Some(rev) => Tid::parse(rev).unwrap(),
                // The reference took more than one commit for these writes. Any time in between will do.
                None => {
                    let number = rev.to_text().bytes().fold(0, |n, digit| {
                        n << 5 | b"234567abcdefghijklmnopqrstuvwxyz".iter().position(|d| *d == digit).unwrap() as u64
                    });
                    tests::tid((number >> 10) + 1, 0)
                }
            };
            let old_nodes = run.nodes.clone();
            let applied = run.commit(writes.collect(), rev, &mut totals);

            assert_eq!(applied.commit.data.to_text(), text(commit, "root"));
            assert_eq!(run.map.len() as u64, commit["keys"].as_u64().unwrap());
            let new = applied.commit.new_nodes.iter().map(|(cid, _)| *cid);
            let added: Vec<Cid> = new.filter(|cid| !old_nodes.contains(cid)).collect();
            assert_eq!(sorted_digest(added.iter().copied()), text(commit, "nodes"));
            // Only a batch can change a node and change it back.
            assert!(added.len() == applied.commit.new_nodes.len() || commit["writes"].as_array().unwrap().len() > 1);
            totals.rewritten += applied.commit.new_nodes.len() - added.len();
            totals.nodes += added.len();
            if commit["slice"].is_null() {
                continue;
            }
            totals.referenced += 1;
            assert_eq!(applied.commit.cid.to_text(), text(commit, "commit"));
            assert_eq!(digest(added), text(commit, "order"));
            let slice = sent(&applied);
            assert_eq!(slice.len() as u64, commit["blocks"].as_u64().unwrap());
            assert_eq!(sorted_digest(slice.iter().map(|(cid, _)| *cid)), text(commit, "slice"));
            let bytes = slice.iter().map(|(_, block)| block.len()).sum::<usize>();
            assert_eq!(bytes as u64, commit["bytes"].as_u64().unwrap());
            totals.most_bytes = totals.most_bytes.max(bytes);
            let mut proof = Vec::new();
            let key = commit["writes"][0][1].as_str().unwrap().as_bytes();
            assert!(Tree::open(applied.commit.data).proof(&run.store, key, &mut proof).is_ok());
            assert_eq!(digest(proof.into_iter().map(|(cid, _)| cid)), text(commit, "proof"));
        }
        events = run.events;
        totals.runs += 1;
    }
    let name = file.file_stem().unwrap().to_str().unwrap();
    if let Ok(folder) = std::env::var("TREE_EVENTS") {
        std::fs::write(format!("{folder}/{name}.events"), &events).unwrap();
    }
    if name == "sequences" {
        assert_eq!(tests::hex(&events), EVENTS);
    }
    totals
}

impl Run {
    fn commit(&mut self, writes: Vec<(String, Vec<u8>, Vec<u8>)>, rev: Tid, totals: &mut Totals) -> Applied {
        totals.commits += 1;
        totals.writes += writes.len();
        let before = self.map.clone();
        let mut first_named: Vec<Vec<u8>> = Vec::new();
        // To look for keys changes nothing.
        for key in before.keys().step_by(before.len() / 3 + 1).chain(writes.iter().map(|(_, key, _)| key)) {
            assert!(self.warm.get(&self.store, key) == Ok(before.get(key).copied()));
        }
        let mut hashes = 0;
        let mut list = Vec::new();
        for (action, key, record) in writes {
            let value = Cid::of(Codec::DagCbor, &record);
            if !first_named.contains(&key) {
                first_named.push(key.clone());
            }
            let old = self.map.get(&key).copied();
            let is_delete = action == "delete";
            for tree in [&mut self.warm, &mut self.long] {
                let was = if is_delete { tree.remove(&self.store, &key) } else { tree.put(&self.store, &key, value) };
                assert!(was.ok().unwrap() == old);
            }
            if is_delete {
                self.map.remove(&key);
            } else {
                self.map.insert(key.clone(), value);
            }
            hashes += 2 - is_delete as u64;
            list.push(match action.as_str() {
                "create" => Write::Create { key, record },
                "update" => Write::Update { key, record },
                _ => Write::Delete { key },
            });
        }

        // The commit, with its costs: no node is read twice, and nothing is hashed but the record and the key of each
        // write, a key of the root, each new node, and the commit with and without its signature.
        self.store.reset();
        let calls = hash::CALLS.get().0;
        let head = self.head.as_ref();
        let applied = apply(7, &self.did, head, &self.store, list, &self.key, rev).ok().unwrap();
        hashes += 2 + applied.commit.new_nodes.len() as u64;
        let has_root_key = self.head.is_some() && !before.is_empty();
        assert_eq!(hash::CALLS.get().0 - calls, hashes + has_root_key as u64);
        let asked = self.store.asked.borrow().clone();
        assert_eq!(asked.iter().collect::<std::collections::BTreeSet<_>>().len(), asked.len());

        // It is the map's tree, and the blocks are those that were missing.
        let commit = &applied.commit;
        for (cid, block) in &commit.new_nodes {
            assert!(Cid::of(Codec::DagCbor, block) == *cid);
            self.store.blocks.insert(*cid, block.clone());
        }
        let (root, blocks) = tree_of(&self.map);
        assert!(commit.data == root);
        assert!(commit.new_nodes.iter().all(|(cid, _)| blocks.contains_key(cid)));
        let (order, found) = walk(&self.store, root);
        assert!(found == self.map && order.len() == blocks.len());
        let mut new = Vec::new();
        // Before it is finished, it gives the other nodes of a proof, for more keys too. A tree that nobody
        // edited finds them in another way, as it opens every node in full.
        let written: Set<Vec<u8>> = first_named.iter().cloned().collect();
        let more: Set<Vec<u8>> = self.map.keys().step_by(self.map.len() / 3 + 1).chain(&written).cloned().collect();
        let proofs = [written, more].map(|keys| {
            let keys: Vec<Vec<u8>> = keys.into_iter().collect();
            let (mut all, mut old) = (Vec::new(), Vec::new());
            assert!(Tree::open(root).covering(&self.store, &keys, &mut all).is_ok());
            assert!(self.warm.covering(&self.store, &keys, &mut old).is_ok());
            (all, old)
        });
        assert!(self.warm.finish(&mut new) == root);
        for (all, old) in proofs {
            let given: Set<_> = old.iter().chain(&new).collect();
            assert!(given == all.iter().collect() && given.len() == old.len() + new.len());
        }
        assert!(new.iter().map(|(cid, _)| cid).eq(commit.new_nodes.iter().map(|(cid, _)| cid)));
        if totals.commits % 5 == 0 {
            let mut new = Vec::new();
            assert!(self.long.finish(&mut new) == root);
            assert!(new.iter().all(|(cid, block)| blocks.get(cid) == Some(block)));
        }

        // The changes, the ops and the difference are those of the maps.
        let mut changed = BTreeMap::new();
        for key in before.keys().chain(self.map.keys()) {
            let (old, new) = (before.get(key).copied(), self.map.get(key).copied());
            if old != new {
                changed.insert(key.clone(), (old, new));
            }
        }
        let first_named = first_named.into_iter();
        let named: Vec<_> = first_named.filter(|key| before.contains_key(key) || self.map.contains_key(key)).collect();
        assert!(commit.changes.iter().map(|change| &change.key).eq(&named));
        for change in &commit.changes {
            let value = change.record.as_ref().map(|(cid, bytes)| {
                assert!(Cid::of(Codec::DagCbor, bytes) == *cid);
                *cid
            });
            assert!(value == self.map.get(&change.key).copied());
        }
        assert!(applied.ops.iter().map(|op| &op.key).eq(named.iter().filter(|key| changed.contains_key(*key))));
        for op in &applied.ops {
            assert!((op.prev, op.cid) == changed[&op.key]);
            let action = match changed[&op.key] {
                (None, _) => Action::Create,
                (_, None) => Action::Delete,
                _ => Action::Update,
            };
            assert!(op.action == action);
        }
        if let Some(head) = &self.head {
            let found = diff(&self.store, head.data, root).ok().unwrap();
            assert!(found.into_iter().map(|d| (d.key, (d.old, d.new))).eq(changed));
        }

        // The slice is enough to undo the ops, in whatever order, and to see that each was done.
        let slice = sent(&applied);
        let sent = Memory { blocks: slice.iter().cloned().collect(), ..Memory::default() };
        assert_eq!(sent.blocks.len(), slice.len());
        assert!(sent.blocks.contains_key(&commit.cid) && sent.blocks.contains_key(&root));
        if let Some(head) = &self.head {
            let mut tree = Tree::open(root);
            let half = applied.ops.len() / 2;
            for op in applied.ops[half..].iter().rev().chain(&applied.ops[..half]) {
                assert!(op.cid.is_none_or(|cid| sent.blocks.contains_key(&cid)));
                let was = match op.prev {
                    Some(prev) => tree.put(&sent, &op.key, prev),
                    None => tree.remove(&sent, &op.key),
                };
                assert!(was.ok().unwrap() == op.cid);
                totals.inverted_ops += 1;
            }
            assert!(tree.finish(&mut Vec::new()) == head.data);
        }

        let time = Datetime::parse("2026-12-18T00:00:00.000Z").unwrap();
        for mut event in [commit_event(&self.did, &applied, &time, 5), sync_event(&self.did, &applied.commit, &time, 5)] {
            assert!(event.bytes[event.seq_at - 1] == 0x1b && event.account == 7 && event.time_ms == 5);
            let seq = (1u64 << 32) + totals.commits as u64;
            event.bytes[event.seq_at..event.seq_at + 8].copy_from_slice(&seq.to_be_bytes());
            self.events.extend((event.bytes.len() as u32).to_be_bytes());
            self.events.extend(event.bytes);
        }
        self.nodes = blocks.keys().copied().collect();
        totals.highest_root = totals.highest_root.max(self.map.keys().map(|key| tests::layer(key)).max().unwrap_or(0));
        self.head = Some(Head { commit: commit.cid, rev, data: root });
        applied
    }
}
