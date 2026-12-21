//! What the store may have that isn't in the accounts' files yet is one number for the store and for imports (`Config::tail_bytes`).
//!
//! These two fail if the import goes by another number than the server's settings have.

use super::large::job_for;
use super::*;
use http::Incoming;
use server::{Job, Step};

/// A little more than a part of an import weighs.
const MOST: usize = 10_000_000;

fn job(alice: &Mover, file: &[u8]) -> Job {
    let ask = Ask::upload(IMPORT, CAR, b"").bearer(&alice.token).header("Content-Length", &file.len().to_string());
    job_for(&ask, Incoming::standin(file, true))
}

/// Until it goes behind the others that wait for the same thread, or has ended.
fn turn(world: &World, job: &mut Job) -> Option<Reply> {
    let mut reads = Reads::Cached;
    loop {
        match job.run(&world.server, reads) {
            Step::Cold => reads = Reads::Wait,
            Step::Receive => {
                assert!(job.receive(&world.server).is_ok());
                reads = Reads::Cached;
            }
            Step::Again => return None,
            Step::Commit(_, response) | Step::Answer(response) => {
                job.clean(&world.server);
                return Some(crate::world::reply(response));
            }
            _ => panic!("it needs something else"),
        }
    }
}

#[test]
fn an_import_waits_at_the_number_that_the_store_has() {
    for most in [MOST, 300_000_000] {
        let world = World::with(|config| config.tail_bytes = most);
        let alice = Mover::new(&world, "alice");
        let mut job = job(&alice, &Elsewhere::with(&alice.did, &notes(0..5)).file());
        world.server.store.standin_tail(most + 1);
        let before = world.server.store.standin_submits();
        for _ in 0..5 {
            assert!(turn(&world, &mut job).is_none());
        }
        assert_eq!(world.server.store.standin_submits(), before);
        world.server.store.standin_tail(most);
        done(turn(&world, &mut job).expect("it waits with no more than the store may have"));
        drop(job);
        large::nothing_is_left(&world);
    }
}

#[test]
fn an_import_leaves_room_for_what_others_write() {
    let world = World::with(|config| config.tail_bytes = MOST);
    let store = &world.server.store;
    let alice = Mover::new(&world, "alice");
    let records: Records = (0..40).map(|i| (format!("{NOTE}/{i:06}"), note(&format!("{i:02}{}", "x".repeat(1_800_000))))).collect();
    let file = Elsewhere::with(&alice.did, &records).file();
    let bob = world.account("bob");
    let post = Ask::post("com.atproto.repo.createRecord", &format!(r#"{{"repo":"{}","collection":"{NOTE}","record":{{"text":"hi"}}}}"#, bob.at("did"))).bearer(&bob.at("accessJwt"));
    // From here on the store has what comes, until this test takes it away, and at twice the number it refuses everybody.
    store.standin_fills(MOST);
    let mut job = job(&alice, &file);
    let (mut parts, mut waits, mut highest) = (0, 0, 0);
    let reply = loop {
        let (submits, tail) = (store.standin_submits(), store.figures().tail);
        let end = turn(&world, &mut job);
        let has_written = store.standin_submits() > submits;
        assert!(tail <= MOST || !has_written, "it went on with {tail}");
        highest = highest.max(store.figures().tail);
        // Others are served whatever the import does.
        world.ask(&post).ok();
        if let Some(reply) = end {
            break reply;
        }
        if has_written {
            parts += 1;
        } else if tail > MOST {
            waits += 1;
            // The accounts' files get half of it.
            store.standin_tail(tail / 2);
        }
    };
    done(reply);
    drop(job);
    println!("{parts} parts, {waits} waits, {highest} bytes at most");
    assert!(parts >= 5 && waits >= 3 && highest > MOST && highest <= 2 * MOST, "{parts} parts, {waits} waits, {highest} bytes");
    assert!(alice.records(&world) == records);
    large::nothing_is_left(&world);
}
