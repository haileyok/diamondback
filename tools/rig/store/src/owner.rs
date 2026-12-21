//! One owner's rows and repo.

use crate::Commit;
use cbor::{Cid, Limits, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use syntax::Tid;

#[derive(Clone)]
pub struct Block {
    pub cid: Cid,
    pub bytes: Arc<Vec<u8>>,
    /// Of the commit that brought it.
    pub rev: Tid,
}

#[derive(Clone)]
pub struct Owner {
    pub did: String,
    /// Commit, rev, MST root.
    pub head: Option<(Cid, Tid, Cid)>,
    /// By key: the record's CID, and the rev of the commit that wrote it there.
    pub records: BTreeMap<Vec<u8>, (Cid, Tid)>,
    /// Just those of the current commit: itself, its tree in preorder, and then the records in the order of their keys.
    pub blocks: Vec<Block>,
    pub rows: BTreeMap<Vec<u8>, Vec<u8>>,
    /// Where the batch ended that last wrote or deleted this row.
    pub written: BTreeMap<Vec<u8>, u64>,
}

impl Owner {
    pub fn new(did: String) -> Owner {
        Owner {
            did,
            head: None,
            records: BTreeMap::new(),
            blocks: Vec::new(),
            rows: BTreeMap::new(),
            written: BTreeMap::new(),
        }
    }

    pub fn block(&self, cid: &Cid) -> Option<&Block> {
        self.blocks.iter().find(|block| block.cid == *cid)
    }

    /// `prev` has been checked. An error is a mistake of whoever made the commit.
    pub fn commit(&mut self, commit: Commit) -> Result<(), String> {
        let rev = commit.rev;
        if self.head.is_some_and(|head| head.1 >= rev) {
            return Err("a commit's rev isn't later than the last one's".to_string());
        }
        check_commit_block(&commit, &self.did)?;

        let mut known: BTreeMap<[u8; 36], Block> = BTreeMap::new();
        let mut add = |cid: Cid, bytes: Arc<Vec<u8>>, rev: Tid| {
            known.entry(cid.to_bytes()).or_insert(Block { cid, bytes, rev });
        };
        for block in &self.blocks {
            add(block.cid, block.bytes.clone(), block.rev);
        }
        for (cid, bytes) in commit.new_nodes {
            add(cid, Arc::new(bytes), rev);
        }
        add(commit.cid, Arc::new(commit.commit_block), rev);
        for change in commit.changes {
            match change.record {
                Some((cid, bytes)) => {
                    add(cid, Arc::new(bytes), rev);
                    // A key that ends as it began is a change too (crates/repo gives it): its record has a new rev, and its block the old one.
                    self.records.insert(change.key, (cid, rev));
                }
                // If it isn't there: a real store can't tell without reading, so that is no mistake.
                None => drop(self.records.remove(&change.key)),
            }
        }

        // The tree has to say the same as the changes did.
        let mut tree = Tree { known: &known, nodes: Vec::new(), entries: Vec::new() };
        tree.walk(&commit.data)?;
        let Tree { nodes, entries, .. } = tree;
        if !entries.iter().map(|(key, cid)| (key, cid)).eq(self.records.iter().map(|(key, record)| (key, &record.0))) {
            return Err(format!("a commit's tree has {} records, and its changes make {}", entries.len(), self.records.len()));
        }
        let mut order = vec![commit.cid];
        order.extend(nodes);
        order.extend(entries.into_iter().map(|entry| entry.1));
        self.blocks.clear();
        for cid in order {
            // A record that is under two keys is one block.
            if let Some(block) = known.remove(&cid.to_bytes()) {
                self.blocks.push(block);
            }
        }
        self.head = Some((commit.cid, rev, commit.data));
        Ok(())
    }
}

fn check_commit_block(commit: &Commit, did: &str) -> Result<(), String> {
    let block = cbor::decode(&commit.commit_block, &Limits::RECORD).map_err(|_| "a commit block isn't DAG-CBOR")?;
    let is = |name: &str, value: &Value| match &block {
        Value::Map(entries) => entries.iter().any(|entry| entry.0 == name && same(&entry.1, value)),
        _ => false,
    };
    let right = is("did", &Value::Text(did.to_string()))
        && is("version", &Value::Int(3))
        && is("rev", &Value::Text(commit.rev.to_text()))
        && is("data", &Value::Link(commit.data));
    if right { Ok(()) } else { Err("a commit block says something else than the commit".to_string()) }
}

fn same(a: &Value, b: &Value) -> bool {
    let bytes = |value| {
        let mut out = Vec::new();
        cbor::encode(value, &mut out);
        out
    };
    bytes(a) == bytes(b)
}

/// Reads a tree as the repository spec describes it, without crates/mst, which made it.
struct Tree<'a> {
    known: &'a BTreeMap<[u8; 36], Block>,
    nodes: Vec<Cid>,
    entries: Vec<(Vec<u8>, Cid)>,
}

impl Tree<'_> {
    fn walk(&mut self, at: &Cid) -> Result<(), String> {
        let block = self.known.get(&at.to_bytes()).ok_or_else(|| format!("a commit's tree lacks the node {}", at.to_text()))?;
        let wrong = || format!("the block {} isn't a node", at.to_text());
        let Ok(Value::Map(node)) = cbor::decode(&block.bytes, &Limits::RECORD) else { return Err(wrong()) };
        self.nodes.push(*at);
        let mut key = Vec::new();
        self.below(&node, "l").ok_or_else(wrong)??;
        let Some(Value::Array(entries)) = get(&node, "e") else { return Err(wrong()) };
        for entry in entries {
            let Value::Map(entry) = entry else { return Err(wrong()) };
            let (Some(Value::Int(shared)), Some(Value::Bytes(rest)), Some(Value::Link(value))) =
                (get(entry, "p"), get(entry, "k"), get(entry, "v"))
            else {
                return Err(wrong());
            };
            if *shared < 0 || *shared as usize > key.len() {
                return Err(wrong());
            }
            key.truncate(*shared as usize);
            key.extend_from_slice(rest);
            if self.entries.last().is_some_and(|last| last.0 >= key) {
                return Err(format!("the keys of a tree aren't in order at {}", String::from_utf8_lossy(&key)));
            }
            self.entries.push((key.clone(), *value));
            self.below(entry, "t").ok_or_else(wrong)??;
        }
        Ok(())
    }

    /// The subtree that this member names. `None` if it is neither a link nor null.
    fn below(&mut self, map: &[(String, Value)], name: &str) -> Option<Result<(), String>> {
        match get(map, name)? {
            Value::Link(cid) => Some(self.walk(cid)),
            Value::Null => Some(Ok(())),
            _ => None,
        }
    }
}

fn get<'a>(map: &'a [(String, Value)], name: &str) -> Option<&'a Value> {
    map.iter().find(|entry| entry.0 == name).map(|entry| &entry.1)
}
