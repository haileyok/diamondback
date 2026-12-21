//! The names of the store's own folder and of those that it is in. If one of them isn't on the disk, a crash takes the store with it.

use crate::sim::{Sim, What};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use store::disk::Disk;
use store::linux::Linux;
use store::names;
use store::{Batch, Engine, Options, Reads};

const HOME: &str = "srv/data/store";

fn options() -> Options {
    let mut options = Options::new();
    options.by_hand = true;
    options.segment_bytes = 64 << 10;
    options.waiting_bytes = 32 << 10;
    options.report = Arc::new(|_| {});
    options
}

/// A disk that has the first `count` of the folders above the store, and the store's own.
fn disk(count: usize) -> Sim {
    let sim = Sim::new(1);
    if count > 0 {
        sim.make_folder(&HOME.split('/').take(count).collect::<Vec<_>>().join("/")).unwrap();
    }
    sim.at(HOME)
}

/// Opens the store and writes `more` rows, each in a group of its own. `told`: how many were called durable before. All these have to be there.
/// Gives how many are now.
fn write(disk: &Sim, told: usize, more: usize, what: &str) -> usize {
    let Ok(engine) = Engine::open_on(disk.clone(), &options()) else { return told };
    let is_there = |number: usize| engine.view(0, Reads::Wait).unwrap().meta(&number.to_be_bytes()) == Ok(Some(vec![7]));
    for number in 0..told {
        assert!(is_there(number), "{what}: row {number} of {told} is gone\n{}", disk.trace());
    }
    // One that nobody was told of may be there too.
    let first = told + is_there(told) as usize;
    let count = Arc::new(AtomicUsize::new(told));
    for number in first..first + more {
        let meta = vec![(0, number.to_be_bytes().to_vec(), Some(vec![7]))];
        let Ok(ticket) = engine.submit(Batch { meta, ..Batch::empty() }) else { break };
        let count = count.clone();
        engine.when_durable(ticket, Box::new(move |result| if result.is_ok() { count.store(number + 1, Ordering::Relaxed) }));
        while engine.sync() {}
    }
    count.load(Ordering::Relaxed)
}

/// The first start is cut off at each of its operations, by a crash, by the end of the process alone, or it goes on after a failure of the disk. Then
/// comes a second one, and a crash. What anybody was told is there.
#[test]
fn a_store_in_new_folders() {
    let (mut points, mut there) = (0, 0);
    for count in 0..=3 {
        for end in ["crash", "kill", "failure"] {
            for n in 1.. {
                let first = disk(count);
                if end == "failure" { first.fail_at(Some(n)) } else { first.crash_at(Some(n)) }
                let before = first.operations();
                let told = write(&first, 0, 2, "the first start");
                let is_over = first.operations() < before + n;
                for seed in 0..30 {
                    let what = format!("{count} folders, {end} at {n}, seed {seed}");
                    let mut second = if end == "crash" { first.snapshot().crash(seed) } else { first.snapshot().kill() };
                    if seed >= 6 {
                        // So that the failure leaves something else each time.
                        for _ in 0..seed {
                            second.random().unwrap();
                        }
                        // In this one a sync of a folder fails, and what the disk has then is anybody's guess. If it opens, it counts on none that failed.
                        second.fail(What::SyncFolder, "", seed as usize % 6, 1);
                        let told = write(&second, told, 1, &what);
                        write(&second.snapshot().crash(seed), told, 1, &what);
                        second = second.kill();
                    }
                    let told = write(&second, told, 1, &what);
                    let now = write(&second.crash(seed), told, 1, &what);
                    assert!(now > told, "{what}: it doesn't open any more\n{}", second.trace());
                    there += told;
                }
                points += 1;
                if is_over {
                    break;
                }
            }
        }
    }
    println!("{points} places in the first start; {there} rows that somebody was told of were there");
}

/// The housekeeper makes the spare file, and a crash comes at each of its operations. As soon as there is a next segment, which may have taken the last
/// room, the spare one is on the disk with all of its bytes, and a start needs no other room. One that was made for smaller segments is replaced.
#[test]
fn the_spare_file_is_there_before_the_next_segment() {
    let (mut points, mut starts) = (0, 0);
    let small = options().segment_bytes as usize;
    let full = 2 * small;
    let mut large = options();
    large.segment_bytes = full as u64;
    let length = |disk: &Sim, name: &str| disk.files().get(&format!("{HOME}/{name}")).copied();
    for has_small in [false, true] {
        for n in 1.. {
            let sim = disk(3);
            if has_small {
                let engine = Engine::open_on(sim.clone(), &options()).ok().unwrap();
                engine.keep();
                engine.close().unwrap();
                assert_eq!(length(&sim, names::SPARE), Some(small));
            }
            let engine = Engine::open_on(sim.clone(), &large).ok().unwrap();
            sim.crash_at(Some(n));
            engine.keep();
            let is_over = !sim.is_dead();
            for seed in 0..20 {
                let disk = sim.snapshot().crash(seed);
                let what = format!("smaller before: {has_small}, crash at {n}, seed {seed}");
                let spare = length(&disk, names::SPARE);
                assert!(spare.is_none_or(|spare| spare == full || has_small && spare == small), "{what}: a part of a spare file");
                // The next segment of the smaller ones stays until it is replaced.
                if is_over || length(&disk, names::NEXT).is_some() && !has_small {
                    assert_eq!(spare, Some(full), "{what}: the spare file\n{}", sim.trace());
                    disk.room(Some(0));
                    let result = Engine::open_on(disk.clone(), &large);
                    assert!(result.is_ok(), "{what}: it needs more room\n{}", disk.trace());
                    starts += 1;
                }
            }
            points += 1;
            if is_over {
                break;
            }
        }
    }
    println!("{points} places in the housekeeper's first round; {starts} starts without any room");
}

/// A folder that nobody may sync is no hindrance if the next one is in it already. Nothing is made in it.
#[test]
fn a_folder_that_we_may_not_sync() {
    for closed in ["", "srv", "srv/data"] {
        let level = closed.split('/').filter(|part| !part.is_empty()).count();
        for count in level..=3 {
            let sim = disk(count);
            sim.close(closed);
            let result = Engine::open_on(sim.clone(), &options());
            if count > level {
                assert!(result.is_ok(), "{closed:?} {count}");
            } else {
                assert_eq!(result.err().map(|error| error.kind()), Some(std::io::ErrorKind::PermissionDenied));
                let next = HOME.split('/').take(level + 1).collect::<Vec<_>>().join("/");
                assert!(!sim.at(&next).is_there().unwrap(), "{closed:?} {count}");
            }
        }
    }
}

#[test]
fn folders_on_linux() {
    let root = std::env::temp_dir().join(format!("folders-{}", std::process::id()));
    let home = root.join("a/b c/store");
    for _ in 0..2 {
        let disk = Linux::new(home.clone());
        disk.make().unwrap();
        assert!(disk.is_there().unwrap() && home.is_dir());
        disk.make_folder("x/y").unwrap();
        assert!(home.join("x/y").is_dir());
    }
    // Every folder up to the root is one above.
    let mut above = vec![Linux::new("store".into())];
    while let Some(next) = above.last().unwrap().above() {
        assert!(next.is_there().unwrap());
        above.push(next);
    }
    assert_eq!(above.len(), std::env::current_dir().unwrap().components().count() + 1);
    std::fs::remove_dir_all(root).unwrap();
}
