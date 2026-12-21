//! The contract of `again` as it stands in recovery.rt, in Rust, and asked for many small logs. antt proves it for all values.
//! The other side is counted here anew: where each batch stands of a group, and which ones the feed hears of.

use super::again;
use crate::batch::{self, Encoded};
use crate::checkpoint::Outline;
use crate::events::{Feed, Note};
use crate::fields::Fields;
use crate::index::Start;
use crate::linux::LinuxFile;
use crate::pen::Synced;
use crate::sum::Secret;
use crate::types::{Batch, Event};

const TURNS: u64 = 4_000;

struct Random(u64);

impl Random {
    fn below(&mut self, count: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 8) % count
    }
}

fn synced_to(position: u64) -> Synced {
    Synced::read(&mut Fields::new(&position.to_le_bytes())).unwrap()
}

fn data(feed: &Feed) -> (Vec<Note>, Vec<(u32, u64)>, u64, u64) {
    let it = feed.outline(0, 0);
    let end = it.end();
    let it = it.synced(0, synced_to(end)).unwrap();
    (it.notes, it.deletions, it.forgotten, end)
}

fn some_batch(random: &mut Random, secret: &Secret) -> Vec<u8> {
    let mut batch = Batch::empty();
    for _ in 0..random.below(3) {
        let length = if random.below(4) == 0 { 4000 } else { 20 } + random.below(100) as usize;
        batch.events.push(Event { account: 1, bytes: vec![0x1b; length], seq_at: 1, time_ms: random.below(9) });
    }
    if random.below(4) == 0 {
        batch.deletions.push(random.below(5) as u32);
    }
    let Encoded { bytes, .. } = batch::encode(secret, &batch, None).unwrap();
    bytes
}

/// What the feed of `start` has. `finish` gives it back; the end is that of the log.
fn feed_of(start: Start<LinuxFile>) -> Feed {
    match start.finish(0) {
        Ok((_, feed)) => feed,
        Err(account) => panic!("no batch speaks of account {account}"),
    }
}

#[test]
fn groups_are_done_again() {
    let secret = Secret::new(12345);
    let (mut told, mut had) = (0, 0);
    for seed in 1..=TURNS {
        let random = &mut Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let batches: Vec<Vec<Vec<u8>>> = (0..random.below(4)).map(|_| (0..random.below(4)).map(|_| some_batch(random, &secret)).collect()).collect();
        let first = 4096 * (1 + random.below(3));
        // Where each stands.
        let mut placed = vec![];
        let mut at = first;
        for group in &batches {
            let mut before = 0;
            for batch in group {
                let start = at + 32 + before + 4;
                placed.push((start, start + batch.len() as u64, batch));
                before += 4 + batch.len() as u64;
            }
            at += (32 + before).div_ceil(4096) * 4096;
        }
        // The outline ends anywhere, but often with a batch.
        let reached = match placed.len() as u64 {
            0 => 5,
            count if random.below(3) > 0 => placed[random.below(count) as usize].1,
            _ => first + random.below(at - first + 1),
        };
        let outline = Outline { from: random.below(reached + 1), end: synced_to(reached), next_account: 9, last_event: None, forgotten: 0, notes: vec![], deletions: vec![] };
        let mut feed = Feed::again(0, &outline, first).unwrap();
        let mut index: Start<LinuxFile> = Start::from(&outline, vec![], first, 0).unwrap();
        let groups = batches.iter().map(|group| group.iter().map(|batch| &batch[..]).collect()).collect();
        let should = placed.iter().filter(|(_, end, _)| *end > reached).all(|(start, end, bytes)| {
            told += 1;
            feed.tell(*start, *end, &batch::decode(bytes).unwrap(), vec![]).is_some()
        });
        had += placed.iter().filter(|(_, end, _)| *end <= reached).count();
        let text = format!("first = {first}, reached = {reached}, batches {:?}", placed.iter().map(|it| (it.0, it.1)).collect::<Vec<_>>());
        let is_done = again(&mut index, first, groups);
        assert_eq!(is_done.is_ok(), should, "{text}: {is_done:?}");
        if is_done.is_ok() {
            assert_eq!(data(&feed_of(index)), data(&feed), "{text}");
        }
    }
    assert!(told > 1000 && had > 1000, "{told}, {had}");
}
