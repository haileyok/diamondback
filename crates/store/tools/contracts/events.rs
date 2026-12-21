//! The contracts of events.rt as they stand there, in Rust, and asked for many small states. `tools/build.py WORK test -p store --release` runs them.
//! antt proves them for all values. What this adds is a check of planted bugs: whether one makes a contract false, and for which values.

use super::{Answer, Block, Cursor, Feed, Look, Next, Note, Notes, Place, BLOCKS, LOOKED, NOTES, RANGES};
use crate::batch::Part;
use crate::checkpoint::Outline;
use crate::fields::Fields;
use crate::pen::Synced;
use crate::types::{Gap, ReadError};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

const TURNS: u64 = 20_000;

// ---- The feed of specs/Events.antt, and what is done to it

#[derive(Clone, PartialEq, Debug)]
struct Model {
    notes: Vec<Note>,
    deletions: BTreeMap<u32, u64>,
    durable: u64,
    forgotten: u64,
    end: u64,
    lost: BTreeMap<u64, u64>,
}

#[derive(Clone, PartialEq, Debug)]
enum Told {
    Event(Note),
    Deletion(u32, u64),
}

fn nothing() -> Model {
    Model { notes: vec![], deletions: BTreeMap::new(), durable: 0, forgotten: 0, end: 0, lost: BTreeMap::new() }
}

fn is_deleted(feed: &Model, end: u64, note: &Note) -> bool {
    feed.deletions.get(&note.account).is_some_and(|start| note.position < *start && *start < end)
}

fn is_lost(feed: &Model, position: u64) -> bool {
    feed.lost.iter().find(|(last, _)| **last >= position).is_some_and(|(_, first)| *first <= position)
}

fn is_shown(feed: &Model, note: &Note) -> bool {
    note.position < feed.durable && !is_deleted(feed, feed.durable, note)
}

fn that(notes: &[Note], goes: impl Fn(&Note) -> bool) -> Vec<Note> {
    notes.iter().filter(|note| goes(note)).copied().collect()
}

fn waiting(feed: &Model, position: u64) -> Vec<Note> {
    that(&feed.notes, |note| is_shown(feed, note) && note.position > position)
}

fn pushed(note: Note, feed: &Model) -> Model {
    let mut feed = feed.clone();
    feed.notes.push(note);
    feed
}

fn hidden(account: u32, start: u64, feed: &Model) -> Model {
    let mut feed = feed.clone();
    feed.deletions.insert(account, start);
    feed
}

fn announced(position: u64, feed: &Model) -> Model {
    Model { durable: feed.durable.max(position), end: feed.end.max(position), ..feed.clone() }
}

/// The highest position of the notes that go though consumers could see them, or what it was.
fn forgotten(feed: &Model, goes: impl Fn(&Note) -> bool) -> u64 {
    let missed = feed.notes.iter().filter(|note| goes(note) && !is_deleted(feed, feed.durable, note));
    missed.map(|note| note.position).fold(feed.forgotten, u64::max)
}

fn given_up(last: Option<Note>, feed: &Model) -> Model {
    let Some(last) = last else { return feed.clone() };
    let forgotten = forgotten(feed, |note| note.position <= last.position);
    Model { notes: that(&feed.notes, |note| note.position > last.position), forgotten, ..feed.clone() }
}

fn last_older(before_ms: u64, feed: &Model) -> Option<Note> {
    that(&feed.notes, |note| is_older(before_ms, feed.durable, note)).last().copied()
}

/// `Forgets` of specs/Events.antt.
fn forgets(before_ms: u64, feed: &Model, now: &Model, has_more: bool) -> bool {
    let Some(last) = last_older(before_ms, feed) else { return now == feed && !has_more };
    let to = that(&feed.notes, |note| note.position <= last.position && (has_more || *note == last));
    to.into_iter().any(|to| *now == given_up(Some(to), feed))
}

fn oldest(feed: &Model) -> u64 {
    feed.notes.first().map_or(feed.durable, |note| note.position)
}

/// `Tidied`.
fn is_tidied(feed: &Model, now: &Model) -> bool {
    let goes = |account: &u32| !now.deletions.contains_key(account);
    let left = feed.deletions.iter().filter(|(account, start)| !goes(account) || **start > oldest(feed)).map(|(account, start)| (*account, *start));
    *now == Model { deletions: left.collect(), ..feed.clone() }
}

fn reopened(first: u64, last: u64, feed: &Model) -> Model {
    let feed = Model { durable: last, end: last, ..feed.clone() };
    let forgotten = forgotten(&feed, |note| note.position < first);
    Model { notes: that(&feed.notes, |note| note.position >= first), forgotten, durable: 0, lost: BTreeMap::new(), ..feed }
}

fn said(start: u64, parts: &[Part]) -> Vec<Told> {
    let told = |part: &Part| match part {
        Part::Event { time_ms, account, at, length } => {
            Some(Told::Event(Note { position: start + *at as u64, time_ms: *time_ms, account: *account, length: *length }))
        }
        Part::Deletion { account } => Some(Told::Deletion(*account, start)),
        _ => None,
    };
    parts.iter().filter_map(told).collect()
}

fn batch_told(says: &[Told], end: u64, feed: &Model) -> Model {
    let feed = Model { end, ..feed.clone() };
    says.iter().fold(feed, |feed, told| match told {
        Told::Event(note) => pushed(*note, &feed),
        Told::Deletion(account, start) => hidden(*account, *start, &feed),
    })
}

fn is_within(start: u64, end: u64, says: &[Told]) -> bool {
    let mut at = start;
    says.iter().all(|told| match told {
        Told::Event(note) => note.position > std::mem::replace(&mut at, note.position) && note.position < end,
        Told::Deletion(..) => start < end,
    })
}

fn synced_to(position: u64) -> Synced {
    Synced::read(&mut Fields::new(&position.to_le_bytes())).unwrap()
}

fn is_older(time_ms: u64, end: u64, note: &Note) -> bool {
    note.time_ms < time_ms && note.position < end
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

    fn account(&mut self) -> u32 {
        self.below(4) as u32
    }
}

fn seeds(mut holds: impl FnMut(&mut Random)) {
    for seed in 1..=TURNS {
        holds(&mut Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15)));
    }
}

/// Up to 7 notes, each behind the one before.
fn some_notes(random: &mut Random) -> Vec<Note> {
    let mut position = 0;
    let count = random.below(8);
    (0..count)
        .map(|_| {
            position += 1 + random.below(3);
            Note { position, time_ms: random.below(6), account: random.account(), length: random.below(5) as u32 }
        })
        .collect()
}

/// In blocks of any lengths, as after some were dropped. The earliest time of a block may be too early then, for the same reason.
fn in_blocks(random: &mut Random, notes: &[Note]) -> Notes {
    let mut blocks = VecDeque::new();
    let mut rest = notes;
    while !rest.is_empty() {
        let (these, others) = rest.split_at(1 + random.below(rest.len() as u64) as usize);
        let latest = these.iter().map(|note| note.time_ms).max().unwrap();
        let earliest = these.iter().map(|note| note.time_ms).min().unwrap();
        blocks.push_back(Block { notes: these.to_vec(), latest: latest + random.below(2), earliest: earliest.saturating_sub(random.below(2)) });
        rest = others;
    }
    Notes { blocks }
}

fn notes_of(notes: &Notes) -> Vec<Note> {
    notes.blocks.iter().flat_map(|block| block.notes.iter().copied()).collect()
}

/// `Good` of specs/Events.antt: in order, no block is empty, and no time in a block is outside of its two times.
fn is_good(notes: &Notes) -> bool {
    let all = notes_of(notes);
    let is_right = |block: &Block| {
        !block.notes.is_empty() && block.notes.iter().all(|note| note.time_ms <= block.latest && block.earliest <= note.time_ms)
    };
    all.first().is_none_or(|note| note.position > 0) && all.windows(2).all(|two| two[0].position < two[1].position) && notes.blocks.iter().all(is_right)
}

fn bytes_of(position: u64) -> Arc<Vec<u8>> {
    Arc::new(vec![position as u8; 3])
}

/// Some ranges of positions, from the first to the last, in order.
fn some_lost(random: &mut Random, count: u64) -> Vec<(u64, u64)> {
    let mut at = 0;
    let mut range = |_| {
        let first = at + 1 + random.below(8);
        at = first + random.below(3);
        (first, at)
    };
    (0..count).map(&mut range).collect()
}

/// Any feed for which what events.rt says of each `Feed` holds.
fn feed(random: &mut Random) -> Feed {
    let all = some_notes(random);
    let end = all.last().map_or(0, |note| note.position) + 1 + random.below(3);
    let first = random.below(all.len() as u64 + 1) as usize;
    let recent: VecDeque<_> = all[first..].iter().map(|note| (note.position, bytes_of(note.position))).collect();
    let count = random.below(4);
    let lost = some_lost(random, count).into_iter().map(|(first, last)| (last, first)).collect();
    Feed {
        notes: in_blocks(random, &all),
        recent_bytes: recent.len() * 3,
        recent,
        room: random.below(12) as usize,
        deletions: (0..random.below(4)).map(|_| (random.account(), random.below(end + 1))).collect(),
        durable: random.below(end + 1),
        end,
        last: None,
        forgotten: random.below(4),
        lost,
    }
}

fn copy(it: &Feed) -> Feed {
    let blocks = it.notes.blocks.iter().map(|block| Block { notes: block.notes.clone(), latest: block.latest, earliest: block.earliest });
    Feed { notes: Notes { blocks: blocks.collect() }, recent: it.recent.clone(), deletions: it.deletions.clone(), lost: it.lost.clone(), ..*it }
}

/// `feed_data` of specs/Types.antt.
fn data(it: &Feed) -> Model {
    Model { notes: notes_of(&it.notes), deletions: it.deletions.clone(), durable: it.durable, forgotten: it.forgotten, end: it.end, lost: it.lost.clone() }
}

fn is_whole(it: &Feed) -> bool {
    is_good(&it.notes) && notes_of(&it.notes).iter().all(|note| note.position < it.end) && it.durable <= it.end
}

fn show(it: &Feed) -> String {
    let lengths: Vec<usize> = it.notes.blocks.iter().map(|block| block.notes.len()).collect();
    format!("{:?}, in blocks of {lengths:?}, recent {:?}, room {}", data(it), it.recent, it.room)
}

fn feeds(mut holds: impl FnMut(&mut Random, &Feed, &mut Feed)) {
    seeds(|random| {
        let old = feed(random);
        assert!(is_whole(&old), "{}", show(&old));
        let mut new = copy(&old);
        holds(random, &old, &mut new);
        assert!(is_whole(&new), "it isn't whole any more: {} became {}", show(&old), show(&new));
    });
}

fn is_end_of<T: PartialEq>(left: impl IntoIterator<Item = T>, all: impl IntoIterator<Item = T>) -> bool {
    let (left, all): (Vec<T>, Vec<T>) = (left.into_iter().collect(), all.into_iter().collect());
    all.ends_with(&left)
}

/// `from_place` of specs/Events.antt.
fn from(notes: &Notes, place: Place) -> Vec<Note> {
    let mut all = vec![];
    for (number, block) in notes.blocks.iter().enumerate().skip(place.block) {
        all.extend(block.notes.iter().skip(if number == place.block { place.note } else { 0 }).copied());
    }
    all
}

/// `Stands`: at a note, or behind all of them.
fn stands(notes: &Notes, place: Place) -> bool {
    match notes.blocks.get(place.block) {
        Some(block) => place.note < block.notes.len(),
        None => place.block == notes.blocks.len() && place.note == 0,
    }
}

/// How many steps a walk has before it.
fn ahead(notes: &Notes, place: Place) -> usize {
    let rest = notes.blocks.iter().skip(place.block).enumerate();
    rest.map(|(number, block)| 1 + block.notes.len() - if number == 0 { place.note } else { 0 }).sum()
}

fn places(notes: &Notes) -> Vec<Place> {
    let all = notes.blocks.iter().enumerate().flat_map(|(block, it)| (0..it.notes.len()).map(move |note| Place { block, note }));
    all.chain([Place { block: notes.blocks.len(), note: 0 }]).collect()
}

/// Is asked with some notes, what they are as one list, and the same as text.
fn lists(mut holds: impl FnMut(&mut Random, &mut Notes, &[Note], &str)) {
    seeds(|random| {
        let all = some_notes(random);
        let mut notes = in_blocks(random, &all);
        let lengths: Vec<usize> = notes.blocks.iter().map(|block| block.notes.len()).collect();
        let text = format!("{all:?}, in blocks of {lengths:?}");
        holds(random, &mut notes, &all, &text);
    });
}

// ---- The contracts of `Notes`

#[test]
fn notes_new_and_all() {
    assert!(Notes::new().blocks.is_empty());
    lists(|_, notes, all, text| assert_eq!(notes.all(), all, "{text}"));
}

#[test]
fn notes_push() {
    lists(|random, notes, all, text| {
        let note = Note { position: all.last().map_or(0, |note| note.position) + 1 + random.below(3), time_ms: random.below(8), account: 1, length: 2 };
        notes.push(note);
        assert!(notes_of(notes) == [all, &[note]].concat() && is_good(notes), "note = {note:?}, {text}: {:?}", notes_of(notes));
    });
    let mut notes = Notes::new();
    for position in 1..=2 * NOTES as u64 + 1 {
        notes.push(Note { position, time_ms: position % 7, account: 1, length: 1 });
        assert!(is_good(&notes) && notes_of(&notes).len() as u64 == position, "{position} notes");
    }
}

#[test]
fn notes_first() {
    lists(|_, notes, all, text| assert_eq!(notes.first(), all.first().copied(), "{text}"));
}

#[test]
fn notes_behind() {
    lists(|random, notes, all, text| {
        let position = random.below(20);
        let place = notes.behind(position);
        let is_right = from(notes, place) == that(all, |note| note.position > position) && stands(notes, place);
        assert!(is_right, "position = {position}, {text}: block {}, note {}", place.block, place.note);
    });
}

#[test]
fn notes_before() {
    lists(|random, notes, all, text| {
        let position = random.below(20);
        assert_eq!(notes.before(position), that(all, |note| note.position < position).last().copied(), "position = {position}, {text}");
    });
}

#[test]
fn notes_next() {
    lists(|random, notes, _, text| {
        for place in places(notes) {
            let rest = from(notes, place);
            let is_right = match notes.next(place) {
                Some((note, next)) => rest == [vec![note], from(notes, next)].concat() && stands(notes, next) && ahead(notes, next) < ahead(notes, place),
                None => rest.is_empty(),
            };
            assert!(is_right, "next, block {}, note {}, {text}", place.block, place.note);
            let time_ms = random.below(8);
            let since = |notes: &[Note]| that(notes, |note| note.time_ms >= time_ms);
            let is_right = match notes.next_since(time_ms, place) {
                Some((note, next)) => {
                    since(&rest) == [vec![note], since(&from(notes, next))].concat() && stands(notes, next) && ahead(notes, next) < ahead(notes, place)
                }
                None => since(&rest).is_empty(),
            };
            assert!(is_right, "next_since, time_ms = {time_ms}, block {}, note {}, {text}", place.block, place.note);
        }
    });
}

#[test]
fn notes_last_older() {
    lists(|random, notes, all, text| {
        let (time_ms, end) = (random.below(8), random.below(20));
        assert_eq!(notes.last_older(time_ms, end), that(all, |note| is_older(time_ms, end, note)).last().copied(), "time_ms = {time_ms}, end = {end}, {text}");
    });
}

#[test]
fn notes_last_in() {
    lists(|random, notes, all, text| {
        let block = random.below(9) as usize;
        let last = notes.last_in(block);
        assert!(last.is_none_or(|last| all.contains(&last)), "block {block}, {text}");
        // The contract doesn't say which one.
        assert_eq!(last, notes.blocks.get(block).map(|it| it.notes[it.notes.len() - 1]), "block {block}, {text}");
    });
}

#[test]
fn notes_drop_until() {
    lists(|random, notes, all, text| {
        let position = random.below(20);
        notes.drop_until(position);
        assert!(notes_of(notes) == that(all, |note| note.position > position) && is_good(notes), "position = {position}, {text}: {:?}", notes_of(notes));
    });
}

// ---- Those of `Feed`

#[test]
fn new() {
    assert_eq!(data(&Feed::new(9)), nothing());
}

#[test]
fn outline_and_again() {
    seeds(|random| {
        let it = feed(random);
        let (next, applied, first) = (random.below(9) as u32, random.below(25), random.below(20));
        let outline = it.outline(next, applied);
        let made = &outline.outline;
        let has = Model { notes: made.notes.clone(), deletions: made.deletions.iter().copied().collect(), durable: outline.end, forgotten: made.forgotten, end: outline.end, lost: BTreeMap::new() };
        assert_eq!(has, Model { durable: outline.end, end: outline.end, lost: BTreeMap::new(), ..data(&it) }, "applied = {applied}, {}", show(&it));
        assert!(outline.end == it.end.max(applied) && outline.end() == outline.end && made.next_account == next, "applied = {applied}, {}", show(&it));

        let (end, synced) = (outline.end, random.below(25));
        match outline.synced(7, synced_to(synced)) {
            Some(outline) => {
                assert!(outline.from == 7 && outline.end.position() == end && end <= synced, "end = {end}, synced = {synced}");
                assert!(outline.notes == has.notes && outline.forgotten == has.forgotten && outline.next_account == next, "{}", show(&it));
                let made = Feed::again(9, &outline, first).expect("the notes are in order");
                assert_eq!(data(&made), reopened(first, end, &has), "first = {first}, end = {end}, {has:?}");
                assert!(is_whole(&made), "first = {first}, {has:?}: {}", show(&made));
            }
            None => assert!(synced < end, "end = {end}, synced = {synced}"),
        }
    });
}

/// `again` takes what no checkpoint has, or gives nothing. What it gives is what the contract says, and whole.
#[test]
fn again_of_anything() {
    let mut taken = 0;
    seeds(|random| {
        let mut notes = some_notes(random);
        if notes.len() > 1 && random.below(2) == 0 {
            let at = random.below(notes.len() as u64) as usize;
            notes[at].position = random.below(9);
        }
        let end = random.below(22);
        let deletions: BTreeMap<u32, u64> = (0..random.below(3)).map(|_| (random.account(), random.below(20))).collect();
        let outline = Outline {
            from: 0,
            end: synced_to(end),
            next_account: 1,
            last_event: None,
            forgotten: random.below(4),
            notes: notes.clone(),
            deletions: deletions.iter().map(|(account, start)| (*account, *start)).collect(),
        };
        let first = random.below(20);
        if let Some(made) = Feed::again(9, &outline, first) {
            taken += 1;
            let has = Model { notes, deletions, durable: 0, forgotten: outline.forgotten, end: 0, lost: BTreeMap::new() };
            assert_eq!(data(&made), reopened(first, end, &has), "first = {first}, end = {end}, {has:?}");
            assert!(is_whole(&made), "first = {first}, end = {end}, {has:?}: {}", show(&made));
        }
    });
    assert!(taken > 100);
}

/// Whether events come before the batch ends and one behind the other, and whether the batch stands behind the feed, is left to chance.
#[test]
fn tell() {
    let mut taken = 0;
    feeds(|random, old, new| {
        // Some events stand further into their batch than 16 or 24 bits can say.
        let step = [1, 1, 1 << 14, 1 << 22][random.below(4) as usize];
        let start = (old.end + random.below(4)).saturating_sub(1);
        let end = (start + random.below(9) * step).saturating_sub(1);
        let mut at = 0;
        let parts: Vec<Part> = (0..random.below(5))
            .map(|_| match random.below(6) {
                0 => Part::Deletion { account: random.account() },
                1 => Part::Account { number: 9, did: "a".to_string() },
                _ => {
                    at += (1 + random.below(3) as u32 - (random.below(8) == 0) as u32) * step as u32;
                    Part::Event { time_ms: random.below(6), account: random.account(), at, length: 1 }
                }
            })
            .collect();
        let says = said(start, &parts);
        let events = says.iter().filter_map(|told| if let Told::Event(note) = told { Some(note.position) } else { None });
        let has_bytes = random.below(3) > 0;
        let given: Vec<(u64, Arc<Vec<u8>>)> = if has_bytes { events.map(|position| (position, bytes_of(position + 100))).collect() } else { vec![] };
        let text = format!("start = {start}, end = {end}, says {says:?}, bytes {given:?}, {}", show(old));
        if new.tell(start, end, &parts, given.iter().map(|one| one.1.clone()).collect()).is_some_and(|told| told.end == end) {
            taken += 1;
            assert_eq!(data(new), batch_told(&says, end, &data(old)), "{text}");
            assert!(old.end <= start && start <= end && is_within(start, end, &says), "{text}");
            assert!(is_end_of(new.recent.iter().cloned(), old.recent.iter().cloned().chain(given)), "{text}: recent is {:?}", new.recent);
        }
    });
    assert!(taken > 1000, "{taken} were taken");
}

/// What the contract doesn't say: a batch that is in order is taken.
#[test]
fn tell_takes_the_next_one() {
    feeds(|random, old, new| {
        let start = old.end + random.below(3);
        let parts = [Part::Event { time_ms: 1, account: 1, at: 1 + random.below(3) as u32, length: 1 }, Part::Deletion { account: 2 }];
        assert!(new.tell(start, start + 5, &parts, vec![]).is_some_and(|told| told.end() == start + 5), "start = {start}, {}", show(old));
    });
}

#[test]
fn push_and_hide() {
    feeds(|random, old, new| {
        let position = notes_of(&old.notes).last().map_or(0, |note| note.position) + 1;
        if position >= old.end {
            return;
        }
        let note = Note { position, time_ms: random.below(6), account: random.account(), length: 3 };
        let bytes = (random.below(2) == 0).then(|| bytes_of(position + 100));
        new.push(note, bytes.clone());
        let text = format!("note = {note:?}, bytes = {bytes:?}, {}", show(old));
        assert_eq!(data(new), pushed(note, &data(old)), "{text}");
        match bytes {
            Some(bytes) => assert!(is_end_of(new.recent.iter().cloned(), old.recent.iter().cloned().chain([(position, bytes)])), "{text}: {:?}", new.recent),
            None => assert_eq!(new.recent, old.recent, "{text}"),
        }
        let (before, recent) = (data(new), new.recent.clone());
        let (account, start) = (random.account(), random.below(20));
        new.hide(account, start);
        assert!(data(new) == hidden(account, start, &before) && new.recent == recent, "account = {account}, start = {start}, {text}");
    });
}

#[test]
fn announce() {
    feeds(|random, old, new| {
        let position = random.below(25);
        let is_news = new.announce(synced_to(position));
        let text = format!("synced = {position}, {}", show(old));
        assert_eq!(data(new), announced(position, &data(old)), "{text}");
        let last = that(&notes_of(&old.notes), |note| note.position < position).last().copied();
        assert_eq!(is_news, last.is_some_and(|note| note.position >= old.durable), "{text}");
    });
}

#[test]
fn hides() {
    feeds(|random, old, _| {
        let note = Note { position: random.below(20), time_ms: 1, account: random.account(), length: 1 };
        let end = random.below(20);
        let text = format!("note = {note:?}, end = {end}, {}", show(old));
        assert_eq!(old.is_hidden(&note), is_deleted(&data(old), old.durable, &note), "{text}");
        assert_eq!(old.is_deleted(&note, end), is_deleted(&data(old), end, &note), "{text}");
    });
}

fn is_next(recent: &VecDeque<(u64, Arc<Vec<u8>>)>, note: &Note, next: &Next) -> bool {
    match next {
        Next::Here(at, bytes) => *at == note.position && recent.contains(&(*at, bytes.clone())),
        Next::InLog(it) => it == note,
    }
}

fn positions(notes: &[Note]) -> Vec<u64> {
    notes.iter().map(|note| note.position).collect()
}

/// `Answers` of specs/Events.antt.
fn is_right(feed: &Model, from: Cursor, given: &[u64], gap: Gap, next: u64) -> bool {
    let start = from.at.max(feed.forgotten);
    let due = waiting(feed, start);
    // Those that it would get next if they weren't lost.
    let passed = that(&due, |note| given.first().map_or(note.position <= next, |first| note.position < *first));
    let before = if from.at < feed.forgotten { Gap::Forgotten } else { from.gap };
    let tells = if passed.is_empty() || before != Gap::None { before } else { Gap::Lost };
    passed.iter().all(|note| is_lost(feed, note.position))
        && !given.iter().any(|at| is_lost(feed, *at))
        && gap == tells
        && positions(&due) == [&positions(&passed), given, &positions(&waiting(feed, next))].concat()
        && (next == start || next < feed.durable)
        && (passed.is_empty() || from.at < next)
}

fn some_gap(random: &mut Random) -> Gap {
    [Gap::None, Gap::None, Gap::None, Gap::None, Gap::Lost, Gap::Forgotten][random.below(6) as usize]
}

/// What the contracts of `answer` and `read` say. Gives whether there was an answer.
fn asked(random: &mut Random, old: &Feed, from: Cursor, most: usize, text: &str) -> bool {
    let feed = data(old);
    let answer = match old.answer(from, most) {
        Look::Answer(answer) => answer,
        Look::Further(next) => {
            assert!(is_right(&feed, from, &[], next.gap, next.at) && from.at < next.at, "goes on at {next:?}, {text}");
            return false;
        }
    };
    let mut due = waiting(&feed, from.at.max(feed.forgotten));
    due.drain(..due.iter().take_while(|note| is_lost(&feed, note.position)).count());
    let (gap, next) = (answer.gap, answer.next);
    let count = answer.events.len();
    assert!(count <= due.len() && due.iter().zip(&answer.events).all(|(note, next)| is_next(&old.recent, note, next)), "{text}");
    for first in count.min(1)..=count {
        let given = positions(&due[..first]);
        let next = given.last().copied().unwrap_or(next);
        assert!(is_right(&feed, from, &given, gap, next), "after {first} of {count} it goes on at {next} and says {gap:?}, {text}");
    }
    assert!(count > 0 || waiting(&feed, next).is_empty(), "nothing is given, {text}");

    // Some reads fail.
    let bad = if due.is_empty() { 0 } else { due[random.below(due.len() as u64) as usize].position };
    let is_there = |next: &Next| !matches!(next, Next::InLog(note) if note.position == bad);
    let readable = answer.events.iter().take_while(|next| is_there(next)).count();
    let read = |note: &Note| if note.position == bad { Err(ReadError::Cold) } else { Ok(vec![note.position as u8, 77]) };
    let given: Vec<Next> = answer.events.iter().map(|next| match next {
        Next::Here(at, bytes) => Next::Here(*at, bytes.clone()),
        Next::InLog(note) => Next::InLog(*note),
    }).collect();
    match answer.read(read) {
        Ok(events) => {
            let had: Vec<u64> = events.events.iter().map(|event| event.0.0).collect();
            assert!(had == positions(&due[..readable]) && is_right(&feed, from, &had, events.gap, events.next.0), "{bad} can't be read, {text}: {had:?}");
            assert!(!had.is_empty() || waiting(&feed, events.next.0).is_empty(), "{bad} can't be read, {text}");
            for ((_, bytes), next) in events.events.iter().zip(&given) {
                let is_same = match next {
                    Next::Here(_, there) => bytes == there,
                    Next::InLog(note) => **bytes == vec![note.position as u8, 77],
                };
                assert!(is_same, "{text}");
            }
        }
        Err(_) => assert!(readable == 0 && !given.is_empty(), "{bad} can't be read, {text}"),
    }
    true
}

#[test]
fn answer() {
    feeds(|random, old, _| {
        let (from, most) = (Cursor { at: random.below(20), gap: some_gap(random) }, random.below(12) as usize);
        assert_eq!(Cursor::new(from.at), Cursor { at: from.at, gap: Gap::None });
        let text = format!("from = {from:?}, most = {most}, {}", show(old));
        assert!(asked(random, old, from, most, &text), "it has to go on, {text}");
    });
}

/// A feed in which many events come one after the other of an account that is gone, and a few others stand between them. Every tenth time or so the account isn't
/// gone yet for consumers.
fn crowd(random: &mut Random) -> Feed {
    let count = [LOOKED - 3, 2 * LOOKED - 3][random.below(2) as usize] + random.below(8) as usize;
    let mut others: Vec<usize> = (0..random.below(4)).map(|_| random.below(count as u64) as usize).collect();
    others.extend((0..random.below(3) as usize).map(|back| count - 1 - back));
    let mut note = |index: usize| {
        let account = if others.contains(&index) { random.account() } else { 9 };
        Note { position: 1 + index as u64, time_ms: index as u64 / 1000 + random.below(2), account, length: random.below(5) as u32 }
    };
    let all: Vec<Note> = (0..count).map(&mut note).collect();
    let mut notes = Notes::new();
    all.iter().for_each(|note| notes.push(*note));
    let end = count as u64 + 3;
    let durable = if random.below(10) == 0 { end - 1 - random.below(3) } else { end };
    let mut deletions = BTreeMap::from([(9, end - 1)]);
    if random.below(2) == 0 {
        deletions.insert(random.account(), random.below(end));
    }
    // Perhaps all that somebody would get first.
    let lost = if random.below(3) == 0 { BTreeMap::from([(1 + random.below(count as u64), 1)]) } else { BTreeMap::new() };
    Feed { notes, recent: VecDeque::new(), recent_bytes: 0, room: 0, deletions, durable, end, last: None, forgotten: random.below(4), lost }
}

#[test]
fn answer_in_a_crowd() {
    let (mut answers, mut others) = (0, 0);
    for seed in 1..=300 {
        let mut random = Random(seed * 0x9e37_79b9);
        let old = crowd(&mut random);
        let at = [0, random.below(20), random.below(LOOKED as u64)][random.below(3) as usize];
        let (from, most) = (Cursor { at, gap: some_gap(&mut random) }, random.below(12) as usize);
        let model = data(&old);
        let few = that(&model.notes, |note| note.account != 9);
        let text = format!("from = {from:?}, most = {most}, {} notes, of others: {few:?}, {:?}, lost {:?}, durable = {}, forgotten = {}", model.notes.len(), model.deletions, model.lost, model.durable, model.forgotten);
        if asked(&mut random, &old, from, most, &text) {
            answers += 1;
        } else {
            others += 1;
        }
    }
    assert!(answers > 50 && others > 50, "{answers} answers, and {others} times it went on");
}

/// What the contract of `read` doesn't say: it gives all that can be read, and stops at the first that can't.
#[test]
fn read_goes_on() {
    let next = |position| Next::InLog(Note { position, time_ms: 1, account: 1, length: 1 });
    let answer = Answer { events: vec![next(3), next(5), next(8)], gap: Gap::None, next: 1 };
    let events = answer.read(|note| if note.position == 8 { Err(ReadError::Failed) } else { Ok(vec![]) }).unwrap();
    assert_eq!((events.events.len(), events.next.0), (2, 5));
}

/// A consumer whose question takes several looks, while the feed is told of more events and deletions, and forgets old ones: `LooksPassNone`, `LooksAreOne` and
/// `StaysHidden` of specs/Events.antt, for what the code gives.
#[test]
fn looks() {
    let (mut most_looks, mut gaps, mut forgets, mut deletes) = (0, 0, 0, 0);
    for seed in 1..=300 {
        let mut random = Random(seed * 0x9e37_79b9);
        let mut feed = Feed::new(0);
        // All that it was ever told, and where each account was deleted.
        let mut past = nothing();
        let tell = |feed: &mut Feed, past: &mut Model, count: u64, account: &mut dyn FnMut(u64) -> u32, gone: Option<u32>, time_ms: u64| {
            let (start, end) = (feed.end + 1, feed.end + count + 3);
            let event = |index: u64| Part::Event { time_ms, account: account(index), at: index as u32 + 1, length: 1 };
            let mut parts: Vec<Part> = (0..count).map(event).collect();
            parts.extend(gone.map(|account| Part::Deletion { account }));
            assert!(feed.tell(start, end, &parts, vec![]).is_some());
            for told in said(start, &parts) {
                match told {
                    Told::Event(note) => past.notes.push(note),
                    Told::Deletion(account, start) => _ = past.deletions.insert(account, start),
                }
            }
        };
        // 1 to 6 have a few events in between, and 9 has all others.
        let count = LOOKED as u64 * (2 + random.below(2)) + random.below(9);
        let few: Vec<(u64, u32)> = (0..random.below(6)).map(|_| (random.below(count), 1 + random.below(6) as u32)).collect();
        let whose = |index: u64| few.iter().find(|one| one.0 == index).map_or(9, |one| one.1);
        for from in (0..count).step_by(1000) {
            tell(&mut feed, &mut past, (count - from).min(1000), &mut |index| whose(from + index), None, 10 + from / 1000);
        }
        tell(&mut feed, &mut past, 0, &mut |_| 9, Some(9), 20);
        feed.announce(synced_to(feed.end));

        let has = if random.below(2) == 0 { 0 } else { random.below(count / 2) };
        let mut from = Cursor::new(has);
        let mut hidden: Vec<Note> = vec![];
        let (mut looks, mut living) = (0, vec![1, 2, 3, 4, 5, 6]);
        loop {
            looks += 1;
            let text = format!("seed {seed}, look {looks} of one who has all up to {has}, from {from:?}, {few:?}");
            let shown: Vec<u64> = positions(&waiting(&data(&feed), 0));
            assert!(hidden.iter().all(|note| !shown.contains(&note.position)), "one that was hidden came back, {text}");
            hidden = that(&notes_of(&feed.notes), |note| feed.is_hidden(note));
            let (given, gap, next, is_over) = match feed.answer(from, 3) {
                Look::Further(next) => (vec![], next.gap, next.at, false),
                Look::Answer(answer) => {
                    let events = answer.read(|_| Ok(vec![])).unwrap();
                    (events.events.iter().map(|event| event.0.0).collect(), events.gap, events.next.0, true)
                }
            };
            if gap == Gap::None {
                let due = that(&past.notes, |note| note.position > has && note.position <= next && note.position < feed.durable && !is_deleted(&past, feed.durable, note));
                assert_eq!(positions(&due), given, "{text}");
            }
            if is_over {
                assert!(!given.is_empty() || waiting(&data(&feed), next).is_empty(), "{text}");
                gaps += (gap != Gap::None) as u64;
                break;
            }
            from = Cursor { at: next, gap };
            for _ in 0..random.below(8) {
                match random.below(5) {
                    0 if !living.is_empty() => {
                        let gone = living.swap_remove(random.below(living.len() as u64) as usize);
                        tell(&mut feed, &mut past, 0, &mut |_| 0, Some(gone), 21);
                        deletes += 1;
                    }
                    0 | 1 => tell(&mut feed, &mut past, 1 + random.below(3), &mut |_| 7, None, 21),
                    2 => _ = feed.announce(synced_to(feed.end - random.below(3))),
                    3 => {
                        let first = 1 + random.below(feed.end);
                        assert!(feed.lose(&[(first, first + random.below(3))]));
                    }
                    _ => {
                        forgets += 1;
                        let before_ms = 11 + random.below(12);
                        while feed.forget(before_ms) && random.below(4) > 0 {}
                        feed.tidy(random.below(10) as u32);
                        feed.tidy_lost();
                    }
                }
            }
        }
        most_looks = most_looks.max(looks);
    }
    assert!(most_looks >= 3 && gaps > 10 && forgets > 100 && deletes > 100, "{most_looks} looks, {gaps} gaps, {forgets} times it forgot, {deletes} deletions");
}

/// `Begins` of specs/Events.antt.
fn begins(old: &Feed, time_ms: u64, text: &str) {
    let feed = data(old);
    let since = that(&feed.notes, |note| note.time_ms >= time_ms);
    let shown = that(&since, |note| is_shown(&feed, note));
    let Some(position) = old.first_since(time_ms) else {
        assert!(shown.is_empty(), "none, time_ms = {time_ms}, {text}");
        return;
    };
    let is_near = shown.iter().any(|note| note.position == position) || since.iter().filter(|note| note.position < position).count() >= LOOKED;
    let is_there = since.iter().any(|note| note.position == position);
    let is_right = position > 0 && position < feed.durable && is_there && shown.iter().all(|note| position <= note.position) && is_near;
    assert!(is_right, "{position}, time_ms = {time_ms}, {text}");
}

#[test]
fn first_since() {
    feeds(|random, old, _| begins(old, random.below(8), &show(old)));
    for seed in 1..=300 {
        let mut random = Random(seed * 0x9e37_79b9);
        let old = crowd(&mut random);
        begins(&old, random.below(10), &format!("the crowd of seed {seed}"));
    }
}

#[test]
fn forget() {
    let mut pieces = 0;
    feeds(|random, old, new| {
        let before_ms = random.below(8);
        let has_more = new.forget(before_ms);
        assert!(forgets(before_ms, &data(old), &data(new), has_more), "before_ms = {before_ms}, {} became {}, more: {has_more}", show(old), show(new));
        // What the contract doesn't say: how many go at once, and that all are gone after some times.
        assert!(old.notes.blocks.len() - new.notes.blocks.len() <= BLOCKS, "{}", show(old));
        if !has_more {
            return;
        }
        pieces += 1;
        for _ in 0..8 {
            if !new.forget(before_ms) {
                let last = last_older(before_ms, &data(old)).unwrap();
                assert_eq!(data(new), given_up(Some(last), &data(old)), "before_ms = {before_ms}, {}", show(old));
                return;
            }
        }
        panic!("it doesn't end, before_ms = {before_ms}, {}", show(old));
    });
    assert!(pieces > 100, "{pieces}");
}

#[test]
fn tidy() {
    feeds(|random, old, new| {
        let from = random.account();
        let next = new.tidy(from);
        assert!(is_tidied(&data(old), &data(new)), "from {from}, {} became {}", show(old), show(new));
        // What the contract doesn't say: that it looks at all from there on, as there are few.
        let left = data(new).deletions.range(from..).all(|(_, start)| *start > oldest(&data(old)));
        assert!(next.is_none() && left, "from {from}, {} became {}", show(old), show(new));
    });
    // There are more than it looks at. The last account that there can be is among them, and has none behind it.
    for more in [0, 1, 5] {
        let mut feed = Feed::new(0);
        let count = LOOKED + more;
        feed.deletions = (0..count).map(|index| (u32::MAX - 3 * index as u32, 7 * (index as u64 % 2))).collect();
        (feed.end, feed.durable) = (100, 5);
        let next = feed.tidy(0);
        let gone = count - feed.deletions.len();
        // The one that it looks at last has no account behind it if it is the last one.
        assert!(gone.abs_diff(LOOKED / 2) <= 1 && next.is_none() == (more == 0), "{gone} of {count} went, and then {next:?}");
        if let Some(next) = next {
            assert_eq!(feed.tidy(next), None);
        }
        assert!(feed.deletions.values().all(|start| *start == 7) && feed.deletions.len() == count / 2);
    }
}

#[test]
fn lose() {
    feeds(|random, old, new| {
        let at = random.below(25);
        assert_eq!(old.is_lost(at), is_lost(&data(old), at), "{at}, {}", show(old));
        assert_eq!(old.room_for_lost(), RANGES - old.lost.len());
        let count = random.below(4);
        let ranges = some_lost(random, count);
        let is_noted = new.lose(&ranges);
        assert!(is_noted && data(old) == Model { lost: data(old).lost, ..data(new) }, "{ranges:?}, {} became {}", show(old), show(new));
        // What the contract doesn't say: which ones are lost then.
        let all: BTreeMap<u64, u64> = old.lost.iter().map(|(last, first)| (*last, *first)).chain(ranges.iter().map(|(first, last)| (*last, *first))).collect();
        assert_eq!(new.lost, all, "{ranges:?}, {}", show(old));
    });
    // As many as there is room for, and not one more.
    let mut feed = Feed::new(0);
    let ranges: Vec<(u64, u64)> = (0..RANGES as u64).map(|index| (3 * index + 1, 3 * index + 2)).collect();
    assert!(feed.lose(&ranges[1..]) && !feed.lose(&[(0, 0), (1, 2)]) && feed.room_for_lost() == 1);
    assert!(feed.lose(&ranges[..1]) && feed.room_for_lost() == 0 && feed.lose(&[]) && !feed.lose(&[(0, 0)]));
    assert!((0..3 * RANGES as u64).all(|at| feed.is_lost(at) == (at % 3 != 0)));
}

#[test]
fn tidy_lost() {
    feeds(|_, old, new| {
        let has_more = new.tidy_lost();
        assert!(data(old) == Model { lost: data(old).lost, ..data(new) }, "{} became {}", show(old), show(new));
        // What the contract doesn't say: those go that end before the oldest event, and no other.
        let mut left = old.lost.clone();
        left.retain(|last, _| *last >= oldest(&data(old)));
        assert!(!has_more && new.lost == left, "{} became {}", show(old), show(new));
    });
    for more in [0, 1, 5] {
        let mut feed = Feed::new(0);
        feed.lost = (0..LOOKED as u64 + more + 3).map(|index| (2 * index, 2 * index)).collect();
        (feed.end, feed.durable) = (100_000, 2 * (LOOKED as u64 + more));
        assert!(feed.tidy_lost() && feed.lost.len() as u64 == more + 3);
        assert!(!feed.tidy_lost() && feed.lost.len() == 3);
    }
}

#[test]
fn give_up() {
    feeds(|random, old, new| {
        let all = notes_of(&old.notes);
        if all.is_empty() {
            return;
        }
        let last = all[random.below(all.len() as u64) as usize];
        new.give_up(last);
        let model = given_up(Some(last), &data(old));
        assert_eq!(data(new), Model { forgotten: model.forgotten, ..data(old) }, "last = {last:?}, {}", show(old));
    });
}

/// How long the feed's lock is held at most: `tools/build.py WORK test -p store --release --lib -- --ignored --nocapture held`
#[test]
#[ignore = "measures"]
fn held() {
    let show = |name: &str, times: &mut Vec<f64>| {
        times.sort_by(f64::total_cmp);
        println!("{name}: {:.3} ms, at most {:.3}", times[times.len() / 2], times[times.len() - 1]);
    };
    for (count, accounts) in [(1_000_000, 1), (1_000_000, 1000), (1_000_000, 100_000), (1_000_000, 1_000_000)] {
        let (mut looks, mut firsts, mut idles, mut forgets, mut tidies) = (vec![], vec![], vec![], vec![], vec![]);
        for _ in 0..7 {
            let mut feed = Feed::new(0);
            let mut at = 0;
            while at < count {
                let event = |index: u32| Part::Event { time_ms: 10 + (at + index) as u64 / 1000, account: 1 + (at + index) * 79 % accounts, at: index + 1, length: 100 };
                let parts: Vec<Part> = (0..1000).map(event).collect();
                assert!(feed.tell(feed.end, feed.end + 1002, &parts, vec![]).is_some());
                at += 1000;
            }
            let start = feed.end;
            let parts: Vec<Part> = (0..accounts).map(|index| Part::Deletion { account: 1 + index }).collect();
            assert!(feed.tell(start, start + 1000, &parts, vec![]).is_some());
            feed.announce(synced_to(feed.end));
            let mut timed = |times: &mut Vec<f64>, work: &mut dyn FnMut(&mut Feed)| {
                let start = std::time::Instant::now();
                work(&mut feed);
                times.push(start.elapsed().as_secs_f64() * 1000.0);
            };
            timed(&mut looks, &mut |feed| assert!(matches!(feed.answer(Cursor::new(0), 1), Look::Further(_))));
            timed(&mut firsts, &mut |feed| assert!(feed.first_since(0).is_some()));
            timed(&mut idles, &mut |feed| assert!(!feed.forget(5)));
            let mut has_more = true;
            while has_more {
                timed(&mut forgets, &mut |feed| has_more = feed.forget(5000));
            }
            let mut from = Some(0);
            while let Some(account) = from {
                timed(&mut tidies, &mut |feed| from = feed.tidy(account));
            }
            assert!(feed.notes.first().is_none() && feed.deletions.is_empty());
        }
        println!("{count} events of {accounts} accounts that are gone");
        show("  a look of one who asks", &mut looks);
        show("  where the events begin", &mut firsts);
        show("  forget, if there is nothing to forget", &mut idles);
        show(&format!("  a piece of all that is forgotten, one of {}", forgets.len() / 7), &mut forgets);
        show(&format!("  a piece of the deletions, one of {}", tidies.len() / 7), &mut tidies);
    }
}
