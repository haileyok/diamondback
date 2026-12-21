//! What only the model does: its switches, and what it finds wrong in a commit that a real store takes on trust.
#![cfg(not(real_store))]
use repo::Write;
use rig_tests::*;
use std::sync::mpsc::channel;
use std::time::Duration;
use store::*;

#[test]
fn it_refuses_to_run_unasked() {
    // Nobody sets the variable for the tests.
    assert!(Store::open(std::path::Path::new("/nowhere"), &Options::new()).is_err());
    assert!(Store::with("cold=2").is_err() && Store::with("warm=0.1").is_err());
}

#[test]
fn the_dice_fall_as_often_as_they_should() {
    let store = open("cold=0.5,conflict=0.5");
    let view = store.view(0, Reads::Cached).unwrap();
    let cold = (0..1000).filter(|_| view.meta(b"x") == Err(ReadError::Cold)).count();
    assert!((400..600).contains(&cold), "{cold}");
    let view = store.view(0, Reads::Wait).unwrap();
    assert!((0..1000).all(|_| view.meta(b"x") == Ok(None)));
    let refused = (0..1000).filter(|_| store.submit(batch()) == Err(SubmitError::Conflict)).count();
    assert!((400..600).contains(&refused), "{refused}");
}

#[test]
fn nothing_goes_out_before_the_sync() {
    let store = open("sync_ms=300");
    let mut account = Account::new(&store, "a");
    let ticket = account.create(&store, "a.b.c/1", 1).0;
    assert!(store.last_event().is_none() && events(&store).is_empty() && store.first_event_since(0).is_none());
    // But reads see it.
    assert!(store.view(account.number, Reads::Wait).unwrap().record(b"a.b.c/1").unwrap().is_some());
    let (sender, called) = channel();
    store.when_durable(ticket, Box::new(move |_| sender.send(std::thread::current().id()).unwrap()));
    assert!(called.try_recv().is_err());
    assert_ne!(called.recv_timeout(Duration::from_secs(5)).unwrap(), std::thread::current().id());
    assert!(store.last_event().is_some() && events(&store).len() == 1);
}

#[test]
fn a_failed_sync_closes_the_store() {
    let store = open("fail_at=2,sync_ms=20");
    let ticket = store.submit(batch()).unwrap();
    wait(&store, ticket);
    let ticket = store.submit(batch()).unwrap();
    let (sender, called) = channel();
    store.when_durable(ticket, Box::new(move |result| sender.send(result.is_err()).unwrap()));
    assert!(called.recv_timeout(Duration::from_secs(5)).unwrap());
    assert_eq!(store.submit(batch()), Err(SubmitError::Closed));
    assert!(store.close().is_err());
}

#[test]
fn commits_that_a_caller_got_wrong_are_refused() {
    let store = open("");
    let mut account = Account::new(&store, "a");
    let first = account.create(&store, "a.b.c/1", 1).1.commit;
    account.create(&store, "a.b.c/2", 2);
    let submit = |change: &dyn Fn(&mut Commit)| {
        let mut commit = account.apply(&store, &|| vec![Write::Create { key: b"a.b.c/3".to_vec(), record: record(3) }], 1 << 50).commit;
        change(&mut commit);
        store.submit(Batch { commits: vec![commit], ..batch() }).err()
    };
    let malformed = Some(SubmitError::Malformed);
    assert_eq!(submit(&|commit| commit.changes.clear()), malformed);
    assert_eq!(submit(&|commit| commit.new_nodes.clear()), malformed);
    assert_eq!(submit(&|commit| commit.changes[0].record.as_mut().unwrap().1.push(0)), malformed);
    assert_eq!(submit(&|commit| commit.changes.push(Change { key: b"a.b.c/2".to_vec(), record: None })), malformed);
    assert_eq!(submit(&|commit| commit.data = first.data), malformed);
    assert_eq!(submit(&|commit| commit.rev = syntax::Tid::from_u64(1 << 51)), malformed);
    assert_eq!(submit(&|commit| commit.commit_block.push(0)), malformed);
    assert_eq!(submit(&|_| ()), None);
}
