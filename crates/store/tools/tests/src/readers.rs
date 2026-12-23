//! Readers that are behind, while the store forgets old events, accounts go and the store starts anew: each has every event that it can have, once and in
//! order, or is told that some are missing.

use crate::keeper::Memory;
use crate::sim::{Random, Sim};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use store::{Batch, Engine, Event, Gap, Options, Position, ReadError, Reads};

const HOUR: u64 = 3_600_000;
const SEQ: usize = 5;

struct Told {
    account: u32,
    bytes: Vec<u8>,
    /// Its position, once somebody has read it. An event whose account is deleted before the event is durable never gets one.
    at: Option<u64>,
}

/// What a crash leaves.
#[derive(Clone, Default)]
struct Durable {
    events: usize,
    accounts: BTreeSet<u32>,
    /// Accounts that were deleted, and how many events there were by then.
    gone: BTreeMap<u32, usize>,
}

/// One that goes on from each answer.
struct Reader {
    at: u64,
    /// It has all from here on, as nobody has told it of a gap since.
    since: u64,
    had: Vec<u64>,
}

#[derive(Default)]
struct Counts {
    answers: usize,
    gaps: usize,
    /// Told of a gap, though what was forgotten is of accounts that are gone.
    careful: usize,
    /// Told of a gap, and there was nothing else to give.
    empty: usize,
    starts: usize,
    older: usize,
    /// Deletions that a crash undid.
    undone: usize,
    old: usize,
    events: usize,
}

struct World {
    random: Random,
    clock: Arc<AtomicU64>,
    options: Options,
    disk: Sim,
    engine: Engine<Sim>,
    /// All that were submitted, but for those that a crash undid.
    events: Vec<Told>,
    now: Durable,
    durable: Durable,
    /// The last event that was forgotten while it could be read is between these two.
    low: u64,
    high: u64,
    readers: Vec<Reader>,
    counts: Counts,
}

impl World {
    fn new(seed: u64) -> World {
        let mut random = Random::new(seed);
        let clock = Arc::new(AtomicU64::new(1_780_000_000_000));
        let time = clock.clone();
        let mut options = Options::new();
        options.recent_bytes = 0;
        options.by_hand = true;
        options.segment_bytes = 64 << 10;
        options.event_bytes = *random.pick(&[1, 5000, 1 << 20]);
        options.checkpoint_bytes = 200 << 10;
        options.clock = Arc::new(move || time.load(Ordering::Relaxed));
        options.steady = crate::forwards(options.clock.clone());
        // The second is what a store says whose process was killed, as it is only dropped here.
        let known = ["checkpoints can't be read", "the log can't be written"];
        options.report = Arc::new(move |text| assert!(known.iter().any(|known| text.contains(known)), "{text}"));
        let disk = Sim::new(seed);
        let engine = Engine::open_on(disk.clone(), &options).unwrap();
        let (now, durable) = (Durable::default(), Durable::default());
        World { random, clock, options, disk, engine, events: vec![], now, durable, low: 0, high: 0, readers: vec![], counts: Counts::default() }
    }

    fn is_hidden(&self, index: usize) -> bool {
        self.durable.gone.get(&self.events[index].account).is_some_and(|gone| index < *gone)
    }

    fn submit(&mut self) {
        let mut batch = Batch::empty();
        let any = self.now.accounts.iter().nth(self.random.below(self.now.accounts.len().max(1))).copied();
        let mut count = 1 + self.random.below(3);
        let account = match any {
            Some(account) if self.random.one_in(5) => {
                batch.deletions.push(account);
                count = self.random.below(2);
                account
            }
            Some(account) if self.now.accounts.len() > 4 => account,
            _ => {
                let account = self.engine.reserve_account();
                batch.accounts.push((account, format!("did:plc:{account}")));
                account
            }
        };
        for _ in 0..count {
            let mut time_ms = self.clock.load(Ordering::Relaxed);
            if self.random.one_in(20) {
                // Old when it is new.
                time_ms -= self.random.next() % (150 * HOUR);
                self.counts.old += 1;
            }
            let length = SEQ + 8 + self.random.below(900);
            let mut bytes = self.random.bytes(length);
            bytes[SEQ - 1] = 0x1b;
            batch.events.push(Event { account, bytes, seq_at: SEQ, time_ms });
        }
        while let Err(error) = self.engine.submit(batch.clone()) {
            assert!(crate::is_for_later(error));
            self.drain();
            self.keep();
        }
        if !batch.deletions.is_empty() {
            self.now.accounts.remove(&account);
            self.now.gone.insert(account, self.events.len());
        } else {
            self.now.accounts.insert(account);
        }
        self.events.extend(batch.events.into_iter().map(|event| Told { account, bytes: event.bytes, at: None }));
    }

    /// All that was submitted becomes durable, and somebody reads it at once.
    fn drain(&mut self) {
        // A start may have made the store too careful, so this one goes on behind all that may be forgotten.
        let mut at = self.events[..self.durable.events].iter().rev().find_map(|event| event.at).unwrap_or(0).max(self.high);
        while self.engine.sync() {}
        self.now.events = self.events.len();
        let before = std::mem::replace(&mut self.durable, self.now.clone()).events;
        let mut new = (before..self.events.len()).filter(|index| !self.is_hidden(*index)).collect::<Vec<_>>().into_iter();
        loop {
            let answer = self.engine.events_after(Position(at), 3000, Reads::Wait).unwrap();
            assert!(answer.gap == Gap::None, "{at} is the last one that was read, and {} is there", answer.next.0);
            if answer.events.is_empty() {
                break;
            }
            assert!(answer.next.0 > at, "the events behind {at} end at {}", answer.next.0);
            at = answer.next.0;
            for (position, bytes) in answer.events {
                let event = &mut self.events[new.next().unwrap()];
                event.bytes[SEQ..SEQ + 8].copy_from_slice(&position.0.to_be_bytes());
                assert!(event.bytes == *bytes, "another event at {}", position.0);
                event.at = Some(position.0);
            }
        }
        assert!(new.next().is_none(), "a new event is missing");
    }

    /// One round of the housekeeper.
    fn keep(&mut self) -> bool {
        // What could be read when the round began, as it forgets first.
        let before: Vec<bool> = (0..self.durable.events).map(|index| self.is_hidden(index)).collect();
        let is_done = self.engine.keep() != 0;
        self.drain();
        let first = self.first();
        for (index, was_hidden) in before.into_iter().enumerate() {
            let Some(at) = self.events[index].at.filter(|at| *at < first) else { continue };
            if !self.is_hidden(index) {
                self.low = self.low.max(at);
            }
            if !was_hidden {
                self.high = self.high.max(at);
            }
        }
        is_done
    }

    /// The position of the first event that can be read.
    fn first(&self) -> u64 {
        self.engine.first_event_since(0).map_or(u64::MAX, |first| first.0)
    }

    /// Reader `number` asks once. Whether it got something.
    fn read(&mut self, number: usize) -> bool {
        let first = self.first();
        let there: Vec<(u64, &Vec<u8>)> = (0..self.durable.events)
            .filter(|index| !self.is_hidden(*index))
            .filter_map(|index| self.events[index].at.map(|at| (at, &self.events[index].bytes)))
            .filter(|(at, _)| *at >= first && *at > self.readers[number].at)
            .collect();
        let reader = &mut self.readers[number];
        let room = *self.random.pick(&[0, 800, 3000, 10_000, usize::MAX]);
        let answer = self.engine.events_after(Position(reader.at), room, Reads::Wait).unwrap();
        self.counts.answers += 1;

        // As many as have room.
        let mut size = 0;
        let fit = there.iter().take_while(|(_, bytes)| {
            size += bytes.len();
            size <= room
        });
        let count = fit.count().max(1).min(there.len());
        let right = there[..count].iter().map(|(at, bytes)| (*at, &bytes[..]));
        assert!(answer.events.iter().map(|(at, bytes)| (at.0, &bytes[..])).eq(right), "the events behind {}", reader.at);

        if answer.gap != Gap::None {
            assert!(reader.at < self.high, "told of a gap behind {}, and only up to {} some were forgotten", reader.at, self.high);
            self.counts.gaps += 1;
            self.counts.careful += (reader.at >= self.low) as usize;
            self.counts.empty += answer.events.is_empty() as usize;
        } else {
            assert!(reader.at >= self.low, "not told of a gap behind {}, and {} was forgotten", reader.at, self.low);
        }
        let next = match answer.events.last() {
            Some((last, _)) => last.0..=last.0,
            None => {
                // It may have gone over some whose accounts are gone, but over none that isn't durable yet.
                let last = self.engine.last_event().map_or(0, |last| last.0);
                let from = if answer.gap != Gap::None { self.low.max(reader.at + 1) } else { reader.at };
                from..=last.max(reader.at)
            }
        };
        assert!(next.contains(&answer.next.0));

        if answer.gap != Gap::None {
            reader.had.clear();
            reader.since = answer.events.first().map_or(answer.next.0, |(first, _)| first.0 - 1);
        }
        self.counts.events += count;
        reader.had.extend(answer.events.iter().map(|(at, _)| at.0));
        reader.at = answer.next.0;
        count > 0
    }

    /// What a consumer cares for: whoever wasn't told of a gap has all that there are.
    fn check_readers(&self) {
        for reader in &self.readers {
            assert!(reader.had.is_sorted_by(|one, other| one < other));
            for index in 0..self.durable.events {
                let Some(at) = self.events[index].at else { continue };
                if at > reader.since && at <= reader.at && !self.is_hidden(index) {
                    assert!(reader.had.binary_search(&at).is_ok(), "a reader at {} never got {at}", reader.at);
                }
            }
        }
    }

    fn some_read(&mut self) {
        for number in 0..self.readers.len() {
            match self.random.below(6) {
                0 => while self.read(number) {},
                1 | 2 => drop(self.read(number)),
                3 if self.random.one_in(4) => {
                    // Somebody else comes, with any cursor.
                    let last = self.engine.last_event().map_or(0, |last| last.0);
                    let at = if self.random.one_in(5) { 0 } else { self.random.next() % (last + 1) };
                    self.readers[number] = Reader { at, since: at, had: vec![] };
                }
                _ => (),
            }
        }
    }

    fn start(&mut self) {
        let disk = match self.random.below(3) {
            0 => {
                self.drain();
                self.engine.close().unwrap();
                self.disk.kill()
            }
            1 => self.disk.kill(),
            _ => self.disk.crash(self.random.next()),
        };
        self.counts.undone += self.now.gone.len() - self.durable.gone.len();
        self.now = self.durable.clone();
        self.events.truncate(self.durable.events);
        self.disk = disk;
        if let Some((name, length)) = self.disk.spare_checkpoint()
            && self.random.one_in(2)
        {
            self.disk.flip(&name, self.random.below(length), 1 << self.random.below(8));
            self.counts.older += 1;
        }
        self.engine = Engine::open_on(self.disk.clone(), &self.options).unwrap();
        self.counts.starts += 1;
        // Some are there again. Of those that aren't, the store may not know that they were hidden.
        let first = self.first();
        let missing = (0..self.durable.events).filter(|index| !self.is_hidden(*index)).filter_map(|index| self.events[index].at);
        self.low = missing.filter(|at| *at < first).max().unwrap_or(0);
        self.high = if first == u64::MAX { self.engine.last_event().map_or(0, |last| last.0) } else { first - 1 };
    }
}

#[test]
fn whoever_is_behind_hears_of_every_gap() {
    let mut all = Counts::default();
    for seed in crate::seeds(0, 120) {
        let mut world = World::new(seed);
        world.readers.extend((0..6).map(|_| Reader { at: 0, since: 0, had: vec![] }));
        for _ in 0..60 {
            for _ in 0..world.random.below(12) {
                world.submit();
            }
            // Nothing of that is durable, and nobody may see any of it.
            world.some_read();
            if world.random.one_in(8) {
                world.start();
            }
            if world.random.one_in(2) {
                world.drain();
            }
            for _ in 0..world.random.below(4) {
                world.clock.fetch_add(world.random.next() % (12 * HOUR), Ordering::Relaxed);
                while !world.keep() {}
                world.some_read();
            }
            world.drain();
            world.check_readers();
        }
        for number in 0..world.readers.len() {
            while world.read(number) {}
        }
        world.check_readers();
        let counts = world.counts;
        all.answers += counts.answers;
        all.gaps += counts.gaps;
        all.careful += counts.careful;
        all.empty += counts.empty;
        all.starts += counts.starts;
        all.older += counts.older;
        all.undone += counts.undone;
        all.old += counts.old;
        all.events += counts.events;
    }
    println!(
        "{} answers with {} events, {} times told of a gap, {} of them without need and {} without an event. {} starts, {} from the older checkpoint, \
         {} deletions undone. {} events were old when they came",
        all.answers, all.events, all.gaps, all.careful, all.empty, all.starts, all.older, all.undone, all.old
    );
    crate::enough!(all.gaps > 500 && all.empty > 20 && all.starts > 500 && all.older > 100 && all.undone > 20);
}

/// An event that isn't durable yet when the housekeeper forgets old ones, and the clock has just gone far ahead. If it
/// went with them, nobody would ever hear of this one, and `last_event` wouldn't know it.
#[test]
fn a_clock_that_goes_ahead() {
    for jump in [0, 30 * HOUR] {
        let clock = Arc::new(AtomicU64::new(1_780_000_000_000));
        let time = clock.clone();
        let mut options = Options::new();
        options.recent_bytes = 0;
        options.by_hand = true;
        options.clock = Arc::new(move || time.load(Ordering::Relaxed));
        options.steady = crate::forwards(options.clock.clone());
        let sim = Sim::new(1);
        let engine = Engine::open_on(sim.clone(), &options).unwrap();
        let submit = |bytes: u8| {
            let bytes = [vec![bytes; SEQ - 1], vec![0x1b], vec![0; 20]].concat();
            let mut batch = Batch::empty();
            batch.events.push(Event { account: 0, bytes, seq_at: SEQ, time_ms: clock.load(Ordering::Relaxed) });
            engine.submit(batch).unwrap();
        };
        submit(1);
        while engine.sync() {}
        let first = engine.last_event().unwrap();
        submit(2);
        clock.fetch_add(jump, Ordering::Relaxed);
        for _ in 0..5 {
            engine.keep();
        }
        while engine.sync() {}
        let look = |engine: &Engine<Sim>, what: &str| {
            let answer = engine.events_after(first, usize::MAX, Reads::Wait).unwrap();
            let last = engine.last_event().unwrap();
            println!("jump {jump}, {what}: first {}, last {}, {} events behind the first, {:?}", first.0, last.0, answer.events.len(), answer.gap);
            assert!(last > first && answer.next == last);
            assert!(answer.events.len() == 1 || answer.gap != Gap::None);
        };
        look(&engine, "running");
        engine.close().unwrap();
        look(&Engine::open_on(sim.kill(), &options).unwrap(), "started again");
    }
}

/// Thousands of events of an account that is gone stand before the next one that somebody gets. Whoever may not wait hears of it, instead of that there is none.
/// (tools/contracts/events.rs has what may happen between two looks at the feed.)
#[test]
fn behind_a_crowd_that_is_gone() {
    let clock = Arc::new(AtomicU64::new(1_780_000_000_000));
    let time = clock.clone();
    let mut options = Options::new();
    options.recent_bytes = 0;
    options.by_hand = true;
    options.clock = Arc::new(move || time.load(Ordering::Relaxed));
    options.steady = crate::forwards(options.clock.clone());
    let sim = Sim::new(1);
    let engine = Engine::open_on(sim.clone(), &options).unwrap();
    let account = |did: &str| {
        let number = engine.reserve_account();
        let mut batch = Batch::empty();
        batch.accounts.push((number, did.to_owned()));
        engine.submit(batch).unwrap();
        number
    };
    let events = |account: u32, count: usize| {
        let mut batch = Batch::empty();
        for _ in 0..count {
            let bytes = [vec![0; SEQ - 1], vec![0x1b], vec![0; 20]].concat();
            batch.events.push(Event { account, bytes, seq_at: SEQ, time_ms: clock.load(Ordering::Relaxed) });
        }
        engine.submit(batch).unwrap();
        while engine.sync() {}
        engine.last_event().unwrap()
    };
    let delete = |account: u32| {
        let mut batch = Batch::empty();
        batch.deletions.push(account);
        engine.submit(batch).unwrap();
        while engine.sync() {}
    };
    let asked = |from: Position, reads: Reads| {
        let answer = engine.events_after(from, 1, reads).map_err(|error| error == ReadError::Cold)?;
        Ok::<_, bool>((answer.events.iter().map(|event| event.0).collect::<Vec<_>>(), answer.gap, answer.next))
    };

    let (one, crowd, two) = (account("one"), account("crowd"), account("two"));
    let first = events(one, 1);
    clock.fetch_add(1000, Ordering::Relaxed);
    for _ in 0..5 {
        events(crowd, 2000);
    }
    let last = events(two, 1);
    delete(crowd);
    // One without a cursor, one at the first event, and one in the middle of the crowd.
    assert_eq!(asked(Position(0), Reads::Cached), Ok((vec![first], Gap::None, first)));
    for at in [first, Position(first.0 + 5000)] {
        assert_eq!(asked(at, Reads::Cached), Err(true));
        assert_eq!(asked(at, Reads::Wait), Ok((vec![last], Gap::None, last)));
    }
    assert_eq!(asked(last, Reads::Cached), Ok((vec![], Gap::None, last)));
    // There are some that aren't older, and whoever begins there misses none.
    let begins = engine.first_event_since(clock.load(Ordering::Relaxed)).unwrap();
    assert!(first < begins && begins < last);
    assert_eq!(engine.first_event_since(clock.load(Ordering::Relaxed) + 1), None);

    // Now there is none behind the first one. The answer says so, and goes on behind the crowd, so the next question is short.
    delete(two);
    assert_eq!(asked(first, Reads::Cached), Err(true));
    let (none, gap, next) = asked(first, Reads::Wait).unwrap();
    assert!(none.is_empty() && gap == Gap::None && next == last);
    assert_eq!(asked(next, Reads::Cached), Ok((vec![], Gap::None, last)));
    let news = events(one, 1);
    assert_eq!(asked(next, Reads::Cached), Ok((vec![news], Gap::None, news)));

    // Whoever comes after the first one was forgotten hears of it, though it takes some looks to find the next one.
    clock.fetch_add(options.keep_events_ms - 500, Ordering::Relaxed);
    while engine.keep() == 0 {}
    assert_eq!(asked(Position(0), Reads::Cached), Err(true));
    assert_eq!(asked(Position(0), Reads::Wait), Ok((vec![news], Gap::Forgotten, news)));
    assert_eq!(asked(first, Reads::Wait), Ok((vec![news], Gap::None, news)));
    // And the same if all go in one round.
    clock.fetch_add(HOUR, Ordering::Relaxed);
    while engine.keep() == 0 {}
    assert_eq!(asked(first, Reads::Cached), Ok((vec![], Gap::Forgotten, news)));
    assert_eq!(asked(news, Reads::Cached), Ok((vec![], Gap::None, news)));

    // One look goes over 2,048. The next one goes on right there, and misses none.
    let mut at = news;
    for count in [2046, 2047, 2048, 2049, 4095, 4096, 4097] {
        let gone = account(&format!("{count} of them"));
        events(gone, count);
        let next = events(one, 1);
        delete(gone);
        assert_eq!(asked(at, Reads::Wait), Ok((vec![next], Gap::None, next)), "behind {count}");
        at = next;
    }
    engine.close().unwrap();
}

/// With threads, and with almost no event in memory: a reader is at an event of a file that has just been begun, or of one that is about to go.
#[test]
fn files_come_and_go_under_readers() {
    let (mut events, mut gaps, mut files) = (0, 0, 0);
    for round in 0..8 {
        let mut options = Options::new();
        options.recent_bytes = 0;
        options.segment_bytes = 64 << 10;
        options.event_bytes = 1;
        options.segment_age_ms = 5;
        options.keep_events_ms = 20;
        options.checkpoint_age_ms = 5;
        options.mark_ms = 2;
        options.report = Arc::new(|text| panic!("{text}"));
        let disk = Memory::default();
        let engine = Engine::open_on(disk.clone(), &options).unwrap();
        let is_over = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let read = |seed: u64| {
                let (engine, is_over) = (&engine, &is_over);
                move || {
                    let mut random = Random::new(1000 * round + seed);
                    let (mut at, mut last) = (Position(0), [0_u64; 2]);
                    let (mut events, mut gaps) = (0, 0);
                    loop {
                        // Whoever writes is done, so this answer is the last one if it is empty.
                        let is_last = is_over.load(Ordering::Acquire);
                        let answer = engine.events_after(at, random.below(8000), Reads::Wait).unwrap();
                        assert!(answer.next > at || answer.events.is_empty(), "the events behind {at:?} end at {:?}", answer.next);
                        at = answer.next;
                        if answer.gap != Gap::None {
                            gaps += 1;
                            last = [0; 2];
                        }
                        for (position, bytes) in &answer.events {
                            let number = |at: usize| u64::from_be_bytes(bytes[at..at + 8].try_into().unwrap());
                            let (writer, count) = (number(SEQ + 8) as usize, number(SEQ + 16));
                            assert!(number(SEQ) == position.0);
                            assert!(last[writer] == 0 || last[writer] + 1 == count, "{count} after {}", last[writer]);
                            last[writer] = count;
                            events += 1;
                        }
                        if is_last && answer.events.is_empty() {
                            return (events, gaps);
                        }
                        if seed > 0 && random.one_in(4) {
                            std::thread::sleep(Duration::from_millis(random.next() % 30));
                        }
                    }
                }
            };
            let write = |writer: u64| {
                let engine = &engine;
                move || {
                    let mut random = Random::new(1000 * round + 500 + writer);
                    let begun = Instant::now();
                    let mut count = 0_u64;
                    while begun.elapsed() < Duration::from_millis(400) {
                        count += 1;
                        let mut bytes = vec![0; SEQ + 24 + random.below(2000)];
                        bytes[SEQ - 1] = 0x1b;
                        bytes[SEQ + 8..SEQ + 16].copy_from_slice(&writer.to_be_bytes());
                        bytes[SEQ + 16..SEQ + 24].copy_from_slice(&count.to_be_bytes());
                        let time_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
                        let mut batch = Batch::empty();
                        batch.events.push(Event { account: 0, bytes, seq_at: SEQ, time_ms });
                        while let Err(error) = engine.submit(batch.clone()) {
                            assert!(crate::is_for_later(error));
                            std::thread::sleep(Duration::from_micros(200));
                        }
                    }
                }
            };
            let readers = [0, 1, 2].map(|seed| scope.spawn(read(seed)));
            for writer in [0, 1].map(|writer| scope.spawn(write(writer))) {
                writer.join().unwrap();
            }
            // All that they wrote is durable then, and can still be read.
            engine.close().unwrap();
            is_over.store(true, Ordering::Release);
            for reader in readers {
                let (some, told) = reader.join().unwrap();
                events += some;
                gaps += told;
            }
        });
        files += disk.done().iter().filter(|done| done.starts_with("rename log/next")).count();
    }
    println!("{events} events, {gaps} times told of a gap, {files} files of the log");
    assert!(events > 5000 && gaps > 20 && files > 200);
}

/// Whoever asks again and again is told on his own thread at some moment. He finds his event then, however busy the store is.
#[test]
fn whoever_is_told_finds_his_event() {
    let mut options = Options::new();
    options.recent_bytes = 0;
    options.report = Arc::new(|text| panic!("{text}"));
    let engine = &Engine::open_on(Memory::default(), &options).unwrap();
    let time_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    let is_over = &AtomicBool::new(false);
    let mut at = Position(0);
    let mut finds = |number: u32| {
        let bytes = [vec![0x1b; SEQ], vec![0; 8], number.to_be_bytes().to_vec()].concat();
        let ticket = engine.submit(Batch { events: vec![Event { account: 0, bytes, seq_at: SEQ, time_ms }], ..Batch::empty() }).unwrap();
        let (sender, told) = std::sync::mpsc::channel();
        let me = std::thread::current().id();
        while !told.try_iter().any(|thread| thread == Some(me)) {
            let sender = sender.clone();
            let done = move |result: std::io::Result<()>| { let _ = sender.send(result.ok().map(|()| std::thread::current().id())); };
            engine.when_durable(ticket, Box::new(done));
        }
        let found = engine.events_after(at, 1 << 20, Reads::Wait).unwrap();
        at = found.next;
        found.gap == Gap::None && found.events.len() == 1
    };
    let missed = std::thread::scope(|scope| {
        scope.spawn(|| while !is_over.load(Ordering::Relaxed) {
            engine.accounts_after(None, 1);
            std::thread::yield_now();
        });
        let missed = (0..100).find(|number| !finds(*number));
        is_over.store(true, Ordering::Relaxed);
        missed
    });
    assert_eq!(missed, None);
    engine.close().unwrap();
}
