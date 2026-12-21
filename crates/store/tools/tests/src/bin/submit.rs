//! What `submit` costs whoever calls it: a create of one record in one of 100 repos, with no other thread beside it.
//!
//!     submit FOLDER
//!
//! It makes a store in FOLDER. The groups are written in between, and that isn't counted.

use std::path::Path;
use std::sync::Arc;
use store::engine::Engine;
use store::linux::Linux;
use store::{Batch, Options};
use tests::measure::{Account, batch, own_cpu};

const EACH: usize = 500;
const ROUNDS: usize = 40;

fn main() {
    let folder = std::env::args().nth(1).expect("submit FOLDER");
    let mut options = Options::new();
    options.by_hand = true;
    options.report = Arc::new(|text| println!("the store says: {text}"));
    let engine = Engine::open_on(Linux::new(Path::new(&folder).to_path_buf()), &options).unwrap();
    let write = || while engine.shared.log.durable() < engine.figures().end && engine.sync() {};

    let (mut seed, mut rev) = (7, 1 << 32);
    let mut all = Vec::new();
    for index in 0..100 {
        let number = engine.reserve_account();
        let mut account = Account::new(number);
        rev += 1;
        let (commit, event) = account.create(270, &mut seed, rev, None);
        let mut first = batch(commit, event);
        first.accounts.push((number, format!("did:plc:bench{index:020}")));
        engine.submit(first).unwrap();
        write();
        all.push(account);
    }
    let mut rounds = Vec::new();
    for round in 0..ROUNDS {
        let mut batches: Vec<Batch> = Vec::with_capacity(EACH);
        for index in 0..EACH {
            rev += 1;
            let at = (round * EACH + index) * 7919 % all.len();
            let (commit, event) = all[at].create(1, &mut seed, rev, None);
            batches.push(batch(commit, event));
        }
        let before = own_cpu();
        for batch in batches {
            engine.submit(batch).unwrap();
        }
        rounds.push(own_cpu() - before);
        write();
    }
    rounds.sort();
    let each = |round: usize| rounds[round] as f64 / EACH as f64 / 1000.0;
    println!("submit: {:.2} us of CPU, {:.2} in the middle round", each(0), each(ROUNDS / 2));
}
