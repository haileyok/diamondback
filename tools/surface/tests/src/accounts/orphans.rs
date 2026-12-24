//! DIDs that were sent to the PLC directory, and that have no account. The directory is `steps::answer`, in this process.

use super::invites::invite;
use super::signup::{alice, moving, operations};
use super::steps::{Act, Stranger, answer, cid_of, fetched, put, rows, settle_in, walk, walk_job};
use crate::world::{World, dig, now_ms};
use cbor::Limits;
use json::Json;
use server::{Failure, Fetched, Job, Orphan, Question, Restore, Step, sweep_orphans, unclear_orphans};
use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use store::Reads;

const MINUTE: u64 = 60 * 1000;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;
/// When a sign-up that began now can't be going on any more.
const LATER: u64 = 11 * MINUTE;

/// The rows of DIDs that have no account, or not yet.
pub fn orphans(world: &World) -> Vec<(String, Orphan)> {
    let left = rows(world, 0, "g/");
    left.into_iter().filter_map(|(key, value)| Some((key[2..].to_string(), Orphan::read(&value)?))).collect()
}

/// A row that the server wrote itself, just now, or a process that has ended.
fn row(world: &World, is_ours: bool, is_claimed: bool) -> Orphan {
    let by = if is_ours { world.server.process.clone() } else { "another".into() };
    Orphan { operation: cid_of(&Json::Null), sent: now_ms(), by, is_claimed, tries: 0, next: 0, said: None }
}

/// Another process that starts with these data, or with a copy of them. The directory is still the first world's.
fn next(world: &World, end_dids: &[&str]) -> World {
    let next = World::with(|config| config.end_dids = end_dids.iter().map(|did| did.to_string()).collect());
    let rows = rows(world, 0, "g/");
    put(&next, 0, rows.into_iter().map(|(key, value)| (key.into_bytes(), Some(value))).collect());
    next
}

/// What the server does about a sign-up that is over, when the time has come and the store takes rows again.
pub fn settle(world: &World) {
    world.server.store.standin_full(false);
    world.server.store.standin_conflicts(0);
    start(world, LATER);
}

/// What the directory says. It refuses an end for a DID that it doesn't have as the real one does, without saying why.
fn directory(world: &World, question: &Question) -> Result<Fetched, Failure> {
    let did = question.url.strip_prefix("https://plc.test/").unwrap().replace("%3A", ":");
    if question.is_post {
        let operation = json::parse(&question.body, &Limits::RECORD).unwrap_or_else(|_| panic!("not JSON"));
        let is_end = dig(&operation, "type") == Some(Json::Text("plc_tombstone".into()));
        if is_end && world.net.lock().unwrap().operations(&did) != "plc_operation" {
            return fetched(400, r#"{"message":"Operations not correctly ordered"}"#);
        }
    }
    answer(world, question)
}

/// Runs the sweep so many milliseconds from now, and says what it did: `sync` each time that it waited for the disk, and each
/// question with the number that `each` answered.
fn sweep_with(world: &World, after: u64, is_first: bool, each: impl Fn(&Question) -> Result<Fetched, Failure>) -> Vec<String> {
    let done = RefCell::new(Vec::new());
    let ask = |question: Question| {
        assert!(!question.is_post || !done.borrow().is_empty() || orphans(world).iter().any(|left| left.1.is_claimed));
        let answer = each(&question);
        let status = answer.as_ref().map_or("none".to_string(), |answer| answer.status.to_string());
        done.borrow_mut().push(format!("{} {status}", if question.is_post { "POST" } else { "GET" }));
        answer
    };
    let sync = |_| done.borrow_mut().push("sync".to_string());
    sweep_orphans(&world.server, now_ms() + after, is_first, &ask, &sync);
    done.into_inner()
}

/// As after a start, but this process knows its own rows.
fn start(world: &World, after: u64) -> Vec<String> {
    sweep_with(world, after, true, |question| directory(world, question))
}

fn nothing(_: &Question) -> Result<Fetched, Failure> {
    panic!("the directory is asked")
}

/// A sign-up that got as far as its genesis operation, which nobody has sent yet.
fn begun(world: &World) -> (Job, Question) {
    begun_by(world, &alice(""))
}

fn begun_by(world: &World, ask: &crate::world::Ask) -> (Job, Question) {
    let mut job = ask.job();
    let step = job.run(&world.server, Reads::Cached);
    let Step::Hash(question) = step else { panic!("no password") };
    job.hashed(question, server::Hashed::Made("aa:bb".into()));
    let Step::Publish(_, question) = job.run(&world.server, Reads::Cached) else { panic!("no genesis operation") };
    (job, question)
}

/// A DID that the directory has, and whose sign-up was lost.
fn lost(world: &World) -> String {
    let (job, question) = begun(world);
    answer(world, &question).unwrap();
    drop(job);
    question.url.strip_prefix("https://plc.test/").unwrap().replace("%3A", ":")
}

#[test]
fn the_row_is_there_before_the_operation_goes_out() {
    let world = World::new();
    let before = now_ms();
    let walked = walk(&world, &alice(""), |number, stop| {
        let left = orphans(&world);
        assert_eq!(left.len(), usize::from(number > 0));
        if let Some((did, row)) = left.first() {
            assert!(!row.is_claimed && row.sent >= before && row.sent <= now_ms());
            if stop.is_post() {
                assert!(operations(&world).is_empty());
            } else {
                assert_eq!(world.net.lock().unwrap().operations(did), "plc_operation");
                assert_eq!(row.operation, cid_of(&world.net.lock().unwrap().plc[did][0]));
            }
        }
        Act::Go
    });
    // The account's batch takes it away.
    walked.reply.ok();
    assert!(orphans(&world).is_empty());
    assert_eq!(start(&world, DAY), [""; 0]);

    // Nothing was sent, or the directory said no.
    for act in [|| Act::Refuse, || Act::Answer(fetched(400, "no")), || Act::Answer(Err(Failure::Unsent)), || {
        Act::Answer(Err(Failure::NoSuchName))
    }] {
        let world = World::new();
        let walked = walk(&world, &alice(""), |_, stop| if stop.is_post() { act() } else { Act::Go });
        assert!(walked.reply.status >= 500);
        assert!(orphans(&world).is_empty());
    }

    // Somebody who brings a DID leaves no trace of this kind.
    let stranger = Stranger::new(&world, "bob");
    let theirs = moving(&stranger, r#""handle":"bob.pds.test","email":"bob@example.com""#);
    walk(&world, &theirs, |_, _| {
        assert!(orphans(&world).is_empty());
        Act::Go
    })
    .reply
    .ok();
}

#[test]
fn whenever_a_sign_up_stops_the_did_ends() {
    // Before the genesis operation is sent
    let world = World::new();
    drop(begun(&world));
    assert_eq!(start(&world, LATER), ["sync", "POST 400", "GET 404"]);
    assert!(orphans(&world).is_empty() && operations(&world).is_empty());

    // After it
    let world = World::new();
    let did = lost(&world);
    // Too soon: the operation might still be on its way.
    assert_eq!(start(&world, 9 * MINUTE), [""; 0]);
    assert!(!orphans(&world)[0].1.is_claimed);
    assert_eq!(start(&world, LATER), ["sync", "POST 200"]);
    assert_eq!(operations(&world), [(did, "plc_operation plc_tombstone".to_string())]);
    assert!(orphans(&world).is_empty());
    assert_eq!(start(&world, DAY), [""; 0]);

    // After the claim, before the directory hears of the end
    let world = World::new();
    lost(&world);
    let dies = |world: &World, each: &dyn Fn(&Question)| {
        let run = || sweep_with(world, LATER, true, |question| -> Result<Fetched, Failure> { each(question); panic!("it dies here") });
        assert!(catch_unwind(AssertUnwindSafe(run)).is_err());
        assert!(orphans(world)[0].1.is_claimed);
    };
    dies(&world, &|_| ());
    assert_eq!(operations(&world)[0].1, "plc_operation");
    // Then the next process ends it, even a year later, and without another claim.
    let after = next(&world, &[]);
    assert_eq!(unclear_orphans(&after.server), None);
    assert_eq!(sweep_with(&after, 365 * DAY, true, |question| directory(&world, question)), ["POST 200"]);
    assert_eq!(operations(&world)[0].1, "plc_operation plc_tombstone");
    assert!(orphans(&after).is_empty());

    // After the end, before we heard of it
    let world = World::new();
    lost(&world);
    dies(&world, &|question| drop(directory(&world, question)));
    assert_eq!(operations(&world)[0].1, "plc_operation plc_tombstone");
    let after = next(&world, &[]);
    assert_eq!(sweep_with(&after, 5 * HOUR, true, |question| directory(&world, question)), ["POST 400", "GET 410"]);
    assert_eq!(operations(&world)[0].1, "plc_operation plc_tombstone");
    assert!(orphans(&after).is_empty());
}

#[test]
fn a_sign_up_and_a_claim_can_not_both_win() {
    // The claim comes first: the account can't be made any more, whatever its job does.
    let world = World::new();
    let (mut job, question) = begun(&world);
    let answered = answer(&world, &question);
    job.fetched(question, answered);
    assert_eq!(start(&world, LATER), ["sync", "POST 200"]);
    let mut asked = Vec::new();
    let walked = walk_job(&world, &mut job, |_, stop| {
        asked.push(stop.name());
        if stop.is_post() { Act::Answer(fetched(400, "it has ended")) } else { Act::Go }
    });
    walked.reply.is(503, "NotEnoughResources", "Not Enough Resources");
    assert_eq!(asked, ["GET plc.test", "POST plc.test"]);
    assert_eq!(operations(&world)[0].1, "plc_operation plc_tombstone");
    assert!(world.server.store.account(&operations(&world)[0].0).is_none());
    // The job left its row again, since it couldn't know. The next sweep finds out.
    assert_eq!(start(&world, LATER), ["POST 400", "GET 410"]);
    assert!(orphans(&world).is_empty());

    // The same if the sweep has claimed it but not asked yet, or got no answer.
    let world = World::new();
    let (mut job, question) = begun(&world);
    let answered = answer(&world, &question);
    job.fetched(question, answered);
    assert_eq!(sweep_with(&world, LATER, false, |_| Err(Failure::Other)), ["sync", "POST none"]);
    walk_job(&world, &mut job, |_, stop| if stop.is_post() { Act::Refuse } else { Act::Go }).reply.is(
        503,
        "NotEnoughResources",
        "Not Enough Resources",
    );
    assert!(world.server.store.account(&operations(&world)[0].0).is_none());

    // The account comes between the sweep's look and its claim.
    let world = World::new();
    let (mut job, question) = begun(&world);
    let answered = answer(&world, &question);
    job.fetched(question, answered);
    let there = std::sync::Arc::new(std::sync::Mutex::new(Some(job)));
    let (server, mine) = (world.server.clone(), there.clone());
    let document = fetched(404, "");
    world.server.store.standin_meanwhile(Box::new(move || {
        let mut job = mine.lock().unwrap().take().unwrap();
        let Step::Fetch(question) = job.run(&server, Reads::Cached) else { panic!("no question") };
        job.fetched(question, document);
        assert!(matches!(job.run(&server, Reads::Cached), Step::Commit(..)));
    }));
    assert_eq!(sweep_with(&world, LATER, true, nothing), [""; 0]);
    assert!(there.lock().unwrap().is_none(), "the sign-up went on");
    assert!(world.server.store.account(&operations(&world)[0].0).is_some());
    assert!(orphans(&world).is_empty());
}

#[test]
fn a_copy_of_the_data_ends_no_account() {
    // The copy was made between the genesis operation and the account, and another process starts with it.
    let world = World::new();
    let mut copy = None;
    let made = walk(&world, &alice(""), |number, _| {
        if number == 2 {
            copy = Some(next(&world, &[]));
        }
        Act::Go
    });
    let did = made.reply.ok().at("did");
    let copy = copy.unwrap();
    assert_eq!(orphans(&copy).len(), 1);
    // However soon or late: a crash at that moment looks the same.
    for after in [0, 9 * MINUTE, LATER, 20 * MINUTE, 59 * MINUTE, 61 * MINUTE, 2 * HOUR, 30 * DAY] {
        for is_first in [true, false] {
            assert_eq!(sweep_with(&copy, after, is_first, nothing), [""; 0]);
            assert!(!orphans(&copy)[0].1.is_claimed);
        }
    }
    let line = unclear_orphans(&copy.server).unwrap();
    assert!(line.starts_with("1 DIDs may be ") && line.ends_with(&format!("start once with DIAMONDBACK_END_DIDS={did}")), "{line}");

    // The operator says that it is to end. Another name that isn't there changes nothing.
    let copy = next(&copy, &["did:plc:aaaaaaaaaaaaaaaaaaaaaaaa", &did]);
    assert_eq!(unclear_orphans(&copy.server), None);
    assert_eq!(sweep_with(&copy, 9 * MINUTE, true, nothing), [""; 0], "not before its operation must have come");
    assert_eq!(sweep_with(&copy, LATER, false, |question| directory(&world, question)), ["sync", "POST 200"]);
    assert!(orphans(&copy).is_empty());
    assert_eq!(world.net.lock().unwrap().operations(&did), "plc_operation plc_tombstone");
    // Only a DID that has a row can be ended that way.
    let empty = World::with(|config| config.end_dids = vec![did.clone()]);
    assert_eq!(sweep_with(&empty, 2 * HOUR, true, nothing), [""; 0]);
}

/// What a backup brings was there before the restore, whatever its times say: the old server's clock may have been ahead for a while, long before the end. There nobody may be told how to end a DID. The accounts may have been
/// made right after the moment that the data are from.
#[test]
fn a_restore_says_of_each_row_that_it_is_from_before() {
    for ahead in [0, DAY as i64, 366 * DAY as i64, -(DAY as i64), -(366 * DAY as i64)] {
        let world = World::new();
        let mut copy = None;
        let did = walk(&world, &alice(""), |number, _| {
            if number == 2 {
                copy = Some(world.server.store.standin_copy());
            }
            Act::Go
        }).reply.ok().at("did");
        let store = copy.unwrap();
        // The sign-up that was under way, and more of them than are read at once. One is claimed, so no account will ever have it.
        let batch = |meta| store::Batch { expect: vec![], accounts: vec![], commits: vec![], meta, deletions: vec![], events: vec![] };
        let sent = now_ms().saturating_add_signed(ahead);
        // Behind all real ones, as the log names only the first of them.
        let name = |number: usize| format!("g/did:plc:~{number:a>23}").into_bytes();
        let (key, value) = rows(&world_of(&store), 0, "g/").remove(0);
        assert_eq!(key[2..], did);
        let mine = Orphan { sent, ..Orphan::read(&value).unwrap() };
        let mut all = vec![(0, key.into_bytes(), Some(mine.write()))];
        all.extend((0..250).map(|number| (0, name(number), Some(mine.write()))));
        all.push((0, name(700), Some(Orphan { is_claimed: true, operation: mine.operation.clone(), by: mine.by.clone(), ..mine }.write())));
        store.submit(batch(all)).ok().unwrap();
        let restore = Restore { life: 1, from: 1 << 30, to: 1 << 41, of_ms: now_ms(), at_ms: now_ms(), accounts: None, raises: true };
        server::mark_restore(&store, &restore, (1 << 30, 0), &[], false, false, || ()).unwrap();
        // The claimed one is as it was, and would be ended.
        assert!(orphans(&world_of(&store)).iter().any(|(_, row)| row.is_claimed && row.by == mine.by));
        store.submit(batch(vec![(0, name(700), None)])).ok().unwrap();

        let restored = World::over(store.standin_copy(), |_| ());
        let line = unclear_orphans(&restored.server).unwrap();
        assert!(line.starts_with("251 DIDs may be in the PLC directory and have no account here. They came with the backup") && line.contains(&did) && !line.contains("END_DIDS"), "{ahead}: {line}");
        for after in [0, LATER, 2 * HOUR, 30 * DAY] {
            sweep_with(&restored, after, true, nothing);
        }
        assert_eq!(orphans(&restored).iter().filter(|(_, row)| !row.is_claimed).count(), 251, "{ahead}");
        // The setting may be left from the old server's days.
        let named = World::over(store.standin_copy(), |config| config.end_dids = vec![did.clone()]);
        assert_eq!(sweep_with(&named, 2 * HOUR, true, nothing), [""; 0]);
        assert!(unclear_orphans(&named.server).unwrap().contains(&did) && orphans(&named).iter().filter(|(_, row)| !row.is_claimed).count() == 251, "{ahead}");
        // One of the restored server's own, whose process has ended since. That one the operator can end.
        let other = "did:plc:zzzzzzzzzzzzzzzzzzzzzzzz";
        put(&restored, 0, vec![(format!("g/{other}").into_bytes(), Some(row(&restored, false, false).write()))]);
        let later = World::over(restored.server.store.standin_copy(), |_| ());
        let line = unclear_orphans(&later.server).unwrap();
        assert!(line.starts_with("251 DIDs may be ") && line.contains("1 DIDs may be ") && line.ends_with(&format!("DIAMONDBACK_END_DIDS={other}")), "{ahead}: {line}");
    }
}

/// Whoever was made right after the point comes back with the same DID, and is here again. Nobody has to hear of the row any more.
#[test]
fn a_did_whose_owner_has_come_back() {
    let world = World::new();
    let did = walk(&world, &alice(""), |_, _| Act::Go).reply.ok().at("did");
    let store = world.server.store.standin_copy();
    let left = format!("g/did:plc:{:a>24}", 1);
    let meta = [format!("g/{did}"), left.clone()].map(|key| (0, key.into_bytes(), Some(row(&world, false, false).write()))).to_vec();
    store.submit(store::Batch { expect: vec![], accounts: vec![], commits: vec![], meta, deletions: vec![], events: vec![] }).ok().unwrap();
    let restore = Restore { life: 1, from: 1 << 30, to: 1 << 41, of_ms: now_ms(), at_ms: now_ms(), accounts: None, raises: true };
    server::mark_restore(&store, &restore, (1 << 30, 0), &[], false, false, || ()).unwrap();
    let restored = World::over(store, |_| ());
    let line = unclear_orphans(&restored.server).unwrap();
    assert!(line.starts_with("1 DIDs may be ") && !line.contains(&did), "{line}");
    sweep_with(&restored, 0, true, nothing);
    assert_eq!(orphans(&restored).into_iter().map(|(did, _)| format!("g/{did}")).collect::<Vec<_>>(), [left]);
    assert!(restored.server.store.account(&did).is_some());
}

/// To look at a store's rows.
fn world_of(store: &store::Store) -> World {
    World::over(store.standin_copy(), |_| ())
}

#[test]
fn the_log_names_a_hundred_dids_that_are_left_to_the_operator() {
    let world = World::new();
    let name = |number: usize| format!("g/did:plc:{number:a>24}").into_bytes();
    // Those of this process and those that are claimed aren't among them.
    for (from, is_ours, is_claimed) in [(0, false, false), (300, true, false), (600, false, true)] {
        let value = row(&world, is_ours, is_claimed).write();
        put(&world, 0, (from..from + 250).map(|number| (name(number), Some(value.clone()))).collect());
    }
    let line = unclear_orphans(&world.server).unwrap();
    assert!(line.starts_with("250 DIDs ") && line.contains("The first 100 of them are here."), "{line}");
    let named: Vec<&str> = line.split_once("DIAMONDBACK_END_DIDS=").unwrap().1.split(',').collect();
    assert_eq!(named.len(), 100);
    assert!(named.iter().all(|did| world.server.store.view(0, Reads::Wait).unwrap().meta(format!("g/{did}").as_bytes()).unwrap().is_some()));
}

#[test]
fn nothing_goes_out_where_nothing_may_be_written() {
    let world = World::with(|config| {
        config.plc_writes = false;
        config.invite_required = true;
    });
    invite(&world, "code", 1, false, "admin");
    let before = world.server.store.standin_submits();
    let nobody = |ask: &crate::world::Ask| walk(&world, ask, |_, _| panic!("it needs something")).reply;
    let refused = nobody(&alice(r#""inviteCode":"code""#));
    refused.is(400, "InvalidRequest", "This server makes no new DIDs in the PLC directory");
    // Only somebody who would get an account otherwise makes a line in the log.
    nobody(&alice("")).is(400, "InvalidInviteCode", "No invite code provided");
    assert_eq!((world.server.store.standin_submits(), world.server.holds.count()), (before, 0));

    // Rows from before, claimed or not, and named
    let did = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa".to_string();
    for (is_ours, is_claimed) in [(true, false), (true, true), (false, false), (false, true)] {
        let world = World::with(|config| {
            config.plc_writes = false;
            config.end_dids = vec![did.clone()];
        });
        put(&world, 0, vec![(format!("g/{did}").into_bytes(), Some(row(&world, is_ours, is_claimed).write()))]);
        for after in [LATER, 2 * HOUR, 9 * DAY] {
            for is_first in [true, false] {
                assert_eq!(sweep_with(&world, after, is_first, nothing), [""; 0]);
            }
        }
        assert_eq!(orphans(&world)[0].1.is_claimed, is_claimed);
    }

    // Somebody who brings a DID writes nothing to the directory.
    let world = World::with(|config| config.plc_writes = false);
    let stranger = Stranger::new(&world, "alice");
    walk(&world, &moving(&stranger, ""), |_, _| Act::Go).reply.ok();
}

#[test]
fn a_directory_that_is_away_is_asked_ever_less_often() {
    let world = World::new();
    let did = lost(&world);
    // Every 5 minutes, as the driver does it
    let mut tries = Vec::new();
    let mut said = Vec::new();
    for round in 0..300u64 {
        let answer = if round < 100 { Err(Failure::Other) } else { fetched(503, "") };
        if !sweep_with(&world, LATER + round * 5 * MINUTE, round == 0, |_| answer.clone()).is_empty() {
            tries.push(round * 5);
        }
        let now = orphans(&world)[0].1.said.clone().unwrap();
        if said.last() != Some(&now) {
            said.push(now);
        }
    }
    assert_eq!(tries, [0, 10, 30, 70, 150, 310, 550, 790, 1030, 1270]);
    // As many lines as in the log
    assert_eq!(said, ["the PLC directory can't be reached", "the PLC directory answered 503"]);
    // A start doesn't wait for the time.
    assert_eq!(sweep_with(&world, LATER + 1496 * MINUTE, false, nothing), [""; 0]);
    assert_eq!(start(&world, LATER + 1496 * MINUTE), ["POST 200"]);
    assert_eq!(operations(&world), [(did, "plc_operation plc_tombstone".to_string())]);
}

#[test]
fn what_the_directory_says_to_an_end() {
    // (to the POST, to the GET, whether the row goes)
    for (post, get, is_over) in [
        (fetched(200, ""), None, true),
        (fetched(202, ""), None, true),
        (fetched(404, ""), None, true),
        (fetched(400, ""), Some(fetched(404, "")), true),
        (fetched(409, ""), Some(fetched(410, "")), true),
        (fetched(400, ""), Some(fetched(200, "{}")), false),
        (fetched(400, ""), Some(fetched(429, "")), false),
        (fetched(400, ""), Some(fetched(302, "")), false),
        (fetched(400, ""), Some(Err(Failure::Other)), false),
        (fetched(429, ""), None, false),
        (fetched(302, ""), None, false),
        (fetched(500, ""), None, false),
        (Err(Failure::NoSuchName), None, false),
        (Err(Failure::Unsent), None, false),
    ] {
        let world = World::new();
        let did = lost(&world);
        let what = format!("{post:?}, {get:?}");
        let done = sweep_with(&world, LATER, true, |question| {
            assert_eq!(question.url, format!("https://plc.test/{}", did.replace(':', "%3A")));
            if question.is_post { post.clone() } else { get.clone().expect("a second question") }
        });
        assert_eq!(done.len(), 2 + usize::from(get.is_some()), "{what}");
        assert_eq!(orphans(&world).is_empty(), is_over, "{what}");
    }
}

#[test]
fn one_that_can_not_end_does_not_keep_the_others() {
    // More than are read at a time. The directory's rate limit, or its absence, does stop them.
    let world = World::new();
    let row = row(&world, true, false);
    let name = |number: u32| format!("did:plc:{number:a>24}");
    let fill = || put(&world, 0, (0..250).map(|number| (format!("g/{}", name(number)).into_bytes(), Some(row.write()))).collect());
    fill();
    let is_stuck = |question: &Question| question.url.ends_with("7");
    let done = sweep_with(&world, LATER, false, |question| match question.is_post {
        true if is_stuck(question) => fetched(400, ""),
        true => fetched(200, ""),
        false => fetched(200, "{}"),
    });
    assert_eq!(done.iter().filter(|step| step.starts_with("POST")).count(), 250);
    let left = orphans(&world);
    assert_eq!(left.len(), 25);
    assert!(left.iter().all(|left| left.0.ends_with('7') && left.1.is_claimed && left.1.tries == 1));

    fill();
    let done = sweep_with(&world, LATER, false, |_| fetched(429, ""));
    assert_eq!(done, ["sync", "POST 429"]);
    assert_eq!(orphans(&world).iter().filter(|left| left.1.is_claimed).count(), 1);
}

#[test]
fn a_store_that_takes_nothing_lets_nothing_be_ended() {
    // The claim has to be on disk first.
    let world = World::new();
    lost(&world);
    world.server.store.standin_full(true);
    assert_eq!(sweep_with(&world, LATER, true, nothing), [""; 0]);
    world.server.store.standin_full(false);
    assert_eq!(start(&world, LATER), ["sync", "POST 200"]);
}

#[test]
fn nobody_ends_the_did_of_an_account_whatever_its_row_says() {
    for (is_ours, is_claimed) in [(true, false), (true, true), (false, false), (false, true)] {
        let did = World::new().account("alice").at("did");
        let world = World::with(|config| config.end_dids = vec![did.clone()]);
        settle_in(&world, &did);
        put(&world, 0, vec![(format!("g/{did}").into_bytes(), Some(row(&world, is_ours, is_claimed).write()))]);
        // One that a process before this has left goes, as its account is there.
        let goes = !is_ours && !is_claimed;
        for (number, after) in [LATER, 2 * HOUR, 9 * DAY].into_iter().enumerate() {
            assert_eq!(sweep_with(&world, after, true, nothing), if goes && number == 0 { vec!["sync"] } else { vec![] });
        }
        assert_eq!(orphans(&world).iter().map(|(_, row)| row.is_claimed).collect::<Vec<_>>(), if goes { vec![] } else { vec![is_claimed] });
        assert!(world.server.store.account(&did).is_some());
    }
}

#[test]
fn a_row_that_can_not_be_read_is_left() {
    let world = World::new();
    let bad = [
        ("g/did:plc:a", b"nonsense".to_vec()),
        ("g/did:plc:b", Orphan { operation: "x".into(), ..row(&world, true, true) }.write()),
    ];
    put(&world, 0, bad.iter().map(|(key, value)| (key.as_bytes().to_vec(), Some(value.clone()))).collect());
    let did = lost(&world);
    assert_eq!(start(&world, LATER), ["sync", "POST 200"]);
    assert_eq!(operations(&world), [(did, "plc_operation plc_tombstone".to_string())]);
    assert_eq!(rows(&world, 0, "g/").len(), 2);
}

/// The clock was a year ahead when a row was written, and is right again. That row doesn't wait for a year.
#[test]
fn a_row_from_a_clock_that_was_ahead() {
    const YEAR: u64 = 365 * DAY;
    // It was sent then, and nobody knows whether that is a moment ago. Whoever sent it may still be at it, but not for longer than ten minutes from now.
    let world = World::new();
    let did = lost(&world);
    let key = format!("g/{did}").into_bytes();
    let mut left = orphans(&world).remove(0).1;
    left.sent += YEAR;
    put(&world, 0, vec![(key.clone(), Some(left.write()))]);
    assert_eq!(sweep_with(&world, 0, false, nothing), [""; 0]);
    assert_eq!(sweep_with(&world, 500_000, false, nothing), [""; 0]);
    assert_eq!(sweep_with(&world, LATER, false, |question| directory(&world, question)), ["sync", "POST 200"]);
    // The directory was away then, and the next try has a time.
    let world = World::new();
    let did = lost(&world);
    let key = format!("g/{did}").into_bytes();
    assert_eq!(sweep_with(&world, LATER, false, |_| Err(Failure::Unreachable)), ["sync", "POST none"]);
    let mut left = orphans(&world).remove(0).1;
    assert_eq!(sweep_with(&world, LATER, false, nothing), [""; 0]);
    left.next += YEAR;
    put(&world, 0, vec![(key, Some(left.write()))]);
    assert_eq!(sweep_with(&world, LATER, false, |question| directory(&world, question)), ["POST 200"]);
    assert!(orphans(&world).is_empty());
}

/// The clock is behind for a moment while somebody signs up, so the row looks as if it were from far ahead. An end can't be taken back.
#[test]
fn a_sign_up_while_the_clock_is_behind() {
    for back in [2 * 3_600_000, DAY, 365 * DAY] {
        let world = World::new();
        lost(&world);
        sweep_orphans(&world.server, now_ms() - back, false, &|_| panic!("it asks the directory"), &|_| panic!("it writes"));
        assert!(!orphans(&world).remove(0).1.is_claimed);
    }
}
