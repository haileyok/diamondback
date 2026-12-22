//! No two files of an account ever have one name, whatever became of the first: nobody named it, or a crash came between. Somebody may have a copy of it, and takes the second one for the same
//! file. The disk of these tests knows which names were given (`Sim::create`), so all others with that disk look at this too.

use crate::lives::Life;
use crate::sim::{Sim, What};
use store::{Batch, Options, Reads};

const NOW: u64 = 1_790_000_000_000;
const HOUR: u64 = 3_600_000;

/// A store with an account, whose files are due whenever he looks.
fn with_account(seed: u64) -> (Life, u32) {
    let mut options = Options::new();
    options.segment_bytes = 64 << 10;
    options.by_hand = true;
    options.tail_bytes = 100;
    let life = Life::with(Sim::new(seed), NOW, options);
    let account = life.engine.reserve_account();
    let mut batch = Batch::empty();
    batch.accounts.push((account, "did:plc:a".to_string()));
    assert!(life.engine.submit(batch).is_ok());
    (life, account)
}

fn write(life: &Life, account: u32, value: u8) {
    let mut batch = Batch::empty();
    batch.meta.push((account, b"a".to_vec(), Some(vec![value; 300])));
    assert!(life.engine.submit(batch).is_ok());
}

fn tops(life: &Life) -> usize {
    life.disk.files().keys().filter(|path| path.ends_with(".top")).count()
}

/// The disk has the file, and something after that fails. The next attempt comes when nobody has written anything meanwhile, and may have another plan.
#[test]
fn an_attempt_that_came_to_nothing() {
    for what in [(What::SyncFolder, "accounts/"), (What::Create, "log/next")] {
        for times in 1..4 {
            let (life, account) = with_account(1);
            write(&life, account, 1);
            life.disk.fail(what.0, what.1, 0, times);
            let mut count = 0;
            while tops(&life) == 0 || life.disk.is_about_to_fail() {
                life.engine.keep();
                life.clock.fetch_add(HOUR, std::sync::atomic::Ordering::Relaxed);
                count += 1;
                assert!(count < 50, "{what:?}: he never writes it");
            }
            while life.engine.sync() {}
            let view = life.engine.view(account, Reads::Wait).unwrap();
            assert!(view.meta(b"a").unwrap() == Some(vec![1; 300]));
        }
    }
}

/// The power goes at each operation while a file is written that has a batch which isn't durable yet. The next process gets another batch in its place.
#[test]
fn a_crash_that_undoes_the_last_batch() {
    let (mut undone, mut kept) = (0, 0);
    for at in 1..60 {
        for seed in 0..4 {
            let (life, account) = with_account(seed);
            while life.engine.sync() {}
            write(&life, account, 1);
            life.disk.crash_at(Some(at));
            life.engine.keep();
            let next = Life::with(life.disk.crash(seed), NOW, life.options.clone());
            match next.engine.view(account, Reads::Wait).unwrap().meta(b"a").unwrap() {
                Some(_) => kept += 1,
                None => undone += 1,
            }
            write(&next, account, 2);
            for _ in 0..4 {
                next.engine.keep();
                next.clock.fetch_add(HOUR, std::sync::atomic::Ordering::Relaxed);
            }
            assert!(next.engine.view(account, Reads::Wait).unwrap().meta(b"a").unwrap() == Some(vec![2; 300]));
            assert!(tops(&next) > 0);
        }
    }
    println!("{undone} times the batch was undone, and {kept} times it wasn't");
    assert!(undone > 5 && kept > 5);
}
