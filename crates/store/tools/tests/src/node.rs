//! A node's block, against the trees of `mst`.

use cbor::{Cid, Codec};
use mst::{BlockError, Blocks, Step, Tree, Walk};
use std::collections::HashMap;
use store::node::{self, Node};

#[derive(Clone, Default)]
pub struct Shelf(pub HashMap<[u8; 36], Vec<u8>>);

impl Blocks for Shelf {
    fn get(&self, cid: &Cid) -> Result<Vec<u8>, BlockError> {
        self.0.get(&cid.to_bytes()).cloned().ok_or(BlockError::Missing)
    }
}

/// A tree of random keys, some of them long and with much in common, and its root.
fn tree(random: &mut impl FnMut() -> u64, count: usize, shelf: &mut Shelf) -> Cid {
    let mut tree = Tree::empty();
    for i in 0..count {
        let collection = ["app.bsky.feed.post", "app.bsky.feed.like", "a.b.c"][(random() % 3) as usize];
        let mut key = format!("{collection}/{:x}", random() % (4 * count as u64)).into_bytes();
        if random() % 20 == 0 {
            key.resize(1024 - (random() % 3) as usize, b'x');
        }
        tree.put(shelf, &key, Cid::of(Codec::DagCbor, &i.to_le_bytes())).ok().unwrap();
    }
    let mut blocks = vec![];
    let root = tree.finish(&mut blocks);
    shelf.0.extend(blocks.into_iter().map(|(cid, block)| (cid.to_bytes(), block)));
    root
}

fn child(cid: &Option<Cid>, shelf: &Shelf, all: &mut Vec<(Vec<u8>, Cid)>) {
    if let Some(cid) = cid {
        let Node { left, entries } = node::read(&shelf.0[&cid.to_bytes()]).unwrap();
        child(&left, shelf, all);
        for entry in entries {
            all.push((entry.key, entry.value));
            child(&entry.right, shelf, all);
        }
    }
}

fn walked(root: Cid, shelf: &Shelf) -> Vec<(Vec<u8>, Cid)> {
    let (mut walk, mut all) = (Walk::new(root), vec![]);
    while let Some(step) = walk.next(shelf).ok().unwrap() {
        if let Step::Record { key, value } = step {
            all.push((key, value));
        }
    }
    all
}

/// Whether `mst` takes the block.
fn is_node(block: &[u8]) -> bool {
    let cid = Cid::of(Codec::DagCbor, block);
    let shelf = Shelf([(cid.to_bytes(), block.to_vec())].into());
    Walk::new(cid).next(&shelf).is_ok()
}

#[test]
fn trees() {
    let mut random = crate::random(1);
    for count in [0, 1, 2, 3, 10, 40, 300, 3000] {
        for _ in 0..4 {
            let mut shelf = Shelf::default();
            let root = tree(&mut random, count, &mut shelf);
            let mut all = vec![];
            child(&Some(root), &shelf, &mut all);
            assert!(all == walked(root, &shelf));
            assert_eq!(all.is_empty(), count == 0);
        }
    }
}

/// It takes a block just when `mst` does, so whatever `mst` proves of its own reader is worth knowing here.
#[test]
fn any_bytes() {
    let mut random = crate::random(2);
    let mut shelf = Shelf::default();
    for count in [0, 1, 5, 60] {
        tree(&mut random, count, &mut shelf);
    }
    let mut blocks: Vec<_> = shelf.0.values().cloned().collect();
    blocks.sort();
    let (mut taken, mut refused) = (0, 0);
    let mut check = |block: &[u8]| {
        let is = is_node(block);
        assert_eq!(node::read(block).is_some(), is, "{block:02x?}");
        if is { taken += 1 } else { refused += 1 }
    };
    for block in &blocks {
        for end in 0..=block.len() {
            check(&block[..end]);
        }
        for at in 0..block.len() {
            let mut other = block.clone();
            for change in [1, 2, 0x20, 0x80, random() as u8 | 1] {
                other[at] = block[at] ^ change;
                check(&other);
            }
            other[at] = 0xff;
            check(&other);
            check(&[&block[..at], &block[at + 1..]].concat());
            check(&[&block[..at], &[random() as u8], &block[at..]].concat());
        }
    }
    for length in 0..2000 {
        let bytes: Vec<u8> = (0..length % 97).map(|_| random() as u8).collect();
        check(&bytes);
        let start = [0xa2, 0x61, b'e', 0x80 + (random() % 4) as u8, 0xa4, 0x61, b'k'];
        check(&[&start[..(random() % 8) as usize], &bytes].concat());
    }
    println!("{} blocks: {taken} taken, {refused} refused", blocks.len());
    assert!(taken > 1000 && refused > 10000);
}

/// Entries that say of others what isn't so.
#[test]
fn wrong_nodes() {
    let value = Cid::of(Codec::DagCbor, b"value");
    let node = |entries: &[(&[u8], i64)], child: Option<Cid>| {
        let mut out = vec![];
        cbor::write_map(2, &mut out);
        cbor::write_text("e", &mut out);
        cbor::write_array(entries.len(), &mut out);
        for (rest, shared) in entries {
            cbor::write_map(4, &mut out);
            cbor::write_text("k", &mut out);
            cbor::write_bytes(rest, &mut out);
            cbor::write_text("p", &mut out);
            cbor::write_int(*shared, &mut out);
            cbor::write_text("t", &mut out);
            cbor::write_null(&mut out);
            cbor::write_text("v", &mut out);
            cbor::write_link(&value, &mut out);
        }
        cbor::write_text("l", &mut out);
        match child {
            Some(cid) => cbor::write_link(&cid, &mut out),
            None => cbor::write_null(&mut out),
        }
        assert_eq!(node::read(&out).is_some(), is_node(&out));
        node::read(&out)
    };
    assert!(node(&[], None).is_some());
    assert!(node(&[], Some(value)).is_some());
    assert!(node(&[], Some(Cid::of(Codec::Raw, b"value"))).is_none(), "a node is never raw");
    let good = node(&[(b"a/b", 0), (b"c", 2), (b"d", 3), (b"b", 0)], None).unwrap();
    let keys: Vec<_> = good.entries.iter().map(|entry| entry.key.as_slice()).collect();
    assert_eq!(keys, [b"a/b".as_slice(), b"a/c", b"a/cd", b"b"]);
    assert!(node(&[(b"a/b", 0), (b"a", 2)], None).is_none(), "order");
    assert!(node(&[(b"a/b", 0), (b"", 3)], None).is_none(), "the same key");
    assert!(node(&[(b"", 0)], None).is_none(), "no key");
    assert!(node(&[(b"a/b", 0), (b"/c", 1)], None).is_none(), "shares more than it says");
    assert!(node(&[(b"a/b", 0), (b"c", 4)], None).is_none(), "shares more than there is");
    assert!(node(&[(b"a/b", 0), (b"c", -1)], None).is_none());
    assert!(node(&[(b"a", 1)], None).is_none());
    assert!(node(&[(&[b'a'; 1024], 0)], None).is_some());
    assert!(node(&[(&[b'a'; 1025], 0)], None).is_none());
    assert!(node(&[(&[b'a'; 1024], 0), (b"b", 1023)], None).is_some());
    assert!(node(&[(&[b'a'; 1024], 0), (b"b", 1024)], None).is_none());
}
