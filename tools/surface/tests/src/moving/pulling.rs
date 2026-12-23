//! An account that this server fetches from another one: who may have that, what comes, what is asked for and how often, and what ends it.

use super::*;
use crate::accounts::sessions::{app_password, sign_in};
use crate::requests::{Sent, Site};
use http::{Body, Response};
use server::pull::{START, SHOW, STOP, Task, step};
use server::{Failure, Pull, Step};
use std::cell::RefCell;

const OLD: &str = "https://old.zz";
const MINUTE: u64 = 60_000;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;

/// An account here that lives at `OLD` still, with these records there, and with the blobs whose bytes are in `there`.
struct Moving {
    alice: Mover,
    theirs: Elsewhere,
}

fn names_home(world: &World, alice: &Mover, home: &str) {
    let mut net = world.net.lock().unwrap();
    let Some(Ok((_, body))) = net.pages.get_mut(&alice.stranger.url()) else { panic!() };
    let start = body.split(r#","service""#).next().unwrap().trim_end_matches('}').to_string();
    let service = if home.is_empty() { String::new() } else { format!(r##","service":[{{"id":"#atproto_pds","type":"AtprotoPersonalDataServer","serviceEndpoint":"{home}"}}]"##) };
    *body = format!("{start}{}{service}}}", if start.ends_with(']') { "" } else { "}" });
}

fn repo_url(did: &str) -> String {
    format!("{OLD}/xrpc/com.atproto.sync.getRepo?did={did}")
}

fn blob_url(did: &str, cid: &Cid) -> String {
    format!("{OLD}/xrpc/com.atproto.sync.getBlob?did={did}&cid={}", cid.to_text())
}

impl Moving {
    fn new(world: &World, name: &str, records: &Records, there: &[&[u8]]) -> Moving {
        let alice = Mover::new(world, name);
        names_home(world, &alice, OLD);
        let theirs = Elsewhere::with(&alice.did, records);
        let mut net = world.net.lock().unwrap();
        net.files.insert(repo_url(&alice.did), theirs.file());
        for bytes in there {
            let url = blob_url(&alice.did, &blob_cid(bytes));
            net.mimes.insert(url.clone(), "image/png".into());
            net.files.insert(url, bytes.to_vec());
        }
        drop(net);
        Moving { alice, theirs }
    }

    fn post(&self, world: &World, method: &str) -> Reply {
        world.ask(&Ask::poke(method).bearer(&self.alice.token))
    }

    fn how(&self, world: &World) -> Reply {
        self.alice.get(world, SHOW, "").ok()
    }

    fn row(&self, world: &World) -> Pull {
        Pull::read(&row(world, self.alice.number, b"i/p").unwrap()).unwrap()
    }

    /// Nothing is left of it but how it ended.
    fn is_over(&self, world: &World) {
        assert_eq!((rows(world, self.alice.number, "i/g/").len(), rows(world, 0, "c/p/").len()), (0, 0));
    }

    fn has_all(&self, world: &World) {
        assert!(self.alice.head(world).data == self.theirs.head.unwrap().data);
    }
}

/// Pictures, each with a record of its own, and some notes
fn pictures(count: usize) -> (Records, Vec<Vec<u8>>) {
    let blobs: Vec<Vec<u8>> = (0..count).map(|i| format!("picture {i}").into_bytes()).collect();
    let mut records = notes(0..20);
    records.extend(blobs.iter().enumerate().map(|(i, bytes)| (format!("{NOTE}/p{i:05}"), picture(&[blob_cid(bytes)], None))));
    (records, blobs)
}

fn slices(all: &[Vec<u8>]) -> Vec<&[u8]> {
    all.iter().map(Vec::as_slice).collect()
}

/// The others are still there after a restart of ours.
fn restart(world: &mut World, change: impl FnOnce(&mut server::Config)) {
    let net = std::mem::take(&mut *world.net.lock().unwrap());
    world.restart(change);
    *world.net.lock().unwrap() = net;
}

/// What the thread and the driver do, by a clock of its own.
struct Clock<'a> {
    world: &'a World,
    now: u64,
}

impl<'a> Clock<'a> {
    fn new(world: &'a World) -> Clock<'a> {
        Clock { world, now: 1_000_000 }
    }

    /// One look: what is begun, and how long there is nothing more to do.
    fn look(&self) -> (Vec<Task>, u64) {
        let begun = RefCell::new(Vec::new());
        let rest = step(&self.world.server, self.now, &|task| begun.borrow_mut().push(task));
        (begun.into_inner(), rest)
    }

    fn finish(&self, task: Task) -> Reply {
        let reply = self.world.finish(&mut task.job(), Reads::Cached);
        self.back(task, reply)
    }

    fn back(&self, task: Task, reply: Reply) -> Reply {
        self.world.server.pulls.back(task, Response::new(reply.status, Body::Bytes(reply.body.clone())));
        reply
    }

    /// Goes on until nothing is under way, however long that takes. Gives the most that were at once.
    fn go_on(&mut self) -> usize {
        self.go_on_until(u64::MAX)
    }

    fn go_on_until(&mut self, end: u64) -> usize {
        let mut most = 0;
        for looks in 0.. {
            assert!(looks < 20_000, "there is no end to it");
            let (tasks, rest) = self.look();
            most = most.max(tasks.len());
            if tasks.is_empty() {
                if rows(self.world, 0, "c/p/").is_empty() || self.now >= end {
                    return most;
                }
                self.now += rest;
            }
            for task in tasks {
                self.finish(task);
            }
        }
        unreachable!()
    }
}

fn asked(world: &World) -> Vec<String> {
    std::mem::take(&mut world.net.lock().unwrap().asked)
}

#[test]
fn an_account_is_fetched() {
    let world = World::new();
    let (records, blobs) = pictures(20);
    // One of them is here already, and the other server lacks one, and has another one under a wrong name.
    let moving = Moving::new(&world, "alice", &records, &slices(&blobs[..18]));
    world.net.lock().unwrap().files.insert(blob_url(&moving.alice.did, &blob_cid(&blobs[18])), b"something else".to_vec());
    world.net.lock().unwrap().pages.insert(blob_url(&moving.alice.did, &blob_cid(&blobs[19])), Ok((400, r#"{"error":"BlobNotFound","message":"Blob not found"}"#.into())));
    world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "image/png", &blobs[0]).bearer(&moving.alice.token)).ok();
    assert_eq!(moving.how(&world).text(), r#"{"state":"none"}"#);
    asked(&world);

    let begun = moving.post(&world, START).ok();
    assert_eq!(["state", "step", "source"].map(|name| begun.at(name)), ["running", "repository", OLD]);
    assert_eq!((begun.at("repository/isHere"), begun.at("blobs/fetched")), ("false".into(), "0".into()));
    // Whoever asks again hears of the same one.
    assert_eq!(moving.post(&world, START).ok().at("startedAt"), begun.at("startedAt"));
    let mut clock = Clock::new(&world);
    let (tasks, _) = clock.look();
    assert!(tasks.len() == 1 && !tasks[0].is_blob() && clock.look().0.is_empty());
    clock.finish(tasks.into_iter().next().unwrap());
    moving.has_all(&world);
    assert_eq!(asked(&world), [format!("GET {}", moving.alice.stranger.url()), format!("GET {}", moving.alice.stranger.url()), format!("GET {}", repo_url(&moving.alice.did))]);
    let (tasks, _) = clock.look();
    assert_eq!((tasks.len(), moving.how(&world).at("step"), moving.how(&world).at("repository/isHere")), (8, "blobs".into(), "true".into()));
    for task in tasks {
        clock.finish(task);
    }
    assert!(clock.go_on() <= 8);

    let end = moving.how(&world);
    assert_eq!(["state", "problem", "blobs/fetched", "blobs/missing"].map(|name| end.at(name)), ["done", "The server that has the account doesn't have 2 of the blobs, or doesn't give them", "17", "2"]);
    let bytes: usize = blobs[1..18].iter().map(Vec::len).sum();
    assert_eq!(end.at("blobs/fetchedBytes"), bytes.to_string());
    assert!(end.has("endedAt") && !end.has("nextTryAt"));
    moving.is_over(&world);
    // Each was asked for once.
    let mut wanted: Vec<String> = blobs[1..].iter().map(|bytes| format!("GET {}", blob_url(&moving.alice.did, &blob_cid(bytes)))).collect();
    wanted.sort();
    assert_eq!(asked(&world), wanted);
    for bytes in &blobs[..18] {
        let cid = blob_cid(bytes);
        let blob = server::Blob::read(&row(&world, moving.alice.number, format!("f/{}", cid.to_text()).as_bytes()).unwrap()).unwrap();
        assert_eq!((blob.mime.as_str(), blob.size, blob.is_temporary), ("image/png", bytes.len() as u64, false));
        assert!(world.server.files.open(moving.alice.number, &cid).is_ok());
    }
    let status = moving.alice.get(&world, STATUS, "").ok();
    assert_eq!((status.at("indexedRecords"), status.at("expectedBlobs"), status.at("importedBlobs"), status.at("activated")), ("40".into(), "20".into(), "18".into(), "false".into()));
    moving.alice.signed(&world);
}

#[test]
fn who_is_fetched_and_from_where() {
    let world = World::new();
    let moving = Moving::new(&world, "alice", &notes(0..3), &[]);
    let start = |world: &World| moving.post(world, START);
    // Only the account's own password will do.
    world.ask(&Ask::poke(START)).is(401, "AuthMissing", "Authentication Required");
    app_password(&world, &moving.alice.did, "phone", "phone-pass", true);
    let session = world.ask(&sign_in(&moving.alice.did, "phone-pass")).ok().at("accessJwt");
    for method in [START, STOP, SHOW] {
        let ask = if method == SHOW { Ask::get(method, "") } else { Ask::poke(method) };
        world.ask(&ask.bearer(&session)).is(400, "InvalidToken", "Bad token scope");
    }
    let nowhere = "The account's DID document can't be read, or names no server that has the account";
    for home in ["", "http://old.zz", "https://127.0.0.1", "https://old", "https://a@old.zz", "https://old.zz/path", "https://localhost", "https://old.zz?x"] {
        names_home(&world, &moving.alice, home);
        start(&world).is(400, "SourceUnknown", nowhere);
    }
    for home in ["https://pds.test"] {
        names_home(&world, &moving.alice, home);
        start(&world).is(400, "SourceIsHere", "The account's DID document names this server already, so nobody knows where else its data is");
    }
    names_home(&world, &moving.alice, OLD);
    world.net.lock().unwrap().fails_from = Some(0);
    start(&world).is(400, "SourceUnknown", nowhere);
    world.net.lock().unwrap().fails_from = None;
    let in_use = "This account is in use here, so its repository isn't fetched from anywhere else";
    crate::accounts::steps::change(&world, &moving.alice.did, |account| account.deactivated = None);
    start(&world).is(400, "AccountActive", in_use);
    crate::accounts::steps::change(&world, &moving.alice.did, |account| account.deactivated = Some(1));
    assert!(rows(&world, moving.alice.number, "i/").is_empty() && Clock::new(&world).look().0.is_empty());
    moving.post(&world, STOP).ok();

    // It goes by what the document says when the repository is fetched, too.
    start(&world).ok();
    names_home(&world, &moving.alice, "https://pds.test");
    let mut clock = Clock::new(&world);
    clock.go_on();
    let end = moving.how(&world);
    assert_eq!((end.at("state"), end.at("problem")), ("failed".into(), "The account's DID document names this server already, so nobody knows where else its data is".into()));
    // And an account that is activated in between keeps what it has.
    names_home(&world, &moving.alice, OLD);
    start(&world).ok();
    crate::accounts::steps::change(&world, &moving.alice.did, |account| account.deactivated = None);
    clock.go_on();
    assert_eq!(moving.how(&world).at("problem"), in_use);
    moving.is_over(&world);
    assert_eq!(moving.alice.get(&world, STATUS, "").ok().at("indexedRecords"), "0");
}

/// Nobody has it who hasn't said so in the settings.
#[test]
fn a_setting_has_to_be_on() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    for is_on in [false, true] {
        let site = Site::of(World::over(world.server.store.standin_copy(), |config| config.has_pulls = is_on));
        for (method, verb) in [(START, http::Method::Post), (STOP, http::Method::Post), (SHOW, http::Method::Get)] {
            let reply = site.answer(&Sent::new(verb, &format!("/xrpc/{method}")).header("Authorization", &format!("Bearer {}", alice.token)));
            assert_eq!(reply.status == 501 && reply.at("error") == "MethodNotImplemented", !is_on, "{}", reply.text());
        }
    }
}

/// The process ends at any moment, and the next one goes on: with all of the repository, or with the blobs that aren't here. What it says at the end is as if there had been one process, though it
/// writes down only now and then how far it is.
#[test]
fn it_goes_on_after_a_restart() {
    let (records, mut blobs) = pictures(40);
    blobs.sort_by_key(|bytes| blob_cid(bytes).to_text());
    for steps in 0..8 {
        let mut world = World::new();
        let moving = Moving::new(&world, "alice", &records, &slices(&blobs));
        let missing = [4, 11, 12, 39].map(|i: usize| blob_url(&moving.alice.did, &blob_cid(&blobs[i])));
        for url in &missing {
            let mut net = world.net.lock().unwrap();
            net.files.remove(url);
            net.pages.insert(url.clone(), Ok((400, r#"{"error":"BlobNotFound","message":"Blob not found"}"#.into())));
        }
        moving.post(&world, START).ok();
        let mut clock = Clock::new(&world);
        for number in 0..steps {
            // Some of what is under way is lost.
            for (i, task) in clock.look().0.into_iter().enumerate() {
                if i % 3 != number % 3 || !task.is_blob() {
                    clock.finish(task);
                }
            }
            clock.now += 3000;
        }
        asked(&world);
        restart(&mut world, |_| ());
        let mut clock = Clock::new(&world);
        clock.go_on();
        let again = asked(&world);
        assert_eq!(again.iter().any(|url| url.contains("getRepo")), steps == 0, "{steps}");
        moving.has_all(&world);
        let end = moving.how(&world);
        let bytes: usize = blobs.iter().enumerate().filter(|(i, _)| ![4, 11, 12, 39].contains(i)).map(|(_, bytes)| bytes.len()).sum();
        let said = ["state", "blobs/fetched", "blobs/fetchedBytes", "blobs/missing"].map(|name| end.at(name));
        assert_eq!(said, ["done", "36", &bytes.to_string(), "4"], "{steps}: {}", end.text());
        assert_eq!(moving.alice.get(&world, STATUS, "").ok().at("importedBlobs"), "36");
        moving.is_over(&world);
    }
}

/// How it ends if its owner says so, or gets a new password, or if the account goes: at once, also for what is under way.
#[test]
fn who_ends_it() {
    let (records, blobs) = pictures(30);
    for how in ["stop", "password", "takedown", "delete"] {
        for is_at_blobs in [false, true] {
            let world = World::new();
            let moving = Moving::new(&world, "alice", &records, &slices(&blobs));
            moving.post(&world, START).ok();
            let mut clock = Clock::new(&world);
            let mut tasks = clock.look().0;
            if is_at_blobs {
                clock.finish(tasks.pop().unwrap());
                tasks = clock.look().0;
            }
            match how {
                "stop" => assert_eq!(moving.post(&world, STOP).ok().at("state"), "stopped"),
                "password" => crate::accounts::steps::change(&world, &moving.alice.did, |account| account.epoch += 1),
                "takedown" => drop(world.ask(&order(&moving.alice.did, DOWN)).ok()),
                _ => {
                    let batch = Batch { expect: Vec::new(), accounts: Vec::new(), commits: Vec::new(), meta: Vec::new(), deletions: vec![moving.alice.number], events: Vec::new() };
                    assert!(world.server.store.submit(batch).is_ok());
                }
            }
            let state = if how == "delete" { None } else { Some(moving.alice.state(&world)) };
            for task in tasks {
                let reply = clock.finish(task);
                assert_ne!(reply.status, 200, "{how}: {}", reply.text());
            }
            if let Some(state) = state {
                let now = moving.alice.state(&world);
                assert!((now.0, now.1, now.3) == (state.0, state.1, state.3), "{how}");
            }
            clock.go_on();
            assert!(clock.look().0.is_empty() && rows(&world, 0, "c/p/").is_empty(), "{how} {is_at_blobs}");
            if how != "delete" {
                assert_eq!(moving.row(&world).end.as_deref(), Some("stopped"), "{how}");
                moving.is_over(&world);
            }
        }
    }
}

/// Whoever stops it may do that while others of its blobs are on their way, and in the moment before the thread writes down how far it is.
#[test]
fn a_stop_in_the_middle() {
    let (records, blobs) = pictures(30);
    let world = World::new();
    let moving = Moving::new(&world, "alice", &records, &slices(&blobs));
    moving.post(&world, START).ok();
    let mut clock = Clock::new(&world);
    clock.look().0.into_iter().for_each(|task| drop(clock.finish(task)));
    // Those that have an end make room for others, but not any more.
    let mut tasks = clock.look().0;
    assert_eq!(tasks.len(), 8);
    clock.finish(tasks.remove(0));
    moving.post(&world, STOP).ok();
    assert!(clock.look().0.is_empty());
    tasks.into_iter().for_each(|task| drop(clock.finish(task)));
    assert!(clock.look().0.is_empty());

    // The row says that it is over, and the thread hasn't heard of that yet.
    moving.post(&world, START).ok();
    let begun = clock.look().0;
    assert_eq!(begun.len(), 1);
    begun.into_iter().for_each(|task| drop(clock.finish(task)));
    let tasks = clock.look().0;
    let stopped = Pull { end: Some("stopped".into()), ended: Some(now_ms()), ..moving.row(&world) };
    put(&world, moving.alice.number, vec![(b"i/p".to_vec(), Some(stopped.write()))]);
    clock.finish(tasks.into_iter().next().unwrap());
    clock.now += 10_000;
    clock.look();
    assert!(moving.row(&world) == stopped);
}

/// Between the look for the next blobs and the question for one of them it may have come from elsewhere, or no record names it any more. Then nobody is asked.
#[test]
fn blobs_that_nobody_needs_any_more() {
    let (records, mut blobs) = pictures(20);
    blobs.sort_by_key(|bytes| blob_cid(bytes).to_text());
    let world = World::new();
    let moving = Moving::new(&world, "alice", &records, &slices(&blobs));
    moving.post(&world, START).ok();
    let mut clock = Clock::new(&world);
    clock.look().0.into_iter().for_each(|task| drop(clock.finish(task)));
    let tasks = clock.look().0;
    world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "image/png", &blobs[0]).bearer(&moving.alice.token)).ok();
    // Another repository of hers lacks the record of the second one.
    let gone = picture(&[blob_cid(&blobs[1])], None);
    let left: Records = records.iter().filter(|(_, record)| **record != gone).map(|(key, record)| (key.clone(), record.clone())).collect();
    assert_eq!(left.len(), records.len() - 1);
    done(moving.alice.import(&world, &Elsewhere::with(&moving.alice.did, &left).file()));
    asked(&world);
    tasks.into_iter().for_each(|task| drop(clock.finish(task)));
    clock.go_on();
    let mut wanted: Vec<String> = blobs[2..].iter().map(|bytes| format!("GET {}", blob_url(&moving.alice.did, &blob_cid(bytes)))).collect();
    wanted.sort();
    let mut found = asked(&world);
    found.sort();
    assert_eq!(found, wanted);
    let end = moving.how(&world);
    assert_eq!((end.at("state"), end.has("problem"), end.at("blobs/missing")), ("done".into(), false, "0".into()), "{}", end.text());
}

/// The account moves on, from the server that it had to another one, before this one has fetched its repository.
#[test]
fn an_account_that_moves_meanwhile() {
    let next = "https://next.zz";
    let world = World::new();
    let (records, blobs) = pictures(3);
    let moving = Moving::new(&world, "alice", &records, &slices(&blobs));
    moving.post(&world, START).ok();
    names_home(&world, &moving.alice, next);
    {
        let mut net = world.net.lock().unwrap();
        let files = std::mem::take(&mut net.files);
        net.files = files.into_iter().map(|(url, bytes)| (url.replace(OLD, next), bytes)).collect();
    }
    let mut clock = Clock::new(&world);
    clock.go_on();
    let end = moving.how(&world);
    assert_eq!((end.at("state"), end.at("source"), end.at("blobs/fetched")), ("done".into(), next.into(), "3".into()), "{}", end.text());
}

/// So much in a day, and then it goes on by itself on the next. And how far it was the row says every five seconds.
#[test]
fn as_much_as_a_day_has() {
    let (records, blobs) = pictures(40);
    for (asked_today, bytes_today, comes) in [(199_990, 0, 10), (0, 20_000_000_000 - 1, 8), (0, 0, 40)] {
        for is_new_day in [false, true] {
            let mut world = World::new();
            let moving = Moving::new(&world, "alice", &records, &slices(&blobs));
            moving.post(&world, START).ok();
            let mut clock = Clock::new(&world);
            clock.look().0.into_iter().for_each(|task| drop(clock.finish(task)));
            clock.now += 6000;
            clock.look();
            let day = now_ms() - if is_new_day { DAY } else { DAY - HOUR };
            let row = Pull { asked: asked_today, day_bytes: bytes_today, day, ..moving.row(&world) };
            put(&world, moving.alice.number, vec![(b"i/p".to_vec(), Some(row.write()))]);
            restart(&mut world, |_| ());
            let mut clock = Clock::new(&world);
            let end = clock.now + 30 * MINUTE;
            clock.go_on_until(end);
            let now = moving.how(&world);
            let comes = if is_new_day { 40 } else { comes };
            assert_eq!((now.at("state"), now.at("blobs/fetched")), (if comes == 40 { "done" } else { "running" }.into(), comes.to_string()), "{asked_today} {bytes_today} {is_new_day}: {}", now.text());
            if comes < 40 {
                assert_eq!(now.at("problem"), "This is as much as one account may have fetched in a day");
                // It is written down, so that the next process doesn't begin anew.
                let row = moving.row(&world);
                assert_eq!((row.fetched, row.day, row.from.is_some(), row.next.is_some()), (comes, day, true, true));
            }
        }
    }
}

/// The other server is away, or wants fewer questions, or says no. The first two pass, and it waits longer each time.
#[test]
fn a_server_that_is_away() {
    let world = World::new();
    let moving = Moving::new(&world, "alice", &notes(0..5), &[]);
    let url = repo_url(&moving.alice.did);
    let file = world.net.lock().unwrap().files.remove(&url).unwrap();
    let away = "The server that has the account can't be reached, or gives no answer";
    let mut clock = Clock::new(&world);
    // How long it waits between one question and the next
    let pauses = |clock: &mut Clock, answer: Result<(u16, String), Failure>| {
        world.net.lock().unwrap().pages.insert(url.clone(), answer);
        moving.post(&world, START).ok();
        let mut times = Vec::new();
        loop {
            let (tasks, rest) = clock.look();
            if rows(&world, 0, "c/p/").is_empty() {
                return times.windows(2).map(|two: &[u64]| two[1] - two[0]).collect::<Vec<u64>>();
            }
            if tasks.is_empty() {
                let now = moving.how(&world);
                assert_eq!((now.at("state"), now.has("problem"), now.has("nextTryAt")), ("running".into(), true, true));
                clock.now += rest;
            }
            for task in tasks {
                times.push(clock.now);
                assert!(times.len() < 20, "there is no end to it");
                clock.finish(task);
            }
        }
    };
    let growing = [10_000, MINUTE, 10 * MINUTE, HOUR, 3 * HOUR, 6 * HOUR, 12 * HOUR, DAY];
    for (answer, says) in [
        (Err(Failure::Unreachable), away),
        (Err(Failure::NoSuchName), away),
        (Ok((503, "{}".into())), "The server that has the account answers with an error (status 503)"),
    ] {
        assert_eq!(pauses(&mut clock, answer), growing);
        assert_eq!((moving.how(&world).at("state"), moving.how(&world).at("problem")), ("failed".into(), says.into()));
        moving.is_over(&world);
    }
    assert_eq!(pauses(&mut clock, Ok((429, "{}".into()))), growing.map(|pause| pause.max(5 * MINUTE)));
    // What doesn't pass by itself ends it at once.
    let none = r#"{"error":"RepoNotFound","message":"Could not find repo for DID"}"#;
    assert!(pauses(&mut clock, Ok((400, none.into()))).is_empty());
    assert_eq!(moving.how(&world).at("problem"), "The server that has the account says: RepoNotFound: Could not find repo for DID");
    assert!(pauses(&mut clock, Ok((200, "no repository".into()))).is_empty());
    assert_eq!(moving.how(&world).at("problem"), "What the server sends that has the account is no repository");

    // It comes back, and then it goes on as if nothing had been.
    world.net.lock().unwrap().pages.insert(url.clone(), Err(Failure::Unreachable));
    moving.post(&world, START).ok();
    clock.go_on_until(clock.now + 30_000);
    world.net.lock().unwrap().pages.remove(&url);
    world.net.lock().unwrap().files.insert(url.clone(), file.clone());
    clock.go_on();
    assert_eq!((moving.how(&world).at("state"), moving.how(&world).has("problem")), ("done".into(), false));
    moving.has_all(&world);
}

/// An answer that breaks off is no repository, and is fetched once more. Nothing of it is here.
#[test]
fn an_answer_that_breaks_off() {
    let world = World::new();
    let moving = Moving::new(&world, "alice", &notes(0..200), &[]);
    let file = moving.theirs.file();
    moving.post(&world, START).ok();
    let mut clock = Clock::new(&world);
    let state = moving.alice.state(&world);
    let task = clock.look().0.pop().unwrap();
    let mut job = task.job();
    let reply = loop {
        match world.run(&mut job, Reads::Cached) {
            Step::Fetch(question) => {
                let answer = world.net.lock().unwrap().answer(&question);
                job.fetched(question, answer);
            }
            Step::Bring(question, is_long) => {
                assert!(is_long && question.url == repo_url(&moving.alice.did) && question.most as u64 == world.server.config.account_data);
                let mut headers = http::Headers::new();
                headers.set("Content-Type", "text/plain");
                let body = Body::Stream(Box::new(http::Incoming::standin(&file[..file.len() / 2], false)));
                job.brought(server::Brought { status: 200, failure: None, error: None }, body, &headers);
            }
            Step::Receive => {
                // It has one place, and none of those for files that people send.
                assert_eq!((world.server.pulled.count(), world.server.arrivals.count()), (1, 0));
                let Err(fault) = job.receive(&world.server) else { panic!("half of it is enough") };
                assert_eq!((world.server.pulled.count(), world.server.arrivals.count()), (1, 0));
                assert_eq!(moving.how(&world).at("repository/receivedBytes"), (file.len() / 2).to_string());
                let Step::Answer(response) = job.give_up(&world.server, fault) else { panic!() };
                break crate::world::reply(response);
            }
            _ => panic!("something else"),
        }
    };
    drop(job);
    reply.is(502, "SourceAway", "What the server sends that has the account ends too early, or comes too slowly");
    clock.back(task, reply);
    let now = moving.alice.state(&world);
    assert!((now.0, now.1, now.3) == (state.0, state.1, state.3));
    clock.go_on();
    moving.has_all(&world);
    assert_eq!(moving.how(&world).at("state"), "done");
}

/// A server that has its files elsewhere sends us there. We don't go, as it could be anybody's address, and say so at once.
#[test]
fn whoever_sends_us_elsewhere() {
    let world = World::new();
    let (records, blobs) = pictures(20);
    let moving = Moving::new(&world, "alice", &records, &slices(&blobs));
    {
        let mut net = world.net.lock().unwrap();
        for bytes in &blobs {
            let url = blob_url(&moving.alice.did, &blob_cid(bytes));
            net.files.remove(&url);
            net.pages.insert(url, Ok((302, String::new())));
        }
    }
    moving.post(&world, START).ok();
    Clock::new(&world).go_on();
    let end = moving.how(&world);
    assert_eq!((end.at("state"), end.at("repository/isHere"), end.at("blobs/fetched")), ("failed".into(), "true".into(), "0".into()), "{}", end.text());
    assert!(end.at("problem").contains("to another address"), "{}", end.text());
    // Those that were on their way, and no more
    assert!(asked(&world).iter().filter(|url| url.contains("getBlob")).count() <= 8);
    moving.is_over(&world);
}

/// Many that aren't there are no reason to stop as long as some are.
#[test]
fn blobs_that_are_there_now_and_then() {
    let world = World::new();
    let (records, mut blobs) = pictures(1500);
    blobs.sort_by_key(|bytes| blob_cid(bytes).to_text());
    let moving = Moving::new(&world, "alice", &records, &slices(&blobs[700..710]));
    {
        let mut net = world.net.lock().unwrap();
        for bytes in blobs[..700].iter().chain(&blobs[710..]) {
            net.pages.insert(blob_url(&moving.alice.did, &blob_cid(bytes)), Ok((400, r#"{"error":"BlobNotFound","message":"Blob not found"}"#.into())));
        }
    }
    moving.post(&world, START).ok();
    Clock::new(&world).go_on();
    let end = moving.how(&world);
    assert_eq!((end.at("state"), end.at("blobs/fetched"), end.at("blobs/missing")), ("done".into(), "10".into(), "1490".into()), "{}", end.text());
}

/// Blobs that can't be had: one that fails each time while others come, and then a thousand in a row, after which nobody asks for more.
#[test]
fn blobs_that_do_not_come() {
    let world = World::new();
    let (records, mut blobs) = pictures(1200);
    // They are asked for in this order.
    blobs.sort_by_key(|bytes| blob_cid(bytes).to_text());
    let moving = Moving::new(&world, "alice", &records, &slices(&blobs[..30]));
    let bad = blob_url(&moving.alice.did, &blob_cid(&blobs[10]));
    let none = r#"{"error":"BlobNotFound","message":"Blob not found"}"#;
    {
        let mut net = world.net.lock().unwrap();
        for bytes in &blobs[30..] {
            net.pages.insert(blob_url(&moving.alice.did, &blob_cid(bytes)), Ok((400, none.into())));
        }
        net.files.remove(&bad);
        net.pages.insert(bad.clone(), Ok((500, "{}".into())));
    }
    moving.post(&world, START).ok();
    let mut clock = Clock::new(&world);
    clock.go_on();
    let end = moving.how(&world);
    assert_eq!((end.at("state"), end.at("problem")), ("failed".into(), "The server that has the account has none of the last 1000 blobs, so the others weren't asked for".into()));
    let all = asked(&world);
    let count = all.iter().filter(|url| url.contains("getBlob")).count();
    assert!((1030..1060).contains(&count), "{count}");
    assert_eq!(all.iter().filter(|url| url.ends_with(&bad)).count(), 5);
    let fetched: u64 = end.at("blobs/fetched").parse().unwrap();
    assert_eq!(fetched, 29);
    assert_eq!(moving.alice.get(&world, STATUS, "").ok().at("importedBlobs"), fetched.to_string());
    moving.is_over(&world);
    // Whoever begins again gets those that are left.
    {
        let mut net = world.net.lock().unwrap();
        net.pages.retain(|url, _| !url.contains("getBlob"));
        for bytes in &blobs {
            net.files.insert(blob_url(&moving.alice.did, &blob_cid(bytes)), bytes.clone());
        }
    }
    moving.post(&world, START).ok();
    clock.go_on();
    assert_eq!((moving.how(&world).at("state"), moving.how(&world).at("blobs/fetched")), ("done".into(), (1200 - fetched).to_string()));
}

/// A server with a bound for what an account's blobs may take has it for these too.
#[test]
fn more_blobs_than_an_account_may_have() {
    let mut world = World::new();
    let (records, blobs) = pictures(40);
    let moving = Moving::new(&world, "alice", &records, &slices(&blobs));
    restart(&mut world, |config| config.account_blobs = Some(200));
    moving.post(&world, START).ok();
    Clock::new(&world).go_on();
    let end = moving.how(&world);
    assert_eq!(end.at("state"), "failed");
    assert!(end.at("problem").starts_with("This account's images, videos and other files may take 200 bytes here"), "{}", end.text());
    assert!((15..22).contains(&end.at("blobs/fetched").parse::<u32>().unwrap()), "{}", end.text());
    moving.is_over(&world);
}

/// What is too long for memory goes into a file, and gets the type that the other server gives if its bytes don't say one. It is asked for as if it weren't first.
#[test]
fn large_blobs_go_through_a_file() {
    let mut world = World::new();
    let limit = 12 << 20;
    let of = |start: &[u8], length: usize| [start, &vec![b'x'; length - start.len()]].concat();
    let blobs = [of(b"\0\0\0\x18ftypmp42", 9_000_000), of(b"just words", 10_000_000), of(b"a small one", 100), of(b"another one", server::LARGE_BLOB), of(b"too much", limit + 1), of(b"not itself", 9_500_000)];
    let mut records = notes(0..20);
    records.extend(blobs.iter().enumerate().map(|(i, bytes)| (format!("{NOTE}/p{i:05}"), picture(&[blob_cid(bytes)], None))));
    let moving = Moving::new(&world, "alice", &records, &slices(&blobs[..5]));
    let url = |at: usize| blob_url(&moving.alice.did, &blob_cid(&blobs[at]));
    world.net.lock().unwrap().files.insert(url(5), of(b"something else", 9_500_000));
    restart(&mut world, |config| config.blob_limit = limit);
    moving.post(&world, START).ok();
    asked(&world);
    let mut clock = Clock::new(&world);
    clock.finish(clock.look().0.pop().unwrap());
    let (tasks, _) = clock.look();
    assert_eq!(tasks.len(), 6);
    let world = &world;
    // Others have the places at first. Whoever needs one waits for that, and has asked nobody for a large one yet.
    let places = [1000, 1001].map(|i: u32| world.server.fetches.take(crate::world::client(&format!("192.0.2.{}", i - 990)), i, 0, server::steady_ms()).unwrap());
    asked(world);
    let mut waiting = Vec::new();
    for task in tasks {
        let mut job = task.job();
        let end = (0..5).find_map(|_| match world.run(&mut job, Reads::Cached) {
            Step::Bring(question, is_large) => {
                assert!(!is_large && question.most == server::LARGE_BLOB);
                let answer = world.net.lock().unwrap().answer(&question);
                let (answer, body, headers) = crate::world::brought(answer);
                job.brought(answer, body, &headers);
                None
            }
            Step::Later(_) => None,
            Step::Cold | Step::Keep => Some(()),
            _ => panic!("something else"),
        });
        if end.is_none() { waiting.push((task, job)) } else { clock.finish(task); }
    }
    assert_eq!((waiting.len(), asked(world).len()), (4, 6 + 2));
    drop(places);
    for (task, mut job) in waiting {
        let reply = world.finish(&mut job, Reads::Cached);
        drop(job);
        clock.back(task, reply);
    }
    clock.go_on();
    let end = moving.how(world);
    assert_eq!(["state", "blobs/fetched", "blobs/missing"].map(|name| end.at(name)), ["done", "4", "2"], "{}", end.text());
    assert_eq!(end.at("blobs/fetchedBytes"), blobs[..4].iter().map(Vec::len).sum::<usize>().to_string());
    for (bytes, mime) in blobs[..4].iter().zip(["video/mp4", "image/png", "image/png", "image/png"]) {
        let cid = blob_cid(bytes);
        let blob = server::Blob::read(&row(world, moving.alice.number, format!("f/{}", cid.to_text()).as_bytes()).unwrap()).unwrap();
        assert_eq!((blob.mime.as_str(), blob.size, blob.is_temporary), (mime, bytes.len() as u64, false));
        assert!(std::fs::read(world.server.files.path(moving.alice.number, &cid)).unwrap() == *bytes);
    }
    let passing = std::fs::read_dir(world.server.config.blobs.join("passing")).unwrap().count();
    assert_eq!((passing, world.server.fetches.count(), world.server.uploads.count()), (0, 0, 0));
    moving.is_over(world);
}

/// A server may send a file without saying first how long it is. Then one that is too long for memory is asked for once more, into a file, and one that is too long for this server is missing, and no reason to end.
#[test]
fn blobs_that_do_not_say_how_long_they_are() {
    let mut world = World::new();
    let limit = 12 << 20;
    let of = |start: &[u8], length: usize| [start, &vec![b'x'; length - start.len()]].concat();
    let blobs = [of(b"\0\0\0\x18ftypmp42", 9_000_000), of(b"too much", limit + 1), of(b"a small one", 100)];
    let mut records = notes(0..20);
    records.extend(blobs.iter().enumerate().map(|(i, bytes)| (format!("{NOTE}/p{i:05}"), picture(&[blob_cid(bytes)], None))));
    let moving = Moving::new(&world, "alice", &records, &[]);
    restart(&mut world, |config| config.blob_limit = limit);
    moving.post(&world, START).ok();
    let mut clock = Clock::new(&world);
    clock.finish(clock.look().0.pop().unwrap());
    let (tasks, _) = clock.look();
    assert_eq!(tasks.len(), 3);
    for task in tasks {
        let mut job = task.job();
        for is_second in [false, true] {
            let Step::Bring(question, is_large) = world.run(&mut job, Reads::Cached) else { panic!("it asks for nothing") };
            let bytes = blobs.iter().find(|bytes| question.url.ends_with(&blob_cid(bytes).to_text())).unwrap();
            assert_eq!((is_large, question.most), (is_second, if is_second { limit } else { server::LARGE_BLOB }));
            if !is_large && bytes.len() > question.most {
                // As the client has it, which stops where there is more than it may take.
                job.brought(server::Brought { status: 0, failure: Some("too-large".into()), error: None }, Body::Empty, &http::Headers::new());
                continue;
            }
            let body = if is_large { Body::Stream(Box::new(http::Incoming::standin(bytes, true))) } else { Body::Bytes(bytes.clone()) };
            job.brought(server::Brought { status: 200, failure: None, error: None }, body, &http::Headers::new());
            break;
        }
        let reply = world.finish(&mut job, Reads::Cached);
        drop(job);
        clock.back(task, reply);
    }
    clock.go_on();
    let end = moving.how(&world);
    assert_eq!(["state", "blobs/fetched", "blobs/missing"].map(|name| end.at(name)), ["done", "2", "1"], "{}", end.text());
    moving.is_over(&world);
}

/// What comes may be anything, and never end. If it doesn't begin as a repository does, or says that it is too long, nobody waits for the rest. That ends it, as the server won't have another one in ten seconds.
#[test]
fn what_is_no_repository() {
    let world = World::with(|config| config.account_data = 50_000_000);
    let moving = Moving::new(&world, "alice", &notes(0..200), &[]);
    let file = moving.theirs.file();
    // Two roots, or none
    let head = |roots: Vec<Value>| {
        let head = encoded(&cbor::map(vec![("roots".into(), Value::Array(roots)), ("version".into(), Value::Int(1))]).unwrap());
        [vec![head.len() as u8], head].concat()
    };
    let root = Value::Link(blob_cid(b"root"));
    let no_repository = "What the server sends that has the account is no repository";
    let too_long = "This repository is too large to be imported here: its file may have 50 MB at the most";
    let often = |bytes: Vec<u8>, times: usize| http::Incoming::standin_often(bytes, times);
    let garbage: Vec<u8> = (0..1_000_000u32).map(|i| (i * 7) as u8).collect();
    for (body, length, says, most) in [
        (often(vec![0; 1_000_000], 10_000), None, no_repository, 1_000_000),
        (often(garbage, 10_000), None, no_repository, 1_000_000),
        (http::Incoming::standin(b"{}", true), Some(2), no_repository, 2),
        (http::Incoming::standin(b"", true), None, no_repository, 0),
        (http::Incoming::standin(&head(vec![root.clone(), root.clone()]), true), None, no_repository, 200),
        (http::Incoming::standin(&head(vec![]), true), None, no_repository, 200),
        // One that begins right is written as far as an account may have, and one that says how long it is not at all.
        (often([file.clone(), vec![0; 1_000_000]].concat(), 10_000), None, too_long, 51_000_000),
        (http::Incoming::standin(&file, false), Some(50_000_001), too_long, 0),
    ] {
        let mut clock = Clock::new(&world);
        moving.post(&world, START).ok();
        let task = clock.look().0.pop().unwrap();
        let mut job = task.job();
        let mut body = Some(body);
        let mut came = 0;
        let reply = loop {
            match world.run(&mut job, Reads::Cached) {
                Step::Fetch(question) => {
                    let answer = world.net.lock().unwrap().answer(&question);
                    job.fetched(question, answer);
                }
                Step::Bring(..) => {
                    let mut headers = http::Headers::new();
                    length.into_iter().for_each(|length: u64| assert!(headers.add("Content-Length", &length.to_string())));
                    job.brought(server::Brought { status: 200, failure: None, error: None }, Body::Stream(Box::new(body.take().unwrap())), &headers);
                }
                Step::Receive => {
                    let result = job.receive(&world.server);
                    came = moving.how(&world).at("repository/receivedBytes").parse::<u64>().unwrap();
                    if let Err(fault) = result {
                        let Step::Answer(response) = job.give_up(&world.server, fault) else { panic!() };
                        break crate::world::reply(response);
                    }
                }
                Step::Answer(response) => break crate::world::reply(response),
                _ => panic!("something else"),
            }
        };
        drop(job);
        assert_eq!((reply.at("message").as_str(), came <= most), (says, true), "{came}");
        clock.back(task, reply);
        assert!(clock.go_on() == 0);
        let end = moving.how(&world);
        assert_eq!((end.at("state"), end.at("problem")), ("failed".into(), says.into()));
        moving.is_over(&world);
        large::nothing_is_left(&world);
    }
}

/// Two repositories are fetched at a time, so that not everybody's come onto the disk at once. The next one begins when one is through, or if one comes too slowly. To wait for that is no failure.
#[test]
fn repositories_wait_for_a_place() {
    let world = World::new();
    let all: Vec<Moving> = (0..5).map(|i| Moving::new(&world, &format!("mover{i}"), &notes(0..5), &[])).collect();
    all.iter().for_each(|moving| drop(moving.post(&world, START).ok()));
    let mut clock = Clock::new(&world);
    let accounts = |tasks: &[Task]| tasks.iter().map(|task| task.account).collect::<Vec<_>>();
    let numbers: Vec<u32> = all.iter().map(|one| one.alice.number).collect();
    let mut under_way = clock.look().0;
    assert_eq!(accounts(&under_way), numbers[..2]);
    // Their jobs have the places, and both come fast enough.
    let places: Vec<_> = under_way.iter().map(|task| world.server.pulled.take(task.client(), task.account, 0, clock.now).unwrap()).collect();
    let comes = |clock: &Clock, seconds: u64, speeds: [u64; 2]| {
        for second in 0..=seconds {
            places.iter().zip(speeds).for_each(|(place, speed)| assert!(place.goes_on(speed * second, clock.now + second * 1000)));
        }
    };
    comes(&clock, 40, [1 << 20; 2]);
    clock.now += 40_000;
    let (begun, rest) = clock.look();
    assert!(begun.is_empty() && rest <= 5_000);
    // One gets slow. So the next one begins, which takes its place, and no other.
    for second in 1..=100 {
        assert!(places[0].goes_on((40 << 20) + (second << 20), clock.now + second * 1000) && places[1].goes_on(40 << 20, clock.now + second * 1000));
    }
    clock.now += 100_000;
    let next = clock.look().0;
    assert_eq!(accounts(&next), numbers[2..3]);
    let place = world.server.pulled.take(next[0].client(), next[0].account, 0, clock.now).unwrap();
    assert!(places[0].goes_on(1 << 30, clock.now) && !places[1].goes_on(1 << 30, clock.now) && clock.look().0.is_empty());
    drop((places, place));
    assert!(all[3..].iter().all(|one| !one.how(&world).has("problem") && !one.how(&world).has("nextTryAt")));
    under_way.extend(next);
    // Whoever is through makes room, and all come to their end.
    clock.finish(under_way.remove(0));
    assert!(clock.look().0.is_empty(), "there are still two");
    clock.finish(under_way.remove(0));
    let next = clock.look().0;
    assert_eq!(accounts(&next), numbers[3..4]);
    under_way.into_iter().chain(next).for_each(|task| drop(clock.finish(task)));
    clock.go_on();
    all.iter().for_each(|one| assert_eq!(one.how(&world).at("state"), "done"));
}

/// Whoever has failed and may try again comes behind those that haven't had a turn.
#[test]
fn a_repository_that_fails_keeps_nobody_waiting() {
    let world = World::new();
    let all: Vec<Moving> = (0..5).map(|i| Moving::new(&world, &format!("mover{i}"), &notes(0..5), &[])).collect();
    all.iter().for_each(|moving| drop(moving.post(&world, START).ok()));
    let mut clock = Clock::new(&world);
    let at = |task: &Task| all.iter().position(|one| one.alice.number == task.account).unwrap();
    let mut turns = Vec::new();
    let mut under_way = clock.look().0;
    while turns.len() < 7 {
        let task = under_way.remove(0);
        turns.push(at(&task));
        if at(&task) < 2 && turns.len() < 6 {
            clock.back(task, Reply { status: 502, headers: http::Headers::new(), body: br#"{"error":"SourceAway","message":"away"}"#.to_vec() });
        } else {
            clock.finish(task);
        }
        // Long enough that all who failed may try again.
        clock.now += HOUR;
        under_way.extend(clock.look().0.into_iter().filter(|task| !task.is_blob()));
    }
    assert_eq!(turns, [0, 1, 2, 3, 4, 0, 1]);
}

/// Several at once: an account has eight on their way, and all together sixteen. Whoever comes later has a turn all the same.
#[test]
fn several_accounts_at_once() {
    let mut world = World::new();
    let (records, blobs) = pictures(60);
    let all: Vec<Moving> = ["alice", "bob", "carol", "dave"].map(|name| Moving::new(&world, name, &records, &slices(&blobs))).into();
    for moving in &all {
        moving.post(&world, START).ok();
    }
    {
        // The repositories come in turn. What was begun with the blobs meanwhile is lost, as with a process that ends.
        let (clock, mut order) = (Clock::new(&world), Vec::new());
        while order.len() < all.len() {
            for task in clock.look().0.into_iter().filter(|task| !task.is_blob()) {
                order.push(task.account);
                clock.finish(task);
            }
        }
        assert_eq!(order, all.iter().map(|one| one.alice.number).collect::<Vec<_>>());
    }
    restart(&mut world, |_| ());
    let mut clock = Clock::new(&world);
    let mut under_way = clock.look().0;
    // None has more than half of what the others leave, so there is something left for whoever comes next.
    assert_eq!(all.iter().map(|one| under_way.iter().filter(|task| task.account == one.alice.number).count()).collect::<Vec<_>>(), [4, 3, 3, 3]);
    let mut turns = BTreeMap::new();
    while !under_way.is_empty() {
        assert!(under_way.len() <= 16);
        let mut each = BTreeMap::new();
        under_way.iter().for_each(|task| *each.entry(task.account).or_insert(0) += 1);
        assert!(each.values().all(|count| *count <= 8));
        // One after the other comes to its end.
        let task = under_way.remove(0);
        *turns.entry(task.account).or_insert(0) += 1;
        clock.finish(task);
        under_way.extend(clock.look().0);
        let (least, most) = (all.iter().map(|one| turns.get(&one.alice.number).copied().unwrap_or(0)).min().unwrap(), turns.values().max().unwrap());
        assert!(most - least <= 1, "{turns:?}");
    }
    clock.go_on();
    for moving in &all {
        assert_eq!((moving.how(&world).at("state"), moving.how(&world).at("blobs/fetched")), ("done".into(), "60".into()));
        assert_eq!(moving.alice.get(&world, STATUS, "").ok().at("importedBlobs"), "60");
    }
}
