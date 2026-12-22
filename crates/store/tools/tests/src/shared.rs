//! A map behind a lock, which one writes and others read.

use std::hint::black_box;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use store::apply::{self, in_records, in_rows};
use store::batch::{Block, KeyChange};
use store::shared::{Own, Shown};
use store::tail::Map;

type Random = Box<dyn FnMut() -> u64 + Send>;

/// Some parts of the batch from `start` to `end`, into the writer's end and into a map of its own.
fn a_batch(random: &mut Random, own: &mut Own, plain: &mut Map, start: u64, end: u64) {
    for _ in 0..random() % 4 {
        if random() % 3 == 0 {
            let (key, at) = ([random() as u8 % 5], if random() % 3 == 0 { 0 } else { 1 + random() as u32 % 50 });
            apply::row(plain, start, end, &key, at, 9, at as u64);
            own.row(start, end, &key, at, 9, at as u64);
        } else {
            let mut block = || Block { prefix: random() % 3, at: random() as u32 % 50, length: 7, sum: random() };
            let record = block();
            let changes = vec![
                KeyChange { key: vec![b'a'], key_at: 60, record: Some(record) },
                KeyChange { key: vec![b'b', record.at as u8 % 7], key_at: 61, record: if record.at % 4 == 0 { None } else { Some(block()) } },
            ];
            let blocks: Vec<Block> = (0..3).map(|_| block()).collect();
            apply::commit(plain, start, end, end + 1, changes.clone(), blocks.clone());
            own.commit(start, end, end + 1, changes, blocks);
        }
        assert_eq!((own.from(), own.last(), own.size()), (plain.from(), plain.last(), plain.size()));
    }
}

/// `then` is what the map was when the reader got its end, at `moment`.
fn sees_the_same(shown: &Shown, then: &Map, moment: u64, random: &mut Random) {
    let version = moment - [0, 1, 50, 99, 100, 150, random() % 900][random() as usize % 7].min(moment);
    let key = match random() % 4 {
        0 => in_records(b"a"),
        1 => in_records(&[b'b', random() as u8 % 7]),
        _ => in_rows(&[random() as u8 % 5]),
    };
    assert_eq!(shown.get(&key, version), then.get(&key, version), "{key:?} in {version} of {moment}");
    let (reverse, count) = (random() % 2 == 0, random() as usize % 9);
    let (mut out, mut expected) = (vec![], vec![]);
    shown.take_from(&key, reverse, version, count, &mut out);
    then.take_from(&key, reverse, version, count, &mut expected);
    assert_eq!(out, expected, "from {key:?} in {version} of {moment}");
    let prefix = random() % 3;
    let before = if random() % 2 == 0 { None } else { Some((random() % (moment + 200), random() % (moment + 200))) };
    assert_eq!(shown.last_copy(prefix, before, version), then.last_copy(prefix, before, version), "{prefix} before {before:?} in {version} of {moment}");
}

/// Whoever has an end sees what the map said when it got it, also in the list of a state and in the search for a digest, whatever is written since.
#[test]
fn an_end_sees_its_moment() {
    let mut checked = 0;
    for seed in crate::seeds(1, 40) {
        let mut random: Random = Box::new(crate::random(seed));
        // A start has the maps from the checkpoint, so they needn't be empty when the first end is made.
        let mut plain = Map::new();
        for number in 0..seed % 4 {
            apply::row(&mut plain, number, number + 1, &[number as u8], 5, 9, seed);
        }
        let mut own = Own::new(plain.clone());
        let mut ends: Vec<(Shown, Map, u64)> = Vec::new();
        for number in 1..=40 {
            let start = number * 100;
            a_batch(&mut random, &mut own, &mut plain, start, start + 100);
            if random() % 3 == 0 {
                ends.push((own.show(start + 100), plain.clone(), start + 100));
            }
            for (shown, then, moment) in &ends {
                sees_the_same(shown, then, *moment, &mut random);
                checked += 1;
            }
            // Another end that was made of one of them later sees the same as that one.
            if !ends.is_empty() && random() % 4 == 0 {
                let (shown, then, moment) = &ends[random() as usize % ends.len()];
                ends.push((shown.again(), then.clone(), *moment));
            }
        }
    }
    crate::enough!(checked > 5_000, "{checked}");
}

/// The same with readers in other threads, while the writer goes on.
#[test]
fn readers_beside_a_writer() {
    let mut random: Random = Box::new(crate::random(77));
    let (mut own, mut plain) = (Own::new(Map::new()), Map::new());
    let (given, taken) = std::sync::mpsc::channel::<(Shown, Map, u64)>();
    let taken = Arc::new(Mutex::new(taken));
    let checked = AtomicU64::new(0);
    std::thread::scope(|scope| {
        for number in 0..4 {
            let (taken, checked) = (taken.clone(), &checked);
            scope.spawn(move || {
                let mut random: Random = Box::new(crate::random(500 + number));
                loop {
                    let next = taken.lock().unwrap().recv();
                    let Ok((shown, then, moment)) = next else { return };
                    for _ in 0..40 {
                        sees_the_same(&shown, &then, moment, &mut random);
                        checked.fetch_add(1, Ordering::Relaxed);
                    }
                }
            });
        }
        for number in 0..500 {
            a_batch(&mut random, &mut own, &mut plain, number * 100, number * 100 + 100);
            given.send((own.show(number * 100 + 100), plain.clone(), number * 100 + 100)).unwrap();
        }
        drop(given);
    });
    assert_eq!(checked.into_inner(), 20_000);
}

/// What a look at a map costs behind either lock, in nanoseconds: `cargo test -p tests --release shared::measure -- --ignored --nocapture`.
#[test]
#[ignore]
fn measure() {
    const KEYS: u64 = 2_000;
    let fill = |write: &mut dyn FnMut(u64, Vec<KeyChange>)| {
        for i in 0..KEYS {
            let block = Block { prefix: i, at: 10, length: 100, sum: i };
            write(i * 100, vec![KeyChange { key: format!("app.bsky.feed.post/{i:013}").into_bytes(), key_at: 60, record: Some(block) }]);
        }
    };
    let mut plain = Map::new();
    fill(&mut |start, changes| apply::commit(&mut plain, start, start + 100, 1, changes, vec![]));
    let plain = Arc::new(Mutex::new(plain));
    let mut own = Own::new(Map::new());
    fill(&mut |start, changes| {
        own.commit(start, start + 100, 1, changes, vec![]);
    });
    let moment = KEYS * 100;
    let keys: Vec<Vec<u8>> = (0..KEYS).map(|i| in_records(format!("app.bsky.feed.post/{:013}", i * 7919 % KEYS).as_bytes())).collect();
    // How long a look takes for each of `readers` threads, while one more may write.
    let time = |readers: usize, writes: Option<&mut dyn FnMut(u64)>, look: &(dyn Fn(usize, &[u8]) -> bool + Sync)| {
        let (done, each) = (AtomicBool::new(false), AtomicU64::new(0));
        std::thread::scope(|scope| {
            let threads: Vec<_> = (0..readers)
                .map(|reader| {
                    let (keys, each) = (&keys, &each);
                    scope.spawn(move || {
                        let start = Instant::now();
                        for _ in 0..200 {
                            for key in keys {
                                assert!(black_box(look(reader, key)));
                            }
                        }
                        each.fetch_add(start.elapsed().as_nanos() as u64 / (200 * KEYS), Ordering::Relaxed);
                    })
                })
                .collect();
            if let Some(write) = writes {
                let mut number = KEYS;
                while threads.iter().any(|thread| !thread.is_finished()) {
                    write(number * 100);
                    number += 1;
                    std::thread::sleep(std::time::Duration::from_micros(200));
                }
            }
            done.store(true, Ordering::Relaxed);
        });
        each.into_inner() / readers as u64
    };
    let change = |i: u64| vec![KeyChange { key: format!("app.bsky.feed.like/{i:013}").into_bytes(), key_at: 60, record: None }];
    for round in 0..3 {
        for readers in [1, 4] {
            let ends: Vec<Shown> = (0..readers).map(|_| own.show(moment)).collect();
            let old = |_: usize, key: &[u8]| plain.lock().unwrap().get(key, moment).is_some();
            let new = |reader: usize, key: &[u8]| ends[reader].get(key, moment).is_some();
            let quiet = (time(readers, None, &old), time(readers, None, &new));
            let written = (
                time(readers, Some(&mut |at| apply::commit(&mut plain.lock().unwrap(), at, at + 100, 1, change(at), vec![])), &old),
                time(readers, Some(&mut |at| { own.commit(at, at + 100, 1, change(at), vec![]); }), &new),
            );
            println!("round {round}, {readers} readers: {} ns with a Mutex, {} with an end; beside a writer {} and {}", quiet.0, quiet.1, written.0, written.1);
        }
    }
}
