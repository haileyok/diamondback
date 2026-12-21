//! Keys, Records, Tree, Blocks and Parts.
use cbor::{Cid, Codec, Limits, Value, decode, decode_prefix, encode};
use sha2::Digest;
use std::cell::OnceCell;
use std::collections::HashMap;
use std::rc::Rc;

pub type Key = Vec<u8>;
pub type Records = Vec<(Key, Cid)>;
pub type Block = (Cid, Vec<u8>);

// ---- Keys

pub fn is_key_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"_~-:.".contains(&byte)
}

pub fn is_key(key: &[u8]) -> bool {
    let is_part = |part: &[u8]| !part.is_empty() && part.iter().all(|&byte| is_key_byte(byte));
    let Some(slash) = key.iter().position(|&byte| byte == b'/') else { return false };
    key.len() <= LONGEST_KEY && is_part(&key[..slash]) && is_part(&key[slash + 1..])
}

pub const LONGEST_KEY: usize = 1024;

pub fn leading_pairs(digest: &[u8]) -> usize {
    let bits: String = digest.iter().map(|byte| format!("{byte:08b}")).collect();
    bits.bytes().take_while(|&bit| bit == b'0').count() / 2
}

pub fn layer(key: &[u8]) -> usize {
    leading_pairs(&sha2::Sha256::digest(key))
}

pub fn shared(left: &[u8], right: &[u8]) -> usize {
    left.iter().zip(right).take_while(|(one, other)| one == other).count()
}

// ---- Records

fn is_ascending(before: &[u8], records: &[(Key, Cid)]) -> bool {
    let mut before = before;
    records.iter().all(|(key, _)| std::mem::replace(&mut before, key) < key.as_slice())
}

pub fn comes_first(key: &[u8], records: &[(Key, Cid)]) -> bool {
    records.first().is_none_or(|(next, _)| key < next.as_slice())
}

pub fn are_records(records: &[(Key, Cid)]) -> bool {
    records.iter().all(|(key, _)| is_key(key)) && is_ascending(b"", records)
}

pub fn find(key: &[u8], records: &[(Key, Cid)]) -> Option<Cid> {
    records.iter().find(|(one, _)| one == key).map(|(_, value)| *value)
}

pub fn change(key: &[u8], value: Option<Cid>, records: &[(Key, Cid)]) -> Records {
    let mut all: Records = records.iter().filter(|(one, _)| one != key).cloned().collect();
    all.extend(value.map(|value| (key.to_vec(), value)));
    all.sort();
    all
}

// ---- Trees

#[derive(Clone)]
pub enum Tree {
    Empty,
    Node(Rc<Row>),
    Stored(Cid),
}

/// The keys of a node, and the trees between them, of which there is one more.
pub struct Row {
    pub items: Records,
    pub kids: Vec<Tree>,
    block: OnceCell<Block>,
    /// How many nodes there are from here on, each counted for each way to it.
    size: usize,
}

impl PartialEq for Tree {
    fn eq(&self, other: &Tree) -> bool {
        match (self, other) {
            (Tree::Empty, Tree::Empty) => true,
            (Tree::Node(one), Tree::Node(other)) => Rc::ptr_eq(one, other) || (one.items == other.items && one.kids == other.kids),
            (Tree::Stored(one), Tree::Stored(other)) => one == other,
            _ => false,
        }
    }
}

pub fn node(items: Records, kids: Vec<Tree>) -> Tree {
    assert_eq!(kids.len(), items.len() + 1);
    let size = kids.iter().fold(1usize, |sum, kid| sum.saturating_add(kid.size()));
    Tree::Node(Rc::new(Row { items, kids, block: OnceCell::new(), size }))
}

impl Tree {
    pub fn size(&self) -> usize {
        match self {
            Tree::Node(row) => row.size,
            _ => 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        matches!(self, Tree::Empty)
    }
}

pub fn bare() -> Tree {
    node(vec![], vec![Tree::Empty])
}

fn tree_in(layers: usize, records: &[(Key, Cid)]) -> Tree {
    if records.is_empty() || layers == 0 {
        return Tree::Empty;
    }
    let (mut items, mut kids, mut start) = (vec![], vec![], 0);
    for (i, record) in records.iter().enumerate() {
        if layer(&record.0) == layers - 1 {
            kids.push(tree_in(layers - 1, &records[start..i]));
            items.push(record.clone());
            start = i + 1;
        }
    }
    kids.push(tree_in(layers - 1, &records[start..]));
    node(items, kids)
}

/// THE TREE of a map.
pub fn tree(records: &[(Key, Cid)]) -> Tree {
    match records.iter().map(|(key, _)| layer(key)).max() {
        None => bare(),
        Some(highest) => tree_in(highest + 1, records),
    }
}

pub fn records_of(it: &Tree) -> Records {
    let mut all = vec![];
    if let Tree::Node(row) = it {
        for (i, kid) in row.kids.iter().enumerate() {
            all.extend(records_of(kid));
            all.extend(row.items.get(i).cloned());
        }
    }
    all
}

pub fn is_bare(row: &Row) -> bool {
    row.items.is_empty() && row.kids[0].is_empty()
}

pub fn is_tree_in(layers: usize, it: &Tree) -> bool {
    match it {
        Tree::Empty => true,
        Tree::Stored(_) => layers > 0,
        Tree::Node(row) => {
            layers > 0
                && !is_bare(row)
                && row.kids.iter().all(|kid| is_tree_in(layers - 1, kid))
                && row.items.iter().all(|(key, _)| layer(key) == layers - 1)
        }
    }
}

pub fn is_known(it: &Tree) -> bool {
    match it {
        Tree::Empty => true,
        Tree::Stored(_) => false,
        Tree::Node(row) => row.kids.iter().all(is_known),
    }
}

// ---- Blocks

pub fn cid_of(bytes: &[u8]) -> Cid {
    Cid { codec: Codec::DagCbor, digest: sha2::Sha256::digest(bytes).into() }
}

pub fn encoded(value: &Value) -> Vec<u8> {
    let mut out = vec![];
    encode(value, &mut out);
    out
}

pub fn link(it: &Tree) -> Value {
    match it {
        Tree::Empty => Value::Null,
        Tree::Node(row) => Value::Link(cid(row)),
        Tree::Stored(cid) => Value::Link(*cid),
    }
}

pub fn link_bytes(it: &Tree) -> Vec<u8> {
    encoded(&link(it))
}

pub fn entry(before: &[u8], key: &[u8], value: Cid, after: &Tree) -> Value {
    let prefix = shared(before, key);
    Value::Map(vec![
        ("k".into(), Value::Bytes(key[prefix..].to_vec())),
        ("p".into(), Value::Int(prefix as i64)),
        ("t".into(), link(after)),
        ("v".into(), Value::Link(value)),
    ])
}

pub fn write_row(items: &[(Key, Cid)], kids: &[Tree]) -> Vec<u8> {
    let mut before: &[u8] = b"";
    let entries = items.iter().zip(&kids[1..]).map(|((key, value), after)| entry(std::mem::replace(&mut before, key), key, *value, after));
    encoded(&Value::Map(vec![("e".into(), Value::Array(entries.collect())), ("l".into(), link(&kids[0]))]))
}

/// THE BLOCK of a node, with its CID.
pub fn block(row: &Row) -> &Block {
    row.block.get_or_init(|| {
        let bytes = write_row(&row.items, &row.kids);
        (cid_of(&bytes), bytes)
    })
}

pub fn cid(row: &Row) -> Cid {
    block(row).0
}

pub fn root_of(it: &Tree) -> Cid {
    match it {
        Tree::Empty => root_of(&bare()),
        Tree::Node(row) => cid(row),
        Tree::Stored(cid) => *cid,
    }
}

pub fn root(records: &[(Key, Cid)]) -> Cid {
    root_of(&tree(records))
}

pub fn blocks(it: &Tree) -> Vec<Block> {
    let mut all = vec![];
    add_blocks(it, &mut all);
    all
}

fn add_blocks(it: &Tree, all: &mut Vec<Block>) {
    if let Tree::Node(row) = it {
        all.push(block(row).clone());
        row.kids.iter().for_each(|kid| add_blocks(kid, all));
    }
}

/// `Holds` for the store at hand.
pub fn is_held(it: &Tree) -> bool {
    match it {
        Tree::Node(row) => {
            let (cid, bytes) = block(row);
            crate::has_block(cid, bytes) && row.kids.iter().all(is_held)
        }
        _ => true,
    }
}

/// Whether a list has all of the blocks, and nothing else, each as often: `Perm`.
pub fn is_perm(mut one: Vec<Block>, mut other: Vec<Block>) -> bool {
    one.sort();
    other.sort();
    one == other
}

// ---- Reading a block

/// The items and kids of the node that has this block, of which there is at most one (`IsNode`).
pub fn decoded(bytes: &[u8]) -> Option<(Records, Vec<Tree>)> {
    let limits = Limits { items: 1 << 22, ..Limits::RECORD };
    let Value::Map(members) = decode(bytes, &limits).ok()? else { return None };
    let [(_, Value::Array(entries)), (_, left)] = members.as_slice() else { return None };
    let (mut items, mut kids): (Records, _) = (vec![], vec![child_of(left)?]);
    for value in entries {
        let before = items.last().map_or(b"".as_slice(), |(key, _)| key);
        let (key, value, after) = entry_of(before, value)?;
        items.push((key, value));
        kids.push(after);
    }
    (is_node(&items, &kids) && write_row(&items, &kids) == bytes).then_some((items, kids))
}

fn child_of(link: &Value) -> Option<Tree> {
    match link {
        Value::Null => Some(Tree::Empty),
        Value::Link(cid) if cid.codec == Codec::DagCbor => Some(Tree::Stored(*cid)),
        _ => None,
    }
}

fn entry_of(before: &[u8], value: &Value) -> Option<(Key, Cid, Tree)> {
    let Value::Map(members) = value else { return None };
    let [(_, Value::Bytes(rest)), (_, Value::Int(prefix)), (_, after), (_, Value::Link(value))] = members.as_slice() else { return None };
    let key = [before.get(..usize::try_from(*prefix).ok()?)?, rest].concat();
    Some((key, *value, child_of(after)?))
}

/// An entry at the front of some bytes: its key, value and child, and how long it is.
pub fn first_entry(before: &[u8], bytes: &[u8]) -> Option<(Key, Cid, Tree, usize)> {
    let (value, len) = decode_prefix(bytes, &Limits::RECORD).ok()?;
    let (key, cid, after) = entry_of(before, &value)?;
    let is_right = is_next(before, &key) && encoded(&entry(before, &key, cid, &after)) == bytes[..len];
    is_right.then_some((key, cid, after, len))
}

pub fn is_next(before: &[u8], key: &[u8]) -> bool {
    before < key && key.len() <= LONGEST_KEY
}

/// The head of a CBOR item.
pub fn head(major: u8, n: u64) -> Vec<u8> {
    let short = |n: u8| (major << 5) | n;
    match n {
        0..24 => vec![short(n as u8)],
        24..0x100 => vec![short(24), n as u8],
        0x100..0x1_0000 => [&[short(25)], (n as u16).to_be_bytes().as_slice()].concat(),
        0x1_0000..0x1_0000_0000 => [&[short(26)], (n as u32).to_be_bytes().as_slice()].concat(),
        _ => [&[short(27)], n.to_be_bytes().as_slice()].concat(),
    }
}

/// The number whose head some bytes begin with, and how long that is.
pub fn first_head(major: u8, bytes: &[u8]) -> Option<(u64, usize)> {
    let number = |len: usize| Some(bytes.get(1..1 + len)?.iter().fold(0u64, |n, &byte| n << 8 | byte as u64));
    let short = bytes.first().map(|first| (first & 31) as u64);
    [short, number(1), number(2), number(4), number(8)].into_iter().flatten().find_map(|n| {
        let head = head(major, n);
        bytes.starts_with(&head).then_some((n, head.len()))
    })
}

pub fn first_link(bytes: &[u8]) -> Option<Cid> {
    let digest: [u8; 32] = bytes.get(9..41)?.try_into().ok()?;
    [Codec::DagCbor, Codec::Raw].map(|codec| Cid { codec, digest }).into_iter().find(|cid| bytes.starts_with(&encoded(&Value::Link(*cid))))
}

/// The child whose link some bytes begin with.
pub fn first_child(bytes: &[u8]) -> Option<Tree> {
    if bytes.first() == Some(&0xf6) {
        return Some(Tree::Empty);
    }
    first_link(bytes).filter(|cid| cid.codec == Codec::DagCbor).map(Tree::Stored)
}

pub fn is_node(items: &[(Key, Cid)], kids: &[Tree]) -> bool {
    kids.len() == items.len() + 1
        && kids.iter().all(|kid| match kid {
            Tree::Empty => true,
            Tree::Node(_) => false,
            Tree::Stored(cid) => cid.codec == Codec::DagCbor,
        })
        && is_ascending(b"", items)
        && items.iter().all(|(key, _)| key.len() <= LONGEST_KEY)
}

fn row_with(items: &[(Key, Cid)], kids: &[Tree], index: usize, child: Tree) -> Vec<u8> {
    let mut kids = kids.to_vec();
    kids[index] = child;
    write_row(items, &kids)
}

const ANY_NODE: Tree = Tree::Stored(Cid { codec: Codec::DagCbor, digest: [0xa5; 32] });

/// Where the link to a child is: at the first byte that depends on whether there is one.
pub fn link_place(items: &[(Key, Cid)], kids: &[Tree], index: usize) -> usize {
    shared(&row_with(items, kids, index, Tree::Empty), &row_with(items, kids, index, ANY_NODE))
}

/// `IsLinkAt`: whatever stands there, only the link differs. A place where that is so for no tree and for one is it.
pub fn is_link_at(items: &[(Key, Cid)], kids: &[Tree], index: usize, at: usize) -> bool {
    if index >= kids.len() {
        return false;
    }
    let (none, some) = (row_with(items, kids, index, Tree::Empty), row_with(items, kids, index, ANY_NODE));
    none.get(at) == Some(&0xf6) && some == [&none[..at], &link_bytes(&ANY_NODE), &none[at + 1..]].concat()
}

// ---- Parts

/// Trees of more nodes are left alone.
const MOST: usize = 4000;

pub fn load_from(store: &HashMap<Cid, Vec<u8>>, loaded: &mut HashMap<Cid, Option<Tree>>, cid: Cid, depth: usize) -> Option<Tree> {
    if depth > 200 {
        return None;
    }
    if let Some(known) = loaded.get(&cid) {
        return known.clone();
    }
    let bytes = store.get(&cid)?;
    let whole = (cid_of(bytes) == cid).then(|| decoded(bytes)).flatten().and_then(|(items, kids)| {
        let kid = |kid: Tree| match kid {
            Tree::Stored(cid) => load_from(store, loaded, cid, depth + 1),
            kid => Some(kid),
        };
        let kids: Vec<Tree> = kids.into_iter().map(kid).collect::<Option<_>>()?;
        Some(node(items, kids)).filter(|it| it.size() <= MOST)
    });
    if depth == 0 || whole.is_some() {
        loaded.insert(cid, whole.clone());
    }
    whole
}

/// The whole tree of which this is a part, if the store has the rest (`IsLoaded`).
pub fn expand(part: &Tree) -> Option<Tree> {
    match part {
        Tree::Empty => Some(Tree::Empty),
        Tree::Stored(cid) => crate::load(*cid),
        Tree::Node(row) => {
            let kids: Vec<Tree> = row.kids.iter().map(expand).collect::<Option<_>>()?;
            Some(node(row.items.clone(), kids)).filter(|it| it.size() <= MOST)
        }
    }
}
