//! The contracts of accounts.rt as they stand there, in Rust, and asked for many small states. `tools/build.py WORK test -p store --release` runs them.
//! antt proves them for all values. What this adds is a check of planted bugs: whether one makes a contract false, and for which values.

use super::{Accounts, Images, Named, Replay, Start, Whom};
use crate::batch::{Files, Part};
use crate::types::{Batch, Commit, Event};
use cbor::{Cid, Codec};
use std::collections::{BTreeMap, BTreeSet};
use syntax::Tid;

const TURNS: u64 = 20_000;

// ---- The index of specs/Replay.antt, and what a batch's parts do to it

#[derive(Clone, PartialEq, Debug)]
struct Index {
    accounts: BTreeMap<u32, (String, u8)>,
    dids: BTreeMap<String, u32>,
    next_account: u64,
    events: Vec<(u64, u32)>,
    deletions: BTreeMap<u32, u64>,
}

#[derive(Clone, Debug)]
enum Does {
    Made(u32, String),
    /// Whatever a change does, here it sets this.
    Changed(u32, u8),
    Deleted(u32),
    Told(u32, u64),
}

#[derive(Clone, Debug)]
struct Step {
    start: u64,
    end: u64,
    part: Does,
}

fn apply(new: u8, step: &Step, index: &Index) -> Index {
    let mut index = index.clone();
    match &step.part {
        Does::Made(number, did) => {
            index.accounts.insert(*number, (did.clone(), new));
            index.dids.insert(did.clone(), *number);
            index.next_account = index.next_account.max(*number as u64 + 1);
        }
        Does::Changed(number, set) => {
            if let Some(account) = index.accounts.get_mut(number) {
                account.1 = *set;
            }
        }
        Does::Deleted(number) => {
            if let Some((did, _)) = index.accounts.remove(number) {
                index.dids.remove(&did);
            }
            index.deletions.insert(*number, step.start);
        }
        Does::Told(number, at) => index.events.push((step.start + at, *number)),
    }
    index
}

fn is_allowed(index: &Index, part: &Does) -> bool {
    match part {
        Does::Made(number, did) => {
            *number > 0 && !index.dids.contains_key(did) && !index.accounts.contains_key(number) && !index.deletions.contains_key(number)
        }
        Does::Changed(number, _) => index.accounts.contains_key(number),
        Does::Deleted(number) => *number > 0 && index.accounts.contains_key(number),
        Does::Told(..) => true,
    }
}

fn is_accepted(new: u8, mut at: u64, steps: &[Step], index: &Index) -> bool {
    let mut index = index.clone();
    steps.iter().all(|step| {
        let is_right = at <= step.end && is_allowed(&index, &step.part);
        at = step.end;
        index = apply(new, step, &index);
        is_right
    })
}

/// `Below` of specs/Accounts.antt.
fn is_below(index: &Index) -> bool {
    index.accounts.keys().all(|number| (*number as u64) < index.next_account)
}

/// `Keeps`, also there.
fn keeps(reserved: &BTreeSet<u32>, index: &Index) -> bool {
    let is_free = |number: &u32| !index.accounts.contains_key(number) && !index.deletions.contains_key(number);
    let is_real = |number: &u32| *number > 0 && (*number as u64) < index.next_account;
    index.next_account > 0
        && is_below(index)
        && index.deletions.keys().all(|number| (*number as u64) < index.next_account)
        && reserved.iter().all(|number| is_real(number) && is_free(number))
}

/// `finish` of the model: of two accounts with one DID the later one has it.
fn finished(index: &Index) -> Index {
    let real = index.accounts.iter().filter(|(number, _)| **number > 0 && (**number as u64) < index.next_account);
    Index { dids: real.map(|(number, (did, _))| (did.clone(), *number)).collect(), ..index.clone() }
}

// ---- States

struct Random(u64);

impl Random {
    fn below(&mut self, count: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 8) % count
    }

    fn number(&mut self) -> u32 {
        self.below(5) as u32
    }

    fn did(&mut self) -> String {
        ["", "a", "b", "ab"][self.below(4) as usize].to_string()
    }

    /// Any numbers, and now and then the last ones that there are.
    fn far(&mut self) -> u32 {
        if self.below(5) == 0 { u32::MAX - self.below(3) as u32 } else { self.number() }
    }
}

fn copy(it: &Accounts<u8>) -> Accounts<u8> {
    let all = it.all.iter().map(|(number, it)| (*number, Named { did: it.did.clone(), kept: it.kept })).collect();
    Accounts { all, dids: it.dids.clone(), reserved: it.reserved.clone(), next: it.next }
}

/// Any maps, whether or not they fit to each other.
fn any(random: &mut Random) -> Accounts<u8> {
    let mut it = Accounts { all: BTreeMap::new(), dids: BTreeMap::new(), reserved: BTreeSet::new(), next: random.far() };
    for _ in 0..random.below(4) {
        it.all.insert(random.number(), Named { did: random.did(), kept: random.below(9) as u8 });
    }
    for _ in 0..random.below(4) {
        it.dids.insert(random.did(), random.number());
        it.reserved.insert(random.number());
    }
    it
}

/// A state for which `Keeps` holds, and what the feed has then.
fn kept(random: &mut Random) -> (Accounts<u8>, Index) {
    let mut it = Accounts { all: BTreeMap::new(), dids: BTreeMap::new(), reserved: BTreeSet::new(), next: 1 + random.below(5) as u32 };
    let mut feed = feed(random);
    feed.deletions.clear();
    for number in 0..it.next {
        match random.below(5) {
            0 | 1 => {
                let did = random.did();
                it.dids.insert(did.clone(), number);
                it.all.insert(number, Named { did, kept: random.below(9) as u8 });
            }
            2 | 3 if number > 0 => {
                it.reserved.insert(number);
            }
            _ => {
                feed.deletions.insert(number, random.below(9));
            }
        }
    }
    assert!(keeps(&it.reserved, &indexed(&it, &feed)));
    (it, feed)
}

fn feed(random: &mut Random) -> Index {
    let deletions = (0..random.below(3)).map(|_| (random.number(), random.below(9))).collect();
    let events = (0..random.below(3)).map(|_| (random.below(9), random.number())).collect();
    Index { accounts: BTreeMap::new(), dids: BTreeMap::new(), next_account: 0, events, deletions }
}

/// `indexed` of specs/Types.antt.
fn indexed(it: &Accounts<u8>, feed: &Index) -> Index {
    let accounts = it.all.iter().map(|(number, it)| (*number, (it.did.clone(), it.kept))).collect();
    Index { accounts, dids: it.dids.clone(), next_account: it.next as u64, ..feed.clone() }
}

/// Everything about a state, for a message.
fn all(it: &Accounts<u8>, feed: &Index) -> String {
    format!("{:?}, reserved {:?}", indexed(it, feed), it.reserved)
}

/// Asks for many states what `holds` says. It gets one, and a copy for the function to change.
fn states(mut holds: impl FnMut(&mut Random, &Accounts<u8>, &mut Accounts<u8>, &Index)) {
    for seed in 1..=TURNS {
        let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let (old, feed) = if seed % 2 == 0 { (any(&mut random), feed(&mut random)) } else { kept(&mut random) };
        holds(&mut random, &old, &mut copy(&old), &feed);
    }
}

fn a_replay(random: &mut Random) -> Replay {
    let seen: BTreeMap<u32, u64> = (0..random.below(4)).map(|_| (random.number(), random.below(9))).collect();
    let unknown: BTreeSet<u32> = (0..random.below(3)).map(|_| random.number()).collect();
    Replay { seen, end: random.below(9), unknown }
}

fn copy_of(it: &Replay) -> Replay {
    Replay { seen: it.seen.clone(), end: it.end, unknown: it.unknown.clone() }
}

fn replays(mut holds: impl FnMut(&mut Random, &Replay, &mut Replay)) {
    for seed in 1..=TURNS {
        let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let old = a_replay(&mut random);
        holds(&mut random, &old, &mut copy_of(&old));
    }
}

fn said(it: &Replay) -> String {
    format!("seen {:?}, end {}, unknown {:?}", it.seen, it.end, it.unknown)
}

// ---- The contracts

#[test]
fn replay_new() {
    for end in 0..9 {
        let result = Replay::new(end);
        assert!(result.end == end && result.seen.is_empty() && result.unknown.is_empty(), "end = {end}: {}", said(&result));
    }
}

#[test]
fn has_seen() {
    replays(|random, old, new| {
        let (number, end) = (random.number(), random.below(9));
        new.has_seen(number, end);
        let mut seen = old.seen.clone();
        seen.insert(number, end);
        assert!(new.end == old.end && new.unknown == old.unknown && new.seen == seen, "number = {number}, end = {end}, {}: {}", said(old), said(new));
    });
}

#[test]
fn unknown() {
    replays(|_, old, _| assert!(old.unknown().is_some() || old.unknown.is_empty(), "{}", said(old)));
}

#[test]
fn new() {
    let nothing = Index { accounts: BTreeMap::new(), dids: BTreeMap::new(), next_account: 0, events: vec![], deletions: BTreeMap::new() };
    let empty = Index { accounts: BTreeMap::from([(0, (String::new(), 7))]), next_account: 1, ..nothing.clone() };
    let result = Accounts::new(7);
    assert_eq!(indexed(&result, &nothing), empty, "empty, server = 7");
    assert!(keeps(&result.reserved, &indexed(&result, &nothing)), "keeps, server = 7");
}

#[test]
fn next() {
    states(|_, old, _, feed| assert_eq!(old.next(), old.next, "{}", all(old, feed)));
}

#[test]
fn skip_to() {
    states(|random, old, new, feed| {
        let next = random.far();
        new.skip_to(next);
        let index = Index { next_account: old.next.max(next) as u64, ..indexed(old, feed) };
        assert_eq!(indexed(new, feed), index, "skips, next = {next}, {}", all(old, feed));
        assert_eq!(new.reserved, old.reserved, "reserved, next = {next}, {}", all(old, feed));
    });
}

#[test]
fn reserve() {
    states(|_, old, new, feed| {
        let result = new.reserve();
        let is_right = match result {
            Some(number) => {
                let index = Index { next_account: old.next as u64 + 1, ..indexed(old, feed) };
                let is_kept = !keeps(&old.reserved, &indexed(old, feed)) || keeps(&new.reserved, &indexed(new, feed));
                number == old.next && new.reserved.contains(&number) && indexed(new, feed) == index && is_kept
            }
            None => all(new, feed) == all(old, feed),
        };
        assert!(is_right, "{}: {result:?}, {}", all(old, feed), all(new, feed));
    });
}

#[test]
fn number() {
    states(|random, old, _, feed| {
        let did = random.did();
        assert_eq!(old.number(&did), old.dids.get(&did).copied(), "did = {did:?}, {}", all(old, feed));
    });
}

#[test]
fn has_and_get() {
    states(|random, old, _, feed| {
        let number = random.number();
        let there = indexed(old, feed).accounts.get(&number).map(|it| it.1);
        assert_eq!(old.has(number), there.is_some(), "has, number = {number}, {}", all(old, feed));
        assert_eq!(old.get(number).copied(), there, "get, number = {number}, {}", all(old, feed));
    });
}

#[test]
fn get_mut() {
    states(|random, old, new, feed| {
        let (number, set) = (random.number(), 9 + random.below(9) as u8);
        let before = indexed(old, feed);
        let had = new.get_mut(number).map(|it| std::mem::replace(it, set));
        let step = Step { start: 1, end: 2, part: Does::Changed(number, set) };
        assert_eq!(had, before.accounts.get(&number).map(|it| it.1), "number = {number}, {}", all(old, feed));
        assert_eq!(indexed(new, feed), apply(0, &step, &before), "number = {number}, it.new = {set}, {}", all(old, feed));
    });
}

#[test]
fn make() {
    states(|random, old, new, feed| {
        let (number, did, kept) = (random.far(), random.did(), random.below(9) as u8);
        if number == u32::MAX {
            return;
        }
        new.make(number, did.clone(), kept);
        let values = format!("number = {number}, did = {did:?}, kept = {kept}, {}", all(old, feed));
        let step = Step { start: 1, end: 2, part: Does::Made(number, did) };
        assert_eq!(indexed(new, feed), apply(kept, &step, &indexed(old, feed)), "makes, {values}");
        if keeps(&old.reserved, &indexed(old, feed)) {
            assert!(keeps(&new.reserved, &indexed(new, feed)), "keeps, {values}");
        }
    });
}

#[test]
fn delete() {
    states(|random, old, new, feed| {
        let number = random.number();
        let result = new.delete(number);
        let step = Step { start: 3, end: 4, part: Does::Deleted(number) };
        let after = apply(0, &step, &indexed(old, feed));
        let hidden = Index { deletions: after.deletions.clone(), ..feed.clone() };
        assert_eq!(indexed(new, &hidden), after, "deletes, number = {number}, start = 3, {}", all(old, feed));
        assert_eq!(result, old.all.get(&number).map(|it| it.kept), "gives, number = {number}, {}", all(old, feed));
        assert_eq!(new.reserved, old.reserved, "reserved, number = {number}, {}", all(old, feed));
    });
}

/// The numbers and DIDs of a batch. The rest of it says nothing here.
#[derive(Debug)]
struct Asks {
    accounts: Vec<(u32, String)>,
    commits: Vec<u32>,
    rows: Vec<u32>,
    deletions: Vec<u32>,
    events: Vec<u32>,
}

impl Asks {
    /// New accounts mostly have a number that is reserved, as a batch with another is refused at once.
    fn any(random: &mut Random, reserved: &BTreeSet<u32>) -> Asks {
        let mut numbers = |most| (0..random.below(most)).map(|_| random.number()).collect::<Vec<u32>>();
        let (commits, rows, deletions, events) = (numbers(3), numbers(2), numbers(3), numbers(2));
        let number = |random: &mut Random| match random.below(5) {
            0 => random.number(),
            other => reserved.iter().nth(other as usize % reserved.len().max(1)).copied().unwrap_or(1),
        };
        let accounts = (0..random.below(3)).map(|_| (number(random), random.did())).collect();
        Asks { accounts, commits, rows, deletions, events }
    }

    fn batch(&self) -> Batch {
        let cid = Cid::of(Codec::DagCbor, b"x");
        let commit = |account: &u32| Commit {
            account: *account,
            cid,
            prev: None,
            rev: Tid::from_u64(1),
            data: cid,
            commit_block: vec![],
            changes: vec![],
            new_nodes: vec![],
        };
        Batch {
            expect: vec![],
            accounts: self.accounts.clone(),
            commits: self.commits.iter().map(commit).collect(),
            meta: self.rows.iter().map(|owner| (*owner, vec![], None)).collect(),
            deletions: self.deletions.clone(),
            events: self.events.iter().map(|account| Event { account: *account, bytes: vec![], seq_at: 0, time_ms: 0 }).collect(),
        }
    }

    /// The steps that `AreSteps` allows, in the order of `wishes`.
    fn steps(&self) -> Vec<Step> {
        let events = self.events.iter().map(|it| Does::Told(*it, 1));
        let accounts = self.accounts.iter().map(|it| Does::Made(it.0, it.1.clone()));
        let changes = self.commits.iter().chain(&self.rows).map(|it| Does::Changed(*it, 5));
        let deletions = self.deletions.iter().map(|it| Does::Deleted(*it));
        events.chain(accounts).chain(changes).chain(deletions).map(|part| Step { start: 7, end: 8, part }).collect()
    }
}

#[test]
fn check() {
    let mut passed = 0;
    states(|random, old, _, feed| {
        for _ in 0..50 {
            let asks = Asks::any(random, &old.reserved);
            if keeps(&old.reserved, &indexed(old, feed)) && old.check(&asks.batch()).is_ok() {
                assert!(is_accepted(0, 8, &asks.steps(), &indexed(old, feed)), "{asks:?}, {}", all(old, feed));
                passed += 1;
            }
        }
    });
    assert!(passed > 20_000, "only {passed} batches passed");
}

#[test]
fn is_there() {
    states(|random, old, _, feed| {
        let (number, new) = (random.number(), BTreeSet::from([random.number()]));
        let there = old.all.contains_key(&number) || new.contains(&number);
        assert_eq!(old.is_there(number, &new), there, "number = {number}, new = {new:?}, {}", all(old, feed));
    });
}

#[test]
fn restore() {
    states(|random, old, new, feed| {
        let (number, did, kept) = (random.far(), random.did(), random.below(9) as u8);
        if number == u32::MAX {
            return;
        }
        new.restore(number, did.clone(), kept);
        let mut index = indexed(old, feed);
        index.accounts.insert(number, (did.clone(), kept));
        index.next_account = index.next_account.max(number as u64 + 1);
        assert_eq!(indexed(new, feed), index, "number = {number}, did = {did:?}, kept = {kept}, {}", all(old, feed));
    });
}

fn a_part(random: &mut Random, account: u32) -> (Part, &'static str) {
    match random.below(6) {
        0 => (Part::Account { number: account, did: random.did() }, "account"),
        1 => (Part::Commit { account, rev: 1, commit: [0; 32], data: [0; 32], changes: vec![], blocks: vec![] }, "commit"),
        2 => (Part::Row { owner: account, key: vec![], at: 0, length: 0, sum: 0 }, "row"),
        3 => (Part::Deletion { account }, "deletion"),
        4 => (Part::Event { time_ms: 0, account, at: 2, length: 0 }, "event"),
        _ => (Part::Files(Files { account, top: 0, base: 0, forget: 0 }), "files"),
    }
}

/// `is_due` of the model. What the checkpoint has: images as far as `seen` says, and the outline up to `end`.
fn due(old: &Replay, kind: &str, account: u32, end: u64) -> bool {
    if kind == "event" { old.end < end } else { !old.seen.get(&account).is_some_and(|seen| end <= *seen) }
}

/// `unknown_after`, also of the model.
fn unknown_after(old: &Replay, accounts: &Accounts<u8>, kind: &str, account: u32, end: u64) -> BTreeSet<u32> {
    let mut unknown = old.unknown.clone();
    match kind {
        "commit" | "row" | "files" if due(old, kind, account, end) && !accounts.all.contains_key(&account) => {
            unknown.insert(account);
        }
        "deletion" => {
            unknown.remove(&account);
        }
        _ => {}
    }
    unknown
}

/// The contract of `Accounts::step`, which is also part of that of `Start::step`. The batch goes from 3 to `end`, and a change sets what the account has to `set`.
fn stepped(old: &Accounts<u8>, new: &Accounts<u8>, feed: &Index, part: &Part, end: u64, made: u8, set: u8, answer: &str, values: &str) {
    let before = indexed(old, feed);
    let there = |number: &u32| before.accounts.get(number).map(|it| it.1);
    let change = |number: &u32| there(number).map_or("Nobody".to_string(), |it| format!("Found({it})"));
    let (does, answers) = match part {
        Part::Account { number, did } => (Does::Made(*number, did.clone()), "Made".to_string()),
        Part::Commit { account, .. } | Part::Row { owner: account, .. } => (Does::Changed(*account, set), change(account)),
        Part::Files(files) => (Does::Changed(files.account, set), change(&files.account)),
        Part::Deletion { account } => (Does::Deleted(*account), there(account).map_or("Nobody".to_string(), |it| format!("Gone({it})"))),
        Part::Event { account, at, .. } => (Does::Told(*account, *at as u64), "Told".to_string()),
    };
    let after = apply(made, &Step { start: 3, end, part: does }, &before);
    // The feed does what the part says of events and of who is hidden.
    let feed = Index { events: after.events.clone(), deletions: after.deletions.clone(), ..feed.clone() };
    assert_eq!(indexed(new, &feed), after, "steps, {values}");
    assert_eq!(answer, answers, "answers, {values}");
}

/// What `step` gave, and the account that is found is changed to `set`.
fn told(whom: Whom<'_, u8>, set: u8) -> String {
    match whom {
        Whom::Told => "Told".to_string(),
        Whom::Made => "Made".to_string(),
        Whom::Found(it) => format!("Found({})", std::mem::replace(it, set)),
        Whom::Gone(it) => format!("Gone({it})"),
        Whom::Nobody => "Nobody".to_string(),
    }
}

#[test]
fn step() {
    states(|random, old, new, feed| {
        let account = random.number();
        let (part, kind) = a_part(random, account);
        let answer = told(new.step(&part, 7), 11);
        stepped(old, new, feed, &part, 4, 7, 11, &answer, &format!("a part ({kind}) about {account}, {}", all(old, feed)));
    });
}

#[test]
fn start_step() {
    states(|random, old, new, feed| {
        let replay = a_replay(random);
        let (account, end) = (random.number(), 3 + random.below(6));
        let (part, kind) = a_part(random, account);
        let mut start = Start { accounts: copy(new), replay: copy_of(&replay) };
        let answer = start.step(&part, end, 7).map(|it| told(it, 11));
        let values = format!("a part ({kind}) about {account}, end = {end}, {}, {}", said(&replay), all(old, feed));
        assert_eq!(answer.is_some(), due(&replay, kind, account, end), "answers, {values}");
        match &answer {
            Some(answer) => stepped(old, &start.accounts, feed, &part, end, 7, 11, answer, &values),
            None => assert_eq!(all(&start.accounts, feed), all(old, feed), "steps, {values}"),
        }
        assert_eq!(start.replay.unknown, unknown_after(&replay, old, kind, account, end), "steps, {values}");
        if kind != "event" && answer.is_some() {
            assert!(replay.seen.get(&account).is_none_or(|seen| *seen < end), "newer, {values}");
        }
        assert!(start.replay.end == replay.end && start.replay.seen == replay.seen, "knows, {values}");
    });
}

#[test]
fn images_new() {
    let nothing = Index { accounts: BTreeMap::new(), dids: BTreeMap::new(), next_account: 0, events: vec![], deletions: BTreeMap::new() };
    for (end, next) in (0..9).flat_map(|end| (0..5).map(move |next| (end, next))) {
        let it = Images::new(7, end, next);
        let index = Index { accounts: BTreeMap::from([(0, (String::new(), 7))]), next_account: next.max(1) as u64, ..nothing.clone() };
        let values = format!("server = 7, end = {end}, next = {next}: {}", said(&it.replay));
        assert_eq!(indexed(&it.accounts, &nothing), index, "begins, {values}");
        assert!(it.replay.unknown.is_empty(), "begins, {values}");
        assert!(it.replay.end == end && it.replay.seen.is_empty(), "knows, {values}");
    }
}

#[test]
fn images_restore() {
    states(|random, old, new, feed| {
        let replay = a_replay(random);
        let (number, did, seen, kept) = (random.far(), random.did(), random.below(9), random.below(9) as u8);
        if number == u32::MAX {
            return;
        }
        let mut images = Images { accounts: copy(new), replay: copy_of(&replay) };
        images.restore(number, did.clone(), seen, kept);
        let values = format!("number = {number}, did = {did:?}, seen = {seen}, kept = {kept}, {}, {}", said(&replay), all(old, feed));
        let mut index = indexed(old, feed);
        index.accounts.insert(number, (did, kept));
        index.next_account = index.next_account.max(number as u64 + 1);
        assert_eq!(indexed(&images.accounts, feed), index, "restores, {values}");
        assert_eq!(images.replay.unknown, replay.unknown, "restores, {values}");
        let mut all_seen = replay.seen.clone();
        all_seen.insert(number, seen);
        assert!(images.replay.end == replay.end && images.replay.seen == all_seen, "knows, {values}");
    });
}

#[test]
fn start_finish() {
    states(|random, old, new, feed| {
        let replay = a_replay(random);
        let is_known = replay.unknown.is_empty();
        let values = format!("{}, {}", said(&replay), all(old, feed));
        if let Ok(it) = (Images { accounts: copy(new), replay }).log().finish() {
            assert!(is_known, "{values}");
            if is_below(&indexed(old, feed)) {
                assert_eq!(indexed(&it, feed), finished(&indexed(old, feed)), "{values}");
            }
        }
    });
}

#[test]
fn is_due() {
    replays(|random, old, new| {
        let accounts = any(random);
        let (account, end) = (random.number(), random.below(9));
        let (part, kind) = a_part(random, account);
        let result = accounts.is_due(&part, end, new);
        let values = format!("a part ({kind}) about {account}, end = {end}, accounts {:?}, {}", accounts.all.keys(), said(old));
        assert_eq!(result, due(old, kind, account, end), "due, {values}");
        assert_eq!(new.unknown, unknown_after(old, &accounts, kind, account, end), "unknown, {values}");
        assert!(new.seen == old.seen && new.end == old.end, "same, {values}");
    });
}

#[test]
fn finish() {
    states(|_, old, new, feed| {
        new.finish();
        if is_below(&indexed(old, feed)) {
            assert_eq!(indexed(new, feed), finished(&indexed(old, feed)), "finishes, {}", all(old, feed));
        }
        assert_eq!(new.reserved, old.reserved, "reserved, {}", all(old, feed));
    });
}
