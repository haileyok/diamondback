//! Batches that stay in memory after they came to the disk.

use crate::measure::{Account, batch};
use crate::sim::Sim;
use store::{Batch, Engine, Options, Reads};

/// So many commits of three records, each on the disk before the next. The keys of each commit with what they have.
fn written(recent_bytes: usize, commits: usize) -> (Engine<Sim>, Sim, u32, Vec<Vec<(Vec<u8>, Vec<u8>)>>) {
    let mut options = Options::new();
    (options.by_hand, options.recent_bytes) = (true, recent_bytes);
    let disk = Sim::new(3);
    let engine = Engine::open_on(disk.clone(), &options).unwrap();
    let mut account = Account::new(engine.reserve_account());
    let mut first = Batch::empty();
    first.accounts.push((account.number, "did:plc:recent".to_string()));
    engine.submit(first).unwrap();
    let mut seed = 5;
    let all = (1..=commits as u64).map(|step| {
        let (commit, event) = account.create(3, &mut seed, step, None);
        let records = commit.changes.iter().map(|change| (change.key.clone(), change.record.as_ref().unwrap().1.clone())).collect();
        engine.submit(batch(commit, event)).unwrap();
        while engine.sync() {}
        records
    });
    let all = all.collect();
    (engine, disk, account.number, all)
}

/// How many reads of the disk it takes to get these records one by one, and each has to be the right one. Then the same for all of them together.
fn reads(engine: &Engine<Sim>, disk: &Sim, owner: u32, records: &[(Vec<u8>, Vec<u8>)]) -> (usize, usize) {
    let view = engine.view(owner, Reads::Cached).unwrap();
    let before = disk.reads();
    for (key, bytes) in records {
        assert!(view.record(key).ok().unwrap().unwrap().bytes == *bytes);
    }
    let alone = disk.reads() - before;
    let keys: Vec<&[u8]> = records.iter().map(|(key, _)| key.as_slice()).collect();
    let together = view.records(&keys, usize::MAX).ok().unwrap();
    assert!(together.iter().map(|record| &record.as_ref().unwrap().bytes).eq(records.iter().map(|(_, bytes)| bytes)));
    (alone as usize, disk.reads() as usize - before as usize - alone as usize)
}

#[test]
fn what_came_last_costs_no_read() {
    let (engine, disk, owner, all) = written(4 << 20, 20);
    assert!(all.iter().all(|records| reads(&engine, &disk, owner, records) == (0, 0)));
    let (engine, disk, owner, all) = written(0, 20);
    assert!(all.iter().all(|records| reads(&engine, &disk, owner, records) == (3, 1)));
}

/// With little room the oldest go, and are read from the disk like before. The newest is there.
#[test]
fn the_oldest_go() {
    let (engine, disk, owner, all) = written(100_000, 60);
    let kept: Vec<bool> = all.iter().map(|records| reads(&engine, &disk, owner, records).0 == 0).collect();
    let first = kept.iter().position(|kept| *kept).unwrap();
    assert!((10..50).contains(&first) && kept[first..].iter().all(|kept| *kept), "{kept:?}");
}

/// As many records as have room together, one at least, and nothing for a key that has none.
#[test]
fn as_many_as_have_room() {
    let (engine, _, owner, all) = written(4 << 20, 4);
    let view = engine.view(owner, Reads::Cached).unwrap();
    let (records, nobodys) = (all.concat(), b"a.b.c/nobody".to_vec());
    let size = |count: usize| records[..count].iter().map(|(_, bytes)| bytes.len()).sum::<usize>();
    let keys: Vec<&[u8]> = [nobodys.as_slice()].into_iter().chain(records.iter().map(|(key, _)| key.as_slice())).collect();
    for (room, count) in [(0, 1), (size(1) - 1, 1), (size(1), 2), (size(5), 6), (size(6) - 1, 6), (usize::MAX, 13)] {
        let found = view.records(&keys, room).ok().unwrap();
        assert_eq!(found.len(), count, "{room} bytes");
        assert!(found[0].is_none() && found[1..].iter().zip(&records).all(|(found, (_, bytes))| found.as_ref().unwrap().bytes == *bytes));
    }
    assert_eq!(view.records(&keys[1..], 0).ok().unwrap().len(), 1);
    assert!(view.records(&[], 0).ok().unwrap().is_empty());
}
