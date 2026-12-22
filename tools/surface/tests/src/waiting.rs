//! Uploads that no record names yet. They count for the password that they came with, and end with it: whoever has another one of the account must not use up
//! what the owner needs.

use crate::accounts::mails::{mailed, request_reset, reset};
use crate::accounts::sessions::{app_password, go, sign_in};
use crate::accounts::status::{DOWN, UP, order, take};
use crate::accounts::steps::{change, put, row, rows};
use crate::blobs::{TOO_MANY, UPLOAD, all, cid_of, next_ms, row_key, staged, waiting, world_of, write};
use crate::sync::Owner;
use crate::world::{Ask, Reply, World, now_ms};
use cbor::Cid;
use server::{Blob, Job, Staged, Step};
use store::Reads;

pub const HOUR: u64 = 3_600_000;
/// As large as a blob can be here
const LARGE: usize = 100_000;

fn large(byte: u8) -> Vec<u8> {
    vec![byte; LARGE]
}

/// Uploads so many of the largest, and the first byte of each is one more than that of the last.
#[track_caller]
fn fill(world: &World, owner: &Owner, first: u8, count: u8) {
    for byte in first..first + count {
        owner.upload(world, "text/plain", &large(byte)).ok();
    }
}

/// The same account by one of its app passwords.
fn program(world: &World, owner: &Owner, name: &str) -> Owner {
    app_password(world, &owner.did, name, &format!("{name}-pass"), false);
    let session = go(world, &sign_in(&owner.did, &format!("{name}-pass"))).ok();
    Owner { did: owner.did.clone(), number: owner.number, token: session.at("accessJwt") }
}

fn revoke(owner: &Owner, name: &str) -> Ask {
    Ask::post("com.atproto.server.revokeAppPassword", &format!(r#"{{"name":"{name}"}}"#)).bearer(&owner.token)
}

/// Where the owner takes a new password, and only has to send it.
fn to_reset(world: &World) -> Ask {
    go(world, &request_reset("alice@example.com")).ok();
    reset(&mailed(world, "password reset"), "a-new-pass")
}

fn again(world: &World, owner: &Owner) -> Owner {
    let session = go(world, &sign_in(&owner.did, "a-new-pass")).ok();
    Owner { did: owner.did.clone(), number: owner.number, token: session.at("accessJwt") }
}

/// Runs it until its batch is written, and leaves the rest undone, as a crash would.
#[track_caller]
fn commit(world: &World, ask: &Ask) -> Job {
    let mut job = ask.job();
    let mut reads = Reads::Cached;
    loop {
        match job.run(&world.server, reads) {
            Step::Commit(_, response) => {
                assert_eq!(response.status, 200);
                return job;
            }
            Step::Cold => reads = Reads::Wait,
            Step::Hash(question) => {
                let server::Hashing::Make { password, salt } = &question else { panic!("it checks a password") };
                let made = server::Hashed::Made(crate::accounts::steps::quick_hash(password, salt));
                job.hashed(question, made);
            }
            _ => panic!("it needs something else"),
        }
    }
}

pub fn files(world: &World, owner: &Owner) -> usize {
    std::fs::read_dir(world.server.config.blobs.join(owner.number.to_string())).unwrap().count()
}

fn has_row(world: &World, owner: &Owner, cid: &Cid) -> bool {
    row(world, owner.number, &row_key(cid)).is_some()
}

#[track_caller]
pub fn is_full(reply: Reply) {
    reply.is(400, "TooManyBlobs", TOO_MANY);
}

#[test]
fn each_password_has_its_own_room() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let (phone, tablet) = (program(&world, &alice, "phone"), program(&world, &alice, "tablet"));
    fill(&world, &phone, 0, 20);
    is_full(phone.upload(&world, "text/plain", b"!"));
    // Another session with the same password has no room of its own.
    let session = go(&world, &sign_in(&alice.did, "phone-pass")).ok();
    is_full(world.ask(&Ask::upload(UPLOAD, "text/plain", b"!").bearer(&session.at("accessJwt"))));
    fill(&world, &alice, 20, 20);
    is_full(alice.upload(&world, "text/plain", b"!"));
    assert_eq!(staged(&world, &alice), (40, 4_000_000, 40));
    // All together have twice as much.
    is_full(tablet.upload(&world, "text/plain", b"!"));
    // A record frees the place of whoever uploaded what it names, whoever writes it.
    write(&world, &alice, "a", &[(cid_of(&large(0)), LARGE)]).ok();
    is_full(alice.upload(&world, "text/plain", b"!"));
    tablet.upload(&world, "text/plain", b"!").ok();
    phone.upload(&world, "text/plain", b"?").ok();
    let mut counts: Vec<(u64, u64)> = waiting(&world, &alice).iter().map(|one| (one.1, one.2)).collect();
    counts.sort();
    assert_eq!(counts, [(1, 1), (20, 1_900_001), (20, 2_000_000)]);
    // So it is with small ones.
    is_full(tablet.upload(&world, "text/plain", &large(40)));
}

#[test]
fn each_password_has_a_thousand_and_all_have_two() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let (phone, tablet) = (program(&world, &alice, "phone"), program(&world, &alice, "tablet"));
    alice.upload(&world, "text/plain", b"1").ok();
    phone.upload(&world, "text/plain", b"two").ok();
    tablet.upload(&world, "text/plain", b"three").ok();
    let begun = Staged::read(&row(&world, alice.number, b"b/").unwrap()).unwrap();
    // As if they had put up more.
    let set = |own: u64, phone: u64, tablet: u64| {
        let mut staged = begun.clone();
        for one in &mut staged.waiting {
            one.count = [own, phone, tablet][one.bytes as usize / 2];
            // Enough for any that goes, or they would be counted anew.
            one.bytes += 1000;
        }
        put(&world, alice.number, vec![(b"b/".to_vec(), Some(staged.write()))]);
    };
    let is_over = |owner: &Owner, bytes: &[u8]| owner.upload(&world, "text/plain", bytes).status == 400;
    set(1, 999, 2);
    assert!(!is_over(&phone, b"four") && is_over(&phone, b"five") && !is_over(&alice, b"five"));
    // Another one may have more than it can, if the operator has set the largest size to less since. That is not the owner's doing.
    set(1, 1500, 2);
    assert!(!is_over(&alice, b"six") && is_over(&phone, b"seven"));
    set(999, 999, 1);
    assert!(!is_over(&tablet, b"seven") && is_over(&tablet, b"eight") && is_over(&alice, b"eight") && is_over(&phone, b"eight"));
    // One that another password has put up changes hands, and all together have no more by that. But the other one has.
    assert!(!is_over(&alice, b"two") && is_over(&alice, b"four"));
    assert!(!is_over(&phone, b"two"));
}

#[test]
fn a_new_password_ends_what_the_old_one_put_up() {
    for is_operators in [false, true] {
        let world = World::new();
        let alice = Owner::new(&world, "alice");
        let phone = program(&world, &alice, "phone");
        alice.upload(&world, "text/plain", b"in a post").ok();
        write(&world, &alice, "a", &[(cid_of(b"in a post"), 9)]).ok();
        fill(&world, &alice, 0, 20);
        fill(&world, &phone, 20, 19);
        let from_operator = format!(r#"{{"did":"{}","password":"a-new-pass"}}"#, alice.did);
        let ask = if is_operators { Ask::post("com.atproto.admin.updateAccountPassword", &from_operator).admin() } else { to_reset(&world) };
        // Whoever has a session goes on until the last moment.
        let mut late = Ask::upload(UPLOAD, "text/plain", b"late").bearer(&phone.token).job();
        assert!(matches!(late.run(&world.server, Reads::Cached), Step::Keep));
        assert!(late.keep(&world.server));
        let mut job = commit(&world, &ask);
        assert!(job.needs_cleaning());
        // Even before anything is removed there is room again, for as much as before.
        let alice = again(&world, &alice);
        fill(&world, &alice, 40, 20);
        is_full(alice.upload(&world, "text/plain", b"!"));
        assert_eq!(staged(&world, &alice), (59, 5_900_000, 59));
        world.finish(&mut late, Reads::Cached).is(400, "ExpiredToken", "Token has been revoked");
        job.clean(&world.server);
        assert_eq!(staged(&world, &alice), (20, 2_000_000, 20));
        assert_eq!((all(&world, &alice), files(&world, &alice), rows(&world, alice.number, "f/").len()), (2_000_009, 21, 21));
        assert!(!has_row(&world, &alice, &cid_of(&large(0))) && has_row(&world, &alice, &cid_of(&large(40))));
        write(&world, &alice, "b", &[(cid_of(&large(0)), LARGE)]).is(400, "BlobNotFound", &format!("Could not find blob: {}", cid_of(&large(0)).to_text()));
        write(&world, &alice, "b", &[(cid_of(&large(40)), LARGE)]).ok();
    }
}

#[test]
fn a_revoked_app_password_ends_what_it_put_up() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let (phone, tablet) = (program(&world, &alice, "phone"), program(&world, &alice, "tablet"));
    fill(&world, &alice, 0, 5);
    fill(&world, &phone, 5, 20);
    fill(&world, &tablet, 25, 15);
    is_full(alice.upload(&world, "text/plain", b"!"));
    let mut job = commit(&world, &revoke(&alice, "phone"));
    // It counts for nobody from that moment on.
    fill(&world, &alice, 40, 15);
    is_full(alice.upload(&world, "text/plain", b"!"));
    job.clean(&world.server);
    assert_eq!((staged(&world, &alice), all(&world, &alice)), ((35, 3_500_000, 35), 3_500_000));
    assert_eq!((files(&world, &alice), rows(&world, alice.number, "f/").len()), (35, 35));
    // Another one with the same name is another one.
    let phone = program(&world, &alice, "phone");
    fill(&world, &phone, 60, 5);
    world.ask(&revoke(&alice, "tablet")).ok();
    assert_eq!(staged(&world, &alice), (25, 2_500_000, 25));
    fill(&world, &phone, 65, 15);
}

/// Bluesky's app hands a token to the service that takes its videos, and that one uploads them.
#[test]
fn a_service_counts_for_the_password_behind_its_token() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let phone = program(&world, &alice, "phone");
    let service = |owner: &Owner| {
        let made = go(&world, &Ask::get("com.atproto.server.getServiceAuth", &format!("aud=did:web:pds.test&lxm={UPLOAD}")).bearer(&owner.token)).ok();
        Owner { did: owner.did.clone(), number: owner.number, token: made.at("token") }
    };
    fill(&world, &service(&phone), 0, 19);
    fill(&world, &phone, 19, 1);
    is_full(service(&phone).upload(&world, "text/plain", b"!"));
    fill(&world, &service(&alice), 20, 19);
    fill(&world, &alice, 39, 1);
    is_full(alice.upload(&world, "text/plain", b"!"));
    world.ask(&revoke(&alice, "phone")).ok();
    assert_eq!(staged(&world, &alice), (20, 2_000_000, 20));
    world.ask(&to_reset(&world)).ok();
    assert_eq!(staged(&world, &alice), (0, 0, 0));
}

/// The owner and a program may upload the same picture, and then it must not go with the program, whoever was first. Of two programs the last one has it.
#[test]
fn an_upload_that_comes_with_two_passwords() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let (phone, tablet) = (program(&world, &alice, "phone"), program(&world, &alice, "tablet"));
    for (owner, bytes) in [(&phone, b"one"), (&alice, b"one"), (&alice, b"two"), (&phone, b"two"), (&tablet, b"six"), (&phone, b"six"), (&phone, b"ten"), (&tablet, b"ten")] {
        owner.upload(&world, "text/plain", bytes).ok();
    }
    let mut counts: Vec<u64> = waiting(&world, &alice).iter().map(|one| one.1).collect();
    counts.sort();
    assert_eq!((staged(&world, &alice), counts, all(&world, &alice)), ((4, 12, 4), vec![1, 1, 2], 12));
    world.ask(&revoke(&alice, "phone")).ok();
    let left = [b"one", b"two", b"six", b"ten"].map(|bytes| (has_row(&world, &alice, &cid_of(bytes)), alice.file(&world, &cid_of(bytes)).exists()));
    assert_eq!(left, [(true, true), (true, true), (false, false), (true, true)]);
    // It can be sent again.
    tablet.upload(&world, "text/plain", b"six").ok();
    assert_eq!((staged(&world, &alice), all(&world, &alice)), ((4, 12, 4), 12));
}

/// Its time begins anew also if it stays with another password.
#[test]
fn a_program_sends_what_the_owner_has() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let phone = program(&world, &alice, "phone");
    alice.upload(&world, "text/plain", b"hers").ok();
    let key = row_key(&cid_of(b"hers"));
    let old = Blob { created: 1, ..Blob::read(&row(&world, alice.number, &key).unwrap()).unwrap() };
    alice.meta(&world, &key, Some(old.write()));
    phone.upload(&world, "text/plain", b"hers").ok();
    let new = Blob::read(&row(&world, alice.number, &key).unwrap()).unwrap();
    assert!(new.created > 1 && new.by == old.by && new.is_temporary);
}

/// A session ends with a takedown too, and so does what it put up.
#[test]
fn a_takedown_of_the_account_ends_what_waits() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    alice.upload(&world, "text/plain", b"hello").ok();
    world.ask(&order(&alice.did, r#""deactivated":{"applied":true}"#)).ok();
    assert_eq!(staged(&world, &alice).0, 1);
    world.ask(&order(&alice.did, DOWN)).ok();
    assert_eq!((staged(&world, &alice), all(&world, &alice)), ((0, 0, 0), 0));
}

/// The process ends between the batch and the files. The next one looks for what is left, and leaves alone what isn't over.
#[test]
fn a_crash_before_they_are_removed() {
    let world = World::new();
    let (alice, bob) = (Owner::new(&world, "alice"), Owner::new(&world, "bob"));
    let phone = program(&world, &alice, "phone");
    // More than are looked at together, before and after
    for i in 0..110u32 {
        bob.upload(&world, "text/plain", &i.to_le_bytes()).ok();
    }
    next_ms();
    alice.upload(&world, "text/plain", b"hers").ok();
    for i in 0..230u32 {
        phone.upload(&world, "text/plain", &i.to_le_bytes()).ok();
    }
    drop(commit(&world, &revoke(&alice, "phone")));
    assert_eq!(staged(&world, &alice), (231, 924, 341));
    let synced = std::cell::Cell::new(0);
    let sync = |ticket| {
        synced.set(synced.get() + 1);
        world.server.store.when_durable(ticket, Box::new(|_| {}));
        assert_eq!(world.server.store.standin_waiting(), 1);
    };
    // Only the first batch is on disk before the end.
    let server = world.server.clone();
    let hold = Box::new(move || server.store.standin_hold());
    let server = world.server.clone();
    world.server.store.standin_meanwhile(Box::new(move || server.store.standin_meanwhile(hold)));
    server::clear_staged(&world.server, &sync);
    world.server.store.standin_sync();
    // Their files go after the last batch is on disk, so one wait is enough.
    assert_eq!((staged(&world, &alice), files(&world, &alice), synced.get()), ((1, 4, 111), 1, 1));
    assert_eq!((staged(&world, &bob).0, files(&world, &bob)), (110, 110));
    assert_eq!(waiting(&world, &alice).len(), 1);
    server::clear_staged(&world.server, &|_| panic!("nothing is left"));
}

/// They are all notes about its uploads, whichever password those came with.
#[test]
fn a_deleted_account_leaves_no_notes() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let (phone, tablet) = (program(&world, &alice, "phone"), program(&world, &alice, "tablet"));
    alice.upload(&world, "text/plain", b"hers").ok();
    tablet.upload(&world, "text/plain", b"!").ok();
    // More than are looked at together
    for i in 0..110u32 {
        phone.upload(&world, "text/plain", &i.to_le_bytes()).ok();
    }
    go(&world, &Ask::poke("com.atproto.server.requestAccountDelete").bearer(&alice.token)).ok();
    let body = format!(r#"{{"did":"{}","password":"alice-pass","token":"{}"}}"#, alice.did, mailed(&world, "account deletion"));
    assert_eq!(rows(&world, 0, "b/").len(), 112);
    world.ask(&Ask::post("com.atproto.server.deleteAccount", &body)).ok();
    assert!(rows(&world, 0, "b/").is_empty());
}

/// Others go on while they are removed, and nothing is counted twice or not at all.
#[test]
fn others_write_while_they_are_removed() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let phone = program(&world, &alice, "phone");
    for i in 0..150u32 {
        phone.upload(&world, "text/plain", &i.to_le_bytes()).ok();
    }
    let job = commit(&world, &revoke(&alice, "phone"));
    drop(job);
    // One that is to be removed gets a record, and one is uploaded again, right before the first batch.
    let mut first = [0, 1].map(|i: u32| i.to_le_bytes());
    first.sort_by_key(|bytes| cid_of(bytes).to_text());
    let named = format!(r#"{{"$type":"blob","ref":{{"$link":"{}"}},"mimeType":"text/plain","size":4}}"#, cid_of(&first[0]).to_text());
    let body = format!(r#"{{"repo":"{}","collection":"test.a.record","rkey":"a","record":{{"$type":"test.a.record","files":[{named}]}}}}"#, alice.did);
    let mut post = Ask::post("com.atproto.repo.createRecord", &body).bearer(&alice.token).job();
    let mut upload = Ask::upload(UPLOAD, "text/plain", &first[1]).bearer(&alice.token).job();
    assert!(matches!(upload.run(&world.server, Reads::Cached), Step::Keep) && upload.keep(&world.server));
    let server = world.server.clone();
    world.server.store.standin_meanwhile(Box::new(move || {
        assert!(matches!(post.run(&server, Reads::Cached), Step::Commit(..)));
        assert!(matches!(upload.run(&server, Reads::Cached), Step::Commit(..)));
    }));
    server::clear_staged(&world.server, &|_| {});
    assert_eq!((staged(&world, &alice), all(&world, &alice), files(&world, &alice)), ((1, 4, 1), 8, 2));
    assert!(first.iter().all(|bytes| has_row(&world, &alice, &cid_of(bytes)) && alice.file(&world, &cid_of(bytes)).exists()));
}

/// Whoever uploads all the time comes before every batch that is large. So they go in small ones then, and in large ones again after that.
#[test]
fn others_keep_coming_first() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let phone = program(&world, &alice, "phone");
    for i in 0..110u32 {
        phone.upload(&world, "text/plain", &i.to_le_bytes()).ok();
    }
    drop(commit(&world, &revoke(&alice, "phone")));
    let before = world.server.store.standin_submits();
    world.server.store.standin_conflicts(7);
    server::clear_staged(&world.server, &|_| {});
    assert_eq!((staged(&world, &alice), files(&world, &alice)), ((0, 0, 0), 0));
    // 1, 1, 3, 6, 12, 25, 50 and the other 12
    assert_eq!(world.server.store.standin_submits() - before, 7 + 8);
    // But it doesn't try for ever.
    let tablet = program(&world, &alice, "tablet");
    tablet.upload(&world, "text/plain", b"!").ok();
    drop(commit(&world, &revoke(&alice, "tablet")));
    world.server.store.standin_conflicts(1000);
    server::clear_staged(&world.server, &|_| {});
    world.server.store.standin_conflicts(0);
    assert_eq!(files(&world, &alice), 1);
}

/// The process ends when only some of them are gone, here because the store takes no more. The next one still knows whose uploads are left.
#[test]
fn an_end_halfway() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let phone = program(&world, &alice, "phone");
    for i in 0..110u32 {
        phone.upload(&world, "text/plain", &i.to_le_bytes()).ok();
    }
    drop(commit(&world, &revoke(&alice, "phone")));
    let server = world.server.clone();
    let second = Box::new(move || server.store.standin_full(true));
    let server = world.server.clone();
    world.server.store.standin_meanwhile(Box::new(move || server.store.standin_meanwhile(second)));
    server::clear_staged(&world.server, &|_| {});
    world.server.store.standin_full(false);
    assert_eq!((staged(&world, &alice), files(&world, &alice)), ((10, 40, 10), 10));
    server::clear_staged(&world.server, &|_| {});
    assert_eq!((staged(&world, &alice), files(&world, &alice)), ((0, 0, 0), 0));
}

/// The row of the account's uploads as an older program reads it and writes it again. It can't do without the first two.
fn written_before(world: &World, owner: &Owner) {
    let Some(row) = row(world, owner.number, b"b/") else { return };
    let map = cbor::decode(&row, &cbor::Limits::RECORD).unwrap_or_else(|_| panic!("a broken row"));
    let numbers = ["count", "bytes", "all"].map(|name| (name.to_string(), map.get(name).unwrap().clone()));
    let mut older = Vec::new();
    cbor::encode(&cbor::map(numbers.to_vec()).unwrap(), &mut older);
    owner.meta(world, b"b/", Some(older));
}

/// What `b/` should say, by the rows of the blobs.
fn by_the_rows(world: &World, owner: &Owner) -> (Vec<(String, u64, u64)>, i64) {
    let (mut waiting, mut all) = (std::collections::BTreeMap::<String, (u64, u64)>::new(), 0);
    for (key, value) in rows(world, owner.number, "f/") {
        let blob = Blob::read(&value).unwrap();
        // That is what counts: what is on the disk.
        if owner.file(world, &Cid::from_text(&key[2..]).unwrap()).exists() {
            all += blob.size as i64;
        }
        if blob.is_temporary {
            let one = waiting.entry(blob.by.unwrap_or_else(|| "nobody".into())).or_default();
            *one = (one.0 + 1, one.1 + blob.size);
        }
    }
    (waiting.into_iter().map(|(by, (count, bytes))| (by, count, bytes)).collect(), all)
}

#[track_caller]
fn is_right(world: &World, owner: &Owner) {
    let mut waiting = waiting(world, owner);
    waiting.sort();
    assert_eq!((waiting, all(world, owner)), by_the_rows(world, owner));
}

/// The older program takes an upload of a blob that waits already. It leaves `by` out, and the row of the account as it is.
fn sent_again(world: &World, owner: &Owner, cid: &Cid) {
    let blob = Blob::read(&row(world, owner.number, &row_key(cid)).unwrap()).unwrap();
    let note = |created: u64| format!("b/{created:016x}/{}/{}", owner.number, cid.to_text()).into_bytes();
    put(world, 0, vec![(note(blob.created), None), (note(blob.created + 1), Some(Vec::new()))]);
    owner.meta(world, &row_key(cid), Some(Blob { by: None, created: blob.created + 1, ..blob }.write()));
}

/// An operator goes back to an older program and then comes here again. That one counts all as one, leaves `by` out of the rows that it writes, and removes nothing when a password
/// ends. Whatever it has written, what counts for whom is right again, and all goes that has to.
#[test]
fn an_older_program_in_between() {
    // Which rows it has written: none, the account's, some of the blobs', or both. And whether more is uploaded here before the end.
    for case in 0..8 {
        let (is_counted, are_sent, are_more) = (case & 1 > 0, case & 2 > 0, case & 4 > 0);
        for end in ["records", "one record", "time", "a password", "the account"] {
            let world = World::new();
            let alice = Owner::new(&world, "alice");
            let phone = program(&world, &alice, "phone");
            let mut of = Vec::new();
            for i in 0..6u32 {
                let who = if i % 2 == 0 { &alice } else { &phone };
                who.upload(&world, "text/plain", &i.to_le_bytes()).ok();
                of.push(cid_of(&i.to_le_bytes()));
            }
            // Two of the phone's and one of hers
            for cid in of.iter().skip(1).step_by(2).take(2).chain(&of[..1]).filter(|_| are_sent) {
                sent_again(&world, &alice, cid);
            }
            if is_counted {
                written_before(&world, &alice);
            }
            assert_eq!(staged(&world, &alice), (6, 24, 6));
            if are_more {
                alice.upload(&world, "text/plain", b"more").ok();
                phone.upload(&world, "text/plain", b"else").ok();
                of.extend([cid_of(b"more"), cid_of(b"else")]);
            }
            let mut left = of.len();
            match end {
                "records" => {
                    for (i, cid) in of.iter().enumerate() {
                        write(&world, &alice, &format!("r{i}"), &[(*cid, 4)]).ok();
                        // From the first that names one of those on
                        if is_counted || are_more || are_sent {
                            is_right(&world, &alice);
                        }
                    }
                }
                // Of those that go together some may be counted as their rows say and some not.
                "one record" => {
                    let all: Vec<_> = of.iter().map(|cid| (*cid, 4)).collect();
                    write(&world, &alice, "all", &all).ok();
                    is_right(&world, &alice);
                }
                "a password" => {
                    world.ask(&revoke(&alice, "phone")).ok();
                    // Those that it has written count for none, and so they stay. If they still counted for the password, the next round finds that, and the one after it nothing.
                    server::clear_staged(&world.server, &|_| {});
                    server::clear_staged(&world.server, &|_| panic!("nothing is left to do"));
                    left -= if are_sent { 1 } else { 3 } + are_more as usize;
                    assert_eq!(files(&world, &alice), left);
                    is_right(&world, &alice);
                    server::sweep_staged(&world.server, now_ms() + 7 * HOUR, &|_| {});
                    left = 0;
                }
                "the account" => {
                    go(&world, &Ask::poke("com.atproto.server.requestAccountDelete").bearer(&alice.token)).ok();
                    let body = format!(r#"{{"did":"{}","password":"alice-pass","token":"{}"}}"#, alice.did, mailed(&world, "account deletion"));
                    world.ask(&Ask::post("com.atproto.server.deleteAccount", &body)).ok();
                }
                _ => {
                    server::sweep_staged(&world.server, now_ms() + 7 * HOUR, &|_| {});
                    left = 0;
                }
            }
            assert_eq!(rows(&world, 0, "b/").len(), 0, "{end} {case}");
            if end != "the account" {
                assert_eq!((staged(&world, &alice), files(&world, &alice), all(&world, &alice)), ((0, 0, 0), left, 4 * left as i64), "{end} {case}");
            }
        }
    }
}

/// It knows nothing of a row without a file either. If it ends such a takedown, a row stays that says that the blob is here. The next upload makes that right, whatever came of it
/// there, and until then it counts for nothing.
#[test]
fn an_older_program_ends_a_takedown() {
    for (bytes, came) in [(b"was here".as_slice(), true), (b"never came", false)] {
        // What the owner did there: nothing, a record, an upload, or both
        for case in 0..4 {
            let (is_named, is_there) = (case & 1 > 0, case & 2 > 0);
            let world = World::new();
            let alice = Owner::new(&world, "alice");
            let (cid, size) = (cid_of(bytes), bytes.len());
            let delete = |rkey: &str| {
                let body = format!(r#"{{"repo":"{}","collection":"test.a.record","rkey":"{rkey}"}}"#, alice.did);
                world.ask(&Ask::post("com.atproto.repo.deleteRecord", &body).bearer(&alice.token)).ok();
            };
            // One that stays all the while
            alice.upload(&world, "text/plain", b"other").ok();
            if came {
                alice.upload(&world, "text/plain", bytes).ok();
                write(&world, &alice, "first", &[(cid, size)]).ok();
            }
            world.ask(&take(&alice.did, &cid.to_text(), DOWN)).ok();
            delete("first");
            let blob = Blob::read(&row(&world, alice.number, &row_key(&cid)).unwrap()).unwrap();
            assert!(blob.is_gone && !blob.is_counted());
            alice.meta(&world, &row_key(&cid), Some(Blob { is_gone: false, takedown: None, ..blob }.write()));
            if is_there {
                std::fs::write(alice.file(&world, &cid), bytes).unwrap();
            }
            if is_named {
                write(&world, &alice, "there", &[(cid, size)]).ok();
            }
            assert_eq!((staged(&world, &alice), all(&world, &alice)), ((1, 5, 1), 5));
            // Its record goes before anybody has uploaded it here.
            if is_named && !is_there {
                delete("there");
                assert!(row(&world, alice.number, &row_key(&cid)).is_none());
                assert_eq!((staged(&world, &alice), all(&world, &alice)), ((1, 5, 1), 5));
                write(&world, &alice, "there", &[(cid, size)]).is(400, "BlobNotFound", &format!("Could not find blob: {}", cid.to_text()));
                continue;
            }
            alice.upload(&world, "text/plain", bytes).ok();
            is_right(&world, &alice);
            assert_eq!(staged(&world, &alice).0, 1 + !is_named as u64);
            write(&world, &alice, "again", &[(cid, size)]).ok();
            is_right(&world, &alice);
            let query = format!("did={}&cid={}", alice.did, cid.to_text());
            assert_eq!(world.ask(&Ask::get("com.atproto.sync.getBlob", &query)).ok().status, 200);
            delete("again");
            delete("there");
            assert_eq!((staged(&world, &alice), all(&world, &alice), files(&world, &alice)), ((1, 5, 1), 5, 1));
        }
    }
}

/// Two threads do the same at the same time. The second one finds nothing more to do, and writes nothing.
#[test]
fn two_look_at_once() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let phone = program(&world, &alice, "phone");
    fill(&world, &phone, 0, 3);
    drop(commit(&world, &revoke(&alice, "phone")));
    let server = world.server.clone();
    world.server.store.standin_meanwhile(Box::new(move || server::clear_staged(&server, &|_| {})));
    let before = world.server.store.standin_submits();
    server::clear_staged(&world.server, &|_| panic!("the other one waits for the disk"));
    assert_eq!((staged(&world, &alice), files(&world, &alice)), ((0, 0, 0), 0));
    // That of the other, and the one that came too late
    assert_eq!(world.server.store.standin_submits() - before, 2);
}

/// Should the count ever be wrong, it ends with its password all the same, and nobody looks for more at each start.
#[test]
fn a_wrong_count_goes_too() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    alice.upload(&world, "text/plain", b"hers").ok();
    let mut staged_row = Staged::read(&row(&world, alice.number, b"b/").unwrap()).unwrap();
    staged_row.add(&Some("8".into()), 5);
    alice.meta(&world, b"b/", Some(staged_row.write()));
    server::clear_staged(&world.server, &|_| {});
    assert_eq!(staged(&world, &alice), (1, 4, 1));
}

/// If the store takes nothing, they stay for a while and count for nobody.
#[test]
fn a_store_that_is_full_keeps_them() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let phone = program(&world, &alice, "phone");
    fill(&world, &phone, 0, 20);
    let mut job = commit(&world, &revoke(&alice, "phone"));
    world.server.store.standin_full(true);
    job.clean(&world.server);
    world.server.store.standin_full(false);
    assert_eq!((staged(&world, &alice).0, files(&world, &alice)), (20, 20));
    fill(&world, &alice, 20, 20);
    let tablet = program(&world, &alice, "tablet");
    fill(&world, &tablet, 40, 20);
    is_full(tablet.upload(&world, "text/plain", b"!"));
    server::sweep_staged(&world.server, now_ms() + 7 * HOUR, &|_| {});
    assert_eq!((staged(&world, &alice), files(&world, &alice), all(&world, &alice)), ((0, 0, 0), 0, 0));
}

/// What a record names stays, also if an import brought that, and what is taken down leaves its takedown.
#[test]
fn what_has_to_stay_does() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let phone = program(&world, &alice, "phone");
    for bytes in [b"imported".as_slice(), b"bad", b"free", b"posted"] {
        phone.upload(&world, "text/plain", bytes).ok();
    }
    write(&world, &alice, "p", &[(cid_of(b"posted"), 6)]).ok();
    let posted = || Blob::read(&row(&world, alice.number, &row_key(&cid_of(b"posted"))).unwrap()).unwrap();
    assert_eq!((posted().is_temporary, posted().by), (false, None));
    alice.use_blob(&world, &cid_of(b"imported"), "test.a.record/a", alice.head(&world).rev);
    world.ask(&take(&alice.did, &cid_of(b"bad").to_text(), DOWN)).ok();
    world.ask(&revoke(&alice, "phone")).ok();
    let left = |bytes: &[u8]| {
        let left = row(&world, alice.number, &row_key(&cid_of(bytes))).map(|row| Blob::read(&row).unwrap());
        left.map(|blob| (blob.is_temporary, blob.by, blob.is_gone, alice.file(&world, &cid_of(bytes)).exists()))
    };
    assert_eq!((left(b"imported"), left(b"bad"), left(b"free")), (Some((false, None, false, true)), Some((false, None, true, false)), None));
    assert_eq!((staged(&world, &alice), all(&world, &alice)), ((0, 0, 0), 8 + 6));
    alice.upload(&world, "text/plain", b"bad").is(400, "InvalidRequest", "Blob has been takendown, cannot re-upload");
}

/// Uploads from before the rows said which password they came with. They count for none, and end after their time.
#[test]
fn uploads_from_before_count_for_nobody() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    fill(&world, &alice, 0, 20);
    let mut staged_row = Staged::read(&row(&world, alice.number, b"b/").unwrap()).unwrap();
    staged_row.waiting[0].by = None;
    put(&world, alice.number, vec![(b"b/".to_vec(), Some(staged_row.write()))]);
    for (key, value) in rows(&world, alice.number, "f/") {
        put(&world, alice.number, vec![(key.into_bytes(), Some(Blob { by: None, ..Blob::read(&value).unwrap() }.write()))]);
    }
    fill(&world, &alice, 20, 20);
    // One of them that comes again stays so.
    fill(&world, &alice, 0, 1);
    is_full(alice.upload(&world, "text/plain", b"!"));
    let mut counts: Vec<(String, u64, u64)> = waiting(&world, &alice);
    counts.sort();
    assert_eq!(counts, [("0".into(), 20, 2_000_000), ("nobody".into(), 20, 2_000_000)]);
    // They take nothing of what all passwords have together either.
    fill(&world, &program(&world, &alice, "phone"), 60, 20);
    world.ask(&to_reset(&world)).ok();
    assert_eq!(staged(&world, &alice), (20, 2_000_000, 20));
    server::sweep_staged(&world.server, now_ms() + 7 * HOUR, &|_| {});
    assert_eq!((staged(&world, &alice), files(&world, &alice)), ((0, 0, 0), 0));
}

/// The operator's limit is for all that the account has, and what goes with a password makes room there too.
#[test]
fn what_goes_makes_room_for_the_account() {
    let world = world_of(LARGE as u64 + 4);
    let alice = Owner::new(&world, "alice");
    let phone = program(&world, &alice, "phone");
    fill(&world, &phone, 0, 1);
    assert_eq!(alice.upload(&world, "text/plain", b"hello").at("error"), "AccountBlobsFull");
    world.ask(&revoke(&alice, "phone")).ok();
    fill(&world, &alice, 1, 1);
    // It is there already, so it takes no more, whoever sends it.
    let tablet = program(&world, &alice, "tablet");
    fill(&world, &tablet, 1, 1);
    assert_eq!(all(&world, &alice), LARGE as i64);
}

/// Nobody has to look at the blobs of an account for a password that has left nothing.
#[test]
fn an_end_without_uploads_reads_no_blobs() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let phone = program(&world, &alice, "phone");
    phone.upload(&world, "text/plain", b"hello").ok();
    write(&world, &phone, "a", &[(cid_of(b"hello"), 5)]).ok();
    alice.upload(&world, "text/plain", b"hers").ok();
    let before = world.server.store.standin_submits();
    world.ask(&revoke(&alice, "phone")).ok();
    // Only what the method itself writes
    assert_eq!(world.server.store.standin_submits(), before + 1);
    assert_eq!((staged(&world, &alice).0, files(&world, &alice)), (1, 2));
}

// ---- A takedown of what isn't here

#[test]
fn a_takedown_comes_before_the_upload() {
    let world = World::new();
    let (alice, bob) = (Owner::new(&world, "alice"), Owner::new(&world, "bob"));
    let cid = cid_of(b"bad");
    let show = || world.ask(&Ask::get("com.atproto.admin.getSubjectStatus", &format!("did={}&blob={}", alice.did, cid.to_text())).admin());
    let counts = || world.ask(&Ask::get("com.atproto.server.checkAccountStatus", "").bearer(&alice.token)).ok().at("importedBlobs");
    // One that is lifted before it was there leaves nothing, and writes nothing.
    let before = world.server.store.standin_submits();
    world.ask(&take(&alice.did, &cid.to_text(), UP)).ok();
    assert_eq!(world.server.store.standin_submits(), before);
    show().is(400, "NotFound", "Subject not found");
    assert!(rows(&world, alice.number, "f/").is_empty());

    world.ask(&take(&alice.did, &cid.to_text(), DOWN)).ok();
    assert_eq!((show().ok().at("takedown/applied"), show().ok().at("takedown/ref")), ("true".into(), "case 7".into()));
    alice.upload(&world, "text/plain", b"bad").is(400, "InvalidRequest", "Blob has been takendown, cannot re-upload");
    write(&world, &alice, "a", &[(cid, 3)]).is(400, "BlobNotFound", &format!("Could not find blob: {}", cid.to_text()));
    assert_eq!((counts(), all(&world, &alice), staged(&world, &alice)), ("0".into(), 0, (0, 0, 0)));
    // It is about this account.
    bob.upload(&world, "text/plain", b"bad").ok();
    // An import can bring a record that names it, and then nobody is asked to send it.
    alice.use_blob(&world, &cid, "test.a.record/a", alice.head(&world).rev);
    assert_eq!(counts(), "1");
    alice.upload(&world, "text/plain", b"bad").is(400, "InvalidRequest", "Blob has been takendown, cannot re-upload");

    world.ask(&take(&alice.did, &cid.to_text(), UP)).ok();
    show().is(400, "NotFound", "Subject not found");
    assert_eq!(counts(), "0");
    alice.upload(&world, "text/plain", b"bad").ok();
    assert_eq!(counts(), "1");
}

#[test]
fn a_takedown_and_an_upload_at_the_same_time() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let cid = cid_of(b"bad");
    let mut upload = Ask::upload(UPLOAD, "text/plain", b"bad").bearer(&alice.token).job();
    assert!(matches!(upload.run(&world.server, Reads::Cached), Step::Keep) && upload.keep(&world.server));
    // The upload is written between the takedown's look at the row and its batch.
    let server = world.server.clone();
    world.server.store.standin_meanwhile(Box::new(move || assert!(matches!(upload.run(&server, Reads::Cached), Step::Commit(..)))));
    world.ask(&take(&alice.did, &cid.to_text(), DOWN)).ok();
    let blob = Blob::read(&row(&world, alice.number, &row_key(&cid)).unwrap()).unwrap();
    assert!(blob.takedown.is_some() && !blob.is_gone && blob.size == 3 && alice.file(&world, &cid).exists());
    // And the other way round.
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let mut upload = Ask::upload(UPLOAD, "text/plain", b"bad").bearer(&alice.token).job();
    assert!(matches!(upload.run(&world.server, Reads::Cached), Step::Keep) && upload.keep(&world.server));
    world.ask(&take(&alice.did, &cid.to_text(), DOWN)).ok();
    world.finish(&mut upload, Reads::Cached).is(400, "InvalidRequest", "Blob has been takendown, cannot re-upload");
    assert!(!alice.file(&world, &cid).exists());
}

/// No upload has a CID like that of a record, and no account that isn't here has blobs.
#[test]
fn a_takedown_of_what_can_never_come() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let record = Cid::of(cbor::Codec::DagCbor, b"bad");
    world.ask(&take(&alice.did, &record.to_text(), DOWN)).ok();
    assert!(rows(&world, alice.number, "f/").is_empty());
    world.ask(&take("did:web:nobody.test", &cid_of(b"bad").to_text(), DOWN)).is(400, "NotFound", "Repo not found");
    change(&world, &alice.did, |account| account.deactivated = Some(1));
    world.ask(&take(&alice.did, &cid_of(b"bad").to_text(), DOWN)).ok();
    assert_eq!(rows(&world, alice.number, "f/").len(), 1);
}

/// The clock was a year ahead for a moment. What came then mustn't stay for a year, and it mustn't go at once either, as somebody may be about to name it in a record.
#[test]
fn an_upload_from_a_clock_that_was_ahead() {
    const YEAR: u64 = 365 * 24 * HOUR;
    let world = World::new();
    let (alice, bob) = (Owner::new(&world, "alice"), Owner::new(&world, "bob"));
    alice.upload(&world, "text/plain", b"hers").ok();
    let notes = || rows(&world, 0, "b/");
    let note = notes().remove(0).0;
    let [_, created, account, cid] = note.split('/').collect::<Vec<_>>()[..] else { panic!("{note}") };
    let created = u64::from_str_radix(created, 16).unwrap();
    let key = row_key(&Cid::of(cbor::Codec::Raw, b"hers"));
    let mut blob = server::Blob::read(&row(&world, alice.number, &key).unwrap()).unwrap();
    blob.created += YEAR;
    alice.meta(&world, &key, Some(blob.write()));
    let ahead = format!("b/{:016x}/{account}/{cid}", created + YEAR);
    put(&world, 0, vec![(note.clone().into_bytes(), None), (ahead.clone().into_bytes(), Some(vec![]))]);
    // One that is new and right goes before it.
    bob.upload(&world, "text/plain", b"his").ok();
    for hours in [0, 5] {
        server::sweep_staged(&world.server, now_ms() + hours * HOUR, &|_| panic!("nothing is deleted"));
        assert_eq!((files(&world, &alice), files(&world, &bob), notes().len()), (1, 1, 2));
    }
    // This process has seen six hours go by.
    server::sweep_staged(&world.server, now_ms() + 7 * HOUR, &|_| {});
    assert_eq!((files(&world, &alice), files(&world, &bob), notes().len()), (0, 0, 0));
}

/// The clock is behind for a moment, and what came a minute ago looks as if it were from far ahead. Or it was behind when that came, and it looks as old as that.
#[test]
fn an_upload_while_the_clock_is_behind() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    alice.upload(&world, "text/plain", b"hers").ok();
    for hours in [7, 24, 365 * 24] {
        server::sweep_staged(&world.server, now_ms() - hours * HOUR, &|_| panic!("nothing is deleted"));
    }
    let (note, key) = (rows(&world, 0, "b/").remove(0).0, row_key(&Cid::of(cbor::Codec::Raw, b"hers")));
    let [_, created, account, cid] = note.split('/').collect::<Vec<_>>()[..] else { panic!("{note}") };
    let behind = u64::from_str_radix(created, 16).unwrap() - 24 * HOUR;
    let mut blob = server::Blob::read(&row(&world, alice.number, &key).unwrap()).unwrap();
    blob.created = behind;
    alice.meta(&world, &key, Some(blob.write()));
    put(&world, 0, vec![(note.clone().into_bytes(), None), (format!("b/{behind:016x}/{account}/{cid}").into_bytes(), Some(vec![]))]);
    // Somebody has stopped the server, set the clock right, and started it again.
    server::sweep_staged(&world.server, now_ms(), &|_| panic!("nothing is deleted"));
    assert_eq!(files(&world, &alice), 1);
    server::sweep_staged(&world.server, now_ms() + 6 * HOUR, &|_| {});
    assert_eq!((files(&world, &alice), rows(&world, 0, "b/").len()), (0, 0));
}
