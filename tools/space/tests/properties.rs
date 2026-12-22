//! What has to hold for anything, tried on much that looks random, and at the limits.

#[path = "common/mod.rs"]
mod common;

use cbor::{Cid, Codec, Value, encode};
use common::*;
use curve::{Curve, SecretKey};
use space::*;
use std::time::{Duration, Instant};
use syntax::{Did, Tid};

const SPACE: &str = "at:space/did:plc:44ybard66vv44zksje25o7dz/app.bsky.group/default";

fn space() -> SpaceRef {
    SpaceRef::parse(SPACE).unwrap()
}

fn key(random: &mut Random, curve: Curve) -> SecretKey {
    SecretKey::from_bytes(curve, random.bytes(32).as_slice().try_into().unwrap()).unwrap()
}

/// In processor time of this thread, as others work on the machine too.
fn takes(work: impl FnOnce()) -> Duration {
    let read = || {
        let stat = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap();
        Duration::from_nanos(stat.split(' ').next().unwrap().parse().unwrap())
    };
    let start = read();
    work();
    read() - start
}

// ---- The set hash

#[test]
fn sets_add_up() {
    let mut random = Random(1);
    for _ in 0..200 {
        let count = random.below(20);
        let all: Vec<Vec<u8>> = (0..count)
            .map(|_| {
                let n = random.below(300);
                random.bytes(n)
            })
            .collect();
        let cut = random.below(all.len() + 1);
        let of = |some: &[Vec<u8>]| {
            let mut set = SetHash::empty();
            some.iter().for_each(|it| set.add(it));
            set
        };
        let (whole, mut left, right) = (of(&all), of(&all[..cut]), of(&all[cut..]));
        left.combine(&right);
        assert!(left == whole);
        let mut backwards = all.clone();
        backwards.reverse();
        assert!(of(&backwards) == whole);
        for it in &all[..cut] {
            left.remove(it);
        }
        assert!(left == right);
        assert_eq!(left.digest(), right.digest());
        assert!(SetHash::from_state(&whole.state()).unwrap() == whole);
        assert!(all.is_empty() || whole != SetHash::empty());
    }
}

/// The proposal names the digest of a repo without records.
#[test]
fn the_empty_set() {
    assert_eq!(hex(&SetHash::empty().digest()), "e5a00aa9991ac8a5ee3109844d84a55583bd20572ad3ffcd42792f3c36b183ad");
    assert_eq!(SetHash::empty().state(), [0; STATE]);
}

/// Each byte of the state counts.
#[test]
fn states_differ_anywhere() {
    let mut set = SetHash::empty();
    set.add(b"a");
    for at in 0..STATE {
        let mut state = set.state();
        state[at] ^= 1;
        let other = SetHash::from_state(&state).unwrap();
        assert!(other != set && other.digest() != set.digest() && other.state() == state, "byte {at}");
    }
}

// ---- Names

#[test]
fn spaces_have_names() {
    let it = space();
    assert_eq!((it.did(), it.kind(), it.key(), it.as_str()), ("did:plc:44ybard66vv44zksje25o7dz", "app.bsky.group", "default", SPACE));
    let author = Did::parse("did:web:a.test").unwrap();
    assert_eq!(it.record(&author, "com.example.a/b"), format!("{SPACE}/did:web:a.test/com.example.a/b"));
    assert!(syntax::is_at_uri(it.record(&author, "com.example.a/b").as_bytes()));
    assert_eq!(host_audience(it.did()), "did:plc:44ybard66vv44zksje25o7dz#atproto_pds");
    for wrong in ["", "at:space/", "at://did:plc:a/b", "did:web:a.test", "at:space/did:web:a.test", "at:space/did:web:a.test/app.bsky.group", "at:space/did:web:a.test/app.bsky.group/"] {
        assert!(SpaceRef::parse(wrong).is_none(), "{wrong}");
    }
    for wrong in ["/", "#a", "?a", "/did:web:a.test/com.example.a/b", " ", "\n"] {
        assert!(SpaceRef::parse(&format!("{SPACE}{wrong}")).is_none(), "{wrong}");
    }
    for wrong in ["AT:space/did:web:a.test/app.bsky.group/a", "at:space/alice.test/app.bsky.group/a", "at:space/did:web:a.test/group/a", " at:space/did:web:a.test/app.bsky.group/a"] {
        assert!(SpaceRef::parse(wrong).is_none(), "{wrong}");
    }
}

// ---- Headers

fn ask(header: &str) -> Result<Option<MacRequest>, Refused> {
    parse_mac_request(Some(header), Profile::Commit)
}

const WANTED: &str = "m=(\"atproto-space-commit\";sf);keyid=\"did:web:a.test\";tag=\"atproto-space-commit\"";

/// What has no end in the grammar has one here.
#[test]
fn headers_have_limits() {
    let with = |count: usize, one: &dyn Fn(usize) -> String| (0..count).map(one).collect::<String>();
    let members = |count| format!("{}{WANTED}", with(count, &|i| format!("a{i}, ")));
    assert!(ask(&members(63)).unwrap().is_some());
    assert!(ask(&members(64)).is_err());
    let params = |count| format!("b{}, {WANTED}", with(count, &|i| format!(";y{i}")));
    assert!(ask(&params(64)).unwrap().is_some());
    assert!(ask(&params(65)).is_err());
    let items = |count| format!("b=({}), {WANTED}", with(count, &|_| "1 ".into()));
    assert!(ask(&items(64)).unwrap().is_some());
    assert!(ask(&items(65)).is_err());
    let long = |size: usize| format!("b=\"{}\", {WANTED}", "x".repeat(size - WANTED.len() - 6));
    assert_eq!(long(8192).len(), 8192);
    assert!(ask(&long(8192)).unwrap().is_some());
    assert!(ask(&long(8193)).is_err());
}

/// The parameters are signed as they are written in the one form that they have (RFC 9651, section 4.1), in which `2.00` is `2.0` and not `2`.
#[test]
fn numbers_keep_their_kind() {
    let mut random = Random(5);
    let key = key(&mut random, Curve::P256);
    let holder = key.public().to_did_key();
    let list = |more: &str| format!("(\"authorization\" \"atproto-space-audience\");tag=\"atproto-space-credential\"{more}");
    let is_right = |sent: &str, signed: &str| {
        let base = format!("\"authorization\": a b\n\"atproto-space-audience\": did:web:a.test\n\"@signature-params\": {}", list(signed));
        let signature = key.sign(&hash::sha256(base.as_bytes()));
        let base64 = encoding::base64_encode(&signature);
        let (input, signature) = (format!("s={}", list(sent)), format!("s=:{base64}==:"));
        let headers = UseHeaders { authorization: Some("a b"), audience: Some("did:web:a.test"), input: Some(&input), signature: Some(&signature) };
        check_use(&headers, &holder).is_ok()
    };
    for (sent, signed) in [
        ("", ""), (";a=1", ";a=1"), (";a=2.0", ";a=2.0"), (";a=2.00", ";a=2.0"), (";a=2.50", ";a=2.5"), (";a=-0.250", ";a=-0.25"), (";a=-0.005", ";a=-0.005"), (";a=1.05", ";a=1.05"), (";a=007", ";a=7"), (";a=-1", ";a=-1"),
        (";a=999999999999.999", ";a=999999999999.999"), (";a=-999999999999999", ";a=-999999999999999"), (";a=?1", ";a"), (";a=?0", ";a=?0"), (";  a=\"\\\"\\\\\"", ";a=\"\\\"\\\\\""), (";a=1;b=2;a=3", ";a=3;b=2"),
    ] {
        assert!(is_right(sent, signed), "{sent}");
        assert!(sent == signed || !is_right(sent, sent), "{sent}");
    }
    for wrong in [";a=2.", ";a=.5", ";a=1.2345", ";a=1234567890123.5", ";a=1000000000000000", ";a=--1", ";a=-", ";a=1.2.3", ";a=\"x", ";a=\"\\x\"", ";a=:YQ", ";a=:Y-:", ";A=1", ";=1", ";", ";a=", ";a=?2", ";a=@1"] {
        assert!(!is_right(wrong, wrong), "{wrong}");
    }
}

/// Nobody gets a line of their own into what is signed.
#[test]
fn no_lines_in_values() {
    let mut random = Random(6);
    let key = key(&mut random, Curve::P256);
    assert!(sign_use(&key, "a\nb", "did:web:a.test").is_none() && sign_use(&key, "a", "did:web:a.test\r").is_none() && sign_use(&key, "", "x").is_none());
    let [_, _, input, signature] = sign_use(&key, "a", "did:web:a.test").unwrap();
    let headers = |authorization| UseHeaders { authorization: Some(authorization), audience: Some("did:web:a.test"), input: Some(&input.1), signature: Some(&signature.1) };
    assert!(check_use(&headers("a"), &key.public().to_did_key()).is_ok());
    assert!(check_use(&headers("a\n"), &key.public().to_did_key()).is_err());
}

// ---- The secret

#[test]
fn both_sides_have_the_secret() {
    let mut random = Random(2);
    let cid = Cid::of(Codec::DagCbor, b"x");
    let uri = space().record(&Did::parse("did:web:a.test").unwrap(), "com.example.a/b");
    let mut before = Vec::new();
    for _ in 0..50 {
        let (account, once) = (key(&mut random, Curve::P256), key(&mut random, Curve::P256));
        let (share, mine) = encapsulate(&account.public().to_did_key(), &once).unwrap();
        let theirs = decapsulate(&account, &share).unwrap();
        let request = parse_mac_request(Some(&write_mac_request(Profile::Record, &share)), Profile::Record).unwrap().unwrap();
        let headers = record_headers(&uri, &cid, &request, &theirs);
        let answer = MacAnswer { covered: Some(&headers[0].1), input: Some(&headers[1].1), signature: Some(&headers[2].1) };
        assert_eq!(check_record_mac(&uri, &cid, &answer, &share, &mine), Ok(()));
        // Any other secret refuses it.
        let (_, other) = encapsulate(&key(&mut random, Curve::P256).public().to_did_key(), &once).unwrap();
        assert!(check_record_mac(&uri, &cid, &answer, &share, &other).is_err());
        assert!(!before.contains(&headers[2].1));
        before.push(headers[2].1.clone());
    }
    let other = key(&mut random, Curve::K256);
    let share = key(&mut random, Curve::P256).public().to_did_key();
    assert!(decapsulate(&other, &share).is_err() && encapsulate(&share, &other).is_err() && encapsulate(&other.public().to_did_key(), &key(&mut random, Curve::P256)).is_err());
}

struct Has<T>(std::marker::PhantomData<T>);

/// What `Has<T>` answers if none of the methods below, which come first, is there for this `T`.
trait HasNot {
    fn debug(&self) -> bool {
        false
    }
    fn clone(&self) -> bool {
        false
    }
}

impl<T> HasNot for Has<T> {}

impl<T: std::fmt::Debug> Has<T> {
    fn debug(&self) -> bool {
        true
    }
}

impl<T: Clone> Has<T> {
    fn clone(&self) -> bool {
        true
    }
}

#[test]
fn a_secret_is_neither_printed_nor_copied() {
    let (it, plain) = (Has::<Shared>(std::marker::PhantomData), Has::<Refused>(std::marker::PhantomData));
    assert!(plain.debug() && plain.clone(), "this can't tell");
    assert!(!it.debug() && !it.clone());
}

// ---- Tokens

/// Whatever one changes in a token, nobody panics, and the signature doesn't fit any more.
#[test]
fn damaged_tokens() {
    let mut random = Random(3);
    let key = key(&mut random, Curve::K256);
    let now = 1797900005000;
    let user = Did::parse("did:web:a.test").unwrap();
    let whole = [
        (TokenKind::Delegation, write_delegation(&key, &user, &space(), now, &[7; 16])),
        (TokenKind::Credential, write_credential(&key, &space(), "did:key:zDna", now, &[7; 16])),
        (TokenKind::Attestation, write_attestation(&key, "https://a.test", "did:web:a.test#atproto_pds", Some("k"), now, &[7; 16])),
    ];
    for i in 0..3000 {
        let (kind, token) = &whole[i % 3];
        let mut bytes = token.clone().into_bytes();
        for _ in 0..=random.below(3) {
            let at = random.below(bytes.len());
            match random.below(3) {
                0 => bytes[at] = b"ABCxyz019-_."[random.below(12)],
                1 => drop(bytes.remove(at)),
                _ => bytes.insert(at, b"ABCxyz019-_."[random.below(12)]),
            }
        }
        let text = String::from_utf8(bytes).unwrap();
        if let Ok(it) = parse_token(*kind, &text) {
            assert!(text == *token || it.verify(&key.public()).is_err(), "{text}");
        }
    }
    for (kind, token) in &whole {
        for other in [TokenKind::Delegation, TokenKind::Credential, TokenKind::Attestation] {
            assert_eq!(parse_token(other, token).is_ok(), other == *kind);
        }
        let it = parse_token(*kind, token).unwrap();
        it.verify(&key.public()).unwrap();
        // The time from which it is refused is the one that it says.
        assert!(it.check(it.expires() - 1, None, None).is_ok() && it.check(it.expires(), None, None).is_err());
    }
}

// ---- Archives

/// Goes through an archive in pieces of this size. What `next` gives, but for `More` and `End`.
fn read_repo(archive: &[u8], size: usize) -> Result<(Commit, Vec<(Vec<u8>, Vec<u8>)>, SetHash), Refused> {
    let (mut reader, mut commit, mut records) = (RepoReader::new(), None, Vec::new());
    let mut pieces = archive.chunks(size);
    loop {
        match reader.next()? {
            RepoStep::More => match pieces.next() {
                Some(piece) => reader.push(piece),
                None => reader.end(),
            },
            RepoStep::Commit(it) => commit = Some(it),
            RepoStep::Record { path, record, .. } => records.push((path, record)),
            RepoStep::End(set) => return Ok((commit.unwrap(), records, set)),
        }
    }
}

fn write_repo(records: &[(Vec<u8>, Vec<u8>)]) -> (Commit, Vec<u8>) {
    let mut set = SetHash::empty();
    for (path, record) in records {
        set.change(path, None, Some(&Cid::of(Codec::DagCbor, record)));
    }
    let commit = Commit { repo: Did::parse("did:web:a.test").unwrap(), space: space(), rev: Tid::parse("3jui7kd54zh2y").unwrap(), data: set.digest() };
    let mut out = Vec::new();
    let mut writer = RepoWriter::new(&commit, &mut out);
    for (path, record) in records {
        assert!(writer.record(path, record, &mut out));
    }
    writer.finish(&mut out);
    (commit, out)
}

/// A map with a text of this many bytes, which takes seven more.
fn record_of(size: usize) -> Vec<u8> {
    let mut out = Vec::new();
    cbor::write_map(1, &mut out);
    cbor::write_text("x", &mut out);
    cbor::write_text(&"y".repeat(size), &mut out);
    out
}

#[test]
fn what_is_written_is_read() {
    let mut random = Random(4);
    for size in [1, 7, 100, 65536] {
        let mut records: Vec<(Vec<u8>, Vec<u8>)> =
            (0..60).map(|i| (format!("com.example.a{}/{i}", random.below(3)).into_bytes(), record_of(random.below(500)))).collect();
        records.sort();
        let (commit, archive) = write_repo(&records);
        let (read, others, set) = read_repo(&archive, size).unwrap();
        assert!(read == commit && others == records && set.digest() == commit.data);
        // Every archive that ends too early is refused.
        for _ in 0..30 {
            assert!(read_repo(&archive[..random.below(archive.len())], size).is_err());
        }
    }
}

/// A record may have 1 MiB, and nothing in it may be deeper than 260 or more than a mebi values.
#[test]
fn records_have_limits() {
    let path = b"com.example.a/b".to_vec();
    let archive = |record: Vec<u8>| write_repo(&[(path.clone(), record)]).1;
    let most = record_of((1 << 20) - 8);
    assert_eq!(most.len(), 1 << 20);
    assert!(read_repo(&archive(most), 65536).is_ok());
    let refused = read_repo(&archive(record_of((1 << 20) - 7)), 65536).map(|_| ()).unwrap_err();
    assert_eq!((refused.code, refused.message.as_str()), ("InvalidStar", "length 1048577 exceeds limit of 1048576"));
    let deep = |levels: usize| {
        let mut record = vec![0xa1, 0x61, b'x'];
        record.extend(vec![0x81; levels - 2]);
        record.push(0x80);
        record
    };
    assert!(read_repo(&archive(deep(260)), 65536).is_ok());
    assert!(read_repo(&archive(deep(261)), 65536).is_err());
    assert!(cbor::decode(&deep(260), &cbor::Limits::RECORD).is_ok() && cbor::decode(&deep(261), &cbor::Limits::RECORD).is_err());
}

/// Of what belongs to a space, a policy may have 4,096 values and 32 containers in each other, and a part of its state 8 and 2.
#[test]
fn spaces_have_limits() {
    let list = |count: usize, depth: usize| {
        let mut value = Value::Array(vec![Value::Null; count - depth + 1]);
        (2..depth).for_each(|_| value = Value::Array(vec![value.clone()]));
        Value::Map(vec![(String::from("a"), value)])
    };
    let read = |policy: Value, state: Value| {
        let mut out = Vec::new();
        let mut writer = MetaWriter::new(&space(), &policy, &mut out);
        assert!(writer.state("policy/a", &state, &mut out));
        writer.finish(&mut out);
        read_meta(&out).map_err(|it| it.message)
    };
    let refused = |key: &str| Err(format!("too many values at {key}"));
    assert_eq!(read(list(4096, 2), list(8, 2)), Ok(3));
    assert_eq!(read(list(4096, 32), list(2, 2)), Ok(3));
    assert_eq!(read(list(4097, 2), list(2, 2)), refused("policy"));
    assert_eq!(read(list(33, 33), list(2, 2)), refused("policy"));
    assert_eq!(read(list(2, 2), list(9, 2)), refused("policy/a"));
    assert_eq!(read(list(2, 2), list(3, 3)), refused("policy/a"));

    // And the metadata of both kinds of archives 1,024 and 32.
    let start = |values: usize, depth: usize| {
        let Value::Map(mut members) = list(values, depth) else { unreachable!() };
        members.push((String::from("$type"), Value::Text(String::from("a"))));
        let (mut meta, mut out) = (Vec::new(), Vec::new());
        encode(&Value::Map(members), &mut meta);
        write_star(&meta, &mut out);
        let mut reader = StarReader::new(REPO_LIMITS);
        reader.push(&out);
        reader.next().map(|step| matches!(step, StarStep::Meta(_))).map_err(|it| it.message)
    };
    assert_eq!((start(1023, 2), start(1023, 32)), (Ok(true), Ok(true)));
    assert_eq!((start(1024, 2), start(33, 33)), (Err(String::from("invalid metadata")), Err(String::from("invalid metadata"))));
}

/// One byte at a time, or a record of a million values, or a size of 1 MiB with nothing behind it: each takes time that goes with its length, and
/// no memory for what isn't there. Each of these takes some 20 ms, and a reader that goes over all of a frame for each byte takes minutes.
#[test]
fn strangers_cant_make_it_work() {
    let (_, archive) = write_repo(&[(b"com.example.a/b".to_vec(), record_of(1_000_000))]);
    assert!(takes(|| assert!(read_repo(&archive, 1).is_ok())) < Duration::from_secs(2));
    let mut record = vec![0xa1, 0x61, b'x', 0x9a, 0, 0x0f, 0, 0];
    record.extend(vec![0xf6; 0x0f0000]);
    let (_, archive) = write_repo(&[(b"com.example.a/b".to_vec(), record)]);
    assert!(takes(|| assert!(read_repo(&archive, 65536).is_ok())) < Duration::from_secs(2));
    let names = (0..2000).map(|i| format!("a{i}")).collect::<Vec<_>>().join(",");
    assert!(takes(|| (0..50).for_each(|_| assert!(ask(&names).is_err()))) < Duration::from_secs(1));
}

fn read_meta(archive: &[u8]) -> Result<usize, Refused> {
    let mut reader = MetaReader::new();
    reader.push(archive);
    reader.end();
    let mut steps = 0;
    loop {
        match reader.next()? {
            MetaStep::End => return Ok(steps),
            _ => steps += 1,
        }
    }
}

/// How long the parts take isn't measured here, but by check.sh bench. This only says that nothing takes ages.
#[test]
fn nothing_takes_ages() {
    let start = Instant::now();
    let mut set = SetHash::empty();
    (0..10_000u32).for_each(|i| set.add(&i.to_le_bytes()));
    assert!(start.elapsed() < Duration::from_secs(20) && !set.is_empty());
}
