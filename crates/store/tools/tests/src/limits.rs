//! Batches and groups of the largest sizes.

use crate::sim::Sim;
use store::{Batch, Engine, Event, Options, Position, Reads, SubmitError};

fn large(length: usize) -> Batch {
    let mut bytes = vec![7; length];
    bytes[0] = 0x1b;
    Batch { events: vec![Event { account: 0, bytes, seq_at: 1, time_ms: 1 }], ..Batch::empty() }
}

/// A start takes no group that is larger than `group::LARGEST`, so none may be written, whatever the owner chose for `group_bytes`.
#[test]
fn a_start_reads_every_group_that_was_written() {
    const MB: usize = 1 << 20;
    let mut options = Options::new();
    options.by_hand = true;
    options.segment_bytes = 128 << 20;
    options.waiting_bytes = 90 * MB;
    options.group_bytes = 90 * MB;
    let sim = Sim::new(1);
    let engine = Engine::open_on(sim.clone(), &options).unwrap();
    for length in [20 * MB, 20 * MB, 31 * MB] {
        assert!(engine.submit(large(length)).is_ok());
    }
    assert!(engine.submit(large(33 * MB)) == Err(SubmitError::Malformed));
    let mut groups = 0;
    while engine.sync() {
        groups += 1;
    }
    assert_eq!(groups, 3);
    engine.close().unwrap();
    drop(engine);
    let engine = Engine::open_on(sim.crash(2), &options).unwrap();
    let events = engine.events_after(Position(0), usize::MAX, Reads::Wait).ok().unwrap().events;
    assert_eq!(events.iter().map(|(_, bytes)| bytes.len()).collect::<Vec<_>>(), [20 * MB, 20 * MB, 31 * MB]);
}

/// An empty row can be the last thing in a group that has no byte to spare. Then it stands where the log ends.
#[test]
fn an_empty_row_at_the_end_of_the_log() {
    let mut options = Options::new();
    options.by_hand = true;
    let sim = Sim::new(1);
    let engine = Engine::open_on(sim.clone(), &options).unwrap();
    let rows = |engine: &Engine<Sim>| {
        let view = engine.view(0, Reads::Wait).unwrap();
        view.scan_meta(b"", None, usize::MAX).ok().map(|rows| rows.iter().map(|(_, value)| value.len()).collect::<Vec<_>>())
    };
    // Every length of a group, up to a page and what stands around the batch.
    for filler in 0..4200 {
        let meta = vec![(0, b"a".to_vec(), Some(vec![1; filler])), (0, b"b".to_vec(), Some(Vec::new()))];
        assert!(engine.submit(Batch { meta, ..Batch::empty() }).is_ok());
        assert_eq!(rows(&engine), Some(vec![filler, 0]));
        while engine.sync() {}
        assert_eq!(rows(&engine), Some(vec![filler, 0]));
    }
}
