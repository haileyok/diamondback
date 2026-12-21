//! Stands in for crates/store under rustc: the types that `repo` uses.
use cbor::Cid;
use syntax::Tid;

pub struct Change {
    pub key: Vec<u8>,
    pub record: Option<(Cid, Vec<u8>)>,
}

pub struct Commit {
    pub account: u32,
    pub cid: Cid,
    pub prev: Option<Cid>,
    pub rev: Tid,
    pub data: Cid,
    pub commit_block: Vec<u8>,
    pub changes: Vec<Change>,
    pub new_nodes: Vec<(Cid, Vec<u8>)>,
}

pub struct Event {
    pub account: u32,
    pub bytes: Vec<u8>,
    pub seq_at: usize,
    pub time_ms: u64,
}

#[derive(Clone, Copy)]
pub struct Head {
    pub commit: Cid,
    pub rev: Tid,
    pub data: Cid,
}
