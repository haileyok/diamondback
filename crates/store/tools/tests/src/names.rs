//! No two files of an account ever have one name, whatever became of the first: nobody named it, or a crash came between. Somebody may have a copy of it, and takes the second one for the same
//! file. The disk of these tests knows which names were given (`Sim::create`), so all others with that disk look at this too.

use crate::lives::Life;
use crate::sim::{Sim, What};
use cbor::{Cid, Codec};
use store::{Batch, Head, Options, Reads};
use syntax::Tid;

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
    submit(life, batch);
}

/// The housekeeper makes the next file of the log if there is no room.
fn submit(life: &Life, batch: Batch) {
    if life.engine.submit(batch.clone()).is_err() {
        life.engine.keep();
        assert!(life.engine.submit(batch).is_ok());
    }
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

/// The files of a repository that comes as a whole, up to the moment before the log names them. How many of them were whole and on the disk. Before each of them there is a batch that isn't
/// durable yet, if `late` says so.
fn load(life: &Life, account: u32, number: u8, late: bool) -> usize {
    let batch = || {
        let mut batch = Batch::empty();
        batch.meta.push((account, b"b".to_vec(), Some(vec![number; 300])));
        !late || life.engine.submit(batch).is_ok()
    };
    let [commit, data] = [b"commit", b"a tree"].map(|what| Cid::of(Codec::DagCbor, &[&what[..], &[number]].concat()));
    let head = Head { commit, rev: Tid::from_parts(NOW * 1000 + number as u64, 1).unwrap(), data };
    if !batch() {
        return 0;
    }
    let Ok(mut load) = life.engine.load(account, head) else { return 0 };
    let mut base = || {
        load.block(&commit, &[b"commit".as_slice(), &[number]].concat())?;
        while !load.end_base(1000)? {}
        load.settle()
    };
    if base().is_err() || !batch() || load.begin_rows(None).is_err() {
        return 0;
    }
    let mut top = || {
        while !load.rows(1000, &mut |old| Some(old.value))? {}
        load.settle()
    };
    if top().is_err() { 1 } else { 2 }
}

/// The same for the files of a repository that comes as a whole, which the disk has long before the log names them. Whatever comes to these positions after the crash has another name.
#[test]
fn a_crash_while_a_repository_comes() {
    let mut whole = [0; 3];
    for (at, late) in (1..60).flat_map(|at| [(at, false), (at, true)]) {
        let (life, account) = with_account(at);
        write(&life, account, 1);
        while life.engine.sync() {}
        life.engine.keep();
        life.disk.crash_at(Some(at));
        whole[load(&life, account, 0, late)] += 1;
        for way in 0..20 {
            let (between, is_kept, is_loaded) = (way % 5, way / 5 % 2 == 0, way / 10 == 0);
            let next = Life::with(life.disk.crash(at), NOW, life.options.clone());
            if is_kept {
                next.engine.keep();
            }
            for _ in 0..between {
                submit(&next, Batch::empty());
            }
            // The housekeeper may be the first to come to one of them, or another repository.
            if is_loaded {
                // Only if the log has no room the housekeeper comes before it.
                assert!(load(&next, account, 7, true) == 2 || { next.engine.keep(); load(&next, account, 8, true) == 2 });
            } else {
                write(&next, account, 3);
                next.engine.keep();
            }
            for number in 1..6 {
                assert_eq!(load(&next, account, number, false), 2);
            }
            write(&next, account, 2);
            next.engine.keep();
            assert!(next.engine.view(account, Reads::Wait).unwrap().meta(b"a").unwrap() == Some(vec![2; 300]));
        }
    }
    println!("{whole:?} times none, one or both of the files were whole");
    assert!(whole.iter().all(|count| *count > 1), "{whole:?}");
}
