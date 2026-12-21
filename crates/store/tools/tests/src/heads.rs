//! Several commits of one account in one batch: each goes on from the one before it, and not from the one that the store had.

use crate::measure::{Account, Nodes};
use crate::sim::Sim;
use std::sync::Arc;
use store::{Batch, Change, Commit, Engine, Options, Reads, SubmitError};
use syntax::Tid;

fn change(number: usize) -> (Vec<u8>, Option<Vec<u8>>) {
    (format!("a.b.c/{number:03}").into_bytes(), Some(vec![0x42, 7, number as u8]))
}

#[test]
fn each_commit_of_a_batch_follows_the_one_before() {
    let mut options = Options::new();
    options.by_hand = true;
    options.report = Arc::new(|_| {});
    let engine = Engine::open_on(Sim::new(1), &options).unwrap();
    let mut seed = 5;
    let mut accounts = [(); 2].map(|_| Account::new(engine.reserve_account()));
    let made = accounts.iter().map(|it| (it.number, format!("did:plc:heads{}", it.number))).collect();
    engine.submit(Batch { accounts: made, ..Batch::empty() }).ok().unwrap();
    let mut rev = 100;
    for round in 0..5 {
        // Four commits of the first account, and two of the other one between them. The next batch begins where this one ends.
        let commits: Vec<Commit> = [0, 1, 0, 0, 1, 0]
            .into_iter()
            .map(|which| {
                rev += 1;
                accounts[which].write(vec![change(rev as usize)], &mut seed, rev, None::<&Nodes>).0
            })
            .collect();
        let first = commits[0].rev;
        let with = |commits: Vec<Commit>| engine.submit(Batch { commits, ..Batch::empty() }).map(|_| ());
        let changed = |act: &dyn Fn(&mut Vec<Commit>)| {
            let mut wrong = commits.clone();
            act(&mut wrong);
            with(wrong)
        };
        assert_eq!(changed(&|all| all.swap(2, 3)), Err(SubmitError::Conflict), "in the wrong order, round {round}");
        assert_eq!(changed(&|all| drop(all.remove(2))), Err(SubmitError::Conflict), "one is missing");
        assert_eq!(changed(&|all| all[3].prev = all[0].prev), Err(SubmitError::Conflict), "from what the store had");
        assert_eq!(changed(&|all| all[3].prev = Some(all[0].cid)), Err(SubmitError::Conflict), "from the first one, but it's the third");
        assert_eq!(changed(&|all| all[3].prev = Some(all[4].cid)), Err(SubmitError::Conflict), "from the other account's");
        assert_eq!(changed(&|all| all[5].rev = all[3].rev), Err(SubmitError::Malformed), "at the same rev");
        assert_eq!(changed(&|all| all[5].rev = first), Err(SubmitError::Malformed), "at the first one's rev");
        assert_eq!(changed(&|all| all[5].rev = Tid::from_u64(all[3].rev.as_u64() - 1)), Err(SubmitError::Malformed), "at an earlier rev");
        if let Some(had) = engine.view(accounts[0].number, Reads::Wait).unwrap().head() {
            assert_eq!(changed(&|all| all[0].rev = had.rev), Err(SubmitError::Malformed), "at the rev that the store has");
        }
        // None of these left anything.
        for account in &accounts {
            let view = engine.view(account.number, Reads::Wait).unwrap();
            let last = commits.iter().find(|it| it.account == account.number).unwrap().prev;
            assert!(view.head().map(|it| it.commit) == last, "account {}, round {round}", account.number);
        }
        assert_eq!(with(commits.clone()), Ok(()));
        while engine.sync() {}
        for account in &accounts {
            let view = engine.view(account.number, Reads::Wait).unwrap();
            let last = commits.iter().rfind(|it| it.account == account.number).unwrap();
            let head = view.head().unwrap();
            assert!((head.commit, head.data, head.rev) == (last.cid, last.data, last.rev), "account {}, round {round}", account.number);
            for Commit { rev, changes, .. } in commits.iter().filter(|it| it.account == account.number) {
                for Change { key, record } in changes {
                    let found = view.record(key).ok().unwrap().expect("it was written");
                    assert!((Some((found.cid, found.bytes)), found.rev) == (record.clone(), *rev), "round {round}");
                }
            }
        }
    }
}
