//! An account that goes back and forth: a like that is given and taken back, again and again. The tree has the same nodes each time, so the log has very
//! many copies of them, and what is read mustn't get dearer with their number.

use crate::measure::{Account, Nodes, batch};
use crate::sim::Sim;
use mst::Tree;
use std::sync::Arc;
use store::{Engine, Options, ReadError, Reads};

/// More than a cached view would look at one by one.
const TIMES: u64 = 300;

fn open() -> Engine<Sim> {
    let mut options = Options::new();
    options.by_hand = true;
    options.report = Arc::new(|_| {});
    Engine::open_on(Sim::new(1), &options).unwrap()
}

/// An account with `count` records.
fn account(engine: &Engine<Sim>, count: usize, seed: &mut u64) -> Account {
    let mut account = Account::new(engine.reserve_account());
    let (commit, event) = account.create(count, seed, 1 << 20, None);
    let mut first = batch(commit, event);
    first.accounts.push((account.number, "did:plc:again".to_string()));
    engine.submit(first).ok().unwrap();
    account
}

fn write(engine: &Engine<Sim>, account: &mut Account, changes: Vec<(Vec<u8>, Option<Vec<u8>>)>, seed: &mut u64, rev: u64) {
    let (commit, event) = account.write(changes, seed, (1 << 20) + rev, None::<&Nodes>);
    engine.submit(batch(commit, event)).ok().unwrap();
    while engine.sync() {}
}

#[test]
fn the_newest_of_many_copies() {
    let engine = open();
    let mut seed = 5;
    let mut account = account(&engine, 200, &mut seed);
    let (key, record) = (b"app.bsky.feed.like/3kaaaaaaaaaa2".to_vec(), b"\x43abc".to_vec());
    for time in 0..TIMES {
        write(&engine, &mut account, vec![(key.clone(), Some(record.clone()))], &mut seed, 2 * time + 1);
        // Everything is in memory here. So `Cold` would say that it gave up.
        let view = engine.view(account.number, Reads::Cached).unwrap();
        let mut tree = Tree::open(account.head.unwrap().data);
        let cid = tree.get(&view.blocks(), &key).ok().unwrap().expect("the record is in the tree");
        assert_eq!(view.block(&cid).ok(), Some(Some(record.clone())), "the record, time {time}");
        assert_eq!(view.has_block(&account.head.unwrap().data).ok(), Some(true), "the root, time {time}");
        assert_eq!(view.has_block(&account.head.unwrap().commit).ok(), Some(true));
        let was = account.head.unwrap().data;

        write(&engine, &mut account, vec![(key.clone(), None)], &mut seed, 2 * time + 2);
        let view = engine.view(account.number, Reads::Cached).unwrap();
        let mut tree = Tree::open(account.head.unwrap().data);
        assert!(matches!(tree.get(&view.blocks(), &key), Ok(None)));
        // The root of before is in the log as often, and never in the repo now. Whoever may wait gets that answer.
        let view = engine.view(account.number, Reads::Wait).unwrap();
        assert_eq!(view.has_block(&was).ok(), Some(false), "the old root, time {time}");
        assert_eq!(view.has_block(&cid).ok(), Some(false), "the record that is gone, time {time}");
    }
}

/// A view that was made long ago still has the state of then.
#[test]
fn an_old_view_of_a_key_that_changes() {
    let engine = open();
    let mut seed = 5;
    let mut account = account(&engine, 3, &mut seed);
    let key = b"app.bsky.actor.profile/self".to_vec();
    let mut views = Vec::new();
    let number = |time: u64| vec![0x19, 1 + (time >> 8) as u8, time as u8];
    for time in 0..TIMES {
        write(&engine, &mut account, vec![(key.clone(), Some(number(time)))], &mut seed, time + 1);
        views.push(engine.view(account.number, Reads::Cached).unwrap());
    }
    for (time, view) in views.iter().enumerate() {
        assert_eq!(view.record(&key).ok().flatten().map(|record| record.bytes), Some(number(time as u64)));
    }
}

/// The event loop doesn't pass over any number of deleted keys.
#[test]
fn a_list_behind_many_deleted_keys() {
    let engine = open();
    let mut seed = 5;
    let mut account = account(&engine, 3000, &mut seed);
    let gone = (1..=2999).map(|number| (account.key(number), None)).collect();
    write(&engine, &mut account, gone, &mut seed, 1);
    let list = |reads, reverse| {
        let view = engine.view(account.number, reads).unwrap();
        view.list(b"app.bsky.feed.post/", None, 1, usize::MAX, reverse).map(|listed| listed.records.into_iter().map(|(key, _)| key).collect::<Vec<_>>())
    };
    assert_eq!(list(Reads::Cached, false), Err(ReadError::Cold));
    assert_eq!(list(Reads::Wait, false), Ok(vec![account.key(3000)]));
    assert_eq!(list(Reads::Cached, true), Ok(vec![account.key(3000)]));
}
