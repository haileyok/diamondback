//! What a write does while the log's next file isn't there: it waits for that, but no longer than `PATIENCE`, and no thread waits with it. Which writes hear of it, and
//! for how long the file is missing, is the store's matter (crates/store/tools/tests).

use crate::accounts::sessions::{app_password, go, sign_in};
use crate::accounts::steps::{Act, Stop, walk};
use crate::moving::{CAR, Elsewhere, IMPORT, Records};
use crate::requests::{Sent, Site};
use crate::sync::Owner;
use crate::world::{Ask, Reply, World, reply};
use http::Answered;
use server::{Job, Step};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};
use store::Reads;

const PATIENCE: Duration = Duration::from_secs(5);
const NOTE: &str = "com.example.note";

/// A site with accounts, whose clients all come from addresses of their own.
struct Crowd {
    site: Site,
    owners: Vec<Owner>,
}

impl Crowd {
    fn new(count: usize) -> Crowd {
        let world = World::new();
        let owners = (0..count).map(|i| Owner::new(&world, &format!("owner{i}"))).collect();
        Crowd { site: Site::of(world), owners }
    }

    fn not_yet(&self, not_yet: bool) {
        self.site.world.server.store.standin_not_yet(not_yet);
    }

    fn post(&self, who: usize, nsid: &str, mime: &str, body: &[u8]) -> Receiver<Answered> {
        let (target, token) = (format!("/xrpc/{nsid}"), format!("Bearer {}", self.owners[who].token));
        let sent = Sent::post(&target, body).header("Content-Type", mime).header("Authorization", &token);
        self.site.begin(&sent.from(Some(&format!("192.0.2.{who}"))))
    }

    fn write(&self, who: usize, rkey: &str) -> Receiver<Answered> {
        let body = format!(r#"{{"repo":"{}","collection":"{NOTE}","rkey":"{rkey}","record":{{}}}}"#, self.owners[who].did);
        self.post(who, "com.atproto.repo.createRecord", "application/json", body.as_bytes())
    }

    fn get(&self, target: &str) -> Receiver<Answered> {
        self.site.begin(&Sent::get(&format!("/xrpc/{target}")))
    }

    fn records(&self, who: usize) -> usize {
        let list = format!("com.atproto.repo.listRecords?repo={}&collection={NOTE}&limit=100", self.owners[who].did);
        soon(self.get(&list), Duration::from_secs(20)).ok().text().matches("\"cid\"").count()
    }
}

/// The answer, if it comes within this time.
#[track_caller]
fn soon(answer: Receiver<Answered>, most: Duration) -> Reply {
    match answer.recv_timeout(most) {
        Ok(Answered::Response(response)) => reply(response),
        Ok(Answered::Upgrade(_)) => panic!("a WebSocket"),
        Err(_) => panic!("no answer in {most:?}"),
    }
}

fn is_busy(reply: &Reply) {
    reply.is(503, "NotEnoughResources", "Not Enough Resources");
}

/// Far more writes than there are threads, of all kinds. As long as they wait nobody else does: not on the event loop, not where rows are read from the disk, and
/// not where repositories are imported, which is a single thread.
#[test]
fn writes_wait_and_nobody_waits_with_them() {
    let crowd = Crowd::new(12);
    let store = &crowd.site.world.server.store;
    crowd.not_yet(true);
    let mut answers = Vec::new();
    for who in 0..10 {
        for i in 0..20 {
            answers.push(crowd.write(who, &format!("r{i}")));
        }
        answers.push(crowd.post(who, "com.atproto.repo.uploadBlob", "text/plain", format!("of {who}").as_bytes()));
    }
    let imports: Vec<_> = (0..4)
        .map(|who| {
            let records = Records::from([(format!("{NOTE}/imported"), vec![0xa0])]);
            crowd.post(who, IMPORT, CAR, &Elsewhere::with(&crowd.owners[who].did, &records).file())
        })
        .collect();
    let since = Instant::now();
    while since.elapsed() < Duration::from_millis(1500) {
        // It is in memory, so the event loop answers itself.
        assert!(crowd.get("com.atproto.server.describeServer").try_recv().is_ok());
        store.standin_cold(crowd.owners[11].number);
        assert_eq!(crowd.records(11), 0);
        soon(crowd.post(11, IMPORT, CAR, b"not a file"), Duration::from_secs(1)).is(400, "InvalidRequest", "the body isn't a CAR file of version 1");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(answers.iter().chain(&imports).all(|answer| answer.try_recv().is_err()));
    crowd.not_yet(false);
    for answer in answers {
        soon(answer, Duration::from_secs(20)).ok();
    }
    for answer in imports {
        assert_eq!(soon(answer, Duration::from_secs(20)).status, 200);
    }
    // Each has happened once. An import replaces what there is at that time, so it isn't known what it leaves.
    for who in 4..10 {
        assert_eq!(crowd.records(who), 20);
    }
    assert_eq!(crowd.records(11), 0);
}

/// The file never comes, and nobody says why. That is as if the store were full, but later. And if it is full, that is said at once.
#[test]
fn nobody_waits_for_long() {
    let crowd = Crowd::new(2);
    crowd.not_yet(true);
    let since = Instant::now();
    let (first, second) = (crowd.write(0, "a"), crowd.write(1, "a"));
    is_busy(&soon(first, Duration::from_secs(20)));
    is_busy(&soon(second, Duration::from_secs(20)));
    let took = since.elapsed();
    assert!(took >= PATIENCE && took < PATIENCE + Duration::from_secs(2), "{took:?}");
    crowd.not_yet(false);
    assert_eq!((crowd.records(0), crowd.records(1)), (0, 0));

    crowd.site.world.server.store.standin_full(true);
    let since = Instant::now();
    is_busy(&soon(crowd.write(0, "a"), Duration::from_secs(20)));
    assert!(since.elapsed() < Duration::from_secs(1));
    // Whoever waits when the disk turns out to be full hears it at the next try.
    crowd.site.world.server.store.standin_full(false);
    crowd.not_yet(true);
    let answer = crowd.write(0, "a");
    // Its next try is on a lane's thread, as it may take long. The timer has others to call.
    let (sender, tried) = std::sync::mpsc::channel();
    let name = move || sender.send(std::thread::current().name().unwrap_or("").to_string()).unwrap();
    crowd.site.world.server.store.standin_meanwhile(Box::new(name));
    let name = tried.recv_timeout(Duration::from_secs(20)).unwrap();
    assert!(name.starts_with("disk-"), "{name}");
    std::thread::sleep(Duration::from_millis(300));
    assert!(answer.try_recv().is_err());
    crowd.site.world.server.store.standin_full(true);
    is_busy(&soon(answer, Duration::from_secs(1)));
}

/// Runs it until it has to wait for the file.
#[track_caller]
fn until_later(world: &World, ask: &Ask) -> Job {
    let mut job = ask.job();
    let mut reads = Reads::Cached;
    loop {
        match world.run(&mut job, reads) {
            Step::Later(pause) => {
                assert!(pause > Duration::ZERO && pause < Duration::from_millis(100), "{pause:?}");
                return job;
            }
            Step::Cold => reads = Reads::Wait,
            _ => panic!("it doesn't wait"),
        }
    }
}

/// What happened while it waited counts for it, as for a request that comes now.
#[test]
fn a_write_that_waited_is_checked_anew() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    app_password(&world, &alice.did, "phone", "phone-pass", false);
    let phone = go(&world, &sign_in(&alice.did, "phone-pass")).ok().at("accessJwt");
    let write = |method: &str, token: &str, more: &str| {
        let body = format!(r#"{{"repo":"{}","collection":"{NOTE}","rkey":"a"{more}}}"#, alice.did);
        Ask::post(&format!("com.atproto.repo.{method}"), &body).bearer(token)
    };
    let store = &world.server.store;
    let waits = |ask: &Ask| {
        store.standin_not_yet(true);
        let job = until_later(&world, ask);
        store.standin_not_yet(false);
        job
    };

    // Somebody else makes the record first.
    let mut job = waits(&write("createRecord", &alice.token, r#","record":{"n":1}"#));
    let made = world.ask(&write("createRecord", &alice.token, r#","record":{"n":2}"#)).ok();
    let late = world.finish(&mut job, Reads::Wait);
    assert_eq!((late.status, late.at("error").as_str()), (400, "InvalidRequest"), "{}", late.text());

    // Or changes it, and then it isn't any more what the other one wanted to replace.
    let swap = format!(r#","swapRecord":"{}","record":{{"n":3}}"#, made.at("cid"));
    let mut job = waits(&write("putRecord", &alice.token, &swap));
    world.ask(&write("putRecord", &alice.token, r#","record":{"n":4}"#)).ok();
    let late = world.finish(&mut job, Reads::Wait);
    assert_eq!((late.status, late.at("error").as_str()), (400, "InvalidSwap"), "{}", late.text());

    // A commit goes on from the last one, whoever made that.
    let mut job = waits(&write("putRecord", &alice.token, r#","record":{"n":5}"#));
    let between = world.ask(&write("deleteRecord", &alice.token, "")).ok();
    let last = world.finish(&mut job, Reads::Wait).ok();
    assert!(last.at("commit/rev") > between.at("commit/rev"));
    assert_eq!(alice.head(&world).rev.to_text(), last.at("commit/rev"));

    // Its password has ended.
    let mut job = waits(&write("deleteRecord", &phone, ""));
    go(&world, &Ask::post("com.atproto.server.revokeAppPassword", r#"{"name":"phone"}"#).bearer(&alice.token)).ok();
    let late = world.finish(&mut job, Reads::Wait);
    assert_eq!((late.status, late.at("error").as_str()), (400, "ExpiredToken"), "{}", late.text());
    assert_eq!(alice.head(&world).rev.to_text(), last.at("commit/rev"));
}

/// The first batch of a sign-up is the row that remembers its DID, and the second one the account. Both wait, each as long as if it were the only one, and neither the DID nor the account is
/// made twice.
#[test]
fn a_sign_up_waits_twice() {
    let world = World::new();
    let body = r#"{"handle":"alice.pds.test","email":"alice@example.com","password":"alice-pass"}"#;
    world.server.store.standin_not_yet(true);
    let mut waited = [0, 0];
    let walked = walk(&world, &Ask::post("com.atproto.server.createAccount", body), |_, stop| {
        match stop {
            Stop::Later => {
                let is_known = world.net.lock().unwrap().asked.iter().any(|asked| asked.starts_with("POST"));
                waited[is_known as usize] += 1;
                if waited[is_known as usize] == 20 {
                    world.server.store.standin_not_yet(false);
                }
                std::thread::sleep(PATIENCE * 3 / 5 / 20);
            }
            stop if stop.is_post() => world.server.store.standin_not_yet(true),
            _ => {}
        }
        Act::Go
    });
    assert_eq!((walked.reply.status, walked.posts().len()), (200, 1), "{}", walked.reply.text());
    assert_eq!(waited, [20, 20], "{:?}", walked.names());
}
