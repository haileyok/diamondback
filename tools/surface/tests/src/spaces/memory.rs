//! How much memory one request about spaces takes. Each is made in a process of its own, whose largest size is looked at.

use super::{Person, members, person};
use crate::world::{Ask, World};
use cbor::Value;
use space::{MetaWriter, SpaceRef, SpaceWriter};
use syntax::{Did, Tid};

const STAR: &str = "application/vnd.dasl.star";
const MB: usize = 1 << 20;

/// The most that this process has had so far.
fn largest() -> usize {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|line| line.starts_with("VmHWM:")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse::<usize>().unwrap() * 1024
}

fn alice() -> (World, Person, SpaceRef) {
    let world = World::new();
    let alice = person(&world, "alice");
    let space = SpaceRef::parse(&format!("at:space/{}/com.example.forum/main", alice.did)).unwrap();
    (world, alice, space)
}

fn usual() -> Value {
    cbor::map(vec![("$type".to_string(), Value::Text("com.atproto.memberspace.policy".into()))]).unwrap()
}

/// A pair as it is, without a look at what it says.
fn pair(key: &str, value: &[u8], out: &mut Vec<u8>) {
    space::write_pair(key.as_bytes(), value, out);
}

/// Members of whom each has a list of 65,000 zeros: a byte of the file is a value of 32 bytes in memory.
fn full_of_zeros(length: usize) -> usize {
    let (world, alice, space) = alice();
    let mut zeros = Vec::new();
    cbor::encode(&cbor::map(vec![("x".to_string(), Value::Array(vec![Value::Int(0); 65_000]))]).unwrap(), &mut zeros);
    let mut file = Vec::with_capacity(length + zeros.len());
    MetaWriter::new(&space, &usual(), &mut file);
    let mut count = 0;
    while file.len() + zeros.len() + 100 < length {
        pair(&format!("com.atproto.memberspace.member/did:web:a{count:05}.zz"), &zeros, &mut file);
        count += 1;
    }
    file.push(0);
    let before = largest();
    let reply = world.ask(&Ask::upload("com.atproto.space.importSpaceMeta", STAR, &file).bearer(&alice.token));
    assert_eq!(reply.at("error"), "InvalidSpaceMeta", "{}", reply.text());
    largest() - before
}

/// The same in the policy, and in what the file says of itself
fn a_policy_of_zeros() -> usize {
    let (world, alice, space) = alice();
    let mut policy = Vec::new();
    cbor::write_map(2, &mut policy);
    cbor::write_text("x", &mut policy);
    cbor::write_array(1_000_000, &mut policy);
    policy.extend([0; 1_000_000]);
    cbor::write_text("$type", &mut policy);
    cbor::write_text("com.atproto.memberspace.policy", &mut policy);
    // What comes behind the usual one is thrown away.
    let (mut start, mut whole) = (Vec::new(), Vec::new());
    MetaWriter::new(&space, &usual(), &mut whole);
    pair("policy", &{
        let mut bytes = Vec::new();
        cbor::encode(&usual(), &mut bytes);
        bytes
    }, &mut start);
    let mut file = whole[..whole.len() - start.len()].to_vec();
    pair("policy", &policy, &mut file);
    file.push(0);
    let before = largest();
    for _ in 0..3 {
        assert_eq!(world.ask(&Ask::upload("com.atproto.space.importSpaceMeta", STAR, &file).bearer(&alice.token)).at("error"), "InvalidSpaceMeta");
    }
    largest() - before
}

/// The largest space that there can be, with DIDs of did:plc. It goes in, out again, and publishes all of its members.
fn the_largest_space() -> usize {
    let (world, alice, space) = alice();
    let did = |at: usize| format!("did:plc:{at:024}");
    let flags = cbor::map(vec![("read".to_string(), Value::Bool(true)), ("write".to_string(), Value::Bool(true))]).unwrap();
    let mut file = Vec::new();
    let mut writer = MetaWriter::new(&space, &usual(), &mut file);
    for at in 0..20_000 {
        assert!(writer.state(&format!("com.atproto.memberspace.member/{}", did(at)), &flags, &mut file));
    }
    for at in 0..50_000 {
        let rev = Tid::from_parts(1_700_000_000_000_000 + at as u64, 1).unwrap();
        assert!(writer.writer(&SpaceWriter { did: Did::parse(&did(at)).unwrap(), rev, data: vec![1; 32], space_rev: rev }, &mut file));
    }
    writer.finish(&mut file);
    assert!((7_500_000..8_500_000).contains(&file.len()), "{} bytes", file.len());
    let before = largest();
    world.ask(&Ask::upload("com.atproto.space.importSpaceMeta", STAR, &file).bearer(&alice.token)).ok();
    assert!(alice.get(&world, "com.atproto.space.exportSpaceMeta", &format!("space={}", space.as_str())).ok().body.len() > file.len());
    let policy = members(r#""publishMembers":true"#);
    alice.post(&world, "com.atproto.space.updateSpace", &format!(r#"{{"space":"{}","policy":{policy}}}"#, space.as_str())).ok();
    largest() - before
}

/// Writes a right file of a repository to `SPACES_FILE`, for somebody who measures the whole program: of `SPACES_DID` in `SPACES_NAME`, with `SPACES_RECORDS` records of 200 bytes, or with `SPACES_BLOBS` references to blobs, 11,000 in a record
/// and each to another blob, below the longest paths that there can be.
#[test]
#[ignore = "a tool"]
fn writes_a_file() {
    let of = |name: &str| std::env::var(name).unwrap();
    let (did, space) = (of("SPACES_DID"), of("SPACES_NAME"));
    let file = match std::env::var("SPACES_RECORDS") {
        Ok(count) => super::moving::file(&did, &space, &super::moving::notes(count.parse().unwrap(), 200), true),
        Err(_) => full_of_blobs(&did, &space, of("SPACES_BLOBS").parse().unwrap()),
    };
    std::fs::write(of("SPACES_FILE"), file).unwrap();
}

fn full_of_blobs(did: &str, space: &str, count: usize) -> Vec<u8> {
    let collection = format!("com.{}.{}.{}.{}.{}", "a".repeat(63), "b".repeat(63), "c".repeat(63), "d".repeat(63), "e".repeat(50));
    let mut records = super::moving::Records::new();
    for at in (0..count).step_by(11_000) {
        let blob = |number: usize| {
            let cid = cbor::Cid::of(cbor::Codec::Raw, &number.to_be_bytes());
            let members = vec![("$type".to_string(), Value::Text("blob".into())), ("ref".into(), Value::Link(cid)), ("mimeType".into(), Value::Text("a/b".into())), ("size".into(), Value::Int(1))];
            cbor::map(members).unwrap()
        };
        let mut record = Vec::new();
        cbor::encode(&cbor::map(vec![("a".into(), Value::Array((at..count.min(at + 11_000)).map(blob).collect())), ("$type".into(), Value::Text(collection.clone()))]).unwrap(), &mut record);
        records.insert(format!("{collection}/{at:010}{}", "k".repeat(500)), record);
    }
    super::moving::file(did, space, &records, true)
}

/// An import that names 150,000 blobs: 12 MB of file, and some 60 MB of rows in eight parts.
fn an_import_full_of_blobs() -> usize {
    let (world, alice, space) = alice();
    let theirs = space.as_str().replace(&alice.did, "did:web:a.zz");
    let file = full_of_blobs(&alice.did, &theirs, 150_000);
    assert!(file.len() < 13 * MB, "{}", file.len());
    let before = largest();
    world.ask(&Ask::upload("com.atproto.space.importRepo", STAR, &file).bearer(&alice.token)).ok();
    largest() - before
}

const CASES: [(&str, fn() -> usize, usize); 5] = [
    ("a state of 11 MB, full of zeros", || full_of_zeros(11 * MB), 50 * MB),
    ("a state of 30 MB, full of zeros", || full_of_zeros(30 * MB), 100 * MB),
    ("a policy full of zeros", a_policy_of_zeros, 32 * MB),
    // The rows are in the memory of the tests' store too.
    ("an import full of blobs", an_import_full_of_blobs, 250 * MB),
    ("the largest space", the_largest_space, 200 * MB),
];

#[test]
fn one_request() {
    let mut all = Vec::new();
    for (name, _, most) in CASES {
        let test = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "spaces::memory::in_a_process_of_its_own", "--nocapture", "--include-ignored", "--test-threads=1"])
            .env("SPACES_MEMORY", name)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&[test.stdout, test.stderr].concat()).into_owned();
        let taken = said.split("it took ").nth(1).and_then(|rest| rest.split(' ').next()).and_then(|count| count.parse::<usize>().ok());
        let Some(taken) = taken else { panic!("{name}: {said}") };
        println!("{name}: {} MB", taken / MB);
        all.push((name, taken / MB, most / MB));
    }
    assert!(all.iter().all(|one| one.1 < one.2), "MB, and how many there may be: {all:?}");
}

#[test]
#[ignore = "one_request runs it"]
fn in_a_process_of_its_own() {
    let name = std::env::var("SPACES_MEMORY").unwrap();
    let case = CASES.iter().find(|case| case.0 == name).unwrap();
    println!("it took {} bytes", case.1());
}
