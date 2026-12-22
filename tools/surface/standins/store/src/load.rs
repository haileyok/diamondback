//! The part of the interface for a repository that comes as a whole. What a real store writes into files is in memory here until the batch comes, and then this makes the changes
//! of an ordinary commit of it.

use crate::{Batch, Change, Head, Reads, Store, SubmitError, Ticket, Version, View};
use cbor::Cid;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, ErrorKind};
use std::sync::atomic::Ordering;

pub enum Refused {
    Store(SubmitError),
    Changed,
    Disk(io::Error),
}

impl From<io::Error> for Refused {
    fn from(error: io::Error) -> Refused {
        Refused::Disk(error)
    }
}

pub struct Old<'a> {
    pub key: &'a [u8],
    pub value: Vec<u8>,
    pub is_used: bool,
}

/// Where the first block of a base stands
const BEGIN: u64 = 315;

pub struct Load {
    store: Store,
    account: u32,
    head: Head,
    car: Vec<u8>,
    nodes: Vec<(Cid, Vec<u8>)>,
    records: Vec<Change>,
    kinds: BTreeMap<Vec<u8>, (Vec<u8>, BTreeSet<Vec<u8>>)>,
    is_whole: bool,
    /// When the top was begun, what the account had then, and what becomes of its rows
    top: Option<(Version, BTreeMap<Vec<u8>, Vec<u8>>, BTreeMap<Vec<u8>, Vec<u8>>, bool)>,
    uses: Option<(Vec<u8>, Vec<u8>)>,
}

impl Drop for Load {
    fn drop(&mut self) {
        self.store.inner.lock().unwrap().loading.remove(&self.account);
    }
}

fn misused() -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, "the parts of a repository in a wrong order")
}

impl Store {
    pub fn load(&self, account: u32, head: Head) -> Result<Load, Refused> {
        let mut inner = self.inner.lock().unwrap();
        if inner.not_yet {
            return Err(Refused::Store(SubmitError::NotYet));
        }
        if !inner.owners.contains_key(&account) || !inner.loading.insert(account) {
            return Err(Refused::Store(SubmitError::Conflict));
        }
        inner.loads += 1;
        drop(inner);
        let store = self.clone();
        Ok(Load { store, account, head, car: Vec::new(), nodes: Vec::new(), records: Vec::new(), kinds: BTreeMap::new(), is_whole: false, top: None, uses: None })
    }
}

impl Load {
    /// Whether the disk takes it, as a test says.
    fn check(&self) -> io::Result<()> {
        if self.store.inner.lock().unwrap().fails_loads.load(Ordering::Relaxed) { Err(io::Error::from(ErrorKind::StorageFull)) } else { Ok(()) }
    }

    pub fn begin(&self) -> u64 {
        BEGIN
    }

    pub fn end(&self) -> u64 {
        BEGIN + self.car.len() as u64
    }

    pub fn block(&mut self, cid: &Cid, bytes: &[u8]) -> io::Result<()> {
        self.check()?;
        assert!(self.records.is_empty() && !self.is_whole && Cid::of(cid.codec, bytes) == *cid);
        if self.car.is_empty() {
            assert!(*cid == self.head.commit, "the commit is the first block");
        } else {
            self.nodes.push((*cid, bytes.to_vec()));
        }
        car::write_block(cid, bytes, &mut self.car);
        Ok(())
    }

    pub fn record(&mut self, key: &[u8], cid: &Cid, bytes: &[u8]) -> io::Result<u64> {
        assert!(!self.records.iter().any(|record| record.record.as_ref().unwrap().0 == *cid), "a record is written once");
        assert!(Cid::of(cid.codec, bytes) == *cid);
        car::write_block(cid, bytes, &mut self.car);
        let at = self.end() - 36 - bytes.len() as u64;
        self.name(key, cid, bytes)?;
        Ok(at)
    }

    fn name(&mut self, key: &[u8], cid: &Cid, bytes: &[u8]) -> io::Result<()> {
        self.check()?;
        if self.is_whole || self.records.last().is_some_and(|last| last.key.as_slice() >= key) {
            return Err(misused());
        }
        self.records.push(Change { key: key.to_vec(), record: Some((*cid, bytes.to_vec())) });
        Ok(())
    }

    pub fn again(&mut self, key: &[u8], cid: &Cid, bytes: &[u8], at: u64) -> io::Result<()> {
        assert!(self.read(at, 36 + bytes.len())? == [&cid.to_bytes()[..], bytes].concat(), "it doesn't stand there");
        self.name(key, cid, bytes)
    }

    pub fn read(&self, at: u64, length: usize) -> io::Result<Vec<u8>> {
        let from = at.checked_sub(BEGIN).ok_or_else(misused)? as usize;
        Ok(self.car.get(from..from + length).ok_or_else(misused)?.to_vec())
    }

    pub fn begin_kind(&mut self, beginning: &[u8], value: &[u8]) -> io::Result<()> {
        self.kinds.insert(beginning.to_vec(), (value.to_vec(), BTreeSet::new()));
        Ok(())
    }

    pub fn row(&mut self, beginning: &[u8], rest: &[u8]) -> io::Result<()> {
        assert!(beginning.len() + rest.len() <= 1024);
        self.kinds.get_mut(beginning).ok_or_else(misused)?.1.insert(rest.to_vec());
        Ok(())
    }

    pub fn size(&self) -> u64 {
        self.length()
    }

    pub fn fences(&self) -> u64 {
        self.store.inner.lock().unwrap().fences
    }

    pub fn length(&self) -> u64 {
        let rows = self.kinds.iter().map(|(kind, (_, rests))| rests.iter().map(|rest| kind.len() + rest.len()).sum::<usize>()).sum::<usize>();
        self.end() + rows as u64
    }

    pub fn end_base(&mut self, _room: usize) -> io::Result<bool> {
        self.check()?;
        self.is_whole = true;
        Ok(true)
    }

    pub fn begin_rows(&mut self, uses: Option<(&[u8], &[u8])>) -> Result<View, Refused> {
        assert!(self.is_whole);
        self.uses = uses.map(|(about, kind)| (about.to_vec(), kind.to_vec()));
        let view = self.store.view_now(self.account, Reads::Wait).ok_or(Refused::Store(SubmitError::Conflict))?;
        self.top = Some((view.version(), view.data.meta.clone(), BTreeMap::new(), false));
        Ok(view)
    }

    pub fn rows(&mut self, _room: usize, change: &mut dyn FnMut(Old) -> Option<Vec<u8>>) -> io::Result<bool> {
        self.check()?;
        let (_, old, new, is_done) = self.top.as_mut().ok_or_else(misused)?;
        // The first time gives nothing yet, so that a caller has to come again.
        if !std::mem::replace(is_done, true) {
            return Ok(false);
        }
        for (key, value) in old.iter().filter(|(key, _)| !self.kinds.keys().any(|kind| key.starts_with(kind))) {
            let is_used = self.uses.as_ref().is_some_and(|(about, kind)| {
                key.strip_prefix(about.as_slice()).is_some_and(|rest| self.kinds[kind].1.iter().any(|row| row.starts_with(&[rest, b"\0"].concat())))
            });
            if let Some(value) = change(Old { key, value: value.clone(), is_used }) {
                new.insert(key.clone(), value);
            }
        }
        for (kind, (value, rests)) in &self.kinds {
            new.extend(rests.iter().map(|rest| ([&kind[..], rest].concat(), value.clone())));
        }
        Ok(true)
    }

    pub fn settle(&mut self) -> io::Result<()> {
        self.check()
    }

    pub fn submit(&mut self, batch: Batch, watched: &[&[u8]]) -> Result<Ticket, Refused> {
        let Some((version, old, new, true)) = &self.top else { return Err(misused().into()) };
        let mut whole = batch;
        let [commit] = whole.commits.as_mut_slice() else { return Err(Refused::Store(SubmitError::Malformed)) };
        assert!(commit.account == self.account && commit.cid == self.head.commit && commit.changes.is_empty() && commit.new_nodes.is_empty());
        self.store.standin_before();
        {
            let inner = self.store.inner.lock().unwrap();
            if let Some(owner) = inner.owners.get(&self.account) {
                if owner.touched.iter().any(|(key, at)| *at > version.0 && watched.iter().any(|beginning| key.starts_with(beginning))) {
                    return Err(Refused::Changed);
                }
                commit.new_nodes = self.nodes.clone();
                let keys: BTreeSet<&Vec<u8>> = self.records.iter().map(|record| &record.key).collect();
                let gone = owner.records.keys().filter(|key| !keys.contains(key));
                commit.changes = gone.map(|key| Change { key: key.clone(), record: None }).collect();
                commit.changes.extend(self.records.iter().cloned());
            }
        }
        // Only what became another one: the others may have changed since.
        let mut rows: Vec<_> = old.keys().filter(|key| !new.contains_key(*key)).map(|key| (self.account, key.clone(), None)).collect();
        rows.extend(new.iter().filter(|(key, value)| old.get(*key) != Some(value)).map(|(key, value)| (self.account, key.clone(), Some(value.clone()))));
        rows.append(&mut whole.meta);
        whole.meta = rows;
        self.store.submit(whole).map_err(Refused::Store)
    }
}
