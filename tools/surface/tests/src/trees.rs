//! What ordinary writes to large repositories write, for the line beyond which they would cost more points (`TREE` in server's limits.rt). None of
//! these comes to it. It takes some minutes, so it only runs if somebody asks for it:
//!
//!     tools/surface/check.sh test -p tests -- --ignored --nocapture trees::
//!     WRITES=1000000 tools/surface/check.sh ..       # a million of each in three of the trees, which takes half an hour
//!
//! The tree is made by crates/mst from a million keys, and each write is one of crates/repo on that same tree.

use curve::{Curve, SecretKey};
use mst::{BlockError, Blocks, Tree};
use server::weigh;
use std::collections::HashMap;
use store::{Batch, Head};
use syntax::{Datetime, Did, Tid};

struct Memory(HashMap<[u8; 32], Vec<u8>>);

impl Blocks for Memory {
    fn get(&self, cid: &cbor::Cid) -> Result<Vec<u8>, BlockError> {
        self.0.get(&cid.digest).cloned().ok_or(BlockError::Missing)
    }
}

/// xorshift64*, so that each run has the same trees.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545f4914f6cdd1d)
    }

    fn below(&mut self, end: usize) -> usize {
        (self.next() >> 16) as usize % end
    }

    fn letters(&mut self, length: usize) -> String {
        (0..length).map(|_| b"234567abcdefghijklmnopqrstuvwxyz"[self.below(32)] as char).collect()
    }
}

/// How an account names its records. `micros` is when it writes this one.
type Naming = fn(dice: &mut Dice, micros: u64) -> String;

fn tid(micros: u64) -> String {
    Tid::from_parts(micros, 7).unwrap().to_text()
}

/// As Bluesky's app does it.
fn social(dice: &mut Dice, micros: u64) -> String {
    let kind = match dice.below(100) {
        0..60 => "feed.like",
        60..78 => "feed.post",
        78..88 => "feed.repost",
        88..98 => "graph.follow",
        _ => "graph.block",
    };
    format!("app.bsky.{kind}/{}", tid(micros))
}

const NAMINGS: [(&str, Naming); 5] = [
    ("TIDs in five collections", social),
    ("TIDs in one", |_, micros| format!("app.bsky.feed.like/{}", tid(micros))),
    ("13 random letters", |dice, _| format!("app.bsky.feed.like/{}", dice.letters(13))),
    ("64 random letters", |dice, _| format!("com.example.archive.document/{}", dice.letters(64))),
    ("200 random letters", |dice, _| format!("com.example.archive.document/{}", dice.letters(200))),
];

fn record(dice: &mut Dice) -> Vec<u8> {
    let mut bytes = Vec::new();
    cbor::write_map(1, &mut bytes);
    cbor::write_text("n", &mut bytes);
    cbor::write_int((dice.next() >> 12) as i64, &mut bytes);
    bytes
}

/// Up to here a write costs what it costs at the reference.
const FREE: usize = 50_000;

struct Seen(Vec<usize>);

impl Seen {
    fn line(&mut self, what: &str, count: usize) {
        self.0.sort_unstable();
        let at = |part: f64| self.0[((self.0.len() - 1) as f64 * part) as usize];
        println!("    {what:22} {count:6}: half {:6}, one in 100 {:6}, one in 1,000 {:6}, largest {:6}", at(0.5), at(0.99), at(0.999), at(1.0));
        assert!(at(1.0) <= FREE);
    }
}

#[test]
#[ignore]
fn what_ordinary_writes_write() {
    let key = SecretKey::from_bytes(Curve::K256, &[7; 32]).unwrap();
    let did = Did::parse("did:plc:aaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
    let start = 1_700_000_000_000_000u64;
    let count = std::env::var("WRITES").map_or(10_000, |count| count.parse().unwrap());
    for (number, (name, naming)) in NAMINGS.into_iter().enumerate() {
        for size in [10_000usize, 100_000, 1_000_000] {
            if count > 10_000 && (size < 1_000_000 || ![0, 3, 4].contains(&number)) {
                continue;
            }
            let mut dice = Dice(0x9e3779b97f4a7c15 ^ size as u64);
            let mut memory = Memory(HashMap::new());
            let mut micros = start;
            let mut keys = Vec::with_capacity(size);
            let mut tree = Tree::empty();
            while keys.len() < size {
                micros += 1 + dice.below(60_000_000) as u64;
                let key = naming(&mut dice, micros);
                let cid = cbor::Cid::of(cbor::Codec::DagCbor, &record(&mut dice));
                if tree.put(&memory, key.as_bytes(), cid).ok().unwrap().is_none() {
                    keys.push(key);
                }
            }
            let mut nodes = Vec::new();
            let data = tree.finish(&mut nodes);
            println!("{name}, {size} records: {} nodes of {} bytes on average", nodes.len(), nodes.iter().map(|node| node.1.len()).sum::<usize>() / nodes.len());
            for (cid, bytes) in nodes {
                memory.0.insert(cid.digest, bytes);
            }
            let rev = Tid::from_parts(micros, 1).unwrap();
            let head = Head { commit: data, rev, data };
            // `None`: its event would be larger than 2 MB.
            let apply = |writes: Vec<repo::Write>| -> Option<usize> {
                let applied = match repo::apply(1, &did, Some(&head), &memory, writes, &key, Tid::from_parts(micros + 1_000_000, 1).unwrap()) {
                    Ok(applied) => applied,
                    Err(repo::RepoError::TooBig) => return None,
                    Err(_) => panic!("it can't be written"),
                };
                let time = Datetime::parse("2026-01-01T00:00:00.000Z").unwrap();
                let events = vec![repo::commit_event(&did, &applied, &time, 0)];
                let batch = Batch { expect: vec![], accounts: vec![], commits: vec![applied.commit], meta: vec![], deletions: vec![], events };
                Some(weigh(&batch).rest)
            };
            for (what, kind) in [("a create", 0), ("an update", 1), ("a delete", 2)] {
                let mut one = |dice: &mut Dice| {
                    let old = keys[dice.below(size)].clone().into_bytes();
                    let micros = micros + 1 + dice.below(60_000_000) as u64;
                    match kind {
                        0 => repo::Write::Create { key: naming(dice, micros).into_bytes(), record: record(dice) },
                        1 => repo::Write::Update { key: old, record: record(dice) },
                        _ => repo::Write::Delete { key: old },
                    }
                };
                let mut seen = Seen((0..count).map(|_| apply(vec![one(&mut dice)]).unwrap()).collect());
                seen.line(what, count);
                // The same key may come twice there, which is no mistake of the tree's.
                let mut seen = Seen(Vec::new());
                for _ in 0..100 {
                    let mut writes = Vec::new();
                    let mut known = std::collections::HashSet::new();
                    while writes.len() < 200 {
                        let write = one(&mut dice);
                        let (repo::Write::Create { key, .. } | repo::Write::Update { key, .. } | repo::Write::Delete { key }) = &write;
                        if known.insert(key.clone()) {
                            writes.push(write);
                        }
                    }
                    seen.0.extend(apply(writes).map(|rest| rest / 200));
                }
                if !seen.0.is_empty() {
                    seen.line("each of 200 at once", seen.0.len());
                }
            }
        }
    }
}
