//! The store on a disk that crashes. Random batches go in, the power goes at any operation of the disk, and what the next start finds has to be the
//! state after some number of these batches: at least all that were reported durable, and nothing that wasn't submitted.
//!
//! Without threads a seed decides everything. Which ones there are is in `crate::seeds`, some new ones in each run among them. `STORE_HOUSE=Quiet` or `Busy`
//! has only one kind.
//!
//! - `a_crash_at_every_operation`: of batches, groups, new segments and marks.
//! - `a_torn_group`: the last group is there in part, or its sectors came in another order.
//! - `a_full_disk_at_every_operation`
//! - `a_failure_at_every_operation`: each write, sync, rename and folder sync fails once, and the disk goes on.
//! - `a_start_on_a_full_disk`: crashes at each of its operations too.
//! - `a_start_that_crashes`: at each of its operations, and so does the next one, and the one after that.
//! - `any_crash`: long lives with many crashes.
//!
//! In all of them repositories come as a whole now and then (`Run::come`), a little at a time and with all else in between.
//!
//! - `agrees_with_the_model`: no crash.
//! - `the_mark_tells_the_truth`: `log/mark` read from the disk, with its two places.
//! - `a_group_that_was_synced_is_gone`: the floor covers what the mark and the checkpoints promised.
//! - `a_clean_stop_and_then_a_crash`: the last file is written again, so that no piece of a group stays behind the end.
//! - `rot_in_a_durable_group_is_damage`: and a changed byte in the mark costs nothing.
//! - `a_damaged_checkpoint`: the older one does as well.
//! - `with_threads`: the store as the server runs it, and somebody who reads meanwhile.

#[path = "copies.rs"]
mod copies;

use crate::model::{Depth, Event, Events, Owner, Same, State, compare_store, compare_views};
use crate::sim::{Piece, Random, Sim, What, is_full};
use crate::world::{Repository, Seen, Taste, World, may_answer};
use cbor::Cid;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use store::names;
use store::load::{Load, Refused};
use store::segment::{HEADER, Mark, MARK_SIZE, read_header, read_mark};
use store::view::View;
use store::{Engine, Options, Reads, SubmitError, Ticket};

/// What the sync thread has told the callers.
#[derive(Default)]
struct Told {
    /// This many batches are durable.
    durable: AtomicUsize,
    /// Who was told that it failed.
    failed: AtomicUsize,
    /// Those who still wait.
    waiting: AtomicUsize,
}

struct Run {
    house: House,
    seed: u64,
    random: Random,
    sim: Sim,
    /// What somebody sets now and then.
    clock: Arc<AtomicU64>,
    /// What has passed. It's for `Options::steady`, and only `pass` moves it.
    steady: Arc<AtomicU64>,
    /// How many lines the store has said about itself.
    reports: Arc<AtomicUsize>,
    /// The latest time that the clock ever had.
    latest: u64,
    options: Options,
    engine: Option<Arc<Engine<Sim>>>,
    world: World,
    seen: Vec<Seen>,
    told: Arc<Told>,
    /// Of the last batch.
    last: Option<Ticket>,
    /// The disk has errors, so the store may be closed.
    is_failing: bool,
    /// It has no room, so `Full` may stay the answer.
    is_short: bool,
    /// What the test does to it, for who reads that it failed.
    case: String,
    /// A repository that comes as a whole.
    coming: Option<Coming>,
    counts: Counts,
}

struct Coming {
    load: Load<Sim>,
    account: u32,
    repository: Repository,
    /// What the keys of its rows go on with
    rows: Vec<Vec<u8>>,
    /// After how many batches its top was begun, and whether that is whole.
    begun: Option<(usize, bool)>,
}

/// The rows that come with a repository begin like this, and have this value.
const KIND: &[u8] = b"h/";
const VALUE: &[u8] = b"it came";
/// And some of those are about rows that begin like this.
const ABOUT: &[u8] = b"token/";

/// What becomes of a row that was there: of those that `ABOUT` names another one if a new row is about it, and else some go.
fn changed(key: &[u8], value: &[u8], is_used: bool) -> Option<Vec<u8>> {
    match key.strip_prefix(ABOUT) {
        Some(_) if is_used => Some([b"used ", value].concat()),
        Some(rest) if rest.len() == 2 => None,
        _ => Some(value.to_vec()),
    }
}

#[derive(Default, Debug, Clone, Copy)]
struct Counts {
    /// Repositories that came as a whole, those of which nothing came, and how often a top was begun anew.
    came: usize,
    vain: usize,
    anew: usize,
    batches: usize,
    refused: usize,
    full: usize,
    /// The log's next file wasn't there yet.
    not_yet: usize,
    /// Batches that were refused for lack of room, also after everything was written.
    stuck: usize,
    /// `expect` said no, and with a new view it didn't.
    again: usize,
    /// Too large for the log.
    large: usize,
    crashes: usize,
    kills: usize,
    /// Batches that a crash undid.
    undone: usize,
    /// Batches that were there although nobody was told so.
    lucky: usize,
    /// Crashes while the store was opened.
    in_open: usize,
}

const START_MS: u64 = 1_700_000_000_000;

/// What the housekeeper does.
#[derive(Clone, Copy, PartialEq, Debug)]
enum House {
    /// Only what nobody could write without: the next segment, and the mark.
    Quiet,
    /// Files, bases, checkpoints and the removal of segments, all the time.
    Busy,
}

const HOUSES: [House; 2] = [House::Quiet, House::Busy];

/// Sizes at which everything happens soon.
fn small(house: House, random: &mut Random, clock: &Arc<AtomicU64>, steady: &Arc<AtomicU64>, told: &Arc<AtomicUsize>) -> Options {
    let (clock, steady) = (clock.clone(), steady.clone());
    let into = told.clone();
    let report: store::options::Report = Arc::new(move |_| drop(into.fetch_add(1, Ordering::Relaxed)));
    let busy = |value: u64| if house == House::Busy { value } else { 1 << 50 };
    Options {
        first_position: (1 << 32) + random.below(3) as u64 * 5000,
        segment_bytes: *random.pick(&[64 << 10, 68 << 10, 128 << 10]),
        segment_age_ms: busy(50_000),
        waiting_bytes: 100 << 10,
        group_bytes: *random.pick(&[1000, 8000, 30_000]),
        tail_bytes: busy(*random.pick(&[50_000, 1 << 30])) as usize,
        keep_events_ms: busy(100_000),
        event_bytes: *random.pick(&[1, 3000, 1 << 20]),
        row_bytes: 3000,
        node_bytes: *random.pick(&[0, 5000, 1 << 20]),
        recent_bytes: *random.pick(&[0, 40_000, 1 << 20]),
        forget_after_ms: busy(200_000),
        base_bytes: 6000,
        checkpoint_bytes: busy(100 << 10),
        checkpoint_age_ms: busy(100_000),
        mark_ms: 1000,
        patience_ms: busy(100_000),
        round: 3,
        open_files: *random.pick(&[2, 5, 100]),
        open_bytes: *random.pick(&[0, 2000, 1 << 20]),
        by_hand: true,
        clock: Arc::new(move || clock.load(Ordering::Relaxed)),
        steady: Arc::new(move || steady.load(Ordering::Relaxed)),
        report,
        copier: None,
    }
}

impl Run {
    fn new(house: House, seed: u64) -> Run {
        let mut run = Run::closed(house, seed);
        run.open();
        run
    }

    /// Nothing is on the disk yet.
    fn closed(house: House, seed: u64) -> Run {
        let mut random = Random::new(seed);
        let (clock, steady) = (Arc::new(AtomicU64::new(START_MS)), Arc::<AtomicU64>::default());
        let sim = Sim::new(seed);
        sim.cold(*random.pick(&[0, 30, 256]));
        let taste = Taste {
            // Who writes files checks the digests.
            crafted: house == House::Quiet && random.one_in(2),
            record: *random.pick(&[300, 4000]),
            accounts: *random.pick(&[1, 4, 9]),
            keys: *random.pick(&[5, 40, 300]),
        };
        let reports: Arc<AtomicUsize> = Arc::default();
        let options = small(house, &mut random, &clock, &steady, &reports);
        Run {
            house,
            seed,
            random,
            sim,
            clock,
            steady,
            reports,
            latest: START_MS,
            options,
            engine: None,
            world: World::new(taste),
            seen: Vec::new(),
            told: Arc::default(),
            last: None,
            is_failing: false,
            is_short: false,
            case: String::new(),
            coming: None,
            counts: Counts::default(),
        }
    }

    /// A store that isn't open, for tests that begin many times at the same point. The housekeeper of a busy one has a lot behind him, and ahead.
    fn base(house: House, seed: u64) -> Run {
        let mut run = Run::closed(house, seed);
        if house == House::Busy {
            run.open();
            let operations = *run.random.pick(&[600, 1500, 3000]);
            while run.sim.operations() < operations {
                run.step();
            }
            while run.engine().sync() {}
            run.seen.clear();
            let after = run.sim.crash(run.random.next());
            (run.coming, run.engine) = (None, None);
            run.sim = after;
        }
        run
    }

    /// Another one that is as this one is now, down to the dice.
    fn copy(&self) -> Run {
        assert!(self.engine.is_none() && self.seen.is_empty());
        let clock = Arc::new(AtomicU64::new(self.clock.load(Ordering::Relaxed)));
        let steady = Arc::new(AtomicU64::new(self.steady.load(Ordering::Relaxed)));
        let (time, passed, reports) = (clock.clone(), steady.clone(), Arc::<AtomicUsize>::default());
        let into = reports.clone();
        let report: store::options::Report = Arc::new(move |_| drop(into.fetch_add(1, Ordering::Relaxed)));
        let told = Arc::new(Told::default());
        told.durable.store(self.world.state().batches, Ordering::Relaxed);
        Run {
            house: self.house,
            seed: self.seed,
            random: self.random.clone(),
            sim: self.sim.snapshot(),
            clock,
            steady,
            reports,
            latest: self.latest,
            options: Options {
                clock: Arc::new(move || time.load(Ordering::Relaxed)),
                steady: Arc::new(move || passed.load(Ordering::Relaxed)),
                report,
                ..self.options.clone()
            },
            engine: None,
            world: self.world.clone(),
            seen: Vec::new(),
            told,
            last: None,
            is_failing: false,
            is_short: false,
            case: String::new(),
            coming: None,
            counts: Counts::default(),
        }
    }

    fn engine(&self) -> &Engine<Sim> {
        self.engine.as_ref().unwrap()
    }

    /// Says how to have this again.
    fn must(&self, result: Same, what: &str) {
        if let Err(difference) = result {
            panic!("{:?}, STORE_SEED={}{}, {what}: {difference}\n{}{:?}\n", self.house, self.seed, self.case, self.sim.trace(), self.world.taste);
        }
    }

    fn open(&mut self) {
        match Engine::open_on(self.sim.clone(), &self.options) {
            Ok(engine) => self.engine = Some(Arc::new(engine)),
            Err(error) => self.must(Err(error.to_string()), "it doesn't open"),
        }
    }

    fn is_closed(&mut self) -> bool {
        let answer = self.engine().submit(store::Batch::empty()).err();
        if answer.is_none() {
            self.world.took(&store::Batch::empty());
        }
        answer == Some(SubmitError::Closed)
    }

    fn pass(&mut self, ms: u64) {
        self.steady.fetch_add(ms, Ordering::Relaxed);
        self.set_on(ms);
    }

    /// Somebody sets the clock forwards.
    fn set_on(&mut self, ms: u64) {
        let now = self.clock.fetch_add(ms, Ordering::Relaxed) + ms;
        self.latest = self.latest.max(now);
    }

    /// Events from before this may be gone.
    fn kept_since(&self) -> u64 {
        self.latest.saturating_sub(self.options.keep_events_ms)
    }

    fn durable(&self) -> usize {
        self.told.durable.load(Ordering::Relaxed)
    }

    // ---- Steps

    /// What could make the store full: the disk hasn't taken something, and then the store has said so, or more waits than may. With threads that may have changed since.
    fn may_be_full(&self, batch: &store::Batch) -> bool {
        let figures = self.engine().figures();
        let waits = figures.end.saturating_sub(figures.durable) as usize > self.options.waiting_bytes;
        let has_tail = (figures.tail + 2 * size_of(batch) + 4096) / 2 > self.options.tail_bytes;
        waits || has_tail || self.reports.load(Ordering::Relaxed) > 0 || !self.options.by_hand
    }

    /// Submits a batch. If the store is full, it has room again once everything is written and the housekeeper has done his work, and then the log has its
    /// next file too. What the disk refused is tried again a little later.
    fn offer(&mut self, batch: &store::Batch) -> Result<Ticket, SubmitError> {
        let mut answer = self.engine().submit(batch.clone());
        self.counts.full += (answer == Err(SubmitError::Full)) as usize;
        self.counts.not_yet += (answer == Err(SubmitError::NotYet)) as usize;
        let mut not_yet = 0;
        let mut left = if self.options.by_hand { 4 } else { 0 };
        while left > 0 {
            if !answer.is_err_and(crate::is_for_later) {
                return answer;
            }
            let is_right = answer != Err(SubmitError::Full) || self.may_be_full(batch);
            self.must(if is_right { Ok(()) } else { Err(format!("it is full, with {:?}", self.engine().figures())) }, "submit");
            while self.engine().sync() {}
            // Once the store has failed he does nothing, and doesn't say so.
            let rounds = (0..200).take_while(|_| !self.sim.is_dead() && self.engine().keep() == 0).count();
            assert!(rounds < 200 || self.is_failing || self.sim.is_dead(), "{:?}, STORE_SEED={}: the housekeeper never rests\n{}", self.house, self.seed, self.sim.trace());
            if self.sim.is_dead() {
                return answer;
            }
            answer = self.engine().submit(batch.clone());
            // There is a file now, or the disk hasn't taken it. An old segment may have ended with that one meanwhile, and these are so small that a large batch doesn't fit behind its empty batch.
            not_yet = if answer == Err(SubmitError::NotYet) { not_yet + 1 } else { 0 };
            self.must(if not_yet > 1 { Err("there is still no next file".into()) } else { Ok(()) }, "submit");
            // It may have been full until just now, as the disk didn't take the accounts' files. Then this one is the first that hears of it.
            left -= (not_yet == 0) as usize;
            self.pass(6000);
        }
        for _ in 0..if self.options.by_hand { 0 } else { 20_000 } {
            if !answer.is_err_and(crate::is_for_later) {
                break;
            }
            // The threads do that.
            std::thread::sleep(Duration::from_millis(1));
            self.pass(10);
            answer = self.engine().submit(batch.clone());
        }
        self.counts.stuck += (answer == Err(SubmitError::Full)) as usize;
        answer
    }

    fn submit(&mut self) {
        let now = self.clock.load(Ordering::Relaxed);
        let mut plan = {
            let engine = self.engine.as_ref().unwrap();
            self.world.plan(engine, &self.seen, now, &mut self.random)
        };
        let reserved = self.world.highest.max(self.world.state().unused - 1) + 1;
        let mut faults = self.world.state().faults(&plan.batch, &plan.expect, reserved);
        let mut answer = self.offer(&plan.batch);
        if self.sim.is_dead() {
            return;
        }
        for _ in 0..4 {
            if answer.as_ref().err() != Some(&SubmitError::Conflict) || faults.contains(&SubmitError::Conflict) || plan.expect.is_empty() {
                break;
            }
            // The account has new files, and they don't say when a row was written. Who looks again gets what he wants. If the store is full,
            // the housekeeper may write files between that look and the batch, and then he has to look once more.
            self.counts.again += 1;
            for (batch, plan) in plan.batch.expect.iter_mut().zip(&mut plan.expect) {
                batch.2 = self.engine().view(batch.0, Reads::Wait).unwrap().version();
                plan.2 = self.world.state().batches;
            }
            answer = self.offer(&plan.batch);
            if self.sim.is_dead() {
                return;
            }
        }
        // Whichever try it was in which the log couldn't be written.
        if self.is_failing && answer.as_ref().err() == Some(&SubmitError::Closed) {
            return;
        }
        if answer.as_ref().err() == Some(&SubmitError::Malformed) && size_of(&plan.batch) as u64 > self.options.segment_bytes / 2 {
            // No file of the log has room for it.
            self.counts.large += 1;
            faults.push(SubmitError::Malformed);
        }
        let is_right = may_answer(answer.as_ref().err().copied(), &faults, self.is_failing || self.is_short);
        self.must(if is_right { Ok(()) } else { Err(format!("{:?}, and the faults are {faults:?}", answer.as_ref().err())) }, "submit");
        let Ok(ticket) = answer else {
            self.counts.refused += 1;
            return;
        };
        self.took(ticket, &plan.batch);
    }

    /// The store took this.
    fn took(&mut self, ticket: Ticket, batch: &store::Batch) {
        self.last = Some(ticket);
        self.world.took(batch);
        self.counts.batches += 1;
        let (told, batches, by_hand) = (self.told.clone(), self.world.state().batches, self.options.by_hand);
        told.waiting.fetch_add(1, Ordering::Relaxed);
        self.engine().when_durable(
            ticket,
            Box::new(move |result| {
                told.waiting.fetch_sub(1, Ordering::Relaxed);
                match result {
                    // With threads, who asks about something that is durable already is told at once, and perhaps before another.
                    Ok(()) => assert!(told.durable.fetch_max(batches, Ordering::Relaxed) < batches || !by_hand, "not in the order of the tickets"),
                    Err(_) => drop(told.failed.fetch_add(1, Ordering::Relaxed)),
                }
            }),
        );
    }

    // ---- A repository that comes as a whole

    /// Until there may be room again. With threads nobody else may do their work: the one that syncs ends if somebody has its pen.
    fn wait_a_little(&mut self) {
        if self.options.by_hand {
            while self.engine().sync() {}
            self.engine().keep();
        } else {
            std::thread::sleep(Duration::from_millis(1));
            self.pass(10);
        }
    }

    /// Goes on with it, or begins with one.
    fn come(&mut self) {
        let Some(mut coming) = self.coming.take() else { return self.begin_to_come() };
        let ended = match coming.begun {
            None => match coming.load.end_base(1 + self.random.below(20_000)) {
                Ok(is_whole) if !is_whole || self.random.one_in(3) => Ok(false),
                Ok(_) => coming.load.begin_rows(Some((ABOUT, KIND))).map(|view| {
                    let owner = self.world.state().owners.get(&coming.account);
                    self.must(if owner.is_some_and(|owner| owner.head == view.head()) { Ok(()) } else { Err("another head".into()) }, "the view of a load");
                    coming.begun = Some((self.world.state().batches, false));
                    false
                }),
                Err(error) => Err(error.into()),
            },
            Some((since, false)) => {
                let answer = coming.load.rows(1 + self.random.below(4000), &mut |old| changed(old.key, &old.value, old.is_used));
                answer.map_err(Refused::from).map(|is_whole| {
                    coming.begun = Some((since, is_whole));
                    false
                })
            }
            Some((since, true)) => self.name(&mut coming, since),
        };
        match ended {
            Ok(false) => self.coming = Some(coming),
            Ok(true) => {}
            // There is an answer to that, later.
            Err(Refused::Store(error)) if crate::is_for_later(error) => {
                self.wait_a_little();
                self.coming = Some(coming);
            }
            Err(refused) => {
                self.may_refuse(&refused, Some(coming.account));
                self.counts.vain += 1;
            }
        }
    }

    /// Whether the store may give up a repository for this account, or begin with none.
    fn may_refuse(&self, refused: &Refused, account: Option<u32>) {
        let is_gone = account.is_some_and(|account| !self.world.state().owners.contains_key(&account));
        let (what, is_right) = match refused {
            Refused::Disk(error) => (error.to_string(), self.is_failing || self.is_short || self.sim.is_dead()),
            Refused::Store(SubmitError::Conflict) => ("Conflict".into(), is_gone),
            Refused::Store(SubmitError::Closed) => ("Closed".into(), self.is_failing || self.sim.is_dead()),
            Refused::Store(error) => (format!("{error:?}"), false),
            Refused::Changed => ("Changed".into(), false),
        };
        self.must(if is_right { Ok(()) } else { Err(what) }, "a repository that comes");
    }

    fn begin_to_come(&mut self) {
        let accounts = self.world.accounts();
        if accounts.is_empty() {
            return;
        }
        let account = *self.random.pick(&accounts);
        let repository = self.world.repository(account, &mut self.random);
        let commit = &repository.commit;
        let head = store::Head { commit: commit.cid, rev: commit.rev, data: commit.data };
        let begun = self.engine().load(account, head).and_then(|mut load| {
            load.block(&commit.cid, &commit.commit_block)?;
            for (cid, bytes) in &repository.nodes {
                load.block(cid, bytes)?;
            }
            let mut places: BTreeMap<[u8; 36], u64> = BTreeMap::new();
            for (key, (cid, bytes)) in &repository.records {
                if let Some(&at) = places.get(&cid.to_bytes()) {
                    assert_eq!(load.read(at, 36 + bytes.len())?, [&cid.to_bytes()[..], bytes].concat());
                    load.again(key, cid, bytes, at)?;
                } else {
                    places.insert(cid.to_bytes(), load.record(key, cid, bytes)?);
                }
            }
            load.begin_kind(KIND, VALUE)?;
            Ok(load)
        });
        // As plain numbers they are about nothing, and with a zero and more behind that they are about a row.
        let numbers = (0..self.random.below(30)).map(|_| self.random.below(12).to_string().into_bytes()).collect::<Vec<_>>();
        let rows: Vec<Vec<u8>> = numbers.into_iter().map(|number| if self.random.one_in(3) { number } else { [number, b"\0more".to_vec()].concat() }).collect();
        let begun = begun.and_then(|mut load| rows.iter().try_for_each(|row| load.row(KIND, row)).map(|()| load).map_err(Refused::from));
        match begun {
            Ok(load) => {
                self.coming = Some(Coming { load, account, repository, rows, begun: None });
                // Nobody else may begin with one for this account, and nobody at all for one that there isn't.
                for number in [account, self.world.state().unused] {
                    match self.engine().load(number, head) {
                        Err(Refused::Store(SubmitError::Conflict | SubmitError::Closed)) => {}
                        Err(Refused::Disk(error)) => self.may_refuse(&Refused::Disk(error), None),
                        _ => self.must(Err(format!("account {number}")), "a second repository that comes"),
                    }
                }
            }
            Err(Refused::Store(error)) if crate::is_for_later(error) => {}
            Err(refused) => self.may_refuse(&refused, None),
        }
    }

    /// The end of it: one batch, with some other things in it. `Ok(false)`: the top was made of rows that changed since, so it isn't over.
    fn name(&mut self, coming: &mut Coming, since: usize) -> Result<bool, Refused> {
        let mut batch = store::Batch::empty();
        batch.commits.push(coming.repository.commit.clone());
        for _ in 0..self.random.below(3) {
            let owner = if self.random.one_in(2) { 0 } else { coming.account };
            batch.meta.push(self.world.row(owner, &mut self.random));
        }
        if self.random.one_in(2) {
            let now = self.clock.load(Ordering::Relaxed);
            batch.events.push(self.world.any_event(coming.account, now, &mut self.random));
        }
        // What it means for the model: a commit that deletes all that isn't in it, and brings the rest, and each row as `changed` says.
        let mut whole = batch.clone();
        let is_changed = if let Some(owner) = self.world.state().owners.get(&coming.account) {
            let commit = &mut whole.commits[0];
            commit.new_nodes = coming.repository.nodes.clone();
            let gone = owner.records.keys().filter(|key| !coming.repository.records.contains_key(*key));
            commit.changes = gone.map(|key| store::Change { key: key.clone(), record: None }).collect();
            commit.changes.extend(coming.repository.records.iter().map(|(key, record)| store::Change { key: key.clone(), record: Some(record.clone()) }));
            let mut rows: Vec<(u32, Vec<u8>, Option<Vec<u8>>)> = Vec::new();
            for (key, value) in &owner.rows {
                let is_used = key.strip_prefix(ABOUT).is_some_and(|rest| coming.rows.iter().any(|row| row.starts_with(&[rest, b"\0"].concat())));
                let next = if key.starts_with(KIND) { None } else { changed(key, value, is_used) };
                if next.as_ref() != Some(&**value) {
                    rows.push((coming.account, key.clone(), next));
                }
            }
            rows.extend(coming.rows.iter().map(|row| (coming.account, [KIND, row].concat(), Some(VALUE.to_vec()))));
            rows.append(&mut whole.meta);
            whole.meta = rows;
            owner.written.iter().any(|(key, at)| *at > since && (key.starts_with(KIND) || key.starts_with(ABOUT)))
        } else {
            false
        };
        let faults = self.world.state().faults(&whole, &[], self.world.state().unused);
        let answer = coming.load.submit(batch, &[ABOUT, KIND]);
        match answer {
            Ok(ticket) => {
                self.must(if faults.is_empty() && !is_changed { Ok(()) } else { Err(format!("it was taken: {faults:?}, {is_changed}")) }, "the end of a repository that comes");
                self.took(ticket, &whole);
                self.counts.came += 1;
                Ok(true)
            }
            Err(Refused::Changed) => {
                // If the memory was short the housekeeper has written files of this account, and then nobody can tell.
                self.must(if is_changed || self.house == House::Busy { Ok(()) } else { Err("nothing has changed".into()) }, "the end of a repository that comes");
                coming.begun = None;
                self.counts.anew += 1;
                Ok(false)
            }
            // The account has another commit by now, or is gone.
            Err(Refused::Store(SubmitError::Conflict)) if faults.contains(&SubmitError::Conflict) => {
                self.counts.vain += 1;
                Ok(true)
            }
            Err(refused) => Err(refused),
        }
    }

    fn look(&mut self) {
        let owners = self.world.state().owners.keys().copied().collect::<Vec<_>>();
        let owner = *self.random.pick(&owners);
        let view = |reads| self.engine().view(owner, reads).expect("a view of an account that there is");
        let seen = Seen { cached: view(Reads::Cached), patient: view(Reads::Wait), owner, batches: self.world.state().batches };
        if self.seen.len() == 6 {
            let old = self.random.below(6);
            self.seen.swap_remove(old);
        }
        self.seen.push(seen);
    }

    fn check(&mut self, depth: Depth) {
        // With threads, what is durable changes while this runs. So it waits until all of it is, and nobody submits meanwhile.
        for _ in 0..if self.options.by_hand { 0 } else { 20_000 } {
            if self.durable() == self.world.state().batches || self.sim.is_dead() || self.told.failed.load(Ordering::Relaxed) > 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let state = self.world.state().clone();
        let known = &self.world.history[self.durable()];
        let (durable, deletions) = (known.events, known.deletions.clone());
        // Whoever is told that his batch is durable finds its events, so nothing of them is still to come here.
        let behind = 0;
        let lower = self.world.history[self.durable().saturating_sub(behind)].events;
        let (durable, most) = (lower, durable);
        let moving = !self.options.by_hand;
        let kept_since = self.kept_since();
        let mut events = Events { all: &mut self.world.events, durable: (durable, most), deletions, kept_since, moving };
        let engine = self.engine.as_ref().unwrap();
        let mut result = compare_store(engine, &state, &self.world.dids, &mut events, &mut self.random);
        for (number, owner) in &state.owners {
            if result.is_err() || depth == Depth::Some && self.random.one_in(2) {
                continue;
            }
            let view = |reads| engine.view(*number, reads).expect("a view of an account that there is");
            let dead = self.world.blocks.get(number).map_or(&[][..], |all| all);
            result = compare_views(&view(Reads::Cached), &view(Reads::Wait), owner, dead, &mut self.random, depth)
                .map_err(|text| format!("account {number}: {text}"));
        }
        self.must(result, "now");
        let result = self.check_old(depth);
        self.must(result, "a view from before");
    }

    fn check_old(&mut self, depth: Depth) -> Same {
        for seen in &self.seen {
            let owner = &self.world.history[seen.batches].owners[&seen.owner];
            let dead = self.world.blocks.get(&seen.owner).map_or(&[][..], |all| all);
            compare_views(&seen.cached, &seen.patient, owner, dead, &mut self.random, depth)
                .map_err(|text| format!("account {} after {} batches: {text}", seen.owner, seen.batches))?;
        }
        Ok(())
    }

    fn step(&mut self) {
        match self.random.below(48) {
            40.. => {
                // Mostly a few steps at once, or somebody else would write to the account before its end nearly each time.
                for _ in 0..*self.random.pick(&[1, 4, 40]) {
                    self.come();
                    if self.coming.is_none() {
                        break;
                    }
                }
            }
            0..=20 => self.submit(),
            21..=33 if !self.options.by_hand => std::thread::sleep(Duration::from_micros(self.random.below(200) as u64)),
            21..=29 => drop(self.engine().sync()),
            30..=33 => drop(self.engine().keep()),
            34 => self.check(Depth::Some),
            35..=38 => self.look(),
            _ if self.random.one_in(2) => {
                // Somebody sets it, mostly by a little.
                let ms = *self.random.pick(&[3000, 10_000, 40_000, 150_000]);
                let ms = self.random.below(ms) as u64;
                // Less often forwards, or it would run away.
                if self.random.one_in(3) { self.set_on(ms) } else { drop(self.clock.fetch_sub(ms, Ordering::Relaxed)) }
            }
            _ => {
                let later = self.random.below(40_000) as u64;
                self.pass(later);
            }
        }
    }

    /// Stops the store, and gives the disk as it is then, with the end of the log.
    fn stop(&mut self) -> (Sim, u64) {
        let result = self.engine().close();
        self.must(result.map_err(|error| error.to_string()), "close");
        assert_eq!(self.durable(), self.world.state().batches, "{:?}, STORE_SEED={}: somebody wasn't told", self.house, self.seed);
        self.seen.clear();
        self.coming = None;
        let end = self.engine().figures().durable;
        self.engine = None;
        (self.sim.snapshot(), end)
    }

    /// A round of the housekeeper, with batches of the model submitted in the middle of it, before an operation of the disk. Gives how many.
    fn keep_with_others(&mut self) -> usize {
        let taken: Arc<Mutex<Vec<store::Batch>>> = Arc::default();
        let engine = Arc::downgrade(self.engine.as_ref().unwrap());
        let (into, mut random, accounts) = (taken.clone(), Random::new(self.random.next()), self.world.accounts());
        // `submit` doesn't touch the disk, so it may run under the disk's lock. Only batches without a fault, as a view can't be read here.
        self.sim.watch(Some(Box::new(move |_, path, _| {
            let Some(engine) = engine.upgrade() else { return };
            if accounts.is_empty() {
                return;
            }
            // Mostly the account whose files are being written: its `files` batch then names a top with these batches behind it.
            let its = path.rsplit_once('/').and_then(|it| names::parse_file(it.1)).map(|it| it.0);
            let mut batch = store::Batch::empty();
            let owner = match its.filter(|number| accounts.contains(number)) {
                Some(number) if !random.one_in(4) => number,
                _ => *random.pick(&accounts),
            };
            let key = format!("meanwhile/{}", random.below(8)).into_bytes();
            let length = random.below(40);
            batch.meta.push((owner, key, Some(random.bytes(length))));
            if engine.submit(batch.clone()).is_ok() {
                into.lock().unwrap().push(batch);
            }
        })));
        self.engine().keep();
        self.sim.watch(None);
        let taken: Vec<store::Batch> = std::mem::take(&mut taken.lock().unwrap());
        for batch in &taken {
            // The accounts were there when the round began. One that is gone by now would have been refused.
            let faults = self.world.state().faults(batch, &[], self.world.state().unused);
            self.must(if faults.is_empty() { Ok(()) } else { Err(format!("{faults:?}")) }, "a batch of the watch");
            self.world.took(batch);
            self.counts.batches += 1;
        }
        // Now that they have their places, whoever waits for them can be told.
        if !taken.is_empty() {
            let (told, batches) = (self.told.clone(), self.world.state().batches);
            if let Ok(ticket) = self.engine().submit(store::Batch::empty()) {
                self.world.took(&store::Batch::empty());
                self.counts.batches += 1;
                self.engine().when_durable(
                    ticket,
                    Box::new(move |result| {
                        if result.is_ok() {
                            told.durable.fetch_max(batches + 1, Ordering::Relaxed);
                        }
                    }),
                );
            }
        }
        taken.len()
    }

    /// Once the housekeeper has nothing to do, only files that count are left.
    fn is_tidy(&mut self) {
        self.coming = None;
        while self.engine().sync() {}
        let rounds = (0..200).take_while(|_| self.engine().keep() == 0).count();
        self.seen.clear();
        self.engine().keep();
        let mut seen = BTreeSet::new();
        for path in self.sim.files().into_keys() {
            if let Some(name) = path.strip_prefix("accounts/") {
                let (account, _, is_base) = names::parse_file(&name[3..]).unwrap();
                let counts = self.world.state().owners.contains_key(&account) && seen.insert((account, is_base));
                self.must(if counts { Ok(()) } else { Err(format!("{path} is left, after {rounds} rounds")) }, "tidy");
            }
        }
        let bases = seen.iter().filter(|it| it.1).all(|it| seen.contains(&(it.0, false)));
        self.must(if bases { Ok(()) } else { Err(format!("a base without a top: {seen:?}")) }, "tidy");
    }

    // ---- Ends

    /// The process is over, and `after` is what the next one finds. At least `surely` batches have to be there.
    fn go_on(&mut self, after: Sim, surely: usize) {
        self.seen.clear();
        self.coming = None;
        self.engine = None;
        self.sim = after;
        if self.random.one_in(3) {
            // The power goes again, while the store is opened.
            self.sim.crash_at(Some(1 + self.random.below(30) as u64));
            if Engine::open_on(self.sim.clone(), &self.options).is_err() {
                assert!(self.sim.is_dead(), "{:?}, STORE_SEED={}: it doesn't open\n{}", self.house, self.seed, self.sim.trace());
                self.counts.in_open += 1;
            }
            self.sim = if self.random.one_in(4) { self.sim.kill() } else { self.sim.crash(self.random.next()) };
        }
        self.open();
        self.settle(surely);
        if self.random.one_in(4) {
            // Whatever it found is durable now. So a second start finds just that.
            let batches = self.world.state().batches;
            let after = self.sim.crash(self.random.next());
            self.engine = None;
            self.sim = after;
            self.open();
            self.settle(batches);
            assert_eq!(self.world.state().batches, batches, "{:?}, STORE_SEED={}: a second start finds something else", self.house, self.seed);
        }
    }

    /// Finds out how many batches the store has, and goes on from there.
    fn settle(&mut self, surely: usize) {
        let engine = self.engine.as_ref().unwrap();
        let (batches, events) = match which(engine, &self.world, surely, self.world.state().batches, self.kept_since(), !self.options.by_hand, &mut self.random) {
            Ok(found) => found,
            Err(difference) => return self.must(Err(difference), "after a start"),
        };
        let submitted = self.world.state().batches;
        self.counts.undone += submitted - batches;
        self.counts.lucky += batches - surely;
        self.world.go_back(batches);
        self.world.events = events;
        self.told = Arc::default();
        self.told.durable.store(batches, Ordering::Relaxed);
        self.check(Depth::All);
    }

    fn crash(&mut self) {
        let after = if self.random.one_in(4) {
            self.counts.kills += 1;
            self.sim.kill()
        } else {
            self.counts.crashes += 1;
            self.sim.crash(self.random.next())
        };
        // Its threads end with it. Who was told until then that something is durable was told the truth.
        self.engine = None;
        self.go_on(after, self.durable());
    }

    fn close(&mut self) {
        let result = self.engine().close();
        self.must(result.map_err(|error| error.to_string()), "close");
        assert_eq!(self.durable(), self.world.state().batches, "{:?}, STORE_SEED={}: somebody wasn't told", self.house, self.seed);
        assert_eq!(self.told.waiting.load(Ordering::Relaxed), 0);
        assert_eq!(self.engine().submit(store::Batch::empty()).err(), Some(SubmitError::Closed));
        let after = if self.random.one_in(2) { self.sim.kill() } else { self.sim.crash(self.random.next()) };
        self.go_on(after, self.world.state().batches);
    }
}

/// About what a batch takes in the log, or a little less.
fn size_of(batch: &store::Batch) -> usize {
    let commit = |commit: &store::Commit| {
        let records = commit.changes.iter().map(|it| it.key.len() + it.record.as_ref().map_or(0, |it| 36 + it.1.len())).sum::<usize>();
        commit.commit_block.len() + commit.new_nodes.iter().map(|it| 36 + it.1.len()).sum::<usize>() + records
    };
    let rows = batch.meta.iter().map(|it| it.1.len() + it.2.as_ref().map_or(0, Vec::len)).sum::<usize>();
    rows + batch.commits.iter().map(commit).sum::<usize>() + batch.events.iter().map(|it| it.bytes.len()).sum::<usize>()
}

/// How many of the world's batches a store has that was just opened, and the events with their positions. It has to be `surely` or more, and not
/// more than `most`.
fn which(
    engine: &Engine<Sim>,
    world: &World,
    surely: usize,
    most: usize,
    kept_since: u64,
    moving: bool,
    random: &mut Random,
) -> Result<(usize, Vec<Event>), String> {
    let mut reasons = Vec::new();
    for state in world.history[surely..=most].iter().rev() {
        let mut events = world.events[..state.events].to_vec();
        match is_state(engine, state, world, &mut events, kept_since, moving, random) {
            Ok(()) => return Ok((state.batches, events)),
            Err(reason) => reasons.push(format!("not {}: {reason}", state.batches)),
        }
    }
    // Perhaps it is one that it mustn't be.
    for state in world.history[..surely].iter().rev() {
        let mut events = world.events[..state.events].to_vec();
        if is_state(engine, state, world, &mut events, kept_since, moving, random).is_ok() {
            return Err(format!("it has {} batches, and {surely} were durable", state.batches));
        }
    }
    reasons.truncate(12);
    Err(format!("it is in none of the states that there were, from {surely} batches on:\n    {}", reasons.join("\n    ")))
}

fn is_state(engine: &Engine<Sim>, state: &State, world: &World, events: &mut Vec<Event>, kept_since: u64, moving: bool, random: &mut Random) -> Same {
    for (number, owner) in &state.owners {
        let head = engine.view(*number, Reads::Wait).map(|view| view.head());
        if head != Some(owner.head) {
            return Err(format!("account {number} has another head"));
        }
    }
    let mut events = Events { durable: (state.events, state.events), deletions: state.deletions.clone(), all: events, kept_since, moving };
    compare_store(engine, state, &world.dids, &mut events, random)?;
    for (number, owner) in &state.owners {
        let view = |reads| engine.view(*number, reads).unwrap();
        let dead: &[Cid] = &[];
        compare_views(&view(Reads::Cached), &view(Reads::Wait), owner, dead, random, Depth::Some).map_err(|text| format!("account {number}: {text}"))?;
    }
    Ok(())
}

/// The lives that a test looks at: this many of each kind.
fn lives(first: u64, runs: u64) -> crate::Dice<(House, u64)> {
    let house = std::env::var("STORE_HOUSE").ok();
    let houses = HOUSES.into_iter().filter(|it| house.as_ref().is_none_or(|house| format!("{it:?}") == *house));
    crate::Dice::new(houses.flat_map(|house| crate::numbers(first, runs).into_iter().map(move |seed| (house, seed))).collect())
}

/// Without crashes: whatever is asked, the store answers as the model does. A clean stop loses nothing.
#[test]
fn agrees_with_the_model() {
    let (mut counts, mut tally) = (Counts::default(), Tally::new());
    for (house, seed) in lives(1_000_000, 60) {
        let mut run = Run::new(house, seed);
        for _ in 0..3 {
            for _ in 0..run.random.below(if house == House::Busy { 1500 } else { 300 }) {
                run.step();
            }
            run.check(Depth::All);
            run.close();
        }
        counts.add(&run.counts);
        run.sim.add_tally(&mut tally);
    }
    println!("{counts:?}\n{tally:?}");
    assert!(counts.undone == 0 && counts.lucky == 0);
}

/// Several rounds of work and a crash at any operation.
#[test]
fn any_crash() {
    let (mut counts, mut tally) = (Counts::default(), Tally::new());
    for (house, seed) in lives(2_000_000, 200) {
        let mut run = Run::new(house, seed);
        for _ in 0..5 {
            let within = *run.random.pick(if house == House::Busy { &[3, 200, 1500] } else { &[3, 30, 200] });
            run.sim.crash_at(Some(1 + run.random.below(within) as u64));
            while !run.sim.is_dead() {
                run.step();
            }
            run.crash();
        }
        run.check(Depth::All);
        run.is_tidy();
        run.close();
        counts.add(&run.counts);
        run.sim.add_tally(&mut tally);
    }
    println!("{counts:?}\n{tally:?}");
}

impl Counts {
    fn add(&mut self, other: &Counts) {
        self.batches += other.batches;
        self.came += other.came;
        self.vain += other.vain;
        self.anew += other.anew;
        self.refused += other.refused;
        self.full += other.full;
        self.not_yet += other.not_yet;
        self.stuck += other.stuck;
        self.again += other.again;
        self.large += other.large;
        self.crashes += other.crashes;
        self.kills += other.kills;
        self.undone += other.undone;
        self.lucky += other.lucky;
        self.in_open += other.in_open;
    }
}


/// What a test did, by name.
type Tally = BTreeMap<String, usize>;

fn count(tally: &mut Tally, what: &str) {
    *tally.entry(what.to_string()).or_default() += 1;
}

/// `Write accounts/02/...` is one kind with all others in that folder. Those of the log are told apart.
fn short(kind: &str) -> &str {
    if kind.contains("log/") { kind } else { kind.split('/').next().unwrap() }
}

/// Opens the store on this disk. Everything that was surely durable has to be there, and nothing beyond the first `most` batches, which were
/// submitted by then. Gives the number of batches.
fn opens(run: &mut Run, disk: &Sim, surely: usize, most: usize, what: &str) -> usize {
    let engine = match Engine::open_on(disk.clone(), &run.options) {
        Ok(engine) => engine,
        Err(error) => panic!("{:?}, STORE_SEED={}, {what}: it doesn't open: {error}\n{}", run.house, run.seed, disk.trace()),
    };
    match which(&engine, &run.world, surely, most, run.kept_since(), !run.options.by_hand, &mut run.random) {
        Ok((batches, _)) => batches,
        Err(difference) => panic!("{:?}, STORE_SEED={}, {what}: {difference}\n{}", run.house, run.seed, disk.trace()),
    }
}

/// One life of a store, and a crash before each operation of it. Then a start, and what it finds.
#[test]
fn a_crash_at_every_operation() {
    let mut tally = Tally::new();
    let (mut points, mut starts, mut lucky) = (0, 0, 0);
    for (house, seed) in lives(3_000_000, 10) {
        let mut run = Run::new(house, seed);
        type Taken = Vec<(What, String, Sim, usize, usize)>;
        let taken: Arc<Mutex<Taken>> = Arc::default();
        let submitted: Arc<AtomicUsize> = Arc::default();
        let (into, told, batches) = (taken.clone(), run.told.clone(), submitted.clone());
        let watch = Box::new(move |what, path: &str, snapshot: &dyn Fn() -> Sim| {
            let durable = told.durable.load(Ordering::Relaxed);
            into.lock().unwrap().push((what, path.to_string(), snapshot(), durable, batches.load(Ordering::Relaxed)));
        });
        // It takes a while until the housekeeper has something to remove.
        let (first, most) = if house == House::Busy { (*run.random.pick(&[0, 1000, 3000]), 400) } else { (0, 200) };
        while run.sim.operations() < first {
            run.step();
        }
        submitted.store(run.world.state().batches, Ordering::Relaxed);
        run.sim.watch(Some(watch));
        while taken.lock().unwrap().len() < most {
            run.step();
            submitted.store(run.world.state().batches, Ordering::Relaxed);
        }
        run.sim.watch(None);
        let taken: Vec<_> = taken.lock().unwrap().drain(..).collect();
        for (what, path, disk, durable, submitted) in taken {
            points += 1;
            count(&mut tally, &format!("{what:?} {}", path.split('/').next().unwrap()));
            for round in 0..5 {
                starts += 1;
                let after = if round == 0 { disk.kill() } else { disk.crash(run.random.next()) };
                let batches = opens(&mut run, &after, durable, submitted, &format!("a crash before {what:?} {path}"));
                lucky += (batches > durable) as usize;
            }
        }
    }
    println!("{points} operations, {starts} crashes with a start after each, {lucky} found more than was said to be durable. Before: {tally:?}");
}

/// A group was written, and wasn't synced yet. Some of its sectors have arrived, in any order: then it isn't there at all, unless all of them did.
#[test]
fn a_torn_group() {
    let mut tally = Tally::new();
    let mut groups = 0;
    for (house, seed) in lives(3_100_000, 12) {
        let mut run = Run::base(house, seed);
        run.open();
        run.settle(run.durable());
        let taken: Arc<Mutex<Vec<(Sim, usize, usize)>>> = Arc::default();
        // The first step may already have a sync.
        let submitted = Arc::new(AtomicUsize::new(run.world.state().batches));
        let (into, told, batches) = (taken.clone(), run.told.clone(), submitted.clone());
        run.sim.watch(Some(Box::new(move |what, path, snapshot| {
            // The log's file has the name that it was made with.
            if what == What::Sync && path != "log/mark" {
                into.lock().unwrap().push((snapshot(), told.durable.load(Ordering::Relaxed), batches.load(Ordering::Relaxed)));
            }
        })));
        for _ in 0..150 {
            run.step();
            submitted.store(run.world.state().batches, Ordering::Relaxed);
        }
        run.sim.watch(None);
        for (disk, durable, submitted) in taken.lock().unwrap().drain(..) {
            let torn = disk.files().into_keys().filter(|path| path.ends_with(".log")).find(|path| !disk.unsynced(path).is_empty());
            let Some(path) = torn else { continue };
            groups += 1;
            let sectors = disk.unsynced(&path);
            let n = sectors.len();
            let whole = disk.bytes(&path);
            let all = opens(&mut run, &disk.torn(&path, |_| Piece::New), durable, submitted, "the whole group");
            // As many as are durable, or more, if those after them do nothing.
            let none = opens(&mut run, &disk.torn(&path, |_| Piece::Old), durable, submitted, "none of the group");
            let nothing_new = opens(&mut run, &disk.torn(&path, |_| Piece::Old), durable, durable, "none of the group");
            assert_eq!(nothing_new, durable);

            // By its place in the group: has it arrived?
            let mut cases: Vec<(&str, Vec<bool>)> = Vec::new();
            let borders: Vec<usize> = if n <= 8 { (0..n).collect() } else { (0..8).map(|_| run.random.below(n)).collect() };
            for border in borders {
                cases.push(("only the first ones", (0..n).map(|i| i < border).collect()));
                cases.push(("only the last ones", (0..n).map(|i| i > border).collect()));
                cases.push(("all but one", (0..n).map(|i| i != border).collect()));
                cases.push(("only one", (0..n).map(|i| i == border).collect()));
                cases.push(("any", (0..n).map(|_| run.random.one_in(2)).collect()));
            }
            for (name, there) in cases {
                let garbage = run.random.below(4);
                let mut random = Random::new(run.random.next());
                let after = disk.torn(&path, |sector| {
                    if there[sectors.iter().position(|it| *it == sector).unwrap()] {
                        return Piece::New;
                    }
                    match garbage {
                        0 => Piece::Garbage(Box::new(random.bytes(512).try_into().unwrap())),
                        1 => {
                            // What another sector of the group has.
                            let from = *random.pick(&sectors) * 512;
                            let mut bytes = whole[from..whole.len().min(from + 512)].to_vec();
                            bytes.resize(512, 0);
                            Piece::Garbage(Box::new(bytes.try_into().unwrap()))
                        }
                        _ => Piece::Old,
                    }
                });
                count(&mut tally, name);
                let is_whole = after.bytes(&path) == whole;
                let batches = opens(&mut run, &after, durable, submitted, name);
                if is_whole {
                    count(&mut tally, "but nothing was missing");
                    assert_eq!(batches, all, "{house:?}, STORE_SEED={seed}, {name}: the group arrived");
                } else {
                    assert_eq!(batches, none, "{house:?}, STORE_SEED={seed}, {name}: from a group that isn't whole, and {durable} are durable");
                }
            }
        }
    }
    println!("{groups} groups, torn: {tally:?}");
}

/// From one operation on the disk has no room, or little. This is done for each operation of a life. Nothing is lost, and when there is room again,
/// the store takes batches again, after another start or without one.
#[test]
fn a_full_disk_at_every_operation() {
    let mut tally = Tally::new();
    for (house, seed) in lives(3_200_000, 3) {
        let steps = 120;
        let base = Run::base(house, seed);
        let operations = {
            let mut run = base.copy();
            run.open();
            run.settle(0);
            (0..steps).for_each(|_| run.step());
            run.sim.operations()
        };
        for at in 1..=operations {
            let mut run = base.copy();
            let mut own = Random::new(at);
            run.sim.full_at(at, *own.pick(&[0, 0, 5000, 100_000]));
            run.case = format!(", full from {at} on");
            count(&mut tally, "runs");
            if let Err(error) = Engine::open_on(run.sim.clone(), &run.options).map(|engine| run.engine = Some(Arc::new(engine))) {
                run.must(if is_full(&error) { Ok(()) } else { Err(error.to_string()) }, "a full disk while it is opened");
                count(&mut tally, "no room for the first start");
                if own.one_in(2) {
                    run.sim = run.sim.crash(own.next());
                }
                run.sim.room(None);
                run.open();
            }
            run.settle(run.durable());
            run.is_short = true;
            for _ in 0..steps {
                run.step();
            }
            assert!(!run.is_closed(), "{house:?}, STORE_SEED={seed}, full at {at}: a full disk closes the store\n{}", run.sim.trace());
            if run.counts.stuck > 0 {
                count(&mut tally, "answered Full while there was no room");
            }
            run.check(Depth::Some);
            if own.one_in(2) {
                // A start on a full disk. It may say that there isn't enough, but not once the spare file is there.
                let durable = run.durable();
                let room = if own.one_in(2) { 0 } else { own.below(150_000) };
                run.seen.clear();
                let after = if own.one_in(2) { run.sim.kill() } else { run.sim.crash(own.next()) };
                (run.coming, run.engine) = (None, None);
                run.sim = after;
                run.sim.room(Some(room));
                let has_spare = run.sim.files().contains_key(names::SPARE);
                match Engine::open_on(run.sim.clone(), &run.options) {
                    Ok(engine) => {
                        count(&mut tally, "started without room");
                        run.engine = Some(Arc::new(engine));
                        run.settle(durable);
                        run.sim.room(None);
                    }
                    Err(error) => {
                        assert!(is_full(&error) && !has_spare, "{house:?}, STORE_SEED={seed}, full at {at}: {error}\n{}", run.sim.trace());
                        count(&mut tally, "no room to start");
                        run.sim = if own.one_in(2) { run.sim.kill() } else { run.sim.crash(own.next()) };
                        run.sim.room(None);
                        run.open();
                        run.settle(durable);
                    }
                }
            } else {
                run.sim.room(None);
            }
            // There is room again. What wasn't tried again for a while is tried now.
            run.pass(120_000);
            run.is_short = false;
            let before = run.counts.batches;
            for _ in 0..30 {
                run.step();
            }
            assert!(run.counts.batches > before);
            run.crash();
        }
    }
    println!("{tally:?}");
}

/// One operation fails, and the disk goes on. This is done for each operation of a life. If it was the log's, the store closes: from then on
/// whoever waits hears of an error, nobody hears that something is durable, and the next start has all that was said to be.
#[test]
fn a_failure_at_every_operation() {
    let mut tally = Tally::new();
    for (house, seed) in lives(3_300_000, 4) {
        let steps = 120;
        let kinds: Arc<Mutex<Vec<String>>> = Arc::default();
        let base = Run::base(house, seed);
        {
            let mut run = base.copy();
            let into = kinds.clone();
            run.sim.watch(Some(Box::new(move |what, path, _| into.lock().unwrap().push(format!("{what:?} {path}")))));
            run.open();
            run.settle(run.durable());
            // The same as below: each look whether it is closed is a batch.
            for _ in 0..steps {
                assert!(!run.is_closed());
                run.step();
            }
        }
        let kinds = kinds.lock().unwrap().clone();
        for (at, kind) in kinds.iter().enumerate() {
            let mut run = base.copy();
            let mut own = Random::new(at as u64);
            run.sim.fail_at(Some(at as u64 + 1));
            run.case = format!(", {}. {kind} fails", at + 1);
            run.is_failing = true;
            count(&mut tally, "runs");
            match Engine::open_on(run.sim.clone(), &run.options) {
                Ok(engine) => run.engine = Some(Arc::new(engine)),
                Err(_) => {
                    count(&mut tally, &format!("no start: {}", short(kind)));
                    run.sim = if own.one_in(2) { run.sim.kill() } else { run.sim.crash(own.next()) };
                    run.open();
                }
            }
            run.settle(run.durable());
            let mut done = 0;
            while done < steps && !run.is_closed() {
                run.step();
                done += 1;
            }
            let durable = run.durable();
            if done < steps {
                count(&mut tally, &format!("closed: {}", short(kind)));
                assert_eq!(run.told.waiting.load(Ordering::Relaxed), 0, "{house:?}, STORE_SEED={seed}, {kind} fails: somebody still waits");
                for _ in 0..3 {
                    assert!(!run.engine().sync(), "{house:?}, STORE_SEED={seed}, {kind} fails: it writes again");
                    run.engine().keep();
                }
                // Who asks later hears it too. What was durable stays so.
                let (late, is_told) = (Arc::new(AtomicUsize::new(0)), run.told.failed.load(Ordering::Relaxed) > 0);
                if is_told {
                    let answer = late.clone();
                    let last = run.last.unwrap();
                    run.engine().when_durable(last, Box::new(move |result| answer.store(1 + result.is_ok() as usize, Ordering::Relaxed)));
                    count(&mut tally, "waiters got an error");
                    assert_eq!(late.load(Ordering::Relaxed), 1);
                }
                run.check(Depth::Some);
                assert!(run.engine().close().is_err() && run.engine().close().is_err(), "{house:?}, STORE_SEED={seed}, {kind} fails: closed without an error");
                assert_eq!(run.durable(), durable, "{house:?}, STORE_SEED={seed}, {kind} fails: something is durable after that");
            } else {
                count(&mut tally, &format!("goes on: {}", short(kind)));
            }
            run.is_failing = false;
            run.crash();
            for _ in 0..20 {
                run.step();
            }
            run.close();
        }
    }
    println!("{tally:?}");
}

/// The power goes at each operation of a start, then at each operation of the next start, and then at some of a third one.
#[test]
fn a_start_that_crashes() {
    let (mut firsts, mut seconds, mut thirds, mut finished) = (0, 0, 0, 0);
    for (house, seed) in lives(3_400_000, 6) {
        let again = |disk: &Sim, random: &mut Random| if random.one_in(5) { disk.kill() } else { disk.crash(random.next()) };
        let mut run = Run::base(house, seed);
        // The first seed has a store that was never there.
        if seed % 6 != 0 || house == House::Busy {
            run.open();
            run.settle(run.durable());
            run.sim.crash_at(Some(20 + run.random.below(150) as u64));
            while !run.sim.is_dead() {
                run.step();
            }
        }
        let surely = run.durable();
        let disk = again(&run.sim, &mut run.random);
        run.seen.clear();
        (run.coming, run.engine) = (None, None);
        // Opens it with a crash at this operation, or later if it comes to an end before that. Then what it found is durable. Gives what the next
        // one finds.
        let mut start = |run: &mut Run, disk: &Sim, at: u64, surely: &mut usize| -> (bool, Sim) {
            disk.crash_at(Some(at));
            match Engine::open_on(disk.clone(), &run.options) {
                Ok(engine) => {
                    disk.crash_at(None);
                    let found = which(&engine, &run.world, *surely, run.world.state().batches, run.kept_since(), !run.options.by_hand, &mut run.random);
                    let found = found.unwrap_or_else(|difference| panic!("{house:?}, STORE_SEED={seed}: {difference}\n{}", disk.trace()));
                    *surely = found.0;
                    finished += 1;
                    (true, again(disk, &mut run.random))
                }
                Err(error) => {
                    assert!(disk.is_dead(), "{house:?}, STORE_SEED={seed}: it doesn't open: {error}\n{}", disk.trace());
                    (false, again(disk, &mut run.random))
                }
            }
        };
        for first in 1.. {
            firsts += 1;
            let (one, mut surely) = (disk.snapshot(), surely);
            let (is_done, one) = start(&mut run, &one, first, &mut surely);
            for second in 1.. {
                seconds += 1;
                let (two, mut surely) = (one.snapshot(), surely);
                let (is_done, two) = start(&mut run, &two, second, &mut surely);
                for _ in 0..2 {
                    thirds += 1;
                    let (three, mut surely) = (two.crash(run.random.next()), surely);
                    let third = 1 + run.random.below(25) as u64;
                    let (_, last) = start(&mut run, &three, third, &mut surely);
                    let most = run.world.state().batches;
                    opens(&mut run, &last, surely, most, "the start after three that crashed");
                }
                if is_done {
                    break;
                }
            }
            if is_done {
                break;
            }
        }
    }
    println!("crashes in the first start: {firsts}, in the second: {seconds}, in the third: {thirds}. {finished} of these starts came to an end before");
}

/// The disk is full, the store says so, and the process dies. A start then takes no more room than there is, also after one that crashed at any of its
/// operations: the spare file has the room, or the file that it replaced has left as much. And then the housekeeper makes another spare one.
#[test]
fn a_start_on_a_full_disk() {
    let (mut starts, mut crashed, mut used, mut seconds, mut stuck) = (0, 0, 0, 0, 0);
    let spare = |disk: &Sim| disk.files().contains_key(names::SPARE);
    for (house, seed) in lives(5_100_000, 6) {
        let mut run = Run::base(house, seed);
        run.open();
        run.settle(run.durable());
        run.engine().keep();
        assert!(spare(&run.sim));
        for _ in 0..run.random.below(100) {
            run.step();
        }
        run.sim.room(Some(0));
        run.is_short = true;
        let limit = run.sim.taken();
        for _ in 0..300 {
            run.step();
            assert!(spare(&run.sim), "{house:?}, STORE_SEED={seed}: the spare file is gone\n{}", run.sim.trace());
        }
        stuck += run.counts.stuck;
        let surely = run.durable();
        let disk = if run.random.one_in(2) { run.sim.kill() } else { run.sim.crash(run.random.next()) };
        run.seen.clear();
        (run.coming, run.engine) = (None, None);
        // Opens it on a disk that is as full as before, with a crash at this operation, or later if it comes to an end before that. Then what it found is
        // durable, and the housekeeper gets some time. Gives what the next one finds.
        let mut start = |run: &mut Run, disk: &Sim, at: u64, surely: &mut usize| -> (bool, Sim) {
            assert!(disk.taken() <= limit);
            disk.room(Some(limit - disk.taken()));
            disk.crash_at(Some(at));
            starts += 1;
            let is_done = match Engine::open_on(disk.clone(), &run.options) {
                Ok(engine) => {
                    disk.crash_at(None);
                    used += !spare(disk) as usize;
                    let found = which(&engine, &run.world, *surely, run.world.state().batches, run.kept_since(), false, &mut run.random);
                    let found = found.unwrap_or_else(|difference| panic!("{house:?}, STORE_SEED={seed}: {difference}\n{}", disk.trace()));
                    *surely = found.0;
                    if run.random.one_in(2) {
                        engine.keep();
                        assert!(spare(disk), "{house:?}, STORE_SEED={seed}: there is no other spare file\n{}", disk.trace());
                    }
                    true
                }
                Err(error) => {
                    assert!(disk.is_dead(), "{house:?}, STORE_SEED={seed}: it doesn't open: {error}\n{}", disk.trace());
                    crashed += 1;
                    false
                }
            };
            (is_done, if run.random.one_in(5) { disk.kill() } else { disk.crash(run.random.next()) })
        };
        for first in 1.. {
            let (one, mut surely) = (disk.snapshot(), surely);
            let (is_done, one) = start(&mut run, &one, first, &mut surely);
            for second in 1.. {
                seconds += 1;
                let (two, mut surely) = (one.snapshot(), surely);
                let (is_done, two) = start(&mut run, &two, second, &mut surely);
                let (_, last) = start(&mut run, &two, u64::MAX, &mut surely);
                if second % 5 == 0 {
                    let most = run.world.state().batches;
                    opens(&mut run, &last, surely, most, "a start with room after some without");
                }
                if is_done {
                    break;
                }
            }
            if is_done {
                break;
            }
        }
    }
    println!("{starts} starts on a full disk: {crashed} crashed, {used} took the spare file. {seconds} were the second, and {stuck} batches were refused before");
    crate::enough!(used > 0 && crashed > 0 && stuck > 0);
}

/// Of the two checkpoints the newer one can't be read, whichever byte it is that changed. Then a start takes the older one, and the log still has
/// all that came after that. The store finds the same and goes on, and if the other one is damaged after the next checkpoint, again.
#[test]
fn a_damaged_checkpoint() {
    let (mut damaged, mut both, mut again) = (0, 0, 0);
    for (house, seed) in lives(3_600_000, 25).filter(|life| life.0 == House::Busy) {
        let mut run = Run::base(house, seed);
        for _ in 0..4 {
            let indexes: Vec<(String, usize)> = run.sim.files().into_iter().filter(|it| it.0.ends_with(".index")).collect();
            let batches = run.world.state().batches;
            if let Some((newest, length)) = &run.sim.spare_checkpoint() {
                for _ in 0..20 {
                    damaged += 1;
                    let disk = run.sim.snapshot();
                    disk.flip(newest, run.random.below(*length), 1 << run.random.below(8));
                    opens(&mut run, &disk, batches, batches, "a damaged checkpoint");
                    // If the other one is damaged too, the store either says so, or has everything.
                    let disk = run.sim.snapshot();
                    for (path, length) in &indexes {
                        disk.flip(path, run.random.below(*length), 1 << run.random.below(8));
                    }
                    match Engine::open_on(disk.clone(), &run.options) {
                        Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::InvalidData, "{error}"),
                        Ok(engine) => {
                            let found = which(&engine, &run.world, batches, batches, run.kept_since(), !run.options.by_hand, &mut run.random);
                            run.must(found.map(drop), "two damaged checkpoints");
                            both += 1;
                        }
                    }
                }
                run.sim.flip(newest, run.random.below(*length), 1 << run.random.below(8));
                again += 1;
            }
            // It goes on with that one, until there are others.
            run.open();
            run.settle(batches);
            for _ in 0..run.random.below(1000) {
                run.step();
            }
            while run.engine().sync() {}
            run.seen.clear();
            let after = run.sim.crash(run.random.next());
            (run.coming, run.engine) = (None, None);
            run.sim = after;
        }
    }
    println!("{damaged} damaged checkpoints, {again} of them left in a store that went on. With both of them damaged, {both} starts still had everything");
    crate::enough!(damaged > 0);
}

/// The two marks of a disk, the newest first, with the offset of each. One that can't be read is left out.
fn marks(disk: &Sim) -> Vec<(u64, Mark)> {
    let name = disk.files().into_keys().find(|path| path.ends_with(".log")).expect("a segment");
    let header = read_header(&disk.bytes(&name)).expect("the header of the first segment");
    let bytes = disk.bytes("log/mark");
    let mut found: Vec<(u64, Mark)> = Vec::new();
    for at in [0, 4096] {
        let place = bytes.get(at..at + MARK_SIZE).and_then(|bytes| read_mark(&header.secret, bytes));
        found.extend(place.map(|mark| (at as u64, mark)));
    }
    found.sort_by_key(|it| u64::MAX - it.1.counter);
    found
}

/// If the newest mark of this disk says that the log is at rest, nothing may stand at or behind what it calls the end: the proof counts on one torn group and zeros there. Gives whether it says so.
fn is_surely_at_rest(image: &Sim, case: &str) -> bool {
    let Some((_, newest)) = marks(image).first().copied() else { return false };
    if !newest.is_clean {
        return false;
    }
    let at = newest.synced.position();
    for name in image.files().into_keys().filter(|path| path.ends_with(".log")) {
        let first = names::parse_segment(name.strip_prefix("log/").unwrap()).expect("a name of a segment");
        let bytes = image.bytes(&name);
        let from = HEADER + at.saturating_sub(first) as usize;
        let is_empty = first >= at || bytes.get(from..).is_none_or(|rest| rest.iter().all(|byte| *byte == 0));
        assert!(is_empty, "{case}: a clean mark at {at}, and {name} says more\n{}", image.trace());
    }
    true
}

/// `log/mark` itself: what it says has to be true, and the two places are never in one page. A keyed sum makes a wrong answer out of an old group
/// improbable, so only a test that reads the file sees whether the clean mark was cleared.
#[test]
fn the_mark_tells_the_truth() {
    let (mut clean, mut images, mut resting, mut moments) = (0, 0, 0, 0);
    for (house, seed) in lives(4_100_000, 10) {
        let case = format!("{house:?}, STORE_SEED={seed}");
        let mut run = Run::base(house, seed);
        run.open();
        run.settle(run.durable());
        for _ in 0..4 {
            for _ in 0..20 + run.random.below(80) {
                run.step();
                // The housekeeper says so too, once nobody writes any more. Whenever a crash comes, it is true.
                if run.random.one_in(4) {
                    let copy = run.sim.snapshot();
                    let image = if run.random.one_in(3) { copy.kill() } else { copy.crash(run.random.next()) };
                    moments += 1;
                    resting += is_surely_at_rest(&image, &case) as usize;
                }
            }
            // Both places are in use, and each start that finds the log as a crash left it writes them in turn.
            let both = marks(&run.sim);
            let what = |mark: &Mark| (mark.counter, mark.synced.position(), mark.is_clean);
            let is_apart = both.len() == 2 && both[0].0 != both[1].0 && both[0].1.counter == both[1].1.counter + 1;
            let difference = format!("the marks are {:?}", both.iter().map(|it| (it.0, what(&it.1))).collect::<Vec<_>>());
            run.must(if is_apart { Ok(()) } else { Err(difference) }, "the two places of the mark");

            // A clean stop says so, at the end of the log.
            let batches = run.world.state().batches;
            let (disk, end) = run.stop();
            let newest = marks(&disk)[0].1;
            let is_clean = newest.is_clean && newest.synced.position() == end;
            run.must(if is_clean { Ok(()) } else { Err(format!("{:?} after a clean stop at {end}", what(&newest))) }, "the mark");
            run.go_on(disk, batches);

            // From the first group of a new process on, no crash may leave a mark that says it was clean. A batch that is refused writes none.
            let before = run.engine().figures().durable;
            for _ in 0..100 {
                run.submit();
                while run.engine().sync() {}
                if run.engine().figures().durable > before {
                    break;
                }
            }
            // Neither place may still say that the store was stopped cleanly: a torn write could bring an old answer back.
            let stale: Vec<u64> = marks(&run.sim).iter().filter(|it| it.1.is_clean).map(|it| it.0).collect();
            run.must(if stale.is_empty() { Ok(()) } else { Err(format!("{stale:?} still say so")) }, "a clean mark after a group was written");
            for _ in 0..6 {
                // Of a copy, so that the store goes on here.
                let copy = run.sim.snapshot();
                let image = if run.random.one_in(3) { copy.kill() } else { copy.crash(run.random.next()) };
                images += 1;
                if !is_surely_at_rest(&image, &case) {
                    continue;
                }
                clean += 1;
                run.seen.clear();
                (run.coming, run.engine) = (None, None);
                run.sim = image;
                run.open();
                run.settle(run.durable());
                break;
            }
        }
        run.check(Depth::All);
        run.close();
    }
    println!("{images} images after a crash, {clean} of them with a mark that calls itself clean, and {resting} of {moments} at other moments");
    crate::enough!(resting > 20);
}

/// A group that was synced is gone: the last page of the log is zeros. What the mark or the newest checkpoint said was durable has to be there
/// after the start, or the start has to refuse. A checkpoint may know more than the mark, as it waits for the batches that it holds.
#[test]
fn a_group_that_was_synced_is_gone() {
    let (mut cut, mut refused, mut failed, mut checkpoints) = (0, 0, 0, 0);
    for (house, seed) in lives(4_000_000, 14) {
        let mut run = Run::base(house, seed);
        run.open();
        run.settle(run.durable());
        for round in 0..6 {
            for _ in 0..20 + run.random.below(120) {
                run.step();
            }
            // Two are kept, so only the newest one's name says that another was written.
            let indexes = |run: &Run| run.sim.files().into_keys().filter(|path| path.ends_with(".index")).next_back();
            let (before, is_clean) = (indexes(&run), round % 3 == 0);
            // The newest groups are always read by the replay, which begins where the newest checkpoint does.
            let may_fail = round % 3 != 2;
            if round % 3 == 2 {
                // A checkpoint knows what the mark doesn't: these batches are written and synced while it is made.
                for _ in 0..1 + run.random.below(4) {
                    run.submit();
                }
                // Long enough for a checkpoint to be due. The round writes the mark first, with what was durable before these batches.
                run.pass(run.options.checkpoint_age_ms + 2 * run.options.mark_ms);
                run.engine().keep();
                if indexes(&run) == before || run.durable() != run.world.state().batches {
                    continue;
                }
                checkpoints += 1;
            } else {
                // Everything is written, and then the mark says so.
                while run.engine().sync() {}
                run.pass(2 * run.options.mark_ms);
                run.engine().keep();
                while run.engine().sync() {}
            }
            let batches = run.world.state().batches;
            assert_eq!(run.durable(), batches);
            // The process has to be gone before another one opens the store.
            let disk = if is_clean { run.stop().0 } else { run.sim.snapshot().kill() };
            for _ in 0..3 {
                let copy = disk.snapshot();
                let path = last_segment(&copy);
                let bytes = copy.bytes(&path);
                let Some(end) = bytes.iter().rposition(|byte| *byte != 0) else { continue };
                // The last page that anything was written to, and sometimes the one before it too.
                let page = end / 4096 - run.random.below(2).min(end / 4096);
                for at in page * 4096..=end {
                    if bytes[at] != 0 {
                        copy.flip(&path, at, bytes[at]);
                    }
                }
                cut += 1;
                let said = run.reports.load(Ordering::Relaxed);
                match Engine::open_on(copy.clone(), &run.options) {
                    Ok(engine) => {
                        let found = which(&engine, &run.world, batches, batches, run.kept_since(), false, &mut run.random);
                        // The page may hold a record or an event of a group that the replay doesn't read, as one before the newest checkpoint.
                        // Its own sum then says that it can't be read, and the store says a line about it. The batches are all there.
                        let fails = found.as_ref().err().is_some_and(|it| it.contains("Failed") || it.contains("failed"));
                        if fails && may_fail {
                            let is_told = run.reports.load(Ordering::Relaxed) > said;
                            assert!(is_told, "{house:?}, STORE_SEED={seed}, {path}: nobody is told that a read failed");
                            failed += 1;
                            continue;
                        }
                        if let Err(difference) = found {
                            panic!("{house:?}, STORE_SEED={seed}, the last page of {path} is gone: {difference}\n{}", copy.trace());
                        }
                        assert!(may_fail, "{house:?}, STORE_SEED={seed}: a start that lacks what a checkpoint waited for\n{}", copy.trace());
                    }
                    Err(error) => {
                        let kind = error.kind();
                        assert_eq!(kind, std::io::ErrorKind::InvalidData, "{house:?}, STORE_SEED={seed}, {path}: {error}");
                        refused += 1;
                    }
                }
            }
            if is_clean {
                run.go_on(disk, batches);
            }
        }
        run.check(Depth::All);
        run.close();
    }
    println!(
        "{cut} logs without their last page: {refused} refused, {failed} opened where a read of the page fails. {checkpoints} rounds where a checkpoint knew more than the mark"
    );
    crate::enough!(cut > 0 && refused > 0 && checkpoints > 0);
}

/// After a clean stop a start writes the last file again, as a crash before the next sync leaves pieces of a group behind the end. A new group
/// stands where they were, and the start after that must find a store in order, not damage.
#[test]
fn a_clean_stop_and_then_a_crash() {
    let (mut starts, mut torn) = (0, 0);
    for (house, seed) in lives(3_900_000, 14) {
        let mut run = Run::base(house, seed);
        run.open();
        run.settle(run.durable());
        for _ in 0..30 {
            for _ in 0..1 + run.random.below(8) {
                run.submit();
            }
            // A clean stop, so the mark says that everything is durable. Then everything that follows is new.
            if run.random.one_in(4) {
                run.close();
                starts += 1;
            }
            for _ in 0..1 + run.random.below(4) {
                run.submit();
            }
            // The power goes while the group is written, so pieces of it may stay behind the end of the log.
            let before = run.sim.snapshot();
            run.sim.crash_at(Some(1 + run.random.below(2) as u64));
            while run.engine().sync() {}
            if !run.sim.is_dead() {
                run.sim.crash_at(None);
                continue;
            }
            torn += (before.bytes(&last_segment(&before)) != run.sim.bytes(&last_segment(&run.sim))) as usize;
            run.crash();
            starts += 1;
        }
        run.check(Depth::All);
        run.close();
    }
    println!("{starts} starts after a clean stop or a crash, {torn} of them with a group that was being written");
    crate::enough!(torn > 0);
}

/// The newest file of the log.
fn last_segment(disk: &Sim) -> String {
    disk.files().into_keys().filter(|path| path.ends_with(".log")).next_back().expect("a segment")
}

/// Each way to read a header that isn't ours: another version wrote it, somebody else did, or it is damaged. Only the first isn't damage, and the owner is told which
/// format it is. None of these starts changes anything.
#[test]
fn a_header_that_is_not_ours() {
    let all = |disk: &Sim| -> Vec<(String, Arc<Vec<u8>>)> { disk.files().into_keys().map(|path| (path.clone(), disk.bytes(&path))).collect() };
    let (mut with_leftovers, mut starts) = (0, 0);
    for (house, seed) in lives(4_600_000, 6) {
        let run = Run::base(house, seed);
        with_leftovers += run.sim.files().contains_key("log/next") as u32;
        let mut start = |path: &str, changes: &[(usize, u8)]| {
            let disk = run.sim.snapshot();
            for &(at, change) in changes {
                disk.flip(path, at, change);
            }
            let before = all(&disk);
            let error = Engine::open_on(disk.clone(), &run.options).err().expect("it opened");
            assert!(all(&disk) == before, "{house:?}, STORE_SEED={seed}, {path}, {changes:?}: something was changed");
            starts += 1;
            (error.kind(), error.to_string())
        };
        for path in run.sim.files().into_keys().filter(|path| path.ends_with(".log")) {
            // Whatever a later version may write behind the first bytes, one byte is enough here.
            for (format, change) in [('3', 1), ('1', 3), ('A', b'2' ^ b'A')] {
                let (kind, text) = start(&path, &[(3, change), (4, 1)]);
                assert_eq!(kind, std::io::ErrorKind::Unsupported, "{text}");
                assert!(text.contains(&format!("{path} has format {format}")) && text.contains("nothing was changed") && !text.contains("damaged"), "{text}");
            }
            let foreign = [vec![(0, 0xff), (3, 1), (4, 1)]];
            let header = run.sim.bytes(&path)[..56].to_vec();
            // If the last bytes are zero already, that changes nothing.
            let zeros = (0..55).map(|from| (from..56).map(|at| (at, header[at])).filter(|it| it.1 != 0).collect()).filter(|changes: &Vec<(usize, u8)>| !changes.is_empty());
            let flipped = (0..56 * 8).map(|bit| vec![(bit / 8, 1 << (bit % 8))]);
            for changes in foreign.into_iter().chain(zeros).chain(flipped) {
                let (kind, text) = start(&path, &changes);
                assert_eq!(kind, std::io::ErrorKind::InvalidData, "{changes:?}: {text}");
                assert!(text.contains("is damaged"), "{changes:?}: {text}");
            }
        }
    }
    println!("{starts} starts, {with_leftovers} lives with a file that a start removes");
    crate::enough!(with_leftovers > 0);
}

/// A changed byte in a part of the log that was promised durable makes `open` say that the store is damaged. It never gives an older state back:
/// that is what the floor in `recover` is for. A changed byte in the mark costs nothing, as the other place holds.
#[test]
fn rot_in_a_durable_group_is_damage() {
    let mut tally = Tally::new();
    for (house, seed) in lives(3_700_000, 8) {
        let mut run = Run::base(house, seed);
        run.open();
        run.settle(run.durable());
        for _ in 0..50 + run.random.below(250) {
            run.step();
        }
        // Everything is written and synced, and the mark says so.
        while run.engine().sync() {}
        run.pass(2 * run.options.mark_ms);
        run.engine().keep();
        let batches = run.world.state().batches;
        assert_eq!(run.durable(), batches);
        run.seen.clear();
        let after = if run.random.one_in(2) { run.sim.kill() } else { run.sim.crash(run.random.next()) };
        (run.coming, run.engine) = (None, None);
        run.sim = after;
        let files: Vec<String> = run.sim.files().into_keys().filter(|path| path.starts_with("log/")).collect();
        for _ in 0..40 {
            let disk = run.sim.snapshot();
            let path = run.random.pick(&files).clone();
            let bytes = disk.bytes(&path);
            // Behind the last byte that isn't zero nothing was ever written.
            let Some(end) = bytes.iter().rposition(|byte| *byte != 0) else { continue };
            let at = run.random.below(end + 1);
            disk.flip(&path, at, 1 << run.random.below(8));
            let what = path.rsplit_once('.').map_or("log/next or the mark", |it| it.1);
            let said = run.reports.load(Ordering::Relaxed);
            match Engine::open_on(disk.clone(), &run.options) {
                Ok(engine) => {
                    let found = which(&engine, &run.world, batches, batches, run.kept_since(), false, &mut run.random);
                    // A changed byte in a place that no group's sum covers, as an old segment that the replay doesn't read: its own sum
                    // gives `Failed` when it is read, and the store says a line about it. Any other answer has to be the right one.
                    let fails = found.as_ref().err().is_some_and(|difference| difference.contains("Failed") || difference.contains("failed"));
                    if fails {
                        let is_told = run.reports.load(Ordering::Relaxed) > said;
                        assert!(is_told, "{house:?}, STORE_SEED={seed}, {path} at {at}: nobody is told that a read failed");
                        count(&mut tally, &format!("{what}: opens, and a read of it fails"));
                        continue;
                    }
                    count(&mut tally, &format!("{what}: opens, and has everything"));
                    if let Err(difference) = found {
                        panic!("{house:?}, STORE_SEED={seed}, {path} at {at}: {difference}\n{}", disk.trace());
                    }
                }
                Err(error) => {
                    let kind = error.kind();
                    assert_eq!(kind, std::io::ErrorKind::InvalidData, "{house:?}, STORE_SEED={seed}, {path} at {at}: {error}");
                    count(&mut tally, &format!("{what}: damaged"));
                }
            }
        }
    }
    println!("{tally:?}");
}

/// Nobody waits for the disk in `submit`, so a caller can come at any moment of the housekeeper's work. Then an account's `files` batch stands in
/// the log behind the position that it names, and after a start all of it is in one map: what came in between has to stay.
#[test]
fn somebody_submits_while_the_housekeeper_writes() {
    let (mut counts, mut between) = (Counts::default(), 0);
    for (house, seed) in lives(3_800_000, 14).filter(|life| life.0 == House::Busy) {
        let mut run = Run::base(house, seed);
        run.open();
        run.settle(run.durable());
        for _ in 0..8 {
            for _ in 0..40 + run.random.below(160) {
                run.step();
            }
            for _ in 0..3 {
                if run.random.one_in(3) {
                    // The files of an account don't arrive. Its older map stays beside the new one, and a checkpoint of this round has both.
                    let what = *run.random.pick(&[What::Sync, What::Write, What::Create, What::SyncFolder]);
                    run.sim.fail(what, "accounts", run.random.below(3), 1);
                }
                between += run.keep_with_others();
                run.sim.stop_failing();
            }
            // All of it is durable, so a start has to find it: the `files` batches among it name a top with other batches behind it, and the
            // replay puts them all in one map.
            while run.engine().sync() {}
            run.crash();
        }
        run.check(Depth::All);
        run.close();
        counts.add(&run.counts);
    }
    println!("{counts:?}, and {between} batches came while the housekeeper worked");
    crate::enough!(between > 0);
}

/// Two views of one state, and what they should say.
struct Question {
    cached: View<Sim>,
    patient: View<Sim>,
    owner: Arc<Owner>,
    dead: Vec<Cid>,
    seed: u64,
}

/// The store with its own threads, as the server runs it. Somebody reads old states all the time, while files are written and removed. The power goes at
/// any moment. A seed doesn't decide everything here.
#[test]
fn with_threads() {
    let (mut counts, mut tally) = (Counts::default(), Tally::new());
    let read = Arc::new(AtomicUsize::new(0));
    for (house, seed) in lives(3_500_000, 25) {
        let mut run = Run::closed(house, seed);
        run.options.by_hand = false;
        run.options.mark_ms = 3;
        run.sim.slow(Duration::from_micros(300));
        run.open();
        for _ in 0..4 {
            let (ask, questions) = std::sync::mpsc::sync_channel::<Question>(20);
            let (disk, read) = (run.sim.clone(), read.clone());
            let reader = std::thread::spawn(move || {
                for it in questions {
                    let result = compare_views(&it.cached, &it.patient, &it.owner, &it.dead, &mut Random::new(it.seed), Depth::Some);
                    if disk.is_dead() {
                        return Ok(());
                    }
                    result?;
                    read.fetch_add(1, Ordering::Relaxed);
                }
                Ok(())
            });
            for _ in 0..run.random.below(600) {
                run.step();
                let owners: Vec<u32> = run.world.state().owners.keys().copied().collect();
                let number = *run.random.pick(&owners);
                let view = |reads| run.engine().view(number, reads).unwrap();
                let dead = run.world.blocks.get(&number).map_or(&[][..], |all| all);
                let dead = dead[dead.len().saturating_sub(50)..].to_vec();
                let owner = run.world.state().owners[&number].clone();
                // If he has enough to do, he doesn't get this one.
                let _ = ask.try_send(Question { cached: view(Reads::Cached), patient: view(Reads::Wait), owner, dead, seed: run.random.next() });
            }
            if run.random.one_in(4) {
                drop(ask);
                run.must(reader.join().unwrap(), "another thread reads");
                run.close();
            } else {
                run.crash();
                drop(ask);
                run.must(reader.join().unwrap(), "another thread reads");
            }
        }
        run.check(Depth::All);
        run.close();
        counts.add(&run.counts);
        run.sim.add_tally(&mut tally);
    }
    println!("{counts:?}, and {read:?} views read by another thread\n{tally:?}");
}
