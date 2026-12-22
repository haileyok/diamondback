//! Whether what is written about spaces is a whole: each row is read here once more, by its key and its CBOR and not by the server's own means, and compared with the others. Every test's
//! server is looked at when the test ends, so whatever a test does is a test of this too.

use crate::world::World;
use cbor::{Cid, Codec, Value};
use space::SetHash;
use std::collections::{BTreeMap, BTreeSet};
use store::Reads;

type Rows = BTreeMap<String, Vec<u8>>;

fn map(row: &[u8]) -> Value {
    cbor::decode(row, &cbor::Limits { depth: 8, items: 100_000 }).ok().expect("a row isn't CBOR")
}

fn number(map: &Value, name: &str) -> Option<u64> {
    if let Some(Value::Int(number)) = map.get(name) { Some(*number as u64) } else { None }
}

fn text(map: &Value, name: &str) -> Option<String> {
    if let Some(Value::Text(text)) = map.get(name) { Some(text.clone()) } else { None }
}

fn bytes(map: &Value, name: &str) -> Vec<u8> {
    if let Some(Value::Bytes(bytes)) = map.get(name) { bytes.clone() } else { panic!("no {name}") }
}

/// The rows that begin so, by what follows.
fn below<'a>(rows: &'a Rows, start: &str) -> BTreeMap<&'a str, &'a [u8]> {
    rows.range(start.to_string()..).take_while(|row| row.0.starts_with(start)).map(|(key, row)| (&key[start.len()..], row.as_slice())).collect()
}

/// The blobs that a record names, wherever they are in it.
fn blobs(value: &Value, found: &mut BTreeSet<String>) {
    match value {
        Value::Map(members) => {
            if text(value, "$type").as_deref() == Some("blob") && let Some(Value::Link(cid)) = value.get("ref") {
                found.insert(cid.to_text());
            }
            members.iter().for_each(|member| blobs(&member.1, found));
        }
        Value::Array(items) => items.iter().for_each(|item| blobs(item, found)),
        _ => {}
    }
}

/// Fails if one row says something else than another.
pub fn check(world: &World) {
    let all = |owner: u32| -> Option<Rows> {
        let view = world.server.store.view(owner, Reads::Wait)?;
        Some(view.scan_meta(b"", None, usize::MAX).ok()?.into_iter().map(|(key, row)| (String::from_utf8_lossy(&key).into_owned(), row)).collect())
    };
    let Some(root) = all(0) else { return };
    // Whose row there is a note about
    let notes: BTreeSet<(u32, String)> = below(&root, "z/d/").keys().map(|key| (u32::from_str_radix(&key[17..25], 16).unwrap(), key[26..].to_string())).collect();
    for account in 1..100 {
        let Some(rows) = all(account) else { continue };
        if below(&rows, "z/").is_empty() {
            continue;
        }
        one(account, &rows, &notes);
        let folder = world.server.config.blobs.join(account.to_string());
        for (cid, row) in below(&rows, "f/").into_iter().filter(|_| world.has_files) {
            let path = folder.join(cid);
            let named: Vec<&String> = rows.keys().filter(|key| key.contains(cid)).collect();
            assert_eq!(server::Blob::read(row).unwrap().is_gone, !path.exists(), "the file of {cid} of account {account}, in {named:?}");
        }
    }
}

fn one(account: u32, rows: &Rows, notes: &BTreeSet<(u32, String)>) {
    let has_note = |key: &str| assert!(notes.contains(&(account, key.to_string())), "nobody looks at {key} again");
    let counts = map(&rows["z/all"]);
    let next = number(&counts, "next").unwrap() as u32;
    let mut numbers = BTreeSet::new();
    let mut take = |number: u32| assert!(number < next && numbers.insert(number), "the number {number} is used twice, or not counted");
    let ended: BTreeSet<u32> = below(rows, "z/g/").keys().map(|key| u32::from_str_radix(key, 16).unwrap()).collect();
    ended.iter().for_each(|number| {
        take(*number);
        has_note(&format!("z/g/{number:08x}"));
    });

    let (mut live, mut hosts, mut repositories) = (0, BTreeSet::new(), BTreeSet::new());
    for (name, row) in below(rows, "z/s/") {
        let row = map(row);
        live += 1;
        for (kind, numbers) in [("number", &mut hosts), ("data", &mut repositories)] {
            if let Some(number) = number(&row, kind) {
                take(number as u32);
                numbers.insert(number as u32);
            }
        }
        if number(&row, "deleted").is_some() {
            assert!(number(&row, "number").is_none() && number(&row, "data").is_none(), "{name} is deleted and has something");
            has_note(&format!("z/s/{name}"));
        }
    }
    assert_eq!(number(&counts, "count"), Some(live), "how many spaces there are");
    // Whatever has a number belongs to a space, or to something that is about to go.
    for key in below(rows, "z/").keys().filter(|key| key.as_bytes().get(1) == Some(&b'/') && !["s/", "u/", "y/", "g/"].contains(&&key[..2])) {
        let number = u32::from_str_radix(&key[2..10], 16).unwrap();
        let owners = if ["h/", "r/", "o/", "b/"].contains(&&key[..2]) { &repositories } else { &hosts };
        assert!(owners.contains(&number) || ended.contains(&number), "z/{key} belongs to nothing");
    }

    for host in hosts {
        let of = |kind: char| below(rows, &format!("z/{kind}/{host:08x}/"));
        let Some(state) = rows.get(&format!("z/a/{host:08x}")) else {
            // Somebody else's space, in which the account writes
            assert!(!rows.contains_key(&format!("z/p/{host:08x}")) && ["m", "w", "c", "n"].iter().all(|kind| of(kind.chars().next().unwrap()).is_empty()));
            continue;
        };
        assert!(rows.contains_key(&format!("z/p/{host:08x}")), "a space without a policy");
        let state = map(state);
        for (kind, name) in [('m', "members"), ('w', "writers"), ('n', "receivers")] {
            assert_eq!(Some(of(kind).len() as u64), number(&state, name).or(Some(0)), "how many {name} there are");
        }
        // Each writer is in the list of changes once, at the rev that their row has.
        let changes: BTreeMap<String, String> = of('c').into_iter().map(|(rev, did)| (rev.to_string(), String::from_utf8(did.to_vec()).unwrap())).collect();
        let writers: BTreeMap<String, String> = of('w').into_iter().map(|(did, row)| (text(&map(row), "at").unwrap(), text(&map(row), "did").unwrap_or(did.to_string()))).collect();
        assert_eq!(changes, writers, "who changed last");
        if let Some(last) = writers.keys().last() {
            assert!(text(&state, "rev").as_ref() >= Some(last), "the space's rev is older than its last change");
        }
        for (did, row) in of('w') {
            if number(&map(row), "removed").is_some() {
                has_note(&format!("z/w/{host:08x}/{did}"));
            }
        }
    }
    below(rows, "z/t/").keys().filter(|key| !ended.contains(&u32::from_str_radix(key, 16).unwrap())).for_each(|key| has_note(&format!("z/t/{key}")));
    below(rows, "z/y/").keys().for_each(|key| has_note(&format!("z/y/{key}")));

    for data in repositories {
        let of = |kind: char| below(rows, &format!("z/{kind}/{data:08x}/"));
        let head = map(&rows[&format!("z/h/{data:08x}")]);
        let rev = syntax::Tid::parse(&text(&head, "rev").unwrap()).unwrap();
        let (mut hash, mut named) = (SetHash::empty(), BTreeSet::new());
        for (path, row) in of('r') {
            let (cid, record) = (Cid::from_bytes(&row[..36]).unwrap(), &row[44..]);
            assert!(cid == Cid::of(Codec::DagCbor, record), "{path} isn't what its CID says");
            assert!(u64::from_be_bytes(row[36..44].try_into().unwrap()) <= rev.as_u64(), "{path} is newer than its repository");
            hash.change(path.as_bytes(), None, Some(&cid));
            let mut found = BTreeSet::new();
            blobs(&cbor::decode(record, &cbor::Limits::RECORD).ok().unwrap(), &mut found);
            let mark: String = hash::sha256(path.as_bytes())[..16].iter().map(|byte| format!("{byte:02x}")).collect();
            named.extend(found.into_iter().map(|cid| format!("{cid}\0{mark}")));
        }
        assert!(hash.state().to_vec() == bytes(&head, "hash"), "the hash isn't that of the records");
        assert_eq!(Some(of('r').len() as u64), number(&head, "records"), "how many records there are");
        assert_eq!(Some(of('o').len() as u64), number(&head, "ops"), "how many operations there are");
        assert!(of('o').keys().all(|key| key[..13] <= *rev.to_text()), "an operation is newer than its repository");
        assert_eq!(named, of('b').keys().map(|key| key.to_string()).collect(), "which blobs the records name");
    }

    // And from the blob's side
    let named: BTreeSet<String> = below(rows, "z/b/").keys().map(|key| format!("{}/{}", key[9..].split('\0').next().unwrap(), &key[..8])).collect();
    assert_eq!(named, below(rows, "z/u/").keys().map(|key| key.to_string()).collect(), "which repositories name a blob");
    let in_public: BTreeSet<&str> = below(rows, "x/").into_keys().filter_map(|key| key.split('\0').next()).collect();
    for (cid, row) in below(rows, "f/") {
        let is_named = in_public.contains(cid) || !below(rows, &format!("z/u/{cid}/")).is_empty();
        let blob = server::Blob::read(row).unwrap();
        assert!(blob.is_gone || blob.is_temporary != is_named, "{cid}: temporary {}, and named {is_named}", blob.is_temporary);
    }
}
