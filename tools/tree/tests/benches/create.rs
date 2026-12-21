//! Where the time and the memory of one create, update or delete go: run.sh bench -p tests
//!
//! Each commit starts from the head's CID alone. The store is a map in memory, whose gets copy a block like any store's.
use cbor::{Cid, Codec};
use curve::{Curve, SecretKey};
use mst::Tree;
use repo::{Write, apply, commit_event};
use std::time::Instant;
use store::Head;
use syntax::{Datetime, Did};
use tests::{ALLOCATED, Map, Memory, record, tree_of};

/// Microseconds, allocations, bytes allocated, and blocks of 64 bytes hashed.
#[derive(Default)]
struct Cost([f64; 4]);

impl Cost {
    fn of<T>(&mut self, work: impl FnOnce() -> T) -> T {
        let (hashed, allocated, start) = (hash::CALLS.get().1, ALLOCATED.get(), Instant::now());
        let done = work();
        let time = start.elapsed().as_nanos() as f64 / 1000.0;
        let now = ALLOCATED.get();
        let more = [time, (now.0 - allocated.0) as f64, (now.1 - allocated.1) as f64, (hash::CALLS.get().1 - hashed) as f64];
        for (sum, more) in self.0.iter_mut().zip(more) {
            *sum += more;
        }
        done
    }

    fn print(&self, name: &str, runs: u64) {
        let mean = self.0.map(|sum| sum / runs as f64);
        println!("    {name:22} {:7.1} us  {:6.1} allocations  {:8.0} bytes  {:6.1} hashed", mean[0], mean[1], mean[2], mean[3]);
    }
}

fn key(n: u64) -> Vec<u8> {
    let collection = ["like", "post", "like", "like", "follow", "like", "post", "like", "post", "like"][n as usize % 10];
    let area = if collection == "follow" { "graph" } else { "feed" };
    let rkey = tests::tid(1_700_000_000_000_000 + n * 97_000_003, 7).to_text();
    format!("app.bsky.{area}.{collection}/{rkey}").into_bytes()
}

fn main() {
    let did = Did::parse("did:plc:ewvi7nxzyoun6zhxrhs64oiz").unwrap();
    let secret = SecretKey::from_bytes(Curve::K256, &[0x11; 32]).unwrap();
    let time = Datetime::parse("2026-12-18T00:00:00.000Z").unwrap();
    for size in [1_000, 100_000, 1_000_000u64] {
        let map: Map = (0..size).map(|n| (key(n), Cid::of(Codec::DagCbor, &record(n)))).collect();
        let (data, blocks) = tree_of(&map);
        let store = Memory { blocks: blocks.into_iter().collect(), ..Memory::default() };
        let head = Head { commit: data, rev: tests::tid(5, 0), data };
        let runs = 3000;
        let write = |i: u64, what| match what {
            "create" => Write::Create { key: key(size + i), record: record(i) },
            _ => Write::Delete { key: key(i * 7919 % size) },
        };
        for what in ["create", "delete"] {
            println!("{what}, of {size} records");
            let (mut warm, mut gets, mut edit, mut finish, mut covering, mut sign) =
                (Cost::default(), Cost::default(), Cost::default(), Cost::default(), Cost::default(), Cost::default());
            let (mut whole, mut event, mut drops) = (Cost::default(), Cost::default(), Cost::default());
            for i in 0..runs {
                store.reset();
                warm.of(|| apply(1, &did, Some(&head), &store, vec![write(i, what)], &secret, tests::tid(6, 0)).ok());
                let asked = store.asked.take();
                gets.of(|| asked.iter().map(|cid| store.blocks[cid].clone()).map(|b| b.len()).sum::<usize>());

                let (key, value) = match write(i, what) {
                    Write::Create { key, record } | Write::Update { key, record } => (key, Some(record)),
                    Write::Delete { key } => (key, None),
                };
                let cid = value.map(|record| Cid::of(Codec::DagCbor, &record));
                store.asked.take();
                let mut tree = Tree::open(data);
                edit.of(|| match cid {
                    Some(cid) => tree.put(&store, &key, cid).ok(),
                    None => tree.remove(&store, &key).ok(),
                });
                let keys = [key];
                let mut out = Vec::new();
                covering.of(|| tree.covering(&store, &keys, &mut out).ok());
                let mut new = Vec::new();
                finish.of(|| tree.finish(&mut new));
                drops.of(|| drop((tree, new, out)));
                sign.of(|| secret.sign(&hash::sha256(&[0; 180])));

                let write = write(i, what);
                store.asked.take();
                let applied = whole.of(|| {
                    apply(1, &did, Some(&head), &store, vec![write], &secret, tests::tid(6, 0)).ok().unwrap()
                });
                event.of(|| commit_event(&did, &applied, &time, 0));
            }
            let _ = warm;
            whole.print("apply", runs);
            gets.print("  the gets alone", runs);
            edit.print("  put or remove", runs);
            covering.print("  covering", runs);
            finish.print("  finish", runs);
            drops.print("  dropping them", runs);
            sign.print("  sign", runs);
            event.print("commit_event", runs);
        }
    }
}
