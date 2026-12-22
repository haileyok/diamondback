//! What happens between a run's first look at the store and its commit. Where the store can't let something happen at just that
//! moment, two threads meet at about that point, again and again, each time a little earlier or later.

use super::sessions::app_row;
use super::status::{DOWN, order};
use super::steps::{alone, put, quick_hash, ready, row, rows, somebodys, walk, Act};
use crate::sync::Owner;
use crate::world::{Ask, Reply, World, reply, service};
use server::{Invite, Job, Step};
use std::sync::Barrier;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use store::{Batch, Reads};

const CREATE: &str = "com.atproto.server.createAccount";
const ROUNDS: u64 = 400;

fn sign_up(world: &World, name: &str, more: &str, stops: usize) -> Job {
    let body = format!(r#"{{"handle":"{name}.pds.test","email":"{name}@example.com","password":"{name}-pass"{more}}}"#);
    ready(world, &Ask::post(CREATE, &body), stops)
}

fn finish(world: &World, mut job: Job) -> Reply {
    loop {
        match job.run(&world.server, Reads::Cached) {
            Step::Answer(response) | Step::Commit(_, response) => return reply(response),
            // A tombstone
            Step::Fetch(question) => {
                let answer = super::steps::answer(world, &question);
                job.fetched(question, answer);
            }
            _ => panic!("it needs something else"),
        }
    }
}

/// How long the first of two takes, as far as we saw.
#[derive(Default)]
struct Pace(Duration);

impl Pace {
    /// Runs both at once, the second one a little later in each round, until it begins as the first one ends.
    fn meet<A: Send, B: Send>(&mut self, round: u64, first: impl FnOnce() -> A + Send, second: impl FnOnce() -> B + Send) -> (A, B) {
        let wait = self.0.mul_f64((round * 37 % 100) as f64 / 90.0);
        let start = Barrier::new(2);
        let (first, took, second) = std::thread::scope(|scope| {
            let first = scope.spawn(|| {
                start.wait();
                let begin = Instant::now();
                (first(), begin.elapsed())
            });
            start.wait();
            let begin = Instant::now();
            while begin.elapsed() < wait {
                std::hint::spin_loop();
            }
            let second = second();
            let (first, took) = first.join().unwrap();
            (first, took, second)
        });
        // One that the machine kept waiting says nothing.
        self.0 = if self.0.is_zero() { took } else { (self.0 * 7 + took.min(self.0 * 2)) / 8 };
        (first, second)
    }
}

/// A batch that only sets one row, if nobody else did since this moment.
fn claim(world: &World, key: &str, value: &[u8]) -> Batch {
    let version = world.server.store.view(0, Reads::Wait).unwrap().version();
    let key = key.as_bytes().to_vec();
    Batch {
        expect: vec![(0, key.clone(), version)],
        accounts: Vec::new(),
        commits: Vec::new(),
        meta: vec![(0, key, Some(value.to_vec()))],
        deletions: Vec::new(),
        events: Vec::new(),
    }
}

/// Both sides have to win sometimes, or the two never met.
#[track_caller]
fn assert_met(first: u64) {
    assert!(first > 0 && first < ROUNDS, "one side won {first} of {ROUNDS} rounds");
}

#[test]
fn a_name_that_somebody_takes_without_a_hold() {
    let world = World::new();
    let somebodys = somebodys(&world);
    let mut won = 0;
    let mut pace = Pace::default();
    for round in 0..ROUNDS {
        let name = format!("user{round}");
        let key = if round % 2 == 0 { format!("h/{name}.pds.test") } else { format!("e/{name}@example.com") };
        let job = sign_up(&world, &name, "", 3);
        let batch = claim(&world, &key, &somebodys);
        let (made, taken) = pace.meet(round, || finish(&world, job), || world.server.store.submit(batch).is_ok());
        assert_eq!(made.status == 200, !taken, "round {round}: {}", made.text());
        won += u64::from(taken);
        let row = row(&world, 0, key.as_bytes()).unwrap();
        assert_eq!(row.ends_with(b"somebody"), taken);
    }
    assert_met(won);
}

#[test]
fn a_use_that_is_spent_as_somebody_else_asks() {
    // The first is about to take a code's last use from the rows, and to let its hold go. Whoever comes at that moment must see
    // one or the other.
    let world = World::new();
    let mut pace = Pace::default();
    for round in 0..ROUNDS {
        let code = format!("code{round}");
        let invite = Invite { left: 1, is_disabled: false, owner: "admin".into(), by: "admin".into(), created: 0 };
        put(&world, 0, vec![(format!("i/{code}").into_bytes(), Some(invite.write()))]);
        let more = format!(r#","inviteCode":"{code}""#);
        let job = sign_up(&world, &format!("one{round}"), &more, 3);
        let body = format!(r#"{{"handle":"two{round}.pds.test","email":"two{round}@example.com"{more}}}"#);
        let (one, two) = pace.meet(round, || finish(&world, job), || walk(&world, &Ask::post(CREATE, &body), |_, _| Act::Go));
        one.ok();
        two.reply.is(400, "InvalidInviteCode", "Provided invite code not available");
        assert!(two.stops.is_empty(), "round {round}: {:?}", two.names());
        assert_eq!(rows(&world, 0, &format!("u/{code}\0")).len(), 1);
    }
    assert_eq!(world.net.lock().unwrap().plc.len() as u64, ROUNDS);
}

#[test]
fn a_use_that_is_spent_while_another_is_held() {
    // Of two uses one is held all the time, and the other goes from a hold to a row. Whoever read the row before that and asks
    // for a hold after it would find one hold for two uses.
    let world = World::new();
    let mut pace = Pace::default();
    for round in 0..5 * ROUNDS {
        let code = format!("code{round}");
        let invite = Invite { left: 2, is_disabled: false, owner: "admin".into(), by: "admin".into(), created: 0 };
        put(&world, 0, vec![(format!("i/{code}").into_bytes(), Some(invite.write()))]);
        let more = format!(r#","inviteCode":"{code}""#);
        let holder = sign_up(&world, &format!("holder{round}"), &more, 1);
        let job = sign_up(&world, &format!("one{round}"), &more, 3);
        let body = format!(r#"{{"handle":"two{round}.pds.test","email":"two{round}@example.com"{more}}}"#);
        let (one, two) = pace.meet(round, || finish(&world, job), || walk(&world, &Ask::post(CREATE, &body), |_, _| Act::Go));
        one.ok();
        two.reply.is(400, "InvalidInviteCode", "Provided invite code not available");
        assert!(two.stops.is_empty(), "round {round}: {:?}", two.names());
        drop(holder);
    }
}

#[test]
fn a_name_that_is_let_go_as_somebody_else_asks() {
    // Whoever finds the name free to hold sees that it has an owner now, and doesn't go to the directory for nothing.
    let world = World::new();
    let mut pace = Pace::default();
    for round in 0..ROUNDS {
        let name = format!("user{round}");
        let job = sign_up(&world, &name, "", 3);
        let ask = Ask::post(CREATE, &format!(r#"{{"handle":"{name}.pds.test","email":"other@example.com"}}"#));
        let (made, refused) = pace.meet(round, || finish(&world, job), || walk(&world, &ask, |_, _| Act::Go));
        made.ok();
        refused.reply.is(400, "InvalidRequest", &format!("Handle already taken: {name}.pds.test"));
        assert!(refused.stops.is_empty(), "round {round}: {:?}", refused.names());
    }
}

/// The first is about to be written, and that happens after each look that the second one takes at the server's rows. So the
/// second may know them from before and find what it asks for free to hold. It has to see that this is gone, and ask nobody for
/// anything. Returns how many looks it took while the first wasn't over.
fn ends_after_each_look(code: Option<u64>, holders: u64, second: &str, error: &str, message: &str) -> u32 {
    for nth in 1.. {
        let world = World::new();
        let more = if let Some(left) = code {
            let invite = Invite { left, is_disabled: false, owner: "admin".into(), by: "admin".into(), created: 0 };
            put(&world, 0, vec![(b"i/code".to_vec(), Some(invite.write()))]);
            r#","inviteCode":"code""#
        } else {
            ""
        };
        let others: Vec<Job> = (0..holders).map(|number| sign_up(&world, &format!("holder{number}"), more, 1)).collect();
        let mut first = sign_up(&world, "alice", more, 3);
        let (server, is_over) = (world.server.clone(), std::sync::Arc::new(AtomicBool::new(false)));
        let done = is_over.clone();
        world.server.store.standin_after_view(
            nth,
            Box::new(move || {
                assert!(matches!(first.run(&server, Reads::Cached), Step::Commit(..)));
                done.store(true, Ordering::Relaxed);
            }),
        );
        let walked = walk(&world, &Ask::post(CREATE, second), |_, _| Act::Go);
        walked.reply.is(400, error, message);
        assert!(walked.stops.is_empty(), "after look {nth}: {:?}", walked.names());
        drop(others);
        if !is_over.load(Ordering::Relaxed) {
            return nth - 1;
        }
    }
    unreachable!()
}

#[test]
fn whoever_may_hold_something_looks_again() {
    let same_handle = r#"{"handle":"alice.pds.test","email":"carol@example.com"}"#;
    let looks = ends_after_each_look(None, 0, same_handle, "InvalidRequest", "Handle already taken: alice.pds.test");
    assert_eq!(looks, 1);
    let same_email = r#"{"handle":"carol.pds.test","email":"alice@example.com"}"#;
    let looks = ends_after_each_look(None, 0, same_email, "InvalidRequest", "Email already taken: alice@example.com");
    assert_eq!(looks, 2);
    // A code's last use, alone or while others hold the other uses.
    let same_code = r#"{"handle":"carol.pds.test","email":"carol@example.com","inviteCode":"code"}"#;
    for holders in 0..3 {
        let message = "Provided invite code not available";
        let looks = ends_after_each_look(Some(holders + 1), holders, same_code, "InvalidInviteCode", message);
        assert_eq!(looks, 3, "{holders}");
    }
}

/// Signs in with `password` while `change` happens to the account. Afterwards nobody may have a session.
fn sign_in_during(password: &str, stops: usize, change: impl Fn(&World, u32) + Sync, restore: impl Fn(&World, u32)) {
    let world = World::new();
    let body = r#"{"handle":"alice.pds.test","email":"alice@example.com","password":"alice-pass"}"#;
    let did = walk(&world, &Ask::post(CREATE, body), |_, _| Act::Go).reply.ok().at("did");
    let number = world.server.store.account(&did).unwrap();
    // The change comes with the end of all sessions, as it does in the methods that make it.
    let end = |world: &World| {
        let mut rows: Vec<_> = rows(world, number, "s/").into_iter().map(|row| (row.0.into_bytes(), None)).collect();
        rows.push((b"z/unused".to_vec(), None));
        put(world, number, rows);
    };
    end(&world);
    let mut won = 0;
    let mut pace = Pace::default();
    for round in 0..ROUNDS {
        restore(&world, number);
        let ask = Ask::post("com.atproto.server.createSession", &format!(r#"{{"identifier":"{did}","password":"{password}"}}"#));
        let job = ready(&world, &ask, stops);
        let (made, _) = pace.meet(
            round,
            || {
                let mut job = job;
                match job.run(&world.server, Reads::Cached) {
                    Step::Commit(_, response) => reply(response).status,
                    Step::Answer(response) => reply(response).status,
                    // Another password is another question.
                    _ => 0,
                }
            },
            || {
                change(&world, number);
                end(&world);
            },
        );
        won += u64::from(made == 200);
        assert!(rows(&world, number, "s/").is_empty(), "round {round}: a session is left after {made}");
    }
    assert_met(won);
}

#[test]
fn an_app_password_that_is_revoked() {
    sign_in_during(
        "aaaa-bbbb-cccc-dddd",
        0,
        |world, number| put(world, number, vec![(b"w/phone".to_vec(), None)]),
        |world, number| {
            let did = &world.server.store.accounts_after(None, 1)[0].1;
            put(world, number, vec![(b"w/phone".to_vec(), Some(app_row(world, did, "aaaa-bbbb-cccc-dddd", false)))]);
        },
    );
}

#[test]
fn a_password_that_is_changed() {
    let set = |password: &'static str| {
        move |world: &World, number: u32| put(world, number, vec![(b"p/".to_vec(), Some(quick_hash(password, &[1; 16]).into_bytes()))])
    };
    sign_in_during("alice-pass", 1, set("another"), set("alice-pass"));
}

#[test]
fn an_account_that_is_taken_down() {
    let set = |takedown: Option<&'static str>| {
        move |world: &World, number: u32| {
            let mut account = server::Account::read(&row(world, number, b"a/").unwrap()).unwrap();
            account.takedown = takedown.map(str::to_string);
            put(world, number, vec![(b"a/".to_vec(), Some(account.write()))]);
        }
    };
    sign_in_during("alice-pass", 1, set(Some("x")), set(None));
}

/// Somebody else is faster, so the store refuses the batch and the request begins again. It then finds the account as it is, and not as it was when its token was first looked at.
#[test]
fn a_request_that_begins_again_looks_again() {
    let methods = [
        ("com.atproto.repo.createRecord", r#""repo":"DID","collection":"test.a.record","rkey":"mine","record":{"$type":"test.a.record"}"#),
        ("com.atproto.repo.putRecord", r#""repo":"DID","collection":"test.a.record","rkey":"mine","record":{"$type":"test.a.record"}"#),
        ("com.atproto.repo.deleteRecord", r#""repo":"DID","collection":"test.a.record","rkey":"first""#),
        ("com.atproto.repo.applyWrites", r#""repo":"DID","writes":[{"$type":"com.atproto.repo.applyWrites#create","collection":"test.a.record","rkey":"mine","value":{"$type":"test.a.record"}}]"#),
        ("app.bsky.actor.putPreferences", r#""preferences":[]"#),
    ];
    for (method, body) in methods {
        for change in ["another record", "off", "taken down", "another password"] {
            let world = World::with(|config| config.appview = Some(service("did:web:view.zz")));
            let alice = Owner::new(&world, "alice");
            alice.put(&world, "test.a.record/first", "first");
            let ask = Ask::post(method, &format!("{{{}}}", body.replace("DID", &alice.did))).bearer(&alice.token);
            let mut others = match change {
                "another record" => {
                    let body = format!(r#"{{"repo":"{}","collection":"test.a.record","rkey":"theirs","record":{{"$type":"test.a.record"}}}}"#, alice.did);
                    Ask::post("com.atproto.repo.createRecord", &body).bearer(&alice.token).job()
                }
                "off" => Ask::post("com.atproto.server.deactivateAccount", "{}").bearer(&alice.token).job(),
                "taken down" => order(&alice.did, DOWN).job(),
                _ => ready(&world, &Ask::post("com.atproto.admin.updateAccountPassword", &format!(r#"{{"did":"{}","password":"another-pass"}}"#, alice.did)).admin(), 1),
            };
            let server = world.server.clone();
            world.server.store.standin_meanwhile(Box::new(move || {
                assert!(matches!(alone(&server, &mut others), Step::Commit(..)));
            }));
            let reply = world.ask(&ask);
            let has = |rkey: &str| alice.view(&world).record(format!("test.a.record/{rkey}").as_bytes()).unwrap().is_some();
            let keys: Vec<&str> = ["first", "mine", "theirs"].into_iter().filter(|rkey| has(rkey)).collect();
            let is_refused = |status: u16, name: &str| {
                assert_eq!((reply.status, reply.at("error").as_str()), (status, name), "{method}, {change}");
                assert_eq!(keys, ["first"], "{method}, {change}");
            };
            let is_write = method.starts_with("com.atproto.repo.");
            match change {
                "taken down" => is_refused(401, "AccountTakedown"),
                "another password" => is_refused(400, "ExpiredToken"),
                "off" if is_write => is_refused(401, "AccountDeactivated"),
                _ => {
                    assert_eq!(reply.status, 200, "{method}, {change}: {}", reply.text());
                    let deleted = method.ends_with("deleteRecord");
                    let wanted = [("first", !deleted), ("mine", is_write && !deleted), ("theirs", change == "another record")];
                    assert!(keys.iter().eq(wanted.iter().filter(|key| key.1).map(|key| &key.0)), "{method}, {change}: {keys:?}");
                }
            }
        }
    }
}
