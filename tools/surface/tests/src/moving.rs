//! An account that comes from another server: its records as a file, what it lacks then, and keys that are reserved for it.
//!
//! Of 41 mistakes that were planted into import.rt, moving.rt, keys.rt and their neighbours these notice all but one. DESIGN.md says why nobody could.

use crate::accounts::status::{DOWN, UP, order, take};
use crate::accounts::steps::{Act, Stranger, put, row, rows, walk};
use crate::blobs::cid_of as blob_cid;
use crate::sync::Car;
use crate::world::{Ask, Reply, World, encoded, now_ms};
use cbor::{Cid, Codec, Value};
use curve::{Curve, PublicKey, SecretKey};
use mst::{BlockError, Blocks, Step as Found, Walk};
use repo::Write;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use store::{Batch, Head, Reads, Store};
use syntax::{Did, Tid};

mod behind;
pub mod large;

pub const IMPORT: &str = "com.atproto.repo.importRepo";
const STATUS: &str = "com.atproto.server.checkAccountStatus";
const MISSING: &str = "com.atproto.repo.listMissingBlobs";
pub const CAR: &str = "application/vnd.ipld.car";
const NOTE: &str = "com.example.note";

pub type Records = BTreeMap<String, Vec<u8>>;

// ---- A repository elsewhere

/// A repository as another server has it, with all blocks that it ever had.
pub struct Elsewhere {
    did: String,
    key: SecretKey,
    head: Option<Head>,
    blocks: HashMap<[u8; 36], Vec<u8>>,
    rev: Tid,
}

impl Blocks for Elsewhere {
    fn get(&self, cid: &Cid) -> Result<Vec<u8>, BlockError> {
        self.blocks.get(&cid.to_bytes()).cloned().ok_or(BlockError::Missing)
    }
}

fn tid(ms: u64) -> Tid {
    Tid::from_parts(ms * 1000, 7).unwrap()
}

impl Elsewhere {
    fn block(&self, cid: &Cid) -> Vec<u8> {
        self.blocks[&cid.to_bytes()].clone()
    }

    fn new(did: &str) -> Elsewhere {
        let key = SecretKey::from_bytes(Curve::K256, &[5; 32]).unwrap();
        let rev = tid(now_ms() - 60_000);
        Elsewhere { did: did.into(), key, head: None, blocks: HashMap::new(), rev }
    }

    pub fn with(did: &str, records: &Records) -> Elsewhere {
        let mut repo = Elsewhere::new(did);
        let all: Vec<(&String, &Vec<u8>)> = records.iter().collect();
        // One commit has room for about 2 MB.
        for some in all.chunks(if all.iter().any(|record| record.1.len() > 10_000) { 1 } else { 150 }) {
            repo.write(some.iter().map(|(key, record)| Write::Create { key: key.as_bytes().to_vec(), record: record.to_vec() }).collect());
        }
        if records.is_empty() {
            repo.write(Vec::new());
        }
        repo
    }

    fn write(&mut self, writes: Vec<Write>) {
        self.rev = tid(self.rev.micros() / 1000 + 1);
        let did = Did::parse(&self.did).unwrap();
        let applied = repo::apply(1, &did, self.head.as_ref(), self, writes, &self.key, self.rev);
        let commit = applied.unwrap_or_else(|_| panic!("it can't be applied")).commit;
        self.blocks.insert(commit.cid.to_bytes(), commit.commit_block);
        for (cid, block) in commit.new_nodes {
            self.blocks.insert(cid.to_bytes(), block);
        }
        for change in commit.changes {
            if let Some((cid, block)) = change.record {
                self.blocks.insert(cid.to_bytes(), block);
            }
        }
        self.head = Some(Head { commit: commit.cid, rev: self.rev, data: commit.data });
    }

    /// The commit, the nodes and the records that there are now, each once.
    fn blocks(&self) -> Vec<(Cid, Vec<u8>)> {
        let head = self.head.unwrap();
        let mut blocks = vec![(head.commit, self.block(&head.commit))];
        let mut walk = Walk::strict(head.data);
        while let Some(step) = walk.next(self).unwrap_or_else(|_| panic!("a broken tree")) {
            match step {
                Found::Node { cid, block } => blocks.push((cid, block)),
                Found::Record { value, .. } => blocks.push((value, self.block(&value))),
            }
        }
        let mut seen = HashSet::new();
        blocks.retain(|block| seen.insert(block.0.to_bytes()));
        blocks
    }

    pub fn file(&self) -> Vec<u8> {
        file_of(&[self.head.unwrap().commit], &self.blocks())
    }

    /// A file whose commit says something else, signed all the same.
    fn file_with(&self, change: impl FnOnce(&mut Vec<(String, Value)>), blocks: Vec<(Cid, Vec<u8>)>) -> Vec<u8> {
        let Value::Map(mut members) = decode(&self.block(&self.head.unwrap().commit)) else { panic!() };
        change(&mut members);
        let block = encoded(&cbor::map(members).unwrap());
        let root = Cid::of(Codec::DagCbor, &block);
        let mut all = vec![(root, block)];
        all.extend(blocks.into_iter().skip(1));
        file_of(&[root], &all)
    }
}

fn decode(bytes: &[u8]) -> Value {
    cbor::decode(bytes, &cbor::Limits::RECORD).unwrap_or_else(|_| panic!("not canonical"))
}

fn file_of(roots: &[Cid], blocks: &[(Cid, Vec<u8>)]) -> Vec<u8> {
    let mut file = Vec::new();
    car::write_header_of(roots, &mut file);
    for (cid, block) in blocks {
        car::write_block(cid, block, &mut file);
    }
    file
}

pub fn note(text: &str) -> Vec<u8> {
    let members = vec![("$type".into(), Value::Text(NOTE.into())), ("text".into(), Value::Text(text.into()))];
    encoded(&cbor::map(members).unwrap())
}

/// A record with blobs in today's form, and one in the old one.
fn picture(blobs: &[Cid], old: Option<Cid>) -> Vec<u8> {
    let blob = |cid: &Cid| {
        let members = vec![
            ("$type".to_string(), Value::Text("blob".into())),
            ("ref".into(), Value::Link(*cid)),
            ("mimeType".into(), Value::Text("image/png".into())),
            ("size".into(), Value::Int(5)),
        ];
        cbor::map(members).unwrap()
    };
    let mut members = vec![("$type".into(), Value::Text(NOTE.into())), ("many".into(), Value::Array(blobs.iter().map(blob).collect()))];
    if let Some(cid) = old {
        let blob = vec![("cid".to_string(), Value::Text(cid.to_text())), ("mimeType".into(), Value::Text("image/png".into()))];
        members.push(("old".into(), cbor::map(blob).unwrap()));
    }
    encoded(&cbor::map(members).unwrap())
}

fn like(uri: &str) -> Vec<u8> {
    let subject = vec![("uri".to_string(), Value::Text(uri.into())), ("cid".into(), Value::Text(blob_cid(b"x").to_text()))];
    let members = vec![("$type".into(), Value::Text("app.bsky.feed.like".into())), ("subject".into(), cbor::map(subject).unwrap())];
    encoded(&cbor::map(members).unwrap())
}

pub fn notes(range: std::ops::Range<usize>) -> Records {
    range.map(|i| (format!("{NOTE}/{i:06}"), note(&format!("number {i}")))).collect()
}

// ---- Whoever moves

struct Mover {
    stranger: Stranger,
    did: String,
    number: u32,
    token: String,
}

impl Mover {
    /// An account here that isn't on yet.
    fn new(world: &World, name: &str) -> Mover {
        let stranger = Stranger::new(world, name);
        let made = sign_up(world, &stranger, name).ok();
        let did = made.at("did");
        Mover { number: world.server.store.account(&did).unwrap(), did, token: made.at("accessJwt"), stranger }
    }

    fn import(&self, world: &World, file: &[u8]) -> Reply {
        world.ask(&Ask::upload(IMPORT, CAR, file).bearer(&self.token))
    }

    fn get(&self, world: &World, method: &str, query: &str) -> Reply {
        world.ask(&Ask::get(method, query).bearer(&self.token))
    }

    fn head(&self, world: &World) -> Head {
        world.server.store.view(self.number, Reads::Wait).unwrap().head().unwrap()
    }

    /// The records by the export, whose blocks are all there and no others.
    fn records(&self, world: &World) -> Records {
        let car = Car::of(self.get(world, "com.atproto.sync.getRepo", &format!("did={}", self.did)));
        car.records().into_iter().map(|(key, record)| (String::from_utf8(key).unwrap(), record)).collect()
    }

    /// The export, whose commit is signed with the key that the account has here.
    fn signed(&self, world: &World) -> Car {
        let car = Car::of(self.get(world, "com.atproto.sync.getRepo", &format!("did={}", self.did)));
        let Value::Map(mut commit) = decode(&car.blocks[&self.head(world).commit.to_bytes()]) else { panic!() };
        let at = commit.iter().position(|member| member.0 == "sig").unwrap();
        let Value::Bytes(signature) = commit.remove(at).1 else { panic!() };
        let credentials = self.get(world, "com.atproto.identity.getRecommendedDidCredentials", "").ok();
        let key = PublicKey::from_did_key(&credentials.at("verificationMethods/atproto")).unwrap();
        assert!(key.verify(&hash::sha256(&encoded(&Value::Map(commit))), &signature.try_into().unwrap()));
        car
    }

    /// All rows but the ones that say what the account is.
    fn rows(&self, world: &World) -> Vec<String> {
        let all = rows(world, self.number, "").into_iter().map(|row| row.0.replace('\0', " "));
        all.filter(|key| ["x/", "l/", "f/", "t/"].iter().any(|start| key.starts_with(start))).collect()
    }

    /// Everything that an import could change.
    fn state(&self, world: &World) -> (String, String, Vec<(String, Vec<u8>)>, usize) {
        let head = self.head(world);
        (head.commit.to_text(), head.rev.to_text(), rows(world, self.number, ""), world.events().len())
    }
}

fn sign_up(world: &World, stranger: &Stranger, name: &str) -> Reply {
    let body = format!(r#"{{"handle":"{name}.pds.test","email":"{name}@example.com","did":"{}"}}"#, stranger.did);
    let ask = Ask::post("com.atproto.server.createAccount", &body).bearer(&stranger.token("com.atproto.server.createAccount"));
    walk(world, &ask, |_, _| Act::Go).reply
}

fn done(reply: Reply) {
    assert_eq!((reply.status, reply.body.len()), (200, 0), "{}", reply.text());
}

// ---- importRepo

#[test]
fn a_repository_comes_as_it_was() {
    for count in [0, 1, 2, 700] {
        let world = World::new();
        let alice = Mover::new(&world, "alice");
        let before = (alice.head(&world), world.events().len());
        let mut records = notes(0..count);
        if count > 1 {
            // The same block at two places
            records.insert(format!("{NOTE}/twice"), note("number 1"));
        }
        let theirs = Elsewhere::with(&alice.did, &records);
        done(alice.import(&world, &theirs.file()));
        assert!(alice.records(&world) == records, "{count}");
        let head = alice.head(&world);
        // The same tree under a commit of our own, which comes after both others
        assert!(head.data == theirs.head.unwrap().data);
        assert!(head.rev.as_u64() > before.0.rev.as_u64() && head.rev.as_u64() > theirs.rev.as_u64());
        let car = alice.signed(&world);
        // Nobody hears of an account that isn't on.
        assert_eq!(world.events().len(), before.1);
        let status = alice.get(&world, STATUS, "").ok();
        assert_eq!((status.at("indexedRecords"), status.at("activated")), (records.len().to_string(), "false".into()));
        assert_eq!((status.at("repoCommit"), status.at("repoRev")), (head.commit.to_text(), head.rev.to_text()));
        assert_eq!(status.at("repoBlocks"), car.blocks.len().to_string());

        // And it goes on from there.
        crate::accounts::steps::change(&world, &alice.did, |account| account.deactivated = None);
        let body = format!(r#"{{"repo":"{}","collection":"{NOTE}","rkey":"new","record":{{"$type":"{NOTE}"}}}}"#, alice.did);
        world.ask(&Ask::post("com.atproto.repo.createRecord", &body).bearer(&alice.token)).ok();
        assert_eq!(alice.records(&world).len(), records.len() + 1);
    }
}

#[test]
fn a_later_import_makes_it_the_same_again() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let mut records = notes(0..600);
    let mut theirs = Elsewhere::with(&alice.did, &records);
    done(alice.import(&world, &theirs.file()));
    // Some go, some come, some are others now, and most stay.
    let mut writes = Vec::new();
    for i in (0..600).step_by(7) {
        let key = format!("{NOTE}/{i:06}");
        if i % 2 == 0 {
            records.remove(&key);
            writes.push(Write::Delete { key: key.into_bytes() });
        } else {
            records.insert(key.clone(), note("another"));
            writes.push(Write::Update { key: key.into_bytes(), record: note("another") });
        }
    }
    for i in 900..950 {
        let key = format!("com.example.other/{i}");
        records.insert(key.clone(), note(&key));
        writes.push(Write::Create { record: note(&key), key: key.into_bytes() });
    }
    theirs.write(writes);
    done(alice.import(&world, &theirs.file()));
    assert!(alice.records(&world) == records);
    // The same file once more changes only the commit, and an old one takes everything back.
    let first = alice.head(&world);
    done(alice.import(&world, &theirs.file()));
    let second = alice.head(&world);
    assert!(second.data == first.data && second.rev.as_u64() > first.rev.as_u64() && second.commit != first.commit);
    let empty = Elsewhere::with(&alice.did, &Records::new());
    done(alice.import(&world, &empty.file()));
    assert!(alice.records(&world).is_empty());
    done(alice.import(&world, &theirs.file()));
    assert!(alice.records(&world) == records);
}

#[test]
fn a_file_with_only_what_changed() {
    // Nodes that are here already needn't come again.
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let mut records = notes(0..600);
    let mut theirs = Elsewhere::with(&alice.did, &records);
    done(alice.import(&world, &theirs.file()));
    let before = theirs.blocks();
    records.insert(format!("{NOTE}/new"), note("new"));
    theirs.write(vec![Write::Create { key: format!("{NOTE}/new").into_bytes(), record: note("new") }]);
    let mut blocks = theirs.blocks();
    blocks.retain(|block| !before.contains(block));
    assert!(blocks.len() < 10);
    done(alice.import(&world, &file_of(&[theirs.head.unwrap().commit], &blocks)));
    assert!(alice.records(&world) == records);
}

#[test]
fn an_import_of_an_account_that_is_on() {
    // Whoever follows it can't follow from commit to commit, and is told to fetch all of it.
    let world = World::new();
    let made = world.account("alice");
    let did = made.at("did");
    let from = world.events().len();
    let theirs = Elsewhere::with(&did, &notes(0..5));
    done(world.ask(&Ask::upload(IMPORT, CAR, &theirs.file()).bearer(&made.at("accessJwt"))));
    let events = world.events().split_off(from);
    assert_eq!(events.iter().map(|event| event.0.as_str()).collect::<Vec<_>>(), ["#sync"]);
    let number = world.server.store.account(&did).unwrap();
    let head = world.server.store.view(number, Reads::Wait).unwrap().head().unwrap();
    assert!(matches!(events[0].1.get("rev"), Some(Value::Text(rev)) if *rev == head.rev.to_text()));
}

#[test]
fn a_file_that_is_not_the_accounts_repository() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let records = notes(0..300);
    let theirs = Elsewhere::with(&alice.did, &records);
    done(alice.import(&world, &Elsewhere::with(&alice.did, &notes(1000..1010)).file()));
    let state = alice.state(&world);
    let refused = |what: &str, file: &[u8], message: &str| {
        let reply = alice.import(&world, file);
        assert_eq!(reply.status, 400, "{what}: {}", reply.text());
        assert_eq!(reply.at("error"), "InvalidRequest", "{what}");
        assert!(reply.at("message").starts_with(message), "{what}: {}", reply.text());
        assert!(alice.state(&world) == state, "{what}: something changed");
        assert_eq!(world.server.holds.count(), 0);
    };
    let file = theirs.file();
    let blocks = theirs.blocks();
    let head = theirs.head.unwrap();
    let not_a_car = "the body isn't a CAR file of version 1";
    let broken = "the CAR file ends too early, or one of its blocks isn't what its CID says";

    // The file itself
    refused("nothing", b"x", not_a_car);
    refused("no root", &file_of(&[], &blocks), "expected one root");
    refused("two roots", &file_of(&[head.commit, head.data], &blocks), "expected one root");
    refused("no blocks", &file_of(&[head.commit], &[]), "the CAR lacks its root");
    for end in [file.len() - 1, file.len() / 2, file.len() / 3] {
        refused("too short", &file[..end], broken);
    }
    for (at, block) in blocks.iter().enumerate().step_by(37) {
        // A byte of one block is another. Its CID gives that away wherever it is.
        let mut blocks = blocks.clone();
        let end = block.1.len() - 1;
        blocks[at].1[end] ^= 1;
        refused("a changed block", &file_of(&[head.commit], &blocks), broken);
    }
    // The commit
    refused("a root that is a node", &file_of(&[head.data], &blocks), "the root isn't a commit");
    refused("a root that is a record", &file_of(&[blocks.last().unwrap().0], &blocks), "the root isn't a commit");
    let set = |name: &'static str, value: Value| {
        theirs.file_with(|members| members.iter_mut().filter(|member| member.0 == name).for_each(|member| member.1 = value.clone()), blocks.clone())
    };
    refused("another DID", &set("did", Value::Text("did:plc:aaaaaaaaaaaaaaaaaaaaaaaa".into())), "this is the repository of another DID");
    refused("version 1", &set("version", Value::Int(1)), "the root isn't a commit");
    refused("no signature", &set("sig", Value::Null), "the root isn't a commit");
    refused("no tree", &set("data", Value::Text("x".into())), "the root isn't a commit");
    refused("a tree that isn't there", &set("data", Value::Link(blob_cid(b"tree"))), "the CAR lacks the block");
    // The tree and what is in it
    for at in (1..blocks.len()).step_by(29) {
        let mut some = blocks.clone();
        let (cid, _) = some.remove(at);
        let is_node = some.iter().all(|block| block.0 != cid) && matches!(decode(&blocks[at].1).get("e"), Some(_));
        refused("a block is missing", &file_of(&[head.commit], &some), if is_node { "the CAR lacks the block" } else { "Could not parse record at" });
    }
    let node = |entries: &[(&str, Cid)], left: Option<Cid>| {
        let entry = |(at, (key, value)): (usize, &(&str, Cid))| {
            let before = if at == 0 { "" } else { entries[at - 1].0 };
            let shared = key.bytes().zip(before.bytes()).take_while(|(one, other)| one == other).count();
            let members = vec![
                ("p".to_string(), Value::Int(shared as i64)),
                ("k".into(), Value::Bytes(key.as_bytes()[shared..].to_vec())),
                ("v".into(), Value::Link(*value)),
                ("t".into(), Value::Null),
            ];
            cbor::map(members).unwrap()
        };
        let members = vec![("l".to_string(), left.map_or(Value::Null, Value::Link)), ("e".into(), Value::Array(entries.iter().enumerate().map(entry).collect()))];
        let block = encoded(&cbor::map(members).unwrap());
        (Cid::of(Codec::DagCbor, &block), block)
    };
    let leaf = (Cid::of(Codec::DagCbor, &note("a")), note("a"));
    let tree = |more: Vec<(Cid, Vec<u8>)>| {
        let mut all = vec![blocks[0].clone()];
        all.extend(more);
        let root = all[1].0;
        theirs.file_with(|members| members.iter_mut().filter(|member| member.0 == "data").for_each(|member| member.1 = Value::Link(root)), all)
    };
    // Keys of the lowest layer that have a place there
    let low = |i: usize| (0..).map(|n| format!("{NOTE}/{i}{n}")).find(|key| hash::sha256(key.as_bytes())[0] >= 64).unwrap();
    let (one, two) = (low(1), low(2));
    done(alice.import(&world, &tree(vec![node(&[(&one, leaf.0), (&two, leaf.0)], None), leaf.clone()])));
    done(alice.import(&world, &Elsewhere::with(&alice.did, &notes(1000..1010)).file()));
    let state = alice.state(&world);
    let refused = |what: &str, file: &[u8], message: &str| {
        let reply = alice.import(&world, file);
        assert_eq!(reply.status, 400, "{what}: {}", reply.text());
        assert_eq!(reply.at("error"), "InvalidRequest", "{what}");
        assert!(reply.at("message").starts_with(message), "{what}: {}", reply.text());
        assert!(alice.state(&world) == state, "{what}: something changed");
    };
    refused("keys the wrong way round", &tree(vec![node(&[(&two, leaf.0), (&one, leaf.0)], None), leaf.clone()]), "invalid MST");
    refused("a key twice", &tree(vec![node(&[(&one, leaf.0), (&one, leaf.0)], None), leaf.clone()]), "invalid MST");
    refused("a key that isn't one", &tree(vec![node(&[("a b/x", leaf.0)], None), leaf.clone()]), "invalid MST");
    refused("a key without a collection", &tree(vec![node(&[("note", leaf.0)], None), leaf.clone()]), "invalid MST");
    let below = node(&[(&one, leaf.0)], None);
    refused("a node at a place of another layer", &tree(vec![node(&[(&two, leaf.0)], Some(below.0)), below, leaf.clone()]), "invalid MST");
    refused("a node that is a record", &tree(vec![leaf.clone()]), "invalid MST");
    // Records
    for (what, block, codec) in [
        ("a text", encoded(&Value::Text("x".into())), Codec::DagCbor),
        ("a list", encoded(&Value::Array(vec![])), Codec::DagCbor),
        ("no CBOR", b"\xff\xff".to_vec(), Codec::DagCbor),
        ("two values", [note("a"), note("b")].concat(), Codec::DagCbor),
        ("a blob", note("a"), Codec::Raw),
    ] {
        let cid = Cid::of(codec, &block);
        let file = tree(vec![node(&[(&one, cid)], None), (cid, block)]);
        refused(what, &file, &format!("Could not parse record at '{one}'"));
    }
}

#[test]
fn whose_key_signed_it_does_not_matter() {
    // As in the reference: the account may have another key by now. Whoever sends it has the account's session.
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let theirs = Elsewhere::with(&alice.did, &notes(0..3));
    let version_2 = |members: &mut Vec<(String, Value)>| {
        members.retain(|member| member.0 != "rev");
        members.iter_mut().filter(|member| member.0 == "version").for_each(|member| member.1 = Value::Int(2));
        members.iter_mut().filter(|member| member.0 == "sig").for_each(|member| member.1 = Value::Bytes(vec![0; 64]));
    };
    done(alice.import(&world, &theirs.file_with(version_2, theirs.blocks())));
    assert!(alice.records(&world) == notes(0..3));
}

#[test]
fn a_rev_from_the_far_future_is_not_followed() {
    // Our next one comes after what the old server said, but whoever sends 2099 mustn't keep the clock there.
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    for (ahead, is_followed) in [(4 * 60_000, true), (3_000_000_000_000, false)] {
        let mut theirs = Elsewhere::with(&alice.did, &notes(0..3));
        theirs.rev = tid(now_ms() + ahead);
        theirs.write(vec![Write::Delete { key: format!("{NOTE}/000001").into_bytes() }]);
        done(alice.import(&world, &theirs.file()));
        assert_eq!(alice.head(&world).rev.as_u64() > theirs.rev.as_u64(), is_followed);
    }
}

#[test]
fn what_records_name_is_written_down() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let (one, two, three) = (blob_cid(b"one"), blob_cid(b"two"), blob_cid(b"three"));
    let upload = |bytes: &[u8]| world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "image/png", bytes).bearer(&alice.token)).ok();
    upload(b"one");
    let uri = "at://did:plc:aaaaaaaaaaaaaaaaaaaaaaaa/com.example.note/a";
    let mut records = Records::new();
    records.insert(format!("{NOTE}/a"), picture(&[one, two, one], None));
    records.insert(format!("{NOTE}/b"), picture(&[two], Some(three)));
    records.insert("app.bsky.feed.like/a".into(), like(uri));
    let mut theirs = Elsewhere::with(&alice.did, &records);
    done(alice.import(&world, &theirs.file()));
    let (one_, two_, three_) = (one.to_text(), two.to_text(), three.to_text());
    let mut all = vec![format!("f/{one_}"), format!("l/app.bsky.feed.like {uri} a")];
    all.extend([(&one_, "a"), (&two_, "a"), (&two_, "b"), (&three_, "b")].map(|(cid, rkey)| format!("x/{cid} {NOTE}/{rkey}")));
    all.sort();
    let mut found = alice.rows(&world);
    found.sort();
    assert_eq!(found, all);
    let status = alice.get(&world, STATUS, "").ok();
    assert_eq!((status.at("expectedBlobs"), status.at("importedBlobs")), ("3".into(), "1".into()));

    // What it lacks, and then it has it.
    let missing = alice.get(&world, MISSING, "").ok();
    let mut expected = [(&two_, "a"), (&three_, "b")].map(|(cid, rkey)| format!(r#"{{"cid":"{cid}","recordUri":"at://{}/{NOTE}/{rkey}"}}"#, alice.did));
    expected.sort();
    let last = if two_ > three_ { &two_ } else { &three_ };
    assert_eq!(missing.text(), format!(r#"{{"blobs":[{}],"cursor":"{last}"}}"#, expected.join(",")));
    upload(b"two");
    upload(b"three");
    assert_eq!(alice.get(&world, MISSING, "").ok().text(), r#"{"blobs":[]}"#);
    let status = alice.get(&world, STATUS, "").ok();
    assert_eq!((status.at("expectedBlobs"), status.at("importedBlobs")), ("3".into(), "3".into()));
    // None of them is temporary: a record named them before they came.
    for cid in [&one_, &two_, &three_] {
        let blob = server::Blob::read(&row(&world, alice.number, format!("f/{cid}").as_bytes()).unwrap()).unwrap();
        assert!(!blob.is_temporary, "{cid}");
    }

    // A record that the next file doesn't have takes its blobs along, unless another one names them.
    theirs.write(vec![Write::Delete { key: format!("{NOTE}/a").into_bytes() }, Write::Delete { key: b"app.bsky.feed.like/a".to_vec() }]);
    done(alice.import(&world, &theirs.file()));
    let mut all = vec![format!("f/{two_}"), format!("f/{three_}"), format!("x/{two_} {NOTE}/b"), format!("x/{three_} {NOTE}/b")];
    all.sort();
    let mut found = alice.rows(&world);
    found.sort();
    assert_eq!(found, all);
    let has_file = |cid: &Cid| world.server.files.open(alice.number, cid).is_ok();
    assert_eq!((has_file(&one), has_file(&two), has_file(&three)), (false, true, true));
}

/// Somebody who has posted pictures for years brings all of them on one day, though nobody may upload more than 1,000 otherwise. Only what a record names already counts so, and only until
/// the account is active. What everybody has a day stays theirs.
#[test]
fn an_account_brings_all_of_its_files_at_once() {
    const UPLOAD: &str = "com.atproto.repo.uploadBlob";
    let world = World::with(|config| config.has_rate_limits = true);
    let alice = Mover::new(&world, "alice");
    // From another address each time, as an address has a limit of its own.
    let send = |number: usize, bytes: &[u8]| {
        let mut ask = Ask::upload(UPLOAD, "a/b", bytes).bearer(&alice.token);
        ask.ip = format!("2001:db8:{:x}::1", number);
        world.ask(&ask)
    };
    let policy = |reply: &Reply| reply.headers.get("ratelimit-policy").unwrap_or("none").to_string();
    let left = |reply: &Reply| reply.headers.get("ratelimit-remaining").unwrap().parse::<u32>().unwrap();
    let file = |number: usize| format!("picture {number}").into_bytes();
    let count = 1300;
    let records: Records = (0..13).map(|i| (format!("{NOTE}/{i:06}"), picture(&(0..100).map(|j| blob_cid(&file(100 * i + j))).collect::<Vec<_>>(), None))).collect();
    done(alice.import(&world, &Elsewhere::with(&alice.did, &records).file()));

    // What nothing names is an upload like any other.
    for number in 0..1000 {
        send(number, &[number as u8]).ok();
    }
    let over = send(1000, b"one more");
    over.is(429, "RateLimitExceeded", "Rate Limit Exceeded");
    // What the records name comes all the same, each once or more often.
    for number in 0..count {
        send(number, &file(number)).ok();
    }
    let again = send(0, &file(0));
    assert_eq!((again.status, policy(&again)), (200, "15000;w=300".to_string()));
    let status = alice.get(&world, STATUS, "").ok();
    assert_eq!((status.at("expectedBlobs"), alice.get(&world, MISSING, "").ok().text()), (count.to_string(), r#"{"blobs":[]}"#.into()));
    send(1, b"one more").is(429, "RateLimitExceeded", "Rate Limit Exceeded");

    // It has cost nothing of what the account writes with: the 1,000 others did.
    crate::accounts::steps::change(&world, &alice.did, |account| account.deactivated = None);
    let create = format!(r#"{{"$type":"com.atproto.repo.applyWrites#create","collection":"{NOTE}","value":{{}}}}"#);
    let body = format!(r#"{{"repo":"{}","validate":false,"writes":[{}]}}"#, alice.did, vec![create; 200].join(","));
    let write = || {
        let mut ask = Ask::post("com.atproto.repo.applyWrites", &body).bearer(&alice.token);
        ask.ip = "2001:db8:ffff::1".into();
        world.ask(&ask).ok()
    };
    // Each costs 600 points, and the answer names the limit that is nearest.
    write();
    let wrote = write();
    assert_eq!((policy(&wrote), left(&wrote)), ("5000;w=3600".to_string(), 5000 - 1000 - 1200));
    // An active account brings nothing any more.
    send(2, &file(2)).is(429, "RateLimitExceeded", "Rate Limit Exceeded");
}

/// Tools that move accounts send files as `*/*`. The record knows better, for all that has no type of its own.
#[test]
fn a_file_has_the_type_that_its_record_gives_it() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let blob = |mime: &str, bytes: &[u8], is_old: bool| {
        let cid = blob_cid(bytes);
        let mut members = vec![("mimeType".to_string(), Value::Text(mime.into()))];
        if is_old {
            members.push(("cid".into(), Value::Text(cid.to_text())));
        } else {
            members.extend([("$type".into(), Value::Text("blob".into())), ("ref".into(), Value::Link(cid)), ("size".into(), Value::Int(5))]);
        }
        cbor::map(members).unwrap()
    };
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89\0\0\0\0IDAT";
    // What the record says, the file, what the request says, and what the type is then.
    let cases: [(&str, &[u8], &str, &str); 9] = [
        ("text/vtt", b"words", "*/*", "text/vtt"),
        ("image/svg+xml", b"a drawing", "application/octet-stream", "image/svg+xml"),
        // Who says one is believed, as anywhere.
        ("text/vtt", b"other words", "text/plain", "text/plain"),
        // And the file itself before all.
        ("text/vtt", PNG, "*/*", "image/png"),
        // Nobody can put these into a header.
        ("text/vtt\r\nSet-Cookie: a=b", b"two lines", "*/*", "*/*"),
        ("text/ä", b"a letter", "*/*", "*/*"),
        ("text", b"one word", "application/octet-stream", "application/octet-stream"),
        ("text/plain; charset=x", b"more", "*/*", "*/*"),
        ("a/", b"half", "*/*", "*/*"),
    ];
    let mut records = Records::new();
    for (i, (mime, bytes, _, _)) in cases.iter().enumerate() {
        // The first thing in there is another file of another type.
        let many = Value::Array(vec![blob("a/b", b"another", false), blob(mime, bytes, false)]);
        records.insert(format!("{NOTE}/{i}"), encoded(&cbor::map(vec![("$type".into(), Value::Text(NOTE.into())), ("many".into(), many)]).unwrap()));
    }
    let old = cbor::map(vec![("$type".into(), Value::Text(NOTE.into())), ("old".into(), blob("audio/x-old", b"old", true))]).unwrap();
    records.insert(format!("{NOTE}/old"), encoded(&old));
    done(alice.import(&world, &Elsewhere::with(&alice.did, &records).file()));
    let old: (&str, &[u8], &str, &str) = ("audio/x-old", b"old", "*/*", "audio/x-old");
    let upload = |kind: &str, bytes: &[u8]| world.ask(&Ask::upload("com.atproto.repo.uploadBlob", kind, bytes).bearer(&alice.token)).ok().at("blob/mimeType");
    // No record names this one.
    assert_eq!(upload("*/*", b"unknown"), "*/*");
    for (_, bytes, sent, wanted) in cases.into_iter().chain([old]) {
        assert_eq!(upload(sent, bytes), wanted);
        let got = alice.get(&world, "com.atproto.sync.getBlob", &format!("did={}&cid={}", alice.did, blob_cid(bytes).to_text()));
        let kind = got.headers.get("content-type").unwrap();
        assert_eq!((got.status, kind.trim_end_matches("; charset=utf-8")), (200, wanted));
    }
}

/// A picture that is taken down, and an import with a record that names it. The record comes, as every record of a file does, and the picture doesn't.
#[test]
fn a_blob_that_is_taken_down_does_not_come_back_with_an_import() {
    for has_gone in [false, true] {
        let world = World::new();
        let alice = Mover::new(&world, "alice");
        let cid = blob_cid(b"bad");
        let text = cid.to_text();
        // Another one is there all the time, so that a wrong sum shows.
        let good = blob_cid(b"good");
        let mut records = Records::from([(format!("{NOTE}/b"), picture(&[good], None))]);
        let none = Elsewhere::with(&alice.did, &records).file();
        records.insert(format!("{NOTE}/a"), picture(&[cid], None));
        let file = Elsewhere::with(&alice.did, &records).file();
        let upload = || world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "image/png", b"bad").bearer(&alice.token));
        let read = || alice.get(&world, "com.atproto.sync.getBlob", &format!("did={}&cid={text}", alice.did));
        let counts = || {
            let status = alice.get(&world, STATUS, "").ok();
            (status.at("expectedBlobs"), status.at("importedBlobs"), alice.get(&world, MISSING, "").ok().text())
        };
        let has_file = || world.server.files.open(alice.number, &cid).is_ok();
        // What its blobs take
        let all = || match row(&world, alice.number, b"b/").map(|row| decode(&row).get("all").cloned()) {
            None => 0,
            Some(Some(Value::Int(all))) => all,
            Some(_) => panic!("they aren't added up"),
        };
        upload().ok();
        world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "image/png", b"good").bearer(&alice.token)).ok();
        done(alice.import(&world, &file));
        world.ask(&take(&alice.did, &text, DOWN)).ok();
        if has_gone {
            done(alice.import(&world, &none));
            assert_eq!((has_file(), all()), (false, 4));
            done(alice.import(&world, &file));
        }
        assert_eq!((has_file(), all()), if has_gone { (false, 4) } else { (true, 7) });
        // It isn't missing, or whoever moves the account would try to send it.
        assert_eq!(counts(), ("2".into(), "2".into(), r#"{"blobs":[]}"#.into()));
        read().is(400, "InvalidRequest", "Blob not found");
        upload().is(400, "InvalidRequest", "Blob has been takendown, cannot re-upload");
        // The record goes again, and the takedown stays, also of one that had no file.
        done(alice.import(&world, &none));
        assert_eq!((alice.rows(&world).iter().filter(|row| row.contains(&text)).cloned().collect(), has_file(), all()), (vec![format!("f/{text}")], false, 4));
        upload().is(400, "InvalidRequest", "Blob has been takendown, cannot re-upload");
        done(alice.import(&world, &file));
        world.ask(&take(&alice.did, &text, UP)).ok();
        // Now it is missing, and comes.
        let missing = format!(r#"{{"blobs":[{{"cid":"{text}","recordUri":"at://{}/{NOTE}/a"}}],"cursor":"{text}"}}"#, alice.did);
        assert_eq!(counts(), ("2".into(), "1".into(), missing));
        upload().ok();
        assert_eq!((read().ok().text(), counts(), all()), ("bad".into(), ("2".into(), "2".into(), r#"{"blobs":[]}"#.into()), 7));
        assert_eq!(waiting(&world, &alice), (0, 0));
    }
}

/// A file has all of a repository, and most of that may be here already.
#[test]
fn what_is_here_already_is_not_written_again() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let mut theirs = Elsewhere::with(&alice.did, &notes(0..2000));
    done(alice.import(&world, &theirs.file()));
    let texts = |cids: Vec<Cid>| {
        let mut texts: Vec<String> = cids.iter().map(Cid::to_text).collect();
        texts.sort();
        texts
    };
    let blocks = |theirs: &Elsewhere| theirs.blocks().into_iter().skip(1).map(|block| block.0).collect::<Vec<_>>();
    let all = blocks(&theirs);
    assert_eq!(texts(world.server.store.standin_sent()), texts(all.clone()));
    // One is another, one is new, and one is gone.
    let key = |name: &str| format!("{NOTE}/{name}").into_bytes();
    theirs.write(vec![
        Write::Update { key: key("000700"), record: note("another") },
        Write::Create { key: key("001500x"), record: note("new") },
        Write::Delete { key: key("001900") },
    ]);
    done(alice.import(&world, &theirs.file()));
    let new: Vec<Cid> = blocks(&theirs).into_iter().filter(|cid| !all.contains(cid)).collect();
    // The two records, and the nodes on the way to the three places
    assert!((4..20).contains(&new.len()), "{}", new.len());
    assert_eq!(texts(world.server.store.standin_sent()), texts(new));
}

/// A record names a blob that isn't here when the import looks, and is before its batch.
#[test]
fn a_blob_that_comes_while_its_record_does() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let cid = blob_cid(b"one");
    let mut records = Records::new();
    records.insert(format!("{NOTE}/a"), picture(&[cid], None));
    let mut upload = Ask::upload("com.atproto.repo.uploadBlob", "image/png", b"one").bearer(&alice.token).job();
    assert!(matches!(upload.run(&world.server, Reads::Cached), server::Step::Keep));
    assert!(upload.keep(&world.server));
    let server = world.server.clone();
    world.server.store.standin_meanwhile(Box::new(move || {
        assert!(matches!(upload.run(&server, Reads::Cached), server::Step::Commit(..)));
    }));
    done(alice.import(&world, &Elsewhere::with(&alice.did, &records).file()));
    // It isn't one that waits for a record, so it takes no place among these, and nothing looks at it after six hours.
    let blob = server::Blob::read(&row(&world, alice.number, format!("f/{}", cid.to_text()).as_bytes()).unwrap()).unwrap();
    assert!(!blob.is_temporary);
    assert_eq!(waiting(&world, &alice), (0, 0));
}

/// How many uploads wait for a record by the account's count, and how many notes there are about them.
fn waiting(world: &World, alice: &Mover) -> (u64, usize) {
    let staged = row(world, alice.number, b"b/").map(|row| server::Staged::read(&row).unwrap());
    let count = staged.map_or(0, |staged| staged.waiting.iter().map(|one| one.count).sum());
    (count, rows(world, 0, "b/").len())
}

/// The other way round: the upload finds no record that names it, and then there is one before its batch. It counts as waiting until somebody looks.
#[test]
fn a_record_that_comes_while_its_blob_does() {
    let begin = || {
        let world = World::new();
        let alice = Mover::new(&world, "alice");
        let mut records = Records::new();
        records.insert(format!("{NOTE}/a"), picture(&[blob_cid(b"one")], None));
        let mut import = Ask::upload(IMPORT, CAR, &Elsewhere::with(&alice.did, &records).file()).bearer(&alice.token).job();
        let server = world.server.clone();
        world.server.store.standin_meanwhile(Box::new(move || {
            assert!(matches!(import.run(&server, Reads::Wait), server::Step::Commit(..)));
        }));
        world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "image/png", b"one").bearer(&alice.token)).ok();
        assert_eq!(waiting(&world, &alice), (1, 1));
        (world, alice)
    };
    let has_file = |world: &World, alice: &Mover| world.server.files.open(alice.number, &blob_cid(b"one")).is_ok();
    // After six hours somebody does, and it stays.
    let (world, alice) = begin();
    server::sweep_staged(&world.server, now_ms() + 7 * 3_600_000, &|_| panic!("nothing is deleted"));
    assert_eq!(waiting(&world, &alice), (0, 0));
    assert!(has_file(&world, &alice));
    // If the record goes before that, the blob goes too, and no place among those that wait is taken for ever.
    let (world, alice) = begin();
    done(alice.import(&world, &Elsewhere::with(&alice.did, &Records::new()).file()));
    assert_eq!(waiting(&world, &alice), (0, 0));
    assert!(!has_file(&world, &alice));
}

#[test]
fn an_import_is_one_batch() {
    // So a crash leaves the old repository or the new one.
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let before = world.server.store.standin_submits();
    done(alice.import(&world, &Elsewhere::with(&alice.did, &notes(0..2000)).file()));
    assert_eq!(world.server.store.standin_submits() - before, 1);
    // One that doesn't fit is refused, and nothing of it stays.
    world.server.store.standin_full(true);
    let state = alice.state(&world);
    alice.import(&world, &Elsewhere::with(&alice.did, &notes(5..10)).file()).is(503, "NotEnoughResources", "Not Enough Resources");
    world.server.store.standin_full(false);
    assert!(alice.state(&world) == state);
}

#[test]
fn a_write_that_comes_in_between() {
    // The import looks again, and what it makes is the file's in the end.
    let world = World::new();
    let made = world.account("alice");
    let (did, token) = (made.at("did"), made.at("accessJwt"));
    let write = |rkey: &str| {
        let body = format!(r#"{{"repo":"{did}","collection":"{NOTE}","rkey":"{rkey}","record":{{"$type":"{NOTE}"}}}}"#);
        Ask::post("com.atproto.repo.createRecord", &body).bearer(&token)
    };
    let theirs = Elsewhere::with(&did, &notes(0..50));
    let mut job = Ask::upload(IMPORT, CAR, &theirs.file()).bearer(&token).job();
    // It has seen the account and read the file's start, and waits for its thread.
    assert!(matches!(job.run(&world.server, Reads::Cached), server::Step::Cold));
    world.ask(&write("between")).ok();
    let number = world.server.store.account(&did).unwrap();
    let head = || world.server.store.view(number, Reads::Wait).unwrap().head().unwrap();
    let before = head();
    done(world.finish(&mut job, Reads::Wait));
    assert!(head().data == theirs.head.unwrap().data && head().rev.as_u64() > before.rev.as_u64());
}

#[test]
fn who_may_import() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let file = Elsewhere::with(&alice.did, &notes(0..5)).file();
    let ask = || Ask::upload(IMPORT, CAR, &file);
    world.ask(&ask()).is(401, "AuthMissing", "Authentication Required");
    // Somebody else's session is good for their own repository only.
    let bob = Mover::new(&world, "bob");
    bob.import(&world, &file).is(400, "InvalidRequest", "this is the repository of another DID");
    alice.import(&world, &Elsewhere::with(&bob.did, &notes(0..5)).file()).is(400, "InvalidRequest", "this is the repository of another DID");
    let as_json = Ask::upload(IMPORT, "application/json", &file).bearer(&alice.token);
    world.ask(&as_json).is(400, "InvalidRequest", "Wrong request encoding (Content-Type): application/json");
    crate::accounts::steps::change(&world, &alice.did, |account| account.takedown = Some("case".into()));
    alice.import(&world, &file).is(401, "AccountTakedown", "Account has been taken down");
    assert_eq!(alice.records_count(&world), 0);
}

/// Up to two hours a session from before a takedown would go on, and one that is made to leave with is for other methods.
#[test]
fn whoever_is_taken_down_imports_nothing() {
    let world = World::new();
    // `World::account` makes no real hash of the password.
    let body = r#"{"handle":"alice.pds.test","email":"alice@example.com","password":"alice-pass"}"#;
    let made = walk(&world, &Ask::post("com.atproto.server.createAccount", body), |_, _| Act::Go).reply.ok();
    let (did, before) = (made.at("did"), made.at("accessJwt"));
    let number = world.server.store.account(&did).unwrap();
    let file = Elsewhere::with(&did, &notes(0..5)).file();
    let import = |token: &str| world.ask(&Ask::upload(IMPORT, CAR, &file).bearer(token));
    let state = || (world.server.store.view(number, Reads::Wait).unwrap().head().unwrap().commit.to_text(), rows(&world, number, ""), world.events().len());
    world.ask(&order(&did, DOWN)).ok();
    let state_then = state();
    let sign_in = |more: &str| {
        let body = format!(r#"{{"identifier":"alice.pds.test","password":"alice-pass"{more}}}"#);
        walk(&world, &Ask::post("com.atproto.server.createSession", &body), |_, _| Act::Go).reply
    };
    let leaving = sign_in(r#","allowTakendown":true"#).ok().at("accessJwt");
    import(&before).is(401, "AccountTakedown", "Account has been taken down");
    import(&leaving).is(400, "InvalidToken", "Bad token scope");
    // Neither is good for it once the account is back.
    assert!(state() == state_then);
    world.ask(&order(&did, UP)).ok();
    let state_then = state();
    import(&before).is(400, "ExpiredToken", "Token has been revoked");
    import(&leaving).is(400, "ExpiredToken", "Token has been revoked");
    assert!(state() == state_then);
    done(import(&sign_in("").ok().at("accessJwt")));
}

/// The sign-in looks at the account first, and then the method does. Whenever the takedown comes, nothing is written after it.
#[test]
fn a_takedown_that_comes_during_an_import() {
    for nth in 1.. {
        let world = World::new();
        let alice = Mover::new(&world, "alice");
        let file = Elsewhere::with(&alice.did, &notes(0..50)).file();
        let commit = alice.head(&world).commit;
        let (server, is_down) = (world.server.clone(), Arc::new(AtomicBool::new(false)));
        let (mut takedown, down) = (order(&alice.did, DOWN).job(), is_down.clone());
        world.server.store.standin_after_view_of(
            alice.number,
            nth,
            Box::new(move || {
                assert!(matches!(takedown.run(&server, Reads::Wait), server::Step::Commit(..)));
                down.store(true, Ordering::Relaxed);
            }),
        );
        let reply = alice.import(&world, &file);
        if !is_down.load(Ordering::Relaxed) {
            done(reply);
            assert!(nth > 2, "it looked only {} times", nth - 1);
            return;
        }
        assert_eq!((reply.status, reply.at("error").as_str()), (401, "AccountTakedown"), "after look {nth}: {}", reply.text());
        assert!(alice.head(&world).commit == commit, "after look {nth}");
    }
}

impl Mover {
    fn records_count(&self, world: &World) -> usize {
        world.server.store.view(self.number, Reads::Wait).unwrap().list(b"", None, usize::MAX, usize::MAX, false).unwrap().records.len()
    }
}

/// The CPU time of this thread, in milliseconds.
fn cpu_ms() -> u64 {
    let text = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap();
    text.split(' ').next().unwrap().parse::<u64>().unwrap() / 1_000_000
}

#[test]
fn the_time_goes_with_the_size() {
    // 40,000 records in one second or two. Something that went through all of them for each would take minutes.
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let records = notes(0..40_000);
    let mut theirs = Elsewhere::with(&alice.did, &records);
    let file = theirs.file();
    let (start, begin) = (cpu_ms(), Instant::now());
    done(alice.import(&world, &file));
    // Most of it again, with other values, and the rest gone
    theirs.write((0..100).map(|i| Write::Delete { key: format!("{NOTE}/{i:06}").into_bytes() }).collect());
    done(alice.import(&world, &theirs.file()));
    done(alice.import(&world, &Elsewhere::with(&alice.did, &Records::new()).file()));
    let took = cpu_ms() - start;
    println!("{took} ms of CPU, {:?}", begin.elapsed());
    assert!(took < 60_000, "{took} ms");
    assert_eq!(alice.records_count(&world), 0);
}

#[test]
fn what_does_not_fit_is_refused_before_it_is_built() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let too_large = |file: &[u8], count: usize| {
        assert!(file.len() <= server::MOST_IMPORT);
        // Whoever follows an active account would hear of a repository that grows and grows.
        crate::accounts::steps::change(&world, &alice.did, |account| account.deactivated = None);
        let state = alice.state(&world);
        let reply = alice.import(&world, file);
        assert_eq!((reply.status, reply.at("error").as_str()), (413, "PayloadTooLarge"), "{}", reply.text());
        assert!(reply.at("message").contains("Deactivate the account (com.atproto.server.deactivateAccount), send the file again"), "{}", reply.text());
        assert!(alice.state(&world) == state);
        // Nobody follows this one, so what comes is written in parts.
        crate::accounts::steps::change(&world, &alice.did, |account| account.deactivated = Some(1));
        let before = world.server.store.standin_submits();
        done(alice.import(&world, file));
        assert_eq!(alice.records_count(&world), count);
        alice.signed(&world);
        assert!(row(&world, alice.number, b"c/").is_none());
        world.server.store.standin_submits() - before
    };
    // One small block that very many keys name: the file is short, but what it says isn't.
    let large = note(&"x".repeat(1_900_000));
    let records: Records = (0..40).map(|i| (format!("{NOTE}/{i:06}"), large.clone())).collect();
    assert!((8..12).contains(&too_large(&Elsewhere::with(&alice.did, &records).file(), 40)));
    // Many blobs in few bytes
    let blobs: Vec<Cid> = (0..40_000u32).map(|i| blob_cid(&i.to_be_bytes())).collect();
    let records: Records = (0..12).map(|i| (format!("{NOTE}/{i:06}"), picture(&blobs[..18_000], Some(blob_cid(&[i as u8]))))).collect();
    assert!(too_large(&Elsewhere::with(&alice.did, &records).file(), 12) >= 8);
    // Blocks that nothing names
    let theirs = Elsewhere::with(&alice.did, &notes(0..1));
    let mut blocks = theirs.blocks();
    blocks.extend((0..400_000u32).map(|i| (Cid::of(Codec::Raw, &i.to_be_bytes()), i.to_be_bytes().to_vec())));
    too_large(&file_of(&[theirs.head.unwrap().commit], &blocks), 1);
}

// ---- More than one batch has room for

const LARGE: usize = 8;
/// How many blobs each of the large records names
const BLOBS: u32 = 10_000;

/// An account that has so much that it takes several batches to delete it, though no file was too large. Only the rows about its blobs weigh that much:
/// they have the records' keys, which are long.
struct Crowded {
    alice: Mover,
    old: Records,
    /// Uploaded: one that only an old record names, one that a new one will name too, and that of a record that gets another value.
    blobs: [Cid; 3],
}

fn crowded(world: &World) -> Crowded {
    let alice = Mover::new(world, "alice");
    let blobs = [b"gone" as &[u8], b"stays", b"avatar"].map(|bytes| {
        world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "image/png", bytes).bearer(&alice.token)).ok();
        blob_cid(bytes)
    });
    let mut old = notes(0..100);
    old.insert(format!("{NOTE}/self"), picture(&[blobs[2]], None));
    let mut theirs = Elsewhere::with(&alice.did, &old);
    let mut known = Vec::new();
    for i in 0..LARGE {
        let mut named: Vec<Cid> = (0..BLOBS).map(|n| blob_cid(&(n + i as u32 * BLOBS / 2).to_be_bytes())).collect();
        // The last one goes first.
        named.push(blobs[usize::from(i == LARGE - 1)]);
        let (key, record) = (format!("{NOTE}/{i}{}", "k".repeat(500)), picture(&named, None));
        old.insert(key.clone(), record.clone());
        theirs.write(vec![Write::Create { key: key.into_bytes(), record }]);
        if i % 4 == 3 {
            // Only what the account doesn't have yet
            let mut blocks = theirs.blocks();
            blocks.retain(|block| !known.contains(&block.0));
            known.extend(blocks.iter().map(|block| block.0));
            done(alice.import(world, &file_of(&[theirs.head.unwrap().commit], &blocks)));
        }
    }
    assert!(alice.records(world) == old);
    Crowded { alice, old, blobs }
}

impl Crowded {
    /// What comes instead. Some of the old records stay as they are.
    fn next(&self) -> (Records, Elsewhere) {
        let mut records = notes(50..150);
        records.insert(format!("{NOTE}/self"), picture(&[self.blobs[2]], Some(blob_cid(b"missing"))));
        records.insert(format!("{NOTE}/new"), picture(&[self.blobs[1]], None));
        let theirs = Elsewhere::with(&self.alice.did, &records);
        (records, theirs)
    }

    fn job(&self, file: &[u8]) -> server::Job {
        Ask::upload(IMPORT, CAR, file).bearer(&self.alice.token).job()
    }

    /// Runs it until it has written so many parts, or is done.
    fn run(&self, world: &World, job: &mut server::Job, parts: usize) -> bool {
        let mut reads = Reads::Cached;
        let mut count = 0;
        while count < parts {
            match job.run(&world.server, reads) {
                server::Step::Cold => reads = Reads::Wait,
                server::Step::Later(pause) => std::thread::sleep(pause),
                server::Step::Again => {
                    count += 1;
                    self.is_whole(world);
                }
                server::Step::Commit(_, response) => {
                    job.clean(&world.server);
                    done(crate::world::reply(response));
                    return true;
                }
                server::Step::Answer(response) => panic!("{}", crate::world::reply(response).text()),
                _ => panic!("it needs something"),
            }
        }
        false
    }

    /// Whatever a part leaves is a repository with fewer of the old records, and its rows say what those name.
    fn is_whole(&self, world: &World) {
        self.alice.signed(world);
        let records = self.alice.records(world);
        assert!(records.len() < self.old.len() && records.iter().all(|(key, record)| self.old.get(key) == Some(record)));
        assert!((50..100).all(|i| records.contains_key(&format!("{NOTE}/{i:06}"))));
        let large = records.values().filter(|record| record.len() > 10_000).count();
        let uses = rows(world, self.alice.number, "x/").len();
        assert_eq!(uses, large * (BLOBS as usize + 1) + usize::from(records.contains_key(&format!("{NOTE}/self"))));
        let status = self.alice.get(world, STATUS, "").ok();
        assert_eq!(status.at("indexedRecords"), records.len().to_string());
    }

    /// What there is in the end, however it came to that: the records, the rows, and which blobs have a file
    fn end(&self, world: &World) -> (Records, Vec<String>, [bool; 3], [bool; 3]) {
        let is_temporary = |cid: &Cid| {
            row(world, self.alice.number, format!("f/{}", cid.to_text()).as_bytes()).is_some_and(|row| server::Blob::read(&row).unwrap().is_temporary)
        };
        let has_file = |cid: &Cid| world.server.files.open(self.alice.number, cid).is_ok();
        (self.alice.records(world), self.alice.rows(world), self.blobs.map(|cid| is_temporary(&cid)), self.blobs.map(|cid| has_file(&cid)))
    }
}

#[test]
fn an_import_makes_room_for_itself() {
    let world = World::new();
    let crowded = crowded(&world);
    let (records, theirs) = crowded.next();
    let events = world.events().len();
    let before = world.server.store.standin_submits();
    let mut job = crowded.job(&theirs.file());
    assert!(crowded.run(&world, &mut job, usize::MAX));
    let submits = world.server.store.standin_submits() - before;
    assert!((3..20).contains(&submits), "{submits}");
    let whole = crowded.end(&world);
    assert!(whole.0 == records && crowded.alice.head(&world).data == theirs.head.unwrap().data);
    let mut uses = vec![(crowded.blobs[1], "new"), (crowded.blobs[2], "self"), (blob_cid(b"missing"), "self")];
    uses.sort_by_key(|blob| blob.0.to_text());
    let mut all: Vec<String> = [crowded.blobs[1], crowded.blobs[2]].iter().map(|cid| format!("f/{}", cid.to_text())).collect();
    all.sort();
    all.extend(uses.iter().map(|(cid, rkey)| format!("x/{} {NOTE}/{rkey}", cid.to_text())));
    assert_eq!(whole.1, all);
    // What nobody names any more is gone, and what is named again never was. The notes about uploads are gone too.
    assert_eq!((whole.2, whole.3), ([false; 3], [false, true, true]));
    assert!(rows(&world, 0, "b/").is_empty());
    assert_eq!(world.events().len(), events);

    // Killed after some of the parts, and sent again. Until then the blobs that will be named again wait like uploads.
    for parts in 1..submits as usize {
        if parts > 2 && parts + 1 < submits as usize {
            continue;
        }
        let world = World::new();
        let crowded = self::crowded(&world);
        let file = crowded.next().1.file();
        assert!(!crowded.run(&world, &mut crowded.job(&file), parts));
        if parts + 1 == submits as usize {
            assert_eq!(crowded.end(&world).2, [false, true, true]);
            assert_eq!(rows(&world, 0, "b/").len(), 2);
            // It may have stopped because there is a new password. They came long before that, so they don't go with it, and take none of the room for uploads.
            let set = |after: fn(u64) -> u64| crate::accounts::steps::change(&world, &crowded.alice.did, |account| account.epoch = after(account.epoch));
            set(|epoch| epoch + 1);
            server::clear_staged(&world.server, &|_| panic!("nothing is deleted"));
            set(|epoch| epoch - 1);
            let staged = server::Staged::read(&row(&world, crowded.alice.number, b"b/").unwrap()).unwrap();
            assert!(staged.waiting.len() == 1 && staged.waiting[0].by.is_none() && staged.waiting[0].count == 2);
            assert_eq!(crowded.end(&world).3[1..], [true, true]);
        }
        done(crowded.alice.import(&world, &file));
        assert!(crowded.end(&world) == whole, "{parts}");
        assert!(rows(&world, 0, "b/").is_empty());
    }
}

/// With takedowns of all three blobs it goes the same way, and what stays then are the takedowns.
#[test]
fn an_import_makes_room_beside_takedowns() {
    let world = World::new();
    let crowded = crowded(&world);
    for cid in &crowded.blobs {
        world.ask(&take(&crowded.alice.did, &cid.to_text(), DOWN)).ok();
    }
    let (records, theirs) = crowded.next();
    assert!(crowded.run(&world, &mut crowded.job(&theirs.file()), usize::MAX));
    let end = crowded.end(&world);
    assert!(end.0 == records);
    assert_eq!((end.2, end.3), ([false; 3], [false, true, true]));
    let row = |cid: &Cid| server::Blob::read(&row(&world, crowded.alice.number, format!("f/{}", cid.to_text()).as_bytes()).unwrap()).unwrap();
    assert_eq!(crowded.blobs.map(|cid| (row(&cid).takedown.is_some(), row(&cid).is_gone)), [(true, true), (true, false), (true, false)]);
    assert_eq!(waiting(&world, &crowded.alice), (0, 0));
}

/// The rows of blobs that are taken down stay when their records go, with the moderators' words. An import counts them before it builds a batch, or it would find in the end
/// that nothing fits.
#[test]
fn long_takedowns_take_several_batches() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let mut records = Records::new();
    let mut rows = Vec::new();
    for i in 0..40u32 {
        let blobs: Vec<Cid> = (0..10).map(|n| blob_cid(&(i * 10 + n).to_be_bytes())).collect();
        records.insert(format!("{NOTE}/{i}"), picture(&blobs, None));
        for cid in blobs {
            let row = server::Blob { mime: "a/b".into(), size: 4, is_temporary: false, by: None, created: 1, takedown: Some("bad".repeat(33_000)), is_gone: false };
            rows.push((format!("f/{}", cid.to_text()).into_bytes(), Some(row.write())));
        }
    }
    done(alice.import(&world, &Elsewhere::with(&alice.did, &records).file()));
    for some in rows.chunks(100) {
        put(&world, alice.number, some.to_vec());
    }
    let before = world.server.store.standin_submits();
    done(alice.import(&world, &Elsewhere::with(&alice.did, &notes(0..3)).file()));
    let submits = world.server.store.standin_submits() - before;
    assert!((2..12).contains(&submits), "{submits}");
    assert!(alice.records(&world) == notes(0..3));
    let left = self::rows(&world, alice.number, "f/");
    assert!(left.len() == 400 && left.iter().all(|row| server::Blob::read(&row.1).unwrap().is_gone));
}

/// The same if two of the blobs that lose their records still count as waiting for one, as after `a_record_that_comes_while_its_blob_does`. Nobody names the
/// first one again, and the second is named by what comes in the end.
#[test]
fn what_makes_room_counts_its_blobs_off() {
    let world = World::new();
    let crowded = crowded(&world);
    let alice = &crowded.alice;
    let mut staged = server::Staged::read(&row(&world, alice.number, b"b/").unwrap()).unwrap();
    let by = Some("an old password".to_string());
    [4, 5].iter().for_each(|size| staged.add(&by, *size));
    put(&world, alice.number, vec![(b"b/".to_vec(), Some(staged.write()))]);
    for cid in &crowded.blobs[..2] {
        let key = format!("f/{}", cid.to_text()).into_bytes();
        let blob = server::Blob { is_temporary: true, by: by.clone(), ..server::Blob::read(&row(&world, alice.number, &key).unwrap()).unwrap() };
        put(&world, 0, vec![(format!("b/{:016x}/{}/{}", blob.created, alice.number, cid.to_text()).into_bytes(), Some(Vec::new()))]);
        put(&world, alice.number, vec![(key, Some(blob.write()))]);
    }
    assert_eq!(waiting(&world, alice), (2, 2));
    // The second one waits for its new record without its password, which may end before the import does. The first goes with the last batch.
    let mut job = crowded.job(&crowded.next().1.file());
    let mut waits = Vec::new();
    while !crowded.run(&world, &mut job, 1) {
        let staged = server::Staged::read(&row(&world, alice.number, b"b/").unwrap()).unwrap();
        waits = staged.waiting.into_iter().map(|one| (one.by, one.count)).collect();
    }
    assert_eq!(waits, [(None, 2), (by, 1)]);
    assert_eq!(waiting(&world, alice), (0, 0));
    assert_eq!((crowded.end(&world).2, crowded.end(&world).3), ([false; 3], [false, true, true]));
}

/// An older program has ended a takedown of these, and nobody knows if they have files (`Blob::is_counted`). They count for nothing, also if a later part names one again: that one is
/// missing then, and whoever moves in sends it as any other that is missing.
#[test]
fn what_makes_room_and_was_not_counted_stays_so() {
    let world = World::new();
    let crowded = crowded(&world);
    let alice = &crowded.alice;
    for cid in &crowded.blobs {
        let key = format!("f/{}", cid.to_text()).into_bytes();
        let blob = server::Blob { created: 0, ..server::Blob::read(&row(&world, alice.number, &key).unwrap()).unwrap() };
        put(&world, alice.number, vec![(key, Some(blob.write())), (b"b/".to_vec(), None)]);
    }
    assert!(crowded.run(&world, &mut crowded.job(&crowded.next().1.file()), usize::MAX));
    assert_eq!((waiting(&world, alice), row(&world, alice.number, b"b/").is_none()), ((0, 0), true));
    assert_eq!((crowded.end(&world).2, crowded.end(&world).3), ([false; 3], [false; 3]));
    let missing = alice.get(&world, "com.atproto.repo.listMissingBlobs", "").ok().text();
    assert!(crowded.blobs[1..].iter().all(|cid| missing.contains(&cid.to_text())), "{missing}");
}

/// The account may write between two parts. What it wrote goes too, though it wasn't there when the import made its plan.
#[test]
fn a_write_between_two_parts() {
    let world = World::new();
    let crowded = crowded(&world);
    let alice = &crowded.alice;
    crate::accounts::steps::change(&world, &alice.did, |account| account.deactivated = None);
    let (records, theirs) = crowded.next();
    let mut job = crowded.job(&theirs.file());
    assert!(!crowded.run(&world, &mut job, 1));
    for rkey in ["0-between", "z-between"] {
        let body = format!(r#"{{"repo":"{}","collection":"{NOTE}","rkey":"{rkey}","record":{{"$type":"{NOTE}"}}}}"#, alice.did);
        world.ask(&Ask::post("com.atproto.repo.createRecord", &body).bearer(&alice.token)).ok();
    }
    done(world.finish(&mut job, Reads::Wait));
    assert!(alice.records(&world) == records && alice.head(&world).data == theirs.head.unwrap().data);
    alice.signed(&world);
}

/// An import costs an account that is active what else it writes with, and one that isn't has points for that alone: whose they are, and how many there are each hour.
fn purse(is_active: bool) -> u32 {
    if is_active { 5000 } else { 30_000 }
}

/// Uses up the points for imports until fewer are left than so many. What comes is paid by its length, whatever is in it.
fn use_up(world: &World, alice: &Mover, is_active: bool, least: u32) {
    let all = purse(is_active);
    let used = || world.server.limits.used(alice.number, is_active);
    while all - used() >= least {
        let size = (20_000 * (all - used() - least / 2)).min(33_000_000);
        alice.import(world, &vec![0; size as usize]).is(400, "InvalidRequest", "the body isn't a CAR file of version 1");
    }
}

/// The same data, in a server that has just started and counts what everybody does.
fn with_limits(world: &mut World) {
    let store = std::mem::replace(&mut Arc::get_mut(&mut world.server).unwrap().store, Store::standin());
    *world = World::over(store, |config| config.has_rate_limits = true);
}

/// An import takes a while, and is of no use to its owner if the session was stolen. So a new password ends it where it is, between two parts or right before one, and nothing of the file
/// comes after that.
#[test]
fn an_import_ends_with_its_session() {
    for is_late in [false, true] {
        let world = World::new();
        let crowded = crowded(&world);
        let (_, theirs) = crowded.next();
        let mut job = crowded.job(&theirs.file());
        assert!(!crowded.run(&world, &mut job, 1));
        let (server, number) = (world.server.clone(), crowded.alice.number);
        let new_password = move || {
            let mut account = server::Account::read(&row_of(&server, number)).unwrap();
            account.epoch += 1;
            let meta = vec![(number, b"a/".to_vec(), Some(account.write()))];
            let batch = Batch { expect: Vec::new(), accounts: Vec::new(), commits: Vec::new(), meta, deletions: Vec::new(), events: Vec::new() };
            assert!(server.store.submit(batch).is_ok());
        };
        let before = crowded.alice.state(&world);
        if is_late { world.server.store.standin_meanwhile(Box::new(new_password)) } else { new_password() }
        world.finish(&mut job, Reads::Wait).is(400, "ExpiredToken", "Token has been revoked");
        let after = crowded.alice.state(&world);
        // Only the account's own row is another.
        let but_that = |state: &(String, String, Vec<(String, Vec<u8>)>, usize)| state.2.iter().filter(|row| row.0 != "a/").cloned().collect::<Vec<_>>();
        assert!((&before.0, &before.1, before.3) == (&after.0, &after.1, after.3) && but_that(&before) == but_that(&after) && before.2 != after.2);
    }
}

/// An app may import too. It refreshes now and then for its other requests, and its import goes on to its end then, though the token that it began with is no good for anything else by now. If
/// somebody ends the app's access, that ends the import where it is.
#[test]
fn an_import_by_an_oauth_app() {
    use crate::oauth::{methods, tokens};
    for (is_late, is_over) in [(false, false), (true, false), (false, true), (true, true)] {
        let world = World::with(|config| config.has_oauth = true);
        let crowded = crowded(&world);
        // Whoever moved here had no password in the request, and lets nobody in without one.
        let password = crate::accounts::steps::quick_hash("alice-pass", &[7; 16]).into_bytes();
        put(&world, crowded.alice.number, vec![(b"p/".to_vec(), Some(password))]);
        let token = methods::allowed_by(&world, "alice", "atproto account:repo?action=manage");
        let (records, theirs) = crowded.next();
        let ask = Ask::upload(IMPORT, CAR, &theirs.file());
        let mut job = methods::by(&world, &ask, &token).job();
        assert!(!crowded.run(&world, &mut job, 1));
        let (server, number) = (world.server.clone(), crowded.alice.number);
        let (key, grant) = tokens::grants(&world).remove(0);
        let next = move || {
            let row = if is_over { None } else { Some(server::Grant { part: [7; 8], count: 1, ..grant }.write()) };
            let meta = vec![(number, key.into_bytes(), row)];
            let batch = Batch { expect: Vec::new(), accounts: Vec::new(), commits: Vec::new(), meta, deletions: Vec::new(), events: Vec::new() };
            assert!(server.store.submit(batch).is_ok());
        };
        let before = crowded.alice.state(&world);
        if is_late { world.server.store.standin_meanwhile(Box::new(next)) } else { next() }
        let reply = world.finish(&mut job, Reads::Wait);
        if is_over {
            reply.is(401, "invalid_token", "Invalid token");
            let after = crowded.alice.state(&world);
            let but_that = |state: &(String, String, Vec<(String, Vec<u8>)>, usize)| state.2.iter().filter(|row| !row.0.starts_with("o/g/")).cloned().collect::<Vec<_>>();
            assert!((&before.0, &before.1, before.3) == (&after.0, &after.1, after.3) && but_that(&before) == but_that(&after));
        } else {
            done(reply);
            assert!(crowded.alice.records(&world) == records);
        }
        world.ask(&methods::by(&world, &ask, &token)).is(401, "invalid_token", "Invalid token");
    }
}

fn row_of(server: &server::Server, number: u32) -> Vec<u8> {
    server.store.view(number, Reads::Wait).unwrap().meta(b"a/").unwrap().unwrap()
}

/// An import in several parts costs as much as the largest batch, before the first of them. So it isn't cut off when the points are used up on the way.
#[test]
fn an_import_in_parts_is_paid_for_at_once() {
    const COSTS: u32 = 1 + (32 * 1024 * 1024 - 20_000u32).div_ceil(20_000);
    for is_active in [true, false] {
        let mut world = World::new();
        let crowded = crowded(&world);
        let (alice, file) = (&crowded.alice, crowded.next().1.file());
        if is_active {
            crate::accounts::steps::change(&world, &alice.did, |account| account.deactivated = None);
        }
        with_limits(&mut world);
        use_up(&world, alice, is_active, COSTS);
        let used = |world: &World, is_active: bool| world.server.limits.used(alice.number, is_active);
        assert_eq!(used(&world, !is_active), 0);
        let (state, before) = (alice.state(&world), world.server.store.standin_submits());
        alice.import(&world, &file).is(429, "RateLimitExceeded", "Rate Limit Exceeded");
        assert!(alice.state(&world) == state && world.server.store.standin_submits() == before);

        with_limits(&mut world);
        done(alice.import(&world, &file));
        assert!(world.server.store.standin_submits() - before >= 3);
        assert_eq!((used(&world, is_active), used(&world, !is_active)), (COSTS, 0));
    }
}

/// A program that writes now and then keeps an import from its end, if that has to look through many records. Such an import has changed nothing, and it costs
/// what its file costs. If it cost what it would have written, the third one would take the account's last points, and nobody could post for an hour.
#[test]
fn imports_that_others_keep_from_their_end() {
    let mut world = World::new();
    let crowded = crowded(&world);
    let (alice, file) = (&crowded.alice, crowded.next().1.file());
    crate::accounts::steps::change(&world, &alice.did, |account| account.deactivated = None);
    let store = std::mem::replace(&mut Arc::get_mut(&mut world.server).unwrap().store, Store::standin());
    let world = World::over(store, |config| config.has_rate_limits = true);

    let post = |rkey: &str| {
        let body = format!(r#"{{"repo":"{}","collection":"{NOTE}","rkey":"{rkey}","record":{{"$type":"{NOTE}"}}}}"#, alice.did);
        Ask::post("com.atproto.repo.createRecord", &body).bearer(&alice.token)
    };
    /// Writes each of these before the batch of somebody else that comes next.
    fn write_first(server: Arc<server::Server>, mut posts: Vec<server::Job>) {
        let Some(mut post) = posts.pop() else { return };
        let store = server.clone();
        store.store.standin_meanwhile(Box::new(move || {
            assert!(matches!(post.run(&server, Reads::Wait), server::Step::Commit(..)));
            write_first(server, posts);
        }));
    }
    let left = |rkey: &str| crate::points::left(&world.ask(&post(rkey)).ok());
    // Up to here a client's own limit is the nearer one.
    for _ in 0..4 {
        alice.import(&world, &vec![0; 13_000_000]).is(400, "InvalidRequest", "the body isn't a CAR file of version 1");
    }
    let points = left("before");
    assert!(points < 3 * 1678, "{points}");
    // By what it writes a file costs one point for each 20 KB, and a post costs 3.
    let costs = (file.len() as u32).div_ceil(20_000).max(1);
    for i in 0..3u32 {
        let before = alice.records(&world);
        write_first(world.server.clone(), (0..9).map(|n| post(&format!("meanwhile-{i}-{n}")).job()).collect());
        let submits = world.server.store.standin_submits();
        alice.import(&world, &file).is(503, "NotEnoughResources", "Not Enough Resources");
        assert_eq!(alice.records(&world).len(), before.len() + 9);
        assert!(world.server.store.standin_submits() - submits >= 9);
        assert_eq!(left(&format!("after-{i}")), points - (i + 1) * (9 * 3 + costs + 3));
    }
    // One that is let through costs all.
    let before = left("between");
    done(alice.import(&world, &file));
    assert_eq!(before - left("at-the-end"), 1678 + 3);
}

/// The last #sync of this account: the root of its CAR, and its rev
fn last_sync(world: &World, did: &str) -> (String, String) {
    let events = world.events();
    let of = |event: &&(String, Value)| event.0 == "#sync" && matches!(event.1.get("did"), Some(Value::Text(whose)) if whose == did);
    let Some(event) = events.iter().rev().find(of) else { panic!("no #sync") };
    let (Some(Value::Bytes(blocks)), Some(Value::Text(rev))) = (event.1.get("blocks"), event.1.get("rev")) else { panic!() };
    (car::Reader::new(blocks).unwrap().roots()[0].to_text(), rev.clone())
}

/// Whoever follows an account hears of each part, with the batch that it is written in. So wherever an import ends, the last #sync is what there is.
#[test]
fn the_firehose_has_each_part_of_an_import() {
    let mut world = World::new();
    let crowded = crowded(&world);
    let alice = &crowded.alice;
    crate::accounts::steps::change(&world, &alice.did, |account| account.deactivated = None);
    let file = crowded.next().1.file();
    let mut job = crowded.job(&file);
    for part in 1..3 {
        let before = world.events().len();
        assert!(!crowded.run(&world, &mut job, 1));
        let head = alice.head(&world);
        assert_eq!(world.events().len(), before + 1, "{part}");
        assert_eq!(last_sync(&world, &alice.did), (head.commit.to_text(), head.rev.to_text()));
    }
    // The process dies, and the next one has the same store.
    drop(job);
    let head = alice.head(&world);
    let store = std::mem::replace(&mut Arc::get_mut(&mut world.server).unwrap().store, Store::standin());
    let world = World::over(store, |_| ());
    let latest = world.ask(&Ask::get("com.atproto.sync.getLatestCommit", &format!("did={}", alice.did))).ok();
    assert_eq!((latest.at("cid"), latest.at("rev")), (head.commit.to_text(), head.rev.to_text()));
    assert_eq!(last_sync(&world, &alice.did), (head.commit.to_text(), head.rev.to_text()));
    done(alice.import(&world, &file));
    assert_eq!(last_sync(&world, &alice.did).0, alice.head(&world).commit.to_text());
}

/// If the store has no room for the first part, nothing has changed. After that the import waits until there is some.
#[test]
fn a_full_store_does_not_end_an_import_halfway() {
    let world = World::new();
    let crowded = crowded(&world);
    let (alice, (records, theirs)) = (&crowded.alice, crowded.next());
    let state = alice.state(&world);
    world.server.store.standin_full(true);
    alice.import(&world, &theirs.file()).is(503, "NotEnoughResources", "Not Enough Resources");
    world.server.store.standin_full(false);
    assert!(alice.state(&world) == state);

    let mut job = crowded.job(&theirs.file());
    assert!(!crowded.run(&world, &mut job, 1));
    world.server.store.standin_full(true);
    let has_room = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(700));
            has_room.store(true, std::sync::atomic::Ordering::SeqCst);
            world.server.store.standin_full(false);
        });
        assert!(crowded.run(&world, &mut job, usize::MAX));
        assert!(has_room.load(std::sync::atomic::Ordering::SeqCst));
    });
    assert!(alice.records(&world) == records);
}

/// Whatever an account has, it can have an empty repository, and go on from there.
#[test]
fn an_empty_repository_always_fits() {
    let world = World::new();
    let crowded = crowded(&world);
    let alice = &crowded.alice;
    done(alice.import(&world, &Elsewhere::with(&alice.did, &Records::new()).file()));
    assert!(alice.records(&world).is_empty() && alice.rows(&world).is_empty());
    done(alice.import(&world, &Elsewhere::with(&alice.did, &notes(0..1)).file()));
    assert!(alice.records(&world) == notes(0..1));
}

/// Nothing goes unless all of the file can come.
#[test]
fn nothing_goes_for_a_file_that_does_not_come() {
    let world = World::new();
    let crowded = crowded(&world);
    let alice = &crowded.alice;
    let state = alice.state(&world);
    // Five records of the same kind: each file has room for four.
    let mut records = Records::new();
    for i in 0..5u32 {
        let named: Vec<Cid> = (0..BLOBS).map(|n| blob_cid(&(n + 1_000_000 + i * BLOBS).to_be_bytes())).collect();
        records.insert(format!("{NOTE}/{i}{}", "z".repeat(500)), picture(&named, None));
    }
    let file = Elsewhere::with(&alice.did, &records).file();
    crate::accounts::steps::change(&world, &alice.did, |account| account.deactivated = None);
    let active = alice.state(&world);
    let reply = alice.import(&world, &file);
    assert_eq!((reply.status, reply.at("error").as_str()), (413, "PayloadTooLarge"), "{}", reply.text());
    assert!(alice.state(&world) == active);
    crate::accounts::steps::change(&world, &alice.did, |account| *account = server::Account::read(&state.2.iter().find(|row| row.0 == "a/").unwrap().1).unwrap());
    // Nodes that only the old repository has may go with it.
    let mut theirs = Elsewhere::with(&alice.did, &notes(0..100));
    let had = theirs.blocks();
    theirs.write(vec![Write::Create { key: format!("{NOTE}/new").into_bytes(), record: note("new") }]);
    let mut blocks = theirs.blocks();
    blocks.retain(|block| !had.contains(block));
    let partial = file_of(&[theirs.head.unwrap().commit], &blocks);
    let reply = alice.import(&world, &partial);
    assert_eq!((reply.status, reply.at("error").as_str()), (400, "InvalidRequest"), "{}", reply.text());
    assert!(reply.at("message").contains("the CAR lacks the block"), "{}", reply.text());
    assert!(alice.state(&world) == state);
    // One record isn't there, and the account doesn't have it either.
    let without = |gone: &str| {
        let mut blocks = theirs.blocks();
        let before = blocks.len();
        blocks.retain(|block| block.1 != note(gone));
        assert_eq!(blocks.len(), before - 1);
        alice.import(&world, &file_of(&[theirs.head.unwrap().commit], &blocks))
    };
    without("new").is(400, "InvalidRequest", &format!("Could not parse record at '{NOTE}/new'"));
    assert!(alice.state(&world) == state);
    // This one it has, under the same key, so the file needn't have it.
    done(without("number 99"));
    assert_eq!(alice.records(&world).len(), 101);
}

#[test]
fn one_import_of_an_account_at_a_time() {
    let world = World::new();
    let crowded = crowded(&world);
    let (records, theirs) = crowded.next();
    let mut first = crowded.job(&theirs.file());
    assert!(!crowded.run(&world, &mut first, 1));
    let empty = Elsewhere::with(&crowded.alice.did, &Records::new()).file();
    for _ in 0..2 {
        crowded.alice.import(&world, &empty).is(503, "NotEnoughResources", "Not Enough Resources");
    }
    // Others go on, and so does the first.
    let bob = Mover::new(&world, "bob");
    done(bob.import(&world, &Elsewhere::with(&bob.did, &notes(0..5)).file()));
    assert!(crowded.run(&world, &mut first, usize::MAX));
    assert!(crowded.alice.records(&world) == records);
    done(crowded.alice.import(&world, &empty));
    assert!(crowded.alice.records(&world).is_empty());
}

// ---- What is there and what isn't

#[test]
fn the_missing_blobs_in_pages() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    // 700 blobs, the first of which 1,200 records name
    let blobs: Vec<Cid> = (0..700u32).map(|i| blob_cid(&i.to_be_bytes())).collect();
    let mut records = Records::new();
    for (i, cid) in blobs.iter().enumerate() {
        records.insert(format!("{NOTE}/{i:06}"), picture(&[*cid], None));
    }
    let first = *blobs.iter().min_by_key(|cid| cid.to_text()).unwrap();
    for i in 0..1200 {
        records.insert(format!("{NOTE}/more{i:06}"), picture(&[first], None));
    }
    done(alice.import(&world, &Elsewhere::with(&alice.did, &records).file()));
    let mut all: Vec<String> = blobs.iter().map(|cid| cid.to_text()).collect();
    all.sort();
    let page = |query: &str| {
        let reply = alice.get(&world, MISSING, query).ok();
        let json::Json::Array(items) = crate::world::dig(&reply.json(), "blobs").unwrap() else { panic!() };
        let cids: Vec<String> = (0..items.len()).map(|i| reply.at(&format!("blobs/{i}/cid"))).collect();
        (cids, if reply.has("cursor") { Some(reply.at("cursor")) } else { None })
    };
    for limit in [1, 7, 499, 500, 501, 700, 1000] {
        let (mut found, mut cursor) = (Vec::new(), None::<String>);
        let mut pages = 0;
        loop {
            let from = cursor.as_ref().map(|cursor| format!("&cursor={cursor}")).unwrap_or_default();
            let (some, next) = page(&format!("limit={limit}{from}"));
            assert!(some.len() == limit || some.len() + found.len() == 700, "{limit}: {}", some.len());
            assert_eq!(next.as_ref(), some.last());
            found.extend(some);
            pages += 1;
            match next {
                Some(next) if limit > 1 || pages < 3 => cursor = Some(next),
                _ => break,
            }
        }
        assert_eq!(found, all[..found.len()], "{limit}");
        assert!(limit == 1 || found.len() == 700);
    }
    // Those that are there leave no gap, and a blob that is taken down isn't missing.
    for cid in &all[..510] {
        let blob = server::Blob { mime: "image/png".into(), size: 1, is_temporary: false, by: None, created: 1, takedown: Some("x".into()), is_gone: false };
        put(&world, alice.number, vec![(format!("f/{cid}").into_bytes(), Some(blob.write()))]);
    }
    assert_eq!(page("limit=5").0, all[510..515]);
    let status = alice.get(&world, STATUS, "").ok();
    assert_eq!((status.at("expectedBlobs"), status.at("importedBlobs")), ("700".into(), "510".into()));
    // A cursor that we never gave
    assert_eq!(page("limit=5&cursor=a").0, all[510..515]);
    assert!(page("limit=5&cursor=zzz").0.is_empty());
    assert!(page(&format!("limit=5&cursor={}", "z".repeat(1000))).0.is_empty());
}

#[test]
fn a_large_account_is_counted_away_from_the_loop() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    done(alice.import(&world, &Elsewhere::with(&alice.did, &notes(0..3000)).file()));
    let mut job = Ask::get(STATUS, "").bearer(&alice.token).job();
    let mut names = Vec::new();
    let mut reads = Reads::Cached;
    let ask = Ask::get(STATUS, "").bearer(&alice.token);
    loop {
        match job.run(&world.server, reads) {
            server::Step::Fetch(question) => {
                names.push("fetch");
                let answer = crate::accounts::steps::answer(&world, &question);
                job.fetched(question, answer);
            }
            server::Step::Cold => {
                names.push("cold");
                // On a thread for this, which may wait
                reads = Reads::Wait;
            }
            server::Step::Answer(response) => {
                assert_eq!(crate::world::reply(response).ok().at("indexedRecords"), "3000");
                break;
            }
            _ => panic!("it needs something else"),
        }
    }
    assert_eq!(names, ["fetch", "cold"]);
    drop(job);
    // One at a time for each account, and one search for blobs. As long as an event loop can answer it there is nothing to wait for.
    let hold = |what: &str| world.server.holds.take(format!("count {what}/{}", alice.did).into_bytes(), 1, now_ms()).unwrap_or_else(|| panic!("held"));
    let status = hold("status");
    world.ask(&ask).is(503, "NotEnoughResources", "Not Enough Resources");
    let missing = Ask::get(MISSING, "").bearer(&alice.token);
    world.ask(&missing).ok();
    let blobs = |i: u32| (format!("f/{}", blob_cid(&i.to_be_bytes()).to_text()), format!("x/{}\0{NOTE}/a", blob_cid(&i.to_be_bytes()).to_text()));
    let blob = server::Blob { mime: "image/png".into(), size: 1, is_temporary: false, by: None, created: 1, takedown: None, is_gone: false }.write();
    let rows = (0..2500).map(blobs).flat_map(|(here, used)| [(here.into_bytes(), Some(blob.clone())), (used.into_bytes(), Some(Vec::new()))]);
    put(&world, alice.number, rows.collect());
    world.ask(&missing).ok();
    let blobs = hold("blobs");
    world.ask(&missing).is(503, "NotEnoughResources", "Not Enough Resources");
    drop(status);
    world.ask(&ask).ok();
    drop(blobs);
    world.ask(&missing).ok();
}

#[test]
fn whether_the_did_leads_here() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let valid = |token: &str| walk(&world, &Ask::get(STATUS, "").bearer(token), |_, _| Act::Go).reply.ok().at("validDid");
    // The directory has never heard of it, and then it has.
    assert_eq!(valid(&alice.token), "false");
    let made = world.account("bob");
    assert_eq!(valid(&made.at("accessJwt")), "true");
    let refused = walk(&world, &Ask::get(STATUS, "").bearer(&made.at("accessJwt")), |_, _| Act::Answer(Err(server::Failure::Other))).reply.ok();
    assert_eq!((refused.at("validDid"), refused.at("activated"), refused.at("privateStateValues")), ("false".into(), "true".into(), "0".into()));
    drop(alice.stranger);
}

// ---- Keys before there is an account

const SIGNING: &str = "com.atproto.server.reserveSigningKey";
const KEM: &str = "com.atproto.server.reserveKemKey";

/// A key that is reserved, for this DID or for none.
fn reserve(world: &World, method: &str, did: &str) -> String {
    let body = if did.is_empty() { "{}".to_string() } else { format!(r#"{{"did":"{did}"}}"#) };
    world.ask(&Ask::post(method, &body)).ok().at(if method == KEM { "kemKey" } else { "signingKey" })
}

/// The signing and the KEM key of an account.
fn keys_of(world: &World, reply: Reply) -> [String; 2] {
    let ask = Ask::get("com.atproto.identity.getRecommendedDidCredentials", "").bearer(&reply.ok().at("accessJwt"));
    let given = walk(world, &ask, |_, _| Act::Go).reply.ok();
    [given.at("verificationMethods/atproto"), given.at("verificationMethods/atproto_kem")]
}

/// The document of a DID names these keys.
fn name_keys(world: &World, stranger: &Stranger, keys: &[String; 2]) {
    let did = &stranger.did;
    let method = |name: &str, key: &str| {
        format!(r#"{{"id":"{did}#{name}","type":"Multikey","controller":"{did}","publicKeyMultibase":"{}"}}"#, key.strip_prefix("did:key:").unwrap())
    };
    let body = format!(
        r#"{{"id":"{did}","verificationMethod":[{},{}]}}"#,
        method("atproto", &keys[0]),
        method("atproto_kem", &keys[1])
    );
    world.net.lock().unwrap().pages.insert(stranger.url(), Ok((200, body)));
}

fn reserved(world: &World) -> usize {
    rows(world, 0, "d/s/").len() + rows(world, 0, "d/k/").len()
}

#[test]
fn a_reserved_key_is_the_accounts() {
    let world = World::new();
    let alice = Stranger::new(&world, "alice");
    let keys = [reserve(&world, SIGNING, &alice.did), reserve(&world, KEM, &alice.did)];
    // One is of secp256k1, and the other of P-256.
    assert!(keys[0].starts_with("did:key:zQ3s") && keys[1].starts_with("did:key:zDn"), "{keys:?}");
    assert_eq!(keys, [reserve(&world, SIGNING, &alice.did), reserve(&world, KEM, &alice.did)], "the same for the same DID");
    assert_ne!(reserve(&world, SIGNING, ""), reserve(&world, SIGNING, ""));
    assert_ne!(reserve(&world, SIGNING, "did:plc:other"), keys[0]);
    assert_eq!(reserved(&world), 5);
    // Whoever makes a new DID doesn't get one.
    let bob = keys_of(&world, world.account("bob"));
    assert_eq!(reserved(&world), 5);
    let made = keys_of(&world, sign_up(&world, &alice, "alice"));
    assert!(made == keys && bob[0] != keys[0]);
    // They are used once, and the next who asks gets others.
    assert_eq!(reserved(&world), 3);
    assert_ne!(reserve(&world, SIGNING, &alice.did), keys[0]);
}

#[test]
fn a_reserved_key_without_a_did() {
    let world = World::new();
    let (alice, bob) = (Stranger::new(&world, "alice"), Stranger::new(&world, "bob"));
    let keys = [reserve(&world, SIGNING, ""), reserve(&world, KEM, "")];
    name_keys(&world, &alice, &keys);
    // It is nobody's. Whoever names it, as anybody can who sees it in somebody's document, has other keys here.
    let theirs = [bob.key.public().to_did_key(), keys[1].clone()];
    name_keys(&world, &bob, &theirs);
    let made = keys_of(&world, sign_up(&world, &bob, "bob"));
    assert!(made[0] != keys[0] && made[1] != keys[1]);
    assert_eq!(reserved(&world), 2);
    // And whoever put the signing key into their document can't show who they are any more, as only we have its secret.
    sign_up(&world, &alice, "alice").is(401, "BadJwtSignature", "jwt signature does not match jwt issuer");
}

#[test]
fn reserved_keys_have_a_place_and_no_more() {
    let world = World::new();
    let first = Stranger::new(&world, "alice");
    let key = reserve(&world, SIGNING, &first.did);
    let second = reserve(&world, SIGNING, "did:plc:second");
    // As if as many as there may be had come since
    let count = |count: i64| {
        let row = encoded(&cbor::map(vec![("count".into(), Value::Int(count))]).unwrap());
        put(&world, 0, vec![(b"d/".to_vec(), Some(row))]);
    };
    let counted = || match decode(&row(&world, 0, b"d/").unwrap()).get("count") {
        Some(Value::Int(count)) => *count,
        _ => panic!("no count"),
    };
    assert_eq!(counted(), 2);
    count(9_999);
    std::thread::sleep(std::time::Duration::from_millis(3));
    reserve(&world, KEM, "");
    assert_eq!((counted(), reserved(&world)), (10_000, 3));
    // The next one takes the place of the oldest.
    std::thread::sleep(std::time::Duration::from_millis(3));
    reserve(&world, KEM, "");
    assert_eq!((counted(), reserved(&world), rows(&world, 0, "d/t/").len()), (10_000, 3, 3));
    assert_eq!(reserve(&world, SIGNING, "did:plc:second"), second);
    assert_ne!(reserve(&world, SIGNING, &first.did), key);
    // One that is known takes no place, however often anybody asks.
    for _ in 0..5 {
        reserve(&world, SIGNING, &first.did);
    }
    assert_eq!((counted(), rows(&world, 0, "d/t/").len()), (10_000, 3));
}

#[test]
fn many_reserve_at_once() {
    let world = World::new();
    let keys: Vec<String> = std::thread::scope(|scope| {
        let all: Vec<_> = (0..16).map(|i| {
            let world = &world;
            scope.spawn(move || {
                let mut last = String::new();
                for n in 0..20 {
                    let reply = world.ask(&Ask::post(SIGNING, &format!(r#"{{"did":"did:plc:{}"}}"#, (i + n) % 8)));
                    if (i + n) % 8 == 3 && reply.status == 200 {
                        last = reply.at("signingKey");
                    }
                }
                last
            })
        }).collect();
        all.into_iter().map(|one| one.join().unwrap()).collect()
    });
    // One key for each DID, whoever asked first, and a count that is right
    let known = reserve(&world, SIGNING, "did:plc:3");
    assert!(keys.iter().all(|key| *key == known));
    assert_eq!((reserved(&world), rows(&world, 0, "d/t/").len()), (8, 8));
    assert!(matches!(decode(&row(&world, 0, b"d/").unwrap()).get("count"), Some(Value::Int(8))));
}

/// Two look before either has written. The count's row alone would do for both: whoever writes a key's row where there is none writes that too.
#[test]
fn two_reserve_at_the_same_time() {
    let world = World::new();
    let between = |did: &str| {
        let (mut job, server) = (Ask::post(SIGNING, &format!(r#"{{"did":"{did}"}}"#)).job(), world.server.clone());
        world.server.store.standin_meanwhile(Box::new(move || {
            assert!(matches!(job.run(&server, Reads::Wait), server::Step::Commit(..)));
        }));
    };
    let count = || match decode(&row(&world, 0, b"d/").unwrap()).get("count") {
        Some(Value::Int(count)) => *count,
        _ => panic!("no count"),
    };
    // For two DIDs: both count.
    between("did:plc:one");
    let two = reserve(&world, SIGNING, "did:plc:two");
    assert_ne!(reserve(&world, SIGNING, "did:plc:one"), two);
    assert_eq!((count(), reserved(&world), rows(&world, 0, "d/t/").len()), (2, 2, 2));
    // For one DID: both get the key that is kept.
    between("did:plc:three");
    let three = reserve(&world, SIGNING, "did:plc:three");
    assert_eq!(reserve(&world, SIGNING, "did:plc:three"), three);
    assert_eq!((count(), reserved(&world), rows(&world, 0, "d/t/").len()), (3, 3, 3));
}

#[test]
fn a_reserved_key_goes_to_one_of_two() {
    // Between the look at it and the batch somebody else's sign-up may have taken it.
    let world = World::new();
    let alice = Stranger::new(&world, "alice");
    reserve(&world, SIGNING, &alice.did);
    let rows_before = rows(&world, 0, "d/s/");
    let body = format!(r#"{{"handle":"alice.pds.test","email":"a@example.com","did":"{}"}}"#, alice.did);
    let ask = Ask::post("com.atproto.server.createAccount", &body).bearer(&alice.token("com.atproto.server.createAccount"));
    let mut job = ask.job();
    let mut count = 0;
    let reply = loop {
        match job.run(&world.server, Reads::Cached) {
            server::Step::Fetch(question) => {
                let answer = crate::accounts::steps::answer(&world, &question);
                job.fetched(question, answer);
                count += 1;
                // After the last answer the handler looks at the rows, and before its batch somebody takes the key.
                let (store, key) = (world.server.clone(), rows_before[0].0.clone());
                world.server.store.standin_after_view(1, Box::new(move || {
                    let mut batch = crate::hose::batch();
                    batch.meta.push((0, key.into_bytes(), None));
                    assert!(store.store.submit(batch).is_ok());
                }));
            }
            server::Step::Commit(_, response) | server::Step::Answer(response) => break crate::world::reply(response),
            _ => panic!("it needs something else"),
        }
    };
    assert!(count > 0);
    let keys = keys_of(&world, reply);
    let old = SecretKey::from_bytes(Curve::K256, rows_before[0].1[1..].try_into().unwrap()).unwrap();
    assert_ne!(keys[0], old.public().to_did_key(), "the account has a key that somebody else took");
}
