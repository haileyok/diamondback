//! Which events a start brings back that the store had forgotten, on a disk that crashes, and with a newest checkpoint that is damaged.

use crate::sim::{Random, Sim};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use store::{Batch, Engine, Event, Gap, Options, Position, Reads, SubmitError, Ticket};

const HOUR: u64 = 3_600_000;
const SEQ: usize = 5;

struct Told {
    account: u32,
    time_ms: u64,
    bytes: Vec<u8>,
}

/// Every event that subscribers got, by its position, and where the one is that tells of an account's deletion.
#[derive(Default)]
struct Model {
    events: BTreeMap<u64, Told>,
    gone: BTreeMap<u32, u64>,
}

impl Model {
    fn is_hidden(&self, position: u64) -> bool {
        self.gone.get(&self.events[&position].account).is_some_and(|gone| position < *gone)
    }

    /// Compares what the store shows with what it should, and gives the position of the first event.
    fn compare(&self, engine: &Engine<Sim>, now: u64, keep_ms: u64) -> u64 {
        let there = read(engine, 0);
        let first = there.first().map_or(u64::MAX, |event| event.0);
        // None is missing from there on, and none is of a deleted account.
        let should = self.events.range(first..).filter(|(position, _)| !self.is_hidden(**position));
        assert!(there.iter().map(|(position, bytes)| (*position, &**bytes)).eq(should.map(|(position, told)| (*position, &told.bytes))));
        // Before that there is none that is young enough.
        for (position, told) in self.events.range(..first) {
            assert!(told.time_ms < now - keep_ms || self.is_hidden(*position), "{position} is missing");
        }
        first
    }
}

/// The events behind a position, a few at once.
fn read(engine: &Engine<Sim>, from: u64) -> Vec<(u64, Arc<Vec<u8>>)> {
    let (mut all, mut at) = (vec![], Position(from));
    loop {
        let some = engine.events_after(at, 2000, Reads::Wait).unwrap();
        if some.events.is_empty() {
            return all;
        }
        assert!(some.next > at, "the events behind {at:?} end at {:?}", some.next);
        at = some.next;
        all.extend(some.events.into_iter().map(|(position, bytes)| (position.0, bytes)));
    }
}

/// A store without threads, whose clock a test moves.
fn open(clock: &Arc<AtomicU64>) -> Engine<Sim> {
    let time = clock.clone();
    let mut options = Options::new();
    options.by_hand = true;
    options.segment_bytes = 64 << 10;
    options.event_bytes = 5000;
    options.checkpoint_bytes = 200 << 10;
    options.clock = Arc::new(move || time.load(Ordering::Relaxed));
    options.steady = crate::forwards(options.clock.clone());
    Engine::open_on(Sim::new(1), &options).unwrap()
}

fn write(engine: &Engine<Sim>, batch: Batch) {
    while engine.submit(batch.clone()).is_err() {
        engine.sync();
        engine.keep();
    }
    while engine.sync() {}
}

fn event(account: u32, time_ms: u64) -> Event {
    Event { account, bytes: [&[0; SEQ - 1][..], &[0x1b], &[0; 20]].concat(), seq_at: SEQ, time_ms }
}

/// It goes a piece at a time, so that nobody has to wait for long. One round still does all of them.
#[test]
fn a_round_forgets_all_that_is_old() {
    let clock = Arc::new(AtomicU64::new(1_790_000_000_000));
    let engine = open(&clock);
    let now = clock.load(Ordering::Relaxed);
    let accounts: Vec<u32> = (0..5000).map(|_| engine.reserve_account()).collect();
    for some in accounts.chunks(500) {
        let mut batch = Batch::empty();
        batch.accounts = some.iter().map(|account| (*account, format!("did:plc:{account}"))).collect();
        batch.events = some.iter().map(|account| event(*account, now)).collect();
        write(&engine, batch);
    }
    for some in accounts.chunks(500) {
        let mut batch = Batch::empty();
        batch.deletions = some.to_vec();
        write(&engine, batch);
    }
    let left = || {
        let outline = engine.shared.outline().outline;
        (outline.notes.len(), outline.deletions.len())
    };
    engine.keep();
    assert_eq!(left(), (5000, 5000));
    clock.fetch_add(26 * HOUR, Ordering::Relaxed);
    engine.keep();
    assert_eq!(left(), (0, 0));
}

/// An event from when the clock was ahead stays until its time has come, and so does the file that it is in. All that is written after it is too old long before.
#[test]
fn an_event_from_the_future_keeps_its_file() {
    let clock = Arc::new(AtomicU64::new(1_790_000_000_000));
    let engine = open(&clock);
    let mut batch = Batch::empty();
    batch.events.push(event(0, clock.load(Ordering::Relaxed) + 100 * HOUR));
    write(&engine, batch);
    let there = read(&engine, 0);
    assert_eq!(there.len(), 1);
    let logs = || engine.shared.segments().len();
    for round in 0..120 {
        let mut batch = Batch::empty();
        batch.meta.push((0, format!("row {}", round % 7).into_bytes(), Some(vec![round as u8; 9000])));
        write(&engine, batch);
        clock.fetch_add(HOUR, Ordering::Relaxed);
        while engine.keep() == 0 {}
        while engine.sync() {}
        // It is kept for 25 hours more than the 100.
        assert!(read(&engine, 0) == there, "after {round} hours");
    }
    let most = logs();
    assert!(most > 10);
    clock.fetch_add(10 * HOUR, Ordering::Relaxed);
    for _ in 0..3 {
        while engine.keep() == 0 {}
        while engine.sync() {}
    }
    assert!(read(&engine, 0).is_empty() && logs() <= most / 2, "{} of {most} files are left", logs());
}

#[test]
fn what_a_start_brings_back() {
    let (mut starts, mut older, mut back, mut events, mut hidden, mut unmarked) = (0, 0, 0, 0, 0, 0);
    for seed in crate::seeds(0, 80) {
        let mut random = Random::new(seed);
        let clock = Arc::new(AtomicU64::new(1_780_000_000_000));
        let time = clock.clone();
        let mut options = Options::new();
        options.by_hand = true;
        options.segment_bytes = 64 << 10;
        options.event_bytes = 5000;
        options.checkpoint_bytes = 200 << 10;
        options.clock = Arc::new(move || time.load(Ordering::Relaxed));
        options.steady = crate::forwards(options.clock.clone());
        options.report = Arc::new(|text| assert!(text.contains("checkpoints can't be read"), "{text}"));
        let mut disk = Sim::new(seed);
        let mut engine = Engine::open_on(disk.clone(), &options).unwrap();
        let mut model = Model::default();
        let mut accounts = BTreeSet::new();
        for _ in 0..60 {
            // Some batches, of which each says something to subscribers.
            for _ in 0..random.below(12) {
                let mut batch = Batch::empty();
                let any = accounts.iter().nth(random.below(accounts.len().max(1))).copied();
                let account = match any {
                    Some(account) if random.one_in(5) => {
                        accounts.remove(&account);
                        batch.deletions.push(account);
                        account
                    }
                    Some(account) if accounts.len() > 4 => account,
                    _ => {
                        let account = engine.reserve_account();
                        accounts.insert(account);
                        batch.accounts.push((account, format!("did:plc:{account}")));
                        account
                    }
                };
                let is_deletion = !batch.deletions.is_empty();
                let time_ms = clock.load(Ordering::Relaxed);
                for _ in 0..if is_deletion { 1 } else { 1 + random.below(3) } {
                    let length = SEQ + 8 + random.below(900);
                    let mut bytes = random.bytes(length);
                    bytes[SEQ - 1] = 0x1b;
                    batch.events.push(Event { account, bytes, seq_at: SEQ, time_ms });
                }
                while let Err(error) = engine.submit(batch.clone()) {
                    assert!(crate::is_for_later(error));
                    engine.sync();
                    engine.keep();
                }
                while engine.sync() {}
                // A subscriber gets them at once.
                let last = model.events.last_key_value().map_or(0, |event| *event.0);
                let new = read(&engine, last);
                assert_eq!(new.len(), batch.events.len());
                for ((position, bytes), event) in new.into_iter().zip(batch.events) {
                    let mut right = event.bytes;
                    right[SEQ..SEQ + 8].copy_from_slice(&position.to_be_bytes());
                    assert!(*bytes == right);
                    if is_deletion {
                        model.gone.insert(account, position);
                    }
                    model.events.insert(position, Told { account, time_ms, bytes: right });
                }
            }
            for _ in 0..1 + random.below(4) {
                clock.fetch_add(random.next() % (5 * HOUR), Ordering::Relaxed);
                while engine.keep() == 0 {}
                while engine.sync() {}
            }
            if !random.one_in(3) {
                continue;
            }
            let now = clock.load(Ordering::Relaxed);
            let before = model.compare(&engine, now, options.keep_events_ms);
            let next = if random.one_in(2) { disk.kill() } else { disk.crash(random.next()) };
            drop(engine);
            disk = next;
            if let Some((name, length)) = disk.spare_checkpoint()
                && random.one_in(2)
            {
                disk.flip(&name, random.below(length), 1 << random.below(8));
                older += 1;
            }
            engine = Engine::open_on(disk.clone(), &options).unwrap();
            starts += 1;
            let first = model.compare(&engine, now, options.keep_events_ms);
            assert!(first <= before);
            if first < before {
                back += 1;
                for (position, told) in model.events.range(first..before) {
                    events += 1;
                    if let Some(gone) = model.gone.get(&told.account)
                        && position < gone
                    {
                        hidden += 1;
                        // The store had no event from before the deletion, so it had forgotten that too.
                        unmarked += (*gone <= before) as usize;
                    }
                }
            }
            // The first round forgets them again.
            engine.keep();
            assert!(model.compare(&engine, now, options.keep_events_ms) >= before);
        }
    }
    println!(
        "{starts} starts, {older} from the older checkpoint. {back} times events were back that the store had forgotten: {events}, \
         {hidden} of them hidden, {unmarked} of these with a forgotten deletion"
    );
    crate::enough!(back > 100 && unmarked > 100);
}

/// A mistake of the store's own: the feed is told of a batch at a place that it takes for one that was already there, so a subscriber could have passed over it.
/// Nothing makes that happen but this test. The store closes then, as after a write that failed: who waits hears of an error, nobody gets an answer that
/// isn't durable, and a start brings back all that was, with every event.
#[test]
fn a_batch_that_comes_too_late_closes_the_store() {
    let (mut good, mut bad) = (0, 0);
    // The store's own thread does it, if there is one. It ends as the store closes.
    let sync = |engine: &Engine<Sim>, by_hand: bool| {
        if by_hand {
            while engine.sync() {}
        } else {
            let _ = engine.shared.wait(Ticket(engine.shared.figures().end));
        }
    };
    for seed in crate::seeds(0, 40) {
        let mut random = Random::new(seed);
        let by_hand = seed % 2 == 0;
        let lines = Arc::new(Mutex::new(vec![]));
        let mut options = Options::new();
        options.by_hand = by_hand;
        options.segment_bytes = 64 << 10;
        // Some of them have to be read from the log.
        options.event_bytes = 100;
        let into = lines.clone();
        options.clock = Arc::new(|| 1);
        options.steady = crate::forwards(options.clock.clone());
        options.report = Arc::new(move |line| into.lock().unwrap().push(line.to_string()));
        let disk = Sim::new(seed);
        let engine = Engine::open_on(disk.clone(), &options).unwrap();
        let account = engine.reserve_account();
        let event = |random: &mut Random| {
            let mut bytes = random.bytes(SEQ + 8 + 40);
            bytes[SEQ - 1] = 0x1b;
            Event { account, bytes, seq_at: SEQ, time_ms: 1 }
        };
        let mut has = vec![];
        let mut at = Position(0);
        let heard = Arc::new(Mutex::new(vec![]));
        engine.submit(Batch { accounts: vec![(account, "did:plc:late".to_string())], events: vec![event(&mut random)], ..Batch::empty() }).unwrap();
        for _ in 0..random.below(6) {
            let ticket = engine.submit(Batch { events: vec![event(&mut random), event(&mut random)], ..Batch::empty() }).unwrap();
            if random.one_in(2) {
                sync(&engine, by_hand);
                let more = engine.events_after(at, 100, Reads::Wait).unwrap();
                assert!(more.gap == Gap::None);
                at = more.next;
                has.extend(more.events);
            }
            let heard = heard.clone();
            engine.when_durable(ticket, Box::new(move |result| heard.lock().unwrap().push((ticket, result.is_ok()))));
        }

        // The mistake.
        let end = engine.shared.figures().end;
        assert!(engine.shared.feed.lock().unwrap().tell(end + 100_000, end + 100_000, &[], vec![]).is_some());
        assert!(engine.submit(Batch { events: vec![event(&mut random)], ..Batch::empty() }) == Err(SubmitError::Closed));
        assert!(engine.submit(Batch { events: vec![event(&mut random)], ..Batch::empty() }) == Err(SubmitError::Closed));
        sync(&engine, by_hand);
        assert!(engine.close().is_err());
        assert_eq!(lines.lock().unwrap().iter().filter(|line| line.contains("came too late")).count(), 1, "{lines:?}");
        // Until the server has ended, a subscriber still gets what is durable, and is told of nothing else.
        let more = engine.events_after(at, usize::MAX, Reads::Wait).unwrap();
        assert!(more.gap == Gap::None);
        at = more.next;
        has.extend(more.events);
        let end = engine.shared.log.durable();
        drop(engine);

        let disk = if random.one_in(2) { disk.kill() } else { disk.crash(random.next()) };
        let engine = Engine::open_on(disk, &options).unwrap();
        let now = engine.shared.figures().end;
        for (ticket, is_ok) in heard.lock().unwrap().iter() {
            *if *is_ok { &mut good } else { &mut bad } += 1;
            assert!(!is_ok || ticket.0 <= now, "{ticket:?} was durable, and the log ends at {now}");
        }
        assert!(end <= now);
        // Batches go on, and it goes on where it was, and has all of them.
        if engine.account("did:plc:late").is_some() {
            engine.submit(Batch { events: vec![event(&mut random)], ..Batch::empty() }).unwrap();
            sync(&engine, by_hand);
        }
        let more = engine.events_after(at, usize::MAX, Reads::Wait).unwrap();
        assert!(more.gap == Gap::None);
        has.extend(more.events);
        let all = engine.events_after(Position(0), usize::MAX, Reads::Wait).unwrap();
        assert!(all.gap == Gap::None && all.events == has, "a subscriber has {} events, and there are {}", has.len(), all.events.len());
    }
    crate::enough!(good > 5 && bad > 5, "{good} were durable, and {bad} heard of an error");
}
