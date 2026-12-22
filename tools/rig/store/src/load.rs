//! A repository that comes as a whole. The real store writes it into files of the account's own. Here it is in memory until its batch comes, which is then an ordinary
//! commit that changes all.

use crate::owner::Owner;
use crate::sync::Shared;
use crate::{Batch, Change, Head, LONGEST_KEY, Reads, Store, SubmitError, Ticket, Version, View};
use cbor::{Cid, Codec};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, ErrorKind};
use std::sync::Arc;

pub enum Refused {
    Store(SubmitError),
    /// A row that the caller watches isn't as it was at `begin_rows`.
    Changed,
    Disk(io::Error),
}

impl From<io::Error> for Refused {
    fn from(error: io::Error) -> Refused {
        Refused::Disk(error)
    }
}

impl From<SubmitError> for Refused {
    fn from(error: SubmitError) -> Refused {
        Refused::Store(error)
    }
}

/// A row that the account has. `is_used`: one of the new rows names what this one is about.
pub struct Old<'a> {
    pub key: &'a [u8],
    pub value: Vec<u8>,
    pub is_used: bool,
}

/// Rows that differ only in their keys
struct Kind {
    value: Vec<u8>,
    rests: BTreeSet<Vec<u8>>,
}

struct Rows {
    /// The account when they were begun
    owner: Arc<Owner>,
    version: Version,
    new: BTreeMap<Vec<u8>, Vec<u8>>,
    is_whole: bool,
}

pub struct Load {
    shared: Arc<Shared>,
    account: u32,
    head: Head,
    /// Each block as in a CAR
    car: Vec<u8>,
    nodes: Vec<(Cid, Vec<u8>)>,
    records: Vec<Change>,
    kinds: BTreeMap<Vec<u8>, Kind>,
    is_whole: bool,
    rows: Option<Rows>,
    uses: Option<(Vec<u8>, Vec<u8>)>,
}

impl Drop for Load {
    fn drop(&mut self) {
        self.shared.state.lock().unwrap().loading.remove(&self.account);
    }
}

fn misused() -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, "the parts of a repository in a wrong order")
}

impl Store {
    /// One at a time for each account.
    pub fn load(&self, account: u32, head: Head) -> Result<Load, Refused> {
        let mut state = self.shared.state.lock().unwrap();
        if state.is_closed {
            return Err(SubmitError::Closed.into());
        }
        if self.shared.dice.conflict() || !state.contents.owners.contains_key(&account) || !state.loading.insert(account) {
            return Err(SubmitError::Conflict.into());
        }
        let shared = self.shared.clone();
        Ok(Load { shared, account, head, car: Vec::new(), nodes: Vec::new(), records: Vec::new(), kinds: BTreeMap::new(), is_whole: false, rows: None, uses: None })
    }
}

impl Load {
    pub fn begin(&self) -> u64 {
        0
    }

    pub fn end(&self) -> u64 {
        self.car.len() as u64
    }

    /// The commit, and then the nodes
    pub fn block(&mut self, cid: &Cid, bytes: &[u8]) -> io::Result<()> {
        if !self.records.is_empty() || self.is_whole || self.car.is_empty() && *cid != self.head.commit {
            return Err(misused());
        }
        if !self.car.is_empty() {
            self.nodes.push((*cid, bytes.to_vec()));
        }
        self.add(cid, bytes)
    }

    fn add(&mut self, cid: &Cid, bytes: &[u8]) -> io::Result<()> {
        if Cid::of(Codec::DagCbor, bytes) != *cid {
            eprintln!("TEST STORE: the block {} has another digest", cid.to_text());
            return Err(misused());
        }
        car::write_block(cid, bytes, &mut self.car);
        Ok(())
    }

    /// The next record. Gives where it stands.
    pub fn record(&mut self, key: &[u8], cid: &Cid, bytes: &[u8]) -> io::Result<u64> {
        if self.car.is_empty() {
            return Err(misused());
        }
        self.add(cid, bytes)?;
        self.name(key, cid, bytes)?;
        Ok(self.end() - 36 - bytes.len() as u64)
    }

    /// The next record, whose block stands there already.
    pub fn again(&mut self, key: &[u8], cid: &Cid, bytes: &[u8], at: u64) -> io::Result<()> {
        if self.read(at, 36 + bytes.len())? != [&cid.to_bytes()[..], bytes].concat() {
            return Err(misused());
        }
        self.name(key, cid, bytes)
    }

    fn name(&mut self, key: &[u8], cid: &Cid, bytes: &[u8]) -> io::Result<()> {
        if self.is_whole || self.records.last().is_some_and(|last| last.key.as_slice() >= key) {
            return Err(misused());
        }
        self.records.push(Change { key: key.to_vec(), record: Some((*cid, bytes.to_vec())) });
        Ok(())
    }

    pub fn read(&self, at: u64, length: usize) -> io::Result<Vec<u8>> {
        Ok(self.car.get(at as usize..at as usize + length).ok_or_else(misused)?.to_vec())
    }

    pub fn begin_kind(&mut self, beginning: &[u8], value: &[u8]) -> io::Result<()> {
        if self.kinds.keys().any(|other| other.starts_with(beginning) || beginning.starts_with(other)) {
            return Err(misused());
        }
        self.kinds.insert(beginning.to_vec(), Kind { value: value.to_vec(), rests: BTreeSet::new() });
        Ok(())
    }

    pub fn row(&mut self, beginning: &[u8], rest: &[u8]) -> io::Result<()> {
        let kind = self.kinds.get_mut(beginning).ok_or_else(misused)?;
        if beginning.len() + rest.len() > LONGEST_KEY {
            return Err(misused());
        }
        kind.rests.insert(rest.to_vec());
        Ok(())
    }

    pub fn size(&self) -> u64 {
        self.length()
    }

    pub fn length(&self) -> u64 {
        self.end()
    }

    pub fn fences(&self) -> u64 {
        0
    }

    pub fn end_base(&mut self, _room: usize) -> io::Result<bool> {
        self.is_whole = true;
        Ok(true)
    }

    pub fn begin_rows(&mut self, uses: Option<(&[u8], &[u8])>) -> Result<View, Refused> {
        if !self.is_whole {
            return Err(misused().into());
        }
        self.uses = uses.map(|(about, kind)| (about.to_vec(), kind.to_vec()));
        let state = self.shared.state.lock().unwrap();
        let owner = state.contents.owners.get(&self.account).ok_or(SubmitError::Conflict)?.clone();
        let version = Version(state.end);
        self.rows = Some(Rows { owner: owner.clone(), version, new: BTreeMap::new(), is_whole: false });
        Ok(View::new(owner, version, Reads::Wait, self.shared.dice.clone()))
    }

    /// Asks for each row that the account has what becomes of it. Those of the kinds that come with the repository all go.
    pub fn rows(&mut self, _room: usize, change: &mut dyn FnMut(Old) -> Option<Vec<u8>>) -> io::Result<bool> {
        let rows = self.rows.as_mut().ok_or_else(misused)?;
        for (key, value) in rows.owner.rows.iter().filter(|(key, _)| !self.kinds.keys().any(|kind| key.starts_with(kind))) {
            let is_used = self.uses.as_ref().is_some_and(|(about, kind)| {
                key.strip_prefix(about.as_slice()).is_some_and(|rest| self.kinds[kind].rests.iter().any(|row| row.starts_with(&[rest, b"\0"].concat())))
            });
            if let Some(value) = change(Old { key, value: value.clone(), is_used }) {
                rows.new.insert(key.clone(), value);
            }
        }
        for (beginning, kind) in &self.kinds {
            rows.new.extend(kind.rests.iter().map(|rest| ([&beginning[..], rest].concat(), kind.value.clone())));
        }
        rows.is_whole = true;
        Ok(true)
    }

    pub fn settle(&mut self) -> io::Result<()> {
        Ok(())
    }

    /// The batch has the commit, without its changes and nodes, and what else happens at that moment.
    pub fn submit(&mut self, batch: Batch, watched: &[&[u8]]) -> Result<Ticket, Refused> {
        let Some(rows @ Rows { is_whole: true, .. }) = &self.rows else { return Err(misused().into()) };
        let (account, records, nodes) = (self.account, &self.records, &self.nodes);
        self.shared.submit(batch, usize::MAX, |contents, batch| {
            let [commit] = batch.commits.as_mut_slice() else { return Err(SubmitError::Malformed.into()) };
            if commit.account != account || commit.cid != self.head.commit || !commit.changes.is_empty() || !commit.new_nodes.is_empty() {
                return Err(SubmitError::Malformed.into());
            }
            let owner = contents.owners.get(&account).ok_or(SubmitError::Conflict)?;
            if owner.written.iter().any(|(key, at)| *at > rows.version.0 && watched.iter().any(|beginning| key.starts_with(beginning))) {
                return Err(Refused::Changed);
            }
            commit.new_nodes = nodes.clone();
            let keys: BTreeSet<&Vec<u8>> = records.iter().map(|record| &record.key).collect();
            commit.changes = owner.records.keys().filter(|key| !keys.contains(key)).map(|key| Change { key: key.clone(), record: None }).collect();
            commit.changes.extend(records.iter().cloned());
            // Only what became another one: the others may have changed since.
            let (old, new) = (&rows.owner.rows, &rows.new);
            let mut meta: Vec<_> = old.keys().filter(|key| !new.contains_key(*key)).map(|key| (account, key.clone(), None)).collect();
            meta.extend(new.iter().filter(|(key, value)| old.get(*key) != Some(value)).map(|(key, value)| (account, key.clone(), Some(value.clone()))));
            meta.append(&mut batch.meta);
            batch.meta = meta;
            Ok(())
        })
    }
}
