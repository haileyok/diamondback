//! A host that lost its data and starts anew under its old name, and somebody who still has a cursor from before. And one whose files are from two times.

use crate::sim::{Random, Sim};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use store::{Batch, Engine, Event, Gap, Options, Position, Reads, names};

const HOUR: u64 = 3_600_000;
const SEQ: usize = 5;
/// The start of 2026.
const YOUNGEST: u64 = 1_767_225_600_000;
const LATEST: u64 = YOUNGEST + (1 << 41) - (1 << 37) - (1 << 20);
const START: u64 = 1 << 32;

/// A store without threads, with small files, whose clock a test moves.
pub struct Life {
    pub clock: Arc<AtomicU64>,
    pub reports: Arc<Mutex<Vec<String>>>,
    pub options: Options,
    pub disk: Sim,
    pub engine: Engine<Sim>,
}

impl Life {
    pub fn on(disk: Sim, now_ms: u64, least: Option<u64>) -> Life {
        let mut options = Options::new();
        // What stays in memory would hide it if a test damages the disk.
        options.recent_bytes = 0;
        options.segment_bytes = 64 << 10;
        options.by_hand = true;
        options.first_position = least.unwrap_or(options.first_position);
        Life::with(disk, now_ms, options)
    }

    /// With these options, but for the clock, the reports, and what is kept in memory.
    pub fn with(disk: Sim, now_ms: u64, mut options: Options) -> Life {
        let (clock, reports) = (Arc::new(AtomicU64::new(now_ms)), Arc::<Mutex<Vec<String>>>::default());
        let (time, told) = (clock.clone(), reports.clone());
        options.event_bytes = 5000;
        options.checkpoint_bytes = 200 << 10;
        options.clock = Arc::new(move || time.load(Ordering::Relaxed));
        options.steady = crate::forwards(options.clock.clone());
        options.report = Arc::new(move |text| told.lock().unwrap().push(text.to_string()));
        let engine = Engine::open_on(disk.clone(), &options).unwrap();
        Life { clock, reports, options, disk, engine }
    }

    /// Where its log begins.
    pub fn first(&self) -> u64 {
        self.disk.files().keys().filter_map(|name| names::parse_segment(name.strip_prefix("log/")?)).min().unwrap()
    }

    /// Some events, durable. Gives where they are.
    pub fn write(&self, random: &mut Random) -> Vec<u64> {
        let mut batch = Batch::empty();
        for _ in 0..1 + random.below(3) {
            // Some byte is its own, so that a test can damage it.
            let length = SEQ + 9 + random.below(6000);
            let mut bytes = random.bytes(length);
            bytes[SEQ - 1] = 0x1b;
            batch.events.push(Event { account: 0, bytes, seq_at: SEQ, time_ms: self.clock.load(Ordering::Relaxed) });
        }
        let last = self.engine.last_event().unwrap_or(Position(0));
        // The housekeeper makes the next file of the log.
        while self.engine.submit(batch.clone()).is_err() {
            self.engine.keep();
        }
        while self.engine.sync() {}
        let new = self.engine.events_after(last, usize::MAX, Reads::Wait).unwrap();
        new.events.iter().map(|event| event.0.0).collect()
    }
}

/// Goes on from its cursor as a relay does, and the server answers as hose.rt does.
#[derive(Default)]
struct Relay {
    cursor: u64,
    had: Vec<u64>,
    is_told: bool,
    /// Heard that its cursor is from an earlier life.
    is_greeted: bool,
    refused: usize,
}

impl Relay {
    fn follow(&mut self, engine: &Engine<Sim>) {
        let cursor = Position(self.cursor);
        if cursor > engine.last_event().unwrap_or(Position(0)) && cursor >= engine.log_start() {
            // "Cursor in the future." It keeps the cursor and comes back some day.
            self.refused += 1;
            return;
        }
        self.is_greeted |= cursor > Position(0) && cursor < engine.log_start();
        loop {
            let answer = engine.events_after(Position(self.cursor), 10_000, Reads::Wait).unwrap();
            if answer.gap != Gap::None {
                self.is_told = true;
                self.had.clear();
            }
            self.had.extend(answer.events.iter().map(|event| event.0.0));
            self.cursor = answer.next.0;
            if answer.events.is_empty() {
                return;
            }
        }
    }
}

#[derive(Default)]
struct Outcome {
    /// Of the second life's events the relay had all.
    whole: usize,
    /// It didn't, and was told so.
    told: usize,
    /// Nobody told it.
    silent: usize,
    refused: usize,
    /// It came with a cursor from the first life and never heard that this is another one.
    unaware: usize,
}

/// Two lives of a host, with a relay that keeps its cursor. `starts` makes the time at which the second begins from the earliest at which it may.
fn two_lives(seed: u64, first_ms: u64, starts: impl Fn(&mut Random, u64) -> u64, outcome: &mut Outcome) {
    let mut random = Random::new(seed);
    let mut relay = Relay::default();
    let life = Life::on(Sim::new(seed), first_ms, None);
    let first = life.first();
    let mut end = first;
    for _ in 0..1 + random.below(20) {
        end = *life.write(&mut random).last().unwrap();
        if random.one_in(3) {
            relay.follow(&life.engine);
        }
    }
    // The last event ends within the next three pages.
    let written = end + 3 * 4096 - first;
    let earliest = first_ms + written.div_ceil(4096);

    let life = Life::on(Sim::new(seed + 1), starts(&mut random, earliest), None);
    let (mut events, cursor) = (vec![], relay.cursor);
    relay = Relay { cursor, ..Relay::default() };
    let forgets = random.one_in(3);
    for _ in 0..1 + random.below(30) {
        if random.one_in(6) {
            relay.follow(&life.engine);
        }
        events.extend(life.write(&mut random));
        if forgets && random.one_in(8) {
            life.clock.fetch_add(30 * HOUR, Ordering::Relaxed);
            while life.engine.keep() == 0 {}
        }
    }
    relay.follow(&life.engine);
    outcome.refused += relay.refused;
    let has_all = relay.had == events;
    outcome.whole += has_all as usize;
    outcome.told += (!has_all && relay.is_told) as usize;
    outcome.silent += (!has_all && !relay.is_told) as usize;
    outcome.unaware += (cursor > 0 && !relay.is_told && !relay.is_greeted) as usize;
}

/// The second life may begin as early as `segment::first_position` allows: the first one wrote 4,096 bytes for each millisecond. The relay gets all events of the
/// second life, or hears that some are gone. It is never refused, and if it had something of the first life it hears that it may have missed the rest of that.
#[test]
fn whoever_followed_the_first_life_gets_the_second() {
    let mut all = Outcome::default();
    for seed in crate::seeds(0, 600) {
        let first_ms = 1_790_000_000_000 + seed % 1000;
        two_lives(seed, first_ms, |random, earliest| earliest + random.pick(&[0, 0, 1, 5000, 30 * HOUR]), &mut all);
        // A store of before began at 2^32, as one does whose clock is wrong.
        two_lives(seed, 5000 + seed % 1000, |_, _| 1_790_000_000_000, &mut all);
    }
    println!("{} had all, {} were told of a gap, {} missed some without a word; {} refusals", all.whole, all.told, all.silent, all.refused);
    assert!(all.silent == 0 && all.refused == 0 && all.unaware == 0);
    crate::enough!(all.whole > 900 && all.told > 20);
}

/// The same with a clock that is wrong in the second life. This is what `first_position` mends, and no store can notice it here.
#[test]
fn a_second_life_without_a_clock() {
    let mut all = Outcome::default();
    for seed in crate::seeds(0, 200) {
        two_lives(seed, 5000, |_, _| 5000, &mut all);
        two_lives(seed, 1_790_000_000_000, |_, _| 5000, &mut all);
    }
    println!("{} had all, {} were told of a gap, {} missed some without a word; {} refusals", all.whole, all.told, all.silent, all.refused);
    crate::enough!(all.silent > 50 && all.refused > 200);
}

/// Where the log began, also for a store that starts again, and when the first files are gone.
#[test]
fn log_start_is_where_the_store_began() {
    for seed in crate::seeds(0, 100) {
        let mut random = Random::new(seed);
        let now_ms = 1_790_000_000_000 + seed % 1000;
        let mut life = Life::on(Sim::new(seed), now_ms, None);
        let first = life.first();
        assert_eq!(life.engine.log_start(), Position(first));
        for _ in 0..1 + random.below(20) {
            life.write(&mut random);
        }
        if random.one_in(2) {
            life = Life::on(life.disk.kill(), now_ms, None);
        }
        assert_eq!(life.engine.log_start(), Position(first));
        let before = life.engine.events_after(Position(first - 1), usize::MAX, Reads::Wait).unwrap();
        assert!(before.gap == Gap::None && !before.events.is_empty());
        life.clock.fetch_add(100 * HOUR, Ordering::Relaxed);
        while life.engine.keep() == 0 {}
        life.write(&mut random);
        for _ in 0..2 {
            assert_eq!(life.engine.log_start(), Position(first));
            assert!(life.engine.events_after(Position(first - 1), usize::MAX, Reads::Wait).unwrap().gap == Gap::Forgotten);
            life = Life::on(life.disk.kill(), now_ms + 100 * HOUR, None);
        }
    }
}

#[test]
fn where_a_store_begins() {
    let page = 4096;
    let by_clock = |now_ms: u64| START + page * (now_ms - YOUNGEST);
    let now_ms = 1_790_000_000_123;
    // The time, `first_position`, where it begins, and whether the owner hears that the clock is wrong.
    let cases = [
        (now_ms, None, by_clock(now_ms), false),
        (now_ms, Some(0), by_clock(now_ms), false),
        (now_ms, Some(by_clock(now_ms) - 1), by_clock(now_ms), false),
        (now_ms, Some(by_clock(now_ms) + 1), by_clock(now_ms) + page, false),
        (YOUNGEST, None, START, false),
        (YOUNGEST - 1, None, START, true),
        (0, None, START, true),
        (0, Some(START + 1), START + page, true),
        (LATEST, None, (1 << 53) - (1 << 49), false),
        (LATEST + 1, None, START, true),
        (u64::MAX, None, START, true),
    ];
    for (now_ms, least, first, is_wrong) in cases {
        let life = Life::on(Sim::new(1), now_ms, least);
        assert_eq!(life.first(), first, "at {now_ms}, not before {least:?}");
        let reports = std::mem::take(&mut *life.reports.lock().unwrap());
        assert_eq!(reports.len(), is_wrong as usize, "{reports:?}");
        assert!(reports.iter().all(|report| report.contains("the clock can't be right") && report.contains(&first.to_string())));
        let events = life.write(&mut Random::new(1));
        assert!(events[0] > first && events[0] < first + page);

        // It was made then, and a later start changes nothing in that, whatever the clock says.
        life.engine.close().unwrap();
        for later in [now_ms.saturating_add(HOUR), 0, now_ms] {
            let again = Life::on(life.disk.kill(), later, Some(START + 77 * page));
            assert_eq!(again.first(), first);
            assert!(again.reports.lock().unwrap().is_empty());
            assert_eq!(again.engine.last_event().unwrap().0, *events.last().unwrap());
        }
        assert_eq!(life.options.first_position, least.unwrap_or(START));
    }
}

/// The mark of a store that was closed, from a copy, beside a log that went on after it. It says that everything up to there is synced, and that is still true. It isn't
/// where the log ends, so nobody may write there: what came later would be written over.
#[test]
fn a_clean_mark_from_an_older_copy() {
    for seed in crate::seeds(0, 50) {
        let mut random = Random::new(seed);
        let now_ms = 1_790_000_000_000;
        let mut life = Life::on(Sim::new(seed), now_ms, None);
        let (mut events, mut mark) = (vec![], None);
        for _ in 0..2 {
            for _ in 0..1 + random.below(4) {
                events.extend(life.write(&mut random));
            }
            life.engine.close().unwrap();
            let disk = life.disk.kill();
            if let Some(mark) = mark.replace(disk.bytes("log/mark")) {
                for (at, change) in disk.bytes("log/mark").iter().zip(mark.iter()).map(|(now, then)| now ^ then).enumerate().filter(|it| it.1 != 0) {
                    disk.flip("log/mark", at, change);
                }
            }
            life = Life::on(disk, now_ms, None);
        }
        for _ in 0..2 {
            let found = life.engine.events_after(Position(life.first()), usize::MAX, Reads::Wait).unwrap();
            assert_eq!(found.events.iter().map(|event| event.0.0).collect::<Vec<_>>(), events, "seed {seed}");
            events.extend(life.write(&mut random));
            life = Life::on(life.disk.kill(), now_ms, None);
        }
    }
}
