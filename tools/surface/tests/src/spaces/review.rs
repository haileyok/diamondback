//! What a reader of the code found that shouldn't be so. Each test says what should hold, and fails until it does.

use super::hosts::{count, setup};
use super::{AUTHORIZE, Person, Syncer, any_key, members, person};
use crate::accounts::steps::Stranger;
use crate::oauth::methods::{self, allowed, by, by_with, own, world as world_with_apps};
use crate::oauth::pushes;
use crate::world::{Ask, World, now_ms};
use curve::Curve;

const CLEAR: &str = "com.atproto.space.clearRecords";
const PUT: &str = "com.atproto.space.putRecord";
const NOTIFY: &str = "com.atproto.space.notifyRepoUpdate";
const LIST: &str = "com.atproto.space.listRecords";
const SYNCER: &str = "https://syncer.zz";

fn alice(world: &World) -> Person {
    let did = world.ask(&Ask::get("com.atproto.identity.resolveHandle", "handle=alice.pds.test")).ok().at("did");
    Person { did, token: own(world) }
}

// ---- What is said without being asked

/// An app that somebody has only signed in with.
#[test]
fn an_app_without_a_scope_does_not_hear_where_somebody_has_written() {
    let world = world_with_apps();
    let alice = alice(&world);
    let space = alice.space(&world, "main", &members(""));
    alice.note(&world, &space, "a", "x");
    let app = allowed(&world, "atproto");
    let says = |nsid: &str, space: &str, rest: &str| {
        let ask = Ask::post(nsid, &format!(r#"{{"space":"{space}","repo":"{}"{rest}}}"#, alice.did));
        let reply = world.ask(&by(&world, &ask, &app));
        (reply.status, reply.text().replace("skey=none", "skey=main"))
    };
    let none = space.replace("/main", "/none");
    let mut all = Vec::new();
    let (there, not_there) = (says(CLEAR, &space, ""), says(CLEAR, &none, ""));
    if there != not_there {
        all.push(format!("clearRecords\n  {there:?}\n  {not_there:?}"));
    }
    let put = |space: &str, rkey: &str| says(PUT, space, &format!(r#","collection":"com.example.note","rkey":"{rkey}","record":{{}}"#));
    let (there, not_there) = (put(&space, "a"), put(&space, "b"));
    if there != not_there {
        all.push(format!("putRecord\n  {there:?}\n  {not_there:?}"));
    }
    assert!(all.is_empty(), "{}", all.join("\n"));
}

/// DESIGN.md, "What a stranger can have us do": a stranger doesn't learn whether a space exists.
#[test]
fn a_stranger_does_not_hear_whether_a_space_exists() {
    let world = World::new();
    let alice = person(&world, "alice");
    let space = alice.space(&world, "diary", &members(""));
    let dora = Stranger::new(&world, "dora");
    let says = |space: &str| {
        let body = format!(r#"{{"space":"{space}","repo":"{}","repoRev":"3kaaaaaaaaa2a","data":{{"$bytes":"{}"}}}}"#, dora.did, "A".repeat(43));
        let reply = world.ask(&Ask::post(NOTIFY, &body).bearer(&dora.token_for(&alice.did, NOTIFY)));
        (reply.status, reply.text())
    };
    assert_eq!(says(&space), says(&space.replace("/diary", "/none")));
}

/// The same for one that an app of somebody else's manages. Without an answer of that app nobody can say who may read, but that there is a space is said all the same.
#[test]
fn nor_whether_somebody_manages_one() {
    let world = World::new();
    let alice = person(&world, "alice");
    let space = alice.space(&world, "diary", r#"{"$type":"com.atproto.managedspace.policy","managingApp":"did:web:manager.zz#app"}"#);
    let holder = any_key(Curve::P256).public().to_did_key();
    let says = |space: &str| {
        let reply = world.ask(&Ask::post(AUTHORIZE, &format!(r#"{{"space":"{space}","credentialKey":"{holder}"}}"#)));
        (reply.status, reply.text())
    };
    assert_eq!(says(&space), says(&space.replace("/diary", "/none")));
}

/// `importedBlobs` counts those that only a space names, and any app password and every app hears it.
#[test]
fn the_state_of_an_account_does_not_count_what_is_in_spaces() {
    let world = World::new();
    let alice = person(&world, "alice");
    let space = alice.space(&world, "main", &members(""));
    let imported = || alice.get(&world, "com.atproto.server.checkAccountStatus", "").ok().at("importedBlobs");
    let before = imported();
    let blob = world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"hello").bearer(&alice.token)).ok().at("blob/ref/$link");
    let record = format!(r#"{{"file":{{"$type":"blob","ref":{{"$link":"{blob}"}},"mimeType":"text/plain","size":5}}}}"#);
    let body = format!(r#"{{"space":"{space}","repo":"{}","collection":"com.example.note","rkey":"a","record":{record}}}"#, alice.did);
    alice.post(&world, super::CREATE, &body).ok();
    assert_eq!(imported(), before);
}

// ---- What a credential is good for

#[test]
fn a_credential_is_not_for_a_space_that_came_later_with_the_same_name() {
    let world = World::new();
    let (alice, bob) = (person(&world, "alice"), person(&world, "bob"));
    let space = alice.space(&world, "main", &members(""));
    alice.invite(&world, &space, &bob.did, true, false);
    let syncer = Syncer::new(&world, &space, &bob);
    alice.post(&world, "com.atproto.space.deleteSpace", &format!(r#"{{"space":"{space}"}}"#)).ok();
    // Bob is no member of the new one.
    assert_eq!(alice.space(&world, "main", &members("")), space);
    alice.note(&world, &space, "a", "not for Bob");
    let reply = syncer.read(&world, LIST, &space, &alice.did, "");
    assert!(!reply.text().contains("not for Bob"), "{}", reply.text());
}

// ---- What one can take from others

/// It signs in, asks for nothing, and sends files that it may not send. Whether it is let in comes after the count of what it has sent.
fn uses_up(file: &[u8], count: usize) {
    let mut world = world_with_apps();
    let alice = alice(&world);
    let space = alice.space(&world, "main", &members(""));
    let app = allowed(&world, "atproto");
    std::sync::Arc::get_mut(&mut world.server).unwrap().limits = server::Limits::new(true);
    let file = Ask::upload("com.atproto.space.importRepo", methods::ARCHIVE, file);
    let nonce = pushes::nonce(&world);
    for number in 0..count {
        let mut ask = by_with(&nonce, &file, &app);
        // From some addresses, as each may ask 3,000 times in five minutes.
        ask.ip = format!("192.0.2.{}", 1 + number / 2500);
        assert!([400, 403, 429].contains(&world.ask(&ask).status));
    }
    let mut ask = Ask::post("com.atproto.memberspace.removeMembers", &format!(r#"{{"space":"{space}","dids":["did:web:a.zz"]}}"#)).bearer(&alice.token);
    ask.ip = "192.0.2.77".into();
    let reply = world.ask(&ask);
    assert_eq!(reply.status, 200, "after {count} files of an app that may do nothing: {}", reply.text());
}

#[test]
fn an_app_without_a_scope_does_not_use_up_what_its_person_may_write() {
    uses_up(&methods::repo_file("did:web:a.zz"), 5100);
}

/// Packed they are 30 KB each.
#[test]
fn nor_with_four_large_files() {
    uses_up(&vec![0; 31_000_000], 4);
}

/// It is refused after its request was counted, since the body says which space it is about. So it pays with points of its own.
#[test]
fn nor_with_records() {
    let mut world = world_with_apps();
    let alice = alice(&world);
    let space = alice.space(&world, "main", &members(""));
    let app = allowed(&world, "atproto");
    std::sync::Arc::get_mut(&mut world.server).unwrap().limits = server::Limits::new(true);
    let text = "x".repeat(900_000);
    let ask = Ask::post(super::CREATE, &format!(r#"{{"space":"{space}","repo":"{}","collection":"com.example.note","record":{{"text":"{text}"}}}}"#, alice.did));
    let nonce = pushes::nonce(&world);
    // Some 50 points each, and there are 5,000 an hour. In the end it has none left itself.
    let all: Vec<u16> = (0..120).map(|_| world.ask(&by_with(&nonce, &ask, &app)).status).collect();
    assert_eq!((all[0], *all.last().unwrap()), (403, 429));
    alice.note(&world, &space, "a", "x");
}

fn register(world: &World, space: &str, endpoint: &str, token: &str, holder: &str, ip: &str) -> crate::world::Reply {
    let mut ask = Ask::post(AUTHORIZE, &format!(r#"{{"space":"{space}","credentialKey":"{holder}","notify":{{"endpoint":"{endpoint}","token":"{token}"}}}}"#));
    ask.ip = ip.into();
    world.ask(&ask)
}

/// A stranger who has an endpoint and nothing else takes all the places of a public space. Whoever comes after that gets no credential at all.
#[test]
fn a_stranger_does_not_keep_others_from_reading_a_public_space() {
    let (world, _, _, space) = setup(&members(r#""publicRead":true"#));
    let holder = any_key(Curve::P256).public().to_did_key();
    for number in 0..200 {
        register(&world, &space, SYNCER, &format!("t{number}"), &holder, "192.0.2.1").ok();
    }
    world.net.lock().unwrap().syncers.push("https://honest.zz".into());
    register(&world, &space, "https://honest.zz", "t", &holder, "198.51.100.1").ok();
}

/// All spaces of an authority have 20,000 of these an hour between them. A public one is enough to use them up for the others.
#[test]
fn a_stranger_does_not_keep_others_from_an_authoritys_private_spaces() {
    let (mut world, alice, bob, public) = setup(&members(r#""publicRead":true"#));
    let private = alice.space(&world, "private", &members(""));
    alice.invite(&world, &private, &bob.did, true, false);
    std::sync::Arc::get_mut(&mut world.server).unwrap().limits = server::Limits::new(true);
    let holder = any_key(Curve::P256).public().to_did_key();
    let mut count = 0;
    while count < 20_100 && register(&world, &public, SYNCER, "t", &holder, &format!("192.0.2.{}", 1 + count / 2900)).status == 200 {
        count += 1;
    }
    let mut ask = Ask::get("com.atproto.space.getDelegationToken", &format!("space={private}")).bearer(&bob.token);
    ask.ip = "198.51.100.1".into();
    let delegation = world.ask(&ask).ok().at("token");
    let body = format!(r#"{{"space":"{private}","credentialKey":"{holder}","delegationToken":"{delegation}","notify":{{"endpoint":"{SYNCER}","token":"bob"}}}}"#);
    let mut ask = Ask::post(AUTHORIZE, &body);
    ask.ip = "198.51.100.1".into();
    let reply = world.ask(&ask);
    assert_eq!(reply.status, 200, "after {count} requests about another space: {}", reply.text());
}

/// Ten DIDs, which cost nothing, and nobody can have a credential revoked here for an hour.
#[test]
fn strangers_do_not_keep_an_authority_from_revoking() {
    const NAME: &str = "com.atproto.space.notifyCredentialsRevoked";
    let mut world = World::new();
    let bob = person(&world, "bob");
    std::sync::Arc::get_mut(&mut world.server).unwrap().limits = server::Limits::new(true);
    let says = |who: &Stranger, ids: &str, ip: String| {
        let space = format!("at:space/{}/com.example.forum/main", who.did);
        let mut ask = Ask::post(NAME, &format!(r#"{{"space":"{space}","credentials":[{ids}]}}"#)).bearer(&who.token_for(&bob.did, NAME));
        ask.ip = ip;
        world.ask(&ask)
    };
    let mut requests = 0;
    for number in 0..11 {
        let who = Stranger::new(&world, &format!("stranger-{number}"));
        for page in 0..100 {
            let ids = (0..100).map(|id| format!(r#""{page}-{id}""#)).collect::<Vec<_>>().join(",");
            says(&who, &ids, format!("192.0.2.{}", 1 + requests / 2900));
            requests += 1;
        }
    }
    let dora = Stranger::new(&world, "dora");
    let reply = says(&dora, r#""stolen""#, "198.51.100.1".into());
    assert_eq!(reply.status, 200, "after {requests} requests of strangers: {}", reply.text());
}

/// Whether the syncer of a quiet space hears of a write there, after so many writes in a space of somebody else's that has 200 slow ones.
fn is_heard_after(writes: usize) -> bool {
    let (world, alice, bob, loud) = setup(&members(r#""publicRead":true,"publicWrite":true"#));
    let quiet = bob.space(&world, "quiet", &members(r#""publicRead":true"#));
    let holder = any_key(Curve::P256).public().to_did_key();
    for number in 0..200 {
        register(&world, &loud, SYNCER, &format!("t{number}"), &holder, "192.0.2.1").ok();
    }
    world.net.lock().unwrap().syncers.push("https://honest.zz".into());
    register(&world, &quiet, "https://honest.zz", "t", &holder, "192.0.2.2").ok();
    // Nothing of it goes out meanwhile, as the syncers take ten seconds each.
    for number in 0..writes {
        alice.note(&world, &loud, &format!("a{number}"), "x");
    }
    bob.note(&world, &quiet, "a", "x");
    world.net.lock().unwrap().told.clear();
    world.deliver();
    let net = world.net.lock().unwrap();
    net.told.iter().any(|one| one.0.starts_with("https://honest.zz"))
}

/// Whoever has a space with many slow syncers fills the room that updates wait in, for all authorities.
#[test]
fn one_space_does_not_silence_all_others() {
    assert!(is_heard_after(49));
    assert!(is_heard_after(50), "50 writes elsewhere, and nobody hears of this space any more");
}

/// The endpoint has no limit but the body's, and only its host counts. Each update that waits has all of it.
#[test]
fn an_endpoint_has_a_limit() {
    let (world, alice, _, space) = setup(&members(r#""publicRead":true"#));
    let holder = any_key(Curve::P256).public().to_did_key();
    let endpoint = format!("{SYNCER}/{}", "x".repeat(140_000));
    let reply = register(&world, &space, &endpoint, "t", &holder, "192.0.2.1");
    if reply.status == 200 {
        alice.note(&world, &space, "a", "x");
        let waits: usize = world.server.courier.next_news().iter().map(|(news, _)| news.endpoint.len()).sum();
        assert!(waits < 1024, "one update for one syncer takes {waits} bytes while it waits, and 10,000 may wait");
    }
}

/// Spaces that were made and deleted leave a row each, and don't count among the 10,000 that an account may have. listSpaces reads all of them.
#[test]
fn deleted_spaces_do_not_pile_up() {
    let world = World::new();
    let alice = person(&world, "alice");
    for number in 0..300 {
        let space = alice.space(&world, &format!("s{number}"), &members(""));
        alice.post(&world, "com.atproto.space.deleteSpace", &format!(r#"{{"space":"{space}"}}"#)).ok();
    }
    world.deliver_at(now_ms() + 200 * 3_600_000);
    assert!(count(&world, &alice.did, b"z/s/") < 300, "{} rows", count(&world, &alice.did, b"z/s/"));
}

// ---- Two at once

/// A public record and one in a space name the same blob, and both go at the same moment. Each leaves the file to the other.
#[test]
fn a_blob_that_both_sides_give_up_at_once_goes() {
    both_give_up("com.atproto.repo.deleteRecord", "com.atproto.space.deleteRecord");
}

#[test]
fn whichever_of_them_is_the_first() {
    both_give_up("com.atproto.space.deleteRecord", "com.atproto.repo.deleteRecord");
}

fn both_give_up(first: &'static str, second: &str) {
    let world = World::new();
    let alice = person(&world, "alice");
    let space = alice.space(&world, "main", &members(""));
    let blob = world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"hello").bearer(&alice.token)).ok().at("blob/ref/$link");
    let record = format!(r#"{{"file":{{"$type":"blob","ref":{{"$link":"{blob}"}},"mimeType":"text/plain","size":5}}}}"#);
    alice.post(&world, super::CREATE, &format!(r#"{{"space":"{space}","repo":"{}","collection":"com.example.note","rkey":"a","record":{record}}}"#, alice.did)).ok();
    alice.post(&world, "com.atproto.repo.createRecord", &format!(r#"{{"repo":"{}","collection":"com.example.note","rkey":"a","record":{record}}}"#, alice.did)).ok();
    let (server, token) = (world.server.clone(), alice.token.clone());
    let body = |method: &str| {
        let space = if method.contains(".space.") { format!(r#""space":"{space}","#) } else { String::new() };
        format!(r#"{{{space}"repo":"{}","collection":"com.example.note","rkey":"a"}}"#, alice.did)
    };
    // Right before the second one's batch is written the first one goes.
    let (begins, ends) = (body(first), body(second));
    let public = move || {
        let mut job = Ask::post(first, &begins).bearer(&token).job();
        let step = job.run(&server, store::Reads::Wait);
        assert!(matches!(step, server::Step::Commit(..)));
        job.clean(&server);
    };
    world.server.store.standin_meanwhile(Box::new(public));
    alice.post(&world, second, &ends).ok();
    world.deliver_at(now_ms() + 200 * 3_600_000);
    assert_eq!((count(&world, &alice.did, b"x/"), count(&world, &alice.did, b"z/u/")), (0, 0), "somebody still names it");
    assert_eq!(count(&world, &alice.did, b"f/"), 0, "nobody names the blob, and its row and its file are still there");
}

// ---- Files

fn kilobytes(name: &str) -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    status.lines().find(|line| line.starts_with(name)).unwrap().split_whitespace().nth(1).unwrap().parse().unwrap()
}

/// It measures the whole process, so it has one of its own: other tests take memory too.
#[test]
fn a_file_does_not_take_many_times_its_size() {
    const ALONE: &str = "THIS_TEST_IS_ALONE";
    if std::env::var_os(ALONE).is_none() {
        let name = "spaces::review::a_file_does_not_take_many_times_its_size";
        let output = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", name, "--nocapture"]).env(ALONE, "1").output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success() && text.contains("1 passed"), "{text}");
        return;
    }
    let world = World::new();
    let alice = person(&world, "alice");
    let space = space::SpaceRef::parse(&format!("at:space/{}/com.example.forum/main", alice.did)).unwrap();
    let kind = |name: &str| ("$type".to_string(), cbor::Value::Text(name.into()));
    let mut file = Vec::new();
    let policy = cbor::map(vec![kind("com.atproto.memberspace.policy")]).unwrap();
    let mut writer = space::MetaWriter::new(&space, &policy, &mut file);
    let zeros = cbor::map(vec![("a".to_string(), cbor::Value::Array(vec![cbor::Value::Int(0); 65_000]))]).unwrap();
    let mut number = 0;
    while file.len() < 30_000_000 {
        assert!(writer.state(&format!("com.atproto.memberspace.member/did:web:a{number:06}.zz"), &zeros, &mut file));
        number += 1;
    }
    writer.finish(&mut file);
    let before = kilobytes("VmRSS");
    let reply = alice.post_file(&world, "com.atproto.space.importSpaceMeta", &file);
    let more = kilobytes("VmHWM").saturating_sub(before) / 1000;
    let size = file.len() / 1_000_000;
    assert!(more < 8 * size as u64, "a file of {size} MB took {more} MB more: {} {}", reply.status, reply.text());
}

impl Person {
    fn post_file(&self, world: &World, nsid: &str, file: &[u8]) -> crate::world::Reply {
        world.ask(&Ask::upload(nsid, methods::ARCHIVE, file).bearer(&self.token))
    }
}
