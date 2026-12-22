//! Repositories that don't fit into one batch: how they come into the account's files at once, and what stops them.

use super::*;
use http::{Head as Asked, Incoming, Method};
use server::{Job, Sent, Step};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

const ACTIVATE: &str = "com.atproto.server.activateAccount";
const UPLOAD: &str = "com.atproto.repo.uploadBlob";

/// What the imports of a server have together for their indexes and for sorting
const INDEXES: usize = 400_000_000;
/// What a stride of a look costs, and what it may look at
const STRIDE_COSTS: u32 = 20;
const STRIDE: u64 = 40_000_000;

/// An account that has a repository already, and a file that no batch has room for. Both have records that the other doesn't have, some with the same key and another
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
    /// It lets others have their turn.
    Again,
    End(Reply),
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

/// To the end
fn finish(world: &World, job: &mut Job) -> Reply {
    loop {
        if let Came::End(reply) = turn(world, job) {
            return reply;
        }
    }
}

/// Until it has begun with the account's new files
fn begin(world: &World, job: &mut Job) {
    let loads = world.server.store.standin_loads();
    while world.server.store.standin_loads() == loads {
        if let Came::End(reply) = turn(world, job) {
            panic!("{} {}", reply.status, reply.text());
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
    assert_eq!((world.server.holds.count(), world.server.arrivals.count() + world.server.pulled.count()), (0, 0));
    assert!(world.server.indexes.take(INDEXES).is_some());
}

/// The answer about an account that has half of a repository, which only an older program leaves
fn is_refused_activation(reply: Reply) {
    assert_eq!((reply.status, reply.at("error").as_str()), (400, "InvalidRequest"), "{}", reply.text());
    assert!(reply.at("message").starts_with("The repository isn't whole: an import of it has begun"), "{}", reply.text());
}

#[test]
fn a_large_repository_comes_at_once() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    assert!(moving.file.len() > server::MOST_IMPORT);
    moving.settle(&world);
    let (events, state, submits) = (world.events().len(), moving.alice.state(&world), world.server.store.standin_submits());
    let mut job = moving.job();
    let mut turns = 0;
    let reply = loop {
        match turn(&world, &mut job) {
            Came::Again => turns += 1,
            Came::End(reply) => break reply,
        }
        // Nobody sees anything of it, and another import can't come in between.
        assert!(moving.alice.state(&world) == state);
        moving.alice.import(&world, &moving.old_file).is(503, "NotEnoughResources", "Not Enough Resources");
        assert_eq!(world.server.store.standin_submits(), submits);
    };
    done(reply);
    drop(job);
    assert!(turns >= 6, "{turns}");
    assert_eq!((world.server.store.standin_submits(), world.server.store.standin_loads()), (submits + 1, 1));
    moving.is_done(&world);
    // Nobody heard of any of that, as nobody follows it. Now they do.
    assert_eq!(world.events().len(), events);
    assert_eq!(moving.activate(&world).status, 200);
    assert!(world.events().len() > events);
}

#[test]
fn a_kill_at_any_moment_leaves_what_there_was() {
    let mut world = World::new();
    let moving = moving(&world, 1_800_000);
    let state = moving.alice.state(&world);
    let mut killed = 1;
    let reply = loop {
        let mut job = moving.job();
        let ended = (0..killed).find_map(|_| match turn(&world, &mut job) {
            Came::Again => None,
            Came::End(reply) => Some(reply),
        });
        drop(job);
        if let Some(reply) = ended {
            break reply;
        }
        world.restart(|_| ());
        assert!(moving.alice.state(&world) == state, "after {killed}");
        nothing_is_left(&world);
        killed += 1;
    };
    done(reply);
    assert!(killed > 6);
    moving.is_done(&world);
    // The same once more makes only another commit.
    let (before, loads) = (moving.alice.head(&world), world.server.store.standin_loads());
    done(finish(&world, &mut moving.job()));
    assert_eq!(world.server.store.standin_loads(), loads);
    assert!(moving.alice.head(&world).commit != before.commit && moving.alice.head(&world).data == before.data);
    moving.is_done(&world);
}

/// An older program brought a large repository in parts, and an operator has put this one in its place when one was half there. Nobody can activate that by mistake. Any file ends it, large or small.
#[test]
fn half_of_a_repository_that_an_older_program_has_left() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    moving.settle(&world);
    for file in [&moving.file, &moving.old_file, &Elsewhere::with(&moving.alice.did, &Records::new()).file()] {
        let text = |key: &str, text: String| (key.to_string(), Value::Text(text));
        let epoch = server::Account::read(&row(&world, moving.alice.number, b"a/").unwrap()).unwrap().epoch;
        let head = moving.alice.head(&world).commit.to_text();
        let (commit, began, epoch) = (moving.theirs.head.unwrap().commit.to_text(), ("began".to_string(), Value::Int(5)), ("epoch".to_string(), Value::Int(epoch as i64)));
        let row = cbor::map(vec![text("commit", commit), began, epoch, text("at", head)]);
        put(&world, moving.alice.number, vec![(b"c/".to_vec(), Some(encoded(&row.unwrap())))]);
        is_refused_activation(moving.activate(&world));
        // One that is cut off changes nothing in that.
        finish(&world, &mut job_of(&moving.alice.token, file, How::Cut)).is(400, "InvalidRequest", "the body ended too early, or came too slowly");
        is_refused_activation(moving.activate(&world));
        done(finish(&world, &mut job_of(&moving.alice.token, file, How::Length)));
        assert!(!moving.is_begun(&world));
        assert_eq!(moving.activate(&world).status, 200);
        crate::accounts::steps::change(&world, &moving.alice.did, |account| account.deactivated = Some(1));
        nothing_is_left(&world);
    }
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
        let loads = world.server.store.standin_loads();
        let reply = finish(&world, &mut job);
        drop(job);
        done(reply);
        assert_eq!(world.server.store.standin_loads() > loads, file.len() != moving.old_file.len(), "{how:?}");
        assert!(moving.alice.head(&world).data == data && !moving.is_begun(&world));
        moving.alice.signed(&world);
        nothing_is_left(&world);
        // And one that ends too early changes nothing.
        let state = moving.alice.state(&world);
        let mut job = job_of(&moving.alice.token, file, How::Cut);
        let reply = finish(&world, &mut job);
        drop(job);
        reply.is(400, "InvalidRequest", "the body ended too early, or came too slowly");
        assert!(moving.alice.state(&world) == state);
        nothing_is_left(&world);
    }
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
            let reply = finish(&world, &mut job);
            drop(job);
            assert_eq!(reply.status, status, "{what}: {}", reply.text());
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
    done(finish(&world, &mut moving.job()));
    moving.is_done(&world);
}

/// So many large records that no batch has room for them
fn twenty() -> Vec<(Cid, Vec<u8>)> {
    (0..20).map(|i| note(&format!("{i:03}{}", "x".repeat(1_800_000)))).map(|block| (Cid::of(Codec::DagCbor, &block), block)).collect()
}

/// Imports a file with these, with one more key, which comes last, and with these blocks at its end.
fn import_with(world: &World, alice: &Mover, large: &[(Cid, Vec<u8>)], key: &str, value: Cid, blocks: Vec<(Cid, Vec<u8>)>) -> Reply {
    let keys = large.iter().enumerate().map(|(i, one)| (format!("{NOTE}/{i:06}"), one.0)).chain([(key.to_string(), value)]);
    let file = named_as(&alice.did, keys, large.iter().cloned().chain(blocks).collect()).0;
    assert!(file.len() > server::MOST_IMPORT);
    let reply = finish(world, &mut job_of(&alice.token, &file, How::Length));
    nothing_is_left(world);
    reply
}

/// The index knows a block by the first bits of its digest, and anybody can make two that begin alike: these took 6 seconds. Nobody ever gets the one for the other. The same goes for a block that is
/// there under a CID of another kind.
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
    for (what, blocks) in [("only the other one comes", vec![other.clone()]), ("as a blob", vec![raw.clone()])] {
        let reply = import_with(&world, &alice, &large, &key, one.0, blocks);
        assert_eq!(reply.status, 400, "{what}: {}", reply.text());
        assert_eq!(reply.at("message"), format!("Could not parse record at '{key}'"), "{what}");
        assert!(alice.state(&world) == state, "{what}");
    }
    for blocks in [vec![other.clone(), one.clone()], vec![one.clone(), other.clone(), raw]] {
        done(import_with(&world, &alice, &large, &key, one.0, blocks));
        assert!(alice.records(&world)[&key] == one.1);
        done(alice.import(&world, &Elsewhere::with(&alice.did, &notes(0..10)).file()));
    }
    // Both of them, each under two keys, and far from each other, so that one is written by the time the other is wanted
    let keys = [("000000", one.0), ("000001", other.0), ("zz", other.0), ("zzz", one.0)].map(|(rkey, cid)| (format!("{NOTE}/{rkey}"), cid));
    let between = large.iter().enumerate().map(|(i, block)| (format!("{NOTE}/{:06}", i + 10), block.0));
    let file = named_as(&alice.did, keys[..2].iter().cloned().chain(between).chain(keys[2..].iter().cloned()), large.iter().cloned().chain([one.clone(), other.clone()]).collect()).0;
    done(finish(&world, &mut job_of(&alice.token, &file, How::Length)));
    let records = alice.records(&world);
    assert!(keys.iter().all(|(key, cid)| records[key] == if *cid == one.0 { &one.1[..] } else { &other.1[..] }));
}

/// A file that has only what changed is enough, as in the reference: what is missing is here already. Under another key too.
#[test]
fn a_large_file_with_only_what_changed() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    done(finish(&world, &mut moving.job()));
    let mut next = moving.new.clone();
    next.remove(&format!("{NOTE}/000000-large"));
    let moved = next.remove(&format!("{NOTE}/000025-large")).unwrap();
    next.insert(format!("{NOTE}/000026-large"), moved.clone());
    next.insert(format!("{NOTE}/zz-moved"), moved);
    // One that names a blob has two more keys.
    let named = next[&format!("{NOTE}/zz-last")].clone();
    next.extend(["aa", "zzz"].map(|rkey| (format!("{NOTE}/{rkey}"), named.clone())));
    next.extend((0..19).map(|i| (format!("{NOTE}/{i:06}-next"), note(&format!("{i:03}{}", "z".repeat(1_800_000))))));
    let theirs = Elsewhere::with(&moving.alice.did, &next);
    let had: HashSet<[u8; 32]> = moving.theirs.blocks().iter().map(|block| block.0.digest).collect();
    let blocks = theirs.blocks().into_iter().filter(|block| !had.contains(&block.0.digest)).collect::<Vec<_>>();
    let file = file_of(&[theirs.head.unwrap().commit], &blocks);
    assert!(file.len() > server::MOST_IMPORT && blocks.len() < theirs.blocks().len());
    done(finish(&world, &mut job_of(&moving.alice.token, &file, How::Length)));
    assert!(moving.alice.records(&world) == next && moving.alice.head(&world).data == theirs.head.unwrap().data);
    let uses: Vec<String> = ["aa", "zz-last", "zzz"].map(|rkey| format!("x/{}\0{NOTE}/{rkey}", moving.blobs[1].to_text())).into();
    assert_eq!(rows(&world, moving.alice.number, &format!("x/{}", moving.blobs[1].to_text())).into_iter().map(|row| row.0).collect::<Vec<_>>(), uses);
    moving.alice.signed(&world);
    nothing_is_left(&world);
}

/// What the account has is read again for each key that names it, and not from the file. Others have their turn meanwhile all the same.
#[test]
fn many_keys_for_a_record_that_is_here() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let here = note(&"h".repeat(1_900_000));
    done(alice.import(&world, &Elsewhere::with(&alice.did, &[(format!("{NOTE}/a"), here.clone())].into_iter().collect()).file()));
    let turns = |keys: usize| {
        let large = twenty();
        let named = (0..keys).map(|i| (format!("{NOTE}/k{i:04}"), Cid::of(Codec::DagCbor, &here)));
        let file = named_as(&alice.did, named.chain(large.iter().enumerate().map(|(i, one)| (format!("{NOTE}/z{i:04}"), one.0))), large.clone()).0;
        let mut job = job_of(&alice.token, &file, How::Length);
        let mut turns = 0;
        loop {
            match turn(&world, &mut job) {
                Came::Again => turns += 1,
                Came::End(reply) => break done(reply),
            }
        }
        assert_eq!(alice.records_count(&world), keys + 20);
        turns
    };
    // It is looked at once, and then written for each key.
    let (few, many) = (turns(1), turns(150));
    assert!(many >= few + 5 && many <= few + 8, "{few} and {many}");
}

/// A file may leave out whatever the account has, here most of its records, which are among new ones in every place. One of them has several keys, before the new ones and behind them.
#[test]
fn a_large_file_without_what_is_here() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let all = |all: &[(usize, usize)]| -> Records { all.iter().map(|(number, length)| (format!("{NOTE}/{number:08}"), note(&format!("{number}{}", "x".repeat(*length))))).collect() };
    let old: Vec<(usize, usize)> = (0..20_000).map(|i| (i * 3, i % 50)).collect();
    let mut records = all(&old);
    done(alice.import(&world, &Elsewhere::with(&alice.did, &records).file()));
    let here: HashSet<[u8; 32]> = Elsewhere::with(&alice.did, &records).blocks().iter().map(|block| block.0.digest).collect();
    records.extend(all(&(0..4096).map(|i| (i * 3 + 1, 8000 + i % 500)).collect::<Vec<_>>()));
    let (first, last) = (records[&format!("{NOTE}/00000000")].clone(), records[&format!("{NOTE}/00059997")].clone());
    for number in [2, 20_000, 59_999] {
        records.insert(format!("{NOTE}/{number:08}-again"), first.clone());
        records.insert(format!("{NOTE}/{number:08}-last"), last.clone());
    }
    let theirs = Elsewhere::with(&alice.did, &records);
    let file = theirs.file_with(|_| {}, theirs.blocks().into_iter().filter(|block| !here.contains(&block.0.digest)).collect());
    assert!(file.len() > server::MOST_IMPORT, "{}", file.len());
    let mut job = job_of(&alice.token, &file, How::Length);
    done(finish(&world, &mut job));
    drop(job);
    assert!(alice.records(&world) == records && alice.head(&world).data == theirs.head.unwrap().data);
    alice.signed(&world);
    nothing_is_left(&world);
}

/// Records that are near each other are read together, with what lies between them. A file can have a lot there that no key names, and that isn't read again if it is long, nor if it is much in all: all of it would be in memory at once.
#[test]
fn what_lies_between_records() {
    let world = World::with(|config| config.account_data = 2_000_000_000);
    for (name, count, gap, most) in [("alice", 400, 100_000, 1_000_000), ("bob", 4_000, 15_000, 20_000_000)] {
        let alice = Mover::new(&world, name);
        let records: Vec<(Cid, Vec<u8>)> = (0..count).map(|i| note(&format!("{i} {name}"))).map(|record| (Cid::of(Codec::DagCbor, &record), record)).collect();
        let others = (0..count).map(|i| note(&format!("{i}{}", "g".repeat(gap)))).map(|block| (Cid::of(Codec::DagCbor, &block), block));
        let named: Vec<(String, Cid)> = records.iter().enumerate().map(|(i, one)| (format!("{NOTE}/{i:06}"), one.0)).collect();
        let blocks: Vec<(Cid, Vec<u8>)> = records.iter().cloned().zip(others).flat_map(|(one, other)| [one, other]).collect();
        let file = named_as(&alice.did, named.into_iter(), blocks).0;
        assert!(file.len() > 32 << 20);
        let before = looked(&world)[1];
        done(finish(&world, &mut job_of(&alice.token, &file, How::Length)));
        assert_eq!(alice.records_count(&world), count);
        // To find the blocks in it isn't counted here.
        let read = looked(&world)[1] - before;
        assert!(read < most, "{read} of {}", file.len());
    }
}

/// A record that the account has and the file leaves out counts once, however many keys name it, and each picture that it names counts for each of these keys. All of that is clear before a record is written.
#[test]
fn what_is_left_out_is_weighed() {
    let world = World::with(|config| config.account_data = 60_000_000);
    let blobs: Vec<Cid> = (0..500u32).map(|i| blob_cid(&i.to_be_bytes())).collect();
    let new = large_ones(18);
    // An account that has this record, and a file with others, and with so many keys for this one, which it lacks
    let brings = |name: &str, record: &Vec<u8>, keys: usize| {
        let alice = Mover::new(&world, name);
        let old: Records = [(format!("{NOTE}/old"), record.clone())].into_iter().collect();
        done(alice.import(&world, &Elsewhere::with(&alice.did, &old).file()));
        let mut all: Records = new.clone();
        all.extend((0..keys).map(|i| (format!("{NOTE}/z{i:05}"), record.clone())));
        let theirs = Elsewhere::with(&alice.did, &all);
        let left_out = Cid::of(Codec::DagCbor, record);
        let file = theirs.file_with(|_| {}, theirs.blocks().into_iter().filter(|block| block.0 != left_out).collect());
        assert!(file.len() > 32 << 20);
        let reply = finish(&world, &mut job_of(&alice.token, &file, How::Length));
        (alice.records_count(&world), all.len(), reply)
    };
    // 2,000 keys for 1.9 MB would be 3.8 GB if each counted.
    let (count, all, reply) = brings("alice", &note(&"y".repeat(1_900_000)), 2_000);
    done(reply);
    assert_eq!(count, all);
    // And 500 pictures under 1,000 keys are half a million rows.
    let (count, _, reply) = brings("bob", &picture(&blobs, None), 1_000);
    let said = reply.at("message");
    let megabytes: u64 = said.split("it would take ").nth(1).and_then(|rest| rest.split(' ').next()).and_then(|number| number.parse().ok()).unwrap_or_else(|| panic!("{said}"));
    assert!(reply.status == 413 && (90..200).contains(&megabytes) && count == 1, "{said}");
    nothing_is_left(&world);
}

/// So many records of 1.9 MB
fn large_ones(count: usize) -> Records {
    (0..count).map(|i| (format!("{NOTE}/a{i:03}"), note(&format!("{i:03}{}", "w".repeat(1_900_000))))).collect()
}

/// What a file has in the same place is read once, however many keys name it, and a file may have one block as often as it likes. Memory went by keys times bytes, and by keys times copies, so a file of 2 MB could end the server. tools/import search measures that.
#[test]
fn a_record_with_many_keys_and_many_copies() {
    let world = World::with(|config| config.account_data = 20_000_000_000);
    let alice = Mover::new(&world, "alice");
    // Without others a short file is enough, as what comes of it is too much for a batch.
    for (length, keys, copies, others) in [(1_900_000, 1500, 1, 0), (100, 5000, 1, 20), (100, 5000, 100_000, 20), (1_900_000, 40, 12, 0)] {
        let record = note(&format!("{keys} {copies}{}", "m".repeat(length)));
        let cid = Cid::of(Codec::DagCbor, &record);
        let others: Vec<(Cid, Vec<u8>)> = twenty().into_iter().take(others).collect();
        let named = (0..keys).map(|i| (format!("{NOTE}/{i:06}"), cid)).chain(others.iter().enumerate().map(|(i, one)| (format!("{NOTE}/z{i:06}"), one.0)));
        let named: Vec<(String, Cid)> = named.collect();
        let count = named.len();
        let file = named_as(&alice.did, named.into_iter(), std::iter::repeat_n((cid, record), copies).chain(others).collect()).0;
        let before = looked(&world)[1];
        let mut job = job_of(&alice.token, &file, How::Length);
        if copies == 100_000 {
            // The index keeps a few of the copies, and not 1.4 MB of them: each key would have to do with all.
            let whole = memory(&world);
            begin(&world, &mut job);
            assert!(whole - memory(&world) <= 70_300_000, "{}", whole - memory(&world));
        }
        done(finish(&world, &mut job));
        drop(job);
        let read = looked(&world)[1] - before;
        assert!(read < file.len() as u64 + 10_000_000, "{length} {keys} {copies}: {read} of {}", file.len());
        assert_eq!(alice.records_count(&world), count);
        nothing_is_left(&world);
    }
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
        let read = looked(&world)[1];
        let reply = import(key, codec, block);
        assert!(looked(&world)[1] - read < 1_000_000, "{what}: it has read records to write them, and hadn't looked at all of them");
        assert_eq!(reply.status, status, "{what}: {}", reply.text());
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
    // A record has a row for each blob that it names, and the longer its key the longer each of those.
    let names = |count: usize| {
        let blob = |i: usize| cbor::map(vec![("cid".to_string(), Value::Text(blob_cid(&i.to_le_bytes()).to_text())), ("mimeType".into(), Value::Text("image/png".into()))]).unwrap();
        encoded(&cbor::map(vec![("$type".into(), Value::Text(NOTE.into())), ("many".into(), Value::Array((0..count).map(blob).collect()))]).unwrap())
    };
    done(import(&long(500), Codec::DagCbor, &names(18_000)));
    assert!(alice.records(&world)[&long(500)] == names(18_000));
    assert_eq!(alice.rows(&world).iter().filter(|row| row.starts_with("x/")).count(), 18_000);
    done(import(&long(830), Codec::DagCbor, &note("a")));
    assert!(alice.records(&world)[&long(830)] == note("a") && alice.records(&world).len() == 21);
}

/// The same keys and records in another tree: all of them in one node, though some belong higher up. The keys are in order, but nobody's repository has that root, and what would be made of
/// it here has another one.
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
    let reply = finish(&world, &mut job_of(&alice.token, &file, How::Length));
    assert_eq!(reply.status, 400, "{}", reply.text());
    assert!(reply.at("message").starts_with("invalid MST: "), "{}", reply.text());
    assert!(alice.state(&world) == state);
    nothing_is_left(&world);
}

/// All blocks have a place in the index, and how many there may be goes by the largest file that the operator lets in.
#[test]
fn a_file_of_too_many_blocks() {
    let world = World::with(|config| config.account_data = 130 * 3_500_000);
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
    assert!((21..26).contains(&turns), "{turns}");
    assert!(alice.state(&world) == state);
    nothing_is_left(&world);
}

/// Those who follow an account in use hear of it once, when all of it is there. What it costs is what the account has for writing, so there is an end to how large it may be.
#[test]
fn an_active_account_takes_one_too() {
    let mut world = World::with(|config| config.account_data = 5_000_000_000);
    let moving = moving(&world, 1_800_000);
    crate::accounts::steps::change(&world, &moving.alice.did, |account| account.deactivated = None);
    let events = world.events().len();
    done(finish(&world, &mut moving.job()));
    moving.is_done(&world);
    assert_eq!(world.events()[events..].iter().map(|event| event.0.as_str()).collect::<Vec<_>>(), ["#sync"]);
    let head = moving.alice.head(&world);
    assert_eq!(last_sync(&world, &moving.alice.did), (head.commit.to_text(), head.rev.to_text()));

    let too_long = |world: &World, length: u64, message: &str| {
        let state = moving.alice.state(world);
        let mut job = job_with(&moving.alice.token, ("Content-Length", length.to_string()), Incoming::standin(b"", false));
        let Step::Answer(response) = job.run(&world.server, Reads::Cached) else { panic!("it waits for the file") };
        crate::world::reply(response).is(413, "PayloadTooLarge", message);
        assert!(moving.alice.state(world) == state);
    };
    let words = "This repository is too large to be imported into an account that is active: its file may have 400 MB then. Deactivate the account (com.atproto.server.deactivateAccount), \
        send the file again, and activate the account when that has answered";
    let all = "This repository is too large to be imported here: its file may have 5000 MB at the most";
    // Without limits for writing there is no such end.
    too_long(&world, 5_000_000_001, all);
    world.restart(|config| (config.has_rate_limits, config.account_data) = (true, 5_000_000_000));
    too_long(&world, 400_000_001, words);
    crate::accounts::steps::change(&world, &moving.alice.did, |account| account.deactivated = Some(1));
    too_long(&world, 5_000_000_001, all);
    // An operator who lets in less than that says so to everybody.
    world.restart(|config| config.account_data = 30_000_000);
    too_long(&world, 30_000_001, "This repository is too large to be imported here: its file may have 30 MB at the most");
    crate::accounts::steps::change(&world, &moving.alice.did, |account| account.deactivated = None);
    too_long(&world, 30_000_001, "This repository is too large to be imported here: its file may have 30 MB at the most");
}

/// Whoever activates the account in the middle has the old repository, and then the new one as every active account gets one.
#[test]
fn whoever_activates_in_the_middle() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    moving.settle(&world);
    let mut job = moving.job();
    begin(&world, &mut job);
    assert_eq!(moving.activate(&world).status, 200);
    assert!(moving.alice.records(&world) == moving.old);
    done(finish(&world, &mut job));
    drop(job);
    moving.is_done(&world);
    let head = moving.alice.head(&world);
    assert_eq!(last_sync(&world, &moving.alice.did), (head.commit.to_text(), head.rev.to_text()));
}

/// What is written was made from the account's key and from the row of an older import too, so it isn't written if one of them has changed meanwhile. Today neither changes alone: whoever
/// activates an account writes its own row, which every request expects (`Job::submit`), and another import makes a commit, which the store compares. So this does it by hand.
#[test]
fn an_import_expects_the_key_as_it_was() {
    // Nothing is made from the password's row. So with that one the same steps show what a batch does that doesn't mind.
    for (key, is_minded) in [(b"k/sign" as &'static [u8], true), (b"c/", true), (b"p/", false)] {
        let world = World::new();
        let moving = moving(&world, 1_800_000);
        let (number, name) = (moving.alice.number, String::from_utf8_lossy(key));
        for file in [&moving.file, &moving.old_file] {
            // It is written as it was, right before the next batch.
            let server = world.server.clone();
            let submits = world.server.store.standin_submits();
            world.server.store.standin_meanwhile(Box::new(move || {
                let mut batch = crate::hose::batch();
                batch.meta.push((number, key.to_vec(), server.store.view(number, Reads::Wait).unwrap().meta(key).unwrap()));
                assert!(server.store.submit(batch).is_ok());
            }));
            done(finish(&world, &mut job_of(&moving.alice.token, file, How::Length)));
            assert_eq!(world.server.store.standin_submits(), submits + if is_minded { 3 } else { 2 }, "{name}");
        }
        assert!(moving.alice.records(&world) == moving.old);
    }
}

/// The rows that a repository's coming changes are made of what they were. If one of them changes in the middle they are made once more, and all others that change stay as they were written.
#[test]
fn rows_that_change_while_an_import_goes_on() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    let mut job = moving.job();
    begin(&world, &mut job);
    let upload = |bytes: &[u8]| world.ask(&Ask::upload(UPLOAD, "image/png", bytes).bearer(&moving.alice.token)).ok();
    let mut turns = 0;
    let reply = loop {
        // One that a new record names and that nobody has sent so far, one that no record names, and preferences
        match turns {
            1 => drop(upload(b"missing")),
            3 => drop(upload(b"nobody's")),
            5 => put(&world, moving.alice.number, vec![(b"n/".to_vec(), Some(b"[1]".to_vec())), (b"o/g/any".to_vec(), Some(b"of somebody else's".to_vec()))]),
            _ => {}
        }
        match turn(&world, &mut job) {
            Came::Again => turns += 1,
            Came::End(reply) => break reply,
        }
        assert!(turns < 40);
    };
    done(reply);
    drop(job);
    assert!(turns > 5, "{turns}");
    assert_eq!(world.server.store.standin_loads(), 1);
    assert!(moving.alice.records(&world) == moving.new);
    let blob = |bytes: &[u8]| server::Blob::read(&row(&world, moving.alice.number, format!("f/{}", blob_cid(bytes).to_text()).as_bytes()).unwrap()).unwrap();
    assert!(!blob(b"missing").is_temporary && !blob(b"stays").is_temporary && blob(b"nobody's").is_temporary);
    assert!(row(&world, moving.alice.number, b"n/").unwrap() == b"[1]" && row(&world, moving.alice.number, b"o/g/any").unwrap() == b"of somebody else's");
    // What waits for a record is that one, and all files that there are count.
    let staged = server::Staged::read(&row(&world, moving.alice.number, b"b/").unwrap()).unwrap();
    assert_eq!((staged.waiting.iter().map(|one| one.count).sum::<u64>(), staged.all), (1, [b"missing" as &[u8], b"stays", b"comes", b"nobody's"].map(|bytes| bytes.len() as u64).iter().sum()));
    let notes = rows(&world, 0, "b/");
    assert_eq!(notes.len(), 1);
    assert!(notes[0].0.ends_with(&blob_cid(b"nobody's").to_text()));
    // Its file goes with the record that names it.
    done(moving.alice.import(&world, &moving.old_file));
    assert!(world.server.files.open(moving.alice.number, &blob_cid(b"missing")).is_err() && world.server.files.open(moving.alice.number, &blob_cid(b"nobody's")).is_ok());
}

/// What a moderator says right before the import ends counts too, or it would be lost, or left behind.
#[test]
fn rows_that_change_at_the_last_moment() {
    for (what, is_minded) in [("a record that goes", true), ("a blob that a new record names", true), ("nothing of that", false)] {
        let world = World::new();
        let moving = moving(&world, 1_800_000);
        let (number, server) = (moving.alice.number, world.server.clone());
        let (goes, comes) = (format!("t/{NOTE}/000001").into_bytes(), format!("f/{}", moving.blobs[2].to_text()).into_bytes());
        let blob = |key: &[u8]| server::Blob::read(&row(&world, number, key).unwrap()).unwrap();
        assert!(blob(&comes).is_temporary);
        let (key, value) = match what {
            "a record that goes" => (goes.clone(), b"case 1".to_vec()),
            "a blob that a new record names" => (comes.clone(), server::Blob { takedown: Some("case 2".into()), ..blob(&comes) }.write()),
            _ => (b"n/".to_vec(), b"[]".to_vec()),
        };
        world.server.store.standin_meanwhile(Box::new(move || {
            let mut batch = crate::hose::batch();
            batch.meta.push((number, key, Some(value)));
            assert!(server.store.submit(batch).is_ok());
        }));
        let mut job = moving.job();
        let mut turns = 0;
        let reply = loop {
            match turn(&world, &mut job) {
                Came::Again => turns += 1,
                Came::End(reply) => break reply,
            }
        };
        done(reply);
        drop(job);
        println!("{what}: {turns} turns");
        assert_eq!(world.server.store.standin_loads(), 1);
        assert!(moving.alice.records(&world) == moving.new && row(&world, number, &goes).is_none());
        assert!(!blob(&comes).is_temporary && blob(&comes).takedown.is_some() == (what == "a blob that a new record names"));
        assert_eq!(row(&world, number, b"n/").is_some(), !is_minded);
    }
}

/// What each record points at has a row, as if a client had written the records one by one.
#[test]
fn links_of_a_large_repository() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    let subject = |i: u32| format!("at://did:plc:{i:024}/app.bsky.feed.post/3jzfcijpj2z2a");
    let of = |collection: &str, subject: Value| {
        let mut out = Vec::new();
        cbor::encode(&cbor::map(vec![("$type".into(), Value::Text(collection.into())), ("subject".into(), subject)]).unwrap(), &mut out);
        out
    };
    let strong = |i: u32| cbor::map(vec![("uri".to_string(), Value::Text(subject(i))), ("cid".into(), Value::Text(blob_cid(b"x").to_text()))]).unwrap();
    let mut records = moving.new.clone();
    let mut rows_are = Vec::new();
    for i in 0..60u32 {
        for collection in ["app.bsky.feed.like", "app.bsky.feed.repost", "app.bsky.graph.follow", "app.bsky.graph.block", "app.bsky.graph.listitem"] {
            // Two of them are about the same.
            let (key, about) = (format!("3k{i:04}"), i / 2);
            let is_account = collection.contains("graph");
            let named = if is_account { format!("did:plc:{about:024}") } else { subject(about) };
            records.insert(format!("{collection}/{key}"), of(collection, if is_account { Value::Text(named.clone()) } else { strong(about) }));
            if !collection.contains("listitem") {
                rows_are.push(format!("l/{collection}\0{named}\0{key}").into_bytes());
            }
        }
    }
    // The old repository has links too, and one of them stays.
    let old: Records = records.iter().filter(|record| record.0.ends_with("3k0001")).map(|record| (record.0.clone(), record.1.clone())).chain([("app.bsky.feed.like/3jold".to_string(), of("app.bsky.feed.like", strong(1000)))]).collect();
    done(moving.alice.import(&world, &Elsewhere::with(&moving.alice.did, &old).file()));
    assert_eq!(rows(&world, moving.alice.number, "l/").len(), 5);
    let theirs = Elsewhere::with(&moving.alice.did, &records);
    done(finish(&world, &mut job_of(&moving.alice.token, &theirs.file(), How::Length)));
    assert_eq!(world.server.store.standin_loads(), 1);
    rows_are.sort();
    let found = rows(&world, moving.alice.number, "l/");
    assert_eq!(found.iter().map(|row| row.0.clone().into_bytes()).collect::<Vec<_>>(), rows_are);
    assert!(found.iter().all(|row| row.1.is_empty()));
    // And each use of a blob says which commit brought it. listBlobs goes by that.
    let rev = moving.alice.head(&world).rev.to_text();
    let uses = rows(&world, moving.alice.number, "x/");
    assert!(uses.len() == 3 && uses.iter().all(|row| row.1 == rev.as_bytes()));
}

/// A file whose records name nothing but blobs, below keys as long as they may be, and each of these has a row of 900 bytes.
fn of_references(did: &str, records: usize) -> Vec<u8> {
    let collection = format!("{0}.{0}.{0}.{0}.{1}", "a".repeat(63), "b".repeat(61));
    let blobs: Vec<Cid> = (0..1000u32).map(|i| blob_cid(&i.to_be_bytes())).collect();
    let records = (0..records).map(|i| (format!("{collection}/{i:03}{}", "k".repeat(509)), picture(&blobs, Some(blob_cid(&(i as u32).to_be_bytes()))))).collect();
    Elsewhere::with(did, &records).file()
}

/// What all of it takes is clear before the first record is written, however little the file has: for what the account may have, for the disk, and for the points.
#[test]
fn a_small_file_that_says_much_is_refused_before_it_is_written() {
    let mut world = World::with(|config| config.account_data = 60_000_000);
    let alice = Mover::new(&world, "alice");
    let state = alice.state(&world);
    let file = of_references(&alice.did, 60);
    assert!(file.len() < 6_000_000);
    let read = |world: &World| looked(world)[2];
    let try_it = |world: &World| {
        let reply = finish(world, &mut job_of(&alice.token, &file, How::Chunked));
        // The records are read a second time when they are written, and their keys counted.
        assert_eq!(read(world) > 0, reply.status == 200, "{}", reply.text());
        nothing_is_left(world);
        reply
    };
    try_it(&world).is(413, "PayloadTooLarge", "This repository is too large to be imported here: it would take 61 MB with all that belongs to it, and an account may have 60 MB");
    assert!(alice.state(&world) == state);
    // The disk has room for all of that, but not for what is sorted meanwhile too.
    store::standin_free(10_000_000_000);
    world.restart(|config| (config.account_data, config.keep_free) = (70_000_000, 10_000_000_000 - 100_000_000));
    let reply = try_it(&world);
    assert_eq!((reply.status, reply.at("error").as_str()), (503, "NotEnoughResources"), "{}", reply.text());
    assert!(reply.at("message").contains("it lacks "), "{}", reply.text());
    assert!(alice.state(&world) == state);
    // One that is active has 5,000 points, which are enough for half a gigabyte of that. This one has used up so many that it can pay for the file and for looking at it, but not for what comes of it.
    world.restart(|config| (config.account_data, config.has_rate_limits) = (70_000_000, true));
    let used = |world: &World| world.server.limits.used(&world.server, alice.number, false);
    let mut spent = 0;
    while used(&world) < 4720 {
        spent += 1;
        alice.import(&world, &vec![0; if used(&world) < 4500 { 9_000_000 } else { 1_000_000 }]).is(400, "InvalidRequest", "the body isn't a CAR file of version 1");
    }
    assert!(spent < 20 && used(&world) < 4780, "{}", used(&world));
    let reply = try_it(&world);
    assert_eq!((reply.status, reply.at("error").as_str()), (429, "RateLimitExceeded"), "{}", reply.text());
    assert!(alice.state(&world) == state);

    world.restart(|config| (config.account_data, config.has_rate_limits) = (70_000_000, true));
    let mut job = job_of(&alice.token, &file, How::Chunked);
    let mut turns = 0;
    let reply = loop {
        match turn(&world, &mut job) {
            Came::Again => turns += 1,
            Came::End(reply) => break reply,
        }
    };
    done(reply);
    drop(job);
    assert_eq!(rows(&world, alice.number, "x/").len(), 60 * 1000);
    // What was said before was right.
    let has = world.server.store.view(alice.number, Reads::Wait).unwrap().size().unwrap();
    assert!((56_000_000..62_000_000).contains(&has), "{has}");
    // And that is what it costs, and not what its file has.
    let paid = (used(&world) - turns * STRIDE_COSTS) as u64;
    assert!((has / 210_000..has / 190_000).contains(&paid), "{paid} for {has}");
}

/// An account has as much as it may have, however that came. It can't have more, but it can be used, and make room.
#[test]
fn an_account_that_is_full() {
    let world = World::with(|config| {
        config.account_data = 6_000_000;
        config.appview = Some(crate::world::service("did:web:view.zz"));
    });
    let alice = Mover::new(&world, "alice");
    crate::accounts::steps::change(&world, &alice.did, |account| account.deactivated = None);
    let create = |rkey: &str, length: usize| {
        let body = format!(r#"{{"repo":"{}","collection":"{NOTE}","rkey":"{rkey}","record":{{"$type":"{NOTE}","text":"{}"}}}}"#, alice.did, "x".repeat(length));
        world.ask(&Ask::post("com.atproto.repo.createRecord", &body).bearer(&alice.token))
    };
    let full = "This account's records and settings may take 6 MB here, and they do. Delete some to make room: it is there when the server has written the account's file anew, within a week.";
    let mut count = 0;
    let reply = loop {
        let reply = create(&format!("n{count}"), 900_000);
        if reply.status != 200 {
            break reply;
        }
        count += 1;
        assert!(count < 20, "there is no end to it");
    };
    reply.is(400, "AccountDataFull", full);
    assert_eq!(count, 6);
    let state = alice.state(&world);
    let before = world.server.store.view(alice.number, Reads::Wait).unwrap().size().unwrap() as usize;
    let settings = |length: usize| format!(r#"{{"preferences":[{{"$type":"app.bsky.actor.defs#x","x":"{}"}}]}}"#, "y".repeat(length));
    let left = 6_000_000 - before;
    for ask in [
        Ask::post("app.bsky.actor.putPreferences", &settings(left)),
        Ask::post("com.atproto.repo.putRecord", &format!(r#"{{"repo":"{}","collection":"{NOTE}","rkey":"n0","record":{{"$type":"{NOTE}","text":"{}"}}}}"#, alice.did, "x".repeat(left))),
        Ask::upload(IMPORT, CAR, &Elsewhere::with(&alice.did, &[(format!("{NOTE}/a"), note(&"z".repeat(1_900_000)))].into_iter().collect()).file()),
    ] {
        world.ask(&ask.bearer(&alice.token)).is(400, "AccountDataFull", full);
    }
    assert!(alice.state(&world) == state);
    // Small things go on, and there is room again once something is gone.
    let small = format!(r#"{{"repo":"{}","writes":[{{"$type":"com.atproto.repo.applyWrites#delete","collection":"{NOTE}","rkey":"n1"}}]}}"#, alice.did);
    world.ask(&Ask::post("com.atproto.server.createAppPassword", r#"{"name":"an app"}"#).bearer(&alice.token)).ok();
    world.ask(&Ask::post("com.atproto.repo.applyWrites", &small).bearer(&alice.token)).ok();
    create("again", 900_000).ok();
    // And an empty repository is always allowed.
    done(alice.import(&world, &Elsewhere::with(&alice.did, &Records::new()).file()));
    done(alice.import(&world, &Elsewhere::with(&alice.did, &notes(0..5)).file()));
}

/// Whoever has an account's files open has the beginnings of their pages in memory, and long keys that differ only at their ends make these long. Nobody may have as much as all open files together, however it came.
#[test]
fn keys_that_are_too_much_alike() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    let state = moving.alice.state(&world);
    let most = world.server.store.most_fences();
    world.server.store.standin_fences(most + 1);
    let mut job = moving.job();
    finish(&world, &mut job).is(413, "PayloadTooLarge", "This repository is too large to be imported here: too many of its keys are long, and differ only at their ends");
    drop(job);
    assert!(moving.alice.state(&world) == state);
    crate::accounts::steps::change(&world, &moving.alice.did, |account| account.deactivated = None);
    let write = |what: &str, rest: &str| world.ask(&Ask::post(&format!("com.atproto.repo.{what}"), &format!(r#"{{"repo":"{}","collection":"{NOTE}","rkey":"000001"{rest}}}"#, moving.alice.did)).bearer(&moving.alice.token));
    let record = format!(r#","record":{{"$type":"{NOTE}"}}"#);
    write("putRecord", &record).is(400, "AccountDataFull", "Too many of this account's records have long keys that differ only at their ends. Delete some to make room: it is there when the server has written the account's file anew, within a week.");
    write("deleteRecord", "").ok();
    world.server.store.standin_fences(most);
    write("putRecord", &record).ok();
    crate::accounts::steps::change(&world, &moving.alice.did, |account| account.deactivated = Some(1));
    done(finish(&world, &mut moving.job()));
    nothing_is_left(&world);
}

/// Each record that is taken down has a row, and there can be more than are read at once.
#[test]
fn many_takedowns_and_an_import() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    let number = moving.alice.number;
    let taken = |rkey: &str| format!("t/{NOTE}/{rkey}").into_bytes();
    let new: Vec<String> = moving.new.keys().map(|key| key.split_once('/').unwrap().1.to_string()).collect();
    let gone = (0..2500).map(|i| taken(&format!("000000-{i:05}")));
    put(&world, number, gone.chain(new.iter().map(|rkey| taken(rkey))).map(|key| (key, Some(b"case".to_vec()))).collect());
    done(finish(&world, &mut moving.job()));
    assert_eq!(rows(&world, number, "t/").len(), new.len());
}

/// What a moderator has said of a record stays with it, and goes with it. The same for a blob.
#[test]
fn takedowns_and_an_import() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    let number = moving.alice.number;
    let taken = |rkey: &str| format!("t/{NOTE}/{rkey}").into_bytes();
    let (stays, goes) = (taken("000000-large"), taken("000001"));
    put(&world, number, vec![(stays.clone(), Some(b"case 1".to_vec())), (goes.clone(), Some(b"case 2".to_vec()))]);
    for blob in [0, 1] {
        let key = format!("f/{}", moving.blobs[blob].to_text()).into_bytes();
        let mut its = server::Blob::read(&row(&world, number, &key).unwrap()).unwrap();
        its.takedown = Some("case 3".into());
        put(&world, number, vec![(key, Some(its.write()))]);
    }
    done(finish(&world, &mut moving.job()));
    assert!(moving.alice.records(&world) == moving.new);
    assert_eq!((row(&world, number, &stays), row(&world, number, &goes)), (Some(b"case 1".to_vec()), None));
    let blob = |blob: usize| server::Blob::read(&row(&world, number, format!("f/{}", moving.blobs[blob].to_text()).as_bytes()).unwrap()).unwrap();
    // Nobody uploads the first one again, though its file is gone.
    assert!(blob(0).is_gone && blob(0).takedown.is_some() && !blob(1).is_gone && blob(1).takedown.is_some());
    assert_eq!([0, 1].map(|blob| world.server.files.open(number, &moving.blobs[blob]).is_ok()), [false, true]);
}

#[test]
fn an_import_begins_anew_if_somebody_else_writes() {
    // As if somebody wrote with a session of the account, which only one that is active can.
    let write = |world: &World, moving: &Moving, rkey: &str| {
        let active = |is_active: bool| crate::accounts::steps::change(world, &moving.alice.did, |account| account.deactivated = if is_active { None } else { Some(1) });
        active(true);
        let body = format!(r#"{{"repo":"{}","collection":"{NOTE}","rkey":"{rkey}","record":{{"$type":"{NOTE}"}}}}"#, moving.alice.did);
        world.ask(&Ask::post("com.atproto.repo.createRecord", &body).bearer(&moving.alice.token)).ok();
        active(false);
    };
    // Also when it is at the records, or behind them: nothing that it knew of the new files counts any more.
    for turns in 0.. {
        let world = World::new();
        let moving = moving(&world, 1_800_000);
        let mut job = moving.job();
        begin(&world, &mut job);
        if (0..turns).any(|_| matches!(turn(&world, &mut job), Came::End(_))) {
            assert!(turns > 3, "{turns}");
            break;
        }
        write(&world, &moving, "zzz");
        done(finish(&world, &mut job));
        drop(job);
        moving.is_done(&world);
        assert_eq!(world.server.store.standin_loads(), 2);
    }

    // Whoever does it each time keeps it from its end, but not for ever.
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    let mut job = moving.job();
    for number in 0..4 {
        begin(&world, &mut job);
        write(&world, &moving, &format!("zzz{number}"));
    }
    finish(&world, &mut job).is(503, "NotEnoughResources", "Not Enough Resources");
    drop(job);
    assert!(moving.alice.records(&world).len() == moving.old.len() + 4);
    nothing_is_left(&world);
}

/// By the end all of it is written, so it isn't given up at once because the store has no room for a batch at the moment, or because somebody else comes first.
#[test]
fn an_import_waits_for_the_store_at_its_end() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    let store = &world.server.store;
    let after = |wait: u64, then: &(dyn Fn() + Sync), job: &mut Job| {
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(wait));
                then();
            });
            finish(&world, job)
        })
    };
    for what in ["full", "no next file", "conflicts"] {
        done(moving.alice.import(&world, &moving.old_file));
        world.ask(&Ask::upload(UPLOAD, "image/png", b"comes").bearer(&moving.alice.token)).ok();
        let (mut job, loads) = (moving.job(), store.standin_loads());
        begin(&world, &mut job);
        done(match what {
            "full" => {
                store.standin_full(true);
                after(300, &|| store.standin_full(false), &mut job)
            }
            // Longer than others wait for it
            "no next file" => {
                store.standin_not_yet(true);
                after(6000, &|| store.standin_not_yet(false), &mut job)
            }
            _ => {
                store.standin_conflicts(20);
                finish(&world, &mut job)
            }
        });
        drop(job);
        assert_eq!(store.standin_loads(), loads + 1, "{what}");
        moving.is_done(&world);
    }
    // It waits for the file before it begins too.
    done(moving.alice.import(&world, &moving.old_file));
    store.standin_not_yet(true);
    let mut job = moving.job();
    done(after(1000, &|| store.standin_not_yet(false), &mut job));
}

/// It waited for the file, and then for longer than that may take because the store had much to do. If a file is missing again after that, it waits as if it were the first time.
#[test]
fn time_behind_others_is_no_time_without_a_file() {
    let world = World::new();
    let moving = moving(&world, 100);
    let store = &world.server.store;
    let mut job = job_of(&moving.alice.token, &moving.old_file, How::Length);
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
    done(finish(&world, &mut job));
}

#[test]
fn an_import_waits_for_memory() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    let waits = |job: &mut Job| {
        let submits = world.server.store.standin_submits();
        for _ in 0..5 {
            assert!(matches!(turn(&world, job), Came::Again));
        }
        assert_eq!((world.server.store.standin_submits(), world.server.store.standin_loads()), (submits, 0), "it doesn't wait");
    };
    // Others have all the memory. This one waits with its file, and says nothing to whoever sent it.
    let mut others = world.server.indexes.take(INDEXES).unwrap();
    let mut job = moving.job();
    waits(&mut job);
    // It takes what it needs, which is far less than what the largest does.
    others.shrink(INDEXES - 75_000_000);
    begin(&world, &mut job);
    assert!(world.server.indexes.take(75_000_000).is_none());
    drop(others);
    assert!(world.server.indexes.take(325_000_000).is_some());
    // What the store has still to write doesn't matter to it, as it adds next to nothing to that. One that comes in one batch waits.
    world.server.store.standin_tail(202_000_000);
    let bob = Mover::new(&world, "bob");
    let mut small = Ask::upload(IMPORT, CAR, &Elsewhere::with(&bob.did, &notes(0..5)).file()).bearer(&bob.token).job();
    for _ in 0..5 {
        assert!(matches!(turn(&world, &mut small), Came::Again));
    }
    done(finish(&world, &mut job));
    world.server.store.standin_tail(201_000_000);
    done(finish(&world, &mut small));
    drop((job, small));
    moving.is_done(&world);
}

/// A file of more blocks than its length lets anybody expect: more memory than it has asked for, which has to be there, and nobody waits for it with a part of it.
#[test]
fn an_index_that_grows() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let theirs = Elsewhere::with(&alice.did, &notes(0..10));
    let mut file = theirs.file();
    for i in 0..900_000u32 {
        let block = i.to_le_bytes();
        car::write_block(&Cid::of(Codec::Raw, &block), &block, &mut file);
    }
    let mut others = world.server.indexes.take(INDEXES - 80_000_000).unwrap();
    let mut job = job_of(&alice.token, &file, How::Length);
    for _ in 0..12 {
        assert!(matches!(turn(&world, &mut job), Came::Again));
    }
    assert!(world.server.store.standin_loads() == 0 && world.server.indexes.take(80_000_000).is_some(), "it waits, and keeps what others could use");
    others.shrink(INDEXES - 150_000_000);
    done(finish(&world, &mut job));
    drop((job, others));
    assert!(alice.records(&world) == notes(0..10));
    nothing_is_left(&world);
}

/// What the account has and the file leaves out takes memory too, once its keys are looked at. If there isn't as much it begins anew with all that there is for imports, and waits for that with nothing in hand.
#[test]
fn an_index_that_grows_with_what_is_left_out() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let mut records = notes(0..20_000);
    done(alice.import(&world, &Elsewhere::with(&alice.did, &records).file()));
    let here: HashSet<[u8; 32]> = Elsewhere::with(&alice.did, &records).blocks().iter().map(|block| block.0.digest).collect();
    records.extend((0..20).map(|i| (format!("{NOTE}/zz{i:02}"), note(&format!("{i:02}{}", "x".repeat(1_800_000))))));
    let theirs = Elsewhere::with(&alice.did, &records);
    let file = theirs.file_with(|_| {}, theirs.blocks().into_iter().filter(|block| !here.contains(&block.0.digest)).collect());
    let whole = memory(&world);
    let mut others = world.server.indexes.take(whole - 80_000_000).unwrap();
    let mut job = job_of(&alice.token, &file, How::Length);
    begin(&world, &mut job);
    // By now it has what its own blocks need. Somebody else takes the rest, so there is nothing for 20,000 records more.
    let rest = world.server.indexes.take(memory(&world)).unwrap();
    let mut turns = 0;
    while memory(&world) < 70_000_000 {
        assert!(matches!(turn(&world, &mut job), Came::Again));
        turns += 1;
        assert!(turns < 6, "it has to give back what it had");
    }
    drop(rest);
    others.shrink(100_000_000);
    for _ in 0..3 {
        assert!(matches!(turn(&world, &mut job), Came::Again));
    }
    assert_eq!((memory(&world), world.server.store.standin_loads()), (whole - 100_000_000, 1), "and takes no part of what it needs");
    drop(others);
    done(finish(&world, &mut job));
    drop(job);
    assert!(alice.records(&world) == records);
    nothing_is_left(&world);
}

/// So much of the memory for imports is free, to 100 kB.
fn memory(world: &World) -> usize {
    (0..=4000).rev().map(|part| part * 100_000).find(|bytes| world.server.indexes.take(*bytes).is_some()).unwrap()
}

/// Before the file is looked at nobody knows how many blocks it has. Once that is known the memory for all others is there for whoever comes.
#[test]
fn an_index_that_shrinks() {
    let world = World::new();
    let moving = moving(&world, 1_800_000);
    let mut job = moving.job();
    let most_left = |world: &World| (0..80).find(|mb| world.server.indexes.take(INDEXES - mb * 1_000_000).is_some());
    let mut turns = 0;
    while world.server.store.standin_loads() == 0 {
        assert!(matches!(turn(&world, &mut job), Came::Again));
        assert!(most_left(&world) >= Some(71));
        turns += 1;
        assert!(turns < 9);
    }
    assert_eq!(most_left(&world), Some(71));
    done(finish(&world, &mut job));
}

#[test]
fn a_large_import_is_paid_for() {
    let mut world = World::new();
    let moving = moving(&world, 1_800_000);
    let used = |world: &World| world.server.limits.used(&world.server, moving.alice.number, false);
    world.restart(|config| config.has_rate_limits = true);
    let mut job = moving.job();
    let mut turns = 0;
    let reply = loop {
        match turn(&world, &mut job) {
            Came::Again => turns += 1,
            Came::End(reply) => break reply,
        }
    };
    done(reply);
    drop(job);
    // The file costs a point for each 200 KB, and so does what is written, of which only what is more counts. And each stride costs 20.
    let paid = used(&world);
    let written = (moving.file.len() / 10).div_ceil(20_000) as u32;
    assert!((written..written + 10).contains(&(paid - turns * STRIDE_COSTS)), "{paid} for {written} and {turns} turns");
    // Its other writes cost nothing of that, and this none of what they cost.
    assert_eq!(world.server.limits.used(&world.server, moving.alice.number, true), 0);
    // The same once more changes nothing, and is looked at all the same.
    done(finish(&world, &mut moving.job()));
    assert!((written + 2 * STRIDE_COSTS..paid).contains(&(used(&world) - paid)));

    // With fewer points than all of it costs, nothing comes of it.
    done(moving.alice.import(&world, &moving.old_file));
    world.restart(|config| config.has_rate_limits = true);
    use_up(&world, &moving.alice, false, paid - STRIDE_COSTS);
    let state = moving.alice.state(&world);
    finish(&world, &mut moving.job()).is(429, "RateLimitExceeded", "Rate Limit Exceeded");
    assert!(moving.alice.state(&world) == state);
    nothing_is_left(&world);
    // With fewer than the file costs, nobody reads it.
    world.restart(|config| config.has_rate_limits = true);
    use_up(&world, &moving.alice, false, written);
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

/// Small files that would keep the thread busy for long: a large record that thousands of keys name, a few of them, and one that names thousands of files. Each block is hashed once, each
/// stride is paid for before it is made and is no longer than others may have to wait, and it ends when the points do. What is written of the first two is no more than their file has.
#[test]
fn a_look_costs_what_it_does() {
    let large = |i: usize| note(&format!("{i}{}", "x".repeat(1_000_000)));
    let files: Vec<Cid> = (0..3000u32).map(|i| blob_cid(&i.to_le_bytes())).collect();
    for (what, records, keys) in [("one record", vec![large(0)], 1000), ("five records", (0..5).map(large).collect(), 1000), ("a record with many files", vec![picture(&files, None)], 300)] {
        let mut world = World::new();
        let alice = Mover::new(&world, "alice");
        with_limits(&mut world);
        let (file, blocks) = named_often(&alice.did, keys, &records);
        assert!(file.len() < 10_000_000, "{what}");
        let read = ((file.len() / 10).div_ceil(20_000) as u32).max(1);
        let state = alice.state(&world);
        let mut job = job_of(&alice.token, &file, How::Length);
        let (mut turns, mut before) = (0, 0);
        let reply = loop {
            let came = turn(&world, &mut job);
            // The last run may only have found out that it can't go on.
            let (work, strides) = (work(&world), u64::from((world.server.limits.used(&world.server, alice.number, false).saturating_sub(read)) / STRIDE_COSTS));
            assert!(work <= strides * STRIDE * 5 / 4 + 3_000_000, "{what}: {work} for {strides} strides");
            assert!(work - before <= STRIDE * 5 / 4 + 5_000_000, "{what}: {} at once", work - before);
            before = work;
            match came {
                Came::Again => turns += 1,
                Came::End(reply) => break reply,
            }
        };
        done(reply);
        drop(job);
        assert!(turns > 5 && alice.records(&world).len() == keys, "{what}: {turns}");
        assert_eq!(looked(&world)[0], length_of(&blocks[1..]) + commit_length(&file), "{what}");
        nothing_is_left(&world);

        // Whoever has fewer points finds that out sooner, and has none then.
        done(alice.import(&world, &Elsewhere::with(&alice.did, &Records::new()).file()));
        with_limits(&mut world);
        use_up(&world, &alice, false, 100);
        let state = if what.is_empty() { state } else { alice.state(&world) };
        let first = work(&world);
        finish(&world, &mut job_of(&alice.token, &file, How::Length)).is(429, "RateLimitExceeded", "Rate Limit Exceeded");
        assert!(alice.state(&world) == state);
        assert!(work(&world) - first <= 5 * STRIDE * 5 / 4, "{what}: {}", work(&world) - first);
        alice.import(&world, &Elsewhere::with(&alice.did, &Records::new()).file()).is(429, "RateLimitExceeded", "Rate Limit Exceeded");
        nothing_is_left(&world);
    }
}

/// Rows are what a small file can make much of: thousands of keys that name one record with thousands of files. It ends when that is more than an hour has points for.
#[test]
fn rows_that_a_small_file_makes() {
    let mut world = World::new();
    let alice = Mover::new(&world, "alice");
    // An hour has 5,000 points then.
    world.restart(|config| (config.has_rate_limits, config.account_data) = (true, 40_000_000));
    let files: Vec<Cid> = (0..3000u32).map(|i| blob_cid(&i.to_le_bytes())).collect();
    let file = named_often(&alice.did, 20_000, &[picture(&files, None)]).0;
    let state = alice.state(&world);
    let reply = finish(&world, &mut job_of(&alice.token, &file, How::Length));
    // By its work or by what it writes, whichever comes first
    assert!([429, 413].contains(&reply.status), "{}", reply.text());
    assert!(alice.state(&world) == state);
    nothing_is_left(&world);
}

/// With small records most of a look goes into the keys, and not into bytes. Others have their turn all the same, also while only the tree is walked through.
#[test]
fn a_key_costs_more_than_its_bytes() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let (file, _) = named_often(&alice.did, 260_000, &[note(&"x".repeat(200))]);
    let mut job = job_of(&alice.token, &file, How::Length);
    let (mut turns, mut before, mut read) = (0, 0, 0);
    let reply = loop {
        let came = turn(&world, &mut job);
        let [_, all, keys, _] = looked(&world);
        assert!(keys > 0 || all - read < 16_000_000, "{} of its nodes at once", all - read);
        read = all;
        let work = work(&world);
        assert!(work - before <= STRIDE * 5 / 4 + 5_000_000, "{} at once", work - before);
        (turns, before) = (turns + 1, work);
        if let Came::End(reply) = came {
            break reply;
        }
    };
    done(reply);
    assert!(before > 260_000_000 && turns >= 11, "{before} in {turns}");
}

/// A record of half a megabyte can have 480,000 values in it, and to read those takes 25 times as long as to hash it. So it is looked at once, however many keys name it, and whoever wants the thread has it after
/// every fourth of them, or fifth.
#[test]
fn a_record_of_many_values_costs_more_than_its_bytes() {
    let mut world = World::new();
    let alice = Mover::new(&world, "alice");
    with_limits(&mut world);
    let large = |number: i64| {
        let arrays = Value::Array((0..240_000).map(|_| Value::Array(vec![Value::Int(0)])).collect());
        let mut record = Vec::new();
        cbor::encode(&cbor::map(vec![("a".to_string(), arrays), ("n".into(), Value::Int(number)), ("$type".to_string(), Value::Text(NOTE.to_string()))]).unwrap(), &mut record);
        (Cid::of(Codec::DagCbor, &record), record)
    };
    // The array and all that is in it, a number, and a text
    let count = 480_000 + 3;
    let records: Vec<_> = (0..20).map(large).collect();
    let mut values: Vec<Cid> = (0..90).map(|i| records[i % 20].0).collect();
    values[89] = Cid::of(Codec::DagCbor, b"not in the file");
    let (file, _) = named(&alice.did, &values, records);
    assert!(file.len() < 12_000_000);
    let state = alice.state(&world);
    let mut job = job_of(&alice.token, &file, How::Length);
    let (mut turns, mut before) = (0, 0);
    let reply = loop {
        let came = turn(&world, &mut job);
        let values = looked(&world)[3];
        assert!(values - before <= 5 * count, "{} at once", values - before);
        before = values;
        match came {
            Came::Again => turns += 1,
            Came::End(reply) => break reply,
        }
    };
    reply.is(400, "InvalidRequest", &format!("Could not parse record at '{NOTE}/000089'"));
    drop(job);
    // The nodes have some values too.
    assert!((20 * count..20 * count + 2000).contains(&before), "{before}");
    assert!(turns >= 5 && alice.state(&world) == state, "{turns}");
    assert!(world.server.limits.used(&world.server, alice.number, false) >= 5 * STRIDE_COSTS);
    nothing_is_left(&world);
}

/// Nothing hashes a block of the file again, however many keys name it, and it is written once.
#[test]
fn a_block_is_hashed_once() {
    let mut world = World::new();
    let alice = Mover::new(&world, "alice");
    with_limits(&mut world);
    let large = note(&"x".repeat(1_000_000));
    let (file, blocks) = named_often(&alice.did, 60, std::slice::from_ref(&large));
    let mut job = job_of(&alice.token, &file, How::Length);
    let reply = finish(&world, &mut job);
    drop(job);
    done(reply);
    assert!(alice.records(&world).values().all(|record| *record == large) && alice.records(&world).len() == 60);
    assert_eq!(looked(&world)[0], length_of(&blocks[1..]) + commit_length(&file));
    let used = u64::from(world.server.limits.used(&world.server, alice.number, false));
    // One of 60 MB would cost 300 points and more.
    assert!(used < 300, "{used}");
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
    let reply = finish(&world, &mut job_of(&alice.token, &file, How::Length));
    assert_eq!(reply.status, 400, "{}", reply.text());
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
    done(finish(&world, &mut long));
    assert_eq!(alice.records(&world).len(), 200);
}

/// So many bytes are free on the disk that has this world's files.
fn free(world: &World) -> u64 {
    let folder = world.server.config.blobs.parent().unwrap();
    let output = std::process::Command::new("df").args(["--output=avail", "-B1"]).arg(folder).output().unwrap();
    String::from_utf8(output.stdout).unwrap().lines().nth(1).unwrap().trim().parse().unwrap()
}

/// The disk has to have room for all that an import would write, before it writes any of it, and the answer says how much is missing. If it is full in the middle nothing comes of it.
#[test]
fn an_import_that_the_disk_has_no_room_for() {
    let mut world = World::new();
    let moving = moving(&world, 1_800_000);
    let state = moving.alice.state(&world);
    // How much is free is told here, as others use this disk too.
    store::standin_free(10_000_000_000);
    let length = moving.file.len() as u64;
    let refused = |reply: Reply| {
        assert_eq!((reply.status, reply.at("error").as_str()), (503, "NotEnoughResources"), "{}", reply.text());
        reply.at("message")
    };
    let words = "This server's disk has no room for a repository of this size";
    // The file itself, and two and a half times as much for what comes of it
    let whole = length + length * 5 / 2;
    for (room, is_enough) in [(whole - 49_990_000, false), (whole + 1_000_000, true)] {
        world.restart(|config| config.keep_free = 10_000_000_000 - room);
        let reply = finish(&world, &mut moving.job());
        if is_enough {
            done(reply);
        } else {
            assert_eq!(refused(reply), format!("{words}: it lacks 50 MB for this one"));
            assert!(moving.alice.state(&world) == state);
        }
        nothing_is_left(&world);
    }
    done(moving.alice.import(&world, &moving.old_file));
    let state = moving.alice.state(&world);
    // Others have written so much by the time it is at it that there is no more, or the disk says so itself.
    for is_seen in [true, false] {
        world.restart(|_| ());
        store::standin_free(10_000_000_000);
        let mut job = moving.job();
        begin(&world, &mut job);
        if is_seen {
            store::standin_free(1);
        } else {
            world.server.store.standin_fail_loads(true);
        }
        let said = refused(finish(&world, &mut job));
        assert_eq!(said.contains("it lacks"), is_seen, "{said}");
        assert!(said.starts_with(words) && moving.alice.state(&world) == state);
        drop(job);
        world.server.store.standin_fail_loads(false);
        nothing_is_left(&world);
    }
    // The same once it is known what all of it takes and there was room for that.
    store::standin_free(10_000_000_000);
    let mut job = moving.job();
    begin(&world, &mut job);
    assert!(matches!(turn(&world, &mut job), Came::Again));
    store::standin_free(1);
    assert!(refused(finish(&world, &mut job)).contains("it lacks") && moving.alice.state(&world) == state);
    drop(job);
    nothing_is_left(&world);
    // One that is one batch needs room too.
    store::standin_free(10_000_000_000);
    world.restart(|config| config.keep_free = 10_000_000_000);
    assert!(refused(moving.alice.import(&world, &moving.old_file)).starts_with(words));
    assert!(moving.alice.state(&world) == state);
}

/// There is room for one of them and not for two. Whoever comes later hears that before their file is there, and not when the disk is full.
#[test]
fn two_imports_and_room_for_one() {
    let mut world = World::new();
    let movers = [Mover::new(&world, "alice"), Mover::new(&world, "bob")];
    let files: Vec<Vec<u8>> = movers.iter().map(|one| {
        let records = (0..20).map(|i| (format!("{NOTE}/{i:02}"), note(&format!("{} {i:02}{}", one.did, "x".repeat(1_700_000))))).collect();
        Elsewhere::with(&one.did, &records).file()
    }).collect();
    let whole = files[0].len() as u64 * 7 / 2;
    store::standin_free(10_000_000_000);
    world.restart(|config| config.keep_free = 10_000_000_000 - whole * 3 / 2);
    let job = |i: usize| job_of(&movers[i].token, &files[i], How::Length);
    // While the file of the first comes, and until it is known what all of it takes
    for turns in [0, 1, 3] {
        let mut first = job(0);
        if turns == 0 {
            assert!(matches!(first.run(&world.server, Reads::Cached), Step::Receive) && first.receive(&world.server).is_ok());
        }
        for _ in 0..turns {
            assert!(matches!(turn(&world, &mut first), Came::Again), "{turns}");
        }
        let reply = finish(&world, &mut job(1));
        assert_eq!((reply.status, reply.at("error").as_str()), (503, "NotEnoughResources"), "{turns}: {}", reply.text());
        // Small things go on.
        world.ask(&Ask::upload(UPLOAD, "image/png", &[turns as u8; 1000]).bearer(&movers[1].token)).ok();
        drop(first);
    }
    // It takes less than anybody feared. So there is room for both once that is known, and it stays so while more and more of it is written.
    world.restart(|config| config.keep_free = 10_000_000_000 - whole * 27 / 20);
    let mut free = Vec::new();
    for turns in 1.. {
        let mut first = job(0);
        if (0..turns).any(|_| matches!(turn(&world, &mut first), Came::End(_))) {
            break;
        }
        free.push(finish(&world, &mut job(1)).status);
        drop(first);
        nothing_is_left(&world);
    }
    assert!(free.ends_with(&[200, 200]) && free[0] == 503, "{free:?}");
}

/// Each file may leave out what is here, so a repository could grow with each. There is an end to that too.
#[test]
fn a_repository_that_grows_with_each_file() {
    let world = World::with(|config| config.account_data = 90_000_000);
    let alice = Mover::new(&world, "alice");
    let mut records = Records::new();
    let mut had = Vec::new();
    for round in 0..4 {
        records.extend((0..20).map(|i| (format!("{NOTE}/{round}-{i:02}"), note(&format!("{round} {i:02}{}", "x".repeat(1_700_000))))));
        let theirs = Elsewhere::with(&alice.did, &records);
        let mut blocks = theirs.blocks();
        blocks.retain(|block| !had.contains(&block.0.digest));
        let file = file_of(&[theirs.head.unwrap().commit], &blocks);
        assert!((34_000_000..36_000_000).contains(&file.len()));
        let reply = finish(&world, &mut job_of(&alice.token, &file, How::Length));
        if round < 2 {
            done(reply);
            assert!(alice.records(&world) == records);
            had.extend(blocks.iter().map(|block| block.0.digest));
        } else {
            reply.is(413, "PayloadTooLarge", "This repository is too large to be imported here: it would take 102 MB with all that belongs to it, and an account may have 90 MB");
            assert_eq!(alice.records_count(&world), 40);
            break;
        }
    }
    nothing_is_left(&world);
}

/// Whoever doesn't say how long the file is may send no more than anybody else. These are cut off too, one after as much as there may be, and one after more.
#[test]
fn a_file_that_goes_on_and_on() {
    let world = World::with(|config| config.account_data = 900_000_000);
    let alice = Mover::new(&world, "alice");
    let state = alice.state(&world);
    let piece = 900_000_000 / 200;
    for (pieces, status, message) in [(200, 400, "the body ended too early"), (201, 413, "This repository is too large to be imported here: its file may have 900 MB at the most")] {
        let mut job = job_with(&alice.token, ("Transfer-Encoding", "chunked".into()), Incoming::standin_often(vec![0; piece], pieces));
        let reply = finish(&world, &mut job);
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
        (45_000_000, Some(14_000_000), 1000, true),
        (45_000_000, Some(12_000_000), 1000, false),
        // Without a length it is asked for each 32 MiB that have come.
        (20_000_000, None, 40_000_000, true),
        (20_000_000, None, 30_000_000, false),
        // And then for what comes of it too, as if this were all.
        (45_000_000, None, 40_000_000, true),
        (120_000_000, None, 40_000_000, false),
    ] {
        world.restart(|config| config.keep_free = 10_000_000_000 - room);
        let header = length.map_or(("Transfer-Encoding", "chunked".to_string()), |length: usize| ("Content-Length", length.to_string()));
        let reply = finish(&world, &mut job_with(&alice.token, header, Incoming::standin(&zeros[..came], false)));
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
pub fn session(world: &World, did: &str, seconds: u64) -> String {
    let json = |text: &str| json::parse(text.as_bytes(), &cbor::Limits { depth: 8, items: 100 }).unwrap_or_else(|_| panic!("{text}"));
    let now = now_ms() / 1000;
    let number = world.server.store.account(did).unwrap();
    let epoch = server::Account::read(&row(world, number, b"a/").unwrap()).unwrap().epoch;
    let claims = json(&format!(r#"{{"aud":"did:web:pds.test","sub":"{did}","scope":"com.atproto.access","epoch":{epoch},"iat":{now},"exp":{}}}"#, now + seconds));
    token::sign_hs256(&hash::HmacKey::new(b"a secret of the tests"), &json(r#"{"typ":"at+jwt","alg":"HS256"}"#), &claims)
}

/// Whoever has stolen a session of an account that isn't active can begin an import of their own. A new password ends that, and its owner has what there was, and doesn't have to
/// wait for an hour that has points again.
#[test]
fn a_new_password_ends_an_import() {
    for activates in [true, false] {
        let mut world = World::new();
        let mut moving = moving(&world, 1_800_000);
        moving.settle(&world);
        // What the owner has kept is large too.
        let mut own = moving.old.clone();
        own.extend((0..20).map(|i| (format!("{NOTE}/own-{i:02}"), note(&format!("{i:02}{}", "y".repeat(1_800_000))))));
        let theirs = Elsewhere::with(&moving.alice.did, &own);
        let backup = theirs.file();
        let pages = std::mem::take(&mut world.net.lock().unwrap().pages);
        with_limits(&mut world);
        world.net.lock().unwrap().pages = pages;

        // After this one the thief has used up nearly all points for moving in too.
        use_up(&world, &moving.alice, false, 600);
        let (events, state) = (world.events().len(), moving.alice.state(&world));
        let mut thief = moving.job();
        begin(&world, &mut thief);
        crate::accounts::steps::change(&world, &moving.alice.did, |account| account.epoch += 1);
        moving.alice.token = session(&world, &moving.alice.did, 600);
        // The owner's file is there, and waits until the other one has noticed. That one is in the same line, so this doesn't take long.
        let mut job = job_of(&moving.alice.token, &backup, How::Length);
        for _ in 0..8 {
            assert!(matches!(turn(&world, &mut job), Came::Again));
        }
        finish(&world, &mut thief).is(400, "ExpiredToken", "Token has been revoked");
        drop(thief);
        assert!(moving.alice.records(&world) == moving.old && moving.alice.head(&world).commit.to_text() == state.0 && world.events().len() == events);
        if activates {
            drop(job);
        } else {
            done(finish(&world, &mut job));
            drop(job);
            assert!(moving.alice.records(&world) == own);
        }
        assert_eq!(moving.activate(&world).status, 200);

        // Others hear of one commit, which is the one that is there.
        let news = world.events().split_off(events);
        assert_eq!(news.iter().map(|event| event.0.as_str()).collect::<Vec<_>>(), ["#account", "#identity", "#sync"]);
        let head = moving.alice.head(&world);
        assert_eq!(last_sync(&world, &moving.alice.did), (head.commit.to_text(), head.rev.to_text()));
        moving.alice.signed(&world);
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
        let reply = finish(&world, &mut job_of(&token, &file, How::Length));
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
    let (used, half) = (|| world.server.limits.used(&world.server, moving.alice.number, false), moving.file.len() / 2);
    let mut costs = 0;
    for (length, came) in [(moving.file.len().to_string(), moving.file.len()), (String::new(), half)] {
        let header = if length.is_empty() { ("Transfer-Encoding", "chunked".to_string()) } else { ("Content-Length", length) };
        let mut job = job_with(&moving.alice.token, header, Incoming::standin(&moving.file[..half], false));
        finish(&world, &mut job).is(400, "InvalidRequest", "the body ended too early, or came too slowly");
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
        finish(&world, &mut moving.job()).is(503, "NotEnoughResources", "Not Enough Resources");
        crate::accounts::steps::change(&world, &moving.alice.did, |account| account.epoch += 1);
        let token = session(&world, &moving.alice.did, 600);
        done(finish(&world, &mut job_of(&token, &moving.file, How::Length)));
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
    let used = || world.server.limits.used(&world.server, bob.number, false);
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
        let (before, reply) = (used(), finish(&world, &mut job));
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
    begin(&world, &mut job);
    let is_over = || world.ask(&Ask::get(STATUS, "").bearer(&token)).status != 200;
    while !is_over() {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    done(finish(&world, &mut job));
    drop(job);
    moving.is_done(&world);
    // Nobody can begin with it.
    let reply = finish(&world, &mut job_of(&token, &moving.file, How::Length));
    assert_eq!((reply.status, reply.at("error").as_str()), (400, "ExpiredToken"));

    // What became of the account since counts at once: a takedown, and a new password, which may be there because somebody stole this session.
    for (status, error) in [(401, "AccountTakedown"), (400, "ExpiredToken")] {
        done(moving.alice.import(&world, &moving.old_file));
        let mut job = moving.job();
        begin(&world, &mut job);
        let before = moving.alice.head(&world).commit;
        let change = |is_changed: bool| crate::accounts::steps::change(&world, &moving.alice.did, |account| {
            account.takedown = (is_changed && status == 401).then(|| "case".to_string());
            account.epoch = account.epoch.wrapping_add_signed(if status == 401 { 0 } else if is_changed { 1 } else { -1 });
        });
        change(true);
        let reply = finish(&world, &mut job);
        drop(job);
        assert_eq!((reply.status, reply.at("error").as_str()), (status, error), "{}", reply.text());
        assert!(moving.alice.head(&world).commit == before);
        nothing_is_left(&world);
        change(false);
    }
    done(finish(&world, &mut moving.job()));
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
    let mut turns = 0;
    let (mut token, mut before) = (first.at("refreshJwt"), seen());
    loop {
        match turn(&world, &mut job) {
            Came::Again => turns += 1,
            Came::End(reply) => break done(reply),
        }
        assert!(before.is_some() && seen() == before);
        from(&format!("198.51.{turns}.1"), sign_in(&moving.alice.did, "alice-pass"));
        assert!(seen() != before);
        // As if a day had gone by, so that the session renews it.
        crate::accounts::networks::age(&world, moving.alice.number, 1);
        before = seen();
        token = from("198.51.100.1", refresh(&token)).at("refreshJwt");
        assert!(seen() != before);
        before = seen();
    }
    assert!(turns >= 6 && seen() == before);
    drop(job);
    moving.is_done(&world);
    assert_eq!(moving.activate(&world).status, 200);
    assert!(seen() == before);
}
