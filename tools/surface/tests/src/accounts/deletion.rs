//! How an account ends: a code by mail, and then nothing is left of it.

use super::mails::{TOO_SOON, age, mailed, mails, rest, someone};
use super::sessions::{app_password, go, is_down, number_of, refresh, sign_in};
use super::status::{meanwhile, news};
use super::signup::moving;
use super::steps::{Act, Stop, Stranger, change, fetched, put, row, rows, text, walk};
use crate::world::{Ask, World, now_ms};
use server::{Failure, Mailed, Step};
use std::fs;
use store::Reads;

const REQUEST: &str = "com.atproto.server.requestAccountDelete";
const DELETE: &str = "com.atproto.server.deleteAccount";
const MINUTE: u64 = 60 * 1000;

fn request(token: &str) -> Ask {
    Ask::poke(REQUEST).bearer(token)
}

pub fn delete(did: &str, password: &str, code: &str) -> Ask {
    Ask::post(DELETE, &format!(r#"{{"did":"{did}","password":"{password}","token":"{code}"}}"#))
}

#[track_caller]
fn code(world: &World) -> String {
    mailed(world, "account deletion")
}

#[test]
fn a_code_by_mail() {
    let world = World::new();
    let (made, did, token) = someone(&world, "alice");
    let asked = walk(&world, &request(&token), |_, _| Act::Go);
    assert_eq!((asked.reply.status, asked.reply.body.len(), asked.names()), (200, 0, vec!["POST egress".to_string()]));
    let first = code(&world);
    {
        let net = world.net.lock().unwrap();
        assert_eq!((text(&net.mails[0], "from"), text(&net.mails[0], "to")), ("pds@pds.test".into(), "alice@example.com".into()));
        let written = text(&net.mails[0], "text");
        assert!(written.contains("alice.pds.test") && written.contains("15 minutes") && !written.contains(&did));
    }
    // The next mail has the same one, and it has its whole time again. Once that is over a new one takes its place.
    let number = number_of(&world, &made);
    let kept = |world: &World| Mailed::read(&row(world, number, b"m/delete").unwrap()).unwrap();
    let before = kept(&world);
    assert!(now_ms() - before.created < 10_000);
    go(&world, &request(&token)).ok();
    assert_eq!(mails(&world), 1);
    age(&world, number, "m/delete", 14 * MINUTE);
    go(&world, &request(&token)).ok();
    assert_eq!((code(&world), &kept(&world).digest), (first.clone(), &before.digest));
    assert!(now_ms() - kept(&world).created < 10_000);
    age(&world, number, "m/delete", 15 * MINUTE);
    go(&world, &request(&token)).ok();
    assert_ne!(code(&world), first);
    assert!(kept(&world).digest != before.digest && rows(&world, number, "m/").len() == 1);
    go(&world, &delete(&did, "alice-pass", &first)).is(400, "InvalidToken", "Token is invalid");

    // Also for an account that is off, but not for one that is down, and not without an address.
    change(&world, &did, |account| account.deactivated = Some(1));
    age(&world, number, "m/delete", 2 * MINUTE);
    go(&world, &request(&token)).ok();
    change(&world, &did, |account| account.email = None);
    go(&world, &request(&token)).is(400, "InvalidRequest", "account does not have an email address");
    change(&world, &did, |account| account.takedown = Some("x".into()));
    is_down(&go(&world, &request(&token)));
    assert_eq!(mails(&world), 4);
}

#[test]
fn a_mail_that_does_not_go_out() {
    let world = World::new();
    let (made, _, token) = someone(&world, "alice");
    let number = number_of(&world, &made);
    let did = made.at("did");
    let has_code = |world: &World| row(world, number, b"m/delete").is_some();
    for answer in [Err(Failure::Other), Err(Failure::NoSuchName), fetched(400, ""), fetched(200, ""), fetched(502, "")] {
        walk(&world, &request(&token), |_, _| Act::Answer(answer.clone())).reply.is(500, "InternalServerError", "Internal Server Error");
        assert!(!has_code(&world));
        // Who knows whether it is there all the same
        walk(&world, &request(&token), |_, _| panic!("another mail is sent")).reply.is(429, "RateLimitExceeded", TOO_SOON);
        rest(&world);
    }
    walk(&world, &request(&token), |_, _| Act::Refuse).reply.is(503, "NotEnoughResources", "Not Enough Resources");
    rest(&world);

    // One mail for one request, however often the store says no after it.
    walk(&world, &request(&token), |_, stop| {
        if matches!(stop, Stop::Fetch(_)) {
            world.server.store.standin_conflicts(4);
            world.server.store.standin_cold(number);
        }
        Act::Go
    })
    .reply
    .ok();
    assert_eq!(mails(&world), 1);
    go(&world, &delete(&did, "alice-pass", &code(&world))).ok();

    // A server without mail says nothing, as the reference.
    let world = World::with(|config| config.mail_from = None);
    let (_, _, token) = someone(&world, "alice");
    let walked = walk(&world, &request(&token), |_, _| panic!("something is sent"));
    walked.reply.ok();
}

#[test]
fn what_it_takes_to_delete_an_account() {
    let world = World::new();
    let (made, did, token) = someone(&world, "alice");
    let (_, bobs, bobs_token) = someone(&world, "bob");
    app_password(&world, &did, "phone", "phone-pass", true);
    let wrong_code = |did: &str, password: &str, code: &str| go(&world, &delete(did, password, code)).is(400, "InvalidToken", "Token is invalid");
    let wrong_password = |password: &str, code: &str| {
        go(&world, &delete(&did, password, code)).is(401, "AuthenticationRequired", "Invalid did or password");
    };
    // Nobody asked for one yet.
    wrong_code(&did, "alice-pass", "AAAAA-AAAAA");
    wrong_code(&did, "alice-pass", "");
    go(&world, &request(&bobs_token)).ok();
    let bobs_code = code(&world);
    go(&world, &request(&token)).ok();
    let right = code(&world);
    wrong_code(&did, "alice-pass", "AAAAA-AAAAA");
    wrong_code(&did, "alice-pass", &bobs_code);
    wrong_code(&bobs, "bob-pass", &right);
    wrong_code(&did, "alice-pass", &right[..10]);
    // The password comes first, and an app password isn't it.
    for password in ["", "bob-pass", "phone-pass", "alice-pas"] {
        wrong_password(password, &right);
        wrong_password(password, "AAAAA-AAAAA");
    }
    let nobody = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
    go(&world, &delete(nobody, "alice-pass", &right)).is(400, "InvalidRequest", "account not found");
    // Before anybody looks for the account, and nobody hashes it.
    for (length, is_long) in [(512, false), (513, true)] {
        let walked = walk(&world, &delete(nobody, &"x".repeat(length), &right), |_, _| panic!("a password is hashed"));
        if is_long {
            walked.reply.is(401, "AuthenticationRequired", "Password too long. Consider resetting your password.");
        } else {
            walked.reply.is(400, "InvalidRequest", "account not found");
        }
    }
    // An account without a password
    let number = number_of(&world, &made);
    let stored = row(&world, number, b"p/");
    put(&world, number, vec![(b"p/".to_vec(), None)]);
    wrong_password("", &right);
    put(&world, number, vec![(b"p/".to_vec(), stored)]);

    // A code is good for 15 minutes, and one for something else never.
    let kept = row(&world, number, b"m/delete");
    age(&world, number, "m/delete", 15 * MINUTE);
    go(&world, &delete(&did, "alice-pass", &right)).is(400, "ExpiredToken", "Token is expired");
    wrong_code(&did, "alice-pass", "AAAAA-AAAAA");
    put(&world, number, vec![(b"m/delete".to_vec(), None), (b"m/confirm".to_vec(), kept.clone())]);
    wrong_code(&did, "alice-pass", &right);
    put(&world, number, vec![(b"m/delete".to_vec(), kept), (b"m/confirm".to_vec(), None)]);
    age(&world, number, "m/delete", 14 * MINUTE + 30_000);
    // One that is taken down stays, but only somebody who has the right to hears why.
    change(&world, &did, |account| account.takedown = Some("x".into()));
    wrong_password("bob-pass", &right);
    wrong_code(&did, "alice-pass", "AAAAA-AAAAA");
    is_down(&go(&world, &delete(&did, "alice-pass", &right)));
    change(&world, &did, |account| account.takedown = None);
    assert!(world.server.store.account(&did).is_some());
    // Small letters will do. An account that is off can go too.
    change(&world, &did, |account| account.deactivated = Some(1));
    go(&world, &delete(&did, "alice-pass", &right.to_lowercase())).ok();
    assert!(world.server.store.account(&did).is_none());
    go(&world, &delete(&did, "alice-pass", &right)).is(400, "InvalidRequest", "account not found");
    assert!(world.server.store.account(&bobs).is_some());
}

/// An upload has a note among the server's own rows, which has to go too, even one of an upload that comes at the same time.
#[test]
fn uploads_without_a_record_go_with_their_account() {
    let world = World::new();
    let (made, did, token) = someone(&world, "alice");
    let number = number_of(&world, &made);
    let upload = |bytes: &str| Ask::upload("com.atproto.repo.uploadBlob", "text/plain", bytes.as_bytes()).bearer(&token);
    // More than are read at a time, and most of them have a record.
    for i in 0..230 {
        world.ask(&upload(&i.to_string())).ok();
    }
    let blob = |i: u32| {
        let cid = cbor::Cid::of(cbor::Codec::Raw, i.to_string().as_bytes()).to_text();
        format!(r#"{{"$type":"blob","ref":{{"$link":"{cid}"}},"mimeType":"text/plain","size":{}}}"#, i.to_string().len())
    };
    let blobs: Vec<String> = (0..225).map(blob).collect();
    let record = format!(r#"{{"$type":"com.example.note","files":[{}]}}"#, blobs.join(","));
    let body = format!(r#"{{"repo":"{did}","collection":"com.example.note","record":{record}}}"#);
    world.ask(&Ask::post("com.atproto.repo.createRecord", &body).bearer(&token)).ok();
    assert_eq!(rows(&world, 0, "b/").len(), 5);
    go(&world, &request(&token)).ok();
    let mut late = upload("late").job();
    assert!(matches!(late.run(&world.server, Reads::Cached), Step::Keep));
    assert!(late.keep(&world.server));
    let server = world.server.clone();
    world.server.store.standin_meanwhile(Box::new(move || {
        assert!(matches!(late.run(&server, Reads::Cached), Step::Commit(..)));
    }));
    go(&world, &delete(&did, "alice-pass", &code(&world))).ok();
    assert!(world.server.store.view(number, Reads::Wait).is_none());
    assert_eq!(rows(&world, 0, "b/").len(), 0);
}

pub fn folder(world: &World, number: u32) -> std::path::PathBuf {
    world.server.config.blobs.join(number.to_string())
}

#[test]
fn nothing_is_left_of_an_account() {
    let world = World::new();
    let (made, did, token) = someone(&world, "alice");
    let (bob, bobs, bobs_token) = someone(&world, "bob");
    let (number, bobs_number) = (number_of(&world, &made), number_of(&world, &bob));
    for token in [&token, &bobs_token] {
        let blob = |bytes: &[u8]| world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "text/plain", bytes).bearer(token)).ok();
        blob(b"one");
        blob(b"two");
    }
    let note = format!(r#"{{"repo":"{did}","collection":"com.example.note","record":{{"$type":"com.example.note"}}}}"#);
    let write = Ask::post("com.atproto.repo.createRecord", &note).bearer(&token);
    world.ask(&write).ok();
    go(&world, &request(&token)).ok();
    assert_eq!(fs::read_dir(folder(&world, number)).unwrap().count(), 2);
    let others = rows(&world, 0, "").len();
    let gone = go(&world, &delete(&did, "alice-pass", &code(&world))).ok();
    assert_eq!(gone.body.len(), 0);

    assert!(world.server.store.view(number, Reads::Wait).is_none());
    assert!(!folder(&world, number).exists());
    assert_eq!(fs::read_dir(folder(&world, bobs_number)).unwrap().count(), 2);
    // Its handle, its address, and a note for each upload. Bob has all four.
    let left: Vec<String> = rows(&world, 0, "").into_iter().map(|row| row.0).collect();
    assert_eq!((left.len(), others), (4, 8));
    assert!(left[..2].iter().all(|key| key.starts_with("b/") && key.contains(&format!("/{bobs_number}/"))), "{left:?}");
    assert_eq!(left[2..], ["e/bob@example.com", "h/bob.pds.test"]);
    // Whoever reads all events hears only that, and that there was a Bob.
    assert_eq!(news(&world, &did, 4), ["#account deleted"]);
    assert_eq!(world.events().iter().filter(|event| matches!(event.1.get("did"), Some(cbor::Value::Text(did)) if *did == bobs)).count(), 3);

    // What its tokens still open: nothing.
    go(&world, &refresh(&made.at("refreshJwt"))).is(400, "InvalidRequest", &format!("Could not find user info for account: {did}"));
    world.ask(&write).is(403, "AccountNotFound", "Account not found");
    world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"one").bearer(&token)).is(403, "AccountNotFound", "Account not found");
    world.ask(&request(&token)).is(403, "AccountNotFound", "Account not found");
    go(&world, &sign_in("alice.pds.test", "alice-pass")).is(401, "AuthenticationRequired", "Invalid identifier or password");
    world.ask(&Ask::get("com.atproto.sync.getRepoStatus", &format!("did={did}"))).is(400, "RepoNotFound", &format!("Could not find repo for DID: {did}"));

    // Somebody else may have its names.
    let (next, next_did, next_token) = someone(&world, "alice");
    assert!(next_did != did && number_of(&world, &next) != number);
    assert_eq!(world.ask(&Ask::get("com.atproto.identity.resolveHandle", "handle=alice.pds.test")).ok().at("did"), next_did);
    go(&world, &request(&next_token)).ok();
    assert_eq!(rows(&world, number_of(&world, &next), "m/").len(), 1);
}

/// Its owner tries another server and is back a moment later. A token of the first account must not be one of the second, whatever happened to the first.
#[test]
fn a_did_that_comes_back() {
    for epoch in [None, Some(0), Some(3)] {
        let world = World::new();
        let stranger = Stranger::new(&world, "alice");
        let did = stranger.did.clone();
        let mut old = vec![go(&world, &moving(&stranger, "")).ok()];
        if let Some(epoch) = epoch {
            change(&world, &did, |account| account.epoch = epoch);
            old = vec![go(&world, &sign_in(&did, "alice-pass")).ok()];
        }
        let number = number_of(&world, &old[0]);
        let first = account_of(&world, number).epoch;
        go(&world, &request(&old[0].at("accessJwt"))).ok();
        go(&world, &delete(&did, "alice-pass", &code(&world))).ok();
        rest(&world);
        std::thread::sleep(std::time::Duration::from_millis(3));

        let new = go(&world, &moving(&stranger, "")).ok();
        let next = account_of(&world, number_of(&world, &new)).epoch;
        assert!(number_of(&world, &new) != number && next > first + 1 && now_ms() - next < 60_000, "{first} {next}");
        let make = |token: &str| go(&world, &Ask::post("com.atproto.server.createAppPassword", r#"{"name":"thief"}"#).bearer(token));
        for session in &old {
            make(&session.at("accessJwt")).is(400, "ExpiredToken", "Token has been revoked");
            super::sessions::is_revoked(&go(&world, &refresh(&session.at("refreshJwt"))));
        }
        make(&new.at("accessJwt")).ok();
        let again = go(&world, &refresh(&new.at("refreshJwt"))).ok();
        go(&world, &request(&again.at("accessJwt"))).ok();
    }
}

fn account_of(world: &World, number: u32) -> server::Account {
    server::Account::read(&row(world, number, b"a/").unwrap()).unwrap()
}

#[test]
fn an_account_that_changes_while_it_is_deleted() {
    let ready = || {
        let world = World::new();
        let (_, did, token) = someone(&world, "alice");
        go(&world, &request(&token)).ok();
        let ask = delete(&did, "alice-pass", &code(&world));
        (world, did, token, ask)
    };
    // A takedown that comes first counts.
    let (world, did, _, ask) = ready();
    let down = format!(r#"{{"subject":{{"$type":"com.atproto.admin.defs#repoRef","did":"{did}"}},"takedown":{{"applied":true}}}}"#);
    meanwhile(&world, &Ask::post("com.atproto.admin.updateSubjectStatus", &down).admin());
    is_down(&go(&world, &ask));
    assert!(world.server.store.account(&did).is_some());

    // The password too.
    let (world, did, _, ask) = ready();
    let number = world.server.store.account(&did).unwrap();
    let (store, other) = (world.server.clone(), row(&world, number, b"p/").unwrap().iter().rev().copied().collect::<Vec<u8>>());
    world.server.store.standin_meanwhile(Box::new(move || {
        let batch = store::Batch { expect: vec![], accounts: vec![], commits: vec![], meta: vec![(number, b"p/".to_vec(), Some(other))], deletions: vec![], events: vec![] };
        assert!(store.store.submit(batch).is_ok());
    }));
    let mut checks = 0;
    walk(&world, &ask, |_, _| {
        checks += 1;
        if checks == 1 { Act::Go } else { Act::Refuse }
    })
    .reply
    .is(503, "NotEnoughResources", "Not Enough Resources");
    assert!(world.server.store.account(&did).is_some());

    // Whoever writes at that moment finds no account.
    let (world, did, token, ask) = ready();
    let note = format!(r#"{{"repo":"{did}","collection":"com.example.note","record":{{"$type":"com.example.note"}}}}"#);
    let mut job = ask.job();
    let server::Step::Hash(question) = job.run(&world.server, Reads::Wait) else { panic!("no password is checked") };
    job.hashed(question, server::Hashed::Checked(true));
    let server = world.server.clone();
    world.server.store.standin_meanwhile(Box::new(move || {
        assert!(matches!(job.run(&server, Reads::Wait), server::Step::Commit(..)));
        job.clean(&server);
    }));
    world.ask(&Ask::post("com.atproto.repo.createRecord", &note).bearer(&token)).is(403, "AccountNotFound", "Account not found");
    assert_eq!(news(&world, &did, 0), ["#account deleted"]);
    // A store that says no first deletes it once.
    let (world, did, _, ask) = ready();
    world.server.store.standin_full(true);
    go(&world, &ask).is(503, "NotEnoughResources", "Not Enough Resources");
    world.server.store.standin_full(false);
    world.server.store.standin_conflicts(5);
    world.server.store.standin_cold(0);
    go(&world, &ask).ok();
    assert_eq!(news(&world, &did, 0), ["#account deleted"]);
}

#[test]
fn files_of_accounts_that_are_gone() {
    // An upload that wrote its file while the account was deleted leaves it behind.
    let world = World::new();
    let (made, did, token) = someone(&world, "alice");
    let number = number_of(&world, &made);
    go(&world, &request(&token)).ok();
    let ask = delete(&did, "alice-pass", &code(&world));
    let upload = Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"one").bearer(&token);
    let mut job = upload.job();
    assert!(matches!(job.run(&world.server, Reads::Wait), server::Step::Keep));
    go(&world, &ask).ok();
    assert!(job.keep(&world.server));
    world.finish(&mut job, Reads::Wait).is(403, "AccountNotFound", "Account not found");
    assert!(folder(&world, number).exists());
    // Another one finds that its folder has gone while it writes, and says the same.
    let (made, did, token) = someone(&world, "carol");
    go(&world, &request(&token)).ok();
    let ask = delete(&did, "carol-pass", &code(&world));
    let folder_of = folder(&world, number_of(&world, &made));
    for is_gone in [false, true] {
        let mut job = Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"two").bearer(&token).job();
        assert!(matches!(job.run(&world.server, Reads::Wait), server::Step::Keep));
        if is_gone {
            go(&world, &ask).ok();
        }
        fs::write(&folder_of, "in the place of a folder").unwrap();
        assert_eq!(job.keep(&world.server), is_gone);
        fs::remove_file(&folder_of).unwrap();
        if is_gone {
            world.finish(&mut job, Reads::Wait).is(403, "AccountNotFound", "Account not found");
        }
    }

    // The next start of the server finds it, and nothing else.
    let made = std::cell::RefCell::new(None);
    let next = World::with(|config| {
        for name in ["7", "20", "0", "x", "7x", "-7"] {
            fs::create_dir_all(config.blobs.join(name)).unwrap();
            fs::write(config.blobs.join(name).join("a"), b"a").unwrap();
        }
        *made.borrow_mut() = Some(config.blobs.clone());
    });
    let blobs = made.into_inner().unwrap();
    let mut left: Vec<String> = fs::read_dir(&blobs).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left, ["-7", "0", "7x", "x"]);
    drop(next);

    // One that has an account stays.
    let (made, _, token) = someone(&world, "bob");
    world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"one").bearer(&token)).ok();
    let folders = || fs::read_dir(&world.server.config.blobs).unwrap().count();
    assert_eq!(folders(), 2);
    world.server.files.sweep(&world.server.store);
    assert_eq!(folders(), 1);
    assert!(folder(&world, number_of(&world, &made)).exists());
}

#[test]
fn five_mails_an_hour() {
    let world = World::with(|config| config.has_rate_limits = true);
    let (made, did, token) = someone(&world, "alice");
    let (_, _, bobs) = someone(&world, "bob");
    for left in (0..5).rev() {
        let reply = go(&world, &request(&token)).ok();
        assert_eq!(reply.headers.get("ratelimit-remaining"), Some(left.to_string().as_str()));
        assert_eq!(reply.headers.get("ratelimit-policy"), Some("5;w=3600"));
        age(&world, number_of(&world, &made), "m/delete", 2 * MINUTE);
    }
    let mut elsewhere = request(&token);
    elsewhere.ip = "198.51.100.7".into();
    go(&world, &elsewhere).is(429, "RateLimitExceeded", "Rate Limit Exceeded");
    assert_eq!(mails(&world), 5);
    go(&world, &request(&bobs)).ok();
    // Nobody guesses a code or a password here.
    for count in 0..52 {
        let reply = walk(&world, &delete(&did, "wrong", "AAAAA-AAAAA"), |_, _| Act::Go).reply;
        assert_eq!(reply.status, if count < 50 { 401 } else { 429 }, "{count}");
    }
}
