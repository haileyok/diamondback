//! What a large file's writer puts on the disk so that it needn't be in memory: it has to come back in order and whole. What such files say is in files.rs.

use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use store::disk::DiskFile;
use store::spill::{Runs, Spill};
use store::{ReadError, Reads};

const SECRET: u64 = 0x1234_5678_9abc_def0;

/// A file in memory, of which the test keeps an end, and the longest read
#[derive(Clone, Default)]
struct Memory(Arc<Mutex<Vec<u8>>>, Arc<AtomicUsize>);

impl DiskFile for Memory {
    fn length(&self) -> io::Result<u64> {
        Ok(self.0.lock().unwrap().len() as u64)
    }

    fn read(&self, at: u64, buffer: &mut [u8], _reads: Reads) -> Result<(), ReadError> {
        self.1.fetch_max(buffer.len(), Ordering::Relaxed);
        let bytes = self.0.lock().unwrap();
        let part = bytes.get(at as usize..at as usize + buffer.len()).ok_or(ReadError::Failed)?;
        buffer.copy_from_slice(part);
        Ok(())
    }

    fn write(&self, at: u64, new: &[u8]) -> io::Result<()> {
        let mut bytes = self.0.lock().unwrap();
        let end = at as usize + new.len();
        if bytes.len() < end {
            bytes.resize(end, 0);
        }
        bytes[at as usize..end].copy_from_slice(new);
        Ok(())
    }

    fn begin_sync(&self) {}

    fn sync(&self) -> io::Result<()> {
        Ok(())
    }
}

impl Memory {
    /// One with these bytes in it, and how to come to it
    fn room(&self) -> Spill<Memory> {
        let file = self.clone();
        Spill::new(Box::new(move || Ok(file)))
    }

    fn len(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}

/// Entries of any length and in any order, some of them more than once, and many that begin alike
fn entries(count: usize, seed: u64) -> Vec<Vec<u8>> {
    let mut next = crate::random(seed);
    let mut all: Vec<Vec<u8>> = Vec::with_capacity(count);
    for i in 0..count {
        let word = next();
        if i > 0 && word % 16 == 0 {
            all.push(all[word as usize / 16 % i].clone());
            continue;
        }
        let mut entry = b"the same in all"[..if word % 3 == 0 { 4 } else { 15 }].to_vec();
        entry.extend((0..word / 16 % 40).flat_map(|_| next().to_le_bytes()));
        entry.truncate(entry.len() - (next() % 4) as usize);
        all.push(entry);
    }
    all
}

fn put(all: &[Vec<u8>], spill: &mut Spill<Memory>) -> Runs {
    put_in(Runs::new(SECRET), all, spill)
}

fn put_in(mut runs: Runs, all: &[Vec<u8>], spill: &mut Spill<Memory>) -> Runs {
    for entry in all {
        // It may come in several parts.
        let (first, second) = entry.split_at(entry.len() / 3);
        runs.push(spill, &[first, second]).unwrap();
    }
    assert_eq!((runs.count(), runs.size()), (all.len() as u64, all.iter().map(|entry| entry.len() as u64).sum()));
    runs.end(spill).unwrap();
    runs
}

fn walk(runs: &Runs, spill: &Spill<Memory>) -> io::Result<Vec<Vec<u8>>> {
    let mut sorted = runs.walk(spill)?;
    let mut found = Vec::new();
    while let Some(entry) = sorted.next(runs, spill)? {
        found.push(entry.to_vec());
    }
    Ok(found)
}

#[test]
fn what_is_sorted_comes_in_order() {
    // Nothing, one, what fits into memory, and what takes several runs
    for (count, is_aside) in [(0, false), (1, false), (20_000, false), (200_000, true)] {
        let mut all = entries(count, count as u64 + 1);
        let file = Memory::default();
        let mut spill = file.room();
        let runs = put(&all, &mut spill);
        assert_eq!((file.len() > 0, spill.len() > 0), (is_aside, is_aside), "{count}");
        all.sort();
        for _ in 0..2 {
            assert!(walk(&runs, &spill).unwrap() == all, "{count}");
        }
        // Without room all of it stays in memory.
        let mut none = Spill::none();
        assert!(walk(&put(&all, &mut none), &none).unwrap() == all);
    }
}

/// Then each run is over before the next one begins, and the last one that was put aside has the first.
#[test]
fn what_comes_the_wrong_way_round() {
    let all: Vec<Vec<u8>> = (0..90_000u32).map(|i| [&i.to_be_bytes()[..], &[7; 500]].concat()).collect();
    let mut runs = all.clone();
    runs.reverse();
    let file = Memory::default();
    let mut spill = file.room();
    let sorted = put(&runs, &mut spill);
    assert!(spill.len() > 5 * (8 << 20), "{}", spill.len());
    assert!(walk(&sorted, &spill).unwrap() == all);
    // Every fifth from the start comes from another run each time.
    let mut mixed: Vec<Vec<u8>> = (0..5).flat_map(|from| all.iter().skip(from).step_by(5).cloned().collect::<Vec<_>>()).collect();
    mixed.reverse();
    let mut spill = Memory::default().room();
    let sorted = put(&mixed, &mut spill);
    assert!(walk(&sorted, &spill).unwrap() == all);
    // Some runs are over long before others, in any order.
    let mut next = crate::random(11);
    let mut all: Vec<Vec<u8>> = Vec::new();
    for span in [90_000, 2_000, 60_000, 5_000, 30_000, 1_000, 80_000, 10_000u64] {
        all.extend((0..16_200).map(|_| [&((next() % span) as u32).to_be_bytes()[..], &[7; 500]].concat()));
    }
    let mut spill = Memory::default().room();
    let sorted = put(&all, &mut spill);
    all.sort();
    assert!(walk(&sorted, &spill).unwrap() == all);
}

/// The more runs there are, the less is read of each at once, so that all of them have a bounded room in memory. Below 4 KB it can't go. The sums are the same, however much is read.
#[test]
fn many_runs() {
    let mut all = entries(60_000, 5);
    let mut sorted = all.clone();
    sorted.sort();
    // The room for reading, and how much is read at once if there are about a hundred runs
    for (walk, least, most) in [(1 << 30, 64 << 10, 64 << 10), (4 << 20, 32 << 10, 48 << 10), (1 << 20, 8 << 10, 12 << 10), (100, 4 << 10, 4 << 10)] {
        let file = Memory::default();
        let mut spill = file.room();
        let runs = put_in(Runs::sized(SECRET, 100_000, walk), &all, &mut spill);
        assert!(walk_all(&runs, &spill, &file, least..=most) == sorted, "{walk}");
        // A changed byte is noticed with each of these lengths.
        let at = file.len() / 3;
        file.0.lock().unwrap()[at] ^= 4;
        assert!(self::walk(&runs, &spill).is_err(), "{walk}");
    }
    // One that is longer than a run is a run of its own.
    all.truncate(100);
    all.push(vec![9; 50_000]);
    let mut spill = Memory::default().room();
    let runs = put_in(Runs::sized(SECRET, 10_000, 100), &all, &mut spill);
    all.sort();
    assert!(walk(&runs, &spill).unwrap() == all);
}

/// As `walk`. The longest read has to be in `lengths`.
fn walk_all(runs: &Runs, spill: &Spill<Memory>, file: &Memory, lengths: std::ops::RangeInclusive<usize>) -> Vec<Vec<u8>> {
    let all = walk(runs, spill).unwrap();
    let longest = file.1.load(Ordering::Relaxed);
    assert!(lengths.contains(&longest), "{longest}");
    all
}

/// Whatever one byte becomes, whoever goes through all of it hears of it by the end.
#[test]
fn what_is_damaged_there_is_noticed() {
    let all = entries(200_000, 7);
    let file = Memory::default();
    let mut spill = file.room();
    let runs = put(&all, &mut spill);
    let mut next = crate::random(3);
    for i in 0..40 {
        // The first bytes and the last ones too
        let at = match i {
            0..4 => i,
            4..8 => file.len() - i + 3,
            _ => next() as usize % file.len(),
        };
        let was = std::mem::replace(&mut file.0.lock().unwrap()[at], 0);
        let change = 1 << (next() % 8);
        file.0.lock().unwrap()[at] = was ^ change;
        assert!(walk(&runs, &spill).is_err(), "at {at}");
        file.0.lock().unwrap()[at] = was;
    }
    let length = file.len();
    file.0.lock().unwrap().truncate(length - 1);
    assert!(walk(&runs, &spill).is_err());
}
