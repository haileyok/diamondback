//! Repositories as others read them: heads, CAR files, and lists.

use crate::hose::batch;
use crate::world::{Ask, Reply, World, dig, now_ms, reply};
use cbor::{Cid, Value};
use curve::{Curve, SecretKey};
use http::{Body, Next, Response, Waker};
use json::Json;
use mst::{Tree, Walk};
use repo::Write;
use server::Step;
use std::collections::{BTreeMap, HashSet};
use store::{Head, Reads, View};
use syntax::{Did, Tid};

/// An account, as its owner and as the store have it.
pub struct Owner {
    pub did: String,
    pub number: u32,
    pub token: String,
}

impl Owner {
    pub fn new(world: &World, name: &str) -> Owner {
        let made = world.account(name);
        let did = made.at("did");
        Owner { number: world.server.store.account(&did).unwrap(), did, token: made.at("accessJwt") }
    }

    pub fn view(&self, world: &World) -> View {
        world.server.store.view(self.number, Reads::Wait).unwrap()
    }

    pub fn head(&self, world: &World) -> Head {
        self.view(world).head().unwrap()
    }

    /// Commits the writes, and gives the commit's rev.
    pub fn commit(&self, world: &World, writes: Vec<Write>) -> Tid {
        let view = self.view(world);
        let head = view.head();
        let key = SecretKey::from_bytes(Curve::K256, &[9; 32]).unwrap();
        let rev = match head {
            Some(head) => world.server.next_rev(head.rev).unwrap_or_else(|_| panic!("no later rev")),
            None => world.server.next_tid(),
        };
        let did = Did::parse(&self.did).unwrap();
        let applied = repo::apply(self.number, &did, head.as_ref(), &view.blocks(), writes, &key, rev)
            .unwrap_or_else(|_| panic!("it can't be applied"));
        let mut batch = batch();
        batch.commits.push(applied.commit);
        world.server.store.submit(batch).unwrap();
        rev
    }

    pub fn put(&self, world: &World, key: &str, text: &str) -> Tid {
        let write = Write::Create { key: key.as_bytes().to_vec(), record: record(text) };
        self.commit(world, vec![write])
    }

    pub fn meta(&self, world: &World, key: &[u8], value: Option<Vec<u8>>) {
        let mut batch = batch();
        batch.meta.push((self.number, key.to_vec(), value));
        world.server.store.submit(batch).unwrap();
    }

    /// Changes one member of the account's own row.
    pub fn set(&self, world: &World, name: &str, value: Option<Value>) {
        let row = self.view(world).meta(b"a/").unwrap().unwrap();
        let Ok(Value::Map(mut members)) = cbor::decode(&row, &cbor::Limits::RECORD) else { panic!("not a row") };
        members.retain(|member| member.0 != name);
        members.extend(value.map(|value| (name.to_string(), value)));
        let mut row = Vec::new();
        cbor::encode(&cbor::map(members).unwrap(), &mut row);
        self.meta(world, b"a/", Some(row));
    }

    pub fn take_down(&self, world: &World) {
        self.set(world, "takedown", Some(Value::Text("why".into())));
    }

    pub fn deactivate(&self, world: &World) {
        self.set(world, "deactivated", Some(Value::Int(1_700_000_000_000)));
    }

    pub fn delete(&self, world: &World) {
        let mut batch = batch();
        batch.deletions.push(self.number);
        world.server.store.submit(batch).unwrap();
    }

    pub fn get(&self, world: &World, method: &str) -> Reply {
        world.ask(&self.asks(method))
    }

    /// A request with its DID and nothing else.
    pub fn asks(&self, method: &str) -> Ask {
        Ask::get(&format!("com.atproto.sync.{method}"), &format!("did={}", self.did))
    }
}

pub fn record(text: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    let members = vec![("$type".into(), Value::Text("test.a.record".into())), ("text".into(), Value::Text(text.into()))];
    cbor::encode(&cbor::map(members).unwrap(), &mut bytes);
    bytes
}

/// An account without a repository, which only a broken import could leave.
fn without_repo(world: &World) -> Owner {
    let whole = Owner::new(world, "whole");
    let row = whole.view(world).meta(b"a/").unwrap().unwrap();
    let number = world.server.store.reserve_account();
    let did = "did:web:empty.example".to_string();
    let mut batch = batch();
    batch.accounts.push((number, did.clone()));
    batch.meta.push((number, b"a/".to_vec(), Some(row)));
    world.server.store.submit(batch).unwrap();
    Owner { did, number, token: String::new() }
}

#[test]
fn the_head_is_that_of_the_last_commit() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let bob = Owner::new(&world, "bob");
    for text in ["", "one", "two"] {
        if !text.is_empty() {
            alice.put(&world, &format!("test.a.record/{text}"), text);
        }
        for owner in [&alice, &bob] {
            let head = owner.head(&world);
            let (cid, rev) = (head.commit.to_text(), head.rev.to_text());
            // Whether what it needs is at hand or not
            for is_cold in [false, true] {
                if is_cold {
                    world.server.store.standin_cold(owner.number);
                }
                let latest = owner.get(&world, "getLatestCommit").ok();
                assert_eq!(latest.text(), format!(r#"{{"cid":"{cid}","rev":"{rev}"}}"#));
                assert_eq!(latest.headers.get("content-type"), Some("application/json; charset=utf-8"));
                assert_eq!(owner.get(&world, "getHead").ok().text(), format!(r#"{{"root":"{cid}"}}"#));
                let status = owner.get(&world, "getRepoStatus").ok();
                assert_eq!(status.text(), format!(r#"{{"did":"{}","active":true,"rev":"{rev}"}}"#, owner.did));
            }
        }
    }
    assert!(alice.head(&world).commit != bob.head(&world).commit);
}

/// Each of the methods about one repository, with parameters that do for every one of them. `head` is its commit.
fn about_one(did: &str, head: &str) -> Vec<Ask> {
    let ask = |method: &str, more: &str| Ask::get(&format!("com.atproto.sync.{method}"), &format!("did={did}{more}"));
    vec![
        ask("getHead", ""),
        ask("getLatestCommit", ""),
        ask("getRepo", ""),
        ask("getCheckout", ""),
        ask("getRecord", "&collection=test.a.record&rkey=none"),
        ask("getBlocks", &format!("&cids={head}")),
        ask("listBlobs", ""),
    ]
}

#[test]
fn whose_repository_may_be_read() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let bob = Owner::new(&world, "bob");
    let nobody = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
    for ask in about_one(nobody, &alice.head(&world).commit.to_text()) {
        for ask in [ask.clone(), ask.clone().admin(), ask.bearer(&bob.token)] {
            world.ask(&ask).is(400, "RepoNotFound", &format!("Could not find repo for DID: {nobody}"));
        }
    }
    let (head, bobs) = (alice.head(&world).commit.to_text(), bob.head(&world).commit.to_text());
    let refused = |name: &str, how: &str| {
        for ask in about_one(&alice.did, &head) {
            for ask in [ask.clone(), ask.bearer(&bob.token)] {
                world.ask(&ask).is(400, name, &format!("Repo has been {how}: {}", alice.did));
            }
        }
        for ask in about_one(&bob.did, &bobs) {
            assert_eq!(world.ask(&ask).status, 200, "{}", ask.nsid);
        }
    };
    let allowed = |who: &dyn Fn(Ask) -> Ask| {
        for ask in about_one(&alice.did, &head) {
            let reply = world.ask(&who(ask.clone()));
            assert_eq!(reply.status, 200, "{}: {}", ask.nsid, reply.text());
        }
    };
    let status = |status: &str| {
        let reply = alice.get(&world, "getRepoStatus").ok();
        assert_eq!(reply.text(), format!(r#"{{"did":"{}","active":false,"status":"{status}"}}"#, alice.did));
    };
    alice.deactivate(&world);
    refused("RepoDeactivated", "deactivated");
    allowed(&|ask| ask.admin());
    allowed(&|ask| ask.bearer(&alice.token));
    status("deactivated");
    // Both at once: the takedown says it.
    alice.take_down(&world);
    refused("RepoTakendown", "takendown");
    allowed(&|ask| ask.admin());
    status("takendown");

    alice.delete(&world);
    let message = format!("Could not find repo for DID: {}", alice.did);
    for ask in about_one(&alice.did, &head) {
        world.ask(&ask).is(400, "RepoNotFound", &message);
    }
    alice.get(&world, "getRepoStatus").is(400, "RepoNotFound", &message);
}

#[test]
fn an_account_without_a_repository_has_no_head() {
    let world = World::new();
    let empty = without_repo(&world);
    let message = format!("Could not find root for DID: {}", empty.did);
    empty.get(&world, "getHead").is(400, "HeadNotFound", &message);
    empty.get(&world, "getLatestCommit").is(400, "RepoNotFound", &message);
    let status = empty.get(&world, "getRepoStatus").ok();
    assert_eq!(status.text(), format!(r#"{{"did":"{}","active":true}}"#, empty.did));
    let message = format!("Could not find repo for DID: {}", empty.did);
    empty.get(&world, "getRepo").is(400, "InvalidRequest", &message);
    empty.get(&world, "getCheckout").is(400, "InvalidRequest", &message);
    let mut ask = empty.asks("getRecord");
    ask.query.extend([("collection".into(), "test.a.record".into()), ("rkey".into(), "a".into())]);
    world.ask(&ask).is(400, "InvalidRequest", &message);
}

// ---- CAR files

/// A CAR file's blocks by CID. Reading checks each one's.
pub struct Car {
    roots: Vec<Cid>,
    pub blocks: BTreeMap<[u8; 36], Vec<u8>>,
    /// Of the blocks, as they came
    order: Vec<Cid>,
}

impl Car {
    #[track_caller]
    fn read(bytes: &[u8]) -> Car {
        let Ok(mut reader) = car::Reader::new(bytes) else { panic!("no header") };
        let mut car = Car { roots: reader.roots().to_vec(), blocks: BTreeMap::new(), order: Vec::new() };
        loop {
            match reader.next() {
                Ok(Some((cid, content))) => {
                    assert!(cid == Cid::of(cid.codec, content));
                    assert!(car.blocks.insert(cid.to_bytes(), content.to_vec()).is_none(), "a block came twice");
                    car.order.push(cid);
                }
                Ok(None) => return car,
                Err(_) => panic!("a broken block"),
            }
        }
    }

    #[track_caller]
    pub fn of(reply: Reply) -> Car {
        let reply = reply.ok();
        assert_eq!(reply.headers.get("content-type"), Some("application/vnd.ipld.car"));
        assert_eq!(reply.headers.get("cache-control"), Some("private, no-transform"));
        Car::read(&reply.body)
    }

    /// The tree's root, from the only commit
    #[track_caller]
    fn data(&self) -> Cid {
        let [root] = self.roots[..] else { panic!("{} roots", self.roots.len()) };
        assert!(self.order[0] == root);
        let commit = cbor::decode(&self.blocks[&root.to_bytes()], &cbor::Limits::RECORD).unwrap_or_else(|_| panic!("no commit"));
        let Some(Value::Link(data)) = commit.get("data") else { panic!("no data") };
        *data
    }

    /// Everything that can be reached from the root, by the records' keys. All of it has to be here, and nothing else.
    #[track_caller]
    pub fn records(&self) -> BTreeMap<Vec<u8>, Vec<u8>> {
        let mut found = BTreeMap::new();
        let mut used = 1;
        let mut values = HashSet::new();
        let mut walk = Walk::strict(self.data());
        while let Some(step) = walk.next(self).unwrap_or_else(|_| panic!("a broken tree")) {
            match step {
                mst::Step::Node { .. } => used += 1,
                mst::Step::Record { key, value } => {
                    if values.insert(value.to_bytes()) {
                        used += 1;
                    }
                    found.insert(key, self.blocks[&value.to_bytes()].clone());
                }
            }
        }
        assert_eq!(used, self.blocks.len());
        found
    }
}

impl mst::Blocks for Car {
    fn get(&self, cid: &Cid) -> Result<Vec<u8>, mst::BlockError> {
        self.blocks.get(&cid.to_bytes()).cloned().ok_or(mst::BlockError::Missing)
    }
}

/// The answer before anybody reads its body, and whether the run that made it could wait for the disk.
pub fn raw(world: &World, ask: &Ask) -> (Response, Reads) {
    let mut job = ask.job();
    let mut reads = Reads::Cached;
    loop {
        match job.run(&world.server, reads) {
            Step::Answer(response) => return (response, reads),
            Step::Cold if reads == Reads::Cached => reads = Reads::Wait,
            _ => panic!("it needs something"),
        }
    }
}

fn is_stream(response: &Response) -> bool {
    matches!(response.body, Body::Stream(_))
}

fn with(ask: Ask, name: &str, value: &str) -> Ask {
    let mut ask = ask;
    ask.query.push((name.to_string(), value.to_string()));
    ask
}

fn key(i: usize) -> String {
    format!("test.a.record/{i:05}")
}

fn puts(range: std::ops::Range<usize>, size: usize) -> Vec<Write> {
    let text = |i: usize| format!("{i} {}", "x".repeat(size));
    range.map(|i| Write::Create { key: key(i).into_bytes(), record: record(&text(i)) }).collect()
}

/// What the store says is in the repository.
fn stored(world: &World, owner: &Owner) -> BTreeMap<Vec<u8>, Vec<u8>> {
    let all = owner.view(world).list(b"", None, usize::MAX, usize::MAX, false).unwrap().records;
    all.into_iter().map(|(key, record)| (key, record.bytes)).collect()
}

#[test]
fn an_export_has_the_whole_repository_and_nothing_else() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let bob = Owner::new(&world, "bob");
    bob.commit(&world, puts(0..5, 1));
    // An empty one, then one that has a history, with a record that is there twice.
    for step in 0..4 {
        match step {
            0 => (),
            1 => drop(alice.commit(&world, puts(0..200, 10))),
            2 => {
                let mut writes: Vec<Write> = (0..150).map(|i| Write::Delete { key: key(i * 200 / 150).into_bytes() }).collect();
                writes.push(Write::Create { key: b"test.a.other/a".to_vec(), record: record("twice") });
                writes.push(Write::Create { key: b"test.a.other/b".to_vec(), record: record("twice") });
                alice.commit(&world, writes);
            }
            _ => drop(alice.commit(&world, vec![Write::Delete { key: b"test.a.other/b".to_vec() }])),
        }
        for method in ["getRepo", "getCheckout"] {
            for is_cold in [false, true] {
                if is_cold {
                    world.server.store.standin_cold(alice.number);
                }
                let car = Car::of(alice.get(&world, method));
                assert!(car.roots == [alice.head(&world).commit]);
                assert!(car.records() == stored(&world, &alice));
            }
        }
    }
    assert_eq!(Car::of(bob.get(&world, "getRepo")).records().len(), 5);
}

#[test]
fn a_large_export_is_made_while_it_is_read() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    alice.commit(&world, puts(0..1500, 1000));
    let ask = alice.asks("getRepo");
    let whole = stored(&world, &alice);
    let mut bytes = Vec::new();
    for is_cold in [false, true] {
        if is_cold {
            world.server.store.standin_cold_exports();
        }
        let (response, _) = raw(&world, &ask);
        assert!(is_stream(&response));
        assert_eq!(response.headers.get("content-length"), None);
        // What happens meanwhile is none of its business.
        alice.commit(&world, vec![Write::Delete { key: key(7).into_bytes() }]);
        let reply = reply(response);
        bytes.push(reply.body.clone());
        let car = Car::of(reply);
        assert!(car.records() == whole);
        alice.commit(&world, puts(7..8, 1000));
    }
    assert_ne!(bytes[0], bytes[1]);
    // It goes on when its account is deleted too, if it has started.
    let (response, _) = raw(&world, &ask);
    alice.delete(&world);
    assert!(Car::of(reply(response)).records() == whole);
}

/// The client has to notice that it doesn't have all of it.
#[test]
fn an_export_that_the_disk_ends_breaks_off() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    alice.commit(&world, puts(0..1500, 1000));
    let (response, _) = raw(&world, &alice.asks("getRepo"));
    let Body::Stream(mut source) = response.body else { panic!("it is no stream") };
    source.start(Waker::standin());
    assert!(matches!(source.next(1), Next::Data(_)));
    world.server.store.standin_fail(true);
    // A piece may have been read already.
    let mut next = source.next(1);
    while let Next::Data(_) = next {
        next = source.next(1);
    }
    assert!(matches!(next, Next::Fail));
    world.ask(&alice.asks("getRepo")).is(500, "InternalServerError", "Internal Server Error");
}

/// Asks for pieces the way http does, and counts them.
#[test]
fn a_large_export_has_one_piece_in_memory_at_a_time() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    alice.commit(&world, puts(0..1500, 1000));
    world.server.store.standin_cold_exports();
    let (response, _) = raw(&world, &alice.asks("getRepo"));
    let Body::Stream(mut source) = response.body else { panic!("it is no stream") };
    let waker = Waker::standin();
    source.start(waker.clone());
    let (mut pieces, mut waits) = (0, 0);
    let mut bytes = Vec::new();
    // What the store keeps for the export: with the stand-in, the CIDs of the blocks that are still to come
    let mut left = usize::MAX;
    loop {
        let before = source.held();
        // Less than a piece should have, and at times more
        match source.next(if pieces % 3 == 0 { 1 << 30 } else { 1 }) {
            Next::Data(piece) => {
                let now = source.held();
                assert!(now % 36 == 0 && now < left);
                if pieces == 0 {
                    assert!(before == piece.len() + now && now > 1000 * 36);
                }
                left = now;
                assert!(piece.len() < 300 * 1024, "{}", piece.len());
                assert!(piece.len() >= 32 * 1024 || bytes.len() > 1_500_000);
                pieces += 1;
                bytes.extend_from_slice(&piece);
            }
            Next::Wait => {
                waits += 1;
                // About what is being read, and what went along to the disk thread
                assert_eq!(source.held(), left + if pieces % 3 == 0 { 256 * 1024 } else { 32 * 1024 });
                assert!(waker.standin_wait(5000));
                assert!(!waker.standin_wait(0));
            }
            Next::End => break,
            Next::Fail => panic!("it failed"),
        }
    }
    assert!(matches!(source.next(1000), Next::End));
    assert_eq!((left, source.held()), (0, 0));
    assert!(pieces >= 6 && waits >= 3, "{pieces} {waits}");
    assert_eq!(Car::read(&bytes).records().len(), 1500);
}

#[test]
fn only_so_many_streams_are_open() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let bob = Owner::new(&world, "bob");
    alice.commit(&world, puts(0..400, 1000));
    world.server.store.standin_cold_exports();
    let mut open = Vec::new();
    let from = |ip: &str| Ask { ip: ip.to_string(), ..alice.asks("getRepo") };
    loop {
        let (response, _) = raw(&world, &from(&format!("192.0.2.{}", open.len() / 16)));
        if !is_stream(&response) {
            let refused = reply(response);
            refused.is(503, "NotEnoughResources", "Not Enough Resources");
            assert_eq!(refused.headers.get("retry-after"), Some("1"));
            break;
        }
        open.push(response);
    }
    assert_eq!(open.len(), 256);
    // Small ones are no streams.
    bob.get(&world, "getRepo").ok();
    // Some are read, and others are dropped unread or in the middle.
    drop(open.pop());
    let Some(Response { body: Body::Stream(mut source), .. }) = open.pop() else { panic!("no stream") };
    source.start(Waker::standin());
    while !matches!(source.next(1000), Next::Wait) {}
    drop(source);
    reply(open.pop().unwrap());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut again = Vec::new();
    while again.len() < 3 {
        let (response, _) = raw(&world, &from(&format!("198.51.100.{}", again.len())));
        if is_stream(&response) {
            again.push(response);
        }
        assert!(std::time::Instant::now() < deadline);
    }
    let (response, _) = raw(&world, &from("203.0.113.1"));
    assert_eq!(response.status, 503);
}

#[test]
fn one_client_leaves_streams_for_others() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    alice.commit(&world, puts(0..400, 1000));
    let blocks = Car::of(alice.get(&world, "getRepo")).order;
    let some = blocks[..100].iter().fold(alice.asks("getBlocks"), |ask, cid| with(ask, "cids", &cid.to_text()));
    let large = alice.asks("getRepo");
    // An IPv6 network is one client.
    let from = |ask: &Ask, i: usize| raw(&world, &Ask { ip: format!("2001:db8:1:2::{i}"), ..ask.clone() }).0;
    let mut open: Vec<Response> = (0..16).map(|i| from(&large, i)).collect();
    assert!(open.iter().all(is_stream));
    let refused = reply(from(&large, 17));
    refused.is(503, "NotEnoughResources", "Not Enough Resources");
    from(&large, 17);
    let line = world.server.refusals.line(std::time::Instant::now(), true).unwrap();
    assert!(line.ends_with(": 1 (no place among the exports)"), "{line}");
    for ip in ["2001:db8:1:3::1", "192.0.2.1"] {
        let response = raw(&world, &Ask { ip: ip.to_string(), ..large.clone() }).0;
        assert!(is_stream(&response));
        assert!(Car::of(reply(response)).order == blocks);
    }
    // What needs no stream still comes, and one that ends makes room.
    assert_eq!(reply(from(&some, 1)).status, 200);
    open.pop();
    assert!(is_stream(&from(&large, 17)));
}

#[test]
fn an_export_since_a_rev_has_what_came_after_it() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let first = alice.head(&world).rev;
    let mut states = vec![(first, Car::of(alice.get(&world, "getRepo")))];
    for step in 0..6 {
        let mut writes = puts(step * 50..(step + 1) * 50, 10);
        if step > 0 {
            writes.push(Write::Delete { key: key(step * 50 - 1).into_bytes() });
        }
        let rev = alice.commit(&world, writes);
        states.push((rev, Car::of(alice.get(&world, "getRepo"))));
    }
    let (last, whole) = states.pop().unwrap();
    for (rev, before) in &states {
        let since = Car::of(world.ask(&with(alice.asks("getRepo"), "since", &rev.to_text())));
        assert!(since.roots == whole.roots);
        for (cid, bytes) in &whole.blocks {
            assert!(since.blocks.get(cid) == Some(bytes) || before.blocks.contains_key(cid));
        }
        for cid in since.blocks.keys() {
            assert!(whole.blocks.contains_key(cid) && !before.blocks.contains_key(cid));
        }
    }
    // Nothing came after the last one but its commit, which every CAR has.
    let none = Car::of(world.ask(&with(alice.asks("getRepo"), "since", &last.to_text())));
    assert_eq!(none.blocks.len(), 1);
    // getCheckout has no such parameter.
    let checkout = Car::of(world.ask(&with(alice.asks("getCheckout"), "since", &last.to_text())));
    assert!(checkout.blocks == whole.blocks);
    let bad = world.ask(&with(alice.asks("getRepo"), "since", "yesterday"));
    assert_eq!((bad.status, bad.at("error").as_str()), (400, "InvalidRequest"));
}

#[test]
fn a_record_comes_with_its_proof() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let ask = |rkey: &str| with(with(alice.asks("getRecord"), "collection", "test.a.record"), "rkey", rkey);
    // In an empty repository there is the proof that it is empty.
    let car = Car::of(world.ask(&ask("a")));
    assert_eq!(car.records().len(), 0);

    alice.commit(&world, puts(0..500, 10));
    let head = alice.head(&world);
    let stored = stored(&world, &alice);
    let mut longest = 0;
    for i in 0..500 {
        if i % 50 == 0 {
            world.server.store.standin_cold(alice.number);
        }
        let car = Car::of(world.ask(&ask(&format!("{i:05}"))));
        assert!(car.roots == [head.commit] && car.data() == head.data);
        let key = key(i).into_bytes();
        // The tree can be read as far as this key with nothing but what came.
        let value = Tree::open(car.data()).get(&car, &key).unwrap_or_else(|_| panic!("no proof")).unwrap();
        assert!(car.blocks[&value.to_bytes()] == stored[&key]);
        longest = longest.max(car.blocks.len());
        // The commit first, and nothing that isn't needed: each node names the next block, and the last one the record.
        let mut path = Vec::new();
        Tree::open(head.data).proof(&alice.view(&world).blocks(), &key, &mut path).unwrap_or_else(|_| panic!("no path"));
        assert_eq!(car.blocks.len(), path.len() + 2);
    }
    assert!((4..=20).contains(&longest), "{longest}");
    for rkey in ["none", "00000a", "~"] {
        let car = Car::of(world.ask(&ask(rkey)));
        let key = format!("test.a.record/{rkey}").into_bytes();
        assert!(Tree::open(car.data()).get(&car, &key).unwrap_or_else(|_| panic!("no proof")).is_none());
        assert!(!car.blocks.values().any(|block| stored.values().any(|record| record == block)));
    }
    let bad = world.ask(&ask("a b"));
    assert_eq!((bad.status, bad.at("error").as_str()), (400, "InvalidRequest"));
}

/// Whoever writes a repository can choose keys for one large node on each layer, all on the path to one record.
#[test]
fn a_proof_with_large_nodes_comes_one_by_one() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let mut nodes: Vec<Vec<String>> = vec![Vec::new(); 4];
    let mut i = 0;
    while nodes.iter().any(|keys| keys.len() < 400) {
        for layer in 0..4 {
            // The upper layers' keys come first, so each node's last child is the next one.
            let key = format!("test.a.record/{}{i:07}{}", 9 - layer, "x".repeat(400));
            if nodes[layer].len() < 400 && mst::layer_of(key.as_bytes()) as usize == layer {
                nodes[layer].push(key);
            }
        }
        i += 1;
    }
    // Lowest first, since a commit names all nodes that it changes.
    for keys in &nodes {
        let write = |key: &String| Write::Create { key: key.as_bytes().to_vec(), record: record("small") };
        alice.commit(&world, keys.iter().map(write).collect());
    }
    let head = alice.head(&world);
    let last = nodes[0].last().unwrap();
    for (key, is_there) in [(last.clone(), true), (format!("{last}x"), false)] {
        let rkey = key.strip_prefix("test.a.record/").unwrap();
        let ask = with(with(alice.asks("getRecord"), "collection", "test.a.record"), "rkey", rkey);
        let before = world.server.store.standin_read_at_once();
        let (response, reads) = raw(&world, &ask);
        assert!(reads == Reads::Wait, "an event loop answered it");
        // Two of the four nodes are more than a loop may read.
        let on_the_loop = world.server.store.standin_read_at_once() - before;
        assert!((250_000..450_000).contains(&on_the_loop), "{on_the_loop}");
        let Body::Stream(mut source) = response.body else { panic!("all of it is in memory") };
        let waker = Waker::standin();
        source.start(waker.clone());
        let mut bytes = Vec::new();
        loop {
            match source.next(1 << 30) {
                Next::Data(piece) => {
                    assert!(piece.len() < 250_000, "{}", piece.len());
                    bytes.extend_from_slice(&piece);
                }
                Next::Wait => assert!(waker.standin_wait(5000)),
                Next::End => break,
                Next::Fail => panic!("it failed"),
            }
        }
        assert!(bytes.len() > 700_000, "{}", bytes.len());
        let car = Car::read(&bytes);
        assert!(car.roots == [head.commit] && car.data() == head.data);
        assert_eq!(car.blocks.len(), 1 + 4 + is_there as usize);
        let found = Tree::open(car.data()).get(&car, key.as_bytes()).unwrap_or_else(|_| panic!("no proof"));
        assert_eq!(found.is_some(), is_there);
        assert!(found.is_none_or(|cid| car.blocks[&cid.to_bytes()] == record("small")));
    }
}

/// An answer may start from what is in memory, and when a disk thread reads the rest of it, that is only on disk. The thread may wait, so the client has to
/// get all of it. Also for a proof of more than 256 KB.
#[test]
fn an_answer_goes_on_when_what_it_started_from_is_only_on_disk_by_then() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    alice.commit(&world, puts(0..5, 300_000));
    let head = alice.head(&world);
    let whole = stored(&world, &alice);
    let texts: Vec<String> = Car::of(alice.get(&world, "getRepo")).order.iter().map(|cid| cid.to_text()).collect();
    let proof = with(with(alice.asks("getRecord"), "collection", "test.a.record"), "rkey", "00003");
    let blocks = texts.iter().fold(alice.asks("getBlocks"), |ask, cid| with(ask, "cids", cid));
    for (ask, count) in [(proof, 1), (blocks, 5), (alice.asks("getRepo"), 5)] {
        let (response, _) = raw(&world, &ask);
        assert!(is_stream(&response), "{}", ask.nsid);
        world.server.store.standin_cold(alice.number);
        world.server.store.standin_cold_exports();
        let car = Car::of(reply(response));
        assert!(count == 5 || car.roots == [head.commit] && car.data() == head.data);
        let records: Vec<&Vec<u8>> = car.blocks.values().filter(|block| block.len() > 300_000).collect();
        assert!(records.len() == count && records.iter().all(|record| whole.values().any(|other| other == *record)));
        // Whoever waited has it in memory again.
        alice.view(&world);
    }
}

#[test]
fn blocks_come_by_their_cids() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let bob = Owner::new(&world, "bob");
    alice.commit(&world, puts(0..20, 10));
    let whole = Car::of(alice.get(&world, "getRepo"));
    let ask = |cids: &[String]| cids.iter().fold(alice.asks("getBlocks"), |ask, cid| with(ask, "cids", cid));
    let texts: Vec<String> = whole.order.iter().map(|cid| cid.to_text()).collect();
    for is_cold in [false, true] {
        if is_cold {
            world.server.store.standin_cold(alice.number);
        }
        let car = Car::of(world.ask(&ask(&texts)));
        assert!(car.roots.is_empty());
        assert!(car.order == whole.order && car.blocks == whole.blocks);
        // Twice the same is one block.
        let twice = [texts[3].clone(), texts[1].clone(), texts[3].clone()];
        assert!(Car::of(world.ask(&ask(&twice))).order == [whole.order[3], whole.order[1]]);
    }
    // One that isn't there, one of somebody else, one that was there, and one that no repository could have
    let nowhere = Cid::of(cbor::Codec::DagCbor, b"nothing").to_text();
    let bobs = bob.head(&world).commit.to_text();
    let old = alice.head(&world).commit.to_text();
    alice.put(&world, "test.a.record/new", "new");
    let foreign = "QmdfTbBqBPQ7VNxZEYEj14VmRuZBkqFbiwReogJgS1zR1n".to_string();
    let asked = [nowhere.clone(), texts[2].clone(), foreign.clone(), bobs.clone(), nowhere.clone(), old.clone()];
    let message = format!("Could not find cids: {nowhere},{foreign},{bobs},{old}");
    world.ask(&ask(&asked)).is(400, "InvalidRequest", &message);
    let none = alice.get(&world, "getBlocks");
    assert_eq!((none.status, none.at("error").as_str()), (400, "InvalidRequest"));
    let bad = world.ask(&ask(&["bogus".to_string()]));
    assert_eq!((bad.status, bad.at("error").as_str()), (400, "InvalidRequest"));
}

#[test]
fn many_large_blocks_come_one_by_one() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    alice.commit(&world, puts(0..30, 50_000));
    let whole = Car::of(alice.get(&world, "getRepo"));
    let ask = whole.order.iter().fold(alice.asks("getBlocks"), |ask, cid| with(ask, "cids", &cid.to_text()));
    let (response, reads) = raw(&world, &ask);
    assert!(is_stream(&response) && reads == Reads::Wait);
    // Behind the first piece it keeps the CIDs that are still to come.
    let Body::Stream(mut source) = raw(&world, &ask).0.body else { panic!("it is no stream") };
    source.start(Waker::standin());
    let before = source.held();
    let Next::Data(piece) = source.next(1000) else { panic!("no first piece") };
    let left = whole.order.len() - Car::read(&piece).order.len();
    assert!(left > 20 && source.held() >= left * size_of::<Cid>());
    assert_eq!(before, piece.len() + source.held());
    // It has them as they were.
    alice.delete(&world);
    let car = Car::of(reply(response));
    assert!(car.order == whole.order && car.blocks == whole.blocks);
}

#[test]
fn only_so_many_blocks_come_at_once() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    alice.commit(&world, puts(0..150, 10));
    let whole = Car::of(alice.get(&world, "getRepo"));
    let ask = |cids: &[Cid]| cids.iter().fold(alice.asks("getBlocks"), |ask, cid| with(ask, "cids", &cid.to_text()));
    let most = &whole.order[..100];
    assert!(Car::of(world.ask(&ask(most))).order == most);
    // One that comes twice counts once.
    assert!(Car::of(world.ask(&ask(&[most, most].concat()))).order == most);
    world.ask(&ask(&whole.order[..101])).is(400, "InvalidRequest", "at most 100 cids per request");
}

#[test]
fn a_missing_block_is_found_before_the_answer_starts() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    alice.commit(&world, puts(0..30, 50_000));
    let whole = Car::of(alice.get(&world, "getRepo"));
    let nowhere = Cid::of(cbor::Codec::DagCbor, b"nothing").to_text();
    let ask = whole.order.iter().fold(alice.asks("getBlocks"), |ask, cid| with(ask, "cids", &cid.to_text()));
    world.ask(&with(ask, "cids", &nowhere)).is(400, "InvalidRequest", &format!("Could not find cids: {nowhere}"));
}

// ---- Lists

/// Numbers that look random, and are the same in every run.
struct Chance(u64);

impl Chance {
    fn below(&mut self, most: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) % most
    }
}

/// The texts of a list, and the cursor.
fn page(reply: &Reply, list: &str, member: &str) -> (Vec<String>, Option<String>) {
    let json = reply.json();
    let Some(Json::Array(items)) = json.get(list) else { panic!("no list in {}", reply.text()) };
    let texts = items.iter().map(|item| match dig(item, member) {
        Some(Json::Text(text)) => text,
        _ => panic!("no text"),
    });
    let cursor = match json.get("cursor") {
        Some(Json::Text(text)) => Some(text.clone()),
        None => None,
        _ => panic!("a strange cursor"),
    };
    (texts.collect(), cursor)
}

/// All pages of a list, each of at most `limit`.
fn pages(world: &World, ask: &Ask, limit: usize, list: &str, member: &str) -> Vec<String> {
    let mut all = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..10_000 {
        let mut ask = with(ask.clone(), "limit", &limit.to_string());
        if let Some(cursor) = &cursor {
            ask = with(ask, "cursor", cursor);
        }
        let (some, next) = page(&world.ask(&ask).ok(), list, member);
        assert!(some.len() <= limit);
        all.extend(some);
        match next {
            Some(next) => assert!(cursor.replace(next.clone()) != Some(next), "a cursor came twice"),
            None => return all,
        }
    }
    panic!("it never ends")
}

/// Uses of blobs, all in one batch: the blob, the record's name, and the rev.
fn uses(world: &World, owner: &Owner, uses: &[(String, String, Tid)]) {
    let mut batch = batch();
    for (cid, record, rev) in uses {
        let key = format!("x/{cid}\0{record}").into_bytes();
        batch.meta.push((owner.number, key, Some(rev.to_text().into_bytes())));
    }
    world.server.store.submit(batch).unwrap();
}

fn blob_name(i: u64) -> String {
    crate::blobs::cid_of(&i.to_be_bytes()).to_text()
}

#[test]
fn blobs_are_listed_once_and_in_order() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let ask = alice.asks("listBlobs");
    assert_eq!(world.ask(&ask).ok().text(), r#"{"cids":[]}"#);
    let mut chance = Chance(1);
    let base = alice.head(&world).rev.as_u64();
    // When each blob was last named
    let mut last: BTreeMap<String, u64> = BTreeMap::new();
    let mut rows = Vec::new();
    for i in 0..60 {
        for j in 0..=chance.below(4) * chance.below(30) {
            let rev = base + chance.below(50);
            let known = last.entry(blob_name(i)).or_insert(rev);
            *known = rev.max(*known);
            rows.push((blob_name(i), format!("test.a.record/{j}"), Tid::from_u64(rev)));
        }
    }
    uses(&world, &alice, &rows);
    let all: Vec<String> = last.keys().cloned().collect();
    for limit in 1..=61 {
        if limit % 10 == 0 {
            world.server.store.standin_cold(alice.number);
        }
        assert_eq!(pages(&world, &ask, limit, "cids", ""), all, "{limit}");
    }
    // What was named after a rev, and not with it
    for since in 0..50 {
        let new: Vec<String> = last.iter().filter(|(_, rev)| **rev > base + since).map(|(cid, _)| cid.clone()).collect();
        let ask = with(ask.clone(), "since", &Tid::from_u64(base + since).to_text());
        for limit in [1, 7, 60] {
            assert_eq!(pages(&world, &ask, limit, "cids", ""), new, "{since}");
        }
    }
    // The cursor is a text, and needn't be one of ours.
    let after = |cursor: &str| page(&world.ask(&with(ask.clone(), "cursor", cursor)).ok(), "cids", "").0;
    assert_eq!(after(""), all);
    assert_eq!(after(&all[10]), all[11..]);
    assert_eq!(after(&all[10][..58]), all[10..]);
    assert_eq!(after(&format!("{}x", all[10])), all[11..]);
    assert_eq!(after(&format!("{}{}", all[10], "\0".repeat(3000))), all[11..]);
    assert_eq!(after("a"), all);
    assert!(after("c").is_empty());
    // The whole answer
    let two = world.ask(&with(ask.clone(), "limit", "2")).ok();
    assert_eq!(two.text(), format!(r#"{{"cursor":"{1}","cids":["{0}","{1}"]}}"#, all[0], all[1]));
}

#[test]
fn a_blob_with_many_uses_holds_nothing_up() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let rev = alice.head(&world).rev;
    let old = Tid::from_u64(rev.as_u64() - 10);
    let mut all: Vec<String> = (0..5).map(blob_name).collect();
    all.sort();
    let mut rows = Vec::new();
    for (i, cid) in all.iter().enumerate() {
        let count = if i == 1 || i == 3 { 9_000 } else { 1 };
        rows.extend((0..count).map(|j| (cid.clone(), format!("test.a.record/{j}"), old)));
    }
    // Only the last use of this one is new.
    rows.push((all[3].clone(), "test.b.record/z".into(), rev));
    uses(&world, &alice, &rows);
    let ask = alice.asks("listBlobs");
    // Without `since` one row of each is enough, and the event loop has the time for that.
    let (response, reads) = raw(&world, &ask);
    assert_eq!(page(&reply(response), "cids", ""), (all.clone(), all.last().cloned()));
    assert!(reads == Reads::Cached);
    let since = with(ask.clone(), "since", &old.to_text());
    let (response, reads) = raw(&world, &since);
    assert_eq!(page(&reply(response), "cids", "").0, [all[3].clone()]);
    assert!(reads == Reads::Wait);

    // There is an end to what one request reads: an empty page has a cursor, and one with far too many uses counts as new.
    let more: Vec<_> = (0..11_000).map(|j| (all[2].clone(), format!("test.a.record/{j}"), old)).collect();
    uses(&world, &alice, &more);
    assert_eq!(pages(&world, &since, 10, "cids", ""), [all[2].clone(), all[3].clone()]);
    let many: Vec<_> = (100..30_100).map(|i| (blob_name(i), "test.a.record/a".to_string(), old)).collect();
    let bob = Owner::new(&world, "bob");
    uses(&world, &bob, &many);
    // The only new one is behind what one request reads.
    let mut names: Vec<String> = many.into_iter().map(|(cid, _, _)| cid).collect();
    names.sort();
    uses(&world, &bob, &[(names[25_000].clone(), "test.a.record/b".to_string(), rev)]);
    let since = with(bob.asks("listBlobs"), "since", &old.to_text());
    let (first, cursor) = page(&world.ask(&since).ok(), "cids", "");
    assert!(first.is_empty());
    let read = names.iter().position(|name| Some(name) == cursor.as_ref()).unwrap();
    assert!((15_000..21_000).contains(&read), "{read}");
    assert_eq!(pages(&world, &since, 10, "cids", ""), [names[25_000].clone()]);
    assert_eq!(pages(&world, &bob.asks("listBlobs"), 999, "cids", "").len(), 30_000);
}

/// An account made at this time, and whether it has a repository.
fn made_at(world: &World, like: &Owner, created: u64, has_repo: bool) -> Owner {
    let row = like.view(world).meta(b"a/").unwrap().unwrap();
    let number = world.server.store.reserve_account();
    let did = format!("did:web:n{}-{number}.example", 999 - number % 7);
    let mut batch = batch();
    batch.accounts.push((number, did.clone()));
    batch.meta.push((number, b"a/".to_vec(), Some(row)));
    world.server.store.submit(batch).unwrap();
    let owner = Owner { did, number, token: String::new() };
    owner.set(world, "created", Some(Value::Int(created as i64)));
    if has_repo {
        owner.commit(world, Vec::new());
    }
    owner
}

const LIST_REPOS: &str = "com.atproto.sync.listRepos";

/// A server with nobody but these accounts, whose times are so many seconds apart.
fn made(world: &World, gaps: &[u64]) -> Vec<(u64, Owner)> {
    let first = Owner::new(world, "zoe");
    let mut time = 1_700_000_000_000;
    let mut made = Vec::new();
    for gap in gaps {
        time += gap * 1000;
        made.push((time, made_at(world, &first, time, true)));
    }
    first.delete(world);
    made
}

#[test]
fn repositories_are_listed_by_age() {
    let world = World::new();
    assert_eq!(world.ask(&Ask::get(LIST_REPOS, "")).ok().text(), r#"{"repos":[]}"#);
    let mut all = Vec::new();
    for name in ["alice", "bob", "carol", "dave", "erin", "frank"] {
        all.push(Owner::new(&world, name));
        // Accounts without a repository don't count.
        made_at(&world, &all[0], now_ms(), false);
    }
    all[1].deactivate(&world);
    all[2].take_down(&world);
    all[3].deactivate(&world);
    all[3].take_down(&world);
    let dids: Vec<String> = all.iter().map(|owner| owner.did.clone()).collect();
    for limit in 1..=8 {
        world.server.store.standin_cold(all[limit % 6].number);
        assert_eq!(pages(&world, &Ask::get(LIST_REPOS, ""), limit, "repos", "/did"), dids, "{limit}");
    }
    let reply = world.ask(&Ask::get(LIST_REPOS, "limit=4")).ok();
    let mut repos = Vec::new();
    for (i, state) in [r#"true"#, r#"false,"status":"deactivated""#, r#"false,"status":"takendown""#, r#"false,"status":"takendown""#]
        .iter()
        .enumerate()
    {
        let head = all[i].head(&world);
        let (cid, rev) = (head.commit.to_text(), head.rev.to_text());
        repos.push(format!(r#"{{"did":"{}","head":"{cid}","rev":"{rev}","active":{state}}}"#, all[i].did));
    }
    let row = all[3].view(&world).meta(b"a/").unwrap().unwrap();
    let row = cbor::decode(&row, &cbor::Limits::RECORD).unwrap_or_else(|_| panic!("no row"));
    let Some(Value::Int(created)) = row.get("created") else { panic!("no time") };
    let cursor = format!("{created}::{}", all[3].did);
    assert_eq!(reply.text(), format!(r#"{{"cursor":"{cursor}","repos":[{}]}}"#, repos.join(",")));
    // Behind the last one there is nothing, not even a cursor.
    let last = world.ask(&Ask::get(LIST_REPOS, "")).ok().at("cursor");
    assert_eq!(world.ask(&Ask::get(LIST_REPOS, &format!("cursor={last}"))).ok().text(), r#"{"repos":[]}"#);
}

/// Whoever has the server make accounts for DIDs of their own chooses how long those are.
#[test]
fn no_list_is_longer_than_a_client_may_hold() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let row = alice.view(&world).meta(b"a/").unwrap().unwrap();
    let mut dids = vec![alice.did.clone()];
    for i in 0..300 {
        let number = world.server.store.reserve_account();
        // As long as a DID can be
        let did = format!("did:web:{}{i:040}", "a".repeat(2000));
        let mut batch = batch();
        batch.accounts.push((number, did.clone()));
        batch.meta.push((number, b"a/".to_vec(), Some(row.clone())));
        world.server.store.submit(batch).unwrap();
        Owner { did: did.clone(), number, token: String::new() }.commit(&world, Vec::new());
        dids.push(did);
    }
    let ask = Ask::get(LIST_REPOS, "");
    let first = world.ask(&with(ask.clone(), "limit", "1000")).ok();
    assert!((200_000..270_000).contains(&first.body.len()), "{}", first.body.len());
    assert_eq!(pages(&world, &ask, 1000, "repos", "/did"), dids);

    let names: Vec<_> = (0..1500).map(|i| (blob_name(i), "test.a.record/a".to_string(), alice.head(&world).rev)).collect();
    uses(&world, &alice, &names);
    let first = world.ask(&with(alice.asks("listBlobs"), "limit", "1000")).ok();
    assert!((60_000..65_000).contains(&first.body.len()), "{}", first.body.len());
}

#[test]
fn long_lists_are_made_on_another_thread() {
    let world = World::new();
    Owner::new(&world, "alice");
    assert!(raw(&world, &Ask::get(LIST_REPOS, "limit=50")).1 == Reads::Cached);
    assert!(raw(&world, &Ask::get(LIST_REPOS, "")).1 == Reads::Wait);
}

#[test]
fn a_cursor_has_a_time_and_a_did() {
    let world = World::new();
    let all = made(&world, &[0, 1000, 1000]);
    for cursor in
        ["1", "abc", "::", "1::", "::did:web:a", "a::did:web:a", "1::a::b", "-::a", " ::a", "8640000000000001::a", "99999999999999999999999::a"]
    {
        let reply = world.ask(&with(Ask::get(LIST_REPOS, ""), "cursor", cursor));
        reply.is(400, "InvalidRequest", "Malformed cursor");
    }
    let after = |cursor: &str| page(&world.ask(&with(Ask::get(LIST_REPOS, ""), "cursor", cursor)).ok(), "repos", "/did").0;
    let dids: Vec<String> = all.iter().map(|(_, owner)| owner.did.clone()).collect();
    for cursor in ["", "0::a", "-5::a", "1x::a", " +7::a", "1.7e12::a"] {
        assert_eq!(after(cursor), dids, "{cursor}");
    }
    assert!(after("8640000000000000::a").is_empty());
    assert_eq!(after(&format!("{}abc::{}", all[1].0, dids[1])), dids[2..]);
    // The time counts and not the DID, if they don't belong together.
    assert_eq!(after(&format!("{}::{}", all[1].0 + 500_000, dids[0])), dids[2..]);
}

#[test]
fn a_list_goes_on_after_an_account_that_is_gone() {
    let world = World::new();
    let mut chance = Chance(7);
    // Some are made in the same second, and some with days between them.
    let gaps: Vec<u64> = (0..70).map(|_| [0, 1, 30, 100, 1000, 100_000][chance.below(6) as usize]).collect();
    let mut all = made(&world, &gaps);
    // Any time gives those after it, and at most what came two minutes before it.
    for _ in 0..500 {
        let (time, _) = all[chance.below(70) as usize];
        let time = time + chance.below(300_000) - 150_000;
        let ask = Ask::get(LIST_REPOS, &format!("cursor={time}::did:web:gone"));
        let (got, _) = page(&world.ask(&ask).ok(), "repos", "/did");
        let first = all.iter().position(|(made, _)| *made >= time - 120_000).unwrap_or(all.len());
        let dids: Vec<String> = all[first..].iter().map(|(_, owner)| owner.did.clone()).collect();
        assert_eq!(got, dids);
    }
    // Whoever is last on a page is deleted before the next.
    for limit in [1, 3, 10] {
        let mut seen = HashSet::new();
        let mut ask = Ask::get(LIST_REPOS, &format!("limit={limit}"));
        let mut deleted = 0;
        loop {
            let (dids, cursor) = page(&world.ask(&ask).ok(), "repos", "/did");
            let Some(cursor) = cursor else { break };
            seen.extend(dids.iter().cloned());
            if deleted < 10 {
                let at = all.iter().position(|(_, owner)| owner.did == *dids.last().unwrap()).unwrap();
                all.remove(at).1.delete(&world);
                deleted += 1;
            }
            ask = Ask::get(LIST_REPOS, &format!("limit={limit}&cursor={cursor}"));
        }
        assert!(all.iter().all(|(_, owner)| seen.contains(&owner.did)));
    }
}

#[test]
fn many_accounts_without_a_repository_dont_end_the_list() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    for _ in 0..2300 {
        made_at(&world, &alice, now_ms(), false);
    }
    let bob = Owner::new(&world, "bob");
    let ask = Ask::get(LIST_REPOS, "");
    for limit in [1, 2, 100, 1000] {
        assert_eq!(pages(&world, &ask, limit, "repos", "/did"), [alice.did.clone(), bob.did.clone()]);
    }
}
