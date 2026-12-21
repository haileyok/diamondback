use cbor::{Cid, Codec};
use store::batch::{EVENT_HEAD, Files, KEY_HEAD, Part, decode, encode, estimate, is_whole};
use store::group::LARGEST;
use store::sum::Secret;
use store::{Batch, Change, Commit, Event};
use syntax::Tid;

fn cid(bytes: &[u8]) -> Cid {
    Cid::of(Codec::DagCbor, bytes)
}

pub fn empty() -> Batch {
    Batch { expect: vec![], accounts: vec![], commits: vec![], meta: vec![], deletions: vec![], events: vec![] }
}

/// An event with a CAR of these blocks in it, and `seq` in front.
fn event(blocks: &[Vec<u8>]) -> Event {
    event_with(&blocks.iter().map(|block| (cid(block), block.clone())).collect::<Vec<_>>())
}

fn event_with(blocks: &[(Cid, Vec<u8>)]) -> Event {
    let mut car = Vec::new();
    car::write_header(&blocks[0].0, &mut car);
    for (cid, block) in blocks {
        car::write_block(cid, block, &mut car);
    }
    let mut bytes = Vec::new();
    cbor::write_map(1, &mut bytes);
    cbor::write_text("t", &mut bytes);
    cbor::write_text("#commit", &mut bytes);
    cbor::write_map(4, &mut bytes);
    cbor::write_text("ops", &mut bytes);
    cbor::write_array(1, &mut bytes);
    cbor::write_link(&cid(b"x"), &mut bytes);
    cbor::write_text("seq", &mut bytes);
    bytes.push(0x1b);
    let seq_at = bytes.len();
    bytes.extend_from_slice(&[0; 8]);
    cbor::write_text("blocks", &mut bytes);
    cbor::write_bytes(&car, &mut bytes);
    cbor::write_text("zeros", &mut bytes);
    cbor::write_bytes(&[0; 12], &mut bytes);
    Event { account: 7, bytes, seq_at, time_ms: 1234 }
}

/// The store takes one of up to 2,048 bytes. If a start then took less, it would never open again.
#[test]
fn a_did_of_any_length_comes_back() {
    for length in (1..300).chain([2047, 2048]) {
        let did = "d".repeat(length);
        let batch = Batch { accounts: vec![(1, did.clone())], ..empty() };
        let encoded = encode(&Secret::new(5), &batch, None).unwrap();
        let parts = decode(&encoded.bytes).unwrap();
        assert!(matches!(&parts[..], [Part::Account { number: 1, did: found }] if *found == did), "{length}");
    }
}

/// Two CIDs can have one digest: that of the same bytes with another codec. A commit's block isn't found in the event then, as it would be read back
/// with the CID that stands there.
#[test]
fn a_block_with_another_codec_is_another_block() {
    let (commit, node) = (b"the commit".to_vec(), b"a node".to_vec());
    let raw = Cid::of(Codec::Raw, &node);
    assert_eq!(raw.digest, cid(&node).digest);
    let batch = Batch {
        commits: vec![Commit {
            account: 7,
            cid: cid(&commit),
            prev: None,
            rev: Tid::from_u64(1),
            data: cid(&node),
            commit_block: commit.clone(),
            changes: vec![],
            new_nodes: vec![(cid(&node), node.clone())],
        }],
        events: vec![event_with(&[(raw, node.clone()), (cid(&commit), commit.clone())])],
        ..empty()
    };
    let bytes = encode(&Secret::new(5), &batch, None).unwrap().bytes;
    let mut found = 0;
    for part in decode(&bytes).unwrap() {
        let Part::Commit { blocks, .. } = part else { continue };
        for block in blocks {
            let stored = &bytes[block.at as usize..block.at as usize + 36 + block.length as usize];
            let wanted = if stored[36..] == commit { cid(&commit) } else { cid(&node) };
            assert_eq!(stored[..36], wanted.to_bytes());
            found += 1;
        }
    }
    assert_eq!(found, 2);
}

/// An event is the caller's, and nobody has looked whether each block in its CAR has the CID in front of it. A commit's block is taken from there only if its bytes are the same.
#[test]
fn a_block_that_an_event_has_wrong_is_written_again() {
    let (right, wrong) = (b"the commit".to_vec(), b"the c0mmit".to_vec());
    let commit = Commit {
        account: 7,
        cid: cid(&right),
        prev: None,
        rev: Tid::from_u64(5),
        data: cid(b"root"),
        commit_block: right.clone(),
        changes: vec![],
        new_nodes: vec![],
    };
    let batch = Batch { commits: vec![commit], events: vec![event_with(&[(cid(&right), wrong)])], ..empty() };
    let bytes = encode(&Secret::new(99), &batch, None).unwrap().bytes;
    let parts = decode(&bytes).unwrap();
    let Part::Commit { blocks, .. } = &parts[1] else { panic!("no commit") };
    let stored = &bytes[blocks[0].at as usize..][..36 + blocks[0].length as usize];
    assert_eq!(stored, [&cid(&right).to_bytes()[..], &right].concat());
}

#[test]
fn a_batch_comes_back() {
    let block = |name: &str, length: usize| [name.as_bytes(), &vec![b'.'; length]].concat();
    let (commit, node, left_out, first, second) =
        (block("commit", 100), block("node", 300), block("left out", 50), block("first", 200), block("second", 0));
    let change = |key: &str, record: Option<&Vec<u8>>| Change {
        key: key.as_bytes().to_vec(),
        record: record.map(|bytes| (cid(bytes), bytes.clone())),
    };
    let batch = Batch {
        accounts: vec![(7, "did:plc:abc".into())],
        commits: vec![Commit {
            account: 7,
            cid: cid(&commit),
            prev: None,
            rev: Tid::parse("3jzfcijpj2z2a").unwrap(),
            data: cid(&node),
            commit_block: commit.clone(),
            changes: vec![change("a/1", Some(&first)), change("a/2", None), change("b/1", Some(&second)), change("b/2", Some(&first))],
            new_nodes: vec![(cid(&node), node.clone()), (cid(&left_out), left_out.clone())],
        }],
        meta: vec![(0, b"handle/x".to_vec(), Some(b"7".to_vec())), (7, vec![], None), (7, b"e".to_vec(), Some(vec![]))],
        deletions: vec![3, 4],
        events: vec![event(&[commit.clone(), node.clone(), first.clone()]), event(&[second.clone()])],
        ..empty()
    };
    let files = Files { account: 9, top: 1 << 40, base: 5, forget: 77 };
    let secret = Secret::new(99);
    let encoded = encode(&secret, &batch, Some(&files)).unwrap();
    assert!(encoded.bytes.len() <= estimate(&batch) + 64, "{} {}", encoded.bytes.len(), estimate(&batch));
    // Only `left out` is written beside the events, and nothing twice.
    let count = |text: &[u8]| encoded.bytes.windows(text.len()).filter(|window| *window == text).count();
    assert_eq!([count(&commit), count(&node), count(&first), count(&left_out)], [1; 4]);

    let bytes = &encoded.bytes;
    let read = |at: u32, length: u32| &bytes[at as usize..(at + length) as usize];
    // Whatever is read later is known to be right, and any change of it is noticed.
    let noticed = |stored: &[u8], sum: u64| {
        assert!(is_whole(&secret, stored, sum) && !is_whole(&secret, stored, sum ^ 1));
        let mut changed = stored.to_vec();
        for at in 0..stored.len() {
            for change in [1, 0x80, 0xff] {
                changed[at] ^= change;
                assert!(!is_whole(&secret, &changed, sum));
                changed[at] ^= change;
            }
            assert!(!is_whole(&secret, &stored[..at], sum));
        }
        changed.push(0);
        assert!(!is_whole(&secret, &changed, sum));
    };
    let is_block = |block: &store::batch::Block, wanted: &Vec<u8>| {
        assert_eq!(read(block.at, 36), cid(wanted).to_bytes());
        assert_eq!(read(block.at + 36, block.length), wanted);
        assert_eq!(block.prefix, u64::from_be_bytes(cid(wanted).digest[..8].try_into().unwrap()));
        noticed(read(block.at, 36 + block.length), block.sum);
    };
    let mut seen = vec![];
    let mut moved = 0;
    for part in decode(bytes).unwrap() {
        match part {
            Part::Account { number, did } => {
                assert_eq!((number, did.as_str()), (7, "did:plc:abc"));
                seen.push('a');
            }
            Part::Commit { account, rev, commit: digest, data, changes, blocks } => {
                assert_eq!((account, rev), (7, batch.commits[0].rev.as_u64()));
                assert_eq!((digest, data), (cid(&commit).digest, cid(&node).digest));
                for (change, (key, record)) in
                    changes.iter().zip([("a/1", Some(&first)), ("a/2", None), ("b/1", Some(&second)), ("b/2", Some(&first))])
                {
                    assert_eq!(change.key, key.as_bytes());
                    assert_eq!(read(change.key_at, change.key.len() as u32), key.as_bytes());
                    assert_eq!(change.record.is_some(), record.is_some());
                    // The key as it is read later, for its own record and for another one
                    let mut stored = read(change.key_at - KEY_HEAD as u32, KEY_HEAD as u32 + change.key.len() as u32).to_vec();
                    let sum = change.record.as_ref().map_or(0, |block| block.sum);
                    assert_eq!(store::batch::key(&secret, sum, &stored).as_deref(), Some(key.as_bytes()));
                    assert!(store::batch::key(&secret, sum + 1, &stored).is_none());
                    for at in 0..stored.len() {
                        stored[at] ^= 1;
                        assert!(store::batch::key(&secret, sum, &stored).is_none());
                        stored[at] ^= 1;
                        assert!(store::batch::key(&secret, sum, &stored[..at]).is_none());
                    }
                    if let (Some(block), Some(wanted)) = (&change.record, record) {
                        is_block(block, wanted);
                    }
                }
                assert_eq!(changes.len(), 4);
                for (block, wanted) in blocks.iter().zip([&commit, &node, &left_out]) {
                    is_block(block, wanted);
                }
                assert_eq!(blocks.len(), 3);
                seen.push('c');
            }
            Part::Row { owner, key, at, length, sum } => {
                let row = &batch.meta[seen.iter().filter(|kind| **kind == 'r').count()];
                assert_eq!((owner, &key), (row.0, &row.1));
                assert_eq!(at == 0, row.2.is_none());
                if let Some(value) = &row.2 {
                    assert_eq!(read(at, length), value);
                    noticed(value, sum);
                }
                seen.push('r');
            }
            Part::Deletion { account } => {
                assert!(account == 3 || account == 4);
                seen.push('d');
            }
            Part::Event { time_ms, account, at, length } => {
                let index = seen.iter().filter(|kind| **kind == 'e').count();
                let seq = encoded.events[index];
                assert_eq!((time_ms, account, at), (1234, 7, seq.event));
                assert_eq!(seq.at - seq.event, batch.events[index].seq_at as u32);
                assert_eq!(read(at, length), batch.events[index].bytes);
                // What is read later, with the position written into it, and with any byte changed.
                let mut stored = read(at - EVENT_HEAD as u32, length + EVENT_HEAD as u32).to_vec();
                let place = EVENT_HEAD + batch.events[index].seq_at;
                stored[place..place + 8].copy_from_slice(&(1u64 << 40).to_be_bytes());
                assert!(store::batch::event(&secret, 1 << 40, &stored).unwrap() == stored[EVENT_HEAD..]);
                assert!(store::batch::event(&secret, 1 << 41, &stored).is_none());
                for at in 0..stored.len() {
                    stored[at] ^= 1;
                    assert!(store::batch::event(&secret, 1 << 40, &stored).is_none(), "{at}");
                    stored[at] ^= 1;
                    assert!(store::batch::event(&secret, 1 << 40, &stored[..at]).is_none(), "{at}");
                }
                // With a byte behind it.
                stored.push(0);
                assert!(store::batch::event(&secret, 1 << 40, &stored).is_none());
                stored.pop();
                // The position at another place, where zeros were, and zeros at its own
                let other = (0..stored.len() - EVENT_HEAD - 8).find(|at| stored[EVENT_HEAD + at..EVENT_HEAD + at + 8] == [0; 8]);
                if let Some(other) = other {
                    stored[place..place + 8].fill(0);
                    stored[EVENT_HEAD + other..EVENT_HEAD + other + 8].copy_from_slice(&(1u64 << 40).to_be_bytes());
                    stored[..4].copy_from_slice(&(other as u32).to_le_bytes());
                    assert!(store::batch::event(&secret, 1 << 40, &stored).is_none());
                    moved += 1;
                }
                seen.push('e');
            }
            Part::Files(found) => {
                assert_eq!(found, files);
                seen.push('f');
            }
        }
    }
    assert_eq!(seen.iter().collect::<String>(), "eeacrrrddf");
    assert!(moved > 0, "no event with 8 zeros");

    // Whatever the bytes are, the answer is an answer. Cut anywhere but between two parts, there is none.
    let whole = (0..=bytes.len()).filter(|length| decode(&bytes[..*length]).is_some()).count();
    assert_eq!(whole, 1 + 2 + 1 + 1 + 1 + 3 + 2 + 1, "events, blocks, account, commit, rows, deletions, files");
    let mut bytes = bytes.clone();
    for at in 0..bytes.len() {
        for change in [1, 0x80, 0xff] {
            bytes[at] ^= change;
            let _ = decode(&bytes);
            bytes[at] ^= change;
        }
    }
    assert!(decode(&bytes).is_some());
    assert_eq!(decode(&encode(&secret, &empty(), None).unwrap().bytes).unwrap().len(), 0);
}

/// `encode` writes the blocks in front of the commit that names them. Here they come behind it, so that the last one ends with the batch.
#[test]
fn a_block_may_end_with_the_batch_and_not_behind_it() {
    let block = b"the commit".to_vec();
    let commit = Commit {
        account: 7,
        cid: cid(&block),
        prev: None,
        rev: Tid::from_u64(5),
        data: cid(b"root"),
        commit_block: block.clone(),
        changes: vec![],
        new_nodes: vec![],
    };
    let bytes = encode(&Secret::new(99), &Batch { commits: vec![commit], ..empty() }, None).unwrap().bytes;
    let end = (1..bytes.len()).find(|end| decode(&bytes[..*end]).is_some()).unwrap();
    let (blocks, commit) = bytes.split_at(end);
    let find = |text: &[u8], wanted: &[u8]| text.windows(wanted.len()).position(|window| window == wanted).unwrap();
    let at = find(blocks, &cid(&block).to_bytes());
    let place = |at: usize, length: usize| [(at as u32).to_le_bytes(), (length as u32).to_le_bytes()].concat();
    let named = find(commit, &place(at, block.len()));
    let swapped = |by: usize, length: usize| {
        let mut swapped = [commit, blocks].concat();
        swapped[named..named + 8].copy_from_slice(&place(commit.len() + at + by, length));
        decode(&swapped)
    };
    assert_eq!(end, at + 36 + block.len());
    let parts = swapped(0, block.len()).unwrap();
    let Part::Commit { blocks: found, .. } = &parts[0] else { panic!("no commit") };
    assert_eq!((found[0].at as usize, found[0].length as usize), (commit.len() + at, block.len()));
    for (by, length) in [(0, block.len() + 1), (0, u32::MAX as usize), (1, block.len() - 1), (at + 36 + block.len(), 0)] {
        assert!(swapped(by, length).is_none(), "{by} {length}");
    }
}

#[test]
fn an_unknown_kind_and_one_byte_too_many_give_no_batch() {
    // Each part has more than the byte that says its kind.
    for kind in 0..=255 {
        assert!(decode(&[kind]).is_none(), "{kind}");
    }
    let row = |length: usize| Batch { meta: vec![(7, vec![], Some(vec![1; length]))], ..empty() };
    let bytes = |length: usize| encode(&Secret::new(99), &row(length), None).unwrap().bytes;
    let most = LARGEST - bytes(0).len();
    let (largest, larger) = (bytes(most), bytes(most + 1));
    assert_eq!(largest.len(), LARGEST);
    assert!(decode(&largest).is_some() && decode(&larger).is_none());
}

#[test]
fn what_no_field_can_say_makes_no_batch() {
    let secret = Secret::new(99);
    let event = |length: usize, seq_at: usize| Batch {
        events: vec![Event { account: 7, bytes: vec![0; length], seq_at, time_ms: 1 }],
        ..empty()
    };
    for (length, seq_at, fits) in
        [(8, 0, true), (9, 1, true), (20, 12, true), (7, 0, false), (20, 13, false), (20, 21, false), (20, usize::MAX, false), (0, 0, false)]
    {
        assert_eq!(encode(&secret, &event(length, seq_at), None).is_some(), fits, "{length} {seq_at}");
    }
    let row = |length: usize| Batch { meta: vec![(7, vec![b'k'; length], Some(vec![1]))], ..empty() };
    assert!(encode(&secret, &row(65_535), None).is_some() && encode(&secret, &row(65_536), None).is_none());
    let account = |length: usize| Batch { accounts: vec![(7, "d".repeat(length))], ..empty() };
    assert!(encode(&secret, &account(65_535), None).is_some() && encode(&secret, &account(65_536), None).is_none());
}
