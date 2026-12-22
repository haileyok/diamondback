//! Repositories that don't fit into one batch: how they come in parts, what each part leaves, and what stops them.
//!
//! 62 mistakes were planted in what they look at. Each of these but `an_import_asks_the_disk` has failed for one of them at least.

use super::*;
use http::{Head as Asked, Incoming, Method};
use server::{Job, Sent, Step};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

const ACTIVATE: &str = "com.atproto.server.activateAccount";
const UPLOAD: &str = "com.atproto.repo.uploadBlob";

/// The server's own limit for a file, and what its imports have together for their indexes
const MOST_FILE: u64 = 900_000_000;
const INDEXES: usize = 330_000_000;
/// What a stride of a look costs, and what it may look at
const STRIDE_COSTS: u32 = 20;
const STRIDE: u64 = 40_000_000;

/// An account that has a repository already, and a file that takes several parts. Both have records that the other doesn't have, some with the same key and another
/// value, and some that are the same.
struct Moving {
    alice: Mover,
    old: Records,
    old_file: Vec<u8>,
    new: Records,
    theirs: Elsewhere,
    file: Vec<u8>,
    /// Uploaded: one that only an old record names, one that an old one and a new one name whose key comes much later, and one that no old record names.
    blobs: [Cid; 3],
}

/// `size`: of each of 20 large records, whose blocks are all different.
fn moving(world: &World, size: usize) -> Moving {
    let alice = Mover::new(world, "alice");
    let blobs = [b"gone" as &[u8], b"stays", b"comes"].map(|bytes| {
        world.ask(&Ask::upload(UPLOAD, "image/png", bytes).bearer(&alice.token)).ok();
        blob_cid(bytes)
    });
    let mut old = notes(0..300);
    old.insert(format!("{NOTE}/000000-one"), picture(&[blobs[0]], None));
    old.insert(format!("{NOTE}/000000-two"), picture(&[blobs[1]], None));
    let mut new = Records::new();
    for i in 0..20 {
        new.insert(format!("{NOTE}/{:06}-large", i * 25), note(&format!("{i:03}{}", "x".repeat(size))));
        new.insert(format!("{NOTE}/{:06}", i * 25 + 7), note("another value"));
        new.insert(format!("{NOTE}/{:06}", i * 25 + 8), note(&format!("number {}", i * 25 + 8)));
    }
    new.insert(format!("{NOTE}/zz-last"), picture(&[blobs[1]], None));
    new.insert(format!("{NOTE}/zz-more"), picture(&[blobs[2]], Some(blob_cid(b"missing"))));
    let old_file = Elsewhere::with(&alice.did, &old).file();
    done(alice.import(world, &old_file));
    let theirs = Elsewhere::with(&alice.did, &new);
    let file = theirs.file();
    Moving { alice, old, old_file, new, theirs, file, blobs }
}

/// How a file comes.
#[derive(Clone, Copy, PartialEq, Debug)]
enum How {
    Length,
    Chunked,
    /// The connection ends before the file does.
    Cut,
}

fn job_of(token: &str, file: &[u8], how: How) -> Job {
    let length = if how == How::Chunked { ("Transfer-Encoding", "chunked".to_string()) } else { ("Content-Length", file.len().to_string()) };
    job_with(token, length, if how == How::Cut { Incoming::standin(&file[..file.len() / 2], false) } else { Incoming::standin(file, true) })
}

/// `length`: the header that says how long the body is.
fn job_with(token: &str, length: (&str, String), body: Incoming) -> Job {
    job_for(&Ask::upload(IMPORT, CAR, b"").bearer(token).header(length.0, &length.1), body)
}

/// An import whose body is still to come, though its head is here.
pub fn job_for(ask: &Ask, body: Incoming) -> Job {
    let route = server::route_for(IMPORT);
    let mut headers = http::Headers::new();
    for (name, value) in &ask.headers {
        assert!(headers.add(name, value));
    }
    let path = format!("/xrpc/{IMPORT}");
    let head = Asked {
        method: Method::Post, target: path.clone(), path, query: Vec::new(), headers, peer: "127.0.0.1:1234".parse().unwrap(), client: Some(ask.client()), upgrades: false, note: OnceLock::new(),
    };
    Job::new(server::Asked { route, head, body: Sent::Coming(body), client: ask.client() })
}

/// What a job came to.
enum Came {
    /// It has written a part, or lets others have their turn.
    Again,
    End(Reply),
}

/// Until it has tried to write something, or has ended. What it looks at before that takes turns of its own.
fn go_on(world: &World, job: &mut Job) -> Came {
    let submits = world.server.store.standin_submits();
    loop {
        match turn(world, job) {
            Came::Again if world.server.store.standin_submits() == submits => {}
            came => return came,
        }
    }
}

/// Until it goes behind the others that wait for the same thread.
fn turn(world: &World, job: &mut Job) -> Came {
    let mut reads = Reads::Cached;
    loop {
        match job.run(&world.server, reads) {
            Step::Cold => reads = Reads::Wait,
            Step::Receive => {
                if let Err(fault) = job.receive(&world.server) {
                    let Step::Answer(response) = job.give_up(&world.server, fault) else { panic!("it wants something else") };
                    return Came::End(crate::world::reply(response));
                }
                reads = Reads::Cached;
            }
            Step::Again => return Came::Again,
            Step::Later(pause) => {
                std::thread::sleep(pause);
                reads = Reads::Wait;
            }
            Step::Commit(_, response) | Step::Answer(response) => {
                job.clean(&world.server);
                return Came::End(crate::world::reply(response));
            }
            _ => panic!("it needs something else"),
        }
    }
}

/// To the end, and how many parts came before that
fn finish(world: &World, job: &mut Job) -> (Reply, usize) {
    let mut parts = 0;
    loop {
        match go_on(world, job) {
            Came::Again => parts += 1,
            Came::End(reply) => return (reply, parts),
        }
    }
}

impl Moving {
    fn job(&self) -> Job {
        job_of(&self.alice.token, &self.file, How::Length)
    }

    fn is_begun(&self, world: &World) -> bool {
        row(world, self.alice.number, b"c/").is_some()
    }

    fn activate(&self, world: &World) -> Reply {
        walk(world, &Ask::poke(ACTIVATE).bearer(&self.alice.token), |_, _| Act::Go).reply
    }

    /// The directory says that the account is here, so that nothing but an import can keep it from being activated.
    fn settle(&self, world: &World) {
        let given = self.alice.get(world, "com.atproto.identity.getRecommendedDidCredentials", "").ok();
        let url = format!("{}/data", self.alice.stranger.url());
        world.net.lock().unwrap().pages.insert(url, Ok((200, format!(r#"{{"did":"{}",{}"#, self.alice.did, &given.text()[1..]))));
    }

    /// What a part leaves: up to some key the repository is the file's, and behind it the old one. It is signed, its rows are those of its records, and what the
    /// server says of the account counts what there is. Gives the key.
    fn is_between(&self, world: &World) -> String {
        self.alice.signed(world);
        let records = self.alice.records(world);
        let last = self.new.keys().filter(|key| records.get(*key) == self.new.get(*key) && self.old.get(*key) != self.new.get(*key)).next_back().unwrap().clone();
        let mut expected: Records = self.new.range(..=last.clone()).map(|(key, record)| (key.clone(), record.clone())).collect();
        expected.extend(self.old.range(last.clone()..).filter(|(key, _)| **key != last).map(|(key, record)| (key.clone(), record.clone())));
        // Old records behind the last new one may be gone too.
        let gone: Vec<String> = expected.keys().filter(|key| !records.contains_key(*key)).cloned().collect();
        assert!(gone.iter().all(|key| self.old.contains_key(key) && !self.new.contains_key(key)));
        expected.retain(|key, _| records.contains_key(key));
        assert!(records == expected, "the records up to {last} aren't the file's, or those behind it not the old ones");
        assert!(!gone.iter().any(|key| expected.range(last.clone()..key.clone()).any(|(other, _)| *other != last)));

        let status = self.alice.get(world, STATUS, "").ok();
        assert_eq!(status.at("indexedRecords"), records.len().to_string());
        let named = [(0, "000000-one"), (1, "000000-two"), (1, "zz-last"), (2, "zz-more")];
        let mut uses: Vec<String> = named.iter().filter(|(_, rkey)| records.contains_key(&format!("{NOTE}/{rkey}")))
            .map(|(blob, rkey)| format!("x/{} {NOTE}/{rkey}", self.blobs[*blob].to_text())).collect();
        if records.contains_key(&format!("{NOTE}/zz-more")) {
            uses.push(format!("x/{} {NOTE}/zz-more", blob_cid(b"missing").to_text()));
        }
        uses.sort();
        let found: Vec<String> = self.alice.rows(world).into_iter().filter(|row| row.starts_with("x/")).collect();
        assert_eq!(found, uses);
        // What a new record names that hasn't come yet is still here.
        assert!([1, 2].iter().all(|blob| world.server.files.open(self.alice.number, &self.blobs[*blob]).is_ok()));
        last
    }

    /// The account is as the file says, and nothing is left of the import but that.
    fn is_done(&self, world: &World) {
        assert!(self.alice.records(world) == self.new);
        assert!(self.alice.head(world).data == self.theirs.head.unwrap().data);
        self.alice.signed(world);
        assert!(!self.is_begun(world));
        let text = |blob: usize| self.blobs[blob].to_text();
        let mut all = vec![format!("f/{}", text(1)), format!("f/{}", text(2)), format!("x/{} {NOTE}/zz-last", text(1)), format!("x/{} {NOTE}/zz-more", text(2))];
        all.push(format!("x/{} {NOTE}/zz-more", blob_cid(b"missing").to_text()));
        all.sort();
        let mut found = self.alice.rows(world);
        found.sort();
        assert_eq!(found, all);
        for blob in [1, 2] {
            let row = row(world, self.alice.number, format!("f/{}", text(blob)).as_bytes()).unwrap();
            assert!(!server::Blob::read(&row).unwrap().is_temporary);
        }
        assert_eq!([0, 1, 2].map(|blob| world.server.files.open(self.alice.number, &self.blobs[blob]).is_ok()), [false, true, true]);
        let status = self.alice.get(world, STATUS, "").ok();
        assert_eq!((status.at("indexedRecords"), status.at("expectedBlobs"), status.at("importedBlobs")), (self.new.len().to_string(), "3".into(), "2".into()));
        assert_eq!(status.at("repoBlocks"), self.theirs.blocks().len().to_string());
        nothing_is_left(world);
    }
}

/// No file, no hold, and no memory that isn't given back
pub fn nothing_is_left(world: &World) {
    let passing = world.server.config.blobs.join("passing");
    assert!(std::fs::read_dir(passing).map_or(0, |files| files.count()) == 0);
    assert_eq!((world.server.holds.count(), world.server.arrivals.count()), (0, 0));
    assert!(world.server.indexes.take(INDEXES).is_some());
}

/// The last word on whether an account can be used while an import is on its way
fn is_refused_activation(reply: Reply) {
    assert_eq!((reply.status, reply.at("error").as_str()), (400, "InvalidRequest"), "{}", reply.text());
    assert!(reply.at("message").starts_with("The repository isn't whole: an import of it has begun"), "{}", reply.text());
}

#[test]
fn a_large_repository_comes_in_the_order_of_its_keys() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    assert!(moving.file.len() > server::MOST_IMPORT);
    moving.settle(&world);
    let events = world.events().len();
    let mut job = moving.job();
    let (mut parts, mut last) = (0, String::new());
    loop {
        match go_on(&world, &mut job) {
            Came::Again => parts += 1,
            Came::End(reply) => break done(reply),
        }
        let now = moving.is_between(&world);
        assert!(now > last, "{now} comes after {last}");
        last = now;
        // Nobody can use it as it is, and another import can't come in between.
        assert!(moving.is_begun(&world));
        let state = moving.alice.state(&world);
        is_refused_activation(moving.activate(&world));
        moving.alice.import(&world, &moving.old_file).is(503, "NotEnoughResources", "Not Enough Resources");
        assert!(moving.alice.state(&world) == state);
    }
    assert!((3..10).contains(&parts), "{parts}");
    drop(job);
    moving.is_done(&world);
    // Nobody heard of any of that, as nobody follows it. Now they do.
    assert_eq!(world.events().len(), events);
    assert_eq!(moving.activate(&world).status, 200);
    assert!(world.events().len() > events);
}

#[test]
fn a_file_may_come_in_any_way() {
    let world = World::new();
    // It fits into memory, but what it writes doesn't fit into one batch: a block that many keys name.
    let moving = moving(&world, 100);
    let mut records = moving.new.clone();
    records.extend((0..30).map(|i| (format!("{NOTE}/a{i}"), note(&"x".repeat(1_900_000)))));
    let theirs = Elsewhere::with(&moving.alice.did, &records);
    let short = theirs.file();
    assert!(short.len() < 3_000_000);
    let large = Elsewhere::with(&moving.alice.did, &(0..20).map(|i| (format!("{NOTE}/{i:06}"), note(&format!("{i:03}{}", "y".repeat(1_800_000))))).collect());
    let large_file = large.file();
    for (file, data, how) in [
        (&short, theirs.head.unwrap().data, None),
        (&large_file, large.head.unwrap().data, Some(How::Chunked)),
        (&short, theirs.head.unwrap().data, Some(How::Chunked)),
        (&large_file, large.head.unwrap().data, Some(How::Length)),
        // One that is small enough comes at once.
        (&moving.old_file, Elsewhere::with(&moving.alice.did, &moving.old).head.unwrap().data, Some(How::Chunked)),
    ] {
        let mut job = match how {
            Some(how) => job_of(&moving.alice.token, file, how),
            None => Ask::upload(IMPORT, CAR, file).bearer(&moving.alice.token).job(),
        };
        let (reply, parts) = finish(&world, &mut job);
        drop(job);
        done(reply);
        assert_eq!(parts > 0, file.len() != moving.old_file.len(), "{parts} parts, {how:?}");
        assert!(moving.alice.head(&world).data == data && !moving.is_begun(&world));
        moving.alice.signed(&world);
        nothing_is_left(&world);
        // And one that ends too early changes nothing.
        let state = moving.alice.state(&world);
        let mut job = job_of(&moving.alice.token, file, How::Cut);
        let (reply, _) = finish(&world, &mut job);
        drop(job);
        reply.is(400, "InvalidRequest", "the body ended too early, or came too slowly");
        assert!(moving.alice.state(&world) == state);
        nothing_is_left(&world);
    }
}

#[test]
fn a_kill_after_any_part_costs_nothing_but_time() {
    let mut world = World::new();
    let moving = moving(&world, 1_800_000);
    let submits = |world: &World| world.server.store.standin_submits();
    let (reply, parts) = finish(&world, &mut moving.job());
    done(reply);
    moving.is_done(&world);
    let whole = (moving.alice.records(&world), rows(&world, moving.alice.number, ""));
    for killed in 1..=parts {
        // The account is as it was before.
        for bytes in [b"gone" as &[u8], b"stays", b"comes"] {
            world.ask(&Ask::upload(UPLOAD, "image/png", bytes).bearer(&moving.alice.token)).ok();
        }
        done(moving.alice.import(&world, &moving.old_file));
        world.ask(&Ask::upload(UPLOAD, "image/png", b"comes").bearer(&moving.alice.token)).ok();
        let mut job = moving.job();
        for _ in 0..killed {
            assert!(matches!(go_on(&world, &mut job), Came::Again));
        }
        let last = moving.is_between(&world);
        // Nothing gives anything back when a process dies, but here the next one may have the same memory.
        drop(job);
        world.restart(|_| ());
        assert!(moving.is_begun(&world) && moving.is_between(&world) == last);
        is_refused_activation({
            moving.settle(&world);
            moving.activate(&world)
        });
        let before = submits(&world);
        let (reply, rest) = finish(&world, &mut moving.job());
        done(reply);
        // It goes on where the other stopped.
        assert!(rest + killed <= parts + 1, "{killed} of {parts} parts, and then {rest}");
        assert_eq!(submits(&world) - before, rest as u64 + 1);
        moving.is_done(&world);
        // Only when the blobs came differs.
        let now = rows(&world, moving.alice.number, "");
        assert_eq!(now.iter().map(|row| &row.0).collect::<Vec<_>>(), whole.1.iter().map(|row| &row.0).collect::<Vec<_>>());
        assert!(moving.alice.records(&world) == whole.0);
    }
}

#[test]
fn another_file_may_come_after_a_kill() {
    // Whoever has lost the file can send any other, or an empty repository.
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    for records in [moving.old.clone(), Records::new(), notes(1000..1010)] {
        let mut job = moving.job();
        assert!(matches!(go_on(&world, &mut job), Came::Again) && matches!(go_on(&world, &mut job), Came::Again));
        drop(job);
        assert!(moving.is_begun(&world));
        done(moving.alice.import(&world, &Elsewhere::with(&moving.alice.did, &records).file()));
        assert!(moving.alice.records(&world) == records && !moving.is_begun(&world));
        moving.alice.signed(&world);
    }
    moving.settle(&world);
    assert_eq!(moving.activate(&world).status, 200);
}

#[test]
fn a_large_file_that_is_broken_changes_nothing() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    let state = moving.alice.state(&world);
    let refused = |what: &str, status: u16, file: &[u8], message: &str| {
        assert!(file.len() > server::MOST_IMPORT, "{what}");
        for how in [How::Length, How::Chunked] {
            let mut job = job_of(&moving.alice.token, file, how);
            let (reply, parts) = finish(&world, &mut job);
            drop(job);
            assert_eq!((reply.status, parts), (status, 0), "{what}: {}", reply.text());
            assert!(reply.at("message").starts_with(message), "{what}: {}", reply.text());
            assert!(moving.alice.state(&world) == state, "{what}: something changed");
            nothing_is_left(&world);
        }
    };
    let (head, blocks) = (moving.theirs.head.unwrap(), moving.theirs.blocks());
    let broken = "the CAR file ends too early, or one of its blocks isn't what its CID says";
    let mut no_car = moving.file.clone();
    no_car[1] ^= 1;
    refused("no CAR", 400, &no_car, "the body isn't a CAR file of version 1");
    refused("no root", 400, &file_of(&[], &blocks), "expected one root");
    refused("two roots", 400, &file_of(&[head.commit, head.data], &blocks), "expected one root");
    refused("too short", 400, &moving.file[..moving.file.len() - 1], broken);
    refused("more behind it", 400, &[&moving.file[..], b"\x05"].concat(), broken);
    refused("a block that isn't its CID's", 400, &{
        let mut file = moving.file.clone();
        let at = file.len() - 1;
        file[at] ^= 1;
        file
    }, broken);
    refused("the root isn't there", 400, &file_of(&[blob_cid(b"root")], &blocks), "the CAR lacks its root");
    refused("another DID", 400, &moving.theirs.file_with(|members| {
        members.iter_mut().filter(|member| member.0 == "did").for_each(|member| member.1 = Value::Text("did:plc:aaaaaaaaaaaaaaaaaaaaaaaa".into()));
    }, blocks.clone()), "this is the repository of another DID");
    // What is missing is the last of all, so by then everything else has been looked at.
    let without = |cid: Cid| {
        let mut blocks = blocks.clone();
        let before = blocks.len();
        blocks.retain(|block| block.0 != cid);
        assert_eq!(blocks.len(), before - 1);
        file_of(&[head.commit], &blocks)
    };
    let last = moving.new.last_key_value().unwrap();
    refused("the last record is missing", 400, &without(Cid::of(Codec::DagCbor, last.1)), &format!("Could not parse record at '{}'", last.0));
    let nodes: Vec<Cid> = {
        let mut walk = Walk::strict(head.data);
        std::iter::from_fn(|| walk.next(&moving.theirs).unwrap_or_else(|_| panic!("a broken tree"))).filter_map(|step| match step {
            Found::Node { cid, .. } => Some(cid),
            _ => None,
        }).collect()
    };
    assert!(nodes.len() > 1);
    refused("the last node is missing", 400, &without(*nodes.last().unwrap()), &format!("the CAR lacks the block {}", nodes.last().unwrap().to_text()));
    // A record that nobody could write here
    let mut more = blocks.clone();
    let much = note(&"z".repeat(2_000_000));
    more.push((Cid::of(Codec::DagCbor, &much), much));
    refused("a record is too long", 413, &file_of(&[head.commit], &more), "This repository is too large to be imported here: one of its blocks is longer");
    // And after all that the right one comes.
    done(finish(&world, &mut moving.job()).0);
    moving.is_done(&world);
}

/// So many large records that no batch has room for them
fn twenty() -> Vec<(Cid, Vec<u8>)> {
    (0..20).map(|i| note(&format!("{i:03}{}", "x".repeat(1_800_000)))).map(|block| (Cid::of(Codec::DagCbor, &block), block)).collect()
}

/// Imports a file with these, with one more key, which comes last, and with these blocks at its end.
fn import_with(world: &World, alice: &Mover, large: &[(Cid, Vec<u8>)], key: &str, value: Cid, blocks: Vec<(Cid, Vec<u8>)>) -> (Reply, usize) {
    let keys = large.iter().enumerate().map(|(i, one)| (format!("{NOTE}/{i:06}"), one.0)).chain([(key.to_string(), value)]);
    let file = named_as(&alice.did, keys, large.iter().cloned().chain(blocks).collect()).0;
    assert!(file.len() > server::MOST_IMPORT);
    let (reply, parts) = finish(world, &mut job_of(&alice.token, &file, How::Length));
    nothing_is_left(world);
    (reply, parts)
}

/// The index knows a block by the first 8 bytes of its digest, and anybody can make two that have the same: these took 6 seconds. One of them is missing then, but nobody ever gets the one
/// for the other. The same goes for a block that is there under a CID of another kind.
#[test]
fn two_blocks_with_the_same_first_bytes() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    done(alice.import(&world, &Elsewhere::with(&alice.did, &notes(0..10)).file()));
    let (large, key) = (twenty(), format!("{NOTE}/zz"));
    let [one, other] = ["6878ca5b32f1f967", "0bd384a70ac979bd"].map(|text| (Cid::of(Codec::DagCbor, &note(text)), note(text)));
    assert!(one.0.digest[..8] == other.0.digest[..8] && one.0.digest != other.0.digest);
    let state = alice.state(&world);
    let raw = (Cid::of(Codec::Raw, &one.1), one.1.clone());
    for (what, blocks) in [("the other one comes later", vec![one.clone(), other.clone()]), ("only the other one comes", vec![other.clone()]), ("as a blob", vec![raw])] {
        let (reply, parts) = import_with(&world, &alice, &large, &key, one.0, blocks);
        assert_eq!((reply.status, parts), (400, 0), "{what}: {}", reply.text());
        assert_eq!(reply.at("message"), format!("Could not parse record at '{key}'"), "{what}");
        assert!(alice.state(&world) == state, "{what}");
    }
    done(import_with(&world, &alice, &large, &key, one.0, vec![other, one.clone()]).0);
    assert!(alice.records(&world)[&key] == one.1);
}

/// A small file may not bring these either (moving.rs), but a large one is looked at by code of its own. What is wrong comes last, so by then everything else has been taken.
#[test]
fn a_large_file_brings_only_records() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    done(alice.import(&world, &Elsewhere::with(&alice.did, &notes(0..10)).file()));
    let large = twenty();
    let import = |key: &str, codec: Codec, block: &[u8]| {
        let last = (Cid::of(codec, block), block.to_vec());
        import_with(&world, &alice, &large, key, last.0, vec![last])
    };
    let state = alice.state(&world);
    let refused = |what: &str, key: &str, codec: Codec, block: &[u8], status: u16, message: &str| {
        let (reply, parts) = import(key, codec, block);
        assert_eq!((reply.status, parts), (status, 0), "{what}: {}", reply.text());
        assert!(reply.at("message").starts_with(message), "{what}: {}", reply.text());
        assert!(alice.state(&world) == state, "{what}: something changed");
    };
    let last = format!("{NOTE}/zz");
    for (what, block, codec) in [
        ("a text", encoded(&Value::Text("x".into())), Codec::DagCbor),
        ("a list", encoded(&Value::Array(vec![])), Codec::DagCbor),
        ("no CBOR", b"\xff\xff".to_vec(), Codec::DagCbor),
        ("two values", [note("a"), note("b")].concat(), Codec::DagCbor),
        ("a blob", note("a"), Codec::Raw),
    ] {
        refused(what, &last, codec, &block, 400, &format!("Could not parse record at '{last}'"));
    }
    // The longest key that a record may have here has 830 letters.
    let long = |length: usize| format!("{NOTE}/zz{}", "k".repeat(length - NOTE.len() - 3));
    refused("a long key", &long(831), Codec::DagCbor, &note("a"), 400, &format!("the key '{}' is too long", long(831)));
    // The same in a file that is looked at in memory
    let small = Elsewhere::with(&alice.did, &[(long(831), note("a"))].into_iter().collect()).file();
    alice.import(&world, &small).is(400, "InvalidRequest", &format!("the key '{}' is too long", long(831)));
    assert!(alice.state(&world) == state);
    // A record has a row for each blob that it names, and the longer its key the longer each of those. All of them go into one part.
    let names = |count: usize| {
        let blob = |i: usize| cbor::map(vec![("cid".to_string(), Value::Text(blob_cid(&i.to_le_bytes()).to_text())), ("mimeType".into(), Value::Text("image/png".into()))]).unwrap();
        encoded(&cbor::map(vec![("$type".into(), Value::Text(NOTE.into())), ("many".into(), Value::Array((0..count).map(blob).collect()))]).unwrap())
    };
    let too_many = "This repository is too large to be imported here: one of its records names too many files";
    refused("too many blobs", &long(500), Codec::DagCbor, &names(18_000), 413, too_many);
    // With a few less, and with the longest key, it goes in.
    done(import(&long(500), Codec::DagCbor, &names(13_000)).0);
    assert!(alice.records(&world)[&long(500)] == names(13_000));
    done(import(&long(830), Codec::DagCbor, &note("a")).0);
    assert!(alice.records(&world)[&long(830)] == note("a") && alice.records(&world).len() == 21);
}

/// The same keys and records in another tree: all of them in one node, though some belong higher up. The keys are in order, but nobody's repository has that root, and what would be made of
/// it here has another one. So it has to be refused before the first part, and not after the last.
#[test]
fn a_large_file_with_a_tree_of_the_wrong_shape() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    done(alice.import(&world, &Elsewhere::with(&alice.did, &notes(0..10)).file()));
    let state = alice.state(&world);
    let large = twenty();
    let keys: Vec<String> = (0..20).map(|i| format!("{NOTE}/{i:06}")).collect();
    let layers: HashSet<u32> = keys.iter().map(|key| hash::sha256(key.as_bytes())[0].leading_zeros() / 2).collect();
    assert!(layers.len() > 1);
    let entry = |(at, record): (usize, &(Cid, Vec<u8>))| {
        let before = if at == 0 { "" } else { &keys[at - 1] };
        let shared = keys[at].bytes().zip(before.bytes()).take_while(|(one, other)| one == other).count();
        let rest = Value::Bytes(keys[at].as_bytes()[shared..].to_vec());
        cbor::map(vec![("p".to_string(), Value::Int(shared as i64)), ("k".into(), rest), ("v".into(), Value::Link(record.0)), ("t".into(), Value::Null)]).unwrap()
    };
    let entries = large.iter().enumerate().map(entry);
    let node = encoded(&cbor::map(vec![("l".to_string(), Value::Null), ("e".into(), Value::Array(entries.collect()))]).unwrap());
    let root = Cid::of(Codec::DagCbor, &node);
    let theirs = Elsewhere::with(&alice.did, &Records::new());
    let blocks = [theirs.blocks()[0].clone(), (root, node)].into_iter().chain(large).collect();
    let file = theirs.file_with(|members| members.iter_mut().filter(|member| member.0 == "data").for_each(|member| member.1 = Value::Link(root)), blocks);
    let (reply, parts) = finish(&world, &mut job_of(&alice.token, &file, How::Length));
    assert_eq!((reply.status, parts), (400, 0), "{}", reply.text());
    assert!(reply.at("message").starts_with("invalid MST: "), "{}", reply.text());
    assert!(alice.state(&world) == state);
    nothing_is_left(&world);
}

/// All blocks have a place in the index, whose memory is asked for by the length of the file, but never for more than so many.
#[test]
fn a_file_of_too_many_blocks() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let state = alice.state(&world);
    let theirs = Elsewhere::with(&alice.did, &notes(0..10));
    let mut file = theirs.file();
    for i in 0..3_500_000u32 {
        let block = i.to_le_bytes();
        car::write_block(&Cid::of(Codec::Raw, &block), &block, &mut file);
    }
    let (mut job, mut turns) = (job_of(&alice.token, &file, How::Length), 0);
    let reply = loop {
        match turn(&world, &mut job) {
            Came::Again => turns += 1,
            Came::End(reply) => break reply,
        }
    };
    drop(job);
    reply.is(413, "PayloadTooLarge", "This repository is too large to be imported here: it has more than 3500000 blocks");
    // Each counts 200 beside its bytes, so that others have their turn after some 166,000 of them.
    assert!((21..25).contains(&turns), "{turns}");
    assert!(alice.state(&world) == state);
    nothing_is_left(&world);
}

#[test]
fn an_active_account_is_told_before_its_file_is_read() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    let change = |is_active: bool| crate::accounts::steps::change(&world, &moving.alice.did, |account| account.deactivated = if is_active { None } else { Some(1) });
    change(true);
    let state = moving.alice.state(&world);
    let too_large = |reply: Reply, words: &str| {
        assert_eq!((reply.status, reply.at("error").as_str()), (413, "PayloadTooLarge"), "{}", reply.text());
        assert!(reply.at("message").contains(words), "{}", reply.text());
        assert!(moving.alice.state(&world) == state);
    };
    let words = "Deactivate the account (com.atproto.server.deactivateAccount), send the file again, and activate the account when that has answered";
    let mut job = moving.job();
    let Step::Answer(response) = job.run(&world.server, Reads::Cached) else { panic!("it waits for the file") };
    too_large(crate::world::reply(response), words);
    drop(job);
    // Of one that doesn't say how long it is that can only be known afterwards.
    too_large(finish(&world, &mut job_of(&moving.alice.token, &moving.file, How::Chunked)).0, words);
    nothing_is_left(&world);
    // One that fits is as welcome as ever.
    let (reply, parts) = finish(&world, &mut job_of(&moving.alice.token, &moving.old_file, How::Chunked));
    done(reply);
    assert_eq!(parts, 0);
    change(false);
    // And this one is too long for everybody.
    let mut job = job_with(&moving.alice.token, ("Content-Length", (MOST_FILE + 1).to_string()), Incoming::standin(b"", false));
    let Step::Answer(response) = job.run(&world.server, Reads::Cached) else { panic!("it waits for the file") };
    let message = "This repository is too large to be imported here: its file may have 900 MB at the most";
    crate::world::reply(response).is(413, "PayloadTooLarge", message);
}

/// An operator went back to a program from before imports came in parts. That one ends the import and leaves the row that says that it isn't at its end.
#[test]
fn an_older_program_ends_an_import() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    moving.settle(&world);
    let number = moving.alice.number;
    let mut job = moving.job();
    let mut rows = Vec::new();
    for _ in 0..2 {
        while matches!(go_on(&world, &mut job), Came::Again) && row(&world, number, b"c/") == rows.last().cloned().flatten() {}
        rows.push(row(&world, number, b"c/"));
    }
    drop(job);
    is_refused_activation(moving.activate(&world));
    done(finish(&world, &mut moving.job()).0);
    // Each part has a row of its own, and none of them counts for the repository that is there now.
    assert!(rows[0].is_some() && rows[1].is_some() && rows[0] != rows[1]);
    for left in rows {
        let mut batch = crate::hose::batch();
        batch.meta.push((number, b"c/".to_vec(), left));
        assert!(world.server.store.submit(batch).is_ok());
        done(moving.activate(&world));
        assert!(!moving.is_begun(&world));
        crate::accounts::steps::change(&world, &moving.alice.did, |account| account.deactivated = Some(1));
    }
    assert!(moving.alice.records(&world) == moving.new);
}

#[test]
fn whoever_activates_first_stops_the_import() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    moving.settle(&world);
    // It has looked at everything, and is about to write its first part.
    let (server, did, number) = (world.server.clone(), moving.alice.did.clone(), moving.alice.number);
    world.server.store.standin_meanwhile(Box::new(move || {
        let mut account = server::Account::read(&server.store.view(number, Reads::Wait).unwrap().meta(b"a/").unwrap().unwrap()).unwrap();
        account.deactivated = None;
        let mut batch = crate::hose::batch();
        batch.meta.push((server.store.account(&did).unwrap(), b"a/".to_vec(), Some(account.write())));
        assert!(server.store.submit(batch).is_ok());
    }));
    let (reply, _) = finish(&world, &mut moving.job());
    assert_eq!(reply.status, 413, "{}", reply.text());
    assert!(reply.at("message").contains("Deactivate the account"));
    assert!(!moving.is_begun(&world) && moving.alice.records(&world) == moving.old);

    // The other way round: whoever activates has seen no import, and then its first part comes.
    crate::accounts::steps::change(&world, &moving.alice.did, |account| account.deactivated = Some(1));
    let (server, coming) = (world.server.clone(), std::sync::Mutex::new(moving.job()));
    world.server.store.standin_meanwhile(Box::new(move || {
        let mut job = coming.into_inner().unwrap();
        let (mut reads, submits) = (Reads::Cached, server.store.standin_submits());
        loop {
            match job.run(&server, reads) {
                Step::Cold => reads = Reads::Wait,
                Step::Receive => {
                    assert!(job.receive(&server).is_ok());
                    reads = Reads::Cached;
                }
                Step::Again if server.store.standin_submits() > submits => return,
                Step::Again => {}
                _ => panic!("it needs something else"),
            }
        }
    }));
    is_refused_activation(moving.activate(&world));
    assert!(moving.is_begun(&world));
    let account = server::Account::read(&row(&world, number, b"a/").unwrap()).unwrap();
    assert!(account.deactivated.is_some());
}

/// The row of an import says when it began, for whoever looks at an account that can't be activated. A file that comes again goes on with that import, but after a new password it is another
/// one, even if it is the same file.
#[test]
fn when_an_import_began() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    let number = moving.alice.number;
    let began = || {
        let Value::Map(members) = decode(&row(&world, number, b"c/").unwrap()) else { panic!() };
        members.into_iter().find(|member| member.0 == "began").unwrap().1
    };
    let long_ago = || {
        let Value::Map(mut members) = decode(&row(&world, number, b"c/").unwrap()) else { panic!() };
        members.iter_mut().filter(|member| member.0 == "began").for_each(|member| member.1 = Value::Int(5));
        crate::accounts::steps::put(&world, number, vec![(b"c/".to_vec(), Some(encoded(&cbor::map(members).unwrap())))]);
    };
    // As much of it as one part
    let part = |token: &str| {
        let head = moving.alice.head(&world).commit;
        let mut job = job_of(token, &moving.file, How::Length);
        while moving.alice.head(&world).commit == head {
            assert!(matches!(go_on(&world, &mut job), Came::Again));
        }
    };
    let now = now_ms() as i64;
    part(&moving.alice.token);
    assert!(matches!(began(), Value::Int(at) if at >= now));
    long_ago();
    part(&moving.alice.token);
    assert!(matches!(began(), Value::Int(5)));
    crate::accounts::steps::change(&world, &moving.alice.did, |account| account.epoch += 1);
    part(&session(&world, &moving.alice.did, 1000));
    assert!(matches!(began(), Value::Int(at) if at >= now));
}

/// What is written was made from the account's key and from the row of its import too, so it isn't written if one of them has changed meanwhile. Today neither changes alone: whoever
/// activates an account writes its own row, which every request expects (`Job::submit`), and another import makes a commit, which the store compares. So this does it by hand.
#[test]
fn a_part_expects_the_key_and_the_import_as_they_were() {
    // Nothing is made from the password's row. So with that one the same steps show what a batch does that doesn't mind.
    for (key, is_minded) in [(b"k/sign" as &'static [u8], true), (b"c/", true), (b"p/", false)] {
        let world = World::new();
        let moving = moving(&world, 1_800_000);
        let (number, name) = (moving.alice.number, String::from_utf8_lossy(key));
        // It is written as it was, right before the next batch.
        let meanwhile = || {
            let server = world.server.clone();
            world.server.store.standin_meanwhile(Box::new(move || {
                let mut batch = crate::hose::batch();
                batch.meta.push((number, key.to_vec(), server.store.view(number, Reads::Wait).unwrap().meta(key).unwrap()));
                assert!(server.store.submit(batch).is_ok());
            }));
        };
        let mut job = moving.job();
        assert!(matches!(go_on(&world, &mut job), Came::Again) && moving.is_begun(&world));
        let (before, submits) = (moving.alice.head(&world).commit, world.server.store.standin_submits());
        meanwhile();
        assert!(matches!(go_on(&world, &mut job), Came::Again));
        assert_eq!(world.server.store.standin_submits(), submits + 2, "{name}");
        assert_eq!(moving.alice.head(&world).commit == before, is_minded, "{name}");
        done(finish(&world, &mut job).0);
        drop(job);
        moving.is_done(&world);

        // One that is a single batch does the same.
        let submits = world.server.store.standin_submits();
        meanwhile();
        done(moving.alice.import(&world, &moving.old_file));
        assert_eq!(world.server.store.standin_submits(), submits + if is_minded { 3 } else { 2 }, "{name}");
        assert!(moving.alice.records(&world) == moving.old);
    }
}

#[test]
fn an_import_looks_again_if_somebody_else_writes() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    let count = AtomicU32::new(0);
    // As if somebody wrote with a session of the account, which only one that is active can.
    let write = || {
        let active = |is_active: bool| crate::accounts::steps::change(&world, &moving.alice.did, |account| account.deactivated = if is_active { None } else { Some(1) });
        active(true);
        // One comes before all that is done already, and one behind.
        for rkey in ["000000-0", "zzz"] {
            let rkey = format!("{rkey}{}", count.fetch_add(1, Ordering::Relaxed));
            let body = format!(r#"{{"repo":"{}","collection":"{NOTE}","rkey":"{rkey}","record":{{"$type":"{NOTE}"}}}}"#, moving.alice.did);
            world.ask(&Ask::post("com.atproto.repo.createRecord", &body).bearer(&moving.alice.token)).ok();
        }
        active(false);
    };
    let mut job = moving.job();
    assert!(matches!(go_on(&world, &mut job), Came::Again));
    write();
    assert!(matches!(go_on(&world, &mut job), Came::Again));
    done(finish(&world, &mut job).0);
    drop(job);
    moving.is_done(&world);

    // Whoever does it after each part keeps it from its end, but not for ever, and what is there then is a repository all the same.
    done(moving.alice.import(&world, &moving.old_file));
    world.ask(&Ask::upload(UPLOAD, "image/png", b"comes").bearer(&moving.alice.token)).ok();
    let mut job = moving.job();
    let mut rounds = 0;
    let reply = loop {
        match go_on(&world, &mut job) {
            Came::Again => write(),
            Came::End(reply) => break reply,
        }
        rounds += 1;
    };
    drop(job);
    reply.is(503, "NotEnoughResources", "Not Enough Resources");
    assert_eq!(rounds, 4);
    assert!(moving.is_begun(&world));
    moving.alice.signed(&world);
    nothing_is_left(&world);
    done(finish(&world, &mut moving.job()).0);
    assert!(moving.alice.records(&world) == moving.new && !moving.is_begun(&world));
}

#[test]
fn a_part_that_the_store_does_not_take_is_made_again() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    // It is full before anything is written, so nothing is.
    let state = moving.alice.state(&world);
    world.server.store.standin_full(true);
    let mut job = moving.job();
    let (reply, _) = finish(&world, &mut job);
    drop(job);
    reply.is(503, "NotEnoughResources", "Not Enough Resources");
    world.server.store.standin_full(false);
    assert!(moving.alice.state(&world) == state);
    nothing_is_left(&world);
    // On the way it waits, and whether that part was the last or not makes no difference.
    let mut job = moving.job();
    let mut parts = 0;
    let reply = loop {
        world.server.store.standin_conflicts(1);
        assert!(matches!(go_on(&world, &mut job), Came::Again), "a conflict sends it behind the others");
        world.server.store.standin_full(parts > 0);
        let came = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(300));
                world.server.store.standin_full(false);
            });
            go_on(&world, &mut job)
        });
        match came {
            Came::Again => parts += 1,
            Came::End(reply) => break reply,
        }
        moving.is_between(&world);
    };
    drop(job);
    done(reply);
    assert!((3..10).contains(&parts), "{parts}");
    moving.is_done(&world);
}

/// The same while the log's next file isn't there, but for that the first part waits too. Once something is written it waits for longer than others do.
#[test]
fn an_import_waits_for_the_next_file() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    let mut job = moving.job();
    let mut parts = 0;
    let reply = loop {
        world.server.store.standin_not_yet(true);
        let wait = std::time::Duration::from_millis(if parts == 1 { 6000 } else { 200 });
        let came = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(wait);
                world.server.store.standin_not_yet(false);
            });
            go_on(&world, &mut job)
        });
        match came {
            Came::Again => parts += 1,
            Came::End(reply) => break reply,
        }
        moving.is_between(&world);
    };
    drop(job);
    done(reply);
    assert!((3..10).contains(&parts), "{parts}");
    moving.is_done(&world);
}

/// It waited for the file, and then for longer than that may take because the store had much to do. If a file is missing again after that, it waits as if it were the first time.
#[test]
fn time_behind_others_is_no_time_without_a_file() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    let store = &world.server.store;
    let mut job = moving.job();
    store.standin_not_yet(true);
    let mut reads = Reads::Cached;
    loop {
        match job.run(&world.server, reads) {
            Step::Cold => reads = Reads::Wait,
            Step::Receive => job.receive(&world.server).unwrap_or_else(|_| panic!("it doesn't come")),
            Step::Again => {}
            Step::Later(_) => break,
            _ => panic!("it needs something else"),
        }
    }
    store.standin_tail(202_000_000);
    let since = std::time::Instant::now();
    while since.elapsed() < std::time::Duration::from_millis(5200) {
        assert!(matches!(job.run(&world.server, Reads::Wait), Step::Again));
    }
    store.standin_tail(0);
    for _ in 0..4 {
        loop {
            match job.run(&world.server, Reads::Wait) {
                Step::Again => {}
                Step::Later(pause) => break std::thread::sleep(pause),
                Step::Answer(response) => panic!("{}", crate::world::reply(response).text()),
                _ => panic!("it needs something else"),
            }
        }
    }
    store.standin_not_yet(false);
    done(finish(&world, &mut job).0);
    drop(job);
    moving.is_done(&world);
}

#[test]
fn an_import_waits_for_the_store_and_for_memory() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    let submits = || world.server.store.standin_submits();
    let before = submits();
    let waits = |job: &mut Job| {
        let now = submits();
        for _ in 0..5 {
            assert!(matches!(turn(&world, job), Came::Again));
            assert_eq!(submits(), now, "it doesn't wait");
        }
    };
    // Others have all the memory. This one waits with its file, and says nothing to whoever sent it.
    let mut others = world.server.indexes.take(INDEXES).unwrap();
    let mut job = moving.job();
    waits(&mut job);
    // So much of it is there again that one of the largest would fit.
    others.shrink(INDEXES - 110_000_000);
    assert!(matches!(go_on(&world, &mut job), Came::Again));
    assert_eq!(submits(), before + 1);
    // It has taken what it needs, which is far less than what the largest does.
    assert!(world.server.indexes.take(109_000_000).is_some());
    drop(others);
    // The store has more to write than it likes, but not so much yet that it refuses what others write.
    world.server.store.standin_tail(202_000_000);
    waits(&mut job);
    // One that comes in one batch waits too.
    let bob = Mover::new(&world, "bob");
    let mut small = Ask::upload(IMPORT, CAR, &Elsewhere::with(&bob.did, &notes(0..5)).file()).bearer(&bob.token).job();
    waits(&mut small);
    world.server.store.standin_tail(201_000_000);
    done(finish(&world, &mut small).0);
    done(finish(&world, &mut job).0);
    drop((job, small));
    moving.is_done(&world);
}

#[test]
fn a_large_import_is_paid_for_before_its_first_part() {
    let mut world = World::new();
    let moving = moving(&world, 1_800_000);
    let used = |world: &World| world.server.limits.used(moving.alice.number, false);
    world.restart(|config| config.has_rate_limits = true);
    let mut job = moving.job();
    // The file costs a point for each 200 KB, looking at it one for each 2 MB, by strides, and what it writes one for each 20 KB.
    let (read, looked) = ((moving.file.len() / 10).div_ceil(20_000) as u32, 3 * STRIDE_COSTS);
    assert!(matches!(go_on(&world, &mut job), Came::Again));
    let paid = used(&world);
    let written = looked + moving.file.len().div_ceil(20_000) as u32;
    assert!((written..written + written / 20).contains(&paid), "{paid} for {written}");
    done(finish(&world, &mut job).0);
    drop(job);
    assert_eq!(used(&world), paid, "a part cost something");
    // Its other writes cost nothing of that, and this none of what they cost.
    assert_eq!(world.server.limits.used(moving.alice.number, true), 0);
    // The same once more changes nothing, and is looked at all the same.
    done(finish(&world, &mut moving.job()).0);
    assert_eq!(used(&world) - paid, read + looked);

    // If others come first each time, nothing is written, and it costs what it costs to look at the file.
    done(moving.alice.import(&world, &moving.old_file));
    world.restart(|config| config.has_rate_limits = true);
    world.server.store.standin_conflicts(9);
    finish(&world, &mut moving.job()).0.is(503, "NotEnoughResources", "Not Enough Resources");
    assert_eq!(used(&world), read + looked);
    assert!(!moving.is_begun(&world));

    // With fewer points than all of it costs, not even the first part comes, and the file has been read.
    world.restart(|config| config.has_rate_limits = true);
    use_up(&world, &moving.alice, false, paid - looked);
    let (state, before) = (moving.alice.state(&world), used(&world));
    assert!(30_000 - before > read + looked);
    let (reply, parts) = finish(&world, &mut moving.job());
    reply.is(429, "RateLimitExceeded", "Rate Limit Exceeded");
    assert_eq!(parts, 0);
    assert!(moving.alice.state(&world) == state && !moving.is_begun(&world));
    // With fewer than the file costs, nobody reads it.
    world.restart(|config| config.has_rate_limits = true);
    use_up(&world, &moving.alice, false, read);
    let mut job = moving.job();
    assert!(matches!(job.run(&world.server, Reads::Cached), Step::Receive));
    assert!(job.receive(&world.server).is_err());
}

// ---- What a look costs

/// What the looks of this server have come to: bytes hashed, bytes read, keys, and values in records
fn looked(world: &World) -> [u64; 4] {
    let looked = &world.server.looked;
    [&looked.hashed, &looked.read, &looked.keys, &looked.values].map(|count| count.load(std::sync::atomic::Ordering::Relaxed))
}

/// The same in one number, by which a stride ends and is paid for
fn work(world: &World) -> u64 {
    let [hashed, read, keys, values] = looked(world);
    hashed + read + 1000 * keys + 25 * values
}

/// The file of a repository with so many keys, which have these records in turns. Nobody has to hash a record for each key.
fn named_often(did: &str, keys: usize, records: &[Vec<u8>]) -> (Vec<u8>, Vec<(Cid, Vec<u8>)>) {
    let cids: Vec<Cid> = records.iter().map(|record| Cid::of(Codec::DagCbor, record)).collect();
    named(did, &(0..keys).map(|i| cids[i % cids.len()]).collect::<Vec<_>>(), cids.into_iter().zip(records.iter().cloned()).collect())
}

/// The file of a repository whose keys have these values, with these records in it
fn named(did: &str, values: &[Cid], records: Vec<(Cid, Vec<u8>)>) -> (Vec<u8>, Vec<(Cid, Vec<u8>)>) {
    named_as(did, values.iter().enumerate().map(|(i, cid)| (format!("{NOTE}/{i:06}"), *cid)), records)
}

fn named_as(did: &str, values: impl Iterator<Item = (String, Cid)>, records: Vec<(Cid, Vec<u8>)>) -> (Vec<u8>, Vec<(Cid, Vec<u8>)>) {
    let theirs = Elsewhere::with(did, &Records::new());
    let (mut tree, mut nodes) = (mst::Tree::empty(), Vec::new());
    for (key, cid) in values {
        assert!(tree.put(&theirs, key.as_bytes(), cid).is_ok());
    }
    let data = tree.finish(&mut nodes);
    let mut blocks = vec![theirs.blocks()[0].clone()];
    blocks.extend(nodes);
    blocks.extend(records);
    let file = theirs.file_with(|members| members.iter_mut().filter(|member| member.0 == "data").for_each(|member| member.1 = Value::Link(data)), blocks.clone());
    (file, blocks)
}

fn length_of(blocks: &[(Cid, Vec<u8>)]) -> u64 {
    blocks.iter().map(|block| block.1.len() as u64).sum()
}

/// The points that come by the hour, in bytes of what is written
const HOUR: u64 = 30_000 * 20_000;

/// Small files that would keep the thread busy for long: a large record that thousands of keys name, a few of them, and one that names thousands of files. Each block is hashed once, each
/// stride is paid for before it is made and is no longer than others may have to wait, and it ends when it is clear that nobody has the points for it.
#[test]
fn a_look_costs_what_it_does() {
    let large = |i: usize| note(&format!("{i}{}", "x".repeat(1_000_000)));
    let files: Vec<Cid> = (0..3000u32).map(|i| blob_cid(&i.to_le_bytes())).collect();
    for (what, records) in [("one record", vec![large(0)]), ("five records", (0..5).map(large).collect()), ("a record with many files", vec![picture(&files, None)])] {
        let mut world = World::new();
        let alice = Mover::new(&world, "alice");
        with_limits(&mut world);
        let (file, blocks) = named_often(&alice.did, 10_000, &records);
        assert!(file.len() < 10_000_000, "{what}");
        let read = ((file.len() / 10).div_ceil(20_000) as u32).max(1);
        let state = alice.state(&world);
        let mut job = job_of(&alice.token, &file, How::Length);
        let (mut turns, mut before) = (0, 0);
        let reply = loop {
            let came = turn(&world, &mut job);
            // The last run may only have found out that it can't go on.
            let (work, strides) = (work(&world), u64::from((world.server.limits.used(alice.number, false).saturating_sub(read)) / STRIDE_COSTS));
            assert!(work <= strides * STRIDE + 3_000_000, "{what}: {work} for {strides} strides");
            assert!(work - before <= STRIDE + 3_000_000, "{what}: {} at once", work - before);
            before = work;
            match came {
                Came::Again => turns += 1,
                Came::End(reply) => break reply,
            }
        };
        reply.is(413, "PayloadTooLarge", "This repository is too large to be imported here: it would take more than 600 MB");
        drop(job);
        assert!(turns > 5 && alice.state(&world) == state, "{what}: {turns}");
        let [hashed, read_, ..] = looked(&world);
        assert_eq!(hashed, length_of(&blocks[1..]) + commit_length(&file), "{what}");
        assert!(read_ <= HOUR + STRIDE, "{what}: {read_} bytes read");
        nothing_is_left(&world);

        // Whoever has fewer points finds that out sooner, and has none then.
        with_limits(&mut world);
        use_up(&world, &alice, false, 5000);
        let (used, first) = (world.server.limits.used(alice.number, false), work(&world));
        let (reply, parts) = finish(&world, &mut job_of(&alice.token, &file, How::Length));
        reply.is(429, "RateLimitExceeded", "Rate Limit Exceeded");
        assert!(parts == 0 && alice.state(&world) == state);
        assert!(work(&world) - first <= u64::from(30_000 - used) * 20_000 + 2 * STRIDE, "{what}: {}", work(&world) - first);
        alice.import(&world, &Elsewhere::with(&alice.did, &Records::new()).file()).is(429, "RateLimitExceeded", "Rate Limit Exceeded");
        nothing_is_left(&world);
    }
}

/// With small records most of a look goes into the keys, and not into bytes. Others have their turn all the same.
#[test]
fn a_key_costs_more_than_its_bytes() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let (file, _) = named_often(&alice.did, 130_000, &[note(&"x".repeat(200))]);
    let mut job = job_of(&alice.token, &file, How::Length);
    let (mut turns, mut before) = (0, 0);
    while row(&world, alice.number, b"c/").is_none() {
        assert!(matches!(turn(&world, &mut job), Came::Again));
        // The one that writes the first part has looked at the records of that again.
        if row(&world, alice.number, b"c/").is_none() {
            let work = work(&world);
            assert!(work - before <= STRIDE + 3_000_000, "{} at once", work - before);
            (turns, before) = (turns + 1, work);
        }
    }
    assert!(before > 130_000_000 && turns >= 4, "{before} in {turns}");
}

/// The same for a part: it ends before it is full if looking at its records takes long.
#[test]
fn a_part_with_many_values_is_a_short_one() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let numbers = Value::Array(vec![Value::Int(0); 480_000]);
    let record = encoded(&cbor::map(vec![("a".to_string(), numbers), ("$type".to_string(), Value::Text(NOTE.to_string()))]).unwrap());
    let (file, _) = named_often(&alice.did, 70, std::slice::from_ref(&record));
    let mut job = job_of(&alice.token, &file, How::Length);
    let (mut parts, mut before) = (0, 0);
    let reply = loop {
        let (head, came) = (alice.head(&world).commit, turn(&world, &mut job));
        let work = work(&world);
        // One of these records is 12.5 million, and 8 MB of them would be 210 million.
        assert!(work - before <= 4 * STRIDE + 16_000_000, "{} at once", work - before);
        (parts, before) = (parts + usize::from(alice.head(&world).commit != head), work);
        match came {
            Came::Again => {}
            Came::End(reply) => break reply,
        }
    };
    drop(job);
    done(reply);
    assert!(parts >= 5 && alice.records(&world).len() == 70 && alice.records(&world).values().all(|one| *one == record), "{parts}");
    nothing_is_left(&world);
}

/// A record of half a megabyte can have 480,000 values in it, and to read those takes 25 times as long as to hash it. Many keys name one, and the last key names nothing, so none of it is
/// ever written, and paid for. Whoever wants the thread has it after every fourth. In front of that, one batch is tried, and reads such a record once.
#[test]
fn a_record_of_many_values_costs_more_than_its_bytes() {
    let mut world = World::new();
    let alice = Mover::new(&world, "alice");
    with_limits(&mut world);
    let arrays = Value::Array((0..240_000).map(|_| Value::Array(vec![Value::Int(0)])).collect());
    let mut record = Vec::new();
    cbor::encode(&cbor::map(vec![("a".to_string(), arrays), ("$type".to_string(), Value::Text(NOTE.to_string()))]).unwrap(), &mut record);
    // The array and all that is in it, and the text
    let count = 480_000 + 2;
    let cid = Cid::of(Codec::DagCbor, &record);
    let mut values = vec![cid; 90];
    values[89] = Cid::of(Codec::DagCbor, b"not in the file");
    let (file, _) = named(&alice.did, &values, vec![(cid, record)]);
    assert!(file.len() < 600_000);
    let state = alice.state(&world);
    let mut job = job_of(&alice.token, &file, How::Length);
    let (mut turns, mut before) = (0, 0);
    let reply = loop {
        let came = turn(&world, &mut job);
        let values = looked(&world)[3];
        assert!(values - before <= 4 * count, "{} at once", values - before);
        before = values;
        match came {
            Came::Again => turns += 1,
            Came::End(reply) => break reply,
        }
    };
    reply.is(400, "InvalidRequest", &format!("Could not parse record at '{NOTE}/000089'"));
    drop(job);
    assert_eq!(before, 89 * count);
    assert!(turns >= 23 && alice.state(&world) == state, "{turns}");
    assert!(world.server.limits.used(alice.number, false) >= 23 * STRIDE_COSTS);
    nothing_is_left(&world);
}

/// The same for what is taken: neither the look nor what is written hashes a block of the file again.
#[test]
fn a_block_is_hashed_once() {
    let mut world = World::new();
    let alice = Mover::new(&world, "alice");
    with_limits(&mut world);
    let large = note(&"x".repeat(1_000_000));
    let (file, blocks) = named_often(&alice.did, 60, std::slice::from_ref(&large));
    let mut job = job_of(&alice.token, &file, How::Length);
    let (reply, parts) = finish(&world, &mut job);
    drop(job);
    done(reply);
    assert!(parts > 5 && alice.records(&world).values().all(|record| *record == large) && alice.records(&world).len() == 60);
    assert_eq!(looked(&world)[0], length_of(&blocks[1..]) + commit_length(&file));
    let used = u64::from(world.server.limits.used(alice.number, false));
    let written = 60_000_000 / 20_000;
    assert!((written..written + 200).contains(&used), "{used}");
    nothing_is_left(&world);
}

/// The first block of a file is its commit.
fn commit_length(file: &[u8]) -> u64 {
    let mut reader = car::Reader::new(file).unwrap_or_else(|_| panic!("no CAR"));
    reader.next().unwrap_or_else(|_| panic!("no block")).unwrap().1.len() as u64
}

/// A node that a tree has in many places can't be right, as its keys come once. That is clear at the second place, and not after all of them.
#[test]
fn a_node_that_is_named_from_many_places() {
    let mut world = World::new();
    let alice = Mover::new(&world, "alice");
    with_limits(&mut world);
    let layer = |key: &str| hash::sha256(key.as_bytes())[0].leading_zeros() / 2;
    let text = |i: usize| format!("{NOTE}/{i:07}");
    let below: Vec<String> = (0..).map(text).filter(|key| layer(key) == 0).take(1000).collect();
    let above: Vec<String> = (100_000..).map(text).filter(|key| layer(key) == 1).take(2000).collect();
    let record = (Cid::of(Codec::DagCbor, &note("a")), note("a"));
    let node = |keys: &[String], left: Option<Cid>, right: Option<Cid>| {
        let link = |cid: Option<Cid>| cid.map_or(Value::Null, Value::Link);
        let entry = |(at, key): (usize, &String)| {
            let before = if at == 0 { "" } else { &keys[at - 1] };
            let shared = key.bytes().zip(before.bytes()).take_while(|(one, other)| one == other).count();
            let members = vec![
                ("p".to_string(), Value::Int(shared as i64)), ("k".into(), Value::Bytes(key.as_bytes()[shared..].to_vec())),
                ("v".into(), Value::Link(record.0)), ("t".into(), link(right)),
            ];
            cbor::map(members).unwrap()
        };
        let members = vec![("l".to_string(), link(left)), ("e".into(), Value::Array(keys.iter().enumerate().map(entry).collect()))];
        let block = encoded(&cbor::map(members).unwrap());
        (Cid::of(Codec::DagCbor, &block), block)
    };
    let low = node(&below, None, None);
    let root = node(&above, Some(low.0), Some(low.0));
    let theirs = Elsewhere::with(&alice.did, &Records::new());
    // It has more than one batch has room for, so that it isn't looked at in memory.
    let more = (0..18u8).map(|i| (blob_cid(&vec![i; 1_900_000]), vec![i; 1_900_000]));
    let blocks: Vec<(Cid, Vec<u8>)> = [theirs.blocks()[0].clone(), root.clone(), low, record.clone()].into_iter().chain(more).collect();
    let file = theirs.file_with(|members| members.iter_mut().filter(|member| member.0 == "data").for_each(|member| member.1 = Value::Link(root.0)), blocks.clone());
    assert!(file.len() > server::MOST_IMPORT);
    let state = alice.state(&world);
    let (reply, parts) = finish(&world, &mut job_of(&alice.token, &file, How::Length));
    assert_eq!((reply.status, parts), (400, 0), "{}", reply.text());
    assert!(reply.at("message").starts_with("invalid MST: the keys aren't in order, or a node is there twice"), "{}", reply.text());
    assert!(alice.state(&world) == state);
    let [hashed, read, keys, _] = looked(&world);
    assert_eq!(hashed, length_of(&blocks[1..]) + commit_length(&file));
    assert!(keys <= 1002 && read <= length_of(&blocks[1..3]) * 3, "{keys} keys and {read} bytes");
    nothing_is_left(&world);
}

/// While one file is looked at that takes many strides, another account's import comes and goes.
#[test]
fn a_long_look_lets_others_go_first() {
    let world = World::new();
    let (alice, bob) = (Mover::new(&world, "alice"), Mover::new(&world, "bob"));
    let mut long = job_of(&alice.token, &named_often(&alice.did, 200, &[note(&"x".repeat(1_000_000))]).0, How::Length);
    for _ in 0..3 {
        assert!(matches!(turn(&world, &mut long), Came::Again));
    }
    let records = notes(0..100);
    let mut short = Ask::upload(IMPORT, CAR, &Elsewhere::with(&bob.did, &records).file()).bearer(&bob.token).job();
    let submits = world.server.store.standin_submits();
    assert!(matches!(turn(&world, &mut short), Came::End(Reply { status: 200, .. })));
    assert_eq!((bob.records(&world), world.server.store.standin_submits()), (records, submits + 1));
    done(finish(&world, &mut long).0);
    assert_eq!(alice.records(&world).len(), 200);
}

/// So many bytes are free on the disk that has this world's files.
fn free(world: &World) -> u64 {
    let folder = world.server.config.blobs.parent().unwrap();
    let output = std::process::Command::new("df").args(["--output=avail", "-B1"]).arg(folder).output().unwrap();
    String::from_utf8(output.stdout).unwrap().lines().nth(1).unwrap().trim().parse().unwrap()
}

/// The disk has to have room for all that an import would write, before it writes any of it.
#[test]
fn an_import_that_the_disk_has_no_room_for() {
    let mut world = World::new();
    let alice = Mover::new(&world, "alice");
    let large = [note(&"x".repeat(1_000_000))];
    // The files are small, and one of them would write 3 GB. How much is free is told here, as others use this disk too: once somebody removed some GB between a look at it and the import.
    store::standin_free(10_000_000_000);
    let left = 8_500_000_000;
    let state = alice.state(&world);
    for (keep_free, keys, status) in [(u64::MAX, 40, 503), (left, 3000, 503), (left, 40, 200)] {
        world.restart(|config| config.keep_free = keep_free);
        // Whether the file comes slowly or at once
        for how in [None, Some(How::Length)] {
            let file = named_often(&alice.did, keys, &large).0;
            let mut job = match how {
                Some(how) => job_of(&alice.token, &file, how),
                None => Ask::upload(IMPORT, CAR, &file).bearer(&alice.token).job(),
            };
            let reply = finish(&world, &mut job).0;
            assert_eq!(reply.status, status, "{keys} keys: {}", reply.text());
            assert!(status == 200 || alice.state(&world) == state);
        }
    }
    // One that is one batch needs room too.
    let state = alice.state(&world);
    world.restart(|config| config.keep_free = u64::MAX);
    alice.import(&world, &Elsewhere::with(&alice.did, &notes(0..10)).file()).is(503, "NotEnoughResources", "Not Enough Resources");
    assert!(alice.state(&world) == state);
}

/// Whoever doesn't say how long the file is may send no more than anybody else. These are cut off too, one after as much as there may be, and one after more.
#[test]
fn a_file_that_goes_on_and_on() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let state = alice.state(&world);
    let piece = MOST_FILE as usize / 200;
    for (pieces, status, message) in [(200, 400, "the body ended too early"), (201, 413, "This repository is too large to be imported here: its file may have 900 MB at the most")] {
        let mut job = job_with(&alice.token, ("Transfer-Encoding", "chunked".into()), Incoming::standin_often(vec![0; piece], pieces));
        let reply = finish(&world, &mut job).0;
        drop(job);
        assert_eq!(reply.status, status, "{}", reply.text());
        assert!(reply.at("message").starts_with(message), "{}", reply.text());
        assert!(alice.state(&world) == state);
        nothing_is_left(&world);
    }
}

/// Nor does the file itself fill the disk: nothing of it is taken if its head says that it is too long for that, and otherwise as much as there is room for. All of these bodies are
/// cut off, so whoever gets that far has another answer.
#[test]
fn a_file_that_the_disk_has_no_room_for() {
    let mut world = World::new();
    let alice = Mover::new(&world, "alice");
    let state = alice.state(&world);
    store::standin_free(10_000_000_000);
    let zeros = vec![0; 40_000_000];
    for (room, length, came, is_full) in [
        (45_000_000, Some(60_000_000), 1000, true),
        (45_000_000, Some(44_000_000), 1000, false),
        // Without a length it is asked for each 32 MiB that have come.
        (20_000_000, None, 40_000_000, true),
        (20_000_000, None, 30_000_000, false),
        (45_000_000, None, 40_000_000, false),
    ] {
        world.restart(|config| config.keep_free = 10_000_000_000 - room);
        let header = length.map_or(("Transfer-Encoding", "chunked".to_string()), |length: usize| ("Content-Length", length.to_string()));
        let reply = finish(&world, &mut job_with(&alice.token, header, Incoming::standin(&zeros[..came], false))).0;
        assert_eq!(reply.status, if is_full { 503 } else { 400 }, "{room} {length:?} {came}: {}", reply.text());
        assert!(alice.state(&world) == state);
        nothing_is_left(&world);
    }
}

/// The disk itself says how much is free. The two bounds are far from that, by a twentieth of it, as it changes meanwhile.
#[test]
fn an_import_asks_the_disk() {
    let mut world = World::new();
    let alice = Mover::new(&world, "alice");
    let free = free(&world);
    for (keep_free, status) in [(free + free / 20, 503), (free - free / 20, 200)] {
        world.restart(|config| config.keep_free = keep_free);
        let reply = alice.import(&world, &Elsewhere::with(&alice.did, &notes(0..10)).file());
        assert_eq!(reply.status, status, "{}", reply.text());
    }
}

/// A session of this account that ends in so many seconds
fn session(world: &World, did: &str, seconds: u64) -> String {
    let json = |text: &str| json::parse(text.as_bytes(), &cbor::Limits { depth: 8, items: 100 }).unwrap_or_else(|_| panic!("{text}"));
    let now = now_ms() / 1000;
    let number = world.server.store.account(did).unwrap();
    let epoch = server::Account::read(&row(world, number, b"a/").unwrap()).unwrap().epoch;
    let claims = json(&format!(r#"{{"aud":"did:web:pds.test","sub":"{did}","scope":"com.atproto.access","epoch":{epoch},"iat":{now},"exp":{}}}"#, now + seconds));
    token::sign_hs256(&hash::HmacKey::new(b"a secret of the tests"), &json(r#"{"typ":"at+jwt","alg":"HS256"}"#), &claims)
}

/// Whoever has stolen a session of an account that isn't active can begin an import of their own. A new password ends that, whether its request has noticed or not, and its owner doesn't have to
/// wait for anything, neither for the thief's request nor for an hour that has points again.
#[test]
fn a_new_password_ends_an_import() {
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Owner {
        /// Turns the account on as the thief has left it.
        Activates,
        /// Brings back what was there before.
        Imports,
        /// The same, but the first try is cut off.
        ImportsTwice,
    }
    for (what, is_noticed) in [Owner::Activates, Owner::Imports, Owner::ImportsTwice].into_iter().flat_map(|what| [(what, false), (what, true)]) {
        let mut world = World::new();
        let mut moving = moving(&world, 1_800_000);
        moving.settle(&world);
        // What the owner has kept takes several parts too.
        let mut own = moving.old.clone();
        own.extend((0..20).map(|i| (format!("{NOTE}/own-{i:02}"), note(&format!("{i:02}{}", "y".repeat(1_800_000))))));
        let theirs = Elsewhere::with(&moving.alice.did, &own);
        let backup = theirs.file();
        let pages = std::mem::take(&mut world.net.lock().unwrap().pages);
        with_limits(&mut world);
        world.net.lock().unwrap().pages = pages;

        // After this one the thief has used up nearly all points for moving in too.
        use_up(&world, &moving.alice, false, 4000);
        let events = world.events().len();
        let mut thief = moving.job();
        assert!(matches!(go_on(&world, &mut thief), Came::Again) && matches!(go_on(&world, &mut thief), Came::Again));
        is_refused_activation(moving.activate(&world));
        assert!(30_000 - world.server.limits.used(moving.alice.number, false) < (backup.len() / 20_000) as u32);
        let left = moving.alice.state(&world);

        crate::accounts::steps::change(&world, &moving.alice.did, |account| account.epoch += 1);
        moving.alice.token = session(&world, &moving.alice.did, 600);
        let is_over = |thief: &mut Job| {
            let state = moving.alice.state(&world);
            let (reply, parts) = finish(&world, thief);
            reply.is(400, "ExpiredToken", "Token has been revoked");
            assert!(parts == 0 && moving.alice.state(&world) == state);
        };
        if is_noticed {
            is_over(&mut thief);
        }
        // The repository is still as that import left it, and nobody has turned the account on.
        assert!(moving.alice.head(&world).commit.to_text() == left.0 && moving.is_begun(&world) && world.events().len() == events);
        if what == Owner::ImportsTwice {
            let mut job = job_of(&moving.alice.token, &backup, How::Length);
            assert!(matches!(go_on(&world, &mut job), Came::Again));
            drop(job);
            // This one is of the password that the account has now.
            is_refused_activation(moving.activate(&world));
        }
        if what != Owner::Activates {
            let (reply, parts) = finish(&world, &mut job_of(&moving.alice.token, &backup, How::Length));
            done(reply);
            assert!(parts > 1 && !moving.is_begun(&world) && world.events().len() == events);
        }
        assert_eq!(moving.activate(&world).status, 200);
        assert!(!moving.is_begun(&world));
        if !is_noticed {
            is_over(&mut thief);
        }
        drop(thief);

        // Others hear of one commit, which is the one that is there.
        let news = world.events().split_off(events);
        assert_eq!(news.iter().map(|event| event.0.as_str()).collect::<Vec<_>>(), ["#account", "#identity", "#sync"], "{what:?}");
        let head = moving.alice.head(&world);
        assert_eq!(last_sync(&world, &moving.alice.did), (head.commit.to_text(), head.rev.to_text()));
        moving.alice.signed(&world);
        if what == Owner::Activates {
            assert_eq!(head.commit.to_text(), left.0);
        } else {
            assert!(head.data == theirs.head.unwrap().data && moving.alice.records(&world) == own);
        }
        nothing_is_left(&world);
    }
}

/// The same if the new password comes between the look at the session and the one at the account. That import isn't one of the new password's, or the owner's own would have to wait until a
/// file has come that somebody sends as slowly as they may.
#[test]
fn an_import_whose_session_just_ended_keeps_nobody_waiting() {
    let mut receives = 0;
    for nth in 1.. {
        let world = World::new();
        let alice = Mover::new(&world, "alice");
        let file = Elsewhere::with(&alice.did, &notes(0..50)).file();
        let half = Incoming::standin_stalls(&file[..file.len() / 2]);
        let mut thief = job_with(&alice.token, ("Content-Length", file.len().to_string()), half);
        let (server, number, is_changed) = (world.server.clone(), alice.number, Arc::new(AtomicBool::new(false)));
        let changed = is_changed.clone();
        let change = move || {
            let mut account = server::Account::read(&super::row_of(&server, number)).unwrap();
            account.epoch += 1;
            assert!(server.store.submit(Batch { meta: vec![(number, b"a/".to_vec(), Some(account.write()))], ..crate::hose::batch() }).is_ok());
            changed.store(true, Ordering::Relaxed);
        };
        world.server.store.standin_after_view_of(number, nth, Box::new(change));
        let step = thief.run(&world.server, Reads::Cached);
        world.server.store.standin_after_view(1, Box::new(|| ()));
        if !is_changed.load(Ordering::Relaxed) {
            assert!(nth > 2 && receives > 0, "it looked {} times, and {receives} times its file was awaited all the same", nth - 1);
            return;
        }

        let token = session(&world, &alice.did, 600);
        let (reply, _) = finish(&world, &mut job_of(&token, &file, How::Length));
        assert_eq!(reply.status, 200, "after look {nth}: {}", reply.text());
        let response = match step {
            Step::Receive => {
                receives += 1;
                let Err(fault) = thief.receive(&world.server) else { panic!("all of it came") };
                let Step::Answer(response) = thief.give_up(&world.server, fault) else { panic!("it wants something else") };
                response
            }
            Step::Answer(response) => response,
            _ => panic!("it needs something else"),
        };
        crate::world::reply(response).is(400, "ExpiredToken", "Token has been revoked");
        drop(thief);
        nothing_is_left(&world);
    }
}

/// Nobody knows how long a body will be that doesn't say so. If it never ends it has had a place all the same, and costs what a file costs that has as much.
#[test]
fn a_body_that_is_cut_costs_what_came() {
    let mut world = World::new();
    let moving = moving(&world, 1_800_000);
    with_limits(&mut world);
    let (used, half) = (|| world.server.limits.used(moving.alice.number, false), moving.file.len() / 2);
    let mut costs = 0;
    for (length, came) in [(moving.file.len().to_string(), moving.file.len()), (String::new(), half)] {
        let header = if length.is_empty() { ("Transfer-Encoding", "chunked".to_string()) } else { ("Content-Length", length) };
        let mut job = job_with(&moving.alice.token, header, Incoming::standin(&moving.file[..half], false));
        finish(&world, &mut job).0.is(400, "InvalidRequest", "the body ended too early, or came too slowly");
        costs += (came / 10).div_ceil(20_000) as u32;
        assert_eq!(used(), costs);
    }
    nothing_is_left(&world);
}

/// A file that hardly comes keeps one of eight places. Its account's owner gets that with a new password, at once, and anybody else if there is no other. Whoever sends it hears of it
/// soon, also if nothing comes any more.
#[test]
fn a_body_that_stops_loses_its_place() {
    let mut world = World::new();
    let moving = moving(&world, 1_800_000);
    with_limits(&mut world);
    let begins = |token: &str| {
        let mut job = job_with(token, ("Content-Length", moving.file.len().to_string()), Incoming::standin_stalls(&moving.file[..1_000_000]));
        assert!(matches!(job.run(&world.server, Reads::Cached), Step::Receive));
        job
    };
    let receives = |job: Job| {
        let mut job = job;
        let Err(fault) = job.receive(&world.server) else { panic!("all of it came") };
        let Step::Answer(response) = job.give_up(&world.server, fault) else { panic!("it wants something else") };
        crate::world::reply(response)
    };
    let one = |last: u8| std::net::IpAddr::from([198, 51, 100, last]);

    // The thief's file is under way, and the owner's comes with a new password.
    let thief = begins(&moving.alice.token);
    std::thread::scope(|scope| {
        let thief = scope.spawn(|| receives(thief));
        // With the same password there is one at a time.
        finish(&world, &mut moving.job()).0.is(503, "NotEnoughResources", "Not Enough Resources");
        crate::accounts::steps::change(&world, &moving.alice.did, |account| account.epoch += 1);
        let token = session(&world, &moving.alice.did, 600);
        done(finish(&world, &mut job_of(&token, &moving.file, How::Length)).0);
        assert_eq!(world.server.arrivals.count(), 0);
        thief.join().unwrap().is(400, "ExpiredToken", "Token has been revoked");
    });
    nothing_is_left(&world);

    // Nobody else comes, but the password changes, or the account goes.
    for goes in [false, true] {
        let token = session(&world, &moving.alice.did, 600);
        let thief = begins(&token);
        std::thread::scope(|scope| {
            let thief = scope.spawn(|| receives(thief));
            if goes {
                let batch = Batch { deletions: vec![moving.alice.number], ..crate::hose::batch() };
                assert!(world.server.store.submit(batch).is_ok());
            } else {
                crate::accounts::steps::change(&world, &moving.alice.did, |account| account.epoch += 1);
            }
            thief.join().unwrap().is(400, "ExpiredToken", "Token has been revoked");
        });
        nothing_is_left(&world);
    }

    // All places are taken, and this file is the slowest by far.
    let bob = Mover::new(&world, "bob");
    let used = || world.server.limits.used(bob.number, false);
    let slow = begins(&bob.token);
    let now = now_ms();
    let others: Vec<_> = (0..7).map(|i| world.server.arrivals.take(one(i), 1000 + u32::from(i), 0, now).unwrap()).collect();
    std::thread::scope(|scope| {
        let slow = scope.spawn(|| receives(slow));
        assert!(others.iter().all(|other| other.goes_on(1 << 40, now + 40_000)));
        // The files from this address that didn't come to their end count, so this one has 5 s and not 30.
        assert!(world.server.arrivals.take(one(9), 2000, 0, now + 4_000).is_none());
        let next = world.server.arrivals.take(one(9), 2000, 0, now + 6_000);
        assert!(next.is_some());
        let message = "The file came more slowly than 256 KiB in a second, and others were waiting for its place. Send it again over a faster connection, or when fewer are waiting";
        slow.join().unwrap().is(503, "NotEnoughResources", message);
        // It has kept them waiting, so it isn't free.
        assert_eq!(used(), (moving.file.len() / 10).div_ceil(20_000) as u32);
        assert_eq!(world.server.arrivals.count(), 8);
        // And whoever finds no place that somebody would have to give up is told at once, and pays nothing.
        let mut job = job_of(&bob.token, &moving.file, How::Length);
        let (before, reply) = (used(), finish(&world, &mut job).0);
        reply.is(503, "NotEnoughResources", "Not Enough Resources");
        assert_eq!(used(), before);
    });
    drop(others);
    nothing_is_left(&world);
}

#[test]
fn a_token_may_end_while_the_import_goes_on() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    let token = session(&world, &moving.alice.did, 2);
    let mut job = job_of(&token, &moving.file, How::Length);
    assert!(matches!(go_on(&world, &mut job), Came::Again));
    let is_over = || world.ask(&Ask::get(STATUS, "").bearer(&token)).status != 200;
    while !is_over() {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    done(finish(&world, &mut job).0);
    drop(job);
    moving.is_done(&world);
    // Nobody can begin with it.
    let (reply, _) = finish(&world, &mut job_of(&token, &moving.file, How::Length));
    assert_eq!((reply.status, reply.at("error").as_str()), (400, "ExpiredToken"));

    // What became of the account since counts at once: a takedown, and a new password, which may be there because somebody stole this session.
    for (status, error) in [(401, "AccountTakedown"), (400, "ExpiredToken")] {
        done(moving.alice.import(&world, &moving.old_file));
        let mut job = moving.job();
        assert!(matches!(go_on(&world, &mut job), Came::Again));
        let before = moving.alice.head(&world).commit;
        let change = |is_changed: bool| crate::accounts::steps::change(&world, &moving.alice.did, |account| {
            account.takedown = (is_changed && status == 401).then(|| "case".to_string());
            account.epoch = account.epoch.wrapping_add_signed(if status == 401 { 0 } else if is_changed { 1 } else { -1 });
        });
        change(true);
        let (reply, parts) = finish(&world, &mut job);
        drop(job);
        assert_eq!((reply.status, reply.at("error").as_str(), parts), (status, error, 0), "{}", reply.text());
        assert!(moving.alice.head(&world).commit == before && moving.is_begun(&world));
        change(false);
    }
    done(finish(&world, &mut moving.job()).0);
    assert!(moving.alice.records(&world) == moving.new);
}

/// Whoever moves in signs in and goes on with their session all the while, and each of that may write where they are. It has a row of its own, and neither takes the other's away.
#[test]
fn a_sign_in_while_the_import_goes_on() {
    use crate::accounts::sessions::{go, refresh, sign_in};
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    moving.settle(&world);
    let password = crate::accounts::steps::quick_hash("alice-pass", &[1; 16]);
    put(&world, moving.alice.number, vec![(b"p/".to_vec(), Some(password.into_bytes()))]);
    let from = |ip: &str, mut ask: Ask| {
        ask.ip = ip.to_string();
        go(&world, &ask).ok()
    };
    let seen = || row(&world, moving.alice.number, b"j/");
    let first = from("198.51.100.1", sign_in(&moving.alice.did, "alice-pass"));

    let mut job = moving.job();
    let mut parts = 0;
    let (mut token, mut before) = (first.at("refreshJwt"), seen());
    loop {
        match go_on(&world, &mut job) {
            Came::Again => parts += 1,
            Came::End(reply) => break done(reply),
        }
        let coming = row(&world, moving.alice.number, b"c/");
        assert!(coming.is_some() && before.is_some() && seen() == before);
        from(&format!("198.51.{parts}.1"), sign_in(&moving.alice.did, "alice-pass"));
        assert!(seen() != before);
        // As if a day had gone by, so that the session renews it.
        crate::accounts::networks::age(&world, moving.alice.number, 1);
        before = seen();
        token = from("198.51.100.1", refresh(&token)).at("refreshJwt");
        assert!(seen() != before && row(&world, moving.alice.number, b"c/") == coming);
        before = seen();
        is_refused_activation(moving.activate(&world));
    }
    assert!(parts >= 3 && seen() == before);
    drop(job);
    moving.is_done(&world);
    assert_eq!(moving.activate(&world).status, 200);
    assert!(seen() == before);
}
