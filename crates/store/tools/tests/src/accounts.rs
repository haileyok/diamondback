//! The accounts alone, against the rules written down once more, one part after the other; and a start of them from images of different times.

use crate::batch::empty;
use crate::random;
use cbor::{Cid, Codec};
use std::collections::{BTreeMap, BTreeSet};
use store::accounts::{Accounts, Images, Whom};
use store::batch::{Files, Part};
use store::{Batch, Commit, Event};
use syntax::Tid;

/// What was done to an account: the ends of the batches.
type Done = Vec<u64>;

/// What DESIGN.md says of accounts, in the simplest words.
#[derive(Clone, Default, Debug, PartialEq)]
struct Rules {
    there: BTreeMap<u32, (String, Done)>,
    reserved: BTreeSet<u32>,
    next: u32,
}

impl Rules {
    fn new() -> Rules {
        Rules { there: BTreeMap::from([(0, (String::new(), vec![]))]), reserved: BTreeSet::new(), next: 1 }
    }

    fn number(&self, did: &str) -> Option<u32> {
        self.there.iter().find(|(number, (its, _))| **number != 0 && its == did).map(|it| *it.0)
    }

    /// Whether the batch can happen: each part has to be allowed where it comes.
    fn allow(&self, batch: &Batch) -> bool {
        let mut now = self.clone();
        for (number, did) in &batch.accounts {
            if !now.reserved.remove(number) || now.number(did).is_some() {
                return false;
            }
            now.there.insert(*number, (did.clone(), vec![]));
        }
        let changed = batch.commits.iter().map(|it| it.account).chain(batch.meta.iter().map(|it| it.0));
        let told = batch.events.iter().map(|it| it.account);
        if !changed.chain(told).all(|number| now.there.contains_key(&number)) || batch.commits.iter().any(|it| it.account == 0) {
            return false;
        }
        // Whoever is deleted isn't changed in the same batch.
        let changes = |number: u32| batch.commits.iter().any(|it| it.account == number) || batch.meta.iter().any(|it| it.0 == number);
        batch.deletions.iter().all(|number| *number != 0 && !changes(*number) && now.there.remove(number).is_some())
    }
}

fn agree(accounts: &Accounts<Done>, rules: &Rules, dids: &[String]) {
    assert_eq!(accounts.next(), rules.next);
    let listed: BTreeMap<u32, (String, Done)> = accounts.iter().map(|(number, it)| (*number, (it.did.clone(), it.kept.clone()))).collect();
    assert_eq!(listed, rules.there);
    for did in dids {
        assert_eq!(accounts.number(did), rules.number(did), "{did}");
    }
    for number in 0..rules.next + 2 {
        assert_eq!(accounts.has(number), rules.there.contains_key(&number));
        assert_eq!(accounts.get(number), rules.there.get(&number).map(|it| &it.1));
        let first = accounts.from(number).next().map(|it| *it.0);
        assert_eq!(first, rules.there.range(number..).next().map(|it| *it.0));
    }
}

fn commit(account: u32) -> Commit {
    let cid = Cid::of(Codec::DagCbor, b"x");
    Commit { account, rev: Tid::from_u64(1), prev: None, cid, data: cid, commit_block: vec![], changes: vec![], new_nodes: vec![] }
}

fn in_short(batch: &Batch) -> String {
    let commits: Vec<u32> = batch.commits.iter().map(|it| it.account).collect();
    let rows: Vec<u32> = batch.meta.iter().map(|it| it.0).collect();
    let events: Vec<u32> = batch.events.iter().map(|it| it.account).collect();
    format!("new {:?}, commits {commits:?}, rows {rows:?}, events {events:?}, deleted {:?}", batch.accounts, batch.deletions)
}

fn row(owner: u32) -> Part {
    Part::Row { owner, key: vec![1], at: 0, length: 0, sum: 0 }
}

#[test]
fn accounts_come_and_go_by_the_rules() {
    let mut allowed = [0, 0];
    for seed in crate::seeds(0, 60) {
        let mut random = random(seed + 1);
        let mut pick = |below: usize| random() as usize % below;
        let dids: Vec<String> = (0..6).map(|it| format!("did:plc:{}", "a".repeat(it))).collect();
        let (mut accounts, mut rules) = (Accounts::new(vec![]), Rules::new());
        for step in 1..200u64 {
            match pick(7) {
                0 | 1 => {
                    let number = accounts.reserve().unwrap();
                    assert_eq!(number, rules.next);
                    rules.next += 1;
                    rules.reserved.insert(number);
                }
                2 => {
                    let number = pick(rules.next as usize + 1) as u32;
                    let (it, its) = (accounts.get_mut(number), rules.there.get_mut(&number));
                    assert_eq!(it.is_some(), its.is_some());
                    if let (Some(it), Some((_, its))) = (it, its) {
                        it.push(step);
                        its.push(step);
                    }
                }
                _ => {
                    // Mostly numbers and DIDs that fit, as the others are refused at once.
                    let mut batch = empty();
                    let near = |pick: &mut dyn FnMut(usize) -> usize, some: &BTreeSet<u32>| match pick(12) {
                        0 => pick(rules.next as usize + 1) as u32,
                        _ => some.iter().nth(pick(some.len().max(1))).copied().unwrap_or(1),
                    };
                    let there: BTreeSet<u32> = rules.there.keys().copied().collect();
                    for _ in 0..pick(3) {
                        batch.accounts.push((near(&mut pick, &rules.reserved), dids[pick(dids.len())].clone()));
                    }
                    let all: BTreeSet<u32> = there.iter().copied().chain(batch.accounts.iter().map(|it| it.0)).collect();
                    for _ in 0..pick(2) {
                        batch.commits.push(commit(near(&mut pick, &all)));
                    }
                    for _ in 0..pick(2) {
                        batch.meta.push((near(&mut pick, &all), vec![1], None));
                    }
                    for _ in 0..pick(2) {
                        batch.events.push(Event { account: near(&mut pick, &all), bytes: vec![0; 8], seq_at: 0, time_ms: 0 });
                    }
                    for _ in 0..pick(3) {
                        batch.deletions.push(near(&mut pick, &all));
                    }
                    let is_allowed = rules.allow(&batch);
                    assert_eq!(accounts.check(&batch).is_ok(), is_allowed, "seed {seed}, step {step}: {} {rules:?}", in_short(&batch));
                    allowed[is_allowed as usize] += 1;
                    if !is_allowed {
                        continue;
                    }
                    for (number, did) in batch.accounts {
                        assert!(matches!(accounts.step(&Part::Account { number, did: did.clone() }, vec![step]), Whom::Made));
                        rules.reserved.remove(&number);
                        rules.there.insert(number, (did, vec![step]));
                    }
                    for number in batch.deletions {
                        let there = rules.there.remove(&number).map(|it| it.1);
                        assert!(matches!(accounts.step(&Part::Deletion { account: number }, vec![]), Whom::Gone(it) if Some(&it) == there.as_ref()));
                        assert!(matches!(accounts.step(&Part::Deletion { account: number }, vec![]), Whom::Nobody));
                    }
                }
            }
            agree(&accounts, &rules, &dids);
        }
    }
    crate::enough!(allowed[0] > 500 && allowed[1] > 500, "{allowed:?}");
}

fn act(whom: Whom<'_, Done>, end: u64) {
    if let Whom::Found(it) = whom {
        it.push(end);
    }
}

/// A part again, as the log gives it.
fn again(part: &Part) -> Part {
    match part {
        Part::Account { number, did } => Part::Account { number: *number, did: did.clone() },
        Part::Row { owner, .. } => row(*owner),
        Part::Commit { account, .. } => a_commit(*account),
        Part::Files(files) => Part::Files(*files),
        Part::Deletion { account } => Part::Deletion { account: *account },
        Part::Event { account, .. } => Part::Event { time_ms: 0, account: *account, at: 0, length: 8 },
    }
}

fn a_commit(account: u32) -> Part {
    Part::Commit { account, rev: 1, commit: [0; 32], data: [0; 32], changes: vec![], blocks: vec![] }
}

/// A history, images that are taken while it goes on, and a start from them. What comes out is what the history alone gives.
#[test]
fn a_start_gives_the_accounts_that_the_history_gives() {
    let dids: Vec<String> = (0..4).map(|it| format!("did:plc:{it}")).collect();
    for seed in crate::seeds(0, 3000) {
        let mut random = random(seed + 77);
        let mut pick = |below: usize| random() as usize % below;
        let mut whole = Accounts::new(vec![]);
        let mut history: Vec<(Part, u64)> = vec![];
        // The accounts after each batch. A batch's end is its place here.
        let mut states: Vec<(u32, Vec<(u32, String, Done)>)> = vec![];
        let state = |it: &Accounts<Done>| (it.next(), it.iter().map(|(number, it)| (*number, it.did.clone(), it.kept.clone())).collect::<Vec<_>>());
        states.push(state(&whole));
        for end in 1..2 + pick(20) as u64 {
            let there: Vec<u32> = whole.iter().map(|it| *it.0).collect();
            let some = there[pick(there.len())];
            let mut parts = vec![];
            match pick(6) {
                0..=2 if some != 0 => parts.push(Part::Deletion { account: some }),
                3 => parts.extend([a_commit(some), Part::Event { time_ms: 0, account: some, at: 0, length: 8 }]),
                4 => parts.push(Part::Files(Files { account: some, top: 0, base: 0, forget: 0 })),
                _ => parts.push(row(some)),
            }
            // A DID that nobody has goes to a new account, also one whose account is gone.
            if let Some(did) = dids.iter().find(|did| whole.number(did).is_none()) {
                let number = whole.reserve().unwrap();
                parts.insert(0, Part::Account { number, did: did.clone() });
            }
            for part in parts {
                history.push((again(&part), end));
                act(whole.step(&part, vec![end]), end);
            }
            states.push(state(&whole));
        }
        let last = states.len() as u64 - 1;
        let from = pick(last as usize + 1) as u64;
        let end = from + pick((last - from) as usize + 1) as u64;
        let mut images = Images::new(vec![], end, states[end as usize].0);
        for number in 0..whole.next() {
            let seen = from + pick((end - from) as usize + 1) as u64;
            if let Some((_, did, kept)) = states[seen as usize].1.iter().find(|it| it.0 == number) {
                images.restore(number, did.clone(), seen, kept.clone());
            }
        }
        let mut started = images.log();
        for (part, at) in history {
            if at <= from {
                continue;
            }
            let is_event = matches!(part, Part::Event { .. });
            let whom = started.step(&part, at, vec![at]);
            assert!(!is_event || whom.is_some() == (at > end), "an event of the batch at {at}, and the checkpoint has them up to {end}");
            if let Some(whom) = whom {
                act(whom, at);
            }
        }
        let started = started.finish().unwrap_or_else(|account| panic!("seed {seed}: nobody made {account}"));
        assert_eq!(state(&started), state(&whole), "seed {seed}, from {from} to {end}");
        for did in &dids {
            assert_eq!(started.number(did), whole.number(did), "seed {seed}, {did}");
        }
    }
}

/// A part that speaks of an account which nobody made is noticed, unless a deletion follows.
#[test]
fn an_account_that_nobody_made_is_noticed() {
    let speaks = [a_commit(5), row(5), Part::Files(Files { account: 5, top: 0, base: 0, forget: 0 })];
    let start = || Images::new((), 0, 0).log();
    for part in speaks {
        let mut one = start();
        assert!(matches!(one.step(&part, 10, ()), Some(Whom::Nobody)));
        assert_eq!(one.finish().err(), Some(5));
        let mut both = start();
        both.step(&part, 10, ());
        assert!(matches!(both.step(&Part::Deletion { account: 5 }, 11, ()), Some(Whom::Nobody)), "a deletion is due, though nobody is there");
        assert!(both.finish().is_ok());
    }
    let mut other = start();
    assert!(matches!(other.step(&Part::Account { number: 5, did: "did:plc:5".into() }, 10, ()), Some(Whom::Made)));
    assert!(matches!(other.step(&Part::Event { time_ms: 0, account: 6, at: 0, length: 8 }, 10, ()), Some(Whom::Told)));
    assert!(other.finish().is_ok());
}

/// An image's number isn't given again, also if the checkpoint should say that the next one is smaller.
#[test]
fn the_number_of_an_image_is_never_given() {
    for number in [1, 3, 7] {
        let mut images = Images::new((), 9, 2);
        images.restore(number, "did:plc:a".into(), 9, ());
        assert_eq!(images.log().finish().unwrap().reserve(), Some(2.max(number + 1)));
    }
}

#[test]
fn the_last_number_is_never_given() {
    let mut accounts = Images::new((), 0, u32::MAX - 1).log().finish().unwrap();
    assert_eq!(accounts.reserve(), Some(u32::MAX - 1));
    assert_eq!(accounts.reserve(), None);
    assert_eq!(accounts.next(), u32::MAX);
}
