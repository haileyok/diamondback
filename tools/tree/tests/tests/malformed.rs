//! Nodes that nobody should have written: mostly atmos's cases (mst/hardening_test.go and mst/validate_test.go).
use cbor::{Cid, Codec, Value, encode};
use mst::{BlockError, Blocks, MAX_NODE, MstError, Step, Tree, Walk, diff};
use std::cell::RefCell;
use tests::{Map, Memory, Set, layer, record, tree_of, walk};

fn value() -> Cid {
    Cid::of(Codec::DagCbor, &record(1))
}

type Entry = (usize, Vec<u8>, Option<Cid>);

/// A node as it is given: each entry has `p`, `k` and `t`.
fn node(left: Option<Cid>, entries: &[Entry]) -> Vec<u8> {
    let link = |cid: Option<Cid>| cid.map_or(Value::Null, Value::Link);
    let entries = entries.iter().map(|(prefix, rest, right)| {
        Value::Map(vec![
            ("k".into(), Value::Bytes(rest.clone())),
            ("p".into(), Value::Int(*prefix as i64)),
            ("t".into(), link(*right)),
            ("v".into(), Value::Link(value())),
        ])
    });
    let mut out = Vec::new();
    encode(&Value::Map(vec![("e".into(), Value::Array(entries.collect())), ("l".into(), link(left))]), &mut out);
    out
}

/// Entries for sorted keys, with the right prefixes.
fn entries(keys: &[&str]) -> Vec<Entry> {
    let mut before = "";
    let mut all = Vec::new();
    for key in keys {
        let prefix = before.bytes().zip(key.bytes()).take_while(|(one, other)| one == other).count();
        all.push((prefix, key[prefix..].into(), None));
        before = key;
    }
    all
}

/// The first `n` keys at the layer, sorted.
fn keys_at(at: usize, n: usize, start: &str) -> Vec<String> {
    let keys = (0..).map(|i| format!("com.example.record/{start}{i:05}"));
    keys.filter(|key| layer(key.as_bytes()) == at).take(n).collect()
}

/// Every operation on the tree at `root`, for its panics. Gives whether each way of reading all of it refuses it.
fn poke(store: &Memory, root: Cid, keys: &[&str]) -> (Option<MstError>, Option<MstError>) {
    let mut all = Tree::open(root);
    for key in keys {
        for edit in [true, false] {
            let mut tree = Tree::open(root);
            let _ = tree.get(store, key.as_bytes());
            for tree in [&mut tree, &mut all] {
                let _ = if edit {
                    tree.put(store, key.as_bytes(), value())
                } else {
                    tree.remove(store, key.as_bytes())
                };
                let _ = tree.covering(store, &[key.as_bytes().to_vec()], &mut Vec::new());
                let mut new = Vec::new();
                tree.finish(&mut new);
                let _ = tree.proof(store, key.as_bytes(), &mut Vec::new());
                let _ = tree.covering(store, &[key.as_bytes().to_vec()], &mut Vec::new());
            }
        }
    }
    let end = |mut walk: Walk| loop {
        match walk.next(store) {
            Ok(Some(_)) => {}
            Ok(None) => return None,
            Err(error) => return Some(error),
        }
    };
    let (empty, _) = tree_of(&Map::new());
    let _ = diff(store, root, empty);
    let _ = diff(store, empty, root);
    (end(Walk::new(root)), end(Walk::strict(root)))
}

fn store() -> Memory {
    let mut store = Memory::default();
    store.blocks.extend(tree_of(&Map::new()).1);
    store
}

#[test]
fn blocks_that_are_no_node() {
    let good = entries(&["com.example/a", "com.example/b"]);
    let head = |bytes: &[u8]| [b"\xa2\x61e", bytes].concat();
    let one = node(None, &entries(&["com.example/a"]));
    let splice = |at: &[u8], new: &[u8]| {
        let i = one.windows(at.len()).position(|part| part == at).unwrap();
        [&one[..i], new, &one[i + at.len()..]].concat()
    };
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("nothing", vec![]),
        ("the members the other way around", b"\xa2\x61l\xf6\x61e\x80".to_vec()),
        ("a member twice", b"\xa2\x61e\x80\x61e\x80".to_vec()),
        ("no l", b"\xa1\x61e\x80".to_vec()),
        ("another member", b"\xa3\x61e\x80\x61l\xf6\x61m\xf6".to_vec()),
        ("an array of no known length", b"\xa2\x61e\x9f\xff\x61l\xf6".to_vec()),
        ("a map of no known length", b"\xbf\x61e\x80\x61l\xf6\xff".to_vec()),
        ("a longer head than it needs", b"\xa2\x61e\x98\x00\x61l\xf6".to_vec()),
        ("4 billion entries", head(b"\x9a\xff\xff\xff\xff\x61l\xf6")),
        ("2^64 entries", head(b"\x9b\xff\xff\xff\xff\xff\xff\xff\xff\x61l\xf6")),
        ("an entry's members in another order", splice(b"\x61p\x00\x61t\xf6", b"\x61t\xf6\x61p\x00")),
        ("a prefix of 2^64 - 1", splice(b"\x61p\x00", b"\x61p\x1b\xff\xff\xff\xff\xff\xff\xff\xff")),
        ("a prefix below 0", splice(b"\x61p\x00", b"\x61p\x20")),
        ("a longer prefix than it needs", splice(b"\x61p\x00", b"\x61p\x18\x00")),
        ("a key that is a text", splice(b"\x61k\x4d", b"\x61k\x6d")),
        ("a key of 2^63 bytes", splice(b"\x61k\x4d", b"\x61k\x5b\x80\0\0\0\0\0\0\0")),
        ("undefined for null", splice(b"\x61t\xf6", b"\x61t\xf7")),
        ("a value that is null", [&one[..one.len() - 44], b"\xf6\x61l\xf6"].concat()),
        ("another tag", splice(b"\xd8\x2a", b"\xd8\x2b")),
        ("a link without its zero", splice(b"\x58\x25\x00", b"\x58\x25\x01")),
        ("a CID of another version", splice(b"\x58\x25\x00\x01", b"\x58\x25\x00\x02")),
        ("a CID with another hash", splice(b"\x71\x12\x20", b"\x71\x13\x20")),
        ("a first key with a prefix", node(None, &[(5, b"com.example/a".to_vec(), None)])),
        ("a prefix longer than the key before", node(None, &[good[0].clone(), (99, b"x".to_vec(), None)])),
        ("a prefix that could be longer", node(None, &[good[0].clone(), (2, b"m.example/b".to_vec(), None)])),
        ("keys out of order", node(None, &[(0, b"zzz/aaa".to_vec(), None), (0, b"aaa/bbb".to_vec(), None)])),
        ("a key twice", node(None, &[good[0].clone(), (13, vec![], None)])),
        ("an empty key", node(None, &[(0, vec![], None)])),
        ("a key that begins the one before", node(None, &[good[0].clone(), (11, vec![], None)])),
        ("a key of 1025 bytes", node(None, &[(0, [b"a/".as_slice(), &[b'a'; 1023]].concat(), None)])),
        ("one of 1025 with its prefix", {
            node(None, &[(0, [b"a/".as_slice(), &[b'a'; 1000]].concat(), None), (1002, vec![b'a'; 23], None)])
        }),
        ("a child that is raw", node(Some(Cid { codec: Codec::Raw, ..value() }), &good)),
    ];
    let mut store = store();
    for (name, block) in cases {
        let root = store.add(block);
        let (loose, strict) = poke(&store, root, &["com.example/a", "com.example/b"]);
        assert!(loose == Some(MstError::Malformed(root)) && strict == loose, "{name}");
        let above = store.add(node(Some(root), &entries(&[&keys_at(1, 1, "")[0]])));
        let (loose, strict) = poke(&store, above, &["aaa.example/a", "zzz.example/a"]);
        assert!(loose == Some(MstError::Malformed(root)) && strict == loose, "{name}");
        assert!(Tree::open(above).get(&store, b"aaa.example/a") == Err(MstError::Malformed(root)), "{name}");
    }
}

/// Changed and shortened blocks are refused, or they are the blocks of other trees: writing the node again gives the block.
#[test]
fn a_node_has_one_block() {
    let link = Some(value());
    let long: Vec<String> = (0..30).map(|i| format!("com.example.record/{i:0300}")).collect();
    let long: Vec<&str> = long.iter().map(|key| key.as_str()).collect();
    let mut linked = entries(&["com.example.a/aaaa", "com.example.a/aaab", "com.example.b/a"]);
    linked[0].2 = link;
    linked[2].2 = link;
    let (mut refused, mut other) = (0, 0);
    for block in [node(None, &entries(&["com.example/a"])), node(link, &linked), node(None, &entries(&long))] {
        let mut tried = Vec::new();
        for i in 0..block.len() {
            tried.push(block[..i].to_vec());
            tried.push([&block[..i], &block[i + 1..]].concat());
            for bit in 0..8 {
                let mut changed = block.clone();
                changed[i] ^= 1 << bit;
                tried.push(changed);
            }
        }
        for tail in [&[0][..], &[0xf6], &[0xa0], &block] {
            tried.push([&block, tail].concat());
        }
        for changed in tried {
            let mut store = store();
            let root = store.add(changed);
            // A key that comes before all others and lies in the root's layer makes the node change and be written again.
            let first = Walk::new(root).next(&store).and_then(|_| {
                let mut walk = Walk::new(root);
                loop {
                    match walk.next(&store)? {
                        Some(mst::Step::Record { key, value }) => return Ok(Some((key, value))),
                        Some(mst::Step::Node { .. }) => {}
                        None => return Ok(None),
                    }
                }
            });
            match first {
                Err(MstError::Malformed(cid)) if cid == root => refused += 1,
                // A child, which the store doesn't have.
                Err(MstError::Block(BlockError::Missing, _)) => other += rewrite(&store, root),
                Ok(Some(_)) => other += rewrite(&store, root),
                _ => panic!("{:?}", store.blocks[&root]),
            }
        }
    }
    println!("{refused} blocks refused, {other} written again as they were");
    assert!(refused > 10_000 && other > 10_000);

    fn rewrite(store: &Memory, root: Cid) -> usize {
        let text = &store.blocks[&root];
        // Entry by entry, from the keys that the block itself names.
        let mut tree = Tree::open(root);
        let key = first_key(text);
        let old = match tree.get(store, &key) {
            Ok(Some(old)) => old,
            // The root of such a tree isn't at the layer of a leaf, or the like.
            Err(MstError::Misplaced(_)) => return 0,
            _ => panic!(),
        };
        // The key may not be allowed now, and then the tree refuses to put it.
        if tree.put(store, &key, Cid { codec: Codec::Raw, ..old }) == Err(MstError::Key) {
            return 0;
        }
        assert!(tree.put(store, &key, old).ok().unwrap().is_some());
        let mut new = Vec::new();
        assert!(tree.finish(&mut new) == root && new.len() == 1);
        1
    }

    fn first_key(block: &[u8]) -> Vec<u8> {
        let at = block.iter().position(|byte| *byte == b'k').unwrap() + 1;
        let (len, at) = match block[at] {
            0x58 => (block[at + 1] as usize, at + 2),
            0x59 => ((block[at + 1] as usize) << 8 | block[at + 2] as usize, at + 3),
            head => ((head & 31) as usize, at + 1),
        };
        block[at..at + len].to_vec()
    }
}

/// Reading asks no more of keys than that they aren't empty, so a root's first key may start with any byte. It says how high the root lies, and a root that
/// has children is refused if that comes out as 0.
#[test]
fn a_first_key_with_each_byte() {
    for byte in 0..=255u8 {
        let of_layer = |at, from: u8| (from..=255).map(|next| vec![byte, next]).find(|key| layer(key) == at).unwrap();
        let root_key = of_layer(1, 0);
        let below = of_layer(0, root_key[1]);
        for keys in [vec![vec![byte]], vec![root_key.clone()], vec![root_key, below]] {
            let map: Map = keys.iter().map(|key| (key.clone(), value())).collect();
            let (root, blocks) = tree_of(&map);
            let mut store = store();
            store.blocks.extend(blocks);
            let mut tree = Tree::open(root);
            for key in &keys {
                assert!(tree.get(&store, key) == Ok(Some(value())), "{key:?} in {keys:?}");
            }
            assert!(Tree::open(root).get(&store, &[byte, 0, 0]) == Ok(None), "{keys:?}");
        }
    }
}

/// Trees whose nodes are fine but that no map has.
#[test]
fn nodes_in_the_wrong_place() {
    let (h0, h1, h2) = (keys_at(0, 4, "a"), keys_at(1, 3, "b"), keys_at(2, 1, "c"));
    let mut store = store();
    let mut cases: Vec<(&str, Cid, bool)> = Vec::new();
    let mut case = |name, left, entries: &[Entry], store: &mut Memory, loose| {
        cases.push((name, store.add(node(left, entries)), loose));
    };
    let with = |keys: &[&str], i: usize, child: Cid| {
        let mut all = entries(keys);
        all[i].2 = Some(child);
        all
    };
    // The last member says whether a loose walk accepts it, which only asks for the order, and for a key in or below each node.
    case("a key without a collection", None, &entries(&["asdf"]), &mut store, true);
    case("a nested collection", None, &entries(&["nested/collection/asdf"]), &mut store, true);
    case("a key that isn't ASCII", None, &entries(&["coll/jalape\u{f1}o"]), &mut store, true);
    case("two layers in a node", None, &entries(&[&h0[0], &h1[0]]), &mut store, true);
    let after = &keys_at(0, 1, "bz")[0];
    case("two layers in a node, and the higher first", None, &entries(&[&h1[0], after]), &mut store, true);
    let mixed = store.add(node(None, &entries(&[&h1[0], after])));
    case("two layers in a node below the root", Some(mixed), &entries(&[&h2[0]]), &mut store, true);
    let low = store.add(node(None, &entries(&[&h0[0]])));
    let same = store.add(node(None, &entries(&[&h1[0]])));
    let bare = store.add(node(None, &[]));
    let over_bare = store.add(node(Some(bare), &[]));
    case("a child at its parent's layer", None, &with(&[&h1[0]], 0, store_after(&mut store, &h1[1])), &mut store, true);
    case("a child at its parent's layer, on the left", Some(same), &entries(&[&h1[1]]), &mut store, true);
    case("a child two layers down", Some(low), &entries(&[&h2[0]]), &mut store, true);
    case("a child below layer 0", None, &with(&[&h0[0]], 0, store_after(&mut store, &h0[1])), &mut store, true);
    case("a bare node below the root", Some(bare), &entries(&[&h1[0]]), &mut store, false);
    case("a bare node two layers below the root's", Some(bare), &entries(&[&h2[0]]), &mut store, false);
    case("two of them", Some(over_bare), &entries(&[&h2[0]]), &mut store, false);
    case("a root without keys, over a node", Some(low), &[], &mut store, true);
    let high = store.add(node(None, &entries(&["zzz.example.record/0"])));
    let first = store.add(node(None, &entries(&["aaa.example.record/1"])));
    assert!(layer(b"zzz.example.record/0") == 0 && layer(b"aaa.example.record/1") == 0);
    case("a key on the left that comes after", Some(high), &entries(&[&h1[0]]), &mut store, false);
    case("a key on the right that comes before", None, &with(&[&h1[0]], 0, first), &mut store, false);
    case("a key again on the left", Some(same), &entries(&[&h1[0]]), &mut store, false);
    case("a key again on the right", None, &with(&[&h1[0]], 0, same), &mut store, false);
    case("a key on the right that comes after the next", None, &with(&[&h1[0], &h1[1]], 0, high), &mut store, false);

    let keys = [&h0[0], &h0[3], &h1[0], &h1[2], &h2[0], "zzz.example.record/0", "aaa.example.record/1", "asdf"];
    for (name, root, is_loose) in cases {
        let (loose, strict) = poke(&store, root, &keys);
        assert!(loose.is_none() == is_loose, "{name}");
        assert!(matches!(strict, Some(MstError::Misplaced(_) | MstError::Unordered)), "{name}");
        // A tree doesn't go through a bare node either, for a key at layer 0.
        let mut low = keys.iter().filter(|key| layer(key.as_bytes()) == 0);
        let is_refused = low.any(|key| matches!(Tree::open(root).get(&store, key.as_bytes()), Err(MstError::Misplaced(_))));
        assert!(is_refused || !name.contains("bare"), "{name}");
    }

    fn store_after(store: &mut Memory, key: &str) -> Cid {
        store.add(node(None, &entries(&[key])))
    }
}

/// Neither a long chain nor nodes that are shared make a walk long or deep.
#[test]
fn graphs() {
    let mut store = store();
    let mut child = store.add(node(None, &entries(&["com.example/a"])));
    for _ in 0..100_000 {
        child = store.add(node(Some(child), &[]));
    }
    let root = store.add(node(Some(child), &entries(&["com.example/z"])));
    let (loose, strict) = poke(&store, root, &["com.example/a", "com.example/b", "com.example/z"]);
    assert!(matches!(loose, Some(MstError::Misplaced(_))) && matches!(strict, Some(MstError::Misplaced(_))));
    store.reset();
    let _ = Walk::new(root).next(&store);
    let mut walk = Walk::new(root);
    while let Ok(Some(_)) = walk.next(&store) {}
    assert!(store.gets.get() <= 132, "{}", store.gets.get());

    // Two nodes at each layer, and each has both of the layer below: 2^9 paths.
    let mut level: [Option<Cid>; 2] = [None; 2];
    for at in 0..9 {
        let keys = keys_at(at, 2, &format!("lvl{at}/").replace('/', "-"));
        level = [0, 1].map(|j| {
            let mut one = entries(&[&keys[j]]);
            one[0].2 = level[1 - j];
            Some(store.add(node(level[j], &one)))
        });
    }
    store.reset();
    let (loose, strict) = poke(&store, level[0].unwrap(), &["com.example.record/lvl3-5"]);
    assert!(loose == Some(MstError::Unordered) && strict == loose);
    store.reset();
    let mut walk = Walk::new(level[0].unwrap());
    while let Ok(Some(_)) = walk.next(&store) {}
    assert!(store.gets.get() < 20, "{}", store.gets.get());

    // A chain without keys below each of 10,000, all the same one. And the same with a key at its end, or in its middle.
    for key_at in [None, Some(0), Some(60)] {
        let mut chain = None;
        for at in 0..127 {
            let mut one = Vec::new();
            if key_at == Some(at) {
                one = entries(&["com.example/a"]);
            }
            chain = Some(store.add(node(chain, &one)));
        }
        let keys: Vec<String> = (0..10_000).map(|i| format!("com.example/b{i:05}")).collect();
        let mut wide = entries(&keys.iter().map(|key| key.as_str()).collect::<Vec<_>>());
        for entry in &mut wide {
            entry.2 = chain;
        }
        let root = store.add(node(chain, &wide));
        for mut walk in [Walk::new(root), Walk::strict(root)] {
            store.reset();
            while let Ok(Some(_)) = walk.next(&store) {}
            assert!(walk.next(&store).is_err() || store.gets.get() <= 1 + 2 * 127, "{}", store.gets.get());
            assert!(store.gets.get() <= 1 + 2 * 127, "{}", store.gets.get());
        }
        store.reset();
        assert!(diff(&store, tree_of(&Map::new()).0, root).is_err() && store.gets.get() <= 2 + 2 * 127);
    }
}

/// A walk reads a node of as many bytes as a commit's event may have, and no larger one.
#[test]
fn large_nodes() {
    let mut store = store();
    let keys: Vec<String> = (0..35_615).map(|i| format!("com.example/{}{i:05}", "x".repeat(1000))).collect();
    let mut all = entries(&keys.iter().map(|key| key.as_str()).collect::<Vec<_>>());
    // The last key, which shares nothing with the one before, fills it up to the byte.
    let last = |len| (0, [b"d/", vec![b'x'; len].as_slice()].concat(), None);
    all.push(last(500));
    let left = MAX_NODE - node(None, &all).len();
    assert!(left < 500, "{left}");
    for (more, is_read) in [(0, true), (1, false)] {
        all.pop();
        all.push(last(500 + left + more));
        let block = node(None, &all);
        assert_eq!(block.len(), MAX_NODE + more);
        let root = store.add(block);
        let step = Walk::new(root).next(&store);
        assert!(step.is_ok() == is_read && (is_read || step.err() == Some(MstError::Malformed(root))));
    }
}

/// A get that fails passes its error on, and the same call works once the store does.
#[test]
fn failing_stores() {
    let mut map = Map::new();
    for i in 0..400 {
        map.insert(format!("com.example.record/{i:04}").into_bytes(), value());
    }
    let (root, blocks) = tree_of(&map);
    let mut store = Memory { blocks: blocks.into_iter().collect(), ..Memory::default() };
    // The highest key of all, a low one, and ones that aren't there.
    let top = map.keys().max_by_key(|key| layer(key)).unwrap().clone();
    let keys = [top, b"com.example.record/0123".to_vec(), b"com.example.record/0123a".to_vec(), b"zz/z".to_vec(), b"a/a".to_vec()];
    let mut failures = 0;
    for key in &keys {
        for is_put in [true, false] {
            let run = |tree: &mut Tree, store: &Memory, new: &mut Vec<_>| {
                if is_put { tree.put(store, key, root)? } else { tree.remove(store, key)? };
                Ok::<Cid, MstError>(tree.finish(new))
            };
            let mut new = Vec::new();
            store.reset();
            let expected = run(&mut Tree::open(root), &store, &mut new).ok().unwrap();
            store.blocks.extend(new);
            let gets = store.gets.get();
            for n in 0..gets {
                for error in [BlockError::Missing, BlockError::Cold, BlockError::Failed] {
                    let mut tree = Tree::open(root);
                    store.reset();
                    store.fail.set(Some((n, error)));
                    let failed = run(&mut tree, &store, &mut Vec::new());
                    assert!(failed == Err(MstError::Block(error, store.asked.borrow()[n])) && store.gets.get() == n + 1);
                    assert!(run(&mut tree, &store, &mut Vec::new()) == Ok(expected) && store.gets.get() == gets + 1);
                    failures += 1;
                }
            }

            // The proofs, of the tree after the edit.
            store.reset();
            let mut proof = Vec::new();
            assert!(Tree::open(expected).covering(&store, std::slice::from_ref(key), &mut proof).is_ok());
            for n in 0..store.gets.get() {
                let mut tree = Tree::open(expected);
                store.reset();
                store.fail.set(Some((n, BlockError::Cold)));
                let failed = tree.covering(&store, std::slice::from_ref(key), &mut Vec::new());
                assert!(failed == Err(MstError::Block(BlockError::Cold, store.asked.borrow()[n])));
                let mut again = Vec::new();
                assert!(tree.covering(&store, std::slice::from_ref(key), &mut again).is_ok() && again == proof);
                failures += 1;
            }
        }
    }
    println!("{failures} failures");

    // A walk that goes on after an error gives the same as one that never had any.
    let whole = walk(&store, root);
    assert!(whole.1 == map);
    for start in [Walk::strict, Walk::new] {
        let shy = Shy { store: &store, asked: RefCell::default() };
        let (mut walk, mut nodes, mut found, mut stops) = (start(root), vec![], Map::new(), vec![]);
        loop {
            match walk.next(&shy) {
                Ok(Some(Step::Node { cid, .. })) => nodes.push(cid),
                Ok(Some(Step::Record { key, value })) => assert!(found.insert(key, value).is_none()),
                Ok(None) => break,
                Err(error) => match error {
                    MstError::Block(BlockError::Cold, cid) => stops.push(cid),
                    _ => panic!(),
                },
            }
        }
        assert!(stops == nodes && (nodes, found) == whole);
    }
}

/// Each block is cold the first time.
struct Shy<'a> {
    store: &'a Memory,
    asked: RefCell<Set>,
}

impl Blocks for Shy<'_> {
    fn get(&self, cid: &Cid) -> Result<Vec<u8>, BlockError> {
        if self.asked.borrow_mut().insert(*cid) { Err(BlockError::Cold) } else { self.store.get(cid) }
    }
}

/// A proof is the way to a key, and it alone shows what the tree has there.
#[test]
fn proofs() {
    let mut map = Map::new();
    for i in (0..2000).step_by(2) {
        map.insert(format!("com.example.record/{i:04}").into_bytes(), Cid::of(Codec::DagCbor, &record(i)));
    }
    let (root, blocks) = tree_of(&map);
    let store = Memory { blocks: blocks.into_iter().collect(), ..Memory::default() };
    for i in 0..2000 {
        let key = format!("com.example.record/{i:04}").into_bytes();
        let mut tree = Tree::open(root);
        let mut proof = Vec::new();
        store.reset();
        assert!(tree.proof(&store, &key, &mut proof).is_ok());
        assert!(store.asked.borrow().iter().eq(proof.iter().map(|(cid, _)| cid)));
        let sent = Memory { blocks: proof.into_iter().collect(), ..Memory::default() };
        assert!(Tree::open(root).get(&sent, &key) == Ok(map.get(&key).copied()));
        assert_eq!(sent.gets.get(), sent.blocks.len());
    }
    // The nodes that changed are finish's to give, and the others the proof's.
    let mut tree = Tree::open(root);
    let (key, mut old, mut new) = (b"com.example.record/0123".to_vec(), Vec::new(), Vec::new());
    assert!(tree.put(&store, &key, value()).is_ok() && tree.covering(&store, &[key.clone()], &mut old).is_ok());
    assert!(tree.proof(&store, b"com.example.record/0124", &mut old).is_ok());
    let edited = tree.finish(&mut new);
    assert!(old.iter().all(|(cid, _)| store.blocks.contains_key(cid)) && new.iter().all(|(cid, _)| !store.blocks.contains_key(cid)));
    let sent = Memory { blocks: old.into_iter().chain(new).collect(), ..Memory::default() };
    let mut tree = Tree::open(edited);
    assert!(tree.remove(&sent, &key) == Ok(Some(value())) && tree.finish(&mut Vec::new()) == root);
}
