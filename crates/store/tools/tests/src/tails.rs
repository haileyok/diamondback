//! All maps of an account behind their locks, beside plain maps that go through the same.

use std::collections::BTreeMap;
use store::apply::{self, in_records, in_rows};
use store::batch::{Block, KeyChange};
use store::tail::{Copy, Entry, Map};
use store::tails::{Tail, TailAt};

type State = BTreeMap<Vec<u8>, (u64, Entry)>;

/// What index.rt did before with a list of maps, the oldest first. A view was a list of the same maps, and here it is a list of what they were.
#[derive(Clone, Default)]
struct Plain(Vec<Map>);

impl Plain {
    fn write(&mut self, act: impl FnOnce(&mut Map)) -> usize {
        if self.0.is_empty() {
            self.0.push(Map::new());
        }
        let map = self.0.last_mut().unwrap();
        let before = map.size();
        act(map);
        map.size() - before
    }

    fn freeze(&mut self) {
        if self.0.last().is_some_and(|map| !map.is_empty()) {
            self.0.push(Map::new());
        }
    }

    fn forget(&mut self, top: u64) {
        self.0.retain(|map| map.last() > top);
        self.0.iter_mut().filter(|map| map.from() < top).for_each(|map| map.forget(top));
        self.0.retain(|map| map.last() > top && (map.from() != u64::MAX || !map.is_empty()));
    }

    fn get(&self, key: &[u8], version: u64) -> Option<Entry> {
        self.0.iter().rev().find_map(|map| map.get(key, version))
    }
}

/// A view, what the maps were when it was made, the state then, and the files' position.
struct View {
    shown: TailAt,
    then: Plain,
    state: State,
    top: u64,
    version: u64,
}

struct Run {
    random: Box<dyn FnMut() -> u64>,
    tail: Tail,
    plain: Plain,
    state: State,
    /// What the files have, and where they end.
    top: u64,
    /// Where a map ends that stays as it is, for the next files.
    frozen: Option<u64>,
    now: u64,
    views: Vec<View>,
}

impl Run {
    fn new(seed: u64) -> Run {
        let random = Box::new(crate::random(seed));
        Run { random, tail: Tail::new(), plain: Plain::default(), state: State::new(), top: 0, frozen: None, now: 1000, views: Vec::new() }
    }

    fn below(&mut self, count: u64) -> u64 {
        (self.random)() % count
    }

    fn key(&mut self) -> Vec<u8> {
        let name = [b'a' + self.below(6) as u8];
        if self.below(2) == 0 { in_rows(&name) } else { in_records(&name) }
    }

    /// Some parts of one batch.
    fn batch(&mut self) {
        let (start, end) = (self.now, self.now + 100);
        for _ in 0..self.below(4) {
            let grown = if self.below(3) == 0 {
                let (key, at) = ([b'a' + self.below(6) as u8], if self.below(3) == 0 { 0 } else { 1 + self.below(90) as u32 });
                self.state.insert(in_rows(&key), (end, Entry { at: if at == 0 { 0 } else { start + at as u64 }, length: 9, rev: 0, sum: at as u64 }));
                let grown = self.plain.write(|map| apply::row(map, start, end, &key, at, 9, at as u64));
                (grown, self.tail.row(start, end, &key, at, 9, at as u64))
            } else {
                let mut block = || Block { prefix: self.random.as_mut()() % 3, at: 1 + self.random.as_mut()() as u32 % 90, length: 7, sum: self.random.as_mut()() };
                let (one, other, more) = (block(), block(), vec![block(), block()]);
                let changes = vec![
                    KeyChange { key: vec![b'a' + one.at as u8 % 3], key_at: 95, record: Some(one) },
                    KeyChange { key: vec![b'd' + other.at as u8 % 3], key_at: 97, record: if other.at % 4 == 0 { None } else { Some(other) } },
                ];
                for change in &changes {
                    let entry = change.record.map_or(Entry { at: 0, length: 0, rev: end, sum: 0 }, |it| Entry { at: start + it.at as u64, length: it.length, rev: end, sum: it.sum });
                    self.state.insert(in_records(&change.key), (end, entry));
                }
                let grown = self.plain.write(|map| apply::commit(map, start, end, end, changes.clone(), more.clone()));
                (grown, self.tail.commit(start, end, end, changes, more))
            };
            assert_eq!(grown.0, grown.1);
        }
        self.now = end;
    }

    fn step(&mut self) {
        match self.below(12) {
            0 => {
                self.tail.freeze();
                self.plain.freeze();
                self.frozen = Some(self.now);
            }
            1 => {
                // After a start there may be one map with all, and files that end in the middle of it.
                let top = match self.frozen.take() {
                    Some(top) if self.below(4) > 0 => top,
                    _ => self.top.max(self.now.saturating_sub(100 * self.below(6))),
                };
                self.tail.forget(top);
                self.plain.forget(top);
                self.top = top;
            }
            2 => {
                // A checkpoint, and a start from it.
                let (keys, copies) = self.tail.image();
                let from = self.tail.from();
                self.tail = if keys.is_empty() && copies.is_empty() { Tail::new() } else { Tail::of(Map::again(from, self.now, keys, copies)) };
                let mut whole = Map::new();
                whole.begin(from, self.now);
                for map in &self.plain.0 {
                    map.newest().into_iter().for_each(|(key, stamp, entry)| whole.put(key, stamp, entry));
                    map.copies().into_iter().for_each(|(prefix, copy)| whole.add_copy(prefix, copy));
                }
                self.plain.0 = if whole.is_empty() { vec![] } else { vec![whole] };
                self.frozen = None;
                self.views.clear();
            }
            3..6 => {
                let view = View { shown: self.tail.show(self.now), then: self.plain.clone(), state: self.state.clone(), top: self.top, version: self.now };
                self.views.push(view);
            }
            6 if !self.views.is_empty() => {
                let which = self.below(self.views.len() as u64) as usize;
                let View { shown, then, state, top, version } = &self.views[which];
                let view = View { shown: shown.again(), then: then.clone(), state: state.clone(), top: *top, version: *version };
                self.views.push(view);
            }
            _ => self.batch(),
        }
        self.is_as_before();
        for view in &self.views {
            view.is_as_it_was(&mut self.random);
        }
    }

    fn is_as_before(&mut self) {
        let from = self.plain.0.iter().map(Map::from).min().unwrap_or(u64::MAX);
        assert_eq!(self.tail.from(), from);
        assert_eq!(self.tail.size(), self.plain.0.iter().map(Map::size).sum::<usize>());
        assert_eq!(self.tail.is_empty(), self.plain.0.is_empty());
        let (key, version) = (self.key(), self.now - 100 * self.below(9).min(self.now / 100));
        let is_later = self.plain.0.iter().any(|map| map.last_written(&key).is_some_and(|stamp| stamp > version));
        assert_eq!(self.tail.is_written_since(&key, version), is_later);
        let newest: Vec<_> = self.plain.0.iter().flat_map(Map::newest).collect();
        let copies: Vec<_> = self.plain.0.iter().flat_map(Map::copies).collect();
        assert_eq!(self.tail.image(), (newest, copies));
    }
}

impl View {
    fn is_as_it_was(&self, random: &mut dyn FnMut() -> u64) {
        for name in b'a'..=b'g' {
            for key in [in_rows(&[name]), in_records(&[name])] {
                let found = self.shown.get(&key);
                assert_eq!(found, self.then.get(&key, self.version));
                // What was written since the files were, and nothing else.
                let expected = self.state.get(&key).filter(|(stamp, _)| *stamp > self.top).map(|(_, entry)| *entry);
                assert_eq!(found, expected, "{key:?} in the state {} with files up to {}", self.version, self.top);
            }
        }
        assert_eq!(self.shown.len(), self.then.0.len());
        for (which, map) in self.then.0.iter().enumerate() {
            let (from, reverse, count) = ([random() as u8 % 2, b'a' + random() as u8 % 7], random() % 2 == 0, random() as usize % 9);
            let (mut out, mut expected) = (vec![], vec![]);
            self.shown.take_from(which, &from, reverse, count, &mut out);
            map.take_from(&from, reverse, self.version, count, &mut expected);
            assert_eq!(out, expected);
            let (prefix, mut before) = (random() % 3, None);
            loop {
                let copy = self.shown.last_copy(which, prefix, before);
                assert_eq!(copy, map.last_copy(prefix, before, self.version));
                let Some(copy) = copy else { break };
                before = Some((copy.at, copy.key_at));
            }
        }
        assert_eq!(self.shown.last_copy(self.then.0.len(), 0, None), None);
        let early = |copies: Vec<(u64, Copy)>| copies.into_iter().filter(|(_, copy)| copy.at < self.version).collect::<Vec<_>>();
        assert_eq!(early(self.shown.copies()), self.then.0.iter().flat_map(|map| early(map.copies())).collect::<Vec<_>>());
    }
}

/// Batches, new maps, new files, checkpoints and views, in any order. Notices a view that sees a later batch or loses something, a key that is said to have what an older map had, and
/// all that the index asks for besides.
#[test]
fn all_maps_of_an_account() {
    let (mut most, mut kept, mut cut) = (0, 0, 0);
    for seed in crate::seeds(1, 150) {
        let mut run = Run::new(seed);
        for _ in 0..80 {
            run.step();
            most = most.max(run.plain.0.len());
            kept += run.views.iter().filter(|view| view.top < run.top).count();
            cut += run.plain.0.iter().filter(|map| map.from() == run.top).count();
        }
    }
    crate::enough!(most > 2 && kept > 10_000 && cut > 100, "{most} {kept} {cut}");
}
