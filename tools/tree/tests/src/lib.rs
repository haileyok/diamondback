//! What the tests share: a store in memory that counts and can fail, the vectors, and the tree of a map as its definition
//! has it, which shares no code with `mst`.
use car::Reader;
use cbor::{Cid, Codec, Value, encode};
use mst::{BlockError, Blocks, Step, Walk};
use repo::Applied;
use syntax::Tid;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

struct Counting;

thread_local! {
    /// How many allocations this thread made, and their bytes.
    pub static ALLOCATED: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATED.with(|a| a.set((a.get().0 + 1, a.get().1 + layout.size() as u64)));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        unsafe { System.dealloc(at, layout) }
    }
    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        ALLOCATED.with(|a| a.set((a.get().0 + 1, a.get().1 + size as u64)));
        unsafe { System.realloc(at, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[derive(Default)]
pub struct Memory {
    pub blocks: HashMap<Cid, Vec<u8>>,
    pub gets: Cell<usize>,
    pub asked: RefCell<Vec<Cid>>,
    /// The get with this number fails.
    pub fail: Cell<Option<(usize, BlockError)>>,
}

impl Blocks for Memory {
    fn get(&self, cid: &Cid) -> Result<Vec<u8>, BlockError> {
        let n = self.gets.replace(self.gets.get() + 1);
        self.asked.borrow_mut().push(*cid);
        match self.fail.get() {
            Some((at, error)) if at == n => Err(error),
            _ => self.blocks.get(cid).cloned().ok_or(BlockError::Missing),
        }
    }
}

impl Memory {
    pub fn add(&mut self, bytes: Vec<u8>) -> Cid {
        let cid = Cid::of(Codec::DagCbor, &bytes);
        self.blocks.insert(cid, bytes);
        cid
    }

    /// Starts counting again.
    pub fn reset(&self) {
        self.gets.set(0);
        self.asked.borrow_mut().clear();
        self.fail.set(None);
    }
}

pub type Map = BTreeMap<Vec<u8>, Cid>;
pub type Set = BTreeSet<Cid>;

pub fn vectors() -> PathBuf {
    std::env::var("TREE_VECTORS").expect("run tools/tree/run.sh").into()
}

pub fn cid(text: &str) -> Cid {
    Cid::from_text(text).unwrap()
}

pub fn record(n: u64) -> Vec<u8> {
    let mut out = Vec::new();
    encode(&Value::Map(vec![("n".into(), Value::Int(n as i64))]), &mut out);
    out
}

/// The SHA-256 of the CIDs' texts, with a line for each.
pub fn digest(cids: impl IntoIterator<Item = Cid>) -> String {
    let lines: Vec<String> = cids.into_iter().map(|cid| cid.to_text()).collect();
    hex(lines.join("\n").as_bytes())
}

/// The SHA-256 of the bytes.
pub fn hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The CIDs' texts in order, which isn't the order of their bytes.
pub fn sorted_digest(cids: impl IntoIterator<Item = Cid>) -> String {
    let mut cids: Vec<Cid> = cids.into_iter().collect();
    cids.sort_by_key(|cid| cid.to_text());
    digest(cids)
}

/// The blocks of a commit's CAR, whose root has to be the commit.
pub fn sent(applied: &Applied) -> Vec<(Cid, Vec<u8>)> {
    let mut car = Reader::new(&applied.car).ok().unwrap();
    assert!(car.roots() == [applied.commit.cid]);
    std::iter::from_fn(|| car.next().ok().unwrap()).map(|(cid, block)| (cid, block.to_vec())).collect()
}

pub fn layer(key: &[u8]) -> usize {
    use sha2::Digest;
    let bits: String = sha2::Sha256::digest(key).iter().map(|byte| format!("{byte:08b}")).collect();
    bits.chars().take_while(|bit| *bit == '0').count() / 2
}

/// The blocks of a map's tree, and its root.
pub fn tree_of(map: &Map) -> (Cid, BTreeMap<Cid, Vec<u8>>) {
    let items: Vec<(&[u8], Cid)> = map.iter().map(|(key, value)| (key.as_slice(), *value)).collect();
    let mut blocks = BTreeMap::new();
    let top = items.iter().map(|(key, _)| layer(key)).max().unwrap_or(0);
    (node_of(&items, top, &mut blocks), blocks)
}

fn node_of(items: &[(&[u8], Cid)], at: usize, blocks: &mut BTreeMap<Cid, Vec<u8>>) -> Cid {
    let mut child = |items: &[(&[u8], Cid)]| match items {
        [] => Value::Null,
        _ => Value::Link(node_of(items, at - 1, blocks)),
    };
    let places: Vec<usize> = (0..items.len()).filter(|&i| layer(items[i].0) == at).collect();
    let left = child(&items[..*places.first().unwrap_or(&items.len())]);
    let mut entries = Vec::new();
    let mut before: &[u8] = b"";
    for (n, &i) in places.iter().enumerate() {
        let (key, value) = items[i];
        let prefix = before.iter().zip(key).take_while(|(one, other)| one == other).count();
        let end = *places.get(n + 1).unwrap_or(&items.len());
        entries.push(Value::Map(vec![
            ("k".into(), Value::Bytes(key[prefix..].to_vec())),
            ("p".into(), Value::Int(prefix as i64)),
            ("t".into(), child(&items[i + 1..end])),
            ("v".into(), Value::Link(value)),
        ]));
        before = key;
    }
    let mut bytes = Vec::new();
    encode(&Value::Map(vec![("e".into(), Value::Array(entries)), ("l".into(), left)]), &mut bytes);
    let cid = Cid::of(Codec::DagCbor, &bytes);
    blocks.insert(cid, bytes);
    cid
}

/// What a strict walk finds: the nodes in order, and the map.
pub fn walk(blocks: &Memory, root: Cid) -> (Vec<Cid>, Map) {
    let (mut nodes, mut map) = (Vec::new(), Map::new());
    let mut walk = Walk::strict(root);
    while let Some(step) = walk.next(blocks).ok().unwrap() {
        match step {
            Step::Node { cid, block } => {
                assert_eq!(blocks.blocks[&cid], block);
                nodes.push(cid);
            }
            Step::Record { key, value } => {
                assert!(map.insert(key, value).is_none());
            }
        }
    }
    (nodes, map)
}

pub fn tid(micros: u64, clock: u16) -> Tid {
    Tid::from_parts(micros, clock).unwrap()
}
