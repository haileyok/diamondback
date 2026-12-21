//! What a commit costs: hashes, gets and allocations for a create, an update, a delete and a covering proof, in repositories of 1,000 to
//! 100,000 records. Each commit starts from the head's CID alone, as after a restart.
use cbor::{Cid, Codec};
use curve::{Curve, SecretKey};
use mst::Tree;
use repo::{Write, apply};
use std::time::Instant;
use store::Head;
use syntax::Did;
use tests::{ALLOCATED, Map, Memory, record, tree_of};

#[derive(Default)]
struct Costs {
    hashes: u64,
    blocks: u64,
    allocations: u64,
    gets: usize,
    most_gets: usize,
    nodes: usize,
    sent: usize,
    bytes: usize,
    seconds: f64,
}

/// A record's key by when it was made: 6 in 10 are likes, 3 posts and 1 follows.
fn key(n: u64) -> Vec<u8> {
    let collection = ["like", "post", "like", "like", "follow", "like", "post", "like", "post", "like"][n as usize % 10];
    let area = if collection == "follow" { "graph" } else { "feed" };
    let rkey = tests::tid(1_700_000_000_000_000 + n * 97_000_003, 7).to_text();
    format!("app.bsky.{area}.{collection}/{rkey}").into_bytes()
}

#[test]
fn costs() {
    let did = Did::parse("did:plc:ewvi7nxzyoun6zhxrhs64oiz").unwrap();
    let secret = SecretKey::from_bytes(Curve::K256, &[0x11; 32]).unwrap();
    println!("records  what     hashes  compressions  allocations  gets (most)  new nodes  slice: blocks, bytes  microseconds");
    for size in [1_000, 10_000, 100_000u64] {
        let map: Map = (0..size).map(|n| (key(n), Cid::of(Codec::DagCbor, &record(n)))).collect();
        let (data, blocks) = tree_of(&map);
        let mut sizes: Vec<usize> = blocks.iter().map(|(_, block)| block.len()).collect();
        sizes.sort();
        println!("{size:7}  {} nodes of {} bytes on average, and {} at most", sizes.len(), sizes.iter().sum::<usize>() / sizes.len(), sizes[sizes.len() - 1]);
        let store = Memory { blocks: blocks.into_iter().collect(), ..Memory::default() };
        let head = Head { commit: data, rev: tests::tid(5, 0), data };
        for what in ["create", "insert", "update", "delete", "covering"] {
            let mut sum = Costs::default();
            let runs = 1000;
            for i in 0..runs {
                let old = key(i * 7919 % size);
                let mut among = old.clone();
                among.push(b'x');
                let write = match what {
                    // The next record in time, which is after all others of its collection.
                    "create" => Write::Create { key: key(size + i), record: record(i) },
                    // One among the others.
                    "insert" => Write::Create { key: among, record: record(i) },
                    "update" => Write::Update { key: old, record: record(size + i) },
                    "delete" => Write::Delete { key: old },
                    _ => {
                        let mut out = Vec::new();
                        store.reset();
                        let before = hash::CALLS.get();
                        let allocated = ALLOCATED.get().0;
                        let start = Instant::now();
                        assert!(Tree::open(data).covering(&store, &[old], &mut out).is_ok());
                        sum.seconds += start.elapsed().as_secs_f64();
                        sum.allocations += ALLOCATED.get().0 - allocated;
                        sum.count(&store, before);
                        sum.sent += out.len();
                        sum.bytes += out.iter().map(|(_, block)| block.len()).sum::<usize>();
                        assert_eq!(store.gets.get(), out.len());
                        continue;
                    }
                };
                store.reset();
                let before = hash::CALLS.get();
                let allocated = ALLOCATED.get().0;
                let start = Instant::now();
                let applied = apply(1, &did, Some(&head), &store, vec![write], &secret, tests::tid(6, 0)).ok().unwrap();
                sum.seconds += start.elapsed().as_secs_f64();
                sum.allocations += ALLOCATED.get().0 - allocated;
                sum.count(&store, before);
                sum.nodes += applied.commit.new_nodes.len();
                // The record, the key's layer, the root's layer, each new node, and the commit twice.
                let own = if what == "delete" { 4 } else { 5 };
                assert_eq!(hash::CALLS.get().0 - before.0, own + applied.commit.new_nodes.len() as u64);
                let sent = tests::sent(&applied);
                sum.sent += sent.len();
                sum.bytes += sent.iter().map(|(_, block)| block.len()).sum::<usize>();
                let asked = store.asked.borrow();
                assert_eq!(asked.iter().collect::<std::collections::HashSet<_>>().len(), asked.len());
            }
            let mean = |n: f64| n / runs as f64;
            // Gets are few because edits open only what they change, and allocations because they pass the other nodes.
            if size == 100_000 && what != "covering" {
                assert!(mean(sum.gets as f64) < 9.22 && mean(sum.allocations as f64) < if what == "create" { 65.0 } else { 69.0 });
            }
            println!(
                "{size:7}  {what:8} {:6.1}  {:12.1}  {:11.1}  {:4.1} ({:4})  {:9.1}  {:13.1}, {:5.0}  {:12.1}",
                mean(sum.hashes as f64),
                mean(sum.blocks as f64),
                mean(sum.allocations as f64),
                mean(sum.gets as f64),
                sum.most_gets,
                mean(sum.nodes as f64),
                mean(sum.sent as f64),
                mean(sum.bytes as f64),
                mean(sum.seconds * 1e6),
            );
        }
    }
}

impl Costs {
    fn count(&mut self, store: &Memory, before: (u64, u64)) {
        let now = hash::CALLS.get();
        self.hashes += now.0 - before.0;
        self.blocks += now.1 - before.1;
        self.gets += store.gets.get();
        self.most_gets = self.most_gets.max(store.gets.get());
    }
}
