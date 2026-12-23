//! Invite codes. A DID can't be taken back from the PLC directory, so no more sign-ups may go there than a code has uses.

use super::orphans::settle;
use super::sessions::{account, go};
use super::signup::{alice, assert_settled, moving, operations};
use super::steps::{Act, Stop, Stranger, change, fetched, put, ready, row, rows, text, walk};
use crate::world::{Ask, Reply, World, dig, now_ms, reply};
use json::Json;
use server::{Failure, Invite, Step};
use std::sync::Barrier;
use store::{Batch, Reads};

pub fn invite(world: &World, code: &str, left: u64, is_disabled: bool, owner: &str) {
    invite_at(world, code, left, is_disabled, owner, 0);
}

pub fn invite_at(world: &World, code: &str, left: u64, is_disabled: bool, owner: &str, created: u64) {
    let invite = Invite { left, is_disabled, owner: owner.into(), by: "admin".into(), created };
    put(world, 0, vec![(format!("i/{code}").into_bytes(), Some(invite.write()))]);
    if owner != "admin" {
        put(world, 0, vec![(for_key(owner, created, code), Some(Vec::new()))]);
    }
}

/// The key of the row that says whose code it is.
fn for_key(owner: &str, created: u64, code: &str) -> Vec<u8> {
    let digest: String = hash::sha256(owner.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect();
    format!("v/{digest}/{created:016x}/{code}").into_bytes()
}

/// These DIDs used the code, each at its time.
pub fn used(world: &World, code: &str, uses: &[(&str, &str)]) {
    put(world, 0, uses.iter().map(|(did, at)| (format!("u/{code}\0{did}").into_bytes(), Some(at.as_bytes().to_vec()))).collect());
}

fn left(world: &World, code: &str) -> u64 {
    Invite::read(&row(world, 0, format!("i/{code}").as_bytes()).unwrap()).unwrap().left
}

fn uses(world: &World, code: &str) -> usize {
    rows(world, 0, &format!("u/{code}\0")).len()
}

/// Somebody with this name and the code `code`.
fn with_code(name: &str) -> Ask {
    alice(&format!(r#""handle":"{name}.pds.test","email":"{name}@example.com","inviteCode":"code""#))
}

#[track_caller]
fn is_unavailable(reply: &Reply) {
    reply.is(400, "InvalidInviteCode", "Provided invite code not available");
}

#[test]
fn invite_codes_count() {
    for is_required in [true, false] {
        let world = World::with(|config| config.invite_required = is_required);
        invite(&world, "one", 1, false, "admin");
        invite(&world, "off", 5, true, "admin");
        invite(&world, "none", 0, false, "admin");
        let bob = world.ask(&alice(r#""handle":"bob.pds.test","email":"bob@example.com","inviteCode":"one""#)).ok().at("did");
        assert_eq!(left(&world, "one"), 0);
        assert_eq!(rows(&world, 0, "u/").len(), 1);
        assert_eq!(rows(&world, 0, "u/")[0].0, format!("u/one\0{bob}"));

        let long = "x".repeat(2000);
        for code in ["one", "off", "none", "nope", long.as_str()] {
            let refused = walk(&world, &alice(&format!(r#""inviteCode":"{code}""#)), |_, _| panic!("{code} is good for something"));
            is_unavailable(&refused.reply);
        }
        let without = world.ask(&alice(""));
        if is_required {
            without.is(400, "InvalidInviteCode", "No invite code provided");
        } else {
            without.ok();
        }

        // Bob's own code works until he is taken down.
        invite(&world, "bobs", 9, false, &bob);
        world.ask(&alice(r#""handle":"carl.pds.test","email":"carl@example.com","inviteCode":"bobs""#)).ok();
        change(&world, &bob, |account| account.takedown = Some("x".into()));
        is_unavailable(&world.ask(&alice(r#""handle":"dora.pds.test","email":"dora@example.com","inviteCode":"bobs""#)));
        assert_eq!(left(&world, "bobs"), 8);
        // Which name is wrong comes first only if nobody has to have a code.
        for code in ["one", "off", "nope"] {
            let both = world.ask(&alice(&format!(r#""handle":"bob.pds.test","inviteCode":"{code}""#)));
            if is_required { is_unavailable(&both) } else { both.is(400, "InvalidRequest", "Handle already taken: bob.pds.test") }
        }
        assert_eq!(world.server.holds.count(), 0);
    }
}

#[test]
fn whoever_comes_later_finds_the_last_use_taken() {
    for is_required in [true, false] {
        let world = World::with(|config| config.invite_required = is_required);
        invite(&world, "code", 1, false, "admin");
        let stranger = Stranger::new(&world, "alice");
        let mut tries = 0;
        let walked = walk(&world, &with_code("alice"), |_, _| {
            // At every stop of the first, with a DID of ours and with one of their own
            tries += 1;
            let second = walk(&world, &with_code("bob"), |_, _| panic!("the second needs something"));
            is_unavailable(&second.reply);
            let third = moving(&stranger, r#""handle":"carl.pds.test","email":"carl@example.com","inviteCode":"code""#);
            is_unavailable(&walk(&world, &third, |_, _| Act::Go).reply);
            assert_eq!(world.server.holds.count(), 3);
            Act::Go
        });
        walked.reply.ok();
        assert_eq!((tries, left(&world, "code"), uses(&world, "code")), (3, 0, 1));
        assert_eq!(operations(&world).len(), 1);
        assert_settled(&world, "the last use");
    }
}

/// What becomes of a sign-up that has a use of the code.
const ENDS: [&str; 8] = ["fine", "refused by the directory", "timed out", "a conflict", "too many conflicts", "full", "no room", "client gone"];

/// Lets `ends` happen to a sign-up that got as far as its first stop, and says whether the directory was asked.
fn go_on(world: &World, name: &str, ends: &str, wait: impl Fn()) -> (Option<Reply>, usize) {
    let store = &world.server.store;
    if ends == "client gone" {
        let mut job = with_code(name).job();
        job.run(&world.server, Reads::Cached);
        wait();
        return (None, 0);
    }
    let walked = walk(world, &with_code(name), |number, stop| {
        if number == 0 {
            wait();
        }
        let is_genesis = stop.is_post() && number == 1;
        match ends {
            "refused by the directory" if is_genesis => return Act::Answer(fetched(400, "no")),
            "timed out" if is_genesis => return Act::Answer(Err(Failure::Other)),
            "no room" if is_genesis => return Act::Refuse,
            "a conflict" if number == 2 => store.standin_conflicts(1),
            "too many conflicts" if number == 2 => store.standin_conflicts(41),
            "full" if number == 2 => store.standin_full(true),
            _ => {}
        }
        // Whatever is wrong with the store is over once this one failed.
        if number > 2 {
            store.standin_full(false);
        }
        Act::Go
    });
    if walked.stops.is_empty() {
        wait();
    }
    // The genesis operation, and not the tombstone. One that found no room wasn't sent.
    let sent = usize::from(walked.stops.iter().any(Stop::is_post) && ends != "no room");
    (Some(walked.reply), sent)
}

#[test]
fn as_many_go_to_the_directory_as_a_code_has_uses() {
    // One after the other from their second step on, so that each end is sure to come
    for uses_left in [1, 3, 7] {
        for first in 0..ENDS.len() {
            let world = World::with(|config| config.invite_required = true);
            invite(&world, "code", uses_left, false, "admin");
            let mut jobs: Vec<_> = (0..20).map(|number| with_code(&format!("user{number}")).job()).collect();
            // All of them begin before one goes on.
            let steps: Vec<Step> = jobs.iter_mut().map(|job| job.run(&world.server, Reads::Cached)).collect();
            let mut refused = 0;
            for step in steps {
                if let Step::Answer(response) = step {
                    is_unavailable(&reply(response));
                    refused += 1;
                }
            }
            assert_eq!(refused, 20 - uses_left);
            // Those that were refused have let go of what they held before their answer went out.
            assert_eq!(world.server.holds.count() as u64, 3 * uses_left);
            drop(jobs);
            assert_eq!(world.server.holds.count(), 0);

            // One use, by whoever comes, in every way that it can end
            let mut made = 0;
            for number in 0..100 {
                let ends = ENDS[(first + number) % ENDS.len()];
                let (reply, sent) = go_on(&world, &format!("user{number}"), ends, || ());
                let is_made = reply.as_ref().is_some_and(|reply| reply.status == 200);
                assert_eq!(is_made, made < uses_left && (ends == "fine" || ends == "a conflict"), "{ends}");
                if made == uses_left {
                    assert_eq!(sent, 0);
                    if let Some(reply) = &reply {
                        is_unavailable(reply);
                    }
                }
                made += u64::from(is_made);
                settle(&world);
                assert_settled(&world, ends);
                assert_eq!((left(&world, "code"), uses(&world, "code") as u64), (uses_left - made, made), "after {ends}");
            }
            assert_eq!(made, uses_left);
        }
    }
}

/// Whoever has a DID in the directory by now doesn't lose it because others came first many times.
#[test]
fn a_did_is_worth_many_tries() {
    let world = World::with(|config| config.invite_required = true);
    invite(&world, "code", 2, false, "admin");
    let store = &world.server.store;
    let mut end = |name: &str, conflicts: u32| {
        walk(&world, &with_code(name), |number, _| {
            if number == 2 {
                store.standin_conflicts(conflicts);
            }
            Act::Go
        }).reply.status
    };
    assert_eq!((end("user1", 40), end("user2", 41)), (200, 503));
    store.standin_conflicts(0);
    let ended = operations(&world).iter().filter(|entry| entry.1 != "plc_operation").count();
    assert_eq!((ended, left(&world, "code")), (1, 1));
}

#[test]
fn many_at_once_publish_no_more_than_there_are_uses() {
    let threads = 20;
    for uses_left in [1, 2, 5, 13] {
        for round in 0..6 {
            let world = World::with(|config| config.invite_required = round % 2 == 0);
            invite(&world, "code", uses_left, false, "admin");
            let begun = Barrier::new(threads);
            let results: Vec<(Option<Reply>, usize)> = std::thread::scope(|scope| {
                let all: Vec<_> = (0..threads)
                    .map(|number| {
                        let (world, begun) = (&world, &begun);
                        // Nobody goes on before all have begun. Those that fail make no room for others then.
                        let ends = ["fine", "refused by the directory", "timed out", "a conflict", "fine"][(number + round) % 5];
                        scope.spawn(move || go_on(world, &format!("user{number}"), ends, || drop(begun.wait())))
                    })
                    .collect();
                all.into_iter().map(|thread| thread.join().unwrap()).collect()
            });
            let sent: usize = results.iter().map(|result| result.1).sum();
            assert_eq!(sent as u64, uses_left, "{sent} genesis operations for {uses_left} uses");
            let made = results.iter().filter(|result| result.0.as_ref().unwrap().status == 200).count() as u64;
            assert_eq!((left(&world, "code"), uses(&world, "code") as u64), (uses_left - made, made));
            // Every DID that the directory took has an account: none was tombstoned for want of a use.
            assert!(operations(&world).iter().all(|entry| entry.1 == "plc_operation"));
            assert_eq!(operations(&world).len() as u64, made);
            settle(&world);
            assert_settled(&world, "all of them");
        }
    }
}

#[test]
fn a_hold_that_is_not_used_ends() {
    // With the job, at each of its stops
    for stops in 0..=3 {
        for is_refused in [false, true] {
            let world = World::with(|config| config.invite_required = true);
            invite(&world, "code", 1, false, "admin");
            if is_refused {
                let walked = walk(&world, &with_code("alice"), |number, _| if number == stops { Act::Refuse } else { Act::Go });
                if stops == 3 {
                    walked.reply.ok();
                    continue;
                }
                walked.reply.is(503, "NotEnoughResources", "Not Enough Resources");
            } else {
                let mut job = ready(&world, &with_code("alice"), stops);
                // Its first run takes the holds.
                if stops == 0 {
                    assert!(matches!(job.run(&world.server, Reads::Cached), Step::Hash(_)));
                }
                assert_eq!(world.server.holds.count(), 3);
                is_unavailable(&world.ask(&with_code("bob")));
                // Its client is gone, and whoever drove it gives up.
                drop(job);
            }
            assert_eq!(world.server.holds.count(), 0);
            world.ask(&with_code("bob")).ok();
        }
    }

    // And with time, if a job is lost with it. Others have had it since.
    let world = World::with(|config| config.invite_required = true);
    invite(&world, "code", 1, false, "admin");
    let take = |age: u64| world.server.holds.take(b"i/code".to_vec(), 1, now_ms() - age);
    let lost = take(30_000);
    assert!(lost.is_some());
    is_unavailable(&world.ask(&with_code("alice")));
    drop(lost);
    let lost = take(61_000);
    assert!(lost.is_some());
    world.ask(&with_code("alice")).ok();
    assert_eq!(world.server.holds.count(), 0);
}

#[test]
fn a_use_that_is_spent_is_not_held() {
    // While the first waits for the disk, its use must not count for two.
    let world = World::with(|config| config.invite_required = true);
    invite(&world, "code", 2, false, "admin");
    let mut job = ready(&world, &with_code("alice"), 3);
    assert_eq!(world.server.holds.count(), 3);
    assert!(matches!(job.run(&world.server, Reads::Cached), Step::Commit(..)));
    assert_eq!(world.server.holds.count(), 0);
    world.ask(&with_code("alice")).is(400, "InvalidRequest", "Handle already taken: alice.pds.test");
    world.ask(&with_code("bob")).ok();
    is_unavailable(&world.ask(&with_code("carl")));
    drop(job);
    assert_eq!(left(&world, "code"), 0);
}

#[test]
fn a_code_that_is_turned_off_meanwhile() {
    // Then there is nothing for it but a tombstone, if the directory has the DID by then.
    for at in 0..3 {
        let world = World::with(|config| config.invite_required = true);
        invite(&world, "code", 5, false, "admin");
        let walked = walk(&world, &with_code("alice"), |number, _| {
            if number == at {
                invite(&world, "code", 5, true, "admin");
            }
            Act::Go
        });
        is_unavailable(&walked.reply);
        assert_eq!(operations(&world).len(), usize::from(at > 0));
        assert_eq!(left(&world, "code"), 5);
        assert_settled(&world, "a code that is off");
    }
}

// ---- Making them

const CREATE: &str = "com.atproto.server.createInviteCode";
const CREATE_MANY: &str = "com.atproto.server.createInviteCodes";

/// Such as `pds-test-abc23-567xy`
fn is_code(code: &str) -> bool {
    let Some(random) = code.strip_prefix("pds-test-") else { return false };
    random.len() == 11
        && random.bytes().enumerate().all(|(at, byte)| if at == 5 { byte == b'-' } else { byte.is_ascii_lowercase() || (b'2'..=b'7').contains(&byte) })
}

fn made(world: &World, code: &str) -> (u64, String, String, bool) {
    let invite = Invite::read(&row(world, 0, format!("i/{code}").as_bytes()).unwrap()).unwrap();
    assert!(invite.created.abs_diff(now_ms()) < 60_000);
    (invite.left, invite.owner, invite.by, invite.is_disabled)
}

#[test]
fn a_code_for_a_friend() {
    let world = World::with(|config| config.invite_required = true);
    let make = |body: &str| world.ask(&Ask::post(CREATE, body).admin());
    let code = make(r#"{"useCount":2}"#).ok().at("code");
    assert!(is_code(&code), "{code}");
    assert_eq!(made(&world, &code), (2, "admin".into(), "admin".into(), false));
    let sign_up = |name: &str, code: &str| world.ask(&alice(&format!(r#""handle":"{name}.pds.test","email":"{name}@example.com","inviteCode":"{code}""#)));
    let did = sign_up("bob", &code).ok().at("did");
    sign_up("carl", &code).ok();
    is_unavailable(&sign_up("dora", &code));

    let code = make(&format!(r#"{{"useCount":1,"forAccount":"{did}"}}"#)).ok().at("code");
    assert_eq!(made(&world, &code), (1, did, "admin".into(), false));
    sign_up("dora", &code).ok();

    // Codes that nobody can ever use are made too, as by the reference.
    for count in ["0", "-1", "-9007199254740991"] {
        let code = make(&format!(r#"{{"useCount":{count}}}"#)).ok().at("code");
        is_unavailable(&sign_up("ella", &code));
    }
    let code = make(r#"{"useCount":9007199254740991}"#).ok().at("code");
    sign_up("ella", &code).ok();
    assert_eq!(left(&world, &code), 9007199254740990);

    let count = rows(&world, 0, "i/").len();
    for (body, message) in [
        ("{}", r#"Missing required key "useCount" at $"#),
        (r#"{"useCount":1.5}"#, "Expected integer value type (got 1.5) at $.useCount"),
        (r#"{"useCount":1,"forAccount":"admin"}"#, r#"Invalid DID (got "admin") at $.forAccount"#),
    ] {
        make(body).is(400, "InvalidRequest", message);
    }
    for ask in [Ask::post(CREATE, r#"{"useCount":1}"#), Ask::post(CREATE_MANY, r#"{"useCount":1}"#)] {
        world.ask(&ask).is(401, "AuthenticationRequired", "Authentication Required");
    }
    assert_eq!(rows(&world, 0, "i/").len(), count);
}

#[test]
fn codes_for_many() {
    let world = World::new();
    let make = |body: &str| world.ask(&Ask::post(CREATE_MANY, body).admin());
    let lists = |body: &str| -> Vec<(String, Vec<String>)> {
        let Some(json::Json::Array(lists)) = dig(&make(body).ok().json(), "codes") else { panic!("no list") };
        let list = |list: &json::Json| {
            let Some(json::Json::Array(codes)) = dig(list, "codes") else { panic!("no codes") };
            (text(list, "account"), codes.iter().map(|code| code.text().unwrap().to_string()).collect())
        };
        lists.iter().map(list).collect()
    };
    let count = || rows(&world, 0, "i/").len();
    // One, for the admin, if nothing else is said
    let found = lists(r#"{"useCount":1}"#);
    assert_eq!((found.len(), found[0].0.as_str(), found[0].1.len()), (1, "admin", 1));
    assert_eq!(made(&world, &found[0].1[0]), (1, "admin".into(), "admin".into(), false));

    let (one, two) = ("did:plc:aaaaaaaaaaaaaaaaaaaaaaaa", "did:web:a.zz");
    let found = lists(&format!(r#"{{"useCount":7,"codeCount":3,"forAccounts":["{one}","{two}","{one}"]}}"#));
    assert_eq!(found.iter().map(|list| list.0.as_str()).collect::<Vec<_>>(), [one, two, one]);
    let mut all = Vec::new();
    for (owner, codes) in &found {
        assert_eq!(codes.len(), 3);
        for code in codes {
            assert!(is_code(code), "{code}");
            assert_eq!(made(&world, code), (7, owner.clone(), "admin".into(), false));
            all.push(code);
        }
    }
    all.sort();
    all.dedup();
    assert_eq!((all.len(), count()), (9, 10));

    for body in [r#"{"useCount":1,"codeCount":0}"#, r#"{"useCount":1,"codeCount":-5}"#] {
        assert_eq!(lists(body), [("admin".to_string(), Vec::new())]);
    }
    assert_eq!(lists(r#"{"useCount":1,"codeCount":5,"forAccounts":[]}"#), []);
    assert_eq!(count(), 10);

    // As many accounts as a body has room for, but not as many codes as somebody likes
    let names: Vec<String> = (0..4000).map(|at| format!("\"did:plc:{at:024}\"")).collect();
    assert_eq!(lists(&format!(r#"{{"useCount":1,"forAccounts":[{}]}}"#, names.join(","))).len(), 4000);
    assert_eq!(lists(r#"{"useCount":1,"codeCount":5000}"#)[0].1.len(), 5000);
    assert_eq!(count(), 9010);
    let refused = "Too many invite codes. Maximum is 5000 at once.";
    make(&format!(r#"{{"useCount":1,"codeCount":2,"forAccounts":[{}]}}"#, names.join(","))).is(400, "InvalidRequest", refused);
    for body in ["5001", "9007199254740991"] {
        make(&format!(r#"{{"useCount":1,"codeCount":{body}}}"#)).is(400, "InvalidRequest", refused);
    }
    make(&format!(r#"{{"useCount":1,"codeCount":9007199254740991,"forAccounts":["{one}","{two}"]}}"#)).is(400, "InvalidRequest", refused);
    assert_eq!(count(), 9010);
}

#[test]
fn codes_are_made_once_however_often_it_is_tried() {
    let world = World::new();
    world.server.store.standin_conflicts(3);
    let ask = Ask::post(CREATE_MANY, r#"{"useCount":1,"codeCount":2}"#).admin();
    let codes = walk(&world, &ask, |_, _| Act::Go).reply.ok().text();
    let kept = rows(&world, 0, "i/");
    assert_eq!(kept.len(), 2);
    assert!(kept.iter().all(|row| codes.contains(&row.0[2..])));
}

/// Nobody will ever draw the same code twice, but a server whose random numbers have gone bad might. Then no code may take the
/// place of one that somebody has already.
#[test]
fn a_code_that_is_there_already_stays() {
    let world = World::new();
    let mut job = Ask::post(CREATE, r#"{"useCount":1}"#).admin().job();
    let Step::Commit(_, response) = job.run(&world.server, Reads::Cached) else { panic!("no code") };
    let code = reply(response).ok().at("code");
    let key = format!("i/{code}").into_bytes();
    let theirs = Invite { left: 7, is_disabled: false, owner: "did:web:a.zz".into(), by: "admin".into(), created: 0 }.write();
    for is_there_at_first in [true, false] {
        if is_there_at_first {
            put(&world, 0, vec![(key.clone(), Some(theirs.clone()))]);
        } else {
            // It comes between the look for it and the batch.
            put(&world, 0, vec![(key.clone(), None)]);
            let (server, key, theirs) = (world.server.clone(), key.clone(), theirs.clone());
            world.server.store.standin_meanwhile(Box::new(move || {
                let meta = vec![(0, key, Some(theirs))];
                let batch = Batch { expect: vec![], accounts: vec![], commits: vec![], meta, deletions: vec![], events: vec![] };
                assert!(server.store.submit(batch).is_ok());
            }));
        }
        // Another run of a job draws what the first drew.
        let Step::Answer(response) = job.run(&world.server, Reads::Cached) else { panic!("it was written") };
        reply(response).is(500, "InternalServerError", "Internal Server Error");
        assert!(row(&world, 0, &key).unwrap() == theirs);
    }
}

// ---- Which there are

const LIST: &str = "com.atproto.admin.getInviteCodes";
const OWN: &str = "com.atproto.server.getAccountInviteCodes";

fn shown(world: &World, query: &str) -> Reply {
    go(world, &Ask::get(LIST, query).admin())
}

/// The codes in an answer, in its order.
fn codes(reply: &Reply) -> Vec<String> {
    let Some(Json::Array(codes)) = dig(&reply.json(), "codes") else { panic!("no codes in {}", reply.text()) };
    codes.iter().map(|code| text(code, "code")).collect()
}

#[test]
fn what_the_operator_sees_of_a_code() {
    let world = World::new();
    assert_eq!(shown(&world, "").ok().text(), r#"{"codes":[]}"#);
    let made = go(&world, &Ask::post("com.atproto.server.createInviteCode", r#"{"useCount":3}"#).admin()).ok().at("code");
    for name in ["bob", "carl"] {
        go(&world, &alice(&format!(r#""handle":"{name}.pds.test","email":"{name}@example.com","inviteCode":"{made}""#))).ok();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let created = server::Invite::read(&row(&world, 0, format!("i/{made}").as_bytes()).unwrap()).unwrap().created;
    let uses = rows(&world, 0, &format!("u/{made}\0"));
    let mut uses: Vec<(String, String)> =
        uses.into_iter().map(|(key, at)| (String::from_utf8(at).unwrap(), key.split('\0').nth(1).unwrap().to_string())).collect();
    uses.sort();
    let [(first, bob), (second, carl)] = uses.try_into().unwrap();
    assert!(first < second && dig(&go(&world, &Ask::get("com.atproto.identity.resolveHandle", "handle=bob.pds.test")).json(), "did") == Some(Json::Text(bob.clone())));
    let code = |disabled: bool| {
        format!(
            r#"{{"code":"{made}","available":3,"disabled":{disabled},"forAccount":"admin","createdBy":"admin","createdAt":"{}","uses":[{{"usedBy":"{carl}","usedAt":"{second}"}},{{"usedBy":"{bob}","usedAt":"{first}"}}]}}"#,
            iso(created),
        )
    };
    assert_eq!(shown(&world, "").ok().text(), format!(r#"{{"cursor":"{created}::{made}","codes":[{}]}}"#, code(false)));
    invite_at(&world, &made, 1, true, "admin", created);
    assert_eq!(shown(&world, "sort=usage").ok().text(), format!(r#"{{"cursor":"2::{made}","codes":[{}]}}"#, code(true)));
}

fn iso(ms: u64) -> String {
    let text = server::plain_time(ms);
    let (day, time) = (&text[..10], &text[11..16]);
    format!("{day}T{time}:{:02}.{:03}Z", ms / 1000 % 60, ms % 1000)
}

#[test]
fn the_operator_goes_through_all_codes() {
    let world = World::new();
    // Some at the same time, some used as often as others, and names of which one starts like another
    let all: Vec<(String, u64, usize)> = (0..1200usize)
        .map(|number| (if number % 3 == 0 { format!("a-{number}") } else { format!("a-{}-{number}", number / 7) }, 1000 + number as u64 / 5, number * 7 % 11 % 4))
        .collect();
    for (code, created, count) in &all {
        invite_at(&world, code, 1, false, "admin", *created);
        let dids: Vec<String> = (0..*count).map(|number| format!("did:web:{number}.zz")).collect();
        used(&world, code, &dids.iter().map(|did| (did.as_str(), "2026-12-19T00:00:00.000Z")).collect::<Vec<_>>());
    }
    for sort in ["recent", "usage"] {
        let mut expected: Vec<(u64, String)> =
            all.iter().map(|(code, created, count)| (if sort == "usage" { *count as u64 } else { *created }, code.clone())).collect();
        expected.sort();
        expected.reverse();
        for limit in [1, 7, 100, 500] {
            let (mut found, mut cursor) = (Vec::new(), String::new());
            // All pages of a few take long.
            let most = if limit < 100 { 20 * limit } else { usize::MAX };
            while found.len() < most {
                let page = shown(&world, &format!("sort={sort}&limit={limit}&cursor={cursor}")).ok();
                let codes = codes(&page);
                if codes.is_empty() {
                    assert!(!page.has("cursor"));
                    break;
                }
                assert!(codes.len() == limit || found.len() + codes.len() == expected.len());
                found.extend(codes);
                cursor = page.at("cursor");
                let last = &expected[found.len() - 1];
                assert_eq!(cursor, format!("{}::{}", last.0, last.1));
            }
            let expected: Vec<&String> = expected.iter().take(most).map(|place| &place.1).collect();
            assert!(found.iter().eq(expected), "{sort}, {limit}");
        }
    }
    // A hundred of the latest, unless something else is asked for
    assert_eq!(shown(&world, "").text(), shown(&world, "sort=recent&limit=100").text());
    for cursor in ["x", "1", "1::", "::a", "1::a::b", "x::a", "9000000000000000::a"] {
        shown(&world, &format!("cursor={cursor}")).is(400, "InvalidRequest", "Malformed cursor");
    }
    shown(&world, "sort=name&cursor=x").is(400, "InvalidRequest", "unknown sort method: name");
    assert_eq!(codes(&shown(&world, "cursor=-1::a").ok()), Vec::<String>::new());
    for limit in ["0", "501"] {
        assert_eq!(shown(&world, &format!("limit={limit}")).status, 400);
    }
}

#[test]
fn an_event_loop_does_not_go_through_all_codes() {
    let world = World::new();
    for number in 0..1000 {
        invite_at(&world, &format!("a-{number}"), 1, false, "admin", 0);
    }
    let stops = |query: &str| walk(&world, &Ask::get(LIST, query).admin(), |_, _| Act::Go).names();
    assert_eq!(stops("limit=1"), Vec::<String>::new());
    // Uses count too.
    let dids: Vec<String> = (0..1500).map(|number| format!("did:web:{number}.zz")).collect();
    used(&world, "a-7", &dids.iter().map(|did| (did.as_str(), "2026-12-19T00:00:00.000Z")).collect::<Vec<_>>());
    assert_eq!((stops("limit=1"), stops("limit=1&sort=usage")), (vec![], vec!["cold".to_string()]));
    let page = shown(&world, "limit=1&sort=usage").ok();
    assert_eq!((page.at("cursor"), page.at("codes/0/uses/1499/usedBy").len() > 9), ("1500::a-7".into(), true));
    for number in 0..1001 {
        invite_at(&world, &format!("b-{number}"), 1, false, "admin", 0);
    }
    assert_eq!(stops("limit=1"), ["cold"]);
}

#[test]
fn codes_of_an_account() {
    let world = World::new();
    let made = account(&world, "alice");
    let (did, token) = (made.at("did"), made.at("accessJwt"));
    let own = |query: &str| go(&world, &Ask::get(OWN, query).bearer(&token));
    // Nothing makes any.
    for query in ["", "createAvailable=true", "createAvailable=false&includeUsed=false"] {
        assert_eq!(own(query).ok().text(), r#"{"codes":[]}"#);
    }
    let body = format!(r#"{{"useCount":2,"codeCount":2,"forAccounts":["did:web:other.zz","{did}"]}}"#);
    let given = go(&world, &Ask::post("com.atproto.server.createInviteCodes", &body).admin()).ok();
    let mut gift = vec![given.at("codes/1/codes/0"), given.at("codes/1/codes/1")];
    gift.sort();
    assert_eq!((given.at("codes/1/account"), codes(&own("").ok())), (did.clone(), gift.clone()));
    // The oldest come first.
    invite_at(&world, "z-old", 0, false, &did, 5);
    used(&world, "z-old", &[("did:web:a.zz", "2026-12-19T00:00:00.000Z"), ("did:web:b.zz", "2026-12-19T00:00:00.001Z")]);
    invite_at(&world, "a-off", 1, true, &did, 6);
    invite_at(&world, "b-new", 1, false, &did, 7);
    let all: Vec<String> = ["z-old".into(), "b-new".into()].into_iter().chain(gift.clone()).collect();
    assert_eq!(codes(&own("").ok()), all);
    assert_eq!(codes(&own("includeUsed=true").ok()), all);
    assert_eq!(codes(&own("includeUsed=false").ok()), all[1..]);
    let old = r#"{"code":"z-old","available":2,"disabled":false,"forAccount":"DID","createdBy":"admin","createdAt":"1970-01-01T00:00:00.005Z","uses":[{"usedBy":"did:web:b.zz","usedAt":"2026-12-19T00:00:00.001Z"},{"usedBy":"did:web:a.zz","usedAt":"2026-12-19T00:00:00.000Z"}]}"#;
    assert!(own("").text().starts_with(&format!(r#"{{"codes":[{},"#, old.replace("DID", &did))), "{}", own("").text());
    // Somebody else's are nobody's business.
    let bob = account(&world, "bob").at("accessJwt");
    assert_eq!(go(&world, &Ask::get(OWN, "").bearer(&bob)).ok().text(), r#"{"codes":[]}"#);

    super::sessions::app_password(&world, &did, "phone", "aaaa-bbbb-cccc-dddd", true);
    let app = go(&world, &super::sessions::sign_in("alice.pds.test", "aaaa-bbbb-cccc-dddd")).ok().at("accessJwt");
    go(&world, &Ask::get(OWN, "").bearer(&app)).is(400, "InvalidToken", "Bad token scope");
    go(&world, &Ask::get(OWN, "")).is(401, "AuthMissing", "Authentication Required");
    go(&world, &Ask::get(OWN, "").admin()).is(400, "InvalidToken", "Unexpected authorization type");
    // As in the reference, which looks for active accounts only
    change(&world, &did, |account| account.deactivated = Some(1));
    own("").is(400, "NotFound", "Account not found");
    change(&world, &did, |account| (account.deactivated, account.takedown) = (None, Some("case".into())));
    own("").is(401, "AccountTakedown", "Account has been taken down");
}

#[test]
fn nobody_waits_to_be_let_in() {
    let world = World::new();
    let made = account(&world, "alice");
    let ask = Ask::get("com.atproto.temp.checkSignupQueue", "");
    assert_eq!(go(&world, &ask.clone().bearer(&made.at("accessJwt"))).ok().text(), r#"{"activated":true}"#);
    go(&world, &ask).is(401, "AuthMissing", "Authentication Required");
    go(&world, &ask.clone().bearer(&made.at("refreshJwt"))).is(400, "InvalidToken", "Token could not be verified");
}

#[test]
fn an_account_asks_a_hundred_times() {
    let world = World::with(|config| config.has_rate_limits = true);
    let made = account(&world, "alice");
    let bob = account(&world, "bob").at("accessJwt");
    for nsid in [OWN, "com.atproto.temp.checkSignupQueue"] {
        for number in 0..102 {
            let mut ask = Ask::get(nsid, "").bearer(&made.at("accessJwt"));
            ask.ip = format!("192.0.2.{}", 1 + number % 7);
            assert_eq!(go(&world, &ask).status, if number < 100 { 200 } else { 429 }, "{nsid}, {number}");
        }
        go(&world, &Ask::get(nsid, "").bearer(&bob)).ok();
    }
}
