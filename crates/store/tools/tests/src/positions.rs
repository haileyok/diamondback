use crate::batch::empty;
use cbor::{Cid, Codec};
use store::batch::{Block, Part, decode, encode, fill_in, is_whole, put_position};
use store::sum::Secret;
use store::{Batch, Change, Commit, Event};
use syntax::Tid;

/// `encode` leaves out where an event's position will be, and the log writes it there later. A commit's block may stand in an event, but then it mustn't change by that. Here
/// the position is at each place of the event in turn, so also over each byte of its blocks.
#[test]
fn a_position_never_changes_a_block_that_a_commit_names() {
    let blocks: Vec<(Cid, Vec<u8>)> =
        [&b"the commit"[..], b"the first record", b"a node"].iter().map(|block| (Cid::of(Codec::DagCbor, block), block.to_vec())).collect();
    let mut car = Vec::new();
    car::write_header(&blocks[0].0, &mut car);
    for (cid, block) in &blocks {
        car::write_block(cid, block, &mut car);
    }
    let mut bytes = Vec::new();
    cbor::write_array(4, &mut bytes);
    cbor::write_int(1 << 40, &mut bytes);
    cbor::write_bytes(&car, &mut bytes);
    cbor::write_int(1 << 40, &mut bytes);
    cbor::write_bytes(&car[..car.len() / 2], &mut bytes);
    let commit = Commit {
        account: 7,
        cid: blocks[0].0.clone(),
        prev: None,
        rev: Tid::from_u64(5),
        data: blocks[2].0.clone(),
        commit_block: blocks[0].1.clone(),
        changes: vec![Change { key: b"a/1".to_vec(), record: Some(blocks[1].clone()) }],
        new_nodes: vec![blocks[2].clone()],
    };
    let secret = Secret::new(99);
    let (mut in_event, mut written_again) = (0, 0);
    for seq_at in 0..=bytes.len() - 8 {
        // Two of them, so that the second one's places aren't the first one's.
        let other = Event { account: 8, bytes: vec![1; 20], seq_at: 12, time_ms: 1 };
        let event = Event { account: 7, bytes: bytes.clone(), seq_at, time_ms: 1234 };
        let batch = Batch { commits: vec![commit.clone()], events: vec![other, event], ..empty() };
        let encoded = encode(&secret, &batch, None).unwrap();
        let start = (1 << 32) + 4096 + 77;
        let mut filled = encoded.bytes.clone();
        fill_in(&mut filled, start, &encoded.events);
        let parts = decode(&filled).unwrap();
        assert!(parts == decode(&encoded.bytes).unwrap(), "{seq_at}");

        let mut named = 0;
        let mut events = batch.events.iter().zip(&encoded.events);
        for part in &parts {
            match part {
                Part::Event { at, length, .. } => {
                    let (event, seq) = events.next().unwrap();
                    let mut wanted = event.bytes.clone();
                    put_position(&mut wanted, event.seq_at, start + seq.event as u64);
                    assert_eq!(wanted[event.seq_at..event.seq_at + 8], (start + *at as u64).to_be_bytes());
                    assert!(filled[*at as usize..][..*length as usize] == wanted, "{seq_at}");
                }
                Part::Commit { changes, blocks: found, .. } => {
                    let record = changes[0].record.as_ref().unwrap();
                    for (Block { at, length, sum, .. }, (cid, block)) in [&found[0], record, &found[1]].into_iter().zip(&blocks) {
                        let stored = &filled[*at as usize..][..36 + *length as usize];
                        assert!(stored == [&cid.to_bytes()[..], block].concat(), "{seq_at}");
                        assert!(is_whole(&secret, stored, *sum));
                        let there = *at >= encoded.events[1].event && *at < encoded.events[1].event + bytes.len() as u32;
                        *(if there { &mut in_event } else { &mut written_again }) += 1;
                        named += 1;
                    }
                }
                _ => panic!("another part"),
            }
        }
        assert_eq!((named, events.next().is_none()), (3, true));
    }
    // All three stand in the event if the position is behind its CAR, and none if it's in there.
    assert!(in_event > 300 && written_again > 300, "{in_event} {written_again}");
}
