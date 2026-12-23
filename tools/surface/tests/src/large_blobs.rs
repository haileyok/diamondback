//! Blobs that are too long for memory, and go into a file as they come.

use crate::accounts::proxy::packed;
use crate::accounts::steps::change;
use crate::blobs::{UPLOAD, all, cid_of, staged, waiting};
use crate::moving::CAR;
use crate::sync::Owner;
use crate::world::{Ask, Reply, World, encoded, reply};
use http::Incoming;
use server::{Job, LARGE_BLOB, Step, sniff, sniff_start};
use store::Reads;

const FILM: &[u8] = b"\0\0\0\x18ftypmp42";
const NO_ROOM: &str = "Not Enough Resources";

/// So many bytes, which are others with another `seed`.
fn film(length: usize, seed: u8) -> Vec<u8> {
    let mut bytes = FILM.to_vec();
    bytes.extend((0..length - FILM.len()).map(|i| (i / 251) as u8 ^ (i % 253) as u8 ^ seed));
    bytes
}

fn world() -> World {
    World::with(|config| config.blob_limit = 20 << 20)
}

fn ask(owner: &Owner, mime: &str) -> Ask {
    Ask::upload(UPLOAD, mime, b"").bearer(&owner.token)
}

/// It is sent in pieces, and its head says how long it is, unless `is_endless`.
fn send(world: &World, owner: &Owner, mime: &str, bytes: &[u8], is_endless: bool) -> Reply {
    world.finish(&mut job(owner, mime, bytes, is_endless), Reads::Cached)
}

fn job(owner: &Owner, mime: &str, bytes: &[u8], is_endless: bool) -> Job {
    ask(owner, mime).coming(Some(bytes.len()).filter(|_| !is_endless), Incoming::standin(bytes, true))
}

/// No file is left of whatever has come and isn't a blob, and all places are free.
#[track_caller]
fn nothing_is_left(world: &World) {
    let passing = std::fs::read_dir(world.server.config.blobs.join("passing")).map_or(0, |files| files.count());
    assert_eq!((passing, world.server.uploads.count(), world.server.fetches.count(), world.server.arrivals.count()), (0, 0, 0, 0));
}

/// The names of the files that an account has.
fn files(world: &World, owner: &Owner) -> Vec<String> {
    let Ok(files) = std::fs::read_dir(world.server.config.blobs.join(owner.number.to_string())) else { return Vec::new() };
    let mut names: Vec<String> = files.map(|file| file.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

/// Whatever comes packed is unpacked in memory. So it may be no longer than what comes as it is and stays there, however long a blob may be here.
#[test]
fn a_small_one_that_is_large_once_unpacked() {
    let world = World::with(|config| config.blob_limit = 300_000_000);
    let alice = Owner::new(&world, "alice");
    let send = |bytes: &[u8]| world.ask(&Ask::upload(UPLOAD, "text/plain", &packed(bytes)).bearer(&alice.token).header("Content-Encoding", "gzip"));
    assert_eq!(send(&vec![b'a'; LARGE_BLOB]).ok().at("blob/size"), LARGE_BLOB.to_string());
    for length in [LARGE_BLOB + 1, 40_000_000] {
        send(&vec![b'b'; length]).is(413, "PayloadTooLarge", "request entity too large");
    }
    let twice = packed(&packed(&vec![b'c'; 40_000_000]));
    world.ask(&Ask::upload(UPLOAD, "text/plain", &twice).bearer(&alice.token).header("Content-Encoding", "gzip, gzip")).is(413, "PayloadTooLarge", "request entity too large");
    nothing_is_left(&world);
}

/// The same blob comes in one piece and as it is sent, and everything is the same afterwards.
#[test]
fn it_is_the_same_as_one_from_memory() {
    let world = world();
    let owners = ["alice", "bob", "carol"].map(|name| Owner::new(&world, name));
    let mut texts = vec![b' '; LARGE_BLOB + 5];
    texts[..5].copy_from_slice(b"hello");
    let films = [(film(LARGE_BLOB + 1, 1), "video/mp4", "video/mp4"), (film(LARGE_BLOB + 999_999, 2), "text/plain; charset=utf-8", "video/mp4"), (texts, "text/plain; charset=utf-8", "text/plain"), (film(20 << 20, 3), "*/*", "video/mp4")];
    for (bytes, mime, found) in &films {
        let cid = cid_of(bytes);
        let whole = owners[0].upload(&world, mime, bytes).ok();
        assert_eq!((whole.at("blob/mimeType"), whole.at("blob/size"), whole.at("blob/ref/$link")), (found.to_string(), bytes.len().to_string(), cid.to_text()));
        for (owner, is_endless) in owners[1..].iter().zip([false, true]) {
            assert_eq!(send(&world, owner, mime, bytes, is_endless).ok().text(), whole.text());
            assert!(std::fs::read(owner.file(&world, &cid)).unwrap() == *bytes);
            let row = |owner: &Owner| ["mime", "size", "temporary"].map(|name| encoded(owner.row(&world, &cid).unwrap().get(name).unwrap()));
            assert!(row(owner) == row(&owners[0]));
            nothing_is_left(&world);
        }
    }
    for owner in &owners {
        assert_eq!((files(&world, owner).len(), all(&world, owner), waiting(&world, owner)[0].1), (4, films.iter().map(|film| film.0.len() as i64).sum(), 4));
    }
    // Once more, and then with a record that names it: one that is known already stays as it is.
    let (bytes, cid) = (&films[0].0, cid_of(&films[0].0));
    let before = encoded(&owners[1].row(&world, &cid).unwrap());
    owners[1].use_blob(&world, &cid, "app.bsky.feed.post/a", world.server.next_tid());
    send(&world, &owners[1], "text/plain", bytes, false).ok();
    assert_ne!(encoded(&owners[1].row(&world, &cid).unwrap()), before);
    let named = encoded(&owners[1].row(&world, &cid).unwrap());
    send(&world, &owners[1], "text/plain", bytes, false).ok();
    assert_eq!(encoded(&owners[1].row(&world, &cid).unwrap()), named);
    nothing_is_left(&world);
}

/// What says that it is too long isn't read, or whoever sends it would hear that it was cut off. What turns out to be too long ends there.
#[test]
fn how_long_it_may_be() {
    let world = World::with(|config| (config.blob_limit, config.has_rate_limits) = (20 << 20, true));
    let alice = Owner::new(&world, "alice");
    let most = 20 << 20;
    let mut job = ask(&alice, "video/mp4").coming(Some(most + 1), Incoming::standin(b"", false));
    world.finish(&mut job, Reads::Cached).is(413, "PayloadTooLarge", "request entity too large");
    let endless = Incoming::standin_often(vec![7; 100_000], 1_000_000);
    world.finish(&mut ask(&alice, "video/mp4").coming(None, endless), Reads::Cached).is(413, "PayloadTooLarge", "request entity too large");
    // It isn't as long as its head says, or nothing more comes.
    let cut = |bytes: &[u8]| ask(&alice, "video/mp4").coming(Some(9_000_000), Incoming::standin(bytes, false));
    for bytes in [&b""[..], &film(5_000_000, 1)] {
        world.finish(&mut cut(bytes), Reads::Cached).is(400, "InvalidRequest", "the body ended too early, or came too slowly");
    }
    // Nobody unpacks a file.
    let mut packed = ask(&alice, "video/mp4").header("Content-Encoding", "gzip").coming(Some(9_000_000), Incoming::standin(b"", false));
    world.finish(&mut packed, Reads::Cached).is(413, "PayloadTooLarge", "request entity too large");
    nothing_is_left(&world);
    assert!(files(&world, &alice).is_empty() && staged(&world, &alice) == (0, 0, 0));
    // Each of those that began to come has cost an upload of the day, of which there are 1,000. Then nothing is read any more, and the next account has its own.
    let mut count = 0;
    let refused = loop {
        let reply = world.finish(&mut cut(b"some"), Reads::Cached);
        if reply.status != 400 {
            break reply;
        }
        count += 1;
        assert!(count < 2000, "these cost nothing");
    };
    refused.is(429, "RateLimitExceeded", "Rate Limit Exceeded");
    assert!((994..=996).contains(&count), "{count}");
    nothing_is_left(&world);
    send(&world, &Owner::new(&world, "bob"), "video/mp4", &film(9_000_000, 1), false).ok();
}

#[test]
fn an_account_has_only_so_much() {
    let world = World::with(|config| (config.blob_limit, config.account_blobs) = (20 << 20, Some(25_000_000)));
    let alice = Owner::new(&world, "alice");
    send(&world, &alice, "video/mp4", &film(15_000_000, 1), false).ok();
    let full = "This account's images, videos and other files may take 25 MB here, and this one doesn't fit. Delete posts that have some to make room.";
    // One byte too much, by its head and as it comes. Of the first nothing is read.
    let mut job = ask(&alice, "video/mp4").coming(Some(10_000_001), Incoming::standin(b"", false));
    world.finish(&mut job, Reads::Cached).is(400, "AccountBlobsFull", full);
    let mut job = ask(&alice, "video/mp4").coming(None, Incoming::standin(&film(10_000_001, 2), false));
    world.finish(&mut job, Reads::Cached).is(400, "AccountBlobsFull", full);
    // Two at once see room for one.
    let mut jobs = [3, 4].map(|seed| self::job(&alice, "video/mp4", &film(9_000_000, seed), false));
    for job in &mut jobs {
        assert!(matches!(job.run(&world.server, Reads::Cached), Step::File));
        assert!(job.file(&world.server).is_ok());
    }
    let [one, other] = &mut jobs;
    world.finish(one, Reads::Cached).ok();
    world.finish(other, Reads::Cached).is(400, "AccountBlobsFull", full);
    drop(jobs);
    nothing_is_left(&world);
    assert_eq!((all(&world, &alice), files(&world, &alice).len()), (24_000_000, 2));
    send(&world, &alice, "video/mp4", &film(1_000_000, 5), true).ok();
}

/// Nothing is read of one that there is no room for, by what its head says. Of one that doesn't say how long it is the next 32 MiB have to fit, or as many as it may have.
#[test]
fn it_leaves_room_on_the_disk() {
    let mut world = world();
    let alice = Owner::new(&world, "alice");
    store::standin_free(10_000_000_000);
    // It counts in blocks of 4 KiB.
    let mut with_room = |room: u64| world.restart(|config| (config.blob_limit, config.keep_free) = (40 << 20, 10_000_000_000 - room));
    with_room(8_990_000);
    let mut job = ask(&alice, "video/mp4").coming(Some(9_000_000), Incoming::standin(b"", false));
    world.finish(&mut job, Reads::Cached).is(503, "NotEnoughResources", NO_ROOM);
    drop(job);
    nothing_is_left(&world);
    let mut with_room = |room: u64| world.restart(|config| (config.blob_limit, config.keep_free) = (40 << 20, 10_000_000_000 - room));
    with_room(9_010_000);
    send(&world, &alice, "video/mp4", &film(9_000_000, 1), false).ok();
    // Two at once, and there is room for one. The first says how long it is, and nothing more comes of it.
    let mut first = ask(&alice, "video/mp4").coming(Some(9_000_000), Incoming::standin_stalls(&film(100_000, 2)));
    std::thread::scope(|scope| {
        let holding = scope.spawn(|| {
            store::standin_free(10_000_000_000);
            assert!(matches!(first.run(&world.server, Reads::Cached), Step::File));
            first.file(&world.server).err().unwrap()
        });
        let start = std::time::Instant::now();
        while world.server.files.promised() == 0 && start.elapsed().as_secs() < 10 {
            std::thread::yield_now();
        }
        send(&world, &alice, "video/mp4", &film(9_000_000, 3), false).is(503, "NotEnoughResources", NO_ROOM);
        change(&world, &alice.did, |account| account.epoch += 1);
        assert_eq!(holding.join().unwrap().status, 400);
    });
    drop(first);
    assert_eq!(world.server.files.promised(), 0);
    nothing_is_left(&world);
    let bob = Owner::new(&world, "bob");
    send(&world, &bob, "video/mp4", &film(9_000_000, 3), false).ok();
    for (room, status) in [((32 << 20) - 10_000, 503), ((32 << 20) + 10_000, 200)] {
        world.restart(|config| (config.blob_limit, config.keep_free) = (40 << 20, 10_000_000_000 - room));
        assert_eq!(send(&world, &bob, "video/mp4", &film(35_000_000, 4), true).status, status);
        nothing_is_left(&world);
    }
}

/// One that is all here, but for who reads it.
fn coming(world: &World, owner: &Owner, client: &str, seed: u8) -> (Job, Step) {
    let mut ask = ask(owner, "video/mp4");
    ask.ip = client.into();
    let mut job = ask.coming(Some(9_000_000), Incoming::standin(&film(9_000_000, seed), true));
    let step = job.run(&world.server, Reads::Cached);
    (job, step)
}

/// The places are for uploads alone, so many of them for an account and for a client.
#[test]
fn how_many_there_are_at_once() {
    let world = world();
    let owners: Vec<Owner> = (0..9).map(|i| Owner::new(&world, &format!("owner{i}"))).collect();
    let has_place = |owner: usize, client: &str| match coming(&world, &owners[owner], client, owner as u8) {
        (job, Step::File) => job,
        _ => panic!("it has none"),
    };
    let has_none = |owner: usize, client: &str| assert!(matches!(coming(&world, &owners[owner], client, owner as u8).1, Step::Queue(_)));
    // An account has two.
    let mut jobs = vec![has_place(0, "192.0.2.1"), has_place(0, "192.0.2.2")];
    has_none(0, "192.0.2.3");
    // A client has four.
    jobs.extend([1, 2, 3].map(|owner| has_place(owner, "192.0.2.1")));
    has_none(4, "192.0.2.1");
    jobs.extend([4, 5, 6].map(|owner| has_place(owner, "192.0.2.4")));
    has_none(7, "192.0.2.5");
    assert_eq!((world.server.uploads.count(), world.server.arrivals.count()), (8, 0));
    // One that doesn't say how long it is has some MB in memory by now, and hears at once that it can't stay.
    let start = std::time::Instant::now();
    send(&world, &owners[7], "video/mp4", &film(9_000_000, 7), true).is(503, "NotEnoughResources", NO_ROOM);
    assert!(start.elapsed().as_secs() < 10, "it waited");
    // An import and a small blob go on all the same.
    owners[8].upload(&world, "text/plain", b"hello").ok();
    let mut import = Ask::upload(crate::moving::IMPORT, CAR, b"").bearer(&owners[8].token).coming(Some(40_000_000), Incoming::standin_stalls(b""));
    assert!(matches!(import.run(&world.server, Reads::Cached), Step::Receive));
    drop(import);
    // Each ends, and its place is free again.
    for (at, mut job) in jobs.into_iter().enumerate() {
        world.finish(&mut job, Reads::Cached).ok();
        drop(job);
        assert_eq!(world.server.uploads.count(), 7 - at);
    }
    nothing_is_left(&world);
}

/// So many wait.
#[track_caller]
fn until_waiting(world: &World, count: usize) {
    let start = std::time::Instant::now();
    while world.server.uploads.waiting() != count {
        assert!(start.elapsed().as_secs() < 10, "{} wait", world.server.uploads.waiting());
        std::thread::yield_now();
    }
}

/// An account that sends more at once than it has places for gets all of them in, one behind the other.
#[test]
fn who_finds_no_place_waits() {
    let world = world();
    let alice = Owner::new(&world, "alice");
    let (mut first, step) = coming(&world, &alice, "192.0.2.1", 0);
    let (mut second, other) = coming(&world, &alice, "192.0.2.1", 1);
    assert!(matches!((step, other), (Step::File, Step::File)));
    std::thread::scope(|scope| {
        let others: Vec<_> = (2..8).map(|seed| {
            let mut job = coming(&world, &alice, "192.0.2.1", seed).0;
            let waits = scope.spawn({
                let world = &world;
                move || world.finish(&mut job, Reads::Cached)
            });
            until_waiting(&world, seed as usize - 1);
            waits
        }).collect();
        // Nothing of them is here.
        assert_eq!(world.server.uploads.count(), 2);
        nothing_passes(&world);
        for job in [&mut first, &mut second] {
            assert!(job.file(&world.server).is_ok());
            world.finish(job, Reads::Cached).ok();
        }
        // These aren't dropped yet, but an answer gives the place back.
        others.into_iter().for_each(|one| drop(one.join().unwrap().ok()));
    });
    assert_eq!((files(&world, &alice).len(), world.server.uploads.waiting()), (8, 0));
    drop((first, second));
    nothing_is_left(&world);
}

/// Nothing has been written of any that is on its way.
fn nothing_passes(world: &World) {
    assert_eq!(std::fs::read_dir(world.server.config.blobs.join("passing")).map_or(0, |files| files.count()), 0);
}

/// What happens to an account meanwhile holds for those that wait too, and they hear of it at once.
#[test]
fn what_happens_while_one_waits() {
    const REVOKED: (u16, &str, &str) = (400, "ExpiredToken", "Token has been revoked");
    let world = world();
    let alice = Owner::new(&world, "alice");
    let account = world.server.store.account(&alice.did).unwrap();
    let mobile = world.ask(&Ask::post("com.atproto.server.createAppPassword", r#"{"name":"mobile"}"#).bearer(&alice.token)).ok().at("password");
    let signed = world.ask(&Ask::post("com.atproto.server.createSession", &format!(r#"{{"identifier":"{}","password":"{mobile}"}}"#, alice.did))).ok().at("accessJwt");
    let places = [coming(&world, &alice, "192.0.2.1", 0), coming(&world, &alice, "192.0.2.1", 1)].map(|one| one.0);
    let with = |token: &str, seed: u8| Ask::upload(UPLOAD, "video/mp4", b"").bearer(token).coming(Some(9_000_000), Incoming::standin(&film(9_000_000, seed), true));
    std::thread::scope(|scope| {
        let mut count = 0;
        let mut waits = |mut job: Job| {
            let one = scope.spawn({
                let world = &world;
                move || world.finish(&mut job, Reads::Cached)
            });
            count += 1;
            until_waiting(&world, count);
            one
        };
        let (of_app, own, gone, late) = (with(&signed, 2), with(&alice.token, 3), with(&alice.token, 4), with(&alice.token, 5));
        let (line, ticket) = (gone.line().unwrap(), std::cell::Cell::new(0));
        let mut late = late;
        ticket.set(late.queues(&world.server.uploads).0);
        let (of_app, own, gone, late) = (waits(of_app), waits(own), waits(gone), waits(late));
        // Whoever sends one goes.
        line.standin_break();
        gone.join().unwrap().is(400, "InvalidRequest", "the body ended too early, or came too slowly");
        until_waiting(&world, 3);
        // The time of one is over.
        world.server.uploads.give_up(ticket.get());
        late.join().unwrap().is(503, "NotEnoughResources", NO_ROOM);
        // An app password ends, and nobody else notices.
        world.ask(&Ask::post("com.atproto.server.revokeAppPassword", r#"{"name":"mobile"}"#).bearer(&alice.token)).ok();
        let (status, name, message) = REVOKED;
        of_app.join().unwrap().is(status, name, message);
        until_waiting(&world, 1);
        // However often it has to look, it goes back to where it stood.
        for _ in 0..50 {
            world.server.uploads.look_again(account);
            until_waiting(&world, 1);
        }
        assert!(!own.is_finished());
        // Then the account's own.
        world.ask(&Ask::post("com.atproto.admin.updateAccountPassword", &format!(r#"{{"did":"{}","password":"another one"}}"#, alice.did)).admin()).ok();
        own.join().unwrap().is(status, name, message);
    });
    assert_eq!((world.server.uploads.waiting(), world.server.uploads.count()), (0, 2));
    drop(places);
    nothing_is_left(&world);
    assert!(files(&world, &alice).is_empty());
}

/// Who hears that there is no place has none of the day's uploads less, however often that is, and who has waited has one less, however often it had to look.
#[test]
fn a_refusal_costs_nothing() {
    let world = World::with(|config| (config.blob_limit, config.has_rate_limits) = (20 << 20, true));
    let alice = Owner::new(&world, "alice");
    let places = [coming(&world, &alice, "192.0.2.1", 0), coming(&world, &alice, "192.0.2.1", 1)].map(|one| one.0);
    for number in 0..1100 {
        let mut ask = ask(&alice, "video/mp4");
        ask.ip = format!("192.0.{}.{}", 3 + number / 200, 1 + number % 200);
        let mut job = ask.coming(Some(9_000_000), Incoming::standin_stalls(b""));
        assert!(matches!(job.run(&world.server, Reads::Cached), Step::Queue(_)));
        world.refused(&mut job).is(503, "NotEnoughResources", NO_ROOM);
    }
    let account = world.server.store.account(&alice.did).unwrap();
    let (mut job, step) = coming(&world, &alice, "192.0.2.1", 2);
    assert!(matches!(step, Step::Queue(_)));
    let reply = std::thread::scope(|scope| {
        let waits = scope.spawn(|| world.finish(&mut job, Reads::Cached));
        for _ in 0..50 {
            until_waiting(&world, 1);
            world.server.uploads.look_again(account);
        }
        drop(places);
        waits.join().unwrap()
    });
    // Three have come, of a thousand.
    assert_eq!(reply.headers.get("ratelimit-remaining"), Some("997"));
    reply.ok();
}

/// A token is good for as long as it takes that began with it, and that is so while it waits too.
#[test]
fn a_token_that_ends_while_it_waits() {
    let world = world();
    let alice = Owner::new(&world, "alice");
    let places = [coming(&world, &alice, "192.0.2.1", 0), coming(&world, &alice, "192.0.2.1", 1)].map(|one| one.0);
    let token = crate::moving::large::session(&world, &alice.did, 2);
    let mut job = Ask::upload(UPLOAD, "video/mp4", b"").bearer(&token).coming(Some(9_000_000), Incoming::standin(&film(9_000_000, 2), true));
    std::thread::scope(|scope| {
        let waits = scope.spawn(|| world.finish(&mut job, Reads::Cached));
        until_waiting(&world, 1);
        std::thread::sleep(std::time::Duration::from_millis(3100));
        world.ask(&Ask::upload(UPLOAD, "text/plain", b"late").bearer(&token)).is(400, "ExpiredToken", "Token has expired");
        drop(places);
        waits.join().unwrap().ok();
    });
    nothing_is_left(&world);
}

/// Whoever has got a new password meanwhile, or lost the app password, hears so at once, and nothing of it stays.
#[test]
fn a_new_password_ends_it() {
    let world = world();
    let alice = Owner::new(&world, "alice");
    let mut job = ask(&alice, "video/mp4").coming(Some(9_000_000), Incoming::standin_stalls(&film(200_000, 1)));
    assert!(matches!(job.run(&world.server, Reads::Cached), Step::File));
    change(&world, &alice.did, |account| account.epoch += 1);
    let Err(fault) = job.file(&world.server) else { panic!("it goes on") };
    let Step::Answer(response) = job.give_up(&world.server, fault) else { panic!("something else") };
    reply(response).is(400, "ExpiredToken", "Token has been revoked");
    drop(job);
    nothing_is_left(&world);
    assert!(files(&world, &alice).is_empty());
}

#[test]
fn a_file_without_a_row_goes() {
    let world = world();
    let alice = Owner::new(&world, "alice");
    let bytes = film(9_000_000, 1);
    world.server.store.standin_conflicts(1000);
    let refused = send(&world, &alice, "video/mp4", &bytes, false);
    world.server.store.standin_conflicts(0);
    assert_eq!(refused.status, 503);
    nothing_is_left(&world);
    assert!(files(&world, &alice).is_empty() && alice.row(&world, &cid_of(&bytes)).is_none());
    // The account goes while its file is there and has no row yet.
    let mut job = job(&alice, "video/mp4", &bytes, false);
    assert!(matches!(job.run(&world.server, Reads::Cached), Step::File) && job.file(&world.server).is_ok());
    assert!(matches!(job.run(&world.server, Reads::Cached), Step::Keep) && job.keep(&world.server));
    assert_eq!(files(&world, &alice), [cid_of(&bytes).to_text()]);
    alice.take_down(&world);
    world.finish(&mut job, Reads::Cached).is(401, "AccountTakedown", "Account has been taken down");
    drop(job);
    nothing_is_left(&world);
    assert!(files(&world, &alice).is_empty());
}

/// What a process leaves that ends in the middle goes at the start of the next one.
#[test]
fn a_process_that_ends_in_the_middle() {
    let mut world = world();
    let alice = Owner::new(&world, "alice");
    let bytes = film(9_000_000, 1);
    let mut jobs = [true, false].map(|has_name| {
        let mut job = job(&alice, "video/mp4", &bytes, false);
        assert!(matches!(job.run(&world.server, Reads::Cached), Step::File) && job.file(&world.server).is_ok());
        assert!(matches!(job.run(&world.server, Reads::Cached), Step::Keep));
        assert!(!has_name || job.keep(&world.server));
        job
    });
    let passing = world.server.config.blobs.join("passing");
    assert_eq!((files(&world, &alice).len(), std::fs::read_dir(&passing).unwrap().count()), (1, 1));
    // As if nobody had the time to drop them.
    std::mem::forget(std::mem::replace(&mut jobs[0], job(&alice, "a/b", b"", false)));
    std::mem::forget(std::mem::replace(&mut jobs[1], job(&alice, "a/b", b"", false)));
    drop(jobs);
    world.restart(|config| config.blob_limit = 20 << 20);
    let start = std::time::Instant::now();
    while world.server.files.is_sweeping() {
        assert!(start.elapsed().as_secs() < 10);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    nothing_is_left(&world);
    assert!(files(&world, &alice).is_empty());
    send(&world, &alice, "video/mp4", &bytes, false).ok();
    assert_eq!(files(&world, &alice).len(), 1);
}

/// Whatever the beginning says is what the whole file says, for beginnings of every length. And it says it as soon as nothing that comes later can matter.
#[test]
fn what_a_beginning_says() {
    let entry = |name: &[u8], size: usize, flags: u8| {
        let mut entry = b"PK\x03\x04".to_vec();
        entry.resize(18, 0);
        entry[6] = flags;
        entry.extend_from_slice(&(if flags == 0 { size as u32 } else { 0 }).to_le_bytes());
        entry.extend_from_slice(&(size as u32).to_le_bytes());
        entry.extend_from_slice(&[name.len() as u8, 0, 0, 0]);
        entry.extend_from_slice(name);
        entry.resize(entry.len() + size, b'A');
        if flags != 0 {
            entry.extend_from_slice(b"PK\x07\x08\0\0\0\0");
            entry.extend_from_slice(&[(size as u32).to_le_bytes(), (size as u32).to_le_bytes()].concat());
        }
        entry
    };
    let tag = |size: usize| [&b"ID3\x04\0\0"[..], &[21, 14, 7, 0].map(|bits| (size >> bits) as u8 & 0x7f), &vec![0; size]].concat();
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89".to_vec();
    let chunk = |kind: &[u8; 4], size: usize| [&(size as u32).to_be_bytes()[..], kind, &vec![0; size + 4]].concat();
    let mut whole: Vec<Vec<u8>> = include_str!("samples.txt").lines().map(|line| encoding::base64_decode(line.split_once(' ').unwrap().1).unwrap()).collect();
    whole.extend([
        [entry(b"a", 3000, 0), entry(b"b", 60_000, 0), entry(b"META-INF/MANIFEST.MF", 0, 0)].concat(),
        [entry(b"a", 3000, 8), entry(b"b", 60_000, 8), entry(b"META-INF/MANIFEST.MF", 0, 0)].concat(),
        [entry(b"xl/a.xml", 0, 0), entry(b"mimetype", 40_000, 8), entry(b"b", 1, 0)].concat(),
        [tag(50_000), tag(20_000), b"\xff\xfb\x90\0".to_vec()].concat(),
        [tag(50_000), png.clone(), chunk(b"tEXt", 40_000), chunk(b"acTL", 8)].concat(),
        [&b"\xef\xbb\xbf"[..], &tag(100), b"%PDF"].concat(),
        [png.clone(), chunk(b"tEXt", 40_000), chunk(b"tEXt", 40_000), chunk(b"IDAT", 8)].concat(),
        [&b"II*\0\x40\x9c\0\0"[..], &vec![1; 40_000 - 8], &[2, 0, 1, 1], &[0; 10], &50706u16.to_le_bytes(), &[0; 10]].concat(),
        [&b"\x1a\x45\xdf\xa3\x01\0\0\0\0\0\x9c\x60\x42\x86\x50\x00"[..], &vec![0; 0x1000], b"\x42\x82\x84webm"].concat(),
        [&b"\x30\x26\xb2\x75\x8e\x66\xcf\x11\xa6\xd9"[..], &[0; 20], &[7; 16], &40_024u64.to_le_bytes(), &vec![0; 40_000], b"\x91\x07\xdc\xb7\xb7\xa9\xcf\x11\x8e\xe6\x00\xc0\x0c\x20\x53\x65", &[0; 8]].concat(),
    ]);
    let (mut said, mut kinds) = (0, std::collections::BTreeSet::new());
    for file in &mut whole {
        // Behind each comes much that can't be anything, or something that could be.
        for rest in [vec![b'A'; 30_000], b"PK\x07\x08\0\0\0\0\x03\0\0\0\x03\0\0\0".repeat(2000)] {
            let file = [&file[..], &rest].concat();
            let right = sniff(&file);
            kinds.extend(right);
            let step = (file.len() / 600).max(1);
            for length in (0..file.len()).step_by(step) {
                if let Some(found) = sniff_start(&file[..length]) {
                    assert_eq!(found, right, "{length} bytes of {}", file.len());
                    said += 1;
                }
            }
            assert!(sniff_start(&file).is_none_or(|found| found == right));
        }
    }
    assert!(kinds.len() > 100 && said > 50_000, "{} kinds, {said}", kinds.len());
    for start in [film(1 << 20, 1), [&b"\x1a\x45\xdf\xa3\x84\x42\x82\x84webm"[..], &vec![0; 20_000]].concat(), [&png[..], &chunk(b"IDAT", 20_000)].concat(), [&b"\xff\xd8\xff\xe0"[..], &vec![0; 20_000]].concat()] {
        assert!(matches!(sniff_start(&start), Some(Some(_))));
    }
    // Nobody looks at more than this.
    let deepest = [tag((16 << 20) - 10), entry(b"a", 1 << 20, 0).repeat(15), entry(b"b", 990_000, 0), entry(b"c", 1 << 20, 0).repeat(3), vec![b'A'; 100_000]].concat();
    let deepest = [&deepest[..], &vec![b'A'; server::DEEPEST_SIGN.saturating_sub(deepest.len())]].concat();
    assert_eq!(sniff_start(&deepest[..server::DEEPEST_SIGN]), Some(sniff(&deepest)));
}

/// One whose first megabyte doesn't say what it is
#[test]
fn a_type_that_is_far_behind() {
    let world = world();
    let alice = Owner::new(&world, "alice");
    let size = 5_000_000usize;
    let tag = [&b"ID3\x04\0\0"[..], &[21, 14, 7, 0].map(|bits| (size >> bits) as u8 & 0x7f), &vec![0; size]].concat();
    for (end, mime) in [(&b"\xff\xfb\x90\0"[..], "audio/mpeg"), (b"fLaC", "audio/flac"), (b"what", "x-any/thing")] {
        let bytes = [&tag[..], end, &vec![0; 5_000_000]].concat();
        assert!(sniff_start(&bytes[..1 << 20]).is_none());
        assert_eq!(send(&world, &alice, "x-any/thing", &bytes, false).ok().at("blob/mimeType"), mime);
    }
    nothing_is_left(&world);
}

