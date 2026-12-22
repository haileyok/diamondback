//! What the courier says again, when and for how long, and what it no longer says. The reference has tests of its own for this (space/notifications.test.ts and space/registration.test.ts),
//! which look into its tables and move its clock, so nobody can ask them of another server. These ask the same of ours.

use super::hosts::{SYNCER, UPDATE, at, change, count, host, kinds, register, rows, setup, told};
use super::{Person, Syncer, members, person};
use crate::accounts::steps::Stranger;
use crate::world::{Ask, World, now_ms};
use json::Json;
use server::{Failure, Fetched, Step, courier};
use store::Reads;

const SECOND: u64 = 1000;
const MINUTE: u64 = 60 * SECOND;
const HOUR: u64 = 60 * MINUTE;
const HEARS: &str = "https://dora.zz/xrpc/com.atproto.space.notifyRepoUpdate";
/// Rows of what a host hasn't heard, and of what a syncer hasn't.
const UNHEARD: &[u8] = b"z/t/";
const OWED: &[u8] = b"z/y/";
const RECEIVERS: &[u8] = b"z/n/";

type Answer = Result<(u16, String), Failure>;

/// What a server says from now on. None: 200, and what it hears is in `told`.
fn answers(world: &World, place: &str, answer: Option<Answer>) {
    let mut net = world.net.lock().unwrap();
    match answer {
        Some(answer) => drop(net.pages.insert(place.into(), answer)),
        None => drop(net.pages.remove(place)),
    }
}

fn away() -> Option<Answer> {
    Some(Ok((503, String::new())))
}

fn asked(world: &World, place: &str) -> usize {
    world.net.lock().unwrap().asked.iter().filter(|url| url.ends_with(place)).count()
}

/// How often something was tried in vain, when it is due again, and when that ends. There has to be one row.
fn tries(world: &World, did: &str, prefix: &[u8]) -> (u64, u64, u64) {
    let limits = cbor::Limits { depth: 8, items: 100 };
    let all = rows(world, did, prefix, |_, row| {
        let row = cbor::decode(row, &limits).ok().unwrap();
        ["tries", "due", "ends"].map(|name| if let Some(cbor::Value::Int(number)) = row.get(name) { *number as u64 } else { panic!("no {name}") })
    });
    let [[tries, due, ends]] = all[..] else { panic!("{} rows", all.len()) };
    (tries, due, ends)
}

/// The server's notes that something is due, but for those that say when the row of a deleted space goes.
fn notes(world: &World) -> usize {
    let all = world.server.store.view(0, Reads::Wait).unwrap().scan_meta(b"z/d/", None, 1000).unwrap();
    all.iter().filter(|(key, _)| !key[30..].starts_with(b"z/s/")).count()
}

/// Somebody here who writes in a space of Dora's, who is elsewhere.
fn guest() -> (World, Person, String) {
    let world = World::new();
    let alice = person(&world, "alice");
    let dora = host(&world, "dora");
    let space = format!("at:space/{}/com.example.forum/main", dora.did);
    (world, alice, space)
}

fn rev(world: &World, writer: &Person, space: &str) -> String {
    writer.get(world, "com.atproto.space.getLatestCommit", &format!("space={space}&repo={}", writer.did)).ok().at("commit/rev")
}

/// Turns an account off, and on again.
fn off(world: &World, person: &Person, is_takedown: bool) {
    if is_takedown { takedown(world, person, true) } else { drop(person.post(world, "com.atproto.server.deactivateAccount", "{}").ok()) }
}

/// Gives them with a session that is good: the end of a takedown ends the one from before.
fn on(world: &World, person: &Person, is_takedown: bool) -> Person {
    if !is_takedown {
        world.ask(&Ask::poke("com.atproto.server.activateAccount").bearer(&person.token)).ok();
        return person.clone();
    }
    takedown(world, person, false);
    let body = format!(r#"{{"identifier":"{}","password":"alice-pass"}}"#, person.did);
    Person { token: world.ask(&Ask::post("com.atproto.server.createSession", &body)).ok().at("accessJwt"), ..person.clone() }
}

fn takedown(world: &World, person: &Person, is_down: bool) {
    let body = format!(r#"{{"subject":{{"$type":"com.atproto.admin.defs#repoRef","did":"{}"}},"takedown":{{"applied":{is_down}}}}}"#, person.did);
    world.ask(&Ask::post("com.atproto.admin.updateSubjectStatus", &body).admin()).ok();
}

fn delete(world: &World, person: &Person) {
    world.ask(&Ask::post("com.atproto.admin.deleteAccount", &format!(r#"{{"did":"{}"}}"#, person.did)).admin()).ok();
}

fn delete_space(world: &World, owner: &Person, space: &str) {
    owner.post(world, "com.atproto.space.deleteSpace", &format!(r#"{{"space":"{space}"}}"#)).ok();
}

/// Sends the one message that is due. While `place` hasn't answered yet something else happens, and then this is its answer.
fn meanwhile(world: &World, place: &str, status: u16, event: impl FnOnce()) {
    let (messages, _) = courier::due(&world.server, now_ms() + 100 * HOUR);
    let [message] = &messages[..] else { panic!("{} messages", messages.len()) };
    let mut job = courier::job_of(message);
    let question = loop {
        match world.run(&mut job, Reads::Wait) {
            Step::Fetch(question) if question.url == place => break question,
            Step::Fetch(question) => {
                let answer = world.net.lock().unwrap().answer(&question);
                job.fetched(question, answer);
            }
            _ => panic!("it asks nobody"),
        }
    };
    event();
    job.fetched(question, Ok(Fetched { status, mime: String::new(), etag: String::new(), body: Vec::new(), at: now_ms() }));
    world.finish(&mut job, Reads::Wait);
}

/// Of so many tries in vain each is this long after the one before, or half of it at the least.
#[track_caller]
fn waits(world: &World, did: &str, prefix: &[u8], place: &str, delays: &[u64]) {
    let mut due = 0;
    let ends = tries(world, did, prefix).2;
    for (number, delay) in delays.iter().enumerate() {
        let before = now_ms();
        let count = asked(world, place);
        // Nothing comes a moment too soon.
        if due > 0 {
            world.deliver_at(due - 1);
            assert_eq!(asked(world, place), count, "try {number}");
        }
        world.deliver_at(due.max(before));
        assert_eq!(asked(world, place), count + 1, "try {number}");
        let now = tries(world, did, prefix);
        assert_eq!((now.0, now.2), (number as u64 + 1, ends), "try {number}");
        assert!(now.1 >= before + delay / 2 && now.1 <= now_ms() + delay, "try {number}: {} s", (now.1 - before) / SECOND);
        due = now.1;
    }
}

// ---- What a space's host has to hear

#[test]
fn how_long_a_host_is_told_again() {
    let (world, alice, space) = guest();
    answers(&world, HEARS, away());
    let before = now_ms();
    alice.note(&world, &space, "a", "x");
    let ends = tries(&world, &alice.did, UNHEARD).2;
    assert!((before + 24 * HOUR..=now_ms() + 24 * HOUR).contains(&ends));
    waits(&world, &alice.did, UNHEARD, HEARS, &[1, 2, 4, 8, 16, 32, 60, 60, 60].map(|count| count * MINUTE));
    // The last one is right at the end.
    let last = now_ms() + MINUTE / 2;
    change(&world, &alice.did, UNHEARD, "ends", cbor::Value::Int(last as i64));
    world.deliver_at(tries(&world, &alice.did, UNHEARD).1);
    assert_eq!(tries(&world, &alice.did, UNHEARD), (10, last, last));

    // Something newer begins anew.
    let before = now_ms();
    alice.note(&world, &space, "b", "x");
    let (count, due, ends) = tries(&world, &alice.did, UNHEARD);
    assert!(count == 0 && due <= now_ms() && ends >= before + 24 * HOUR);
    assert_eq!(notes(&world), 1);
    answers(&world, HEARS, None);
    world.deliver();
    let heard = told(&world);
    assert_eq!((heard.len(), at(&heard[0], "repoRev")), (1, rev(&world, &alice, &space)));
    assert_eq!((count_of(&world, &alice), notes(&world)), (0, 0));
}

fn count_of(world: &World, writer: &Person) -> usize {
    count(world, &writer.did, UNHEARD)
}

/// The host answers for an older write when there is a newer one already. Whatever it says, the newer one is still to be told.
#[test]
fn a_write_while_its_host_hears_of_another() {
    for status in [200, 403, 503] {
        let (world, alice, space) = guest();
        alice.note(&world, &space, "a", "x");
        let older = rev(&world, &alice, &space);
        meanwhile(&world, HEARS, status, || drop(alice.note(&world, &space, "b", "x")));
        world.deliver();
        let heard = told(&world);
        let newer = rev(&world, &alice, &space);
        assert!(older < newer);
        assert_eq!(heard.iter().map(|one| at(one, "repoRev")).collect::<Vec<_>>(), [newer], "{status}");
        assert_eq!((count_of(&world, &alice), notes(&world)), (0, 0), "{status}");
    }
}

/// If the newer one can't be told either, it waits by itself, and not as long as the older one has waited already.
#[test]
fn a_write_that_waits_in_the_place_of_another() {
    for status in [200, 503] {
        let (world, alice, space) = guest();
        answers(&world, HEARS, away());
        alice.note(&world, &space, "a", "x");
        for _ in 0..4 {
            world.deliver_at(now_ms() + HOUR);
        }
        assert_eq!(tries(&world, &alice.did, UNHEARD).0, 4);
        meanwhile(&world, HEARS, status, || drop(alice.note(&world, &space, "b", "x")));
        let (count, due, _) = tries(&world, &alice.did, UNHEARD);
        assert!(count == 1 && due <= now_ms() + MINUTE, "{status}: {count}");
        answers(&world, HEARS, None);
        world.deliver_at(due);
        assert_eq!(at(&told(&world)[0], "repoRev"), rev(&world, &alice, &space), "{status}");
        assert_eq!((count_of(&world, &alice), notes(&world)), (0, 0), "{status}");
    }
}

/// A no is the end, also if it comes after some tries in vain, and also if it is about something newer than what has waited.
#[test]
fn a_host_that_refuses_at_last() {
    for has_newer in [false, true] {
        let (world, alice, space) = guest();
        answers(&world, HEARS, away());
        alice.note(&world, &space, "a", "x");
        world.deliver();
        answers(&world, HEARS, Some(Ok((403, r#"{"error":"Forbidden"}"#.into()))));
        if has_newer {
            alice.note(&world, &space, "b", "x");
        }
        let before = asked(&world, HEARS);
        world.deliver_at(now_ms() + MINUTE);
        assert_eq!((asked(&world, HEARS), count_of(&world, &alice), notes(&world)), (before + 1, 0, 0));
        world.deliver_at(now_ms() + 30 * HOUR);
        assert_eq!(asked(&world, HEARS), before + 1);
    }
}

/// Nobody hears of an account that is off. It waits.
#[test]
fn a_writer_who_is_off() {
    for is_takedown in [false, true] {
        let (world, alice, space) = guest();
        answers(&world, HEARS, away());
        alice.note(&world, &space, "a", "x");
        world.deliver();
        answers(&world, HEARS, None);
        off(&world, &alice, is_takedown);
        let before = asked(&world, HEARS);
        world.deliver_at(now_ms() + MINUTE);
        assert_eq!((asked(&world, HEARS), tries(&world, &alice.did, UNHEARD).0), (before, 2));
        on(&world, &alice, is_takedown);
        world.deliver_at(now_ms() + 2 * MINUTE);
        assert_eq!((told(&world).len(), count_of(&world, &alice), notes(&world)), (1, 0, 0));
    }
}

#[test]
fn a_writer_who_is_gone() {
    let (world, alice, space) = guest();
    answers(&world, HEARS, away());
    alice.note(&world, &space, "a", "x");
    world.deliver();
    delete(&world, &alice);
    answers(&world, HEARS, None);
    let before = asked(&world, HEARS);
    world.deliver_at(now_ms() + HOUR);
    assert_eq!((asked(&world, HEARS), told(&world).len(), notes(&world)), (before, 0, 0));
}

/// The space's authority is here. Nobody is asked where it is, whatever state it is in, as long as its document doesn't say that it's elsewhere.
#[test]
fn an_authority_who_is_here() {
    let (world, alice, bob, space) = setup(&members(""));
    // Not a member, so it doesn't count, and nothing is left to do.
    bob.note(&world, &space, "a", "x");
    assert_eq!((count_of(&world, &bob), count(&world, &alice.did, b"z/w/"), notes(&world)), (0, 0, 0));
    alice.invite(&world, &space, &bob.did, false, true);
    for (number, is_takedown) in [false, true].into_iter().enumerate() {
        off(&world, &alice, is_takedown);
        bob.note(&world, &space, &format!("b{number}"), "x");
        world.deliver();
        assert_eq!(count_of(&world, &bob), 0);
        let known = rows(&world, &alice.did, b"z/w/", |_, row| {
            let row = cbor::decode(row, &cbor::Limits { depth: 8, items: 100 }).ok().unwrap();
            if let Some(cbor::Value::Text(rev)) = row.get("rev") { rev.clone() } else { panic!("no rev") }
        });
        assert_eq!(known, [rev(&world, &bob, &space)]);
        on(&world, &alice, is_takedown);
    }
    assert!(told(&world).is_empty());
}

/// The authority has moved, and its account here is off. Its document names the new server, and that one hears of the write.
#[test]
fn an_authority_who_has_moved() {
    for is_takedown in [false, true] {
        let (world, alice, bob, space) = setup(&members(r#""publicWrite":true"#));
        // The server has asked for her document a moment ago, and it still names this one.
        Syncer::new(&world, &space, &alice).read(&world, "com.atproto.space.listWriters", &space, &alice.did, "").ok();
        off(&world, &alice, is_takedown);
        let url = format!("https://plc.test/{}", alice.did.replace(':', "%3A"));
        let document = format!(r##"{{"id":"{}","service":[{{"id":"#atproto_pds","type":"AtprotoPersonalDataServer","serviceEndpoint":"https://dora.zz"}}]}}"##, alice.did);
        world.net.lock().unwrap().pages.insert(url, Ok((200, document)));
        world.net.lock().unwrap().syncers.push("https://dora.zz".into());
        bob.note(&world, &space, "a", "x");
        world.deliver();
        let heard = std::mem::take(&mut world.net.lock().unwrap().told);
        assert_eq!(heard.iter().map(|one| one.0.as_str()).collect::<Vec<_>>(), [HEARS]);
        assert_eq!((at(&heard[0].1, "repo"), at(&heard[0].1, "repoRev")), (bob.did.clone(), rev(&world, &bob, &space)));
        // The list here is right all the same, if she comes back.
        assert_eq!((count_of(&world, &bob), count(&world, &alice.did, b"z/w/")), (0, 1));
    }
}

// ---- What a syncer has to hear

/// Two members go at once, and the list of members is published, which is a write of the authority's. None of the three takes another's place, and of several about the same writer the last one goes.
#[test]
fn each_writer_who_goes_is_told_of() {
    let (world, alice, bob, space) = setup(&members(r#""publicRead":true,"publishMembers":true"#));
    let carol = person(&world, "carol");
    for one in [&bob, &carol] {
        alice.invite(&world, &space, &one.did, true, true);
        one.note(&world, &space, "a", "x");
    }
    world.deliver();
    register(&world, &space, "t").ok();
    told(&world);
    bob.note(&world, &space, "b", "x");
    alice.post(&world, "com.atproto.memberspace.removeMembers", &format!(r#"{{"space":"{space}","dids":["{}","{}"]}}"#, carol.did, bob.did)).ok();
    world.deliver();
    let heard = told(&world);
    let mut all: Vec<(String, String)> = heard.iter().map(|one| (at(one, "update/repo"), at(one, "update/$type").rsplit('#').next().unwrap().to_string())).collect();
    all.sort();
    let mut expected = vec![(alice.did.clone(), "repoWrite".to_string()), (bob.did.clone(), "repoRemoved".to_string()), (carol.did.clone(), "repoRemoved".to_string())];
    expected.sort();
    assert_eq!(all, expected);
    // In the space's order, though there was one about Bob before those
    assert!(heard.iter().map(|one| at(one, "update/spaceRev")).is_sorted());
}

/// All who hear of the space so far have had their time.
fn lapse(world: &World, authority: &Person) {
    change(world, &authority.did, RECEIVERS, "until", cbor::Value::Int(now_ms() as i64 - 1000));
}

fn confirmations(told: &[Json]) -> usize {
    told.iter().filter(|one| !at(one, "challenge").is_empty()).count()
}

/// A space with a syncer that can't be reached and has to hear that the space is gone, or that its own time is over.
fn owing(is_deletion: bool) -> (World, Person, String) {
    let (world, alice, _, space) = setup(&members(r#""publicRead":true"#));
    register(&world, &space, "t").ok();
    told(&world);
    answers(&world, UPDATE, away());
    if is_deletion {
        delete_space(&world, &alice, &space);
    } else {
        lapse(&world, &alice);
        alice.note(&world, &space, "a", "x");
    }
    (world, alice, space)
}

#[test]
fn how_long_a_syncer_is_told_again() {
    for is_deletion in [true, false] {
        let before = now_ms();
        let (world, alice, space) = owing(is_deletion);
        let ends = tries(&world, &alice.did, OWED).2;
        assert!((before + 72 * HOUR..=now_ms() + 72 * HOUR).contains(&ends));
        waits(&world, &alice.did, OWED, UPDATE, &[1, 10, 60, 360, 720, 720, 720].map(|count| count * MINUTE));
        // The end isn't a time to try, but whatever fails after it was the last.
        change(&world, &alice.did, OWED, "ends", cbor::Value::Int(now_ms() as i64 + 1000));
        let due = tries(&world, &alice.did, OWED).1;
        world.deliver_at(due);
        let (count_now, due, _) = tries(&world, &alice.did, OWED);
        assert!(count_now == 8 && due > now_ms() + 5 * HOUR);
        change(&world, &alice.did, OWED, "ends", cbor::Value::Int(now_ms() as i64 - 1));
        assert_eq!(count(&world, &alice.did, RECEIVERS), !is_deletion as usize);
        let before = asked(&world, UPDATE);
        world.deliver_at(due);
        assert_eq!((asked(&world, UPDATE), count(&world, &alice.did, OWED), notes(&world)), (before + 1, 0, 0));
        // A syncer that never heard that its time was over isn't told anything any more.
        assert_eq!(count(&world, &alice.did, RECEIVERS), 0);
        if !is_deletion {
            answers(&world, UPDATE, None);
            alice.note(&world, &space, "b", "x");
            world.deliver();
            assert!(told(&world).is_empty());
        }
    }
}

/// It comes back in time.
#[test]
fn a_syncer_that_is_back() {
    for (is_deletion, kind) in [(true, "spaceDeleted"), (false, "registrationExpired")] {
        let (world, alice, _) = owing(is_deletion);
        world.deliver();
        answers(&world, UPDATE, None);
        world.deliver_at(now_ms() + MINUTE);
        assert_eq!(kinds(&told(&world)), [kind]);
        assert_eq!((count(&world, &alice.did, OWED), notes(&world)), (0, 0));
    }
}

/// It doesn't want to hear it, and that is all. Whoever doesn't want to know that their time is over has to begin anew.
#[test]
fn a_syncer_that_refuses() {
    for status in [400, 401, 404, 410] {
        for is_deletion in [true, false] {
            let (world, alice, space) = owing(is_deletion);
            answers(&world, UPDATE, Some(Ok((status, r#"{"error":"InvalidToken"}"#.into()))));
            let before = asked(&world, UPDATE);
            world.deliver();
            assert_eq!((asked(&world, UPDATE), count(&world, &alice.did, OWED), notes(&world)), (before + 1, 0, 0), "{status}");
            assert_eq!(count(&world, &alice.did, RECEIVERS), 0, "{status}");
            if !is_deletion {
                register(&world, &space, "t").ok();
                assert_eq!((confirmations(&told(&world)), count(&world, &alice.did, RECEIVERS)), (1, 1));
            }
        }
    }
    // One whose time isn't over may refuse as it likes. The next update shows it what it has missed.
    let (world, alice, _, space) = setup(&members(r#""publicRead":true"#));
    register(&world, &space, "t").ok();
    answers(&world, UPDATE, Some(Ok((401, String::new()))));
    for key in ["a", "b"] {
        alice.note(&world, &space, key, "x");
        world.deliver();
    }
    assert_eq!((asked(&world, UPDATE), count(&world, &alice.did, RECEIVERS)), (2, 1));
}

/// A syncer that has registered again meanwhile isn't told that its time is over, and hears of all else.
#[test]
fn a_syncer_that_has_registered_again() {
    let (world, alice, space) = owing(false);
    world.deliver();
    told(&world);
    register(&world, &space, "t").ok();
    assert_eq!(confirmations(&told(&world)), 0);
    answers(&world, UPDATE, None);
    world.deliver_at(now_ms() + MINUTE);
    assert_eq!((told(&world).len(), count(&world, &alice.did, OWED), notes(&world)), (0, 0, 0));
    alice.note(&world, &space, "b", "x");
    world.deliver();
    assert_eq!(kinds(&told(&world)), ["repoWrite"]);

    // If that time is over too before it has heard of the first one, it hears that once, and it doesn't take longer for that.
    let (world, alice, space) = owing(false);
    for _ in 0..3 {
        world.deliver_at(now_ms() + HOUR);
    }
    register(&world, &space, "t").ok();
    lapse(&world, &alice);
    let before = tries(&world, &alice.did, OWED);
    alice.note(&world, &space, "b", "x");
    assert_eq!((tries(&world, &alice.did, OWED), before.0), (before, 3));
    told(&world);
    answers(&world, UPDATE, None);
    world.deliver_at(before.1);
    world.deliver_at(now_ms() + 80 * HOUR);
    assert_eq!((kinds(&told(&world)), count(&world, &alice.did, OWED), notes(&world)), (vec!["registrationExpired".to_string()], 0, 0));
}

#[test]
fn an_authority_who_is_off_or_gone() {
    for is_deletion in [true, false] {
        for is_takedown in [true, false] {
            let (world, alice, _) = owing(is_deletion);
            world.deliver();
            answers(&world, UPDATE, None);
            off(&world, &alice, is_takedown);
            world.deliver_at(now_ms() + MINUTE);
            assert_eq!((told(&world).len(), tries(&world, &alice.did, OWED).0), (0, 2));
            on(&world, &alice, is_takedown);
            world.deliver_at(now_ms() + 11 * MINUTE);
            assert_eq!((told(&world).len(), count(&world, &alice.did, OWED), notes(&world)), (1, 0, 0));
        }
        // Its account is gone, which syncers hear on the firehose.
        let (world, alice, _) = owing(is_deletion);
        world.deliver();
        answers(&world, UPDATE, None);
        delete(&world, &alice);
        world.deliver_at(now_ms() + HOUR);
        assert_eq!((told(&world).len(), notes(&world)), (0, 0));
    }
}

/// Of a space that is gone nobody needs to hear that their time there is over.
#[test]
fn a_deletion_goes_before_an_expiry() {
    let (world, alice, space) = owing(false);
    for _ in 0..3 {
        world.deliver_at(now_ms() + HOUR);
    }
    let before = now_ms();
    delete_space(&world, &alice, &space);
    let (count_now, due, ends) = tries(&world, &alice.did, OWED);
    assert!(count_now == 0 && due <= now_ms() && ends >= before + 72 * HOUR);
    answers(&world, UPDATE, None);
    world.deliver();
    assert_eq!(kinds(&told(&world)), ["spaceDeleted"]);
    assert_eq!((count(&world, &alice.did, OWED), notes(&world)), (0, 0));
}

/// The space is there again before the syncer has heard that it was gone, and the syncer's time in the new one is over. That is what it has to hear then.
#[test]
fn an_expiry_after_a_deletion_that_is_over() {
    let (world, alice, space) = owing(true);
    world.deliver();
    assert_eq!(alice.space(&world, "main", &members(r#""publicRead":true"#)), space);
    register(&world, &space, "t").ok();
    lapse(&world, &alice);
    told(&world);
    answers(&world, UPDATE, None);
    alice.note(&world, &space, "a", "x");
    world.deliver();
    assert_eq!(kinds(&told(&world)), ["registrationExpired"]);
    world.deliver_at(now_ms() + HOUR);
    assert_eq!((told(&world).len(), count(&world, &alice.did, OWED), notes(&world)), (0, 0, 0));
}

/// The syncer hears of a deletion, and while it does the space comes back and is deleted once more.
#[test]
fn a_deletion_while_another_is_told() {
    for status in [200, 400, 503] {
        let (world, alice, space) = owing(true);
        meanwhile(&world, UPDATE, status, || {
            // No server answers sooner than that.
            std::thread::sleep(std::time::Duration::from_millis(2));
            assert_eq!(alice.space(&world, "main", &members(r#""publicRead":true"#)), space);
            register(&world, &space, "t").ok();
            delete_space(&world, &alice, &space);
        });
        told(&world);
        // The answer was about the first one. The second is still to be told, as if nobody had tried.
        assert_eq!(tries(&world, &alice.did, OWED).0, 0, "{status}");
        answers(&world, UPDATE, None);
        world.deliver_at(now_ms() + MINUTE);
        assert_eq!(kinds(&told(&world)), ["spaceDeleted"], "{status}");
        assert_eq!((count(&world, &alice.did, OWED), notes(&world)), (0, 0), "{status}");
    }
}

/// Nobody hears anything while the authority is off, and nothing is noted either. The first update after that finds out whose time is over.
#[test]
fn whose_time_was_over_while_the_authority_was_off() {
    for is_takedown in [false, true] {
        let (world, alice, bob, space) = setup(&members(r#""publicRead":true,"publicWrite":true"#));
        register(&world, &space, "late").ok();
        lapse(&world, &alice);
        register(&world, &space, "t").ok();
        told(&world);
        off(&world, &alice, is_takedown);
        bob.note(&world, &space, "a", "x");
        world.deliver();
        assert_eq!((told(&world).len(), count(&world, &alice.did, OWED)), (0, 0));
        let alice = on(&world, &alice, is_takedown);
        bob.note(&world, &space, "b", "x");
        world.deliver();
        let mut heard: Vec<(String, String)> = told(&world).iter().map(|one| (at(one, "token"), kinds(std::slice::from_ref(one)).remove(0))).collect();
        heard.sort();
        assert_eq!(heard, [("late".to_string(), "registrationExpired".to_string()), ("t".to_string(), "repoWrite".to_string())]);
        // And when the space goes both hear that.
        delete_space(&world, &alice, &space);
        world.deliver();
        assert_eq!(kinds(&told(&world)), ["spaceDeleted", "spaceDeleted"]);
    }
}
