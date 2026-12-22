//! A space and the repositories in it as files: out of one server and into another, in one piece or in parts, and what is left if it ends in the middle.

use super::{NOTE, Person, commit_of, members, person};
use crate::accounts::steps::rows;
use crate::world::{Ask, Reply, World, now_ms};
use cbor::{Cid, Codec, Value};
use space::{Commit, RepoReader, RepoStep, RepoWriter, SetHash, SpaceRef};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use store::Reads;
use syntax::{Did, Tid};

const STAR: &str = "application/vnd.dasl.star";
const HOUR: u64 = 3_600_000;

pub type Records = BTreeMap<String, Vec<u8>>;

fn note(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    cbor::encode(&cbor::map(vec![("$type".into(), Value::Text(NOTE.into())), ("text".into(), Value::Text(text.into()))]).unwrap(), &mut out);
    out
}

/// So many records with so many bytes each, about
pub fn notes(count: usize, size: usize) -> Records {
    (0..count).map(|at| (format!("{NOTE}/{at:06}"), note(&format!("{at} {}", "x".repeat(size))))).collect()
}

/// A file as another server would write it. `is_right`: its hash is that of its records.
pub fn file(did: &str, space: &str, records: &Records, is_right: bool) -> Vec<u8> {
    let mut hash = SetHash::empty();
    for (path, record) in records {
        hash.change(path.as_bytes(), None, Some(&Cid::of(Codec::DagCbor, record)));
    }
    if !is_right {
        hash.change(b"com.example.note/else", None, Some(&Cid::of(Codec::DagCbor, b"")));
    }
    let commit = Commit { repo: Did::parse(did).unwrap(), space: SpaceRef::parse(space).unwrap(), rev: Tid::parse("3kaaaaaaaaa2a").unwrap(), data: hash.digest() };
    let mut out = Vec::new();
    let mut writer = RepoWriter::new(&commit, &mut out);
    for (path, record) in records {
        assert!(writer.record(path.as_bytes(), record, &mut out));
    }
    writer.finish(&mut out);
    out
}

fn records_in(file: &[u8]) -> Records {
    let mut reader = RepoReader::new();
    reader.push(file);
    reader.end();
    let mut all = Records::new();
    loop {
        match reader.next() {
            Ok(RepoStep::Record { path, record, .. }) => drop(all.insert(String::from_utf8(path).unwrap(), record)),
            Ok(RepoStep::End(_)) => return all,
            Ok(RepoStep::Commit(_)) => {}
            _ => panic!("the file ends too soon"),
        }
    }
}

impl Person {
    fn import(&self, what: &str, file: &[u8]) -> Ask {
        Ask::upload(&format!("com.atproto.space.{what}"), STAR, file).bearer(&self.token)
    }

    fn number(&self, world: &World) -> u32 {
        world.server.store.account(&self.did).unwrap()
    }

    /// The names of the rows, but for `z/s/`, whose rows only change.
    fn numbered(&self, world: &World) -> Vec<String> {
        rows(world, self.number(world), "z/").into_iter().map(|row| row.0).filter(|key| !key.starts_with("z/s/") && key != "z/all").collect()
    }

    fn file(&self, world: &World, space: &str) -> Reply {
        self.get(world, "com.atproto.space.getRepo", &format!("space={space}&repo={}", self.did)).ok()
    }
}

/// Runs the import until it has written so many batches, and ends there as if the process had been killed.
fn killed(world: &World, ask: &Ask, batches: usize) {
    let mut job = ask.job();
    let before = world.server.store.standin_submits();
    let mut reads = Reads::Cached;
    for _ in 0..100 {
        if world.server.store.standin_submits() == before + batches as u64 {
            return;
        }
        match world.run(&mut job, reads) {
            server::Step::Cold | server::Step::Again => reads = Reads::Wait,
            server::Step::Receive => assert!(job.receive(&world.server).is_ok()),
            _ => panic!("the import has ended"),
        }
    }
}

#[test]
fn there_and_back() {
    let world = World::new();
    let (alice, bob) = (person(&world, "alice"), person(&world, "bob"));
    let space = alice.space(&world, "main", &members(r#""publishPolicy":true,"publishMembers":true"#));
    alice.invite(&world, &space, &bob.did, true, true);
    alice.invite(&world, &space, "did:web:localhost%3A2583", true, false);
    let blob = world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"a file").bearer(&alice.token)).ok().at("blob/ref/$link");
    let record = format!(r#"{{"text":"one","file":{{"$type":"blob","ref":{{"$link":"{blob}"}},"mimeType":"text/plain","size":6}}}}"#);
    alice.post(&world, super::CREATE, &format!(r#"{{"space":"{space}","repo":"{}","collection":"{NOTE}","rkey":"a","record":{record}}}"#, alice.did)).ok();
    alice.note(&world, &space, "b", "two");
    bob.note(&world, &space, "a", "three");
    let export = || alice.get(&world, "com.atproto.space.exportSpaceMeta", &format!("space={space}")).ok().body;
    let (meta, repo) = (export(), alice.file(&world, &space));
    assert_eq!(repo.headers.get("content-type"), Some(STAR));
    let (before, records) = (commit_of(&repo), records_in(&repo.body));
    assert_eq!(records.len(), 5, "two notes, the policy and two members");

    // Everything is something else by now.
    alice.post(&world, "com.atproto.space.clearRecords", &format!(r#"{{"space":"{space}","repo":"{}"}}"#, alice.did)).ok();
    alice.note(&world, &space, "c", "four");
    alice.post(&world, "com.atproto.memberspace.removeMembers", &format!(r#"{{"space":"{space}","dids":["{}"]}}"#, bob.did)).ok();
    alice.post(&world, "com.atproto.space.updateSpace", &format!(r#"{{"space":"{space}","policy":{}}}"#, members(r#""publicRead":true"#))).ok();
    world.deliver();
    assert_eq!(world.ask(&Ask::get("com.atproto.space.getBlob", &format!("space={space}&repo={}&cid={blob}", alice.did)).bearer(&alice.token)).status, 400);
    assert!(export() != meta);

    for _ in 0..2 {
        world.ask(&alice.import("importSpaceMeta", &meta)).ok();
        assert!(export() == meta);
        world.ask(&alice.import("importRepo", &repo.body)).ok();
        assert!(export() == meta, "the space's rows are none of the repository's business");
        let now = alice.file(&world, &space);
        let commit = commit_of(&now);
        assert!(commit.data == before.data && commit.rev > before.rev && records_in(&now.body) == records);
        // No operations: a syncer sees another hash and reads all of it.
        let ops = alice.get(&world, "com.atproto.space.listRepoOps", &format!("space={space}&repo={}", alice.did)).ok();
        assert!(!ops.has("ops/0") && ops.at("commit/rev") == commit.rev.to_text());
        world.deliver();
    }
    // The blob comes after the record that names it, and is there for good.
    world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"a file").bearer(&alice.token)).ok();
    assert_eq!(alice.get(&world, "com.atproto.space.getBlob", &format!("space={space}&repo={}&cid={blob}", alice.did)).ok().body, b"a file");
    // The next write goes on from there.
    alice.note(&world, &space, "c", "four");
    assert_eq!(records_in(&alice.file(&world, &space).body).len(), 6);
}

/// The server writes the policy and the members into its owner's repository itself. What a file says of them would be somebody else's word.
#[test]
fn what_the_server_publishes_comes_from_its_own_rows() {
    let world = World::new();
    let alice = person(&world, "alice");
    let space = alice.space(&world, "main", &members(r#""publishPolicy":true"#));
    let own = records_in(&alice.file(&world, &space).body);
    let mut records = notes(3, 1);
    records.insert("com.atproto.space.policy/self".into(), note("another policy"));
    records.insert(format!("com.atproto.memberspace.member/{}", alice.did), note("a member"));
    world.ask(&alice.import("importRepo", &file(&alice.did, &space, &records, true))).ok();
    let now = alice.file(&world, &space);
    let mut wanted = notes(3, 1);
    wanted.extend(own);
    assert_eq!((wanted.len(), records_in(&now.body)), (4, wanted));
}

#[test]
fn one_that_takes_many_parts() {
    let world = World::new();
    let alice = person(&world, "alice");
    let space = alice.space(&world, "main", &members(""));
    alice.note(&world, &space, "old", "what was there before");
    // Three parts: 8 MB each, and then the rest
    let records = notes(20, 1_000_000);
    let file = file(&alice.did, &space, &records, true);
    let count = world.server.store.standin_submits();
    // Between the parts nobody sees anything of it, and the old records are there.
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut job = alice.import("importRepo", &file).job();
    let mut reads = Reads::Cached;
    let reply = loop {
        match world.run(&mut job, reads) {
            server::Step::Cold => reads = Reads::Wait,
            server::Step::Again => {
                reads = Reads::Wait;
                // The courier leaves alone what is still being written.
                world.deliver();
                seen.lock().unwrap().push(records_in(&alice.file(&world, &space).body).into_keys().collect::<Vec<String>>());
            }
            server::Step::Receive => assert!(job.receive(&world.server).is_ok()),
            server::Step::Commit(_, response) | server::Step::Answer(response) => break crate::world::reply(response),
            _ => panic!("it wants something else"),
        }
    };
    job.clean(&world.server);
    assert_eq!(reply.status, 200, "{}", reply.text());
    let seen = seen.lock().unwrap();
    assert!(seen.len() >= 2 && seen.iter().all(|all| all == &[format!("{NOTE}/old")]), "{seen:?}");
    assert_eq!(world.server.store.standin_submits() - count, 3);
    assert!(records_in(&alice.file(&world, &space).body) == records);
    // What was there before goes piece by piece, and so do the notes.
    world.deliver();
    assert!(alice.numbered(&world).iter().all(|key| !key.starts_with("z/g/")));
    world.deliver_at(now_ms() + 7 * HOUR);
    assert!(records_in(&alice.file(&world, &space).body) == records);
    assert_eq!(rows(&world, 0, "z/").len(), 0);
}

/// What is in spaces counts for the account like all else, whichever way it comes: a file that goes into one part, a longer one before any of it is written, and a single record.
#[test]
fn an_account_that_is_full() {
    let world = World::with(|config| config.account_data = 6_000_000);
    let alice = person(&world, "alice");
    let space = alice.space(&world, "main", &members(""));
    let import = |count: usize, size: usize| world.ask(&alice.import("importRepo", &file(&alice.did, &space, &notes(count, size), true)));
    import(3, 1_000_000).ok();
    let full = "This account's records and settings may take 6 MB here, and they do. Delete some to make room: it is there when the server has written the account's file anew, within a week.";
    let count = world.server.store.standin_submits();
    // The old one is there until the new one is.
    import(4, 1_000_000).is(400, "AccountDataFull", full);
    assert_eq!(world.server.store.standin_submits(), count);
    let create = |rkey: &str, size: usize| {
        let body = format!(r#"{{"space":"{space}","repo":"{}","collection":"{NOTE}","rkey":"{rkey}","record":{{"text":"{}"}}}}"#, alice.did, "x".repeat(size));
        alice.post(&world, super::CREATE, &body)
    };
    for rkey in ["a", "b"] {
        create(rkey, 900_000).ok();
    }
    create("c", 900_000).ok();
    let count = world.server.store.standin_submits();
    create("d", 900_000).is(400, "AccountDataFull", full);
    import(1, 900_000).is(400, "AccountDataFull", full);
    assert_eq!(world.server.store.standin_submits(), count);
    import(1, 9_000).ok();
}

#[test]
fn one_that_is_wrong_at_its_end() {
    let world = World::new();
    let alice = person(&world, "alice");
    let space = alice.space(&world, "main", &members(""));
    alice.note(&world, &space, "old", "what was there before");
    let before = alice.numbered(&world);
    let count = world.server.store.standin_submits();
    for size in [1, 1_000_000] {
        let wrong = file(&alice.did, &space, &notes(10, size), false);
        world.ask(&alice.import("importRepo", &wrong)).is(400, "InvalidRepoFile", "records do not match the commit data");
        let cut = file(&alice.did, &space, &notes(10, size), true);
        assert_eq!(world.ask(&alice.import("importRepo", &cut[..cut.len() - 20])).at("error"), "InvalidRepoFile");
        // It is looked at to its end first, so nothing was written.
        assert_eq!(world.server.store.standin_submits(), count);
        world.deliver();
        assert_eq!((alice.numbered(&world), rows(&world, 0, "z/").len()), (before.clone(), 0));
    }
    assert_eq!(records_in(&alice.file(&world, &space).body).len(), 1);
}

#[test]
fn one_that_ends_in_the_middle() {
    let mut world = World::new();
    let alice = person(&world, "alice");
    let space = alice.space(&world, "main", &members(""));
    alice.note(&world, &space, "old", "what was there before");
    let before = alice.numbered(&world);
    let file = file(&alice.did, &space, &notes(20, 1_000_000), true);
    for batches in [1, 2] {
        killed(&world, &alice.import("importRepo", &file), batches);
        world.restart(|_| ());
        assert!(alice.numbered(&world).len() > before.len() + 5);
        assert_eq!(records_in(&alice.file(&world, &space).body).len(), 1);
        // Nobody is at it any more, so all of it goes at once.
        world.deliver();
        assert_eq!((alice.numbered(&world), rows(&world, 0, "z/").len()), (before.clone(), 0));
    }
    // And it may begin once more.
    world.ask(&alice.import("importRepo", &file)).ok();
    assert_eq!(records_in(&alice.file(&world, &space).body).len(), 20);
}

/// A blob comes while an import is at work that names it. Its row says that it waits for a record, as nobody sees that import yet. When its time is over it's still there, since a record names it by then.
#[test]
fn a_blob_that_comes_during_an_import() {
    let world = World::new();
    let alice = person(&world, "alice");
    let space = alice.space(&world, "main", &members(""));
    let mut records = notes(20, 1_000_000);
    let cid = Cid::of(Codec::Raw, b"a file");
    let blob = vec![("$type".to_string(), Value::Text("blob".into())), ("ref".into(), Value::Link(cid)), ("mimeType".into(), Value::Text("text/plain".into())), ("size".into(), Value::Int(6))];
    let mut record = Vec::new();
    cbor::encode(&cbor::map(vec![("$type".into(), Value::Text(NOTE.into())), ("file".into(), cbor::map(blob).unwrap())]).unwrap(), &mut record);
    records.insert(format!("{NOTE}/000000"), record);
    let mut job = alice.import("importRepo", &file(&alice.did, &space, &records, true)).job();
    let (mut reads, mut has_come) = (Reads::Cached, false);
    loop {
        match world.run(&mut job, reads) {
            server::Step::Cold => reads = Reads::Wait,
            server::Step::Again => {
                reads = Reads::Wait;
                if !has_come && !rows(&world, alice.number(&world), "z/b/").is_empty() {
                    world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"a file").bearer(&alice.token)).ok();
                    has_come = true;
                }
            }
            server::Step::Receive => assert!(job.receive(&world.server).is_ok()),
            server::Step::Commit(..) => break,
            _ => panic!("it wants something else"),
        }
    }
    job.clean(&world.server);
    assert!(has_come);
    let get = || alice.get(&world, "com.atproto.space.getBlob", &format!("space={space}&repo={}&cid={}", alice.did, cid.to_text())).ok().body;
    assert_eq!(get(), b"a file");
    server::sweep_staged(&world.server, now_ms() + 100 * HOUR, &|ticket| world.server.wait_for_disk(ticket));
    assert_eq!(get(), b"a file");
}

/// Somebody else writes at the same moment, before each of the parts.
#[test]
fn what_comes_in_between() {
    let world = World::new();
    let alice = person(&world, "alice");
    let (space, other) = (alice.space(&world, "main", &members("")), alice.space(&world, "other", &members("")));
    let records = notes(20, 1_000_000);
    let file = file(&alice.did, &space, &records, true);
    // By the number of the batch that the write comes before
    for at in 0..3 {
        for place in [&space, &other] {
            alice.note(&world, &space, &format!("old-{at}"), "x");
            let ask = alice.import("importRepo", &file);
            let mut job = ask.job();
            let (mut reads, mut parts) = (Reads::Cached, 0);
            let rkey = format!("between-{at}-{}", place == &space);
            let writes = |parts: usize| {
                if parts == at {
                    let (server, writer, place, rkey) = (world.server.clone(), alice.clone(), place.clone(), rkey.clone());
                    world.server.store.standin_meanwhile(Box::new(move || {
                        let body = format!(r#"{{"space":"{place}","repo":"{}","collection":"{NOTE}","rkey":"{rkey}","record":{{"text":"y"}}}}"#, writer.did);
                        let mut job = Ask::post(super::CREATE, &body).bearer(&writer.token).job();
                        let done = loop {
                            match job.run(&server, Reads::Wait) {
                                server::Step::Commit(_, response) => break response,
                                server::Step::Cold | server::Step::Again => {}
                                _ => panic!("the write wants something else"),
                            }
                        };
                        assert_eq!(done.status, 200);
                    }));
                }
            };
            writes(0);
            let reply = loop {
                let before = world.server.store.standin_submits();
                let step = world.run(&mut job, reads);
                match step {
                    server::Step::Cold => reads = Reads::Wait,
                    server::Step::Again => {
                        reads = Reads::Wait;
                        if world.server.store.standin_submits() > before {
                            parts += 1;
                            writes(parts);
                        }
                    }
                    server::Step::Receive => assert!(job.receive(&world.server).is_ok()),
                    server::Step::Commit(_, response) | server::Step::Answer(response) => break crate::world::reply(response),
                    _ => panic!("it wants something else"),
                }
            };
            job.clean(&world.server);
            assert_eq!(reply.status, 200, "{at} {place}: {}", reply.text());
            assert!(records_in(&alice.file(&world, &space).body) == records, "{at} {place}");
            if place == &other {
                assert!(records_in(&alice.file(&world, &other).body).contains_key(&format!("{NOTE}/{rkey}")));
            }
            world.deliver();
        }
    }
}

#[test]
fn whose_file_it_is() {
    let world = World::new();
    let (alice, bob) = (person(&world, "alice"), person(&world, "bob"));
    let space = alice.space(&world, "main", &members(""));
    let import = |who: &Person, what: &str, file: &[u8]| world.ask(&who.import(what, file));
    let records = notes(2, 1);
    import(&bob, "importRepo", &file(&alice.did, &space, &records, true)).is(400, "RepoMismatch", "Repo does not match the authenticated account");
    let meta = alice.get(&world, "com.atproto.space.exportSpaceMeta", &format!("space={space}")).ok().body;
    import(&bob, "importSpaceMeta", &meta).is(400, "NotAuthorized", "Not the space authority");
    bob.get(&world, "com.atproto.space.exportSpaceMeta", &format!("space={space}")).is(400, "NotAuthorized", "Not the space authority");
    // The authority's own takes the space first. In somebody else's it takes nothing.
    let none = space.replace("/main", "/none");
    import(&alice, "importRepo", &file(&alice.did, &none, &records, true)).is(400, "SpaceNotFound", "Space not found");
    import(&bob, "importRepo", &file(&bob.did, &none, &records, true)).ok();
    assert_eq!(records_in(&bob.file(&world, &none).body).len(), 2);
    // Nobody but a session with the password's rights, and no file of another kind
    let ask = Ask::upload("com.atproto.space.importRepo", STAR, &file(&bob.did, &none, &records, true));
    assert_eq!(world.ask(&ask).at("error"), "AuthMissing");
    let ask = Ask::upload("com.atproto.space.importRepo", "application/vnd.ipld.car", b"x").bearer(&bob.token);
    assert_eq!(world.ask(&ask).status, 400);
}

/// Whoever has moved here writes in somebody else's space: its host hears the new rev, once the account is in use.
#[test]
fn the_host_hears_of_an_import() {
    let world = World::new();
    let (alice, bob) = (person(&world, "alice"), person(&world, "bob"));
    let space = alice.space(&world, "main", &members(r#""publicWrite":true"#));
    world.ask(&bob.import("importRepo", &file(&bob.did, &space, &notes(2, 1), true))).ok();
    let writer = world.server.store.view(alice.number(&world), Reads::Wait).unwrap().scan_meta(b"z/w/", None, 9).unwrap();
    assert_eq!(writer.len(), 1);
    let rev = commit_of(&bob.file(&world, &space)).rev;
    let Ok(row) = cbor::decode(&writer[0].1, &cbor::Limits::RECORD) else { panic!() };
    assert!(matches!(row.get("rev"), Some(Value::Text(text)) if *text == rev.to_text()));
}

/// A deleted space comes back with its file, and nothing of what it was before.
#[test]
fn a_deleted_one_comes_back() {
    let world = World::new();
    let alice = person(&world, "alice");
    let space = alice.space(&world, "main", &members(""));
    alice.note(&world, &space, "a", "x");
    let meta = alice.get(&world, "com.atproto.space.exportSpaceMeta", &format!("space={space}")).ok().body;
    alice.post(&world, "com.atproto.space.deleteSpace", &format!(r#"{{"space":"{space}"}}"#)).ok();
    world.ask(&alice.import("importSpaceMeta", &meta)).ok();
    let list = alice.get(&world, "com.atproto.space.listRecords", &format!("space={space}&repo={}", alice.did)).ok();
    assert!(!list.has("records/0"));
    world.deliver();
    assert!(alice.get(&world, "com.atproto.space.exportSpaceMeta", &format!("space={space}")).ok().body == meta);
}

#[test]
fn what_a_space_file_may_not_be() {
    let world = World::new();
    let alice = person(&world, "alice");
    let space = SpaceRef::parse(&format!("at:space/{}/com.example.forum/main", alice.did)).unwrap();
    let kind = |name: &str| cbor::map(vec![("$type".to_string(), Value::Text(name.into()))]).unwrap();
    let write = |policy: &Value, states: &[(&str, Value)], writers: &[(&str, &str)]| {
        let mut out = Vec::new();
        let mut writer = space::MetaWriter::new(&space, policy, &mut out);
        for (key, value) in states {
            assert!(writer.state(key, value, &mut out));
        }
        for (did, at) in writers {
            let one = space::SpaceWriter { did: Did::parse(did).unwrap(), rev: Tid::parse("3kaaaaaaaaa2a").unwrap(), data: vec![1; 32], space_rev: Tid::parse(at).unwrap() };
            assert!(writer.writer(&one, &mut out));
        }
        writer.finish(&mut out);
        out
    };
    let import = |file: &[u8]| world.ask(&alice.import("importSpaceMeta", file));
    let usual = kind("com.atproto.memberspace.policy");
    let flags = |reads: Value| cbor::map(vec![("read".to_string(), reads), ("write".to_string(), Value::Bool(false))]).unwrap();
    let member = |did: &str| format!("com.atproto.memberspace.member/{did}");
    for (file, message) in [
        (write(&kind("com.example.policy"), &[], &[]), "policy"),
        (write(&usual, &[(&member("did:web:a.zz"), flags(Value::Text("yes".into())))], &[]), "Invalid member"),
        (write(&usual, &[(&member("nobody"), flags(Value::Bool(true)))], &[]), "Unrecognized policy state"),
        (write(&usual, &[("com.example.state/x", flags(Value::Bool(true)))], &[]), "Unrecognized policy state"),
        (write(&kind("com.atproto.personalspace.policy"), &[(&member("did:web:a.zz"), flags(Value::Bool(true)))], &[]), "Unrecognized policy state"),
        (write(&usual, &[], &[("did:web:a.zz", "3kaaaaaaaaa2a"), ("did:web:b.zz", "3kaaaaaaaaa2a")]), "two writers have the same space revision"),
        // Two ways to write one DID with a port
        (write(&usual, &[(&member("did:web:localhost%3A2583"), flags(Value::Bool(true))), (&member("did:web:localhost:2583"), flags(Value::Bool(false)))], &[]), "a member is there twice"),
        (b"nothing".to_vec(), ""),
    ] {
        let reply = import(&file);
        assert!(reply.status == 400 && reply.at("message").contains(message), "{message}: {}", reply.text());
    }
    assert_eq!(rows(&world, alice.number(&world), "z/").len(), 0);
    import(&write(&usual, &[(&member("did:web:a.zz"), flags(Value::Bool(true)))], &[("did:web:a.zz", "3kaaaaaaaaa2a"), ("did:web:b.zz", "3kaaaaaaaaa2b")])).ok();
    // The space goes on from the newest of those revs.
    alice.note(&world, space.as_str(), "a", "x");
    let writers = rows(&world, alice.number(&world), "z/c/");
    assert_eq!(writers.len(), 3);
    assert!(writers[2].1 == alice.did.as_bytes());
}


/// A takedown, a deactivation and a new password while an import writes its parts. A taken-down account's import stops and leaves nothing; the others go on.
#[test]
fn what_an_account_becomes_in_the_middle() {
    for (what, is_kept) in [("takedown", false), ("deactivate", true), ("password", false)] {
        let world = World::new();
        let alice = person(&world, "alice");
        let space = alice.space(&world, "main", &members(""));
        alice.note(&world, &space, "old", "x");
        let before = alice.numbered(&world);
        let file = file(&alice.did, &space, &notes(20, 1_000_000), true);
        let mut job = alice.import("importRepo", &file).job();
        let (mut reads, mut parts) = (Reads::Cached, 0);
        let reply = loop {
            match world.run(&mut job, reads) {
                server::Step::Cold => reads = Reads::Wait,
                server::Step::Again => {
                    reads = Reads::Wait;
                    parts += 1;
                    if parts == 1 {
                        match what {
                            "takedown" => drop(world.ask(&Ask::post("com.atproto.admin.updateSubjectStatus", &format!(r#"{{"subject":{{"$type":"com.atproto.admin.defs#repoRef","did":"{}"}},"takedown":{{"applied":true}}}}"#, alice.did)).admin()).ok()),
                            "deactivate" => drop(world.ask(&Ask::post("com.atproto.server.deactivateAccount", "{}").bearer(&alice.token)).ok()),
                            _ => drop(world.ask(&Ask::post("com.atproto.admin.updateAccountPassword", &format!(r#"{{"did":"{}","password":"new-pass"}}"#, alice.did)).admin()).ok()),
                        }
                    }
                }
                server::Step::Receive => assert!(job.receive(&world.server).is_ok()),
                server::Step::Commit(_, response) | server::Step::Answer(response) => break crate::world::reply(response),
                _ => panic!("it wants something else at {what}"),
            }
        };
        job.clean(&world.server);
        assert!(parts >= 1, "{what}: only {parts} parts");
        if is_kept {
            assert_eq!((reply.status, records_in(&alice.file(&world, &space).body).len()), (200, 20), "{what}: {}", reply.text());
        } else {
            assert_ne!(reply.status, 200, "{what} let the import finish");
            // What it wrote so far goes, as soon as nobody is at it.
            world.deliver();
            assert_eq!((alice.numbered(&world), rows(&world, 0, "z/").len()), (before.clone(), 0), "{what} left rows behind");
        }
    }
}

/// The space is deleted while the account's own repository in it is being imported. The import ends, and leaves nothing.
#[test]
fn the_space_is_deleted_in_the_middle() {
    let world = World::new();
    let alice = person(&world, "alice");
    let space = alice.space(&world, "main", &members(""));
    alice.note(&world, &space, "old", "x");
    let file = file(&alice.did, &space, &notes(20, 1_000_000), true);
    let mut job = alice.import("importRepo", &file).job();
    let (mut reads, mut parts) = (Reads::Cached, 0);
    let reply = loop {
        match world.run(&mut job, reads) {
            server::Step::Cold => reads = Reads::Wait,
            server::Step::Again => {
                reads = Reads::Wait;
                parts += 1;
                if parts == 1 {
                    alice.post(&world, "com.atproto.space.deleteSpace", &format!(r#"{{"space":"{space}"}}"#)).ok();
                }
            }
            server::Step::Receive => assert!(job.receive(&world.server).is_ok()),
            server::Step::Commit(_, response) | server::Step::Answer(response) => break crate::world::reply(response),
            _ => panic!("it wants something else"),
        }
    };
    job.clean(&world.server);
    assert_ne!(reply.status, 200, "the import finished into a deleted space: {}", reply.text());
    world.deliver_at(now_ms() + 8 * HOUR);
    // Nothing of the import is left; only the deleted space's own row, which goes after seven days.
    assert!(alice.numbered(&world).iter().all(|key| !key.starts_with("z/g/") && !key.starts_with("z/r/") && !key.starts_with("z/h/")), "{:?}", alice.numbered(&world));
}
