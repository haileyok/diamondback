//! crates/repo/specs, and the file of a CAR.
use crate::*;
use cbor::{Cid, Value};
use curve::PublicKey;

#[derive(Clone, PartialEq)]
pub enum Write {
    Create(Key, Vec<u8>),
    Update(Key, Vec<u8>),
    Delete(Key),
}

impl Write {
    pub fn key(&self) -> &Key {
        match self {
            Write::Create(key, _) | Write::Update(key, _) | Write::Delete(key) => key,
        }
    }

    /// `written_by`
    pub fn written(&self) -> Option<Block> {
        match self {
            Write::Create(_, content) | Write::Update(_, content) => Some((cid_of(content), content.clone())),
            Write::Delete(_) => None,
        }
    }
}

pub fn perform(write: &Write, records: &Records) -> Option<Records> {
    let there = find(write.key(), records).is_some();
    let can = match write {
        Write::Create(key, _) => is_key(key) && !there,
        Write::Update(key, _) => is_key(key) && there,
        Write::Delete(_) => true,
    };
    can.then(|| change(write.key(), write.written().map(|(cid, _)| cid), records))
}

pub fn perform_all(writes: &[Write], records: &Records) -> Option<Records> {
    writes.iter().try_fold(records.clone(), |records, write| perform(write, &records))
}

/// Each once, in the order in which the writes first name them.
pub fn keys_of(writes: &[Write]) -> Vec<Key> {
    let mut keys: Vec<Key> = vec![];
    for write in writes {
        if !keys.contains(write.key()) {
            keys.push(write.key().clone());
        }
    }
    keys
}

pub fn ops(writes: &[Write], old: &Records, new: &Records) -> Vec<Op> {
    let op = |key: Key| Op { prev: find(&key, old), cid: find(&key, new), key };
    keys_of(writes).into_iter().map(op).filter(|op| op.prev != op.cid).collect()
}

/// What the last write to a key left there.
pub fn left_at(key: &Key, writes: &[Write]) -> Option<Block> {
    writes.iter().rev().find(|write| write.key() == key).and_then(|write| write.written())
}

pub fn changes_for(writes: &[Write], old: &Records) -> Vec<(Key, Option<Block>)> {
    let keys = keys_of(writes).into_iter();
    keys.map(|key| (find(&key, old), left_at(&key, writes), key))
        .filter(|(before, after, _)| before.is_some() || after.is_some())
        .map(|(_, after, key)| (key, after))
        .collect()
}

// ---- A batch on the way

#[derive(Clone, PartialEq)]
pub struct Net {
    pub key: Key,
    pub was: Option<Cid>,
    pub now: Option<Block>,
}

#[derive(Clone)]
pub struct Noted {
    pub nets: Vec<Net>,
    pub keys: Vec<Key>,
    pub places: Vec<usize>,
}

pub fn nets_for(writes: &[Write], old: &Records) -> Vec<Net> {
    keys_of(writes).into_iter().map(|key| Net { was: find(&key, old), now: left_at(&key, writes), key }).collect()
}

/// `IsIndexed`
pub fn is_indexed(it: &Noted) -> bool {
    let is_place = |(key, place): (&Key, &usize)| it.nets.get(*place).is_some_and(|net| net.key == *key);
    are_ascending(&it.keys) && it.keys.len() == it.places.len() && it.keys.iter().zip(&it.places).all(is_place)
}

pub fn is_noted(writes: &[Write], old: &Records, it: &Noted) -> bool {
    it.nets == nets_for(writes, old)
        && is_indexed(it)
        && keys_of(writes).iter().all(|key| it.keys.contains(key))
}

pub fn left_written(nets: &[Net]) -> Vec<Block> {
    nets.iter().filter_map(|net| net.now.clone()).collect()
}

pub fn adds_none_twice(added: &[Block], others: &[Block]) -> bool {
    added.iter().enumerate().all(|(i, it)| !others.contains(it) && !added[i + 1..].contains(it))
}

/// The outcome of `apply`, or of one of its writes.
pub enum Applying<A> {
    Done(A),
    BadKey(usize),
    Exists(usize),
    Absent(usize),
    TooBig,
    NotGiven(Cid),
    NoTree,
}

/// Why a write can't be done on what is there.
fn is_why<A>(write: &Write, now: &Records, outcome: &Applying<A>) -> bool {
    match outcome {
        Applying::BadKey(_) => !matches!(write, Write::Delete(_)) && !is_key(write.key()),
        Applying::Exists(_) => matches!(write, Write::Create(_, _)) && find(write.key(), now).is_some(),
        Applying::Absent(_) => matches!(write, Write::Update(_, _)) && find(write.key(), now).is_none(),
        _ => false,
    }
}

pub fn stops_at<A>(index: usize, write: &Write, now: &Records, outcome: &Applying<A>) -> bool {
    match outcome {
        Applying::BadKey(at) | Applying::Exists(at) | Applying::Absent(at) => *at == index && is_why(write, now, outcome),
        Applying::NotGiven(name) => is_node_of(&tree(now), *name),
        Applying::Done(_) | Applying::TooBig | Applying::NoTree => false,
    }
}

// ---- Commits

pub struct Commit {
    pub did: String,
    pub rev: String,
    pub root: Cid,
}

fn commit_value(it: &Commit, signature: Option<&[u8]>) -> Value {
    let mut members = vec![("did".into(), Value::Text(it.did.clone())), ("rev".into(), Value::Text(it.rev.clone()))];
    members.extend(signature.map(|signature| ("sig".into(), Value::Bytes(signature.to_vec()))));
    members.extend([("data".into(), Value::Link(it.root)), ("prev".into(), Value::Null), ("version".into(), Value::Int(3))]);
    Value::Map(members)
}

pub fn unsigned_block(it: &Commit) -> Vec<u8> {
    encoded(&commit_value(it, None))
}

pub fn commit_block(it: &Commit, signature: &[u8]) -> Vec<u8> {
    encoded(&commit_value(it, Some(signature)))
}

/// The signature in a commit's block, if it is the block of this commit.
pub fn signature_in(it: &Commit, bytes: &[u8]) -> Option<Vec<u8>> {
    let at = bytes.windows(6).position(|part| part == b"\x63sig\x58\x40")? + 6;
    let signature = bytes.get(at..at + 64)?.to_vec();
    (commit_block(it, &signature) == bytes).then_some(signature)
}

/// Whether the block is this commit's, signed with the key, and has this CID.
pub fn is_signed(it: &Commit, key: &PublicKey, cid: Cid, bytes: &[u8]) -> bool {
    use sha2::Digest;
    let digest: [u8; 32] = sha2::Sha256::digest(unsigned_block(it)).into();
    let is_right = |signature: Vec<u8>| signature.try_into().is_ok_and(|signature: [u8; 64]| key.verify(&digest, &signature));
    cid == cid_of(bytes) && signature_in(it, bytes).is_some_and(is_right)
}

// ---- CARs

fn varint(mut n: usize) -> Vec<u8> {
    let mut out = vec![];
    while n >= 128 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
    out
}

pub fn file(root: Cid, blocks: &[Block]) -> Vec<u8> {
    let header = encoded(&Value::Map(vec![("roots".into(), Value::Array(vec![Value::Link(root)])), ("version".into(), Value::Int(1))]));
    let mut out = [varint(header.len()), header].concat();
    for (cid, bytes) in blocks {
        out.extend(varint(36 + bytes.len()));
        out.extend(cid.to_bytes());
        out.extend(bytes);
    }
    out
}

/// The blocks of a CAR whose only root this is, if it is just what `file` writes.
pub fn blocks_in(root: Cid, car: &[u8]) -> Option<Vec<Block>> {
    let mut left = car.strip_prefix(file(root, &[]).as_slice())?;
    let mut blocks = vec![];
    while !left.is_empty() {
        let end = left.iter().position(|byte| *byte < 128)? + 1;
        let len = left[..end].iter().rev().fold(0usize, |n, byte| n << 7 | (byte & 127) as usize);
        let block = left.get(end..end + len)?;
        blocks.push((Cid::from_bytes(block.get(..36)?.try_into().ok()?)?, block[36..].to_vec()));
        left = &left[end + len..];
    }
    (file(root, &blocks) == car).then_some(blocks)
}

/// The blocks that have to be in a commit's CAR, but for the commit's.
fn wanted(writes: &[Write], new: &Records) -> Vec<Block> {
    let mut all = blocks(&cover(&keys_of(writes), &tree(new)));
    all.extend(keys_of(writes).iter().filter_map(|key| left_at(key, writes)));
    all
}

/// `IsSlice`. No two of these blocks collide.
pub fn is_slice(slice: &[Block], writes: &[Write], new: &Records, commit: &Block) -> bool {
    let wanted = [wanted(writes, new), vec![commit.clone()]].concat();
    let whole = blocks(&tree(new));
    wanted.iter().all(|it| slice.contains(it))
        && slice.iter().all(|it| whole.contains(it) || wanted.contains(it))
        && slice.iter().enumerate().all(|(i, it)| slice[i + 1..].iter().all(|other| other.0 != it.0))
}

pub const MOST_IN_SLICE: usize = 2_000_000;

/// Whether the CAR of the batch's event would be too large. A commit's block has a size that doesn't depend on its signature.
fn is_too_big(writes: &[Write], new: &Records, commit: &Commit) -> bool {
    let block = commit_block(commit, &[0; 64]);
    let mut slice = [wanted(writes, new), vec![(cid_of(&block), block)]].concat();
    slice.sort();
    slice.dedup();
    file(slice[0].0, &slice).len() > MOST_IN_SLICE
}

// ---- `apply`

pub struct Head {
    pub cid: Cid,
    pub rev: String,
    pub root: Cid,
}

#[derive(Clone, PartialEq)]
pub struct Applied {
    pub cid: Cid,
    pub block: Vec<u8>,
    pub rev: String,
    pub root: Cid,
    pub prev: Option<Cid>,
    pub since: Option<String>,
    pub prev_root: Option<Cid>,
    pub changes: Vec<(Key, Option<Block>)>,
    pub new_nodes: Vec<Block>,
    pub ops: Vec<Op>,
    pub cids: Vec<Option<Cid>>,
    pub car: Vec<u8>,
}

/// The map before a batch, if the store has its tree (`IsBefore`).
pub fn before_batch(head: Option<Cid>) -> Option<Records> {
    head.map_or(Some(vec![]), |root| map_at(root).map(|(records, _)| records))
}

/// `Did`, a clause for each of its members.
fn did(key: &PublicKey, did: &str, rev: &str, head: Option<&Head>, writes: &[Write], old: &Records, it: &Applied) -> Vec<(&'static str, bool)> {
    let Some(new) = perform_all(writes, old) else { return vec![("batch::apply: are_done", false)] };
    let commit = Commit { did: did.into(), rev: rev.into(), root: it.root };
    let slice = blocks_in(it.cid, &it.car);
    vec![
        ("batch::apply: is_root", are_records(&new) && it.root == root(&new)),
        ("batch::apply: is_rev", it.rev == rev),
        ("batch::apply: is_signed", is_signed(&commit, key, it.cid, &it.block)),
        ("batch::apply: is_prev", it.prev == head.map(|head| head.cid)),
        ("batch::apply: is_since", it.since.as_deref() == head.map(|head| head.rev.as_str())),
        ("batch::apply: is_prev_root", it.prev_root == head.map(|head| head.root)),
        ("batch::apply: are_ops", it.ops == ops(writes, old, &new)),
        ("batch::apply: are_changes", it.changes == changes_for(writes, old)),
        ("batch::apply: are_cids", it.cids == writes.iter().map(|write| write.written().map(|(cid, _)| cid)).collect::<Vec<_>>()),
        ("batch::apply: is_enough", blocks(&tree(&new)).iter().all(|one| has_block(&one.0, &one.1) || it.new_nodes.contains(one))),
        ("batch::apply: is_slice", slice.as_ref().is_some_and(|slice| is_slice(slice, writes, &new, &(it.cid, it.block.clone())))),
        // No contract says so: there is no node besides those of the covering proof.
        ("batch::apply: is_least", slice.is_some_and(|slice| {
            let wanted = wanted(writes, &new);
            slice.iter().all(|one| one.0 == it.cid || wanted.contains(one))
        })),
        ("batch::apply: is_small", it.car.len() <= MOST_IN_SLICE),
    ]
}

/// THE PROMISE of `apply`, as the clause `name`, and as one for each thing that it says of a commit. `who` is the key and the DID.
pub fn applies(name: &'static str, who: (&PublicKey, &str), rev: &str, head: Option<&Head>, writes: &[Write], old: Option<&Records>, outcome: &Applying<Applied>) {
    clause(name, || {
        let old = old?;
        Some(match outcome {
            Applying::Done(it) => {
                let mut holds = true;
                for (name, is) in did(who.0, who.1, rev, head, writes, old, it) {
                    clause(name, || Some(is));
                    holds &= is;
                }
                holds
            }
            Applying::BadKey(index) | Applying::Exists(index) | Applying::Absent(index) => writes
                .get(*index)
                .is_some_and(|write| perform_all(&writes[..*index], old).is_some_and(|until| is_why(write, &until, outcome))),
            Applying::TooBig => perform_all(writes, old)
                .is_some_and(|new| is_too_big(writes, &new, &Commit { did: who.1.into(), rev: rev.into(), root: root(&new) })),
            Applying::NotGiven(name) => {
                (0..=writes.len()).any(|count| perform_all(&writes[..count], old).is_some_and(|until| is_node_of(&tree(&until), *name)))
            }
            Applying::NoTree => false,
        })
    });
}

// ---- Messages

fn message(kind: &str, members: Vec<(String, Value)>) -> Vec<u8> {
    let header = Value::Map(vec![("t".into(), Value::Text(kind.into())), ("op".into(), Value::Int(1))]);
    [encoded(&header), encoded(&Value::Map(members))].concat()
}

/// A message's header, and the head of its body.
pub fn message_start(kind: &str, members: usize) -> Vec<u8> {
    let whole = message(kind, vec![]);
    [&whole[..whole.len() - 1], &head(5, members as u64)].concat()
}

pub fn action(prev: Option<Cid>, cid: Option<Cid>) -> &'static str {
    match (prev, cid) {
        (None, _) => "create",
        (Some(_), None) => "delete",
        (Some(_), Some(_)) => "update",
    }
}

pub fn op_value(op: &Op) -> Value {
    let mut members = vec![
        ("cid".into(), op.cid.map_or(Value::Null, Value::Link)),
        ("path".into(), Value::Text(String::from_utf8_lossy(&op.key).into())),
    ];
    members.extend(op.prev.map(|prev| ("prev".into(), Value::Link(prev))));
    members.push(("action".into(), Value::Text(action(op.prev, op.cid).into())));
    Value::Map(members)
}

/// `before` is the `rev` and the root of the commit before. The CAR is `file`'s, as `blocks_in` has checked.
pub fn commit_event(seq: i64, time: &str, before: Option<(String, Cid)>, did: &str, it: &Applied) -> Vec<u8> {
    let (since, prev) = before.unzip();
    let mut members = vec![
        ("ops".into(), Value::Array(it.ops.iter().map(op_value).collect())),
        ("rev".into(), Value::Text(it.rev.clone())),
        ("seq".into(), Value::Int(seq)),
        ("repo".into(), Value::Text(did.into())),
        ("time".into(), Value::Text(time.into())),
        ("blobs".into(), Value::Array(vec![])),
        ("since".into(), since.map_or(Value::Null, Value::Text)),
        ("blocks".into(), Value::Bytes(it.car.clone())),
        ("commit".into(), Value::Link(it.cid)),
        ("rebase".into(), Value::Bool(false)),
        ("tooBig".into(), Value::Bool(false)),
    ];
    members.extend(prev.map(|prev| ("prevData".into(), Value::Link(prev))));
    message("#commit", members)
}

pub fn sync_event(seq: i64, time: &str, did: &str, rev: &str, commit: &Block) -> Vec<u8> {
    let car = file(commit.0, std::slice::from_ref(commit));
    let members = vec![
        ("did".into(), Value::Text(did.into())),
        ("rev".into(), Value::Text(rev.into())),
        ("seq".into(), Value::Int(seq)),
        ("time".into(), Value::Text(time.into())),
        ("blocks".into(), Value::Bytes(car)),
    ];
    message("#sync", members)
}
