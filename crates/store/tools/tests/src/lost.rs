//! Events that can't be read any more. Whoever comes to one waits there for some minutes, and then hears that something is missing and gets what is behind it. Nothing is
//! given up that can be read, or because the disk is away.

use crate::lives::Life;
use crate::sim::{Random, Sim, What};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use store::segment::HEADER;
use store::{Batch, Engine, Event, Gap, Options, Position, ReadError, Reads, names};

const NOW: u64 = 1_790_000_000_000;
const SECOND: u64 = 1000;
const HOUR: u64 = 3600 * SECOND;
const SEQ: usize = 5;
/// When the housekeeper looks at what couldn't be read, after the look before. The last look follows the fourth at once.
const LOOKS: [u64; 4] = [0, 10 * SECOND, 50 * SECOND, 240 * SECOND];
/// So many ranges have room.
const RANGES: usize = 1 << 16;

fn life(seed: u64) -> (Life, Random) {
    (Life::on(Sim::new(seed), NOW, None), Random::new(seed))
}

/// Writes events until there are so many files of the log, and gives where they stand.
fn fill(life: &Life, random: &mut Random, files: usize) -> Vec<u64> {
    let mut all = vec![];
    while logs(life).len() < files {
        all.extend(life.write(random));
    }
    all
}

/// The same store after a start. The disk knows a file by the name under which it was opened, so only now one of the log's can fail.
fn again(life: Life, now_ms: u64) -> Life {
    life.engine.close().unwrap();
    Life::on(life.disk.kill(), now_ms, None)
}

/// The files of the log by their first position.
fn logs(life: &Life) -> Vec<u64> {
    life.disk.files().keys().filter_map(|name| names::parse_segment(name.strip_prefix("log/")?)).collect()
}

/// Changes a byte of the event there, behind its number.
fn damage(life: &Life, position: u64) {
    let first = logs(life).into_iter().filter(|first| *first <= position).max().unwrap();
    life.disk.flip(&names::segment(first), HEADER + (position - first) as usize + SEQ + 8, 1);
}

/// What somebody gets who asks until there is nothing more: each event, and what was said to be missing in front of it. And the error at the end, if there is one.
fn all_behind(engine: &Engine<Sim>, from: u64, most: usize) -> (Vec<(u64, Gap)>, Option<ReadError>) {
    let (mut all, mut at, mut before) = (vec![], Position(from), Gap::None);
    loop {
        match engine.events_after(at, most, Reads::Wait) {
            Err(error) => return (all, Some(error)),
            Ok(found) => {
                assert!(found.gap == Gap::None || found.next > at, "it hears of the same gap again behind {at:?}");
                if found.gap != Gap::None {
                    before = found.gap;
                }
                at = found.next;
                if found.events.is_empty() {
                    // Something may be missing at the end.
                    if before != Gap::None {
                        all.push((at.0, before));
                    }
                    return (all, None);
                }
                for (position, _) in found.events {
                    all.push((position.0, std::mem::replace(&mut before, Gap::None)));
                }
            }
        }
    }
}

/// What `all_behind` has to give if these are lost.
fn without(events: &[u64], lost: &BTreeSet<u64>) -> Vec<(u64, Gap)> {
    let (mut all, mut before) = (vec![], Gap::None);
    for position in events {
        if lost.contains(position) {
            before = Gap::Lost;
        } else {
            all.push((*position, std::mem::replace(&mut before, Gap::None)));
        }
    }
    if before != Gap::None {
        all.push((*events.last().unwrap(), before));
    }
    all
}

fn all(events: &[u64]) -> Vec<(u64, Gap)> {
    without(events, &BTreeSet::new())
}

/// Lets some time go by, and the housekeeper do all that is due.
fn wait(life: &Life, ms: u64) {
    life.clock.fetch_add(ms, Ordering::Relaxed);
    let began = Instant::now();
    while life.engine.keep() == 0 {
        assert!(began.elapsed() < Duration::from_secs(60), "it has no end");
    }
}

/// What the owner heard since the last time.
fn heard(life: &Life) -> Vec<String> {
    std::mem::take(&mut *life.reports.lock().unwrap())
}

#[test]
fn a_damaged_event_is_passed_over_after_some_minutes() {
    for seed in crate::seeds(0, 40) {
        let (life, mut random) = life(seed);
        let mut events = fill(&life, &mut random, 3);
        let which = random.below(events.len() - 5);
        let (first, bad) = (life.first(), events[which]);
        let before = if which == 0 { first } else { events[which - 1] };
        damage(&life, bad);
        let waits = (all(&events[..which]), Some(ReadError::Failed));

        // Whoever comes gets what stands before it, and an error there, and that is so for five minutes.
        assert_eq!(all_behind(&life.engine, first, 3000), waits);
        assert_eq!(heard(&life), [format!("the event at {bad} can't be read, or isn't as it was written")]);
        for ms in [0, 9, 1, 49, 1, 239] {
            wait(&life, ms * SECOND);
            assert_eq!(all_behind(&life.engine, first, 3000), waits);
            assert!(heard(&life).is_empty());
        }
        events.extend(life.write(&mut random));
        wait(&life, SECOND);
        let lost = BTreeSet::from([bad]);
        let told = heard(&life);
        assert!(told.len() == 1 && told[0].starts_with(&format!("the event at {bad} can't be read any more")), "{told:?}");

        for most in [0, 3000, usize::MAX] {
            assert_eq!(all_behind(&life.engine, first, most), (without(&events, &lost), None));
            // The first answer that somebody gets may be this one, also if it doesn't wait for the disk.
            for reads in [Reads::Wait, Reads::Cached] {
                let found = life.engine.events_after(Position(before), most, reads).unwrap();
                assert!(found.gap == Gap::Lost && found.events[0].0.0 == events[which + 1] && found.next.0 >= events[which + 1]);
            }
        }
        // Whoever is behind it hears nothing, and neither does one who gets what is in front of it.
        let behind = life.engine.events_after(Position(bad), 0, Reads::Wait).unwrap();
        assert!(behind.gap == Gap::None && behind.events[0].0.0 == events[which + 1]);
        if which > 0 {
            let found = life.engine.events_after(Position(first), usize::MAX, Reads::Wait).unwrap();
            assert!(found.gap == Gap::None && found.next.0 == before && found.events.len() == which);
        }
        // There is a checkpoint by then. Without one a start would have to read it.
        wait(&life, 7 * HOUR);
        assert!(heard(&life).is_empty());

        // The next start tries it again, and begins with the time.
        let again = again(life, NOW + 8 * HOUR);
        assert_eq!(all_behind(&again.engine, first, 3000), waits);
        if random.one_in(2) {
            damage(&again, bad);
            assert_eq!(all_behind(&again.engine, first, 3000), (all(&events), None));
        } else {
            for ms in LOOKS {
                assert_eq!(all_behind(&again.engine, first, 3000), waits);
                wait(&again, ms);
            }
            assert_eq!(all_behind(&again.engine, first, 3000), (without(&events, &lost), None));
        }
    }
}

/// The disk fails now and then, or for some minutes. What can be read at one of the looks stays.
#[test]
fn an_event_that_can_be_read_again_stays() {
    for seed in crate::seeds(0, 60) {
        let (life, mut random) = life(seed);
        let events = fill(&life, &mut random, 3);
        let bad = events[random.below(events.len() - 5)];
        let life = again(life, NOW);
        let first = life.first();
        // At how many looks it can't be read, and whether it is the disk or a byte that changes back.
        let looks = random.below(4);
        let is_changed = random.one_in(2);
        if is_changed {
            damage(&life, bad);
        } else {
            let file = logs(&life).into_iter().filter(|first| *first <= bad).max().unwrap();
            life.disk.fail(What::Read, &names::segment(file), 0, usize::MAX);
        }
        assert_eq!(all_behind(&life.engine, first, 3000).1, Some(ReadError::Failed));
        for ms in &LOOKS[..looks] {
            wait(&life, *ms);
            assert_eq!(all_behind(&life.engine, first, 3000).1, Some(ReadError::Failed));
        }
        if is_changed { damage(&life, bad) } else { life.disk.stop_failing() };
        heard(&life);
        for _ in 0..10 {
            wait(&life, 50 * SECOND);
            assert_eq!(all_behind(&life.engine, first, 3000), (all(&events), None));
        }
        assert!(heard(&life).is_empty());
    }
}

/// Two are damaged, and the ones between and behind them after that, before the last look. Those could be read at one, so they aren't given up with the two.
#[test]
fn what_fails_later_waits_as_long() {
    for seed in crate::seeds(0, 40) {
        let (life, mut random) = life(seed);
        let (events, first) = (fill(&life, &mut random, 2), life.first());
        let mut lost: BTreeSet<u64> = events[..5].iter().copied().step_by(2).take(2).collect();
        let late = [events[1], events[3]];
        lost.iter().for_each(|bad| damage(&life, *bad));
        let waits = |life: &Life| assert_eq!(all_behind(&life.engine, first, 3000), (vec![], Some(ReadError::Failed)));
        waits(&life);
        let when = 1 + random.below(3);
        for (look, ms) in LOOKS.into_iter().enumerate() {
            if look == when {
                late.iter().for_each(|bad| damage(&life, *bad));
            }
            wait(&life, ms);
        }
        let told = heard(&life);
        assert!(told.len() == 2 && told[1].starts_with(&format!("2 events, the first at {} and the last at {}, can't be read any more", events[0], events[2])), "{told:?}");
        lost.extend(late);
        for ms in LOOKS {
            waits(&life);
            wait(&life, ms);
        }
        assert_eq!(all_behind(&life.engine, first, 3000), (without(&events, &lost), None), "seed {seed}");
        assert!(heard(&life).last().unwrap().starts_with(&format!("2 events, the first at {} and the last at {}, ", late[0], late[1])));
    }
}

/// Many in one file, and even all of them: they go together, so nobody has to wait five minutes for each. What can be read between them is still given.
#[test]
fn a_file_of_damaged_events() {
    for seed in crate::seeds(0, 80) {
        let (life, mut random) = life(seed);
        let events = fill(&life, &mut random, 5);
        let life = again(life, NOW);
        let (files, first) = (logs(&life), life.first());
        let from = random.below(2);
        let there = |file: usize| {
            let file = files[file]..files[file + 1];
            events.iter().copied().filter(move |event| file.contains(event))
        };
        // The disk has nothing of the file any more, or not every second event, or some have another byte, or it has nothing of the next file either.
        let lost: BTreeSet<u64> = match seed % 4 {
            0 => there(from).collect(),
            1 => there(from).step_by(2).collect(),
            2 => there(from).filter(|_| random.one_in(3)).collect(),
            _ => there(from).chain(there(from + 1)).collect(),
        };
        match seed % 4 {
            0 => life.disk.fail(What::Read, &names::segment(files[from]), 0, usize::MAX),
            3 => (from..from + 2).for_each(|file| life.disk.fail(What::Read, &names::segment(files[file]), 0, usize::MAX)),
            _ => lost.iter().for_each(|event| damage(&life, *event)),
        }
        let Some(bad) = lost.first() else { continue };
        let waits = (all(&events[..events.iter().position(|event| event == bad).unwrap()]), Some(ReadError::Failed));
        // Somebody may have come to the last one in the file before anybody comes to the first.
        let last = *lost.range(..files[from + 1]).next_back().unwrap();
        let is_later = seed % 3 == 0 && last != *bad;
        for ms in LOOKS {
            if is_later {
                assert!(life.engine.events_after(Position(last - 1), 1, Reads::Wait).is_err());
            } else {
                assert_eq!(all_behind(&life.engine, first, 3000), waits);
            }
            wait(&life, ms);
        }
        assert_eq!(all_behind(&life.engine, first, 3000), (without(&events, &lost), None), "seed {seed}");
        let told = heard(&life);
        assert!(told.len() == 2 && told[1].contains("any more"), "{told:?}");
        assert!(lost.len() == 1 || told[1].contains(&format!("{} events, the first at {bad} and the last at {}", lost.len(), lost.last().unwrap())), "{told:?}");
    }
}

/// The same if somebody has come to a later one first, and if another one is damaged while the first is looked at.
#[test]
fn one_after_the_other() {
    for seed in crate::seeds(0, 40) {
        let (life, mut random) = life(seed);
        let (events, first) = (fill(&life, &mut random, 3), life.first());
        let mut lost = BTreeSet::new();
        for _ in 0..1 + random.below(4) {
            let bad = events[random.below(events.len() - 5)];
            if lost.insert(bad) {
                damage(&life, bad);
            }
            let found = life.engine.events_after(Position(bad - 1), 0, Reads::Wait);
            assert!(found.is_err_and(|error| error == ReadError::Failed));
            for ms in &LOOKS[..random.below(3)] {
                wait(&life, *ms);
            }
        }
        // Each place may take five minutes, if it was damaged after the first look at the others.
        let count = lost.len();
        for _ in 0..=count {
            for ms in LOOKS {
                let _ = all_behind(&life.engine, first, 3000);
                wait(&life, ms);
            }
        }
        assert_eq!(all_behind(&life.engine, first, 3000), (without(&events, &lost), None), "seed {seed}");
    }
}

/// The first place goes first, also if somebody came to a later one after that.
#[test]
fn the_first_one_goes_first() {
    let (life, mut random) = life(4);
    let (events, first) = (fill(&life, &mut random, 3), life.first());
    let bad = [events[2], events[events.len() - 5]];
    assert!(logs(&life).iter().any(|file| bad[0] < *file && *file < bad[1]));
    for bad in bad {
        damage(&life, bad);
        assert!(life.engine.events_after(Position(bad - 1), 0, Reads::Wait).is_err());
    }
    for ms in LOOKS {
        wait(&life, ms);
    }
    let (had, error) = all_behind(&life.engine, first, 3000);
    assert!(error.is_some() && had.last().unwrap().0 > bad[0], "{had:?}");
}

/// If nothing of the log can be read, nothing is lost: the disk is away.
#[test]
fn a_disk_that_is_away_has_lost_nothing() {
    for seed in crate::seeds(0, 20) {
        let (life, mut random) = life(seed);
        let (events, first) = (fill(&life, &mut random, 3), life.first());
        life.disk.fail(What::Read, "log/", 0, usize::MAX);
        for _ in 0..30 {
            assert_eq!(all_behind(&life.engine, first, 3000), (vec![], Some(ReadError::Failed)));
            wait(&life, 60 * SECOND);
        }
        assert!(!heard(&life).iter().any(|told| told.contains("any more")));
        life.disk.stop_failing();
        assert_eq!(all_behind(&life.engine, first, 3000), (all(&events), None));
        wait(&life, 300 * SECOND);

        // One is damaged after that, and it goes.
        let bad = events[random.below(events.len() - 5)];
        damage(&life, bad);
        for ms in LOOKS {
            assert_eq!(all_behind(&life.engine, first, 3000).1, Some(ReadError::Failed));
            wait(&life, ms);
        }
        assert_eq!(all_behind(&life.engine, first, 3000), (without(&events, &BTreeSet::from([bad])), None));
    }
}

/// It can be read, and takes nothing any more. The store finds that out without writing to its log, which would be its end.
#[test]
fn a_disk_that_takes_nothing_has_lost_nothing() {
    for (seed, what) in [What::Write, What::Sync].into_iter().enumerate() {
        let (life, mut random) = life(seed as u64);
        let mut events = fill(&life, &mut random, 3);
        damage(&life, events[1]);
        life.disk.fail(what, "log/", 0, usize::MAX);
        for ms in LOOKS.into_iter().chain([300 * SECOND; 3]) {
            assert_eq!(all_behind(&life.engine, life.first(), 3000), (all(&events[..1]), Some(ReadError::Failed)));
            wait(&life, ms);
        }
        let told = heard(&life);
        assert!(!told.iter().any(|told| told.contains("read any more") || told.contains("closed")), "{told:?}");
        life.disk.stop_failing();
        events.extend(life.write(&mut random));
        for _ in 0..4 {
            wait(&life, 300 * SECOND);
        }
        assert_eq!(all_behind(&life.engine, life.first(), 3000), (without(&events, &BTreeSet::from([events[1]])), None));
    }
}

/// It goes away and comes back while the store looks. A look counts only if the disk is there before it, and the last one if it's there behind it too.
#[test]
fn a_disk_that_comes_and_goes_has_lost_nothing() {
    for seed in crate::seeds(0, 120) {
        let (life, mut random) = life(seed);
        let events = fill(&life, &mut random, 3);
        let life = again(life, NOW);
        let first = life.first();
        life.disk.fail(What::Read, "log/", 0, usize::MAX);
        assert!(all_behind(&life.engine, first, 3000).1.is_some());
        // What asks for the disk reads one event. Until the fourth look it's there for that at most.
        let (start, count) = (random.below(2), random.below(2 * events.len()));
        for ms in &LOOKS[..3] {
            life.disk.stop_failing();
            life.disk.fail(What::Read, "log/", start, usize::MAX);
            wait(&life, *ms);
        }
        for _ in 0..4 {
            life.disk.stop_failing();
            if start == 1 && random.one_in(3) {
                // It's there between the fourth look and the last one, and then only when that is over.
                life.disk.fail(What::Read, "log/", 1, events.len());
                life.disk.fail(What::Read, "log/", events.len() + 2, usize::MAX);
            } else {
                life.disk.fail(What::Read, "log/", if random.one_in(2) { start } else { random.below(events.len()) }, count);
            }
            wait(&life, 300 * SECOND);
        }
        life.disk.stop_failing();
        assert_eq!(all_behind(&life.engine, first, 3000), (all(&events), None), "seed {seed}");
        assert!(!heard(&life).iter().any(|told| told.contains("any more")));
    }
}

/// The disk is there if a few events can be read, wherever they are.
#[test]
fn one_that_can_be_read_is_enough() {
    for seed in crate::seeds(0, 30) {
        let (life, mut random) = life(seed);
        let events = fill(&life, &mut random, 4);
        let (files, first) = (logs(&life), life.first());
        // Of each file's events the first one or two, and the newest of all.
        let mut lost: BTreeSet<u64> = files.iter().flat_map(|file| events.iter().filter(move |event| *event > file).take(1 + random.below(2))).copied().collect();
        lost.insert(events[events.len() - 1]);
        lost.iter().for_each(|event| damage(&life, *event));
        for ms in [LOOKS; 6].concat() {
            let _ = all_behind(&life.engine, first, 3000);
            wait(&life, ms);
        }
        // Whoever comes to the newest ones gets them from memory.
        let found = all_behind(&life.engine, first, 3000);
        assert!(found.1.is_none(), "seed {seed}");
        assert!(events[..events.len() - 20].iter().all(|event| lost.contains(event) != found.0.iter().any(|it| it.0 == *event)));
    }
}

/// The same store after a start, where each read of the housekeeper takes so many milliseconds: it asks for the time before each, and here that takes a while.
fn slowed(life: Life) -> (Life, Arc<AtomicU64>) {
    life.engine.close().unwrap();
    let mut options = life.options.clone();
    options.mark_ms = HOUR;
    let (time, slow) = (life.clock.clone(), Arc::new(AtomicU64::new(0)));
    let sleep = slow.clone();
    options.clock = Arc::new(move || {
        std::thread::sleep(Duration::from_millis(sleep.load(Ordering::Relaxed)));
        time.load(Ordering::Relaxed)
    });
    options.steady = crate::forwards(options.clock.clone());
    let disk = life.disk.kill();
    let engine = Engine::open_on(disk.clone(), &options).unwrap();
    (Life { disk, engine, options, ..life }, slow)
}

/// Also if it takes long to say that, and it's the newest file that is damaged, the disk is there if the file before that can be read.
#[test]
fn a_slow_disk_is_there_too() {
    let (life, mut random) = life(5);
    let mut events = fill(&life, &mut random, 3);
    let newest = logs(&life)[2];
    while events.iter().filter(|event| **event > newest).count() < 4 {
        events.extend(life.write(&mut random));
    }
    let (life, slow) = slowed(life);
    while life.engine.keep() == 0 {}
    let lost = events.iter().filter(|event| **event > newest);
    lost.for_each(|event| damage(&life, *event));
    assert!(all_behind(&life.engine, life.first(), 3000).1.is_some());
    slow.store(350, Ordering::Relaxed);
    let pause = std::iter::repeat_with(|| life.engine.keep()).find(|pause| *pause > 0);
    assert_eq!(pause, Some(LOOKS[1]), "the first look doesn't count");
}

/// If it is away and takes long to say so, the housekeeper doesn't try for longer than a turn whether it's there.
#[test]
fn a_slow_disk_that_is_away_holds_nothing_up() {
    let (mut life, mut random) = life(5);
    fill(&life, &mut random, 5);
    let slow;
    (life, slow) = slowed(life);
    while life.engine.keep() == 0 {}
    life.disk.fail(What::Read, "log/", 0, usize::MAX);
    assert!(all_behind(&life.engine, life.first(), 3000).1.is_some());
    slow.store(350, Ordering::Relaxed);
    let before = life.disk.reads();
    life.engine.keep();
    let tried = life.disk.reads() - before;
    assert!(tried == 4, "it tries {tried} times");
}

/// A bad disk may take long to say that it can't read something. The housekeeper does everything else in between, and the look comes to its end all the same.
#[test]
fn a_slow_look_has_turns() {
    let life = Life::on(Sim::new(1), NOW, None);
    let mut batch = Batch::empty();
    let count = 1000;
    for n in 1..=count {
        let bytes = [&[0; SEQ - 1][..], &[0x1b], &(n as u64).to_be_bytes(), &[7]].concat();
        batch.events.push(Event { account: 0, bytes, seq_at: SEQ, time_ms: NOW });
    }
    life.engine.submit(batch).unwrap();
    while life.engine.sync() {}
    life.write(&mut Random::new(1));
    let events: Vec<u64> = all_behind(&life.engine, 0, 1 << 20).0.iter().map(|event| event.0).collect();
    let mut lost = events[..count].to_vec();
    let kept = lost.split_off(count - 1);
    let (life, slow) = slowed(life);
    let engine = &life.engine;
    lost.iter().for_each(|event| damage(&life, *event));
    assert!(engine.events_after(Position(0), 0, Reads::Wait).is_err());
    slow.store(5, Ordering::Relaxed);
    let mut rounds = 0;
    loop {
        let before = life.disk.reads();
        let pause = engine.keep();
        let tried = life.disk.reads() - before;
        // A turn is a second, and each takes 5 ms, or longer if the machine has much to do.
        assert!(tried < 250, "it does nothing else until it has tried {tried}");
        rounds += 1;
        if pause > 0 {
            break;
        }
    }
    assert!(rounds >= 4, "{rounds} rounds");
    slow.store(0, Ordering::Relaxed);
    for ms in &LOOKS[1..] {
        life.clock.fetch_add(*ms, Ordering::Relaxed);
        while engine.keep() == 0 {}
    }
    let left = engine.events_after(Position(0), 0, Reads::Wait).unwrap();
    assert!(left.gap == Gap::Lost && left.events[0].0.0 == kept[0]);
    let told = heard(&life);
    assert!(told.last().unwrap().starts_with(&format!("{} events, ", count - 1)), "{told:?}");
}

/// Who comes from before what was forgotten hears that, also if the next one was lost.
#[test]
fn forgotten_goes_before_lost() {
    let (life, mut random) = life(3);
    let old = life.write(&mut random);
    life.clock.fetch_add(10 * HOUR, Ordering::Relaxed);
    let new = fill(&life, &mut random, 3);
    damage(&life, new[0]);
    for ms in LOOKS {
        assert!(all_behind(&life.engine, 0, 3000).1.is_some());
        wait(&life, ms);
    }
    let gap = |from: u64| {
        let found = life.engine.events_after(Position(from), 0, Reads::Wait).unwrap();
        (found.gap, found.events[0].0.0)
    };
    assert_eq!((gap(old[0] - 1), gap(old[old.len() - 1])), ((Gap::None, old[0]), (Gap::Lost, new[1])));
    life.clock.store(NOW + life.options.keep_events_ms + 5 * HOUR, Ordering::Relaxed);
    wait(&life, 0);
    assert_eq!((gap(old[0] - 1), gap(old[old.len() - 1])), ((Gap::Forgotten, new[1]), (Gap::Lost, new[1])));
}

/// If the clock is set back while something is tried, nobody waits for it to come there again.
#[test]
fn a_clock_that_is_set_back() {
    for when in 1..4 {
        let (life, mut random) = life(when as u64);
        let events = fill(&life, &mut random, 3);
        damage(&life, events[0]);
        for (look, ms) in LOOKS.into_iter().enumerate() {
            assert!(all_behind(&life.engine, life.first(), 3000).1.is_some());
            if look == when {
                life.clock.fetch_sub(2 * HOUR, Ordering::Relaxed);
                // Whatever passes from here on counts.
                (life.options.steady)();
            }
            wait(&life, ms);
        }
        assert_eq!(all_behind(&life.engine, life.first(), 3000), (without(&events, &BTreeSet::from([events[0]])), None));
    }
}

/// What is only not in memory isn't tried: that would be a whole file for each such read.
#[test]
fn a_cold_read_is_no_damage() {
    let (life, mut random) = life(1);
    let events = fill(&life, &mut random, 3);
    life.disk.cold(256);
    assert_eq!(life.engine.events_after(Position(0), 0, Reads::Cached).err(), Some(ReadError::Cold));
    assert_eq!(life.engine.shared.unread(), None);
    damage(&life, events[0]);
    assert_eq!(life.engine.events_after(Position(0), 0, Reads::Wait).err(), Some(ReadError::Failed));
    assert_eq!(life.engine.shared.unread(), Some(events[0]));
}

/// The owner hears whose they are, and consumers nothing of those whose account is gone.
#[test]
fn the_accounts_are_named() {
    let (life, mut random) = life(1);
    let mut batch = Batch::empty();
    for _ in 1..=13 {
        let account = life.engine.reserve_account();
        batch.accounts.push((account, format!("did:plc:{account}")));
        let mut bytes = random.bytes(600);
        bytes[SEQ - 1] = 0x1b;
        batch.events.push(Event { account, bytes, seq_at: SEQ, time_ms: NOW });
    }
    life.engine.submit(batch).unwrap();
    while life.engine.sync() {}
    let events: Vec<u64> = all_behind(&life.engine, 0, 0).0.iter().map(|event| event.0).collect();
    fill(&life, &mut random, 3);
    let mut from = 0;
    for (count, whose) in [(1, "Of account 1 (did:plc:1), "), (12, ", 11 (did:plc:11) and 2 more, ")] {
        heard(&life);
        let bad = &events[from..from + count];
        bad.iter().for_each(|event| damage(&life, *event));
        for ms in LOOKS {
            assert!(all_behind(&life.engine, 0, 0).1.is_some());
            wait(&life, ms);
        }
        assert!(all_behind(&life.engine, 0, 0).1.is_none());
        let told = heard(&life).join("; ");
        assert!(told.contains(whose), "{told}");
        let what = format!("{count} events, the first at {} and the last at {}, can't be read any more", bad[0], bad[count - 1]);
        assert!(count == 1 || told.contains(&what), "{told}");
        from += count;
    }
    // Once the account is gone, nothing of it is missing.
    let gap = || life.engine.events_after(Position(events[11]), 0, Reads::Wait).unwrap().gap;
    assert_eq!(gap(), Gap::Lost);
    let mut batch = Batch::empty();
    batch.deletions.push(13);
    life.engine.submit(batch).unwrap();
    while life.engine.sync() {}
    assert_eq!(gap(), Gap::None);
}

/// More than there is room for: consumers wait at the first one that has none, until it is forgotten.
#[test]
fn more_than_can_be_noted() {
    let mut options = Options::new();
    options.recent_bytes = 0;
    options.by_hand = true;
    options.segment_bytes = 64 << 20;
    let life = Life::with(Sim::new(1), NOW, options);
    let mut batch = Batch::empty();
    let count = 2 * RANGES + 8;
    for n in 1..=count {
        let bytes = [&[0; SEQ - 1][..], &[0x1b], &(n as u64).to_be_bytes(), &[7]].concat();
        batch.events.push(Event { account: 0, bytes, seq_at: SEQ, time_ms: NOW });
        if n % 10_000 == 0 || n == count {
            life.engine.submit(std::mem::replace(&mut batch, Batch::empty())).unwrap();
            while life.engine.sync() {}
        }
    }
    let (first, most) = (life.first(), 1 << 20);
    let events: Vec<u64> = all_behind(&life.engine, first, most).0.iter().map(|event| event.0).collect();
    assert_eq!(events.len(), count);
    // Those in memory needn't be read.
    let mut random = Random::new(1);
    for _ in 0..5 {
        life.write(&mut random);
    }
    let bad: BTreeSet<u64> = events.iter().copied().step_by(2).collect();
    bad.iter().for_each(|event| damage(&life, *event));
    for ms in LOOKS {
        assert_eq!(all_behind(&life.engine, first, most), (vec![], Some(ReadError::Failed)));
        wait(&life, ms);
    }
    heard(&life);
    let should = without(&events[..2 * RANGES], &bad);
    for _ in 0..3 {
        assert_eq!(all_behind(&life.engine, first, most), (should.clone(), Some(ReadError::Failed)));
        wait(&life, 400 * SECOND);
    }
    let told = heard(&life);
    assert!(told.len() == 2 && told[1].contains("too many others"), "{told:?}");
    // A day later there is room again, and nobody needs it.
    wait(&life, 26 * HOUR);
    assert_eq!(life.engine.shared.feed.lock().unwrap().room_for_lost(), RANGES);
    let (left, error) = all_behind(&life.engine, first, most);
    assert!(error.is_none() && left.len() <= 1, "{} are left, {error:?}", left.len());
}

/// The housekeeper doesn't sleep longer than until the next look.
#[test]
fn it_sleeps_until_the_next_look() {
    let mut options = Options::new();
    options.recent_bytes = 0;
    options.segment_bytes = 64 << 10;
    options.by_hand = true;
    options.mark_ms = HOUR;
    let life = Life::with(Sim::new(7), NOW, options);
    let events = fill(&life, &mut Random::new(7), 3);
    damage(&life, events[3]);
    let sleeps = || (0..100).map(|_| life.engine.keep()).find(|pause| *pause > 0).unwrap();
    sleeps();
    assert!(all_behind(&life.engine, life.first(), 3000).1.is_some());
    for ms in &LOOKS[1..] {
        assert_eq!(sleeps(), *ms);
        life.clock.fetch_add(*ms, Ordering::Relaxed);
    }
    sleeps();
    assert!(all_behind(&life.engine, life.first(), 3000).1.is_none());
}

/// The first look comes at once, however long the housekeeper would have slept.
#[test]
fn the_housekeeper_is_woken() {
    let (life, mut random) = life(6);
    let events = fill(&life, &mut random, 3);
    life.engine.close().unwrap();
    let mut options = Options::new();
    options.recent_bytes = 0;
    options.mark_ms = 100_000;
    let life = Life::with(life.disk.kill(), NOW, options);
    damage(&life, events[3]);
    // Until it has slept for half a second.
    let done = || life.disk.reads() + life.disk.operations();
    let (mut before, mut since) = (done(), Instant::now());
    while since.elapsed() < Duration::from_millis(500) {
        std::thread::sleep(Duration::from_millis(1));
        if std::mem::replace(&mut before, done()) != done() {
            since = Instant::now();
        }
    }
    let before = life.disk.reads();
    let started = life.engine.shared.unread();
    assert!(life.engine.events_after(Position(events[3] - 1), 0, Reads::Wait).is_err() && started.is_none());
    let began = Instant::now();
    while life.disk.reads() <= before + 2 {
        // By itself it would look after 5 s.
        assert!(began.elapsed() < Duration::from_secs(3), "it sleeps on");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The same with its threads.
#[test]
fn with_threads() {
    let (life, mut random) = life(5);
    let (events, first) = (fill(&life, &mut random, 3), life.first());
    life.engine.close().unwrap();
    let mut options = Options::new();
    options.recent_bytes = 0;
    options.segment_bytes = 64 << 10;
    options.mark_ms = 20;
    let life = Life::with(life.disk.kill(), NOW, options);
    damage(&life, events[3]);
    let began = Instant::now();
    let found = loop {
        let found = all_behind(&life.engine, first, 3000);
        if found.1.is_none() {
            break found.0;
        }
        assert!(began.elapsed() < Duration::from_secs(60), "it waits for ever");
        life.clock.fetch_add(SECOND, Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(found, without(&events, &BTreeSet::from([events[3]])));
    assert!(life.clock.load(Ordering::Relaxed) >= NOW + LOOKS.iter().sum::<u64>());
}
