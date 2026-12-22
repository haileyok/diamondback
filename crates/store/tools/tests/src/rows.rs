//! Rows that are kept in memory: always what the view's state has, however old the view is and wherever the row stands.

use crate::sim::{Random, Sim};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use store::{Batch, Engine, Options, Reads};

type View = store::view::View<Sim>;
type Rows = BTreeMap<(u32, Vec<u8>), Vec<u8>>;

const HOUR: u64 = 3_600_000;
const OWNERS: u32 = 4;
const KEYS: usize = 12;

fn key(number: usize) -> Vec<u8> {
    format!("row/{number}").into_bytes()
}

fn check(views: &[View], rows: &Rows, random: &mut Random) {
    for _ in 0..30 {
        let (owner, key) = (random.below(views.len()), key(random.below(KEYS)));
        let wanted = rows.get(&(owner as u32, key.clone())).cloned();
        assert_eq!(views[owner].meta(&key), Ok(wanted), "{owner} {key:?}");
    }
}

#[test]
fn rows_of_every_state() {
    for seed in crate::seeds(0, 12) {
        let mut random = Random::new(seed);
        let clock = Arc::new(AtomicU64::new(1_780_000_000_000));
        let time = clock.clone();
        let mut options = Options::new();
        options.by_hand = true;
        options.row_bytes = *random.pick(&[0, 1000, 8000, 1 << 20]);
        options.clock = Arc::new(move || time.load(Ordering::Relaxed));
        options.steady = crate::forwards(options.clock.clone());
        options.report = Arc::new(|text| panic!("{text}"));
        let disk = Sim::new(seed);
        let engine = Engine::open_on(disk.clone(), &options).unwrap();
        let mut batch = Batch::empty();
        for owner in 1..OWNERS {
            assert_eq!(engine.reserve_account(), owner);
            batch.accounts.push((owner, format!("did:plc:{owner}")));
        }
        engine.submit(batch).unwrap();
        let mut rows = Rows::new();
        let mut old: Vec<(Vec<View>, Rows)> = Vec::new();
        for _ in 0..300 {
            let mut batch = Batch::empty();
            let (owner, key) = (random.below(OWNERS as usize) as u32, key(random.below(KEYS)));
            let length = *random.pick(&[0, 1, 40, 1024, 1025]);
            let value = if random.one_in(4) { None } else { Some(random.bytes(length)) };
            match &value {
                Some(value) => rows.insert((owner, key.clone()), value.clone()),
                None => rows.remove(&(owner, key.clone())),
            };
            batch.meta.push((owner, key, value));
            engine.submit(batch).unwrap();
            if random.one_in(2) {
                while engine.sync() {}
            }
            if random.one_in(60) {
                while engine.sync() {}
                let mut hours = 0;
                while engine.figures().tail > 0 {
                    hours += 1;
                    assert!(hours < 1000, "the log's part never becomes less: {:?}", engine.figures());
                    clock.fetch_add(HOUR, Ordering::Relaxed);
                    engine.keep();
                    while engine.sync() {}
                }
            }
            let views = (0..OWNERS).map(|owner| engine.view(owner, Reads::Cached).unwrap()).collect::<Vec<_>>();
            check(&views, &rows, &mut random);
            if random.one_in(20) {
                old.push((views, rows.clone()));
            }
            if !old.is_empty() {
                let (views, rows) = random.pick(&old);
                check(views, rows, &mut random.clone());
            }
            if old.len() > 5 {
                old.remove(0);
            }
        }
        if options.row_bytes == 1 << 20 {
            // A row that was read is there without the disk, also if there is none, until it changes.
            let view = engine.view(1, Reads::Cached).unwrap();
            for number in 0..KEYS {
                let first = view.meta(&key(number));
                let before = disk.reads();
                assert_eq!(view.meta(&key(number)), first);
                assert!(disk.reads() == before || first.is_ok_and(|value| value.is_some_and(|value| value.len() > 1024)));
            }
        }
    }
}
