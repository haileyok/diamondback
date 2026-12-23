//! What crates/backup removes, and what it must not: made-up histories of a server over weeks, with restores in between, and then every hour that an operator may want to go back to.
#![cfg(real_store)]

use backup::cleaning::{each, plan};
use backup::history::{History, Life, Point};
use backup::names::{self, Checkpoint, List, PART, Part, Piece};
use backup::seal::Keys;
use backup::target::Target;
use backup::texts::{Base, Claim, write_needs};
use std::collections::BTreeMap;

const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;

/// A generator that needs no crate.
struct Dice(u64);

impl Dice {
    fn below(&mut self, most: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % most
    }
}

/// Something that the state needs from one position up to another, and when it was sent.
struct Thing {
    name: names::Name,
    from: u64,
    to: u64,
    sent_ms: u64,
}

struct World {
    history: History,
    things: Vec<Thing>,
    now: u64,
    /// What the server's own clock says, and when each piece was really written, by its life and its end.
    ours: u64,
    truth: BTreeMap<(u32, u64), u64>,
}

fn copy(history: &History) -> History {
    let lives = history.lives.iter().map(|(number, life)| (*number, Life { claim: life.claim.clone(), pieces: life.pieces.clone(), checkpoints: life.checkpoints.clone(), lists: life.lists.clone(), came: life.came.clone() }));
    History { lives: lives.collect(), lost: vec![], ends: BTreeMap::new() }
}

/// Whose clock is wrong now and then, for some hours, by hours or by weeks.
#[derive(Clone, Copy, PartialEq)]
enum Off {
    Nobody,
    /// The server's, and that of the bucket is right.
    Ours,
    /// The backup is a folder, so both are the same one.
    Both,
}

impl Off {
    fn of(seed: u64) -> Off {
        [Off::Nobody, Off::Ours, Off::Both][seed as usize % 3]
    }
}

/// Lets a server live for so many days, and calls `each_day` with all that there ever was.
fn live(dice: &mut Dice, days: u64, begin: u64, whose: Off, mut each_day: impl FnMut(&World)) -> World {
    let claim = |life: u32, first: u64, base: Option<Base>, time_ms: u64| Claim { life, host: "pds.test".into(), store: vec![1; 32], first, base, jumps: vec![], time_ms, secrets: vec![] };
    let mut world = World { history: History { lives: BTreeMap::new(), lost: vec![], ends: BTreeMap::new() }, things: Vec::new(), now: begin, ours: begin, truth: BTreeMap::new() };
    let mut off = (0i64, 0u64);
    world.history.lives.insert(1, Life { claim: claim(1, 4096, None, begin), pieces: vec![], checkpoints: vec![], lists: vec![], came: BTreeMap::new() });
    let (mut life, mut at) = (1u32, 4096u64);
    // The files of the log that the store still has, and the small pieces of the newest.
    let mut segments = vec![at];
    let mut small: Vec<Piece> = Vec::new();
    let mut listed = 0;
    while world.now < begin + days * DAY {
        world.now += dice.below(HOUR) + 1;
        if whose != Off::Nobody && dice.below(60) == 0 && world.now > off.1 + DAY {
            // Two that are one can't be told from right ones if they are ahead for more than a day, or behind by less than two or three: then things go that much too early.
            let hours = if whose == Off::Both { [-72, -72, -72, -1000, 3, 40, 1000] } else { [-2, -30, -72, -1000, 3, 40, 1000] }[dice.below(7) as usize];
            off = (hours * HOUR as i64, world.now + dice.below(if whose == Off::Both { 22 } else { 30 } * HOUR));
        }
        world.ours = if world.now < off.1 { world.now.saturating_add_signed(off.0) } else { world.now };
        let now = world.ours;
        let came = if whose == Off::Both { now } else { world.now };
        let length = 4096 * (1 + dice.below(5));
        let piece = Piece { life, start: at, end: at + length, time_ms: now, sure_ms: now };
        at += length;
        world.truth.insert((life, at), world.now);
        let its = world.history.lives.get_mut(&life).unwrap();
        its.pieces.push(piece);
        its.came.insert(piece.name(), came);
        small.push(piece);
        // A thing or two are named, and others are no longer needed.
        for _ in 0..dice.below(3) {
            let number = world.things.len() as u64;
            let mut name = [0; 16];
            name[..8].copy_from_slice(&number.wrapping_mul(0x9e37_79b9_7f4a_7c15).to_be_bytes());
            world.things.push(Thing { name, from: at, to: u64::MAX, sent_ms: world.now - dice.below(60_000) });
        }
        if dice.below(2) == 0 && !world.things.is_empty() {
            // Mostly a young one, which may never have been there when a list was made.
            let count = world.things.len() as u64;
            let which = (count - 1 - if dice.below(3) > 0 { dice.below(count.min(8)) } else { dice.below(count) }) as usize;
            let thing = &mut world.things[which];
            thing.to = thing.to.min(at);
        }
        if dice.below(12) == 0 {
            // A new file of the log. The pieces of the old one are joined.
            if small.len() > 3 {
                let last = small[small.len() - 1];
                let large = Piece { life, start: small[0].start, end: last.end, time_ms: last.time_ms, sure_ms: last.sure_ms };
                its.pieces.push(large);
                its.came.insert(large.name(), came);
            }
            small.clear();
            segments.push(at);
        }
        if dice.below(9) == 0 {
            let oldest = segments[segments.len().saturating_sub(3)];
            its.checkpoints.push((Checkpoint { life, from: at, end: at, oldest }, 1));
            // The store needs nothing in front of that any more.
            segments.retain(|first| *first >= oldest);
        }
        its.pieces.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
        if world.now >= listed + DAY {
            listed = world.now;
            let list = List { life, start: at, end: at, time_ms: now, broken: 0 };
            its.lists.push((list, 1));
            its.came.insert(list.name(Part { number: 0, count: 1 }), came);
            each_day(&world);
        }
        if dice.below(24 * 9) == 0 {
            let its = &world.history.lives[&life];
            // The disk is lost, and the server comes back at some point of the last hours, or of the last days.
            let pieces = &its.pieces;
            if pieces.len() < 2 {
                continue;
            }
            let back = pieces[pieces.len() - 1 - dice.below((pieces.len() as u64 - 1).min(60)) as usize];
            let point = Point::behind(&back);
            if world.history.ways(&point).is_empty() || world.history.newest(life).is_none() {
                continue;
            }
            let oldest = world.history.ways(&point)[0].1[0].piece.start;
            let first = at + (1 << 40);
            for thing in &mut world.things {
                // What came after the point is gone, and what was gone since is back.
                if thing.from > back.end {
                    thing.to = thing.from;
                } else if thing.to > back.end && thing.to != u64::MAX {
                    thing.to = u64::MAX;
                }
            }
            let base = Some(Base { life, at: back.end });
            life += 1;
            at = first;
            small.clear();
            segments = vec![oldest, first];
            let checkpoints = vec![(Checkpoint { life, from: first, end: first, oldest }, 1)];
            world.history.lives.insert(life, Life { claim: claim(life, first, base, now), pieces: vec![], checkpoints, lists: vec![], came: BTreeMap::new() });
            listed = 0;
        }
    }
    world
}

/// Where somebody ends who wants the state of this time: in the life that there was, at the last piece from before it. Only what has a list counts as a backup.
fn wanted(world: &World, time_ms: u64) -> Option<Point> {
    let written = |life: u32, at: u64| world.truth.range((life, at)..).next().map_or(u64::MAX, |(_, time)| *time);
    let (number, life) = world.history.lives.iter().rev().find(|(number, life)| life.lists.first().is_some_and(|(list, _)| written(**number, list.end) <= time_ms))?;
    let piece = life.pieces.iter().filter(|piece| world.truth[&(*number, piece.end)] <= time_ms).max_by_key(|piece| piece.end)?;
    Some(Point::behind(piece))
}

/// A history without what isn't kept.
fn cleaned(history: &History, now: u64, keep: u64) -> History {
    let mut left = copy(history);
    let Some(kept) = plan(history, now, keep) else { return left };
    for life in left.lives.values_mut() {
        life.pieces.retain(|piece| kept.pieces.contains(&piece.name()));
        life.checkpoints.retain(|(checkpoint, _)| kept.checkpoints.contains(checkpoint));
        life.lists.retain(|list| kept.lists.contains(list));
    }
    left
}

#[test]
fn every_hour_of_the_last_days_can_be_gone_back_to() {
    let (mut points, mut removed, mut lives) = (0, 0, 0);
    for seed in 1..80 {
        let keep = DAY * (1 + seed % 9);
        // Each day it goes over what the days before have left.
        let mut left: Option<History> = None;
        let begin = 1_800_000_000_000;
        let world = live(&mut Dice(seed * 7919), 25, begin, Off::of(seed), |world| {
            let mut now = copy(&world.history);
            if let Some(before) = &left {
                // What came since the last time, and what was left then.
                for (number, life) in &mut now.lives {
                    let Some(old) = before.lives.get(number) else { continue };
                    let since = world.now - DAY - HOUR;
                    let truth = |at: u64| world.truth.range((*number, at)..).next().map_or(u64::MAX, |(_, time)| *time);
                    life.pieces.retain(|piece| old.pieces.contains(piece) || truth(piece.end) >= since);
                    let newest = old.checkpoints.iter().map(|(checkpoint, _)| checkpoint.from).max().unwrap_or(0);
                    life.checkpoints.retain(|one| old.checkpoints.contains(one) || one.0.from > newest);
                    life.lists.retain(|one| old.lists.contains(one) || truth(one.0.end) >= since);
                }
            }
            // `each` takes the earlier one of the two.
            let its_now = if Off::of(seed) == Off::Both { world.ours } else { world.now.min(world.ours) };
            let next = cleaned(&now, its_now, keep);
            for hour in 0..keep / HOUR {
                let time = world.now - hour * HOUR;
                let Some(point) = wanted(world, time) else { continue };
                if world.history.ways(&point).is_empty() {
                    continue;
                }
                points += 1;
                assert!(!next.ways(&point).is_empty(), "seed {seed}: {point:?}, {hour} hours before {}", world.now);
            }
            let count = |history: &History| history.lives.values().map(|life| life.pieces.len()).sum::<usize>();
            removed += count(&now) - count(&next);
            left = Some(next);
        });
        lives += world.history.lives.len();
    }
    println!("{points} points, {removed} pieces removed, {lives} lives");
    assert!(points > 50_000 && removed > 5_000 && lives > 80);
}

/// The server was off for a week, or its clock is far ahead since a moment. Nobody can tell, so nothing goes before another list has come.
#[test]
fn a_sudden_time_removes_nothing() {
    let begin = 1_800_000_000_000;
    let world = live(&mut Dice(12), 25, begin, Off::Nobody, |_| {});
    let mut history = copy(&world.history);
    let life = *history.lives.last_key_value().unwrap().0;
    let last = history.lives[&life].lists.last().unwrap().0;
    let next = |days: u64| (List { end: last.end + days * 4096, start: last.end + days * 4096, time_ms: last.time_ms + (days + 30) * DAY, ..last }, 1);
    assert!(plan(&history, last.time_ms, 7 * DAY).is_some());
    history.lives.get_mut(&life).unwrap().lists.push(next(1));
    assert!(plan(&history, last.time_ms + 31 * DAY, 7 * DAY).is_none());
    history.lives.get_mut(&life).unwrap().lists.push(next(2));
    assert!(plan(&history, last.time_ms + 32 * DAY, 7 * DAY).is_some());
}

/// With real objects: what `each` gives to be removed isn't needed by any hour, and hardly anything is left that isn't needed.
#[test]
fn nothing_that_is_needed_goes() {
    let (gone, there) = clean((1..9).map(|seed| (seed, 0..0)));
    println!("{gone} objects were removed, {there} things left");
    assert!(gone > 300);
}

/// From one day on the server can't read an account, so its lists lack what that one needs. Nothing of it goes, however old it gets, and each hour since the last list that had all can be gone back to. Once it can be read again
/// old objects go as before.
#[test]
fn an_account_that_cant_be_read_keeps_all_of_its_things() {
    let (gone, there) = clean((1..9).map(|seed| (seed, 5..99)));
    println!("still broken: {gone} objects were removed, {there} things left");
    let (more, less) = clean((1..9).map(|seed| (seed, 4..7)));
    println!("mended: {more} objects were removed, {less} things left");
    assert!(gone < more && there > less && more > 300);
}

/// Cleans once what servers have left behind that lived for 15 days, and looks whether all is there that has to be. On some of these days a fifth of the things belongs to an account that can't be read. Gives how many objects
/// went, and how many things stayed.
fn clean(all: impl Iterator<Item = (u64, std::ops::Range<u64>)>) -> (usize, usize) {
    static RUNS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let run = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let place = std::path::PathBuf::from(std::env::var("TMPDIR").unwrap_or("/tmp".into())).join(format!("cleaning-{}-{run}", std::process::id()));
    let keys = Keys::new(&[3; 32]);
    let (keep, days) = (4 * DAY, 15);
    let (mut gone, mut there) = (0, 0);
    for (seed, broken) in all {
        // Anew each time. What is cleaned goes by the clock too, and on a busy machine half a minute may pass here.
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
        let _ = std::fs::remove_dir_all(&place);
        std::fs::create_dir_all(&place).unwrap();
        let mut hand = Target::Folder(place.clone()).hand(&keys);
        let mut objects: Vec<(String, u64)> = Vec::new();
        let mut put = |hand: &mut backup::target::Hand, name: String, text: &[u8], time_ms: u64| {
            hand.put(&name, &keys.seal(&name, text).unwrap(), true).unwrap();
            let file = std::fs::File::options().write(true).open(place.join(names::tagged(&keys.tags(), &name))).unwrap();
            file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(time_ms)).unwrap();
            objects.push((name, time_ms));
        };
        // A list has what is needed when it is made.
        let mut lists = Vec::new();
        let world = live(&mut Dice(seed * 104_729), days, now - days * DAY, if seed % 2 == 0 { Off::Ours } else { Off::Nobody }, |world| {
            let life = world.history.lives.values().last().unwrap();
            let (list, _) = life.lists.last().unwrap();
            let is_broken = broken.contains(&((world.now - (now - days * DAY)) / DAY));
            let needs = world.things.iter().enumerate().filter(|(number, thing)| thing.from <= list.end && list.end < thing.to && !(is_broken && number % 5 == 0));
            let mut needs: Vec<_> = needs.map(|(_, thing)| (thing.name, 10)).collect();
            needs.sort();
            lists.push((List { broken: is_broken as u32, ..*list }, needs, world.now));
        });
        let whole = Part { number: 0, count: 1 };
        for (list, needs, time_ms) in &lists {
            put(&mut hand, list.name(whole), &write_needs(needs), *time_ms);
        }
        for life in world.history.lives.values() {
            put(&mut hand, names::claim(life.claim.life, 7), &life.claim.write(), life.claim.time_ms);
            for piece in &life.pieces {
                put(&mut hand, piece.name(), b"a piece", world.truth[&(piece.life, piece.end)]);
            }
            for (checkpoint, _) in &life.checkpoints {
                put(&mut hand, checkpoint.name(whole), b"a checkpoint", now - days * DAY);
            }
        }
        // Some that a list has never got there, and the others must not be taken for these.
        let lacks = |thing: &Thing| thing.from % 11 == 0;
        for thing in world.things.iter().filter(|thing| !lacks(thing)) {
            put(&mut hand, names::thing(&thing.name, whole), b"some thing", thing.sent_ms);
        }
        // Parts of a list and of a checkpoint that never came to their end.
        put(&mut hand, List { life: 1, start: 1, end: 2, time_ms: now, broken: 0 }.name(Part { number: 0, count: 2 }), b"", now - 3 * DAY);
        put(&mut hand, Checkpoint { life: 1, from: 1, end: 2, oldest: 1 }.name(Part { number: 1, count: 2 }), b"", now);

        let history = History::read(&mut hand, &keys).unwrap();
        let counted = each(&mut hand, &keys, &history, keep, |_, _| Ok(()), || true).unwrap();
        let mut names = Vec::new();
        let freed = each(&mut hand, &keys, &history, keep, |hand, name| { names.push(name.to_string()); hand.delete(name) }, || true).unwrap();
        assert!(counted == freed && freed.objects == names.len() as u64);
        // If the clock has just gone far ahead, all of it stays for now.
        let goes_on = plan(&history, now, keep).is_some();
        assert!(goes_on || (seed % 2 == 0 && names.is_empty()));
        assert!(!goes_on || names.contains(&List { life: 1, start: 1, end: 2, time_ms: now, broken: 0 }.name(Part { number: 0, count: 2 })), "an old half list goes");
        assert!(!names.contains(&Checkpoint { life: 1, from: 1, end: 2, oldest: 1 }.name(Part { number: 1, count: 2 })), "a young half checkpoint stays");
        let after = History::read(&mut hand, &keys).unwrap();
        let left: std::collections::BTreeSet<String> = hand.list_all("things/").unwrap().into_iter().map(|found| found.name).collect();
        let mut needed = std::collections::BTreeSet::new();
        // Up to the last list that has all, if that is older than the days that somebody wants.
        let last = lists.iter().filter(|(_, _, time_ms)| *time_ms <= now - keep).max_by_key(|(_, _, time_ms)| *time_ms);
        let all_ms = lists.iter().filter(|(list, _, time_ms)| list.broken == 0 && *time_ms <= now - keep).map(|(_, _, time_ms)| *time_ms).max().unwrap_or(now - days * DAY);
        let reach = if last.is_some_and(|(list, _, _)| list.broken > 0) { now - all_ms } else { keep };
        for hour in 0..reach / HOUR {
            let time = world.now.min(now) - hour * HOUR;
            let Some(point) = wanted(&world, time).filter(|point| !world.history.ways(point).is_empty()) else { continue };
            assert!(!after.ways(&point).is_empty(), "seed {seed}, {hour} hours ago");
            // Restores bring back what was gone, so this holds only for the last life.
            if point.life != *world.history.lives.last_key_value().unwrap().0 {
                continue;
            }
            for thing in world.things.iter().filter(|thing| !lacks(thing) && thing.from <= point.at && point.at < thing.to) {
                let name = names::thing(&thing.name, whole);
                assert!(left.contains(&name), "seed {seed}: {name} is needed by the state of {hour} hours ago");
                needed.insert(name);
            }
        }
        gone += names.len();
        there += left.len();
        assert!(each(&mut hand, &keys, &after, keep, |_, _| Ok(()), || true).unwrap().objects == 0, "a second time there is nothing to do");
    }
    let _ = (PART, std::fs::remove_dir_all(&place));
    (gone, there)
}
