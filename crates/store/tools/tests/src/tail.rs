use crate::checkpoint::synced;
use crate::keeper::MemoryFile;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::BTreeMap;
use store::apply::{self, in_records, in_rows};
use store::batch::{Block, Files, KeyChange, Part};
use store::index::Start;
use store::tail::{Copy, Entry, Map};

type State = BTreeMap<Vec<u8>, Entry>;

/// A map against copies of all states that it went through.
#[test]
fn every_state_stays() {
    for seed in crate::seeds(1, 60) {
        let mut random = crate::random(seed);
        let mut map = Map::new();
        // Each state's version, entries by key, and copies.
        let mut states: Vec<(u64, State, Vec<(u64, Copy)>)> = vec![(1000, State::new(), vec![])];
        let mut stamp = 1000;
        for _ in 0..random() % 60 {
            let (_, mut state, mut copies) = states.last().unwrap().clone();
            let start = stamp;
            stamp += 100;
            map.begin(start, stamp);
            for i in 0..random() % 5 {
                let key = vec![b'k'; (random() % 3) as usize + 1].into_iter().chain([random() as u8 % 4]).collect::<Vec<u8>>();
                // A log has a header there. What a state is asked for says all the same that its end isn't in it.
                let at = start + i;
                let entry = if random() % 4 == 0 { Entry { at: 0, length: 0, rev: stamp, sum: 0 } } else { Entry { at, length: 9, rev: stamp, sum: at + 1 } };
                map.put(key.clone(), stamp, entry);
                state.insert(key, entry);
                if entry.at > 0 {
                    // The same prefix, block and key as often as can be.
                    let prefix = random() % 3;
                    let copy = Copy { at, key_at: if random() % 2 == 0 { 0 } else { start + 50 + i }, key_length: 3, length: 9, rev: stamp, sum: at + 1 };
                    map.add_copy(prefix, copy);
                    copies.push((prefix, copy));
                }
            }
            states.push((stamp, state, copies));
        }
        check(&map, &states, 0);
        // Files that hold everything up to one of the states.
        let kept = random() as usize % states.len();
        let position = states[kept].0;
        map.forget(position);
        assert!(map.from() == u64::MAX || map.from() >= position);
        check(&map, &states, position);
        let rest: usize = map.newest().iter().filter(|(_, stamp, _)| *stamp <= position).count();
        assert_eq!(rest, 0);
        if kept + 1 == states.len() {
            assert!(map.is_empty() && map.size() == 0);
        }
    }
}

/// `forgotten`: what was written up to there is gone.
fn check(map: &Map, states: &[(u64, State, Vec<(u64, Copy)>)], forgotten: u64) {
    for (version, state, copies) in states.iter().filter(|state| state.0 >= forgotten) {
        let state: State = state.iter().filter(|(_, entry)| entry.rev > forgotten).map(|(key, entry)| (key.clone(), *entry)).collect();
        for length in 0..5 {
            for last in 0..5 {
                let key = [vec![b'k'; length], vec![last]].concat();
                assert_eq!(map.get(&key, *version), state.get(&key).copied());
                let (mut up, mut down) = (vec![], vec![]);
                map.take_from(&key, false, *version, 3, &mut up);
                map.take_from(&key, true, *version, usize::MAX, &mut down);
                assert!(up.iter().map(|(key, entry)| (key, entry)).eq(state.range(key.clone()..).take(3)));
                assert!(down.iter().map(|(key, entry)| (key, entry)).eq(state.range(..key.clone()).rev()));
            }
        }
        for prefix in 0..4 {
            let (mut found, mut last) = (vec![], None);
            while let Some(copy) = map.last_copy(prefix, last, *version) {
                assert!(copy.at < *version && last.is_none_or(|last| (copy.at, copy.key_at) < last), "it goes on for ever");
                last = Some((copy.at, copy.key_at));
                found.push((prefix, copy));
            }
            let mut wanted: Vec<_> = copies.iter().filter(|copy| copy.0 == prefix && copy.1.at >= forgotten).copied().collect();
            wanted.sort_by_key(|copy| (copy.1.at, copy.1.key_at));
            wanted.reverse();
            assert_eq!(found, wanted);
        }
    }
}

/// What one batch puts into a map.
#[derive(Clone)]
struct Batch {
    start: u64,
    end: u64,
    keys: Vec<(Vec<u8>, Entry)>,
    copies: Vec<(u64, Copy)>,
}

fn map_of(batches: &[Batch]) -> Map {
    let mut map = Map::new();
    for batch in batches {
        map.begin(batch.start, batch.end);
        for (key, entry) in &batch.keys {
            map.put(key.clone(), batch.end, *entry);
        }
        for (prefix, copy) in &batch.copies {
            map.add_copy(*prefix, *copy);
        }
    }
    map
}

/// Batches of one account, some with only copies, only a key, or nothing. Those of others stand between some of them.
fn batches(random: &mut impl FnMut() -> u64) -> Vec<Batch> {
    let mut end = 1000;
    let mut all = Vec::new();
    for _ in 0..random() % 12 {
        let start = end + [0, 0, 70][random() as usize % 3];
        end = start + 100;
        let (key_count, copy_count) = (random() % 3, random() % 3);
        let keys = (0..key_count).map(|i| {
            let key = vec![b'k'; random() as usize % 5];
            let at = if random() % 4 == 0 { 0 } else { start + 1 + i };
            (key, Entry { at, length: 9, rev: end, sum: random() })
        });
        let keys = keys.collect();
        let copies = (0..copy_count).map(|i| (random() % 2, Copy { at: start + 10 + i, key_at: 0, key_length: 0, length: 9, rev: end, sum: random() }));
        let copies = copies.collect();
        all.push(Batch { start, end, keys, copies });
    }
    all
}

/// Forgetting what is in the files leaves the map that has only the batches since then. Notices a wrong size, whether a new entry has it or `forget`, and a `from` that keeps more
/// of the log than anybody needs, or less.
#[test]
fn the_rest_is_as_if_nothing_was_before() {
    let mut random = crate::random(61);
    let (mut empty, mut less) = (0, 0);
    for _ in 0..2000 {
        let all = batches(&mut random);
        let position = all.get(random() as usize % 12).map_or(1000, |batch| batch.end);
        let later: Vec<_> = all.iter().filter(|batch| batch.end > position).cloned().collect();
        let (mut map, new) = (map_of(&all), map_of(&later));
        let before = map.size();
        map.forget(position);
        assert_eq!((map.newest(), map.copies(), map.size(), map.is_empty()), (new.newest(), new.copies(), new.size(), new.is_empty()));
        assert_eq!(map.is_empty(), map.newest().is_empty() && map.copies().is_empty());
        for version in later.iter().map(|batch| batch.end) {
            for length in 0..5 {
                assert_eq!(map.get(&vec![b'k'; length], version), new.get(&vec![b'k'; length], version));
            }
        }
        if map.is_empty() {
            assert_eq!((map.from(), map.size()), (u64::MAX, 0));
            empty += 1;
        } else {
            assert_eq!(map.from(), position.max(all[0].start));
            assert_eq!(map.last(), later.last().unwrap().end);
            assert!(map.size() > 0);
            less += (map.size() < before) as u32;
        }
    }
    assert!(empty > 100 && less > 100, "{empty} {less}");
}

/// What the thread that runs has from the heap: each piece with the 8 bytes that glibc keeps with it, in steps of 16.
struct Counts;

thread_local! {
    static HELD: Cell<usize> = const { Cell::new(0) };
}

fn note(layout: Layout, is_new: bool) {
    let size = (layout.size() + 8).next_multiple_of(16);
    let _ = HELD.try_with(|held| held.set(if is_new { held.get().wrapping_add(size) } else { held.get().wrapping_sub(size) }));
}

unsafe impl GlobalAlloc for Counts {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note(layout, true);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        note(layout, false);
        unsafe { System.dealloc(at, layout) }
    }

    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        note(layout, false);
        note(Layout::from_size_align(size, layout.align()).unwrap(), true);
        unsafe { System.realloc(at, layout, size) }
    }
}

#[global_allocator]
static COUNTS: Counts = Counts;

/// The housekeeper goes by a map's size, and so does `Full`. Notices a size that is far from what the map takes, for any number of versions, and room for more older versions than there
/// are. What it takes with Rattle's heap and its own nodes says ../../cost.py.
#[test]
fn a_map_takes_what_it_says() {
    let near = |what: &str, map: &Map, before: usize| {
        let took = HELD.get().wrapping_sub(before);
        assert!(took * 100 > map.size() * 82 && took * 100 < map.size() * 110, "{what}: {took} and not {}", map.size());
    };
    for versions in 1..=40u64 {
        for in_order in [true, false] {
            let before = HELD.get();
            let mut map = Map::new();
            for at in 1..=versions * 2000 {
                let number = if in_order { at % 2000 } else { (at % 2000).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 20 };
                map.put(format!("\u{1}app.bsky.feed.post/{number:014}").into_bytes(), at, Entry { at, length: 300, rev: at, sum: at });
            }
            near(&format!("{versions} versions, {in_order}"), &map, before);
        }
    }
    let before = HELD.get();
    let mut map = Map::new();
    for at in 1..=20_000u64 {
        map.add_copy(at.wrapping_mul(0x9e37_79b9_7f4a_7c15), Copy { at, key_at: 0, key_length: 0, length: 300, rev: at, sum: at });
    }
    near("copies", &map, before);
}

/// Notices an empty map that says that it has something, and a size that leaves a key's bytes out or isn't exact.
#[test]
fn a_new_map() {
    let map = Map::new();
    assert_eq!((map.from(), map.last(), map.size(), map.is_empty()), (u64::MAX, 0, 0, true));
    let size = |length: usize| map_of(&[Batch { start: 1, end: 9, keys: vec![(vec![7; length], Entry { at: 2, length: 3, rev: 4, sum: 5 })], copies: vec![] }]).size();
    for length in 0..9 {
        assert_eq!(size(length), size(0) + length);
    }
}

/// A checkpoint has the newest entries of all maps of an account. Notices an `again` that says of the map that it starts or ends elsewhere, or that brings an entry or a copy into it
/// otherwise than it was, and a `newest` with a stamp that is too late: then the entry stays in memory when the files have it.
#[test]
fn a_map_from_a_checkpoint() {
    let mut random = crate::random(62);
    for _ in 0..2000 {
        let all = batches(&mut random);
        let newest: BTreeMap<_, _> = all.iter().flat_map(|batch| batch.keys.iter().map(move |(key, entry)| (key.clone(), (batch.end, *entry)))).collect();
        let mut wanted: Vec<_> = all.iter().flat_map(|batch| batch.copies.clone()).collect();
        wanted.sort_by_key(|(prefix, copy)| (*prefix, copy.at));
        // The index has begun a new map at some of the checkpoints.
        let parts = [all.len() / 3, all.len() / 2].map(|end| random() as usize % (end + 1));
        let parts = [&all[..parts[0]], &all[parts[0]..][..parts[1]], &all[parts[0] + parts[1]..]].map(map_of);
        let keys = parts.iter().flat_map(Map::newest).collect();
        let copies = parts.iter().flat_map(Map::copies).collect();
        let from = parts.iter().map(Map::from).min().unwrap();
        // Other accounts have written since.
        let seen = all.last().map_or(1000, |batch| batch.end) + random() % 2 * 500;
        let map = Map::again(from, seen, keys, copies);
        assert_eq!((map.from(), map.last()), (all.first().map_or(u64::MAX, |batch| batch.start), seen));
        assert!(map.newest().into_iter().eq(newest.iter().map(|(key, (end, entry))| (key.clone(), *end, *entry))));
        assert_eq!(map.copies(), wanted);
        for (key, (end, entry)) in &newest {
            assert_eq!((map.last_written(key), map.get(key, seen)), (Some(*end), Some(*entry)));
        }
    }
}

/// What a commit and a row leave in a map. Notices one that says that the log isn't needed from the batch's start on (the log would be cut there only if the batch ends exactly where
/// its file does), entries that a state inside the batch has, and a deletion without its rev.
#[test]
fn a_batch_in_a_map() {
    let node = Block { prefix: 5, at: 60, length: 70, sum: 8 };
    let record = Block { prefix: 6, at: 30, length: 9, sum: 10 };
    let changes = vec![KeyChange { key: vec![1, 2], key_at: 20, record: Some(record) }, KeyChange { key: vec![3], key_at: 25, record: None }];
    let entry = Entry { at: 1030, length: 9, rev: 7, sum: 10 };
    let mut map = Map::new();
    apply::commit(&mut map, 1000, 1200, 7, changes, vec![node]);
    assert_eq!((map.from(), map.last()), (1000, 1200));
    assert_eq!(map.newest(), [(in_records(&[1, 2]), 1200, entry), (in_records(&[3]), 1200, Entry { at: 0, length: 0, rev: 7, sum: 0 })]);
    let copies = [(5, Copy { at: 1060, key_at: 0, key_length: 0, length: 70, rev: 7, sum: 8 }), (6, Copy { at: 1030, key_at: 1020, key_length: 2, length: 9, rev: 7, sum: 10 })];
    assert_eq!(map.copies(), copies);
    assert_eq!((map.get(&in_records(&[1, 2]), 1199), map.get(&in_records(&[1, 2]), 1200)), (None, Some(entry)));

    for (at, wanted) in [(40, 1340), (0, 0)] {
        for (mut map, from) in [(Map::new(), 1300), (map.clone(), 1000)] {
            apply::row(&mut map, 1300, 1400, &[4], at, 11, 12);
            let entry = Entry { at: wanted, length: 11, rev: 0, sum: 12 };
            assert_eq!((map.get(&in_rows(&[4]), 1399), map.get(&in_rows(&[4]), 1400)), (None, Some(entry)));
            assert_eq!((map.from(), map.last()), (from, 1400));
        }
    }
    // No log gets there. A place in front of the batch would be another batch's.
    apply::row(&mut map, u64::MAX - 9, u64::MAX, &[4], 40, 11, 12);
    assert_eq!(map.get(&in_rows(&[4]), u64::MAX).map(|entry| entry.at), Some(u64::MAX));
}

/// At a start one map gets all batches that are replayed, also those from after the state that new files have. Notices a `forget` that says that the places of those aren't needed, so
/// that the log is cut in front of them, and an `is_empty` that looks only for keys: then a commit that changes no record is in no repo any more.
#[test]
fn what_the_files_dont_have_yet() {
    let block = |prefix, at| Block { prefix, at, length: 9, sum: 1 };
    let changes = |key, block| vec![KeyChange { key: vec![key], key_at: 20, record: Some(block) }];
    let commit = |rev, changes, blocks| Part::Commit { account: 1, rev, commit: [rev as u8; 32], data: [9; 32], changes, blocks };
    for (has_checkpoint, has_changes) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut start = Start::<MemoryFile>::new(0, 0);
        let first = vec![Part::Account { number: 1, did: "did:plc:x".into() }, commit(1, changes(1, block(5, 30)), vec![block(6, 50)])];
        assert!(start.apply(100, 200, first));
        if has_checkpoint {
            let (mut index, feed) = start.finish(200).ok().unwrap();
            let outline = feed.outline(2, 200).synced(200, synced(200)).unwrap();
            start = Start::from(&outline, vec![index.image(1).unwrap()], 0, 0).unwrap();
        }
        let changes = if has_changes { changes(2, block(8, 30)) } else { vec![] };
        assert!(start.apply(300, 400, vec![commit(2, changes, vec![block(7, 50)])]));
        assert!(start.apply(500, 600, vec![Part::Files(Files { account: 1, top: 200, base: 0, forget: 0 })]));
        let (mut index, _) = start.finish(600).ok().unwrap();

        let shown = index.show(1).unwrap().0;
        let block = |prefix| (0..shown.len()).find_map(|which| shown.last_copy(which, prefix, None)).map(|copy| copy.at);
        let record = |key| shown.get(&in_records(&[key])).map(|entry| entry.at);
        assert_eq!([5, 6, 7, 8].map(block), [None, None, Some(350), has_changes.then_some(330)]);
        assert_eq!([1, 2].map(record), [None, has_changes.then_some(330)]);
        let tail = &index.accounts().get(1).unwrap().tail;
        assert!((200..=300).contains(&tail.from()), "{}", tail.from());
        assert_eq!(index.tail(), tail.size());
    }
}
