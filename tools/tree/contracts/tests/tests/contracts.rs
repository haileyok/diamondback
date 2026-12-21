//! Calls what `mst` and `repo` offer, on maps, on damaged trees and with stores that fail. It compares nothing itself: what may
//! fail are the contracts, which the functions in ../mst and ../repo check at each call, down to the private ones.
//!
//! It prints for each clause how often it held, was broken, and had hypotheses that didn't hold. CONTRACT_ROUNDS is how many
//! rounds of each kind there are.
use cbor::Cid;
use curve::{Curve, SecretKey};
use mst::{BlockError, Blocks, MAX_NODE, MstError, Tree, Walk, call_all, check_keys, diff, read_all};
use repo::{MAX_SLICE, Write, apply, check_blocks, commit_event, sync_event};
use spec::{Block, Child, Key, Records, Tree as AnyTree};
use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use store::Head;
use syntax::{Datetime, Did, Tid};

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    fn pick<'a, T>(&mut self, all: &'a [T]) -> &'a T {
        &all[self.below(all.len())]
    }
}

/// The store of `spec`'s world. One of its gets in so many fails, or none if that is 0.
struct Shop {
    random: RefCell<Random>,
    fails: usize,
}

impl Blocks for Shop {
    fn get(&self, cid: &Cid) -> Result<Vec<u8>, BlockError> {
        let mut random = self.random.borrow_mut();
        let error = (self.fails > 0 && random.one_in(self.fails)).then(|| *random.pick(&[(BlockError::Cold, 1), (BlockError::Failed, 2)]));
        let bytes = spec::with(|world| world.store.get(cid).cloned());
        match (error, bytes) {
            (None, Some(bytes)) => Ok(bytes),
            (error, _) => {
                let (error, number) = error.unwrap_or((BlockError::Missing, 0));
                spec::failed(*cid, number);
                Err(error)
            }
        }
    }
}

/// Keys of each layer, with every kind of character that a key may have.
fn keys() -> &'static [Vec<Key>] {
    static KEYS: OnceLock<Vec<Vec<Key>>> = OnceLock::new();
    KEYS.get_or_init(|| {
        let mut layers = vec![vec![]; 6];
        for i in 0..60_000 {
            let key = format!("com.example.{}{i}", ["a/", "note/~", "note.x/A_z:", "feed.threadgate/-"][i % 4]).into_bytes();
            let at = spec::layer(&key);
            if at < 6 && layers[at].len() < 40 {
                layers[at].push(key);
            }
        }
        layers
    })
}

fn record(n: usize) -> Vec<u8> {
    spec::encoded(&cbor::Value::Map(vec![("n".into(), cbor::Value::Int(n as i64))]))
}

fn value(n: usize) -> Cid {
    spec::cid_of(&record(n))
}

/// A few keys, more of them in the lower layers, but not always any in the lowest.
fn pool(random: &mut Random) -> Vec<Key> {
    let (low, high) = (random.below(3), 1 + random.below(5));
    let count = 2 + random.below(16);
    let mut pool: Vec<Key> = (0..count)
        .map(|_| {
            let mut at = low;
            while at < high && random.one_in(2) {
                at += 1;
            }
            random.pick(&keys()[at]).clone()
        })
        .collect();
    pool.sort();
    pool.dedup();
    pool
}

fn some_keys(random: &mut Random, pool: &[Key]) -> Vec<Key> {
    let few = 1 + random.below(4);
    pool.iter().filter(|_| random.one_in(few)).cloned().collect()
}

fn some_records(random: &mut Random, pool: &[Key]) -> Records {
    some_keys(random, pool).into_iter().map(|key| (key, value(random.below(4)))).collect()
}

fn is_fine() -> bool {
    spec::broken() == 0
}

/// Edits and reads of the tree at `root`, or of an empty one.
fn edit(random: &mut Random, shop: &Shop, root: Option<Cid>, pool: &[Key]) {
    let mut tree = root.map_or_else(Tree::empty, Tree::open);
    for _ in 0..12 + random.below(20) {
        if !is_fine() {
            return;
        }
        let key = random.pick(pool).clone();
        match random.below(12) {
            0..4 => { let _ = tree.put(shop, &key, value(random.below(4))); }
            4..8 => { let _ = tree.remove(shop, &key); }
            8 => { let _ = tree.get(shop, &key); }
            9 => { let _ = tree.proof(shop, &key, &mut vec![(value(9), vec![])]); }
            10 => { let _ = tree.covering(shop, &some_keys(random, pool), &mut vec![(value(9), vec![])]); }
            _ if random.one_in(4) => {
                let key = random.pick(&[b"".as_slice(), b"a", b"/a", b"a/", b"a/b/c", b"a/%", b"zz/zz", &[b'a'; 1025]]).to_vec();
                let _ = (tree.get(shop, &key), tree.remove(shop, &key), tree.put(shop, &key, value(1)));
            }
            _ => {
                let mut new = vec![];
                let root = tree.finish(&mut new);
                spec::keep(new);
                if random.one_in(2) {
                    tree = Tree::open(root);
                }
            }
        }
    }
}

/// Whether the walk goes on: after an error of the store it is still where it was.
fn goes_on(step: Result<Option<mst::Step>, MstError>) -> bool {
    is_fine() && matches!(step, Ok(Some(_)) | Err(MstError::Block(BlockError::Cold | BlockError::Failed, _)))
}

/// All that is there, or some steps of it.
fn walk(random: &mut Random, shop: &Shop, root: Cid) {
    let most = if random.one_in(4) { random.below(40) } else { 2000 };
    let (mut strict, mut loose) = (Walk::strict(root), Walk::new(root));
    let mut given = vec![];
    for _ in 0..most {
        if !goes_on(strict.next_after(shop, root, &mut given)) {
            break;
        }
    }
    for _ in 0..most {
        if !goes_on(loose.next(shop)) {
            break;
        }
    }
}

fn maps(random: &mut Random, shop: &Shop) {
    let pool = pool(random);
    let (one, other) = (some_records(random, &pool), some_records(random, &pool));
    for records in [&one, &other] {
        spec::keep(spec::blocks(&spec::tree(records)));
    }
    let root = spec::root(&one);
    let start = (!one.is_empty() || random.one_in(2)).then_some(root);
    edit(random, shop, start, &pool);
    walk(random, shop, root);
    let _ = diff(shop, root, spec::root(&other));
    if random.one_in(8) {
        // The CID of a root that says that it is a record's.
        let raw = Cid { codec: cbor::Codec::Raw, ..root };
        spec::keep([(raw, spec::blocks(&spec::tree(&one))[0].1.clone())]);
        walk(random, shop, raw);
    }
}

/// A node of a tree, or what stands where there is none.
fn any_node(random: &mut Random, it: &AnyTree) -> AnyTree {
    match it {
        AnyTree::Node(row) if random.one_in(2) => {
            let i = random.below(row.kids.len());
            any_node(random, &row.kids[i])
        }
        it => it.clone(),
    }
}

/// The node's block, but for one thing that `encode` wouldn't write so.
fn odd_block(random: &mut Random, items: &Records, kids: &[AnyTree]) -> Vec<u8> {
    use cbor::Value;
    let raw = |cid: Cid| Value::Link(Cid { codec: cbor::Codec::Raw, ..cid });
    let mut before: &[u8] = b"";
    let mut entries = vec![];
    let odd = random.below(items.len() + 1);
    for (i, (key, value)) in items.iter().enumerate() {
        let mut entry = spec::entry(before, key, *value, &kids[i + 1]);
        let shared = spec::shared(before, key);
        if let (true, Value::Map(members)) = (i == odd, &mut entry) {
            let prefix = match random.below(4) {
                0 => {
                    members[2].1 = raw(*value);
                    shared
                }
                1 => shared.saturating_sub(1),
                2 => before.len() + 1,
                _ => (shared + 1).min(key.len()),
            };
            members[0].1 = Value::Bytes(key.get(prefix..).unwrap_or(b"~").to_vec());
            members[1].1 = Value::Int(prefix as i64);
        }
        entries.push(entry);
        before = key;
    }
    let left = if odd == items.len() { raw(value(1)) } else { spec::link(&kids[0]) };
    spec::encoded(&Value::Map(vec![("e".into(), Value::Array(entries)), ("l".into(), left)]))
}

/// The block with one of its numbers in more bytes than it needs.
fn with_long_head(random: &mut Random, bytes: &[u8]) -> Vec<u8> {
    let sizes = [0, 1, 2, 4, 8];
    let size_at = |at: usize| sizes[((bytes[at] & 31) as usize).saturating_sub(23).min(4)];
    let heads: Vec<usize> = (2..bytes.len())
        .filter(|&i| bytes[i - 2] == 0x61 && b"ekp".contains(&bytes[i - 1]) && i + size_at(i) < bytes.len())
        .collect();
    let longest = *heads.iter().max_by_key(|&&at| size_at(at)).unwrap();
    let at = if random.one_in(2) { longest } else { *random.pick(&heads) };
    let (major, size) = (bytes[at] & 0xe0, size_at(at));
    let mut n = [0; 8];
    if size == 0 {
        n[7] = bytes[at] & 31;
    } else {
        n[8 - size..].copy_from_slice(&bytes[at + 1..at + 1 + size]);
    }
    let longer: Vec<usize> = (1..5).filter(|&form| sizes[form] > size).collect();
    let Some(&form) = longer.get(random.below(longer.len().max(1))) else { return bytes.to_vec() };
    [&bytes[..at], &[major | (23 + form) as u8], &n[8 - sizes[form]..], &bytes[at + 1 + size..]].concat()
}

/// Not quite the node's block.
fn odd_bytes(random: &mut Random, items: &Records, kids: &[AnyTree]) -> Vec<u8> {
    let mut bytes = spec::blocks(&spec::node(items.clone(), kids.to_vec()))[0].1.clone();
    let at = random.below(bytes.len());
    match random.below(6) {
        0 => bytes[at] ^= 1 << random.below(8),
        1 => bytes.truncate(at),
        2 => bytes.insert(at, random.next() as u8),
        3 => return with_long_head(random, &bytes),
        _ => return odd_block(random, items, kids),
    }
    bytes
}

/// A key that no tree has, or that only one with a wrong shape has.
fn odd_key(random: &mut Random) -> Key {
    let long = |len: usize| [b"com.examplf/".as_slice(), &vec![b'z'; len - 12]].concat();
    match random.below(6) {
        0 => long(1024),
        1 => long(1025),
        2 => long(1400),
        3 => b"zzz".to_vec(),
        4 => vec![],
        _ => vec![b'z', b'/', 0xff],
    }
}

/// A tree with something changed in one of its nodes. `other` lends nodes, and `blocks` gets those that no tree has.
fn damaged(random: &mut Random, it: &AnyTree, other: &AnyTree, pool: &[Key], blocks: &mut Vec<Block>) -> AnyTree {
    let AnyTree::Node(row) = it else {
        return if random.one_in(2) { any_node(random, other) } else { spec::lift(random.below(3), &spec::bare()) };
    };
    let (mut items, mut kids) = (row.items.clone(), row.kids.clone());
    let i = random.below(kids.len());
    if random.one_in(2) {
        kids[i] = damaged(random, &kids[i], other, pool, blocks);
        return spec::node(items, kids);
    }
    match random.below(8) {
        0 => kids[i] = any_node(random, other),
        1 => kids[i] = AnyTree::Empty,
        2 => kids[i] = spec::node(vec![], vec![kids[i].clone()]),
        3 => {
            items.insert(i, (random.pick(pool).clone(), value(random.below(4))));
            kids.insert(i + 1, any_node(random, other));
        }
        4 if i < items.len() => {
            items.remove(i);
            kids.remove(i);
        }
        5 if i < items.len() => items[i].0 = if random.one_in(3) { odd_key(random) } else { random.pick(pool).clone() },
        6 if i > 0 => kids.swap(i - 1, i),
        _ => {
            // Other bytes, whose CID is right.
            let bytes = odd_bytes(random, &items, &kids);
            let cid = spec::cid_of(&bytes);
            blocks.push((cid, bytes));
            return AnyTree::Stored(cid);
        }
    }
    spec::node(items, kids)
}

fn damages(random: &mut Random, shop: &Shop) {
    let pool = pool(random);
    let (one, other) = (spec::tree(&some_records(random, &pool)), spec::tree(&some_records(random, &pool)));
    let mut blocks = [spec::blocks(&one), spec::blocks(&other)].concat();
    let mut it = one.clone();
    for _ in 0..1 + random.below(2) {
        it = damaged(random, &it, &other, &pool, &mut blocks);
    }
    blocks.extend(spec::blocks(&it));
    if random.one_in(6) {
        let at = random.below(blocks.len());
        blocks.remove(at);
    }
    spec::keep(blocks);
    let root = spec::root_of(&it);
    walk(random, shop, root);
    let _ = diff(shop, spec::root_of(&one), root);
    edit(random, shop, Some(root), &pool);
    for _ in 0..20 {
        if let AnyTree::Node(row) = any_node(random, &one) {
            read_all(&odd_bytes(random, &row.items, &row.kids), random.pick(&pool));
            let mut items = row.items.clone();
            let i = random.below(items.len().max(1));
            let layer = items.first().map_or(0, |(key, _)| spec::layer(key));
            if let Some(item) = items.get_mut(i) {
                item.0 = if random.one_in(2) { odd_key(random) } else { random.pick(&pool).clone() };
            }
            check_keys(&items, layer as u8, random.one_in(2));
        }
    }
}

/// The tree as some of it may be in memory, and whether any of that changed. It shows this tree, or one with another part in it.
/// Rarely a node says that it is still its block although one below it says that it changed, which no caller ever makes.
fn in_memory(random: &mut Random, it: &AnyTree, other: &AnyTree) -> (Child, bool) {
    let (child, is_new) = loaded(random, it, other);
    (child, is_new && !random.one_in(30))
}

fn loaded(random: &mut Random, it: &AnyTree, other: &AnyTree) -> (Child, bool) {
    let AnyTree::Node(row) = it else {
        return (if let AnyTree::Stored(cid) = it { Child::Stored(*cid) } else { Child::Empty }, false);
    };
    if random.one_in(12) {
        let part = any_node(random, other);
        return (in_memory(random, &part, other).0, true);
    }
    let (mut name, bytes) = spec::blocks(it)[0].clone();
    if random.one_in(60) {
        // What it says of the block that it was read from isn't so.
        name = value(9);
    }
    if random.one_in(5) {
        return (Child::Stored(name), false);
    }
    if !row.items.is_empty() && random.one_in(3) {
        let index = random.below(row.kids.len());
        let (child, is_new) = in_memory(random, &row.kids[index], other);
        let is_new = is_new || random.one_in(4);
        let at = spec::link_place(&row.items, &row.kids, index);
        return (Child::Passed { bytes, cid: (!is_new).then_some(name), index, at, child: Box::new(child) }, is_new);
    }
    let kids: Vec<(Child, bool)> = row.kids.iter().map(|kid| in_memory(random, kid, other)).collect();
    let is_new = random.one_in(4) || kids.iter().any(|(_, is_new)| *is_new);
    let children = kids.into_iter().map(|(child, _)| child).collect();
    (Child::Open { items: row.items.clone(), children, read: (!is_new).then_some((name, bytes)) }, is_new)
}

/// What is in memory, whether or not a caller ever makes it so.
fn states(random: &mut Random, shop: &Shop) {
    let pool = pool(random);
    let (mut one, mut other) = (spec::tree(&some_records(random, &pool)), spec::tree(&some_records(random, &pool)));
    let mut blocks = vec![];
    for tree in [&mut one, &mut other] {
        blocks.extend(spec::blocks(tree));
        if random.one_in(2) {
            let whole = tree.clone();
            *tree = damaged(random, &whole, &whole, &pool, &mut blocks);
            blocks.extend(spec::blocks(tree));
        }
    }
    let (cid, bytes) = random.pick(&[(value(1), record(1)), (value(1), record(2)), (value(2), record(1))]).clone();
    check_blocks(&[blocks.as_slice(), &[(value(1), record(1))]].concat(), &cid, &bytes);
    spec::keep(blocks);
    for _ in 0..10 {
        let (child, _) = in_memory(random, &one, &other);
        let part = any_node(random, &other);
        let (beside, _) = in_memory(random, &part, &one);
        let layer = (spec::depth(&child) + random.below(2)).min(120) as u8;
        let keys = some_keys(random, &pool);
        call_all(shop, &child, &beside, layer, random.pick(&pool), value(random.below(4)), &keys);
        if !is_fine() {
            return;
        }
    }
}

fn who() -> (Did, SecretKey) {
    (Did::parse("did:plc:ewvi7nxzyoun6zhxrhs64oiz").unwrap(), SecretKey::from_bytes(Curve::K256, &[0x11; 32]).unwrap())
}

fn rev(n: usize) -> Tid {
    Tid::from_parts(1_700_000_000_000_000 + n as u64, 0).unwrap()
}

fn batches(random: &mut Random, shop: &Shop) {
    let pool = pool(random);
    let (did, key) = who();
    let time = Datetime::parse("2026-12-18T12:00:00.000Z").unwrap();
    let (mut head, mut node): (Option<Head>, Option<Vec<u8>>) = (None, None);
    for step in 0..3 + random.below(6) {
        let old = spec::before_batch(head.map(|head| head.data)).unwrap();
        let mut writes = vec![];
        for _ in 0..random.below(7) {
            let mut key = random.pick(&pool).clone();
            if random.one_in(60) {
                key.push(b'%');
            }
            // Mostly what can be done. A record may be the same as a node's block, or as another record.
            let is_there = spec::find(&key, &old).is_some() != random.one_in(20);
            let record = node.clone().filter(|_| random.one_in(4)).unwrap_or_else(|| record(random.below(5)));
            writes.push(match random.below(3) {
                0 => Write::Delete { key },
                _ if is_there => Write::Update { key, record },
                _ => Write::Create { key, record },
            });
        }
        let Ok(applied) = apply(7, &did, head.as_ref(), shop, writes, &key, rev(step)) else { continue };
        commit_event(&did, &applied, &time, 1);
        sync_event(&did, &applied.commit, &time, 2);
        if !is_fine() {
            return;
        }
        let commit = applied.commit;
        head = Some(Head { commit: commit.cid, rev: commit.rev, data: commit.data });
        node = commit.new_nodes.get(random.below(3)).map(|(_, bytes)| bytes.clone());
        spec::keep(commit.new_nodes);
    }
}

/// A key with each byte there is, in each part, and nodes whose keys are such a byte. What is said of a node's block doesn't ask for more than keys in
/// their order.
fn each_byte(shop: &Shop) {
    for byte in 0..=255 {
        for keys in [vec![vec![byte]], vec![vec![byte], vec![byte, 0]]] {
            let items: Records = keys.into_iter().map(|key| (key, value(1))).collect();
            let kids = vec![AnyTree::Empty; items.len() + 1];
            read_all(&spec::write_row(&items, &kids), &[byte]);
        }
        for key in [[byte, b'/', b'a'], [b'a', b'/', byte], [b'a', byte, b'/']] {
            let _ = Tree::empty().put(shop, &key, value(1));
        }
    }
}

/// A batch whose event is as large as it may be, and one that is larger by a byte. The same of a node that a walk reads.
fn largest(shop: &Shop) {
    let (did, key) = who();
    let run = |size: usize| {
        let write = |name: &str, size: usize| Write::Create {
            key: name.as_bytes().to_vec(),
            record: spec::encoded(&cbor::Value::Bytes(vec![name.len() as u8; size])),
        };
        let writes = vec![write("com.example/a", 990_000), write("com.example/bb", size)];
        apply(7, &did, None, shop, writes, &key, rev(0)).ok().map(|applied| applied.car.len())
    };
    let more = MAX_SLICE - run(990_000).unwrap();
    run(990_000 + more);
    run(990_000 + more + 1);

    let mut records: Records = (0..10_000)
        .map(|i| (format!("com.example/{i:05}{}", "x".repeat(390)).into_bytes(), value(1)))
        .filter(|(key, _)| spec::layer(key) == 0)
        .take(4_700)
        .collect();
    let size = |records: &Records| spec::blocks(&spec::tree(records))[0].1.len();
    let last = |len: usize| {
        let key = |n: usize| format!("d/{}{n:02}", "x".repeat(len - 4)).into_bytes();
        ((0..100).map(key).find(|key| spec::layer(key) == 0).unwrap(), value(1))
    };
    let over = size(&records) - (MAX_NODE - 600);
    records.truncate(records.len() - over.div_ceil(450));
    while size(&records) > MAX_NODE - 600 {
        records.pop();
    }
    // The last key, which shares nothing with the one before, fills it up to the byte.
    records.push(last(300));
    let left = MAX_NODE - size(&records);
    records.pop();
    records.push(last(300 + left));
    assert_eq!(size(&records), MAX_NODE);
    for more in 0..2 {
        *records.last_mut().unwrap() = last(300 + left + more);
        let tree = spec::tree(&records);
        spec::keep(spec::blocks(&tree));
        let root = spec::root_of(&tree);
        let _ = Walk::new(root).next(shop);
        let _ = Walk::strict(root).next_after(shop, root, &mut vec![]);
    }
}

/// A thread's rounds. A round ends at the first clause that is broken, since what comes after that says little.
fn run(rounds: u64, next: &AtomicU64) {
    loop {
        let n = next.fetch_add(1, Ordering::Relaxed);
        if n > rounds * 4 {
            return;
        }
        let mut random = Random(n);
        let fails = if n == 0 { 0 } else { *random.pick(&[0, 0, 40, 6]) };
        let shop = Shop { random: RefCell::new(Random(random.next())), fails };
        let round = move || {
            spec::begin();
            let done = catch_unwind(AssertUnwindSafe(|| match n % 4 {
                _ if n == 0 => {
                    each_byte(&shop);
                    largest(&shop)
                }
                0 => batches(&mut random, &shop),
                1 => maps(&mut random, &shop),
                2 => damages(&mut random, &shop),
                _ => states(&mut random, &shop),
            }));
            spec::clause("no panic", || Some(done.is_ok()));
        };
        // Each round has a thread of its own, so that `broken` is about it.
        std::thread::Builder::new().stack_size(64 << 20).spawn(round).unwrap().join().unwrap();
    }
}

#[test]
fn contracts() {
    let rounds = std::env::var("CONTRACT_ROUNDS").map_or(400, |rounds| rounds.parse().unwrap());
    let next = AtomicU64::new(0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| run(rounds, &next));
        }
    });
    println!("{:>10} {:>10} {:>7}  clause", "held", "idle", "broken");
    for (name, tally) in spec::tallies() {
        println!("{:>10} {:>10} {:>7}  {name}", tally.held, tally.idle, tally.broken);
    }
    println!("FIRST BROKEN: {}", spec::first_broken().join(", "));
    assert!(spec::first_broken().is_empty());
}
