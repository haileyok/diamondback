//! The contracts of index.rt as they stand there, in Rust, and asked for many small states. `tools/build.py WORK test -p store --release` runs them.
//! antt proves them for all values. What this adds is a check of planted bugs: whether one makes a contract false, and for which values.
//! What `Feed` does itself is in events.rs. Here it is what a start should do with it.

use super::{Start, with_positions};
use crate::batch::{Part, Seq};
use crate::checkpoint::Outline;
use crate::events::{Feed, Note};
use crate::fields::Fields;
use crate::linux::LinuxFile;
use crate::pen::Synced;
use crate::types::Event;

const TURNS: u64 = 20_000;

struct Random(u64);

impl Random {
    fn below(&mut self, count: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 8) % count
    }
}

fn seeds(mut holds: impl FnMut(&mut Random)) {
    for seed in 1..=TURNS {
        holds(&mut Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15)));
    }
}

fn synced_to(position: u64) -> Synced {
    Synced::read(&mut Fields::new(&position.to_le_bytes())).unwrap()
}

/// All that `feed_data` of specs/Types.antt has. Consumers see nothing of a feed at a start, so what they see is only whether there is anything.
fn data(feed: &Feed) -> (Vec<Note>, Vec<(u32, u64)>, u64, u64, Option<u64>, Option<u64>) {
    let it = feed.outline(0, 0);
    let end = it.end();
    let it = it.synced(0, synced_to(end)).unwrap();
    (it.notes, it.deletions, it.forgotten, end, it.last_event, feed.first_since(0))
}

/// As a checkpoint has it, up to `end`.
fn outline(random: &mut Random, end: u64) -> Outline {
    let mut notes = vec![];
    let mut position = random.below(3);
    while position + 1 < end && notes.len() < 5 {
        position += 1;
        notes.push(Note { position, time_ms: random.below(6), account: random.below(4) as u32, length: 1 });
        position += random.below(3);
    }
    Outline {
        from: random.below(end + 3),
        end: synced_to(end),
        next_account: 9,
        last_event: None,
        forgotten: random.below(4),
        notes,
        deletions: (0..random.below(3)).map(|account| (account as u32, random.below(end + 1))).collect(),
    }
}

/// Of a batch from `start` to `end`. Some events are too far on.
fn parts(random: &mut Random, start: u64, end: u64) -> Vec<Part> {
    let mut at = 0;
    (0..random.below(4))
        .map(|_| {
            if random.below(4) == 0 {
                return Part::Deletion { account: random.below(4) as u32 };
            }
            at += 1 + random.below(2);
            let at = if random.below(9) > 0 { at.min(end.saturating_sub(start)) } else { at };
            Part::Event { time_ms: random.below(6), account: random.below(4) as u32, at: at as u32, length: 1 }
        })
        .collect()
}

#[test]
fn new() {
    let start: Start<LinuxFile> = Start::new(77, 100);
    assert_eq!((data(&start.feed), start.reached), (data(&Feed::new(100)), 0));
}

/// `from`, and then some batches with `apply`: each that ends behind what the outline has is told once, in their order, and nothing is told of the others. One that begins before the end
/// of the one before, or has parts and takes no bytes, is refused.
#[test]
fn from_and_apply() {
    let (mut taken, mut refused, mut had, mut late, mut empty) = (0, 0, 0, 0, 0);
    seeds(|random| {
        let (reached, first) = (random.below(20), random.below(20));
        let outline = outline(random, reached);
        let mut start: Start<LinuxFile> = Start::from(&outline, vec![], first, 100).expect("the notes are in order");
        let mut feed = Feed::again(100, &outline, first).unwrap();
        assert_eq!((data(&start.feed), start.reached), (data(&feed), reached), "{outline:?}", outline = (&outline.notes, &outline.deletions));
        // Where the last batch ended that changed an account.
        let mut applied = 0;
        let mut at = random.below(reached + 1);
        for _ in 0..3 {
            let (begin, end) = (at, at + random.below(8));
            let parts = parts(random, begin, end);
            at = (end + random.below(4)).saturating_sub((random.below(8) == 0) as u64);
            let text = format!("reached = {reached}, from = {}, the batch from {begin} to {end}, feed {:?}", outline.from, data(&feed));
            let is_told = end > reached;
            had += !is_told as u32;
            let (is_late, is_empty) = (begin < applied, begin == end && !parts.is_empty());
            late += is_late as u32;
            empty += is_empty as u32;
            // A replay begins at `from`, but the feed hears of what the outline lacks.
            let should = !is_late && !is_empty && (!is_told || feed.tell(begin, end, &parts, vec![]).is_some());
            let is_done = start.apply(begin, end, parts);
            assert_eq!(is_done, should, "{text}");
            assert_eq!(start.reached, reached, "{text}");
            if !is_done {
                refused += 1;
                return;
            }
            applied = if end > outline.from { end } else { applied };
            assert_eq!(start.applied, applied, "{text}");
            taken += is_told as u32;
            assert_eq!(data(&start.feed), data(&feed), "{text}");
        }
        let was = data(&start.feed);
        if let Ok((index, feed)) = start.finish(at) {
            assert!(data(&feed) == was && index.applied == at.max(applied));
        }
    });
    assert!(taken > 1000 && refused > 1000 && had > 1000 && late > 100 && empty > 1000, "{taken}, {refused}, {had}, {late}, {empty}");
}

#[test]
fn positions_in_events() {
    seeds(|random| {
        let start = random.below(1 << 40);
        let mut events = vec![];
        let mut places = vec![];
        for _ in 0..random.below(4) {
            let bytes: Vec<u8> = (0..8 + random.below(5)).map(|_| random.below(256) as u8).collect();
            let seq_at = random.below(bytes.len() as u64 - 7) as usize;
            places.push(Seq { event: random.below(1000) as u32, at: random.below(1000) as u32 });
            events.push(Event { account: 1, bytes, seq_at, time_ms: 1 });
        }
        let expect: Vec<Vec<u8>> = events
            .iter()
            .zip(&places)
            .map(|(event, place)| {
                let (before, behind) = (&event.bytes[..event.seq_at], &event.bytes[event.seq_at + 8..]);
                [before, &(start + place.event as u64).to_be_bytes(), behind].concat()
            })
            .collect();
        let text = format!("start = {start}, places {places:?}, seq_at {:?}", events.iter().map(|event| event.seq_at).collect::<Vec<_>>());
        let found: Vec<Vec<u8>> = with_positions(events, start, &places).iter().map(|bytes| bytes.to_vec()).collect();
        assert_eq!(found, expect, "{text}");
    });
}
