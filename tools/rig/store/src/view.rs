//! One owner in one state. A view shares that state, which nothing changes any more, so it keeps it whatever comes.

use crate::dice::Dice;
use crate::owner::Owner;
use crate::{Head, Listed, ReadError, Reads, Record, Version};
use cbor::Cid;
use mst::{BlockError, Blocks};
use std::sync::Arc;
use syntax::Tid;

pub struct View {
    owner: Arc<Owner>,
    version: Version,
    reads: Reads,
    dice: Arc<Dice>,
}

impl View {
    pub(crate) fn new(owner: Arc<Owner>, version: Version, reads: Reads, dice: Arc<Dice>) -> View {
        View { owner, version, reads, dice }
    }

    pub fn size(&self) -> Result<u64, ReadError> {
        self.dice.read(self.reads)?;
        let blocks = self.owner.blocks.iter().map(|block| block.bytes.len() + 80).sum::<usize>();
        let rows = self.owner.rows.iter().map(|(key, value)| key.len() + value.len() + 32).sum::<usize>();
        Ok((blocks + rows) as u64)
    }

    /// It has no files.
    pub fn fences(&self) -> Result<u64, ReadError> {
        self.dice.read(self.reads)?;
        Ok(0)
    }

    pub fn version(&self) -> Version {
        self.version
    }

    pub fn head(&self) -> Option<Head> {
        self.owner.head.map(|(commit, rev, data)| Head { commit, rev, data })
    }

    fn found(&self, record: &(Cid, Tid)) -> Record {
        let block = self.owner.block(&record.0).expect("a commit keeps the blocks of its records");
        Record { cid: record.0, rev: record.1, bytes: block.bytes.to_vec() }
    }

    pub fn records(&self, keys: &[&[u8]], bytes: usize) -> Result<Vec<Option<Record>>, ReadError> {
        let (mut records, mut size) = (Vec::new(), 0);
        for key in keys {
            let record = self.record(key)?;
            size += record.as_ref().map_or(0, |record| record.bytes.len());
            if size > bytes && !records.is_empty() {
                break;
            }
            records.push(record);
        }
        Ok(records)
    }

    pub fn record(&self, key: &[u8]) -> Result<Option<Record>, ReadError> {
        self.dice.read(self.reads)?;
        Ok(self.owner.records.get(key).map(|record| self.found(record)))
    }

    /// `after` is a whole key, and not in the answer. With `reverse`, "after" means below it. It ends with the record with which there are `limit`
    /// of them, or with which they have `bytes` bytes together.
    pub fn list(
        &self,
        prefix: &[u8],
        after: Option<&[u8]>,
        limit: usize,
        bytes: usize,
        reverse: bool,
    ) -> Result<Listed, ReadError> {
        self.dice.read(self.reads)?;
        let mut keys: Vec<&Vec<u8>> = self.owner.records.keys().filter(|key| key.starts_with(prefix)).collect();
        if reverse {
            keys.reverse();
        }
        keys.retain(|key| after.is_none_or(|after| if reverse { key.as_slice() < after } else { key.as_slice() > after }));
        let mut listed = Listed { records: Vec::new(), is_full: limit == 0 };
        let mut left = bytes;
        for key in keys {
            if listed.is_full {
                break;
            }
            let record = self.found(&self.owner.records[key]);
            left = left.saturating_sub(record.bytes.len());
            listed.records.push((key.clone(), record));
            listed.is_full = left == 0 || listed.records.len() == limit;
        }
        Ok(listed)
    }

    pub fn has_block(&self, cid: &Cid) -> Result<bool, ReadError> {
        self.dice.read(self.reads)?;
        Ok(self.owner.block(cid).is_some())
    }

    pub fn block(&self, cid: &Cid) -> Result<Option<Vec<u8>>, ReadError> {
        self.dice.read(self.reads)?;
        Ok(self.owner.block(cid).map(|block| block.bytes.to_vec()))
    }

    pub fn blocks(&self) -> ViewBlocks<'_> {
        ViewBlocks(self)
    }

    /// For a walk that goes through all of the tree.
    pub fn nodes(&self) -> Nodes {
        Nodes(View { owner: self.owner.clone(), version: self.version, reads: self.reads, dice: self.dice.clone() })
    }

    /// The commit first, without what came at `since` or before it. Without a commit there is nothing, not even a header.
    pub fn export(&self, since: Option<Tid>) -> Export {
        Export { owner: self.owner.clone(), since, at: 0, dice: self.dice.clone() }
    }

    pub fn meta(&self, key: &[u8]) -> Result<Option<Vec<u8>>, ReadError> {
        self.dice.read(self.reads)?;
        Ok(self.owner.rows.get(key).cloned())
    }

    pub fn scan_meta(&self, prefix: &[u8], after: Option<&[u8]>, limit: usize) -> Result<Vec<(Vec<u8>, Vec<u8>)>, ReadError> {
        self.dice.read(self.reads)?;
        let under = self.owner.rows.iter().filter(|(key, _)| key.starts_with(prefix));
        let behind = under.filter(|(key, _)| after.is_none_or(|after| key.as_slice() > after));
        Ok(behind.take(limit).map(|(key, value)| (key.clone(), value.clone())).collect())
    }

    pub fn scan_rows(&self, prefix: &[u8], after: Option<&[u8]>, limit: usize, bytes: usize, reverse: bool) -> Result<(Vec<(Vec<u8>, Vec<u8>)>, bool), ReadError> {
        self.dice.read(self.reads)?;
        let mut under: Vec<(Vec<u8>, Vec<u8>)> = self.owner.rows.iter().filter(|(key, _)| key.starts_with(prefix)).map(|(key, value)| (key.clone(), value.clone())).collect();
        if reverse {
            under.reverse();
        }
        under.retain(|(key, _)| after.is_none_or(|after| if reverse { key.as_slice() < after } else { key.as_slice() > after }));
        let (mut rows, mut left) = (Vec::new(), bytes);
        for row in under {
            if rows.len() >= limit {
                break;
            }
            left = left.saturating_sub(row.1.len());
            rows.push(row);
            if left == 0 {
                return Ok((rows, true));
            }
        }
        let is_full = rows.len() >= limit;
        Ok((rows, is_full))
    }
}

pub struct ViewBlocks<'a>(&'a View);

impl Blocks for ViewBlocks<'_> {
    fn get(&self, cid: &Cid) -> Result<Vec<u8>, BlockError> {
        match self.0.block(cid) {
            Ok(Some(bytes)) => Ok(bytes),
            Ok(None) => Err(BlockError::Missing),
            Err(ReadError::Cold) => Err(BlockError::Cold),
            Err(ReadError::Failed) => Err(BlockError::Failed),
        }
    }
}

/// It has the state of its time, and may be `Cold` as any other read.
pub struct Nodes(View);

impl Nodes {
    pub fn view(&self) -> &View {
        &self.0
    }
}

impl Blocks for Nodes {
    fn get(&self, cid: &Cid) -> Result<Vec<u8>, BlockError> {
        self.0.blocks().get(cid)
    }
}

pub struct Export {
    owner: Arc<Owner>,
    since: Option<Tid>,
    at: usize,
    dice: Arc<Dice>,
}

impl Export {
    /// About `room` bytes of a CAR, and at least a block. After Cold it goes on where it was.
    pub fn next(&mut self, room: usize, reads: Reads) -> Result<Option<Vec<u8>>, ReadError> {
        self.dice.read(reads)?;
        let mut out = Vec::new();
        if self.at == 0
            && let Some(head) = self.owner.head
        {
            car::write_header(&head.0, &mut out);
        }
        let mut any = false;
        while self.at < self.owner.blocks.len() && (!any || out.len() < room) {
            let block = &self.owner.blocks[self.at];
            if self.since.is_none_or(|since| block.rev > since) {
                car::write_block(&block.cid, &block.bytes, &mut out);
                any = true;
            }
            self.at += 1;
        }
        Ok(if out.is_empty() { None } else { Some(out) })
    }

    /// All of it is the owner's.
    pub fn held(&self) -> usize {
        0
    }
}
