//! Random batches for a store, and what comes of them: a `World` is the model's state after each batch, with all that is needed to make more.

use crate::model::{Event, Expected, LONGEST_KEY, Owner, State, dag_cbor, node_of};
use crate::sim::{Random, Sim};
use cbor::{Cid, Codec, Value};
use mst::{Blocks, Tree};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use store::view::View;
use store::{Batch, Change, Commit, Engine, Reads, SubmitError};
use syntax::Tid;

/// What kind of batches there are.
#[derive(Clone, Copy, Debug)]
pub struct Taste {
    /// Digests that nobody found but we wrote: many begin with the same 8 bytes. Not for a store that copies blocks, as that checks them.
    pub crafted: bool,
    /// About how long a long record is.
    pub record: usize,
    pub accounts: usize,
    /// How many keys an account uses.
    pub keys: usize,
}

/// A batch, and the rows that must be as some view saw them.
pub struct Plan {
    pub batch: Batch,
    pub expect: Vec<Expected>,
}

/// Two views of one state, and which it is. Only the second one may wait for the disk.
pub struct Seen {
    pub cached: View<Sim>,
    pub patient: View<Sim>,
    pub owner: u32,
    /// After how many batches they were made.
    pub batches: usize,
}

#[derive(Clone)]
pub struct World {
    pub taste: Taste,
    /// The state after each number of batches.
    pub history: Vec<Arc<State>>,
    pub events: Vec<Event>,
    pub dids: BTreeSet<String>,
    /// Every block that an account ever had, or that a batch wanted to give it.
    pub blocks: BTreeMap<u32, Vec<Cid>>,
    /// Numbers that the store gave and nobody has used.
    pub reserved: Vec<u32>,
    /// The highest number that this process of the store gave.
    pub highest: u32,
    rev: u64,
}

/// What `World::repository` makes. The commit has no changes and no nodes.
pub struct Repository {
    pub commit: Commit,
    pub nodes: Vec<(Cid, Vec<u8>)>,
    pub records: BTreeMap<Vec<u8>, (Cid, Vec<u8>)>,
}

/// The parts of a commit that an event has in its CAR.
type Section = (Cid, Vec<u8>);

impl World {
    pub fn new(taste: Taste) -> World {
        World {
            taste,
            history: vec![Arc::new(State::new())],
            events: Vec::new(),
            dids: BTreeSet::new(),
            blocks: BTreeMap::new(),
            reserved: Vec::new(),
            highest: 0,
            rev: 1 << 40,
        }
    }

    pub fn state(&self) -> &State {
        self.history.last().unwrap()
    }

    /// After a crash, of which only this many batches are left.
    pub fn go_back(&mut self, batches: usize) {
        self.history.truncate(batches + 1);
        self.events.truncate(self.state().events);
        self.reserved.clear();
        self.highest = 0;
    }

    /// Notes a batch that the store took.
    pub fn took(&mut self, batch: &Batch) {
        let next = self.state().after(batch);
        for event in &batch.events {
            let bytes = Arc::new(event.bytes.clone());
            self.events.push(Event { account: event.account, time_ms: event.time_ms, bytes, seq_at: event.seq_at, position: None });
        }
        self.reserved.retain(|number| batch.accounts.iter().all(|new| new.0 != *number));
        self.history.push(Arc::new(next));
    }

    /// All but the server's own.
    pub fn accounts(&self) -> Vec<u32> {
        self.state().owners.keys().copied().filter(|number| *number != 0).collect()
    }

    // ---- Making batches

    fn record(&self, owner: &Owner, random: &mut Random) -> (Cid, Vec<u8>) {
        // Few different ones, so that they come back, also under other keys and in other accounts.
        let different = if random.one_in(3) { 6 } else { 5000 };
        let mut own = Random::new(random.below(different) as u64);
        let length = match own.below(20) {
            0 => own.below(3),
            1..=16 => own.below(200),
            _ => own.below(self.taste.record + 1),
        };
        let bytes = own.bytes(length);
        if self.taste.crafted && own.one_in(3) {
            let mut digest = [7; 32];
            digest[8..].copy_from_slice(&own.bytes(24));
            if own.one_in(4) {
                // Not only the first 8 bytes. An export counts on 16 that differ.
                digest[8..11].fill(9);
            }
            return (Cid { codec: Codec::DagCbor, digest }, bytes);
        }
        if random.one_in(40)
            && let Some(head) = owner.head
        {
            // A record that is a node of the same tree too, mostly the root.
            let mut cid = head.data;
            while random.one_in(3) {
                let (_, below) = node_of(&owner.blocks[&cid.to_bytes()].bytes).expect("a node");
                if below.is_empty() {
                    break;
                }
                cid = *random.pick(&below);
            }
            return (cid, owner.blocks[&cid.to_bytes()].bytes.to_vec());
        }
        (dag_cbor(&bytes), bytes)
    }

    fn key(&self, random: &mut Random) -> Vec<u8> {
        let n = random.below(self.taste.keys);
        match n % 7 {
            0 => format!("app.long.name{}/{n}", "x".repeat(n % 100)).into_bytes(),
            1 => format!("a.b/{n}").into_bytes(),
            _ => format!("app.bsky.feed.post/3k{n:06}").into_bytes(),
        }
    }

    /// A commit on what `owner` has. The nodes that it changes are read from `blocks`. `before`: what it had once, for a commit that brings that back.
    fn commit(&mut self, account: u32, owner: &Owner, before: Option<&Owner>, blocks: &impl Blocks, random: &mut Random) -> Commit {
        let mut tree = owner.head.map_or_else(Tree::empty, |head| Tree::open(head.data));
        let count = match random.below(12) {
            0 => 0,
            1 => 30,
            _ => 1 + random.below(4),
        };
        let mut changes: BTreeMap<Vec<u8>, Option<(Cid, Vec<u8>)>> = BTreeMap::new();
        for _ in 0..count {
            let there: Vec<&Vec<u8>> = owner.records.keys().collect();
            let known = if there.is_empty() { None } else { Some(random.pick(&there).to_vec()) };
            let (key, record) = match (random.below(10), known) {
                (0..=2, Some(key)) => (key, None),
                // Written again as it is.
                (3, Some(key)) => {
                    let stored = &owner.records[&key];
                    let record = (stored.cid, stored.bytes.to_vec());
                    (key, Some(record))
                }
                (4, Some(key)) => (key, Some(self.record(owner, random))),
                (5, _) => (self.key(random), None),
                // What another key has.
                (6, Some(other)) => {
                    let stored = &owner.records[&other];
                    (self.key(random), Some((stored.cid, stored.bytes.to_vec())))
                }
                _ => (self.key(random), Some(self.record(owner, random))),
            };
            changes.insert(key, record);
        }
        if random.one_in(40) {
            // Everything goes.
            changes = owner.records.keys().map(|key| (key.clone(), None)).collect();
        }
        if let Some(before) = before {
            // So nodes come back that were gone, and those that were records meanwhile.
            changes = owner.records.keys().filter(|key| !before.records.contains_key(*key)).map(|key| (key.clone(), None)).collect();
            let others = before.records.iter().filter(|(key, stored)| owner.records.get(*key).is_none_or(|now| now.cid != stored.cid));
            changes.extend(others.map(|(key, stored)| (key.clone(), Some((stored.cid, stored.bytes.to_vec())))));
        }
        for (key, record) in &changes {
            match record {
                Some((cid, _)) => drop(tree.put(blocks, key, *cid).unwrap_or_else(|_| panic!("a tree that can't be read"))),
                None => drop(tree.remove(blocks, key).unwrap_or_else(|_| panic!("a tree that can't be read"))),
            }
        }
        let mut new_nodes = Vec::new();
        let data = tree.finish(&mut new_nodes);
        let (mut cid, rev, commit_block) = self.sign(owner, data, random);
        if self.taste.crafted && random.one_in(3) {
            // Like a node, or like the records that were made up.
            cid.digest[..8].copy_from_slice(random.pick(&[&[7; 8], &data.digest[..8]]));
        }
        let mut changes: Vec<Change> = changes.into_iter().map(|(key, record)| Change { key, record }).collect();
        for i in 1..changes.len() {
            // In any order.
            changes.swap(i, random.below(i + 1));
        }
        let ever = self.blocks.entry(account).or_default();
        ever.push(cid);
        ever.extend(new_nodes.iter().map(|node| node.0));
        ever.extend(changes.iter().filter_map(|change| change.record.as_ref().map(|record| record.0)));
        Commit { account, cid, prev: owner.head.map(|head| head.commit), rev, data, commit_block, changes, new_nodes }
    }

    /// A whole repository for an account, as somebody might bring it: its commit, the nodes in the order in which a walk finds them, and the records by their keys. Some of it the
    /// account may have already.
    pub fn repository(&mut self, account: u32, random: &mut Random) -> Repository {
        let owner = self.state().owners[&account].clone();
        let mut records: BTreeMap<Vec<u8>, (Cid, Vec<u8>)> = BTreeMap::new();
        if random.one_in(2) {
            records = owner.records.iter().filter(|_| !random.one_in(3)).map(|(key, it)| (key.clone(), (it.cid, it.bytes.to_vec()))).collect();
        }
        for _ in 0..random.below(*random.clone().pick(&[1, 5, 60, 300])) {
            let key = self.key(random);
            let record = match records.values().next() {
                Some(one) if random.one_in(6) => one.clone(),
                _ => self.record(&owner, random),
            };
            records.insert(key, record);
        }
        let mut tree = Tree::empty();
        for (key, (cid, _)) in &records {
            tree.put(&&*owner, key, *cid).ok().expect("a key");
        }
        let mut nodes = Vec::new();
        let data = tree.finish(&mut nodes);
        let nodes: BTreeMap<[u8; 36], Vec<u8>> = nodes.into_iter().map(|(cid, bytes)| (cid.to_bytes(), bytes)).collect();
        let (mut in_order, mut ahead) = (Vec::new(), vec![data]);
        while let Some(cid) = ahead.pop() {
            let bytes = nodes[&cid.to_bytes()].clone();
            let (_, mut below) = crate::model::node_of(&bytes).expect("a node");
            below.reverse();
            ahead.extend(below);
            in_order.push((cid, bytes));
        }
        let (cid, rev, commit_block) = self.sign(&owner, data, random);
        let ever = self.blocks.entry(account).or_default();
        ever.push(cid);
        ever.extend(in_order.iter().map(|node| node.0));
        ever.extend(records.values().map(|record| record.0));
        let commit = Commit { account, cid, prev: owner.head.map(|head| head.commit), rev, data, commit_block, changes: Vec::new(), new_nodes: Vec::new() };
        Repository { commit, nodes: in_order, records }
    }

    fn sign(&mut self, owner: &Owner, data: Cid, random: &mut Random) -> (Cid, Tid, Vec<u8>) {
        self.rev += 1 + random.below(3) as u64;
        let rev = Tid::from_u64(self.rev);
        let entries = vec![
            ("did".to_string(), Value::Text(owner.did.clone())),
            ("rev".to_string(), Value::Text(rev.to_text())),
            ("sig".to_string(), Value::Bytes(random.bytes(64))),
            ("data".to_string(), Value::Link(data)),
            ("version".to_string(), Value::Int(3)),
        ];
        let mut commit_block = Vec::new();
        cbor::encode(&cbor::map(entries).unwrap(), &mut commit_block);
        (dag_cbor(&commit_block), rev, commit_block)
    }

    /// An event about a commit, as the firehose has it: with its blocks in a CAR, or some of them, or changed ones.
    fn commit_event(&self, commit: &Commit, time_ms: u64, random: &mut Random) -> store::Event {
        let mut sections: Vec<Section> = vec![(commit.cid, commit.commit_block.clone())];
        sections.extend(commit.new_nodes.iter().cloned());
        sections.extend(commit.changes.iter().filter_map(|change| change.record.clone()));
        match random.below(10) {
            0 => sections.retain(|_| random.one_in(2)),
            1 => {
                // Its CID stands there, and it's another block.
                let which = random.below(sections.len());
                let bytes = &mut sections[which].1;
                if bytes.is_empty() {
                    bytes.push(1);
                } else {
                    let at = random.below(bytes.len());
                    bytes[at] ^= 1;
                }
            }
            2 => sections.push((dag_cbor(b"more"), b"more".to_vec())),
            _ => {}
        }
        let mut car = Vec::new();
        car::write_header(&commit.cid, &mut car);
        for (cid, bytes) in &sections {
            car::write_block(cid, bytes, &mut car);
        }
        let mark = 0x0123_4567_89ab_cdef;
        let body = vec![
            ("ops".to_string(), Value::Array(Vec::new())),
            ("seq".to_string(), Value::Int(mark)),
            ("blocks".to_string(), Value::Bytes(car)),
            ("tooBig".to_string(), Value::Bool(false)),
        ];
        let mut bytes = Vec::new();
        cbor::encode(&cbor::map(vec![("op".to_string(), Value::Int(1)), ("t".to_string(), Value::Text("#commit".to_string()))]).unwrap(), &mut bytes);
        cbor::encode(&cbor::map(body).unwrap(), &mut bytes);
        let place = bytes.windows(8).position(|it| it == mark.to_be_bytes()).unwrap();
        let mut seq_at = place;
        if random.one_in(6) {
            // A block may have 0x1b in it, and here the position is written over that. What the store keeps of the block mustn't change with it.
            let inside: Vec<usize> = (place + 8..bytes.len().saturating_sub(8)).filter(|at| bytes[at - 1] == 0x1b).collect();
            if !inside.is_empty() {
                seq_at = *random.pick(&inside);
            }
        }
        store::Event { account: commit.account, bytes, seq_at, time_ms }
    }

    pub fn any_event(&self, account: u32, time_ms: u64, random: &mut Random) -> store::Event {
        let before = random.below(40);
        let mut bytes = random.bytes(before);
        bytes.push(0x1b);
        let seq_at = bytes.len();
        let length = 8 + if random.one_in(4) { random.below(3000) } else { random.below(60) };
        bytes.extend(random.bytes(length));
        // It may be so short that another one is the same but for its position. Then nobody could say which of the two a consumer was given.
        let is_same = |it: &Event| it.seq_at == seq_at && it.bytes.len() == bytes.len() && it.bytes[..seq_at] == bytes[..seq_at] && it.bytes[seq_at + 8..] == bytes[seq_at + 8..];
        if self.events.iter().any(is_same) {
            bytes.extend(random.bytes(16));
        }
        store::Event { account, bytes, seq_at, time_ms }
    }

    pub fn row(&self, owner: u32, random: &mut Random) -> (u32, Vec<u8>, Option<Vec<u8>>) {
        let key = format!("{}/{}", random.pick(&["handle", "h", "session", "token"]), random.below(12)).into_bytes();
        let value = match random.below(8) {
            0 | 1 => None,
            2 => Some(Vec::new()),
            3 => Some(random.bytes(700)),
            _ => {
                let length = random.below(60);
                Some(random.bytes(length))
            }
        };
        (owner, key, value)
    }

    /// The next batch. `seen`: views of this store, for `expect`. Most have no faults, and `State::faults` says which.
    pub fn plan(&mut self, store: &Engine<Sim>, seen: &[Seen], now_ms: u64, random: &mut Random) -> Plan {
        let mut plan = Plan { batch: Batch::empty(), expect: Vec::new() };
        let batch = &mut plan.batch;
        let time = |random: &mut Random| now_ms + random.below(20) as u64 - 10;
        let state = self.history.last().unwrap().clone();
        let accounts = self.accounts();
        let deleted = (accounts.len() > 1 && random.one_in(12)).then(|| *random.pick(&accounts));

        if accounts.is_empty() || (accounts.len() < self.taste.accounts && random.one_in(4)) {
            let number = self.reserve(store, random);
            // The DID of somebody who is gone, or a new one.
            let free: Vec<&String> = self.dids.iter().filter(|did| state.account(did).is_none()).collect();
            let did = if !free.is_empty() && random.one_in(2) { random.pick(&free).to_string() } else { format!("did:plc:{:016x}", random.next()) };
            self.dids.insert(did.clone());
            batch.accounts.push((number, did.clone()));
            batch.events.push(self.any_event(number, time(random), random));
            batch.meta.push(self.row(number, random));
            if random.one_in(2) {
                let owner = Owner { did, ..Owner::default() };
                let commit = self.commit(number, &owner, None, &&owner, random);
                batch.events.push(self.commit_event(&commit, time(random), random));
                batch.commits.push(commit);
            }
        }
        for _ in 0..random.below(3) {
            if accounts.is_empty() {
                break;
            }
            let number = *random.pick(&accounts);
            if deleted == Some(number) || batch.commits.iter().any(|commit| commit.account == number) {
                continue;
            }
            let owner = &state.owners[&number];
            // Its nodes come from the store, or from the model.
            let view = store.view(number, Reads::Wait).expect("a view of an account that there is");
            // From the store, if it can be read: a disk that is dead or full says nothing.
            let blocks = view.blocks();
            let is_open = random.one_in(2) && owner.head.is_none_or(|head| blocks.get(&head.data).is_ok());
            let before = random.one_in(8).then(|| self.history[self.history.len().saturating_sub(1 + random.below(30))].owners.get(&number).cloned()).flatten();
            let before = before.as_deref().filter(|before| before.did == owner.did);
            let commit = if is_open { self.commit(number, owner, before, &blocks, random) } else { self.commit(number, owner, before, &&**owner, random) };
            if !random.one_in(5) {
                batch.events.push(self.commit_event(&commit, time(random), random));
            }
            batch.commits.push(commit);
            while random.one_in(5) {
                // Another one on top of those, in the same batch.
                let mut one = Batch::empty();
                one.commits.extend(batch.commits.iter().filter(|commit| commit.account == number).cloned());
                let next = state.after(&one);
                let (before, owner) = (random.one_in(3).then_some(&**owner), &next.owners[&number]);
                let commit = self.commit(number, owner, before, &&**owner, random);
                batch.events.push(self.commit_event(&commit, time(random), random));
                batch.commits.push(commit);
            }
        }
        for _ in 0..*random.pick(&[0, 0, 1, 1, 2, 5]) {
            let owner = if accounts.is_empty() || random.one_in(2) { 0 } else { *random.pick(&accounts) };
            if deleted != Some(owner) {
                batch.meta.push(self.row(owner, random));
            }
        }
        for _ in 0..*random.pick(&[0, 0, 0, 1, 3]) {
            let account = if accounts.is_empty() || random.one_in(3) { 0 } else { *random.pick(&accounts) };
            batch.events.push(self.any_event(account, time(random), random));
        }
        if let Some(number) = deleted {
            batch.deletions.push(number);
            batch.events.push(self.any_event(number, time(random), random));
        }
        if !seen.is_empty() && random.one_in(3) {
            for _ in 0..1 + random.below(2) {
                let it = random.pick(seen);
                // Mostly a row that this batch writes, as when somebody takes a name.
                let key = match batch.meta.iter().find(|row| row.0 == it.owner) {
                    Some(row) => row.1.clone(),
                    None => self.row(it.owner, random).1,
                };
                batch.expect.push((it.owner, key.clone(), it.cached.version()));
                plan.expect.push((it.owner, key, it.batches));
            }
        }
        if random.one_in(8) {
            self.spoil(&mut plan, random);
        }
        plan
    }

    fn reserve(&mut self, store: &Engine<Sim>, random: &mut Random) -> u32 {
        if !self.reserved.is_empty() && random.one_in(2) {
            return *random.pick(&self.reserved);
        }
        let number = store.reserve_account();
        assert!(number >= self.state().unused && number > self.highest, "the number {number} was given before");
        self.highest = number;
        self.reserved.push(number);
        number
    }

    /// Makes one thing wrong. Nothing of the batch may happen then.
    fn spoil(&mut self, plan: &mut Plan, random: &mut Random) {
        let batch = &mut plan.batch;
        let state = self.history.last().unwrap();
        let gone = state.deletions.keys().next_back().copied();
        let never = self.highest.max(state.unused) + 1 + random.below(1000) as u32;
        let nobody = if random.one_in(2) { never } else { gone.unwrap_or(never) };
        let account = state.owners.keys().next_back().copied().unwrap_or(0);
        match random.below(12) {
            0 if !batch.commits.is_empty() => batch.commits[0].prev = Some(dag_cbor(b"another")),
            1 if !batch.commits.is_empty() => batch.commits[0].rev = Tid::from_u64(random.next() >> 25),
            2 if !batch.commits.is_empty() => batch.commits[0].account = nobody,
            3 if batch.commits.first().is_some_and(|commit| !commit.changes.is_empty()) => {
                let again = batch.commits[0].changes[0].clone();
                batch.commits[0].changes.push(again);
            }
            4 => batch.meta.push((account, vec![b'k'; LONGEST_KEY + 1], Some(vec![1]))),
            5 => batch.meta.push((nobody, b"k".to_vec(), Some(vec![1]))),
            6 => batch.deletions.push(nobody),
            7 => batch.deletions.extend([account, account]),
            8 => {
                batch.deletions.push(account);
                batch.meta.push((account, b"k".to_vec(), None));
            }
            9 => batch.accounts.push((account, "did:plc:another".to_string())),
            10 if account != 0 => {
                let number = self.reserved.last().copied().unwrap_or(never);
                batch.accounts.push((number, state.owners[&account].did.clone()));
            }
            _ => {
                let mut event = self.any_event(nobody, 1, random);
                if random.one_in(2) {
                    event.account = 0;
                    event.seq_at = *random.pick(&[0, event.seq_at - 1, event.bytes.len(), event.bytes.len() - 7, usize::MAX]);
                    if event.seq_at == event.bytes.len() - 7 || event.seq_at > 0 && event.seq_at <= event.bytes.len() && event.bytes[event.seq_at - 1] == 0x1b {
                        event.seq_at = 0;
                    }
                }
                batch.events.push(event);
            }
        }
    }
}

/// Whether the store may answer like this to a batch with these faults. `may_be_full`: it is short of room.
pub fn may_answer(answer: Option<SubmitError>, faults: &[SubmitError], may_be_full: bool) -> bool {
    match answer {
        None => faults.is_empty(),
        Some(SubmitError::Full) => may_be_full,
        // Whoever asks has let the housekeeper make the file.
        Some(SubmitError::NotYet) => false,
        Some(fault @ (SubmitError::Conflict | SubmitError::Malformed)) => faults.contains(&fault),
        Some(SubmitError::Closed) => false,
    }
}
