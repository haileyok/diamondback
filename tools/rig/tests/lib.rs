//! What the rig's tests share: a store, whichever is built, and accounts in it, made with the real crates.
use cbor::{Cid, Codec, Value};
use curve::{Curve, SecretKey};
use repo::Write;
use std::sync::mpsc::channel;
use std::time::Duration;
use store::{Batch, Export, Gap, Position, ReadError, Reads, Store, SubmitError, Ticket};
use syntax::{Did, Tid};

/// An empty store. `build.py --real store` builds the tests against crates/store, and only here does it matter which it is. `switches` are the
/// model's (tools/rig/store/src/lib.rs). No test but those in model.rs may count on them.
#[cfg(not(real_store))]
pub fn open(switches: &str) -> Store {
    Store::with(switches).unwrap()
}

#[cfg(real_store)]
pub fn open(_switches: &str) -> Store {
    use std::sync::atomic::{AtomicU32, Ordering};
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let name = format!("store-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
    let folder = std::env::temp_dir().join(name);
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    Store::open(&folder, &store::Options::new()).unwrap()
}

pub fn batch() -> Batch {
    Batch { expect: vec![], accounts: vec![], commits: vec![], meta: vec![], deletions: vec![], events: vec![] }
}

pub fn row(owner: u32, key: &str, value: Option<&str>) -> (u32, Vec<u8>, Option<Vec<u8>>) {
    (owner, key.into(), value.map(|it| it.into()))
}

/// The least event that a store takes: a CBOR integer.
pub fn event(account: u32, time_ms: u64) -> store::Event {
    store::Event { account, bytes: vec![0x1b, 0, 0, 0, 0, 0, 0, 0, 0], seq_at: 1, time_ms }
}

pub fn wait(store: &Store, ticket: Ticket) {
    let (sender, receiver) = channel();
    store.when_durable(ticket, Box::new(move |result| sender.send(result.is_ok()).unwrap()));
    assert_eq!(receiver.recv_timeout(Duration::from_secs(10)), Ok(true));
}

pub fn events(store: &Store) -> Vec<(Position, Vec<u8>)> {
    let found = store.events_after(Position(0), 1 << 30, Reads::Wait).unwrap();
    assert!(found.gap == Gap::None);
    found.events.into_iter().map(|(position, bytes)| (position, bytes.to_vec())).collect()
}

/// Records with the same number are the same block.
pub fn record(n: u64) -> Vec<u8> {
    let mut out = Vec::new();
    let members = vec![("n".into(), Value::Int(n as i64)), ("$type".into(), Value::Text("a.b.c".into()))];
    cbor::encode(&cbor::map(members).unwrap(), &mut out);
    out
}

pub fn cid(bytes: &[u8]) -> Cid {
    Cid::of(Codec::DagCbor, bytes)
}

/// SplitMix64.
pub struct Random(pub u64);
impl Random {
    pub fn below(&mut self, most: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut it = self.0;
        it = (it ^ it >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        it = (it ^ it >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        (it ^ it >> 31) % most
    }
}

pub struct Account {
    pub number: u32,
    pub did: Did,
    pub key: SecretKey,
    /// Of its last commit. The next is 1024 later.
    pub rev: u64,
}

impl Account {
    /// Without a commit.
    pub fn new(store: &Store, name: &str) -> Account {
        let number = store.reserve_account();
        let did = Did::parse(&format!("did:plc:{name:a>24}")).unwrap();
        let mut batch = batch();
        batch.accounts.push((number, did.as_str().to_string()));
        store.submit(batch).unwrap();
        Account { number, did, key: SecretKey::from_bytes(Curve::K256, &[7; 32]).unwrap(), rev: 1 << 40 }
    }

    /// What these writes make of the repo, as a handler does it: with cached reads, and from the start with reads that wait if something is cold.
    pub fn apply(&self, store: &Store, writes: &dyn Fn() -> Vec<Write>, rev: u64) -> repo::Applied {
        for reads in [Reads::Cached, Reads::Wait] {
            let view = store.view(self.number, reads).unwrap();
            match repo::apply(self.number, &self.did, view.head().as_ref(), &view.blocks(), writes(), &self.key, Tid::from_u64(rev)) {
                Ok(applied) => return applied,
                Err(repo::RepoError::Tree(mst::MstError::Block(mst::BlockError::Cold, _))) if reads == Reads::Cached => {}
                Err(_) => panic!("apply"),
            }
        }
        panic!("cold, although it might wait")
    }

    /// One commit with its event, whose time is its rev.
    pub fn write(&mut self, store: &Store, writes: &dyn Fn() -> Vec<Write>) -> Result<(Ticket, repo::Applied), SubmitError> {
        self.rev += 1024;
        let applied = self.apply(store, writes, self.rev);
        let time = syntax::Datetime::parse("2026-12-18T00:00:00.000Z").unwrap();
        let mut batch = batch();
        batch.events.push(repo::commit_event(&self.did, &applied, &time, self.rev));
        batch.commits.push(applied.commit.clone());
        Ok((store.submit(batch)?, applied))
    }

    pub fn create(&mut self, store: &Store, key: &str, n: u64) -> (Ticket, repo::Applied) {
        self.write(store, &|| vec![Write::Create { key: key.into(), record: record(n) }]).unwrap()
    }
}

/// A CAR in small pieces, each asked for without waiting at first.
pub fn whole(mut export: Export) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let piece = match export.next(100, Reads::Cached) {
            Err(ReadError::Cold) => export.next(100, Reads::Wait).unwrap(),
            other => other.unwrap(),
        };
        match piece {
            Some(piece) => out.extend(piece),
            None => return out,
        }
    }
}

/// Every block of a CAR, whose digests the reader checks, and its roots.
pub fn blocks_of(file: &[u8]) -> (Vec<Cid>, Vec<(Cid, Vec<u8>)>) {
    let mut reader = car::Reader::new(file).unwrap();
    let roots = reader.roots().to_vec();
    let mut found = Vec::new();
    while let Some((cid, bytes)) = reader.next().unwrap() {
        found.push((cid, bytes.to_vec()));
    }
    (roots, found)
}
