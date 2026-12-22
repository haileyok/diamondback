//! After a restore others may have something newer than this server.

use super::hosts::{count, host, setup};
use super::{Syncer, members};
use crate::world::{Ask, Reply, World, now_ms};
use store::Reads;

fn again(world: &World, did: &str) -> usize {
    let account = world.server.store.account(did).unwrap();
    let (mut after, mut batches) = (None, 0);
    loop {
        let view = world.server.store.view(account, Reads::Wait).unwrap();
        let mut batch = store::Batch { expect: vec![], accounts: vec![], commits: vec![], meta: vec![], deletions: vec![], events: vec![] };
        after = server::again_in_spaces(&world.server, &view, account, now_ms(), after, &mut batch).ok().unwrap();
        world.server.store.submit(batch).ok().unwrap();
        batches += 1;
        if after.is_none() {
            return batches;
        }
    }
}

#[test]
fn whoever_has_something_newer_notices() {
    let (world, alice, bob, space) = setup(&members(r#""publicRead":true,"publicWrite":true"#));
    let dora = host(&world, "dora");
    let elsewhere = format!("at:space/{}/com.example.forum/main", dora.did);
    alice.note(&world, &space, "a", "one");
    bob.note(&world, &space, "a", "one");
    alice.note(&world, &elsewhere, "a", "one");
    // One without any records of hers, and one that is deleted
    alice.space(&world, "empty", &members(""));
    let gone = alice.space(&world, "gone", &members(""));
    alice.post(&world, "com.atproto.space.deleteSpace", &format!(r#"{{"space":"{gone}"}}"#)).ok();
    world.deliver();

    // The copy is from here. What follows is lost, but a syncer and a host have heard of it.
    let old = World::over(world.server.store.standin_copy(), |_| ());
    *old.net.lock().unwrap() = std::mem::take(&mut *world.net.lock().unwrap());
    let commit = |world: &World, who: &super::Person, space: &str| who.get(world, "com.atproto.space.getLatestCommit", &format!("space={space}&repo={}", who.did)).ok();
    let then = commit(&old, &alice, &space);
    *world.net.lock().unwrap() = std::mem::take(&mut *old.net.lock().unwrap());
    alice.note(&world, &space, "b", "two");
    alice.note(&world, &elsewhere, "b", "two");
    let newer = commit(&world, &alice, &space);
    let syncer = Syncer::new(&world, &space, &alice);
    let writers = |world: &World, cursor: &str| -> Reply { world.ask(&syncer.signed(Ask::get("com.atproto.space.listWriters", &format!("space={space}&cursor={cursor}")), &alice.did)).ok() };
    let cursor = writers(&world, "3kaaaaaaaaa2a").at("cursor");
    *old.net.lock().unwrap() = std::mem::take(&mut *world.net.lock().unwrap());

    // Without this nobody hears anything.
    let ops = |since: &str| syncer.read(&old, "com.atproto.space.listRepoOps", &space, &alice.did, &format!("&since={since}")).ok();
    assert!(ops(&newer.at("commit/rev")).at("commit/rev") < newer.at("commit/rev") && !writers(&old, &cursor).has("repos/0"));
    let log = count(&old, &alice.did, b"z/o/");
    assert_eq!((again(&old, &alice.did), again(&old, &bob.did)), (1, 1));
    old.net.lock().unwrap().told.clear();
    old.deliver();

    // The syncer sees a later rev with another hash, and no operation that would explain it.
    let now = ops(&newer.at("commit/rev"));
    assert!(now.at("commit/rev") > newer.at("commit/rev") && !now.has("ops/0"));
    assert_eq!((now.at("commit/data/$bytes"), count(&old, &alice.did, b"z/o/")), (then.at("commit/data/$bytes"), log));
    let list = writers(&old, &cursor);
    assert_eq!((list.at("repos/0/repoRev"), list.has("repos/1"), list.has("repos/2")), (now.at("commit/rev"), true, false));
    // And so does the host of the other space.
    let told = std::mem::take(&mut old.net.lock().unwrap().told);
    assert_eq!(told.iter().map(|one| one.0.as_str()).collect::<Vec<_>>(), ["https://dora.zz/xrpc/com.atproto.space.notifyRepoUpdate"]);
    assert_eq!(told[0].1.get("repoRev").and_then(json::Json::text).unwrap(), commit(&old, &alice, &elsewhere).at("commit/rev"));
    // The next write goes on from there.
    alice.note(&old, &space, "c", "three");
    assert!(commit(&old, &alice, &space).at("commit/rev") > now.at("commit/rev"));
}

/// More spaces than go into one batch, and some of whose hosts haven't heard of the last write yet.
#[test]
fn many_spaces() {
    let (world, alice, _, _) = setup(&members(""));
    let dora = host(&world, "dora");
    for at in 0..700 {
        alice.note(&world, &format!("at:space/{}/com.example.forum/s{at}", dora.did), "a", "x");
    }
    assert_eq!(count(&world, &alice.did, b"z/t/"), 700);
    let revs = || -> Vec<Vec<u8>> { super::hosts::rows(&world, &alice.did, b"z/h/", |_, row| row.to_vec()) };
    let before = revs();
    assert_eq!(again(&world, &alice.did), 2);
    assert!(before.iter().zip(revs()).all(|(before, now)| *before != now));
    assert_eq!(count(&world, &alice.did, b"z/t/"), 700);
}
