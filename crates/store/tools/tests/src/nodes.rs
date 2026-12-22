//! Nodes that stay in memory after a commit has made them or a write has read them.

use crate::measure::{Account, batch};
use crate::sim::Sim;
use cbor::Cid;
use mst::{BlockError, Blocks};
use store::{Batch, Engine, Options, Reads};

type View = store::view::View<Sim>;

fn opened(node_bytes: usize) -> (Engine<Sim>, Sim) {
    let mut options = Options::new();
    options.by_hand = true;
    options.node_bytes = node_bytes;
    let disk = Sim::new(3);
    (Engine::open_on(disk.clone(), &options).unwrap(), disk)
}

/// Every node of the tree, as whoever writes would read it.
fn walk(blocks: &impl Blocks, cid: Cid, found: &mut Vec<(Cid, Vec<u8>)>) {
    let Ok(bytes) = blocks.get(&cid) else { panic!("a node isn't there") };
    let node = store::node::read(&bytes).unwrap();
    found.push((cid, bytes));
    node.left.into_iter().chain(node.entries.into_iter().filter_map(|entry| entry.right)).for_each(|cid| walk(blocks, cid, found));
}

#[test]
fn nodes_are_right_and_somebodys_own() {
    for node_bytes in [0, 3000, 8 << 20] {
        let (engine, disk) = opened(node_bytes);
        let mut accounts: Vec<Account> = (0..2).map(|_| Account::new(engine.reserve_account())).collect();
        let mut first = Batch::empty();
        for account in &accounts {
            first.accounts.push((account.number, format!("did:plc:{}", account.number)));
        }
        engine.submit(first).unwrap();
        let mut seed = 5;
        for step in 1..40 {
            for account in &mut accounts {
                let (commit, event) = account.create(1 + step % 5, &mut seed, step as u64, None);
                engine.submit(batch(commit, event)).unwrap();
            }
            while engine.sync() {}
            for account in &accounts {
                let view: View = engine.view(account.number, Reads::Cached).unwrap();
                let mut found = Vec::new();
                walk(&view.blocks(), account.head.unwrap().data, &mut found);
                for (cid, bytes) in &found {
                    assert!(Cid::of(cid.codec, bytes) == *cid, "step {step} with {node_bytes} bytes");
                }
                let before = disk.reads();
                walk(&view.blocks(), account.head.unwrap().data, &mut Vec::new());
                // All that a repo as small as this has is in memory, if there is room for it.
                assert!(node_bytes < 1 << 20 || disk.reads() == before, "step {step}");
            }
        }
        // The other one's nodes are in memory, and that is no reason to give them to somebody who doesn't have them.
        let [one, other] = accounts.as_slice() else { panic!() };
        let theirs = other.head.unwrap().data;
        assert!(engine.view(other.number, Reads::Cached).unwrap().blocks().get(&theirs).is_ok());
        assert!(matches!(engine.view(one.number, Reads::Cached).unwrap().blocks().get(&theirs), Err(BlockError::Missing)));
    }
}

/// A commit with many nodes leaves none, nor does a walk of somebody who may wait for the disk: neither says what is wanted next.
#[test]
fn what_isnt_kept() {
    let (engine, disk) = opened(8 << 20);
    let mut account = Account::new(engine.reserve_account());
    let mut first = Batch::empty();
    first.accounts.push((account.number, "did:plc:many".to_string()));
    engine.submit(first).unwrap();
    let (commit, event) = account.create(1000, &mut 7, 1, None);
    assert!(commit.new_nodes.len() > 100);
    engine.submit(batch(commit, event)).unwrap();
    while engine.sync() {}
    let mut reads = Vec::new();
    for how in [Reads::Wait, Reads::Wait, Reads::Cached, Reads::Wait] {
        let before = disk.reads();
        walk(&engine.view(account.number, how).unwrap().blocks(), account.head.unwrap().data, &mut Vec::new());
        reads.push(disk.reads() - before);
    }
    assert!(reads[0] > 100 && reads[1] == reads[0] && reads[2] == reads[0] && reads[3] == 0, "{reads:?}");
}
