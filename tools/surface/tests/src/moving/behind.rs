//! What the store may have that isn't in the accounts' files yet is one number for the store and for imports (`Config::tail_bytes`).
//!
//! This one fails if the import goes by another number than the server's settings have. One that goes into the account's files at once doesn't ask (`an_import_waits_for_memory`).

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
