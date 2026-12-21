//! What a request pays for (`server::weigh`) against what its batch really adds to the store's log.
#![cfg(real_store)]
use repo::Write;
use rig_tests::*;
use std::path::Path;
use store::*;

/// Bytes in the store's log, without the zeros at the end of each segment: it takes room for them before it needs it.
fn used(folder: &Path) -> usize {
    let segments = std::fs::read_dir(folder.join("log")).unwrap().map(|entry| entry.unwrap().path()).filter(|path| path.extension().is_some_and(|it| it == "log"));
    segments.map(|path| std::fs::read(path).unwrap().iter().rposition(|byte| *byte != 0).map_or(0, |last| last + 1)).sum()
}

fn large(n: u64) -> Vec<u8> {
    let members = vec![("n".into(), cbor::Value::Int(n as i64)), ("x".into(), cbor::Value::Text("x".repeat(400)))];
    let mut out = Vec::new();
    cbor::encode(&cbor::map(members).unwrap(), &mut out);
    out
}

#[test]
fn a_batch_weighs_what_it_adds() {
    let folder = std::env::temp_dir().join(format!("weight-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let store = Store::open(&folder, &Options::new()).unwrap();
    let mut account = Account::new(&store, "a");
    let keys: Vec<Vec<u8>> = (0..2000).map(|n| format!("com.example.note/{n:06}{}", "k".repeat(100)).into_bytes()).collect();
    let first = account.create(&store, "a.b.c/1", 1).0;
    wait(&store, first);
    let time = syntax::Datetime::parse("2026-12-19T00:00:00.000Z").unwrap();
    let add = |what: &str, batch: Batch| {
        let weight = server::weigh(&batch);
        let weight = weight.records + weight.rest;
        let before = used(&folder);
        wait(&store, store.submit(batch).unwrap());
        let added = used(&folder) - before;
        println!("{what:45} weighs {weight:8} and adds {added:8}");
        // Whatever comes to the log has a head, and takes whole pages of 4 KB.
        assert!(weight + 64 + 4096 >= added && weight <= added, "{what}: {weight}, {added}");
    };

    let step = |account: &mut Account, writes: &dyn Fn() -> Vec<Write>, has_event: bool, meta: Vec<(u32, Vec<u8>, Option<Vec<u8>>)>| {
        account.rev += 1024;
        let applied = account.apply(&store, writes, account.rev);
        let mut batch = Batch { meta, ..batch() };
        if has_event {
            batch.events.push(repo::commit_event(&account.did, &applied, &time, account.rev));
        }
        batch.commits.push(applied.commit);
        batch
    };
    let creates = |from: usize| keys[from..from + 1000].iter().enumerate().map(|(n, key)| Write::Create { key: key.clone(), record: large(n as u64 + from as u64) }).collect();
    let small = |from: usize| keys[from..from + 1000].iter().enumerate().map(|(n, key)| Write::Update { key: key.clone(), record: record(n as u64 + 7777) }).collect();
    let deletes = |from: usize| keys[from..from + 1000].iter().map(|key| Write::Delete { key: key.clone() }).collect();
    let number = account.number;
    add("1,000 creates with their event", step(&mut account, &|| creates(0), true, vec![]));
    add("1,000 creates without one, as by an import", step(&mut account, &|| creates(1000), false, vec![]));
    add("1,000 small updates with their event", step(&mut account, &|| small(0), true, vec![]));
    add("1,000 small updates without one", step(&mut account, &|| small(1000), false, vec![]));
    add("1,000 deletes with their event", step(&mut account, &|| deletes(0), true, vec![]));
    let rows = keys[1000..].iter().map(|key| (number, [b"t/", key.as_slice()].concat(), None)).collect();
    add("1,000 deletes without one, and their rows", step(&mut account, &|| deletes(1000), false, rows));
    add("a row of 300 KB", Batch { meta: vec![(number, b"n/".to_vec(), Some(vec![b'x'; 300_000]))], ..batch() });
    add("5,000 rows", Batch { meta: (0..5000).map(|n| (number, format!("l/{n:050}").into_bytes(), Some(vec![]))).collect(), ..batch() });
    drop(store);
    std::fs::remove_dir_all(&folder).unwrap();
}
