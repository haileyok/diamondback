//! What goes between servers about spaces: who hears of what, what is tried again, and whose word counts.

use super::{AUTHORIZE, Person, Syncer, any_key, members, person};
use crate::accounts::steps::{Act, Stranger, walk};
use crate::world::{Ask, Reply, World, dig, now_ms};
use curve::Curve;
use json::Json;
use server::{Failure, Fetched};

pub const SYNCER: &str = "https://syncer.zz";
pub const UPDATE: &str = "https://syncer.zz/xrpc/com.atproto.space.notifySpaceUpdate";

pub fn at(json: &Json, path: &str) -> String {
    dig(json, path).and_then(|it| it.text().map(str::to_string)).unwrap_or_default()
}

/// What syncers and hosts have heard since the last call.
pub fn told(world: &World) -> Vec<Json> {
    std::mem::take(&mut world.net.lock().unwrap().told).into_iter().map(|one| one.1).collect()
}

pub fn kinds(told: &[Json]) -> Vec<String> {
    told.iter().map(|one| at(one, "update/$type").rsplit(['#', '.']).next().unwrap().to_string()).collect()
}

/// Asks for a credential, and to hear of writes.
pub fn register(world: &World, space: &str, token: &str) -> Reply {
    let holder = any_key(Curve::P256).public().to_did_key();
    let body = format!(r#"{{"space":"{space}","credentialKey":"{holder}","notify":{{"endpoint":"{SYNCER}","token":"{token}"}}}}"#);
    world.ask(&Ask::post(AUTHORIZE, &body))
}

/// The account's rows below a prefix, each as `read` makes of it.
pub fn rows<T>(world: &World, did: &str, prefix: &[u8], read: impl Fn(&[u8], &[u8]) -> T) -> Vec<T> {
    let number = world.server.store.account(did).unwrap();
    let view = world.server.store.view(number, store::Reads::Wait).unwrap();
    view.scan_meta(prefix, None, usize::MAX).unwrap().iter().map(|(key, value)| read(key, value)).collect()
}

pub fn count(world: &World, did: &str, prefix: &[u8]) -> usize {
    rows(world, did, prefix, |_, _| ()).len()
}

/// Puts a member of the account's rows below a prefix, as if time had gone by.
pub fn change(world: &World, did: &str, prefix: &[u8], name: &str, value: cbor::Value) {
    let limits = cbor::Limits { depth: 8, items: 10_000 };
    let number = world.server.store.account(did).unwrap();
    for (key, row) in rows(world, did, prefix, |key, row| (key.to_vec(), row.to_vec())) {
        let Ok(cbor::Value::Map(mut all)) = cbor::decode(&row, &limits) else { panic!("not a map") };
        all.retain(|one| one.0 != name);
        all.push((name.to_string(), value.clone()));
        let mut out = Vec::new();
        cbor::encode(&cbor::map(all).unwrap(), &mut out);
        let batch = store::Batch { expect: vec![], accounts: vec![], commits: vec![], meta: vec![(number, key, Some(out))], deletions: vec![], events: vec![] };
        world.server.store.submit(batch).ok().unwrap();
    }
}

pub fn setup(policy: &str) -> (World, Person, Person, String) {
    let world = World::new();
    let (alice, bob) = (person(&world, "alice"), person(&world, "bob"));
    let space = alice.space(&world, "main", policy);
    world.net.lock().unwrap().syncers.push(SYNCER.into());
    (world, alice, bob, space)
}

// ---- Syncers

#[test]
fn a_syncer_has_to_confirm() {
    let (world, _, _, space) = setup(&members(r#""publicRead":true"#));
    world.net.lock().unwrap().syncers.clear();
    register(&world, &space, "t").is(400, "RegistrationNotConfirmed", "Notify endpoint did not confirm the registration");
    // Somebody who says something else than what they were asked
    let place = format!("{SYNCER}/xrpc/com.atproto.space.confirmRegistration");
    world.net.lock().unwrap().pages.insert(place.clone(), Ok((200, r#"{"challenge":"a guess"}"#.into())));
    register(&world, &space, "t").is(400, "RegistrationNotConfirmed", "Notify endpoint did not confirm the registration");
    world.net.lock().unwrap().pages.remove(&place);
    world.net.lock().unwrap().syncers.push(SYNCER.into());
    let reply = register(&world, &space, "t").ok();
    assert!(!reply.has("spaceRev"));
    let heard = told(&world);
    assert_eq!((heard.len(), at(&heard[0], "space"), at(&heard[0], "token")), (1, space.clone(), "t".to_string()));
    // Once is enough, for as long as it is registered. With another token it is another one.
    register(&world, &space, "t").ok();
    assert_eq!(told(&world).len(), 0);
    register(&world, &space, "other").ok();
    assert_eq!(told(&world).len(), 1);
    // An address that is none of a server's
    let holder = any_key(Curve::P256).public().to_did_key();
    for endpoint in ["http://syncer.zz", "https://127.0.0.1", "https://localhost", "ftp://syncer.zz", "https://a@syncer.zz"] {
        let body = format!(r#"{{"space":"{space}","credentialKey":"{holder}","notify":{{"endpoint":"{endpoint}","token":"t"}}}}"#);
        assert_eq!(world.ask(&Ask::post(AUTHORIZE, &body)).at("error"), "RegistrationNotConfirmed", "{endpoint}");
    }
    assert_eq!(told(&world).len(), 0);
}

#[test]
fn who_hears_of_a_write() {
    let (world, alice, bob, space) = setup(&members(r#""publicRead":true,"publicWrite":true"#));
    let first = alice.note(&world, &space, "a", "one");
    register(&world, &space, "t").ok();
    told(&world);
    bob.note(&world, &space, "a", "two");
    world.deliver();
    alice.note(&world, &space, "b", "three");
    world.deliver();
    let heard = told(&world);
    assert_eq!(kinds(&heard), ["repoWrite", "repoWrite"]);
    assert_eq!([at(&heard[0], "update/repo"), at(&heard[1], "update/repo")], [bob.did.clone(), alice.did.clone()]);
    // Each says which rev was before it, so whoever misses one notices.
    assert_eq!(at(&heard[1], "update/prevSpaceRev"), at(&heard[0], "update/spaceRev"));
    // It says nothing of the record.
    let all = crate::world::written(&heard[0]);
    assert!(!all.contains(&first) && !all.contains("com.example.note"));

    // What it says is what the writer's server says, and what the list of writers has.
    let syncer = Syncer::new(&world, &space, &alice);
    let commit = syncer.read(&world, "com.atproto.space.getLatestCommit", &space, &bob.did, "").ok();
    assert_eq!((at(&heard[0], "update/repoRev"), at(&heard[0], "update/data/$bytes")), (commit.at("commit/rev"), commit.at("commit/data/$bytes")));
    let writers = |after: &str| world.ask(&syncer.signed(Ask::get("com.atproto.space.listWriters", &format!("space={space}{after}")), &alice.did)).ok();
    let all = writers("");
    assert_eq!((all.at("repos/0/repo"), all.at("repos/1/repo"), all.at("cursor")), (bob.did.clone(), alice.did.clone(), at(&heard[1], "update/spaceRev")));
    let behind = writers(&format!("&cursor={}", at(&heard[0], "update/spaceRev")));
    assert!(behind.at("repos/0/repo") == alice.did && !behind.has("repos/1"));

    // A writer who is taken off, and comes back with the next write
    for _ in 0..2 {
        alice.post(&world, "com.atproto.space.removeWriter", &format!(r#"{{"space":"{space}","repo":"{}"}}"#, bob.did)).ok();
    }
    world.deliver();
    bob.note(&world, &space, "b", "four");
    world.deliver();
    let heard = told(&world);
    assert_eq!(kinds(&heard), ["repoRemoved", "repoWrite"]);

    // Of those that wait only the newest goes out. It names the one before it, which the syncer hasn't heard of, and so it knows that it has to ask for the list.
    for key in ["c", "d", "e"] {
        bob.note(&world, &space, key, "five");
    }
    world.deliver();
    let last = told(&world);
    assert_eq!(kinds(&last), ["repoWrite"]);
    assert!(at(&last[0], "update/prevSpaceRev") > at(&heard[1], "update/spaceRev"));
    assert_eq!(at(&last[0], "update/spaceRev"), writers("").at("cursor"));
}

/// The syncer hears nothing any more once its credential is over, but for one word about that.
#[test]
fn whose_time_is_over() {
    let (world, alice, _, space) = setup(&members(r#""publicRead":true"#));
    register(&world, &space, "t").ok();
    change(&world, &alice.did, b"z/n/", "until", cbor::Value::Int(now_ms() as i64 - 1000));
    told(&world);
    for key in ["a", "b", "c"] {
        alice.note(&world, &space, key, "x");
    }
    world.deliver();
    let heard = told(&world);
    assert_eq!(kinds(&heard), ["registrationExpired"]);
    // It says the rev of the update in whose place it came, and not of the last.
    let syncer = Syncer::new(&world, &space, &alice);
    let last = world.ask(&syncer.signed(Ask::get("com.atproto.space.listWriters", &format!("space={space}")), &alice.did)).ok().at("repos/0/spaceRev");
    assert!(at(&heard[0], "update/spaceRev") < last && at(&heard[0], "token") == "t");
    // It comes back without another confirmation, and hears of all that follows.
    register(&world, &space, "t").ok();
    alice.note(&world, &space, "d", "x");
    world.deliver();
    assert_eq!(kinds(&told(&world)), ["repoWrite"]);
}

#[test]
fn a_space_that_is_deleted_says_so_until_it_is_heard() {
    let (world, alice, _, space) = setup(&members(r#""publicRead":true"#));
    register(&world, &space, "t").ok();
    alice.note(&world, &space, "a", "x");
    world.deliver();
    told(&world);
    // The syncer can't be reached.
    world.net.lock().unwrap().pages.insert(UPDATE.into(), Err(Failure::Other));
    alice.post(&world, "com.atproto.space.deleteSpace", &format!(r#"{{"space":"{space}"}}"#)).ok();
    world.deliver();
    let owed = || count(&world, &alice.did, b"z/y/");
    assert_eq!(owed(), 1);
    // It isn't due again at once. A minute later it is, and the syncer is back.
    world.net.lock().unwrap().pages.remove(UPDATE);
    world.deliver();
    assert_eq!((told(&world).len(), owed()), (0, 1));
    world.deliver_at(now_ms() + 61_000);
    assert_eq!((kinds(&told(&world)), owed()), (vec!["spaceDeleted".to_string()], 0));
    world.deliver_at(now_ms() + 100 * 3_600_000);
    assert_eq!(told(&world).len(), 0);
    // Nothing is left of the space but its row, and of what was due nothing.
    let left = rows(&world, &alice.did, b"z/", |key, _| String::from_utf8_lossy(key).into_owned());
    assert_eq!(left, ["z/all".to_string(), space.replace("at:space/", "z/s/")]);
    register(&world, &space, "t").is(400, "SpaceDeleted", "Space has been deleted");
}

/// If a new space with the name is there by the time that somebody could hear it, it's not so any more.
#[test]
fn a_space_that_is_there_again() {
    let (world, alice, _, space) = setup(&members(r#""publicRead":true"#));
    register(&world, &space, "t").ok();
    told(&world);
    world.net.lock().unwrap().pages.insert(UPDATE.into(), Err(Failure::Other));
    alice.post(&world, "com.atproto.space.deleteSpace", &format!(r#"{{"space":"{space}"}}"#)).ok();
    world.deliver();
    world.net.lock().unwrap().pages.remove(UPDATE);
    assert_eq!(alice.space(&world, "main", &members("")), space);
    world.deliver_at(now_ms() + 61_000);
    assert_eq!((told(&world).len(), count(&world, &alice.did, b"z/y/")), (0, 0));
}

/// Whoever may not read any more isn't told of anything any more either.
#[test]
fn a_refused_syncer_is_not_told_any_more() {
    let (world, alice, bob, space) = setup(&members(""));
    alice.invite(&world, &space, &bob.did, true, true);
    let ask = || {
        let delegation = bob.get(&world, "com.atproto.space.getDelegationToken", &format!("space={space}")).ok().at("token");
        let holder = any_key(Curve::P256).public().to_did_key();
        let body = format!(r#"{{"space":"{space}","credentialKey":"{holder}","delegationToken":"{delegation}","notify":{{"endpoint":"{SYNCER}","token":"t"}}}}"#);
        world.ask(&Ask::post(AUTHORIZE, &body))
    };
    ask().ok();
    alice.invite(&world, &space, &bob.did, false, true);
    assert_eq!(count(&world, &alice.did, b"z/n/"), 1);
    ask().is(400, "SpaceNotFound", "Space not found");
    assert_eq!(count(&world, &alice.did, b"z/n/"), 0);
}

/// All 200 places of a public space are taken.
fn full(is_known: bool) -> (World, Person, Person, String) {
    let (world, alice, bob, space) = setup(&members(r#""publicRead":true"#));
    alice.invite(&world, &space, &bob.did, true, true);
    alice.note(&world, &space, "a", "x");
    world.deliver();
    for at in 0..200 {
        let asker = if is_known { Some(&bob) } else { None };
        register_at(&world, &space, asker, SYNCER, &format!("t{at}")).ok();
    }
    assert_eq!(count(&world, &alice.did, b"z/n/"), 200);
    told(&world);
    (world, alice, bob, space)
}

/// The same as `register`, at this server and for somebody, or for nobody.
fn register_at(world: &World, space: &str, reader: Option<&Person>, endpoint: &str, token: &str) -> Reply {
    if !world.net.lock().unwrap().syncers.iter().any(|known| known == endpoint) {
        world.net.lock().unwrap().syncers.push(endpoint.into());
    }
    let holder = any_key(Curve::P256).public().to_did_key();
    let delegation = reader.map_or(String::new(), |reader| {
        let token = reader.get(world, "com.atproto.space.getDelegationToken", &format!("space={space}")).ok().at("token");
        format!(r#","delegationToken":"{token}""#)
    });
    let body = format!(r#"{{"space":"{space}","credentialKey":"{holder}","notify":{{"endpoint":"{endpoint}","token":"{token}"}}{delegation}}}"#);
    world.ask(&Ask::post(AUTHORIZE, &body))
}

/// The servers that are told of writes, and how many places each has.
fn places(world: &World, did: &str) -> Vec<(String, usize)> {
    let mut all: Vec<(String, usize)> = Vec::new();
    for endpoint in rows(world, did, b"z/n/", |_, row| {
        let Ok(row) = cbor::decode(row, &cbor::Limits { depth: 2, items: 20 }) else { panic!() };
        if let Some(cbor::Value::Text(endpoint)) = row.get("endpoint") { endpoint.clone() } else { panic!() }
    }) {
        match all.iter_mut().find(|one| one.0 == endpoint) {
            Some(one) => one.1 += 1,
            None => all.push((endpoint, 1)),
        }
    }
    all.sort();
    all
}

/// Nobody keeps others out by taking all places. Whoever loses one is told, and may come again.
#[test]
fn whoever_comes_last_finds_a_place() {
    let (world, alice, bob, space) = full(false);
    for (at, name) in ["https://a.zz", "https://b.zz", "https://c.zz"].iter().enumerate() {
        register_at(&world, &space, if at == 1 { Some(&bob) } else { None }, name, "t").ok();
    }
    // Of whoever has most.
    let one = |name: &str| (format!("https://{name}.zz"), 1);
    assert_eq!(places(&world, &alice.did), [one("a"), one("b"), one("c"), (SYNCER.to_string(), 197)]);
    told(&world);
    world.deliver();
    assert_eq!(kinds(&told(&world)), ["registrationExpired"; 3]);
}

/// Those that read for somebody whom the policy names only make room for each other. A stranger reads all the same.
#[test]
fn strangers_take_no_place_of_members() {
    let (world, alice, bob, space) = full(true);
    let reply = register_at(&world, &space, None, "https://a.zz", "t").ok();
    assert!(reply.has("credential"));
    assert_eq!(places(&world, &alice.did), [(SYNCER.to_string(), 200)]);
    register_at(&world, &space, Some(&bob), "https://b.zz", "t").ok();
    assert_eq!(places(&world, &alice.did), [("https://b.zz".to_string(), 1), (SYNCER.to_string(), 199)]);
}

/// Strangers have points of their own. When those are used up members still get in.
#[test]
fn strangers_do_not_use_up_what_members_have() {
    let (mut world, alice, bob, space) = setup(&members(r#""publicRead":true"#));
    alice.invite(&world, &space, &bob.did, true, true);
    std::sync::Arc::get_mut(&mut world.server).unwrap().limits = server::Limits::new(true);
    let holder = any_key(Curve::P256).public().to_did_key();
    let body = |more: &str| format!(r#"{{"space":"{space}","credentialKey":"{holder}","notify":{{"endpoint":"{SYNCER}","token":"t"}}{more}}}"#);
    let mut refused = None;
    for at in 0..25_000 {
        let mut ask = Ask::post(AUTHORIZE, &body(""));
        // Each address has points for 2,000 of these.
        ask.ip = format!("192.0.2.{}", 1 + at / 1900);
        if world.ask(&ask).status != 200 {
            refused = Some(at);
            break;
        }
    }
    assert!(refused.is_some_and(|at| (19_000..21_000).contains(&at)), "{refused:?}");
    let delegation = bob.get(&world, "com.atproto.space.getDelegationToken", &format!("space={space}")).ok().at("token");
    let mut ask = Ask::post(AUTHORIZE, &body(&format!(r#","delegationToken":"{delegation}""#)));
    ask.ip = "198.51.100.1".into();
    world.ask(&ask).ok();
}

/// That there is no such space, that somebody may not read it, and that the app that manages it says nothing: each goes out after the same time. A credential goes out at once.
#[test]
fn when_a_refusal_goes_out() {
    let world = World::new();
    let alice = person(&world, "alice");
    let (space, open) = (alice.space(&world, "main", &members("")), alice.space(&world, "open", &members(r#""publicRead":true"#)));
    let managed = alice.space(&world, "managed", r#"{"$type":"com.atproto.managedspace.policy","managingApp":"did:web:manager.zz#app"}"#);
    let holder = any_key(Curve::P256).public().to_did_key();
    for (space, is_late) in [(space.clone(), true), (space.replace("main", "none"), true), (managed, true), (open, false)] {
        let mut job = Ask::post(AUTHORIZE, &format!(r#"{{"space":"{space}","credentialKey":"{holder}"}}"#)).job();
        let began = std::time::Instant::now();
        let reply = world.finish(&mut job, store::Reads::Cached);
        assert_eq!(reply.status, if is_late { 400 } else { 200 });
        let waits = job.not_before().map(|then| then.duration_since(began).as_millis());
        assert!(if is_late { waits.is_some_and(|waits| (3500..=4500).contains(&waits)) } else { waits.is_none() }, "{space}: {waits:?}");
    }
}

// ---- Hosts

/// Somebody whose document names a server elsewhere, which hosts their spaces.
pub fn host(world: &World, name: &str) -> Stranger {
    let stranger = Stranger::new(world, name);
    let url = stranger.url();
    let mut net = world.net.lock().unwrap();
    let (_, page) = net.pages.get(&url).unwrap().clone().unwrap();
    let with = page.trim_end_matches('}').to_string() + &format!(r##","service":[{{"id":"#atproto_pds","type":"AtprotoPersonalDataServer","serviceEndpoint":"https://{name}.zz"}}]}}"##);
    net.pages.insert(url, Ok((200, with)));
    net.syncers.push(format!("https://{name}.zz"));
    drop(net);
    stranger
}

#[test]
fn a_host_elsewhere_hears_of_a_write() {
    let world = World::new();
    let alice = person(&world, "alice");
    let dora = host(&world, "dora");
    let space = format!("at:space/{}/com.example.forum/main", dora.did);
    alice.note(&world, &space, "a", "one");
    alice.note(&world, &space, "b", "two");
    world.deliver();
    let heard = std::mem::take(&mut world.net.lock().unwrap().told);
    assert_eq!(heard.len(), 1, "only the newest counts");
    let (url, body, token) = &heard[0];
    let commit = alice.get(&world, "com.atproto.space.getLatestCommit", &format!("space={space}&repo={}", alice.did)).ok();
    assert_eq!(url, "https://dora.zz/xrpc/com.atproto.space.notifyRepoUpdate");
    assert_eq!((at(body, "space"), at(body, "repo"), at(body, "repoRev"), at(body, "data/$bytes")), (space.clone(), alice.did.clone(), commit.at("commit/rev"), commit.at("commit/data/$bytes")));
    // It is signed for that host, by the account's own key.
    let token = token::parse_service(token.as_deref().unwrap().strip_prefix("Bearer ").unwrap()).ok().unwrap();
    assert_eq!((token.issuer(), at(token.claims(), "aud"), at(token.claims(), "lxm")), (alice.did.as_str(), format!("{}#atproto_pds", dora.did), "com.atproto.space.notifyRepoUpdate".to_string()));
    let net = world.net.lock().unwrap();
    let key = net.plc.get(&alice.did).unwrap().last().unwrap().get("verificationMethods").and_then(|keys| keys.get("atproto")).and_then(Json::text).unwrap().to_string();
    assert!(token.verify(&curve::PublicKey::from_did_key(&key).unwrap()).is_ok());
    drop(net);
    assert_eq!(count(&world, &alice.did, b"z/t/"), 0);
}

#[test]
fn a_host_that_is_away_hears_it_later() {
    let world = World::new();
    let alice = person(&world, "alice");
    let dora = host(&world, "dora");
    let space = format!("at:space/{}/com.example.forum/main", dora.did);
    let place = "https://dora.zz/xrpc/com.atproto.space.notifyRepoUpdate";
    let answers = |answer: Result<(u16, String), Failure>| drop(world.net.lock().unwrap().pages.insert(place.into(), answer));
    let waits = || count(&world, &alice.did, b"z/t/");
    let asked = || world.net.lock().unwrap().asked.iter().filter(|url| url.contains("notifyRepoUpdate")).count();
    for (at, answer) in [Err(Failure::Other), Ok((503, "".into())), Ok((429, "".into())), Err(Failure::NoSuchName)].into_iter().enumerate() {
        answers(answer.clone());
        alice.note(&world, &space, &format!("a{at}"), "x");
        world.deliver();
        assert_eq!(waits(), 1, "{answer:?}");
        // It isn't due again at once.
        let before = asked();
        world.deliver();
        assert_eq!(asked(), before, "{answer:?}");
    }
    // It comes back. Then it hears of the newest, once.
    world.net.lock().unwrap().pages.remove(place);
    world.deliver_at(now_ms() + 61_000);
    assert_eq!((told(&world).len(), waits()), (1, 0));
    // A host that says no isn't asked again.
    answers(Ok((403, r#"{"error":"Forbidden"}"#.into())));
    alice.note(&world, &space, "b", "x");
    world.deliver();
    assert_eq!(waits(), 0);
    let before = asked();
    world.deliver_at(now_ms() + 100_000_000);
    assert_eq!(asked(), before);
    // And nobody goes on for longer than a day. But if it was hardly tried in that time, the server was away itself, or the clock is wrong.
    answers(Err(Failure::Other));
    alice.note(&world, &space, "c", "x");
    world.deliver();
    assert_eq!(waits(), 1);
    change(&world, &alice.did, b"z/t/", "ends", cbor::Value::Int(now_ms() as i64 - 1));
    let before = asked();
    world.deliver_at(now_ms() + 61_000);
    assert_eq!((waits(), asked()), (1, before + 1));
    change(&world, &alice.did, b"z/t/", "tries", cbor::Value::Int(4));
    let before = asked();
    world.deliver_at(now_ms() + 121_000);
    assert_eq!((waits(), asked()), (0, before));
}

/// A server elsewhere says that somebody has written in a space here.
#[test]
fn whose_word_counts_for_a_write() {
    let (world, alice, _, space) = setup(&members(r#""publicRead":true"#));
    let dora = Stranger::new(&world, "dora");
    const NAME: &str = "com.atproto.space.notifyRepoUpdate";
    let digest = "A".repeat(43);
    let body = |repo: &str, rev: &str| format!(r#"{{"space":"{space}","repo":"{repo}","repoRev":"{rev}","data":{{"$bytes":"{digest}"}}}}"#);
    let says = |body: &str, audience: &str| world.ask(&Ask::post(NAME, body).bearer(&dora.token_for(audience, NAME)));
    let old = "3kaaaaaaaaa2a";
    says(&body(&dora.did, old), &alice.did).is(403, "Forbidden", "Repo is not authorized to write to the space");
    alice.invite(&world, &space, &dora.did, true, true);
    says(&body(&alice.did, old), &alice.did).is(403, "Forbidden", "Notification iss does not match the repo");
    says(&body(&dora.did, old), "did:web:pds.test").is(403, "Forbidden", "Notification aud does not match the space authority");
    let ahead = syntax::Tid::from_parts((now_ms() + 6 * 60_000) * 1000, 1).unwrap().to_text();
    says(&body(&dora.did, &ahead), &alice.did).is(400, "FutureRev", "Repo revision is in the future");
    says(&body(&dora.did, old), &format!("{}#atproto_pds", alice.did)).ok();
    says(&body(&dora.did, "3kaaaaaaaaa2b"), &alice.did).ok();
    // One that is older, or the same again, changes nothing.
    let all = || rows(&world, &alice.did, b"z/", |key, row| (key.to_vec(), row.to_vec()));
    let before = all();
    says(&body(&dora.did, old), &alice.did).ok();
    says(&body(&dora.did, "3kaaaaaaaaa2b"), &alice.did).ok();
    assert!(all() == before);
    let gone = body(&dora.did, "3kaaaaaaaaa2c").replace("/main", "/none");
    says(&gone, &alice.did).is(403, "Forbidden", "Repo is not authorized to write to the space");
    // Without a token, and with one of another method
    assert_eq!(world.ask(&Ask::post(NAME, &body(&dora.did, old))).at("error"), "MissingJwt");
    let other = dora.token_for(&alice.did, "com.atproto.space.notifyCredentialsRevoked");
    assert_eq!(world.ask(&Ask::post(NAME, &body(&dora.did, old)).bearer(&other)).at("error"), "BadJwtLexiconMethod");
}

#[test]
fn a_credential_that_is_revoked() {
    let world = World::new();
    let (alice, bob) = (person(&world, "alice"), person(&world, "bob"));
    // Dora's space is elsewhere, and Bob writes there. So she gives out the credential.
    let dora = Stranger::new(&world, "dora");
    let space = space::SpaceRef::parse(&format!("at:space/{}/com.example.forum/main", dora.did)).unwrap();
    bob.note(&world, space.as_str(), "a", "x");
    let key = any_key(Curve::P256);
    let credential = space::write_credential(&dora.key, &space, &key.public().to_did_key(), now_ms(), &[7; 16]);
    let syncer = Syncer { key, credential };
    syncer.read(&world, "com.atproto.space.listRecords", space.as_str(), &bob.did, "").ok();
    const NAME: &str = "com.atproto.space.notifyCredentialsRevoked";
    let id = "07".repeat(16);
    let says = |space: &str, id: &str, audience: &str| world.ask(&Ask::post(NAME, &format!(r#"{{"space":"{space}","credentials":["{id}"]}}"#)).bearer(&dora.token_for(audience, NAME)));
    let hers = alice.space(&world, "main", &members(""));
    says(&hers, &id, &bob.did).is(403, "Forbidden", "Revocation issuer is not the space authority");
    says(space.as_str(), &id, "did:web:pds.test").is(403, "Forbidden", "Revocation audience does not match a repo hosted here");
    says(space.as_str(), "another", &bob.did).ok();
    syncer.read(&world, "com.atproto.space.listRecords", space.as_str(), &bob.did, "").ok();
    // Alice has nothing there that it could open.
    says(space.as_str(), &id, &alice.did).ok();
    syncer.read(&world, "com.atproto.space.listRecords", space.as_str(), &bob.did, "").ok();
    says(space.as_str(), &id, &bob.did).ok();
    syncer.read(&world, "com.atproto.space.listRecords", space.as_str(), &bob.did, "").is(401, "CredentialRevoked", "space credential has been revoked");
    // The rows go when no credential could be as old.
    let count = || world.server.store.view(0, store::Reads::Wait).unwrap().scan_meta(b"z/", None, 99).unwrap().len();
    world.deliver();
    let before = count();
    world.deliver_at(now_ms() + 3_500_000);
    assert_eq!(count(), before);
    world.deliver_at(now_ms() + 3_611_000);
    assert_eq!(before - count(), 4);
}

// ---- A space that somebody else's server manages

#[test]
fn a_managing_app_decides() {
    let world = World::new();
    let (alice, bob) = (person(&world, "alice"), person(&world, "bob"));
    let app = host(&world, "manager");
    let service = format!("{}#atproto_pds", app.did);
    let space = alice.space(&world, "main", &format!(r#"{{"$type":"com.atproto.managedspace.policy","managingApp":"{service}"}}"#));
    let escaped = |text: &str| text.replace(':', "%3A").replace('/', "%2F");
    let place = |who: &str| format!("https://manager.zz/xrpc/com.atproto.managedspace.checkAccess?space={}&repo={}", escaped(&space), escaped(who));
    let says = |who: &str, answer: Result<(u16, String), Failure>| drop(world.net.lock().unwrap().pages.insert(place(who), answer));
    let access = |reads: bool, writes: bool| Ok((200, format!(r#"{{"read":{reads},"write":{writes}}}"#)));
    let credential = |who: &Person| {
        let delegation = who.get(&world, "com.atproto.space.getDelegationToken", &format!("space={space}")).ok().at("token");
        let holder = any_key(Curve::P256).public().to_did_key();
        world.ask(&Ask::post(AUTHORIZE, &format!(r#"{{"space":"{space}","credentialKey":"{holder}","delegationToken":"{delegation}"}}"#)))
    };
    // Nobody asks about the authority.
    credential(&alice).ok();
    // Without its answer nobody gets in, and hears no more than that. Or anybody could find out that there is such a space.
    credential(&bob).is(400, "SpaceNotFound", "Space not found");
    says(&bob.did, Ok((200, r#"{"read":"yes"}"#.into())));
    credential(&bob).is(400, "SpaceNotFound", "Space not found");
    says(&bob.did, access(false, true));
    credential(&bob).is(400, "SpaceNotFound", "Space not found");
    says(&bob.did, access(true, false));
    credential(&bob).ok();

    // A write counts once the app says so. Until then it waits.
    let writers = || count(&world, &alice.did, b"z/w/");
    says(&bob.did, Err(Failure::Other));
    bob.note(&world, &space, "a", "x");
    world.deliver();
    assert_eq!((writers(), count(&world, &bob.did, b"z/t/")), (0, 1));
    says(&bob.did, access(false, true));
    world.deliver_at(now_ms() + 61_000);
    assert_eq!((writers(), count(&world, &bob.did, b"z/t/")), (1, 0));
    // And if the app says no it doesn't, and that is all.
    let carol = person(&world, "carol");
    says(&carol.did, access(true, false));
    carol.note(&world, &space, "a", "x");
    world.deliver();
    assert_eq!((writers(), count(&world, &carol.did, b"z/t/")), (1, 0));
}

/// That the app doesn't answer is no refusal: whoever is told of writes stays that, though they hear the same words. An answer that says no ends it.
#[test]
fn an_app_that_says_nothing_ends_no_registration() {
    let world = World::new();
    let alice = person(&world, "alice");
    let app = host(&world, "manager");
    let space = alice.space(&world, "main", &format!(r#"{{"$type":"com.atproto.managedspace.policy","managingApp":"{}#atproto_pds"}}"#, app.did));
    world.net.lock().unwrap().syncers.push(SYNCER.into());
    let place = format!("https://manager.zz/xrpc/com.atproto.managedspace.checkAccess?space={}", space.replace(':', "%3A").replace('/', "%2F"));
    let says = |answer: Result<(u16, String), Failure>| drop(world.net.lock().unwrap().pages.insert(place.clone(), answer));
    says(Ok((200, r#"{"read":true,"write":false}"#.into())));
    register(&world, &space, "t").ok();
    for answer in [Err(Failure::Other), Ok((500, "{}".into())), Ok((200, "nothing".into()))] {
        says(answer);
        register(&world, &space, "t").is(400, "SpaceNotFound", "Space not found");
        assert_eq!(count(&world, &alice.did, b"z/n/"), 1);
    }
    says(Ok((200, r#"{"read":false,"write":false}"#.into())));
    register(&world, &space, "t").is(400, "SpaceNotFound", "Space not found");
    assert_eq!(count(&world, &alice.did, b"z/n/"), 0);
}

/// An authority that is off, and whose document still has the name that this server had before, is here and nowhere else.
#[test]
fn a_name_that_was_ours() {
    let world = World::with(|config| config.hostnames_before = vec!["old.test".into()]);
    let (alice, bob) = (person(&world, "alice"), person(&world, "bob"));
    let space = alice.space(&world, "main", &members(r#""publicWrite":true"#));
    alice.post(&world, "com.atproto.server.deactivateAccount", "{}").ok();
    let mut net = world.net.lock().unwrap();
    let Json::Object(members) = net.plc.get_mut(&alice.did).unwrap().last_mut().unwrap() else { panic!() };
    let services = json::parse(br#"{"atproto_pds":{"type":"AtprotoPersonalDataServer","endpoint":"https://old.test"}}"#, &cbor::Limits::RECORD).ok().unwrap();
    members.iter_mut().find(|one| one.0 == "services").unwrap().1 = services;
    drop(net);
    bob.note(&world, &space, "a", "x");
    world.deliver();
    let net = world.net.lock().unwrap();
    assert!(!net.asked.iter().any(|url| url.contains("notifyRepoUpdate")), "{:?}", net.asked);
    drop(net);
    assert_eq!((count(&world, &alice.did, b"z/w/"), count(&world, &bob.did, b"z/t/")), (1, 0));
}

/// Its server hears of a write until everybody knows where the authority is now. If it said yes, the space would miss that write.
#[test]
fn a_space_that_has_moved_away() {
    const NAME: &str = "com.atproto.space.notifyRepoUpdate";
    let (world, alice, _, space) = setup(&members(r#""publicWrite":true"#));
    let dora = Stranger::new(&world, "dora");
    let says = |rev: &str| {
        let body = format!(r#"{{"space":"{space}","repo":"{}","repoRev":"{rev}","data":{{"$bytes":"{}"}}}}"#, dora.did, "A".repeat(43));
        world.ask(&Ask::post(NAME, &body).bearer(&dora.token_for(&format!("{}#atproto_pds", alice.did), NAME)))
    };
    let lives_at = |url: &str| {
        let mut net = world.net.lock().unwrap();
        let Json::Object(members) = net.plc.get_mut(&alice.did).unwrap().last_mut().unwrap() else { panic!() };
        let services = json::parse(format!(r#"{{"atproto_pds":{{"type":"AtprotoPersonalDataServer","endpoint":"{url}"}}}}"#).as_bytes(), &cbor::Limits::RECORD).ok().unwrap();
        members.iter_mut().find(|one| one.0 == "services").unwrap().1 = services;
    };
    let turn = |what: &str| world.ask(&Ask::post(&format!("com.atproto.server.{what}"), "{}").bearer(&alice.token)).ok();
    // Off and still here, the list goes on.
    turn("deactivateAccount");
    says("3kaaaaaaaaa2a").ok();
    assert_eq!(count(&world, &alice.did, b"z/w/"), 1);
    world.ask(&Ask::poke("com.atproto.server.activateAccount").bearer(&alice.token)).ok();
    lives_at("https://other.zz");
    // As long as the account is on, this is its server, whatever a document says.
    says("3kaaaaaaaaa2b").ok();
    turn("deactivateAccount");
    let before = rows(&world, &alice.did, b"z/w/", |_, row| row.to_vec());
    says("3kaaaaaaaaa2c").is(503, "SpaceMoved", "The authority of this space lives at another server by now. Its DID says at which");
    assert!(rows(&world, &alice.did, b"z/w/", |_, row| row.to_vec()) == before);
}

/// Whoever hears that, or nothing, looks where the space is now.
#[test]
fn a_host_that_has_moved_hears_it_at_the_new_place() {
    let world = World::new();
    let alice = person(&world, "alice");
    let dora = host(&world, "dora");
    let space = format!("at:space/{}/com.example.forum/main", dora.did);
    let place = |host: &str| format!("https://{host}.zz/xrpc/com.atproto.space.notifyRepoUpdate");
    world.net.lock().unwrap().pages.insert(place("dora"), Ok((503, r#"{"error":"SpaceMoved"}"#.into())));
    alice.note(&world, &space, "a", "x");
    world.deliver();
    assert_eq!(count(&world, &alice.did, b"z/t/"), 1);
    let mut net = world.net.lock().unwrap();
    let (_, page) = net.pages.get(&dora.url()).unwrap().clone().unwrap();
    net.pages.insert(dora.url(), Ok((200, page.replace("https://dora.zz", "https://flora.zz"))));
    net.syncers.push("https://flora.zz".to_string());
    net.told.clear();
    drop(net);
    world.deliver_at(now_ms() + 121_000);
    // Now it knows, also for another write.
    alice.note(&world, &space, "b", "x");
    world.deliver();
    let heard = std::mem::take(&mut world.net.lock().unwrap().told);
    assert_eq!((count(&world, &alice.did, b"z/t/"), heard.iter().map(|one| one.0.clone()).collect::<Vec<_>>()), (0, vec![place("flora"); 2]));
}

/// The old server of an authority that has moved may take what isn't for it any more. So nobody goes by a document that is older than ten minutes, but one question in that time is enough.
#[test]
fn where_the_authority_was_ten_minutes_ago() {
    const MINUTE: u64 = 60_000;
    // The age of the document that we have, whether the directory answers, and how often it was asked then for two writes
    for (age, is_there, asked) in [(9, true, 0), (11, true, 1), (11, false, 1)] {
        let world = World::new();
        let alice = person(&world, "alice");
        let dora = host(&world, "dora");
        let space = format!("at:space/{}/com.example.forum/main", dora.did);
        let look = Ask::get("com.atproto.identity.resolveDid", &format!("did={}", dora.did));
        let page = world.net.lock().unwrap().pages.get(&dora.url()).unwrap().clone().unwrap().1;
        let old = Fetched { status: 200, mime: "application/json".to_string(), etag: String::new(), body: page.clone().into_bytes(), at: now_ms() - age * MINUTE };
        walk(&world, &look, |_, _| Act::Answer(Ok(old.clone()))).reply.ok();
        let mut net = world.net.lock().unwrap();
        net.pages.insert(dora.url(), if is_there { Ok((200, page.replace("https://dora.zz", "https://flora.zz"))) } else { Err(Failure::Other) });
        net.syncers.push("https://flora.zz".to_string());
        net.told.clear();
        net.asked.clear();
        drop(net);
        for key in ["a", "b"] {
            alice.note(&world, &space, key, "x");
            world.deliver();
        }
        let net = world.net.lock().unwrap();
        let heard: Vec<_> = net.told.iter().map(|one| one.0.split('/').nth(2).unwrap().to_string()).collect();
        let place = if asked == 1 && is_there { "flora.zz" } else { "dora.zz" };
        assert_eq!((heard, net.asked.iter().filter(|asked| asked.ends_with(&dora.url())).count()), (vec![place.to_string(); 2], asked), "{age} minutes, {is_there}");
    }
}

/// While the authority is off, its syncers hear nothing. The list of writers stays right.
#[test]
fn an_authority_that_is_off() {
    let (world, alice, bob, space) = setup(&members(r#""publicRead":true,"publicWrite":true"#));
    register(&world, &space, "t").ok();
    told(&world);
    alice.post(&world, "com.atproto.server.deactivateAccount", "{}").ok();
    bob.note(&world, &space, "a", "x");
    world.deliver();
    assert_eq!((told(&world).len(), count(&world, &alice.did, b"z/w/")), (0, 1));
    register(&world, &space, "t").is(400, "RepoDeactivated", &format!("Repo has been deactivated: {}", alice.did));
    world.ask(&Ask::poke("com.atproto.server.activateAccount").bearer(&alice.token)).ok();
    bob.note(&world, &space, "b", "x");
    world.deliver();
    assert_eq!(kinds(&told(&world)), ["repoWrite"]);
}

/// The clock was a year ahead for a while, and is right again. What was written then doesn't wait for a year, and isn't tried for a year either.
#[test]
fn messages_from_a_clock_that_was_ahead() {
    const DAY: u64 = 24 * 3_600_000;
    const YEAR: u64 = 365 * DAY;
    let world = World::new();
    let (alice, bob) = (person(&world, "alice"), person(&world, "bob"));
    let dora = host(&world, "dora");
    let space = format!("at:space/{}/com.example.forum/main", dora.did);
    let place = "https://dora.zz/xrpc/com.atproto.space.notifyRepoUpdate";
    let answers = |answer: Result<(u16, String), Failure>| drop(world.net.lock().unwrap().pages.insert(place.into(), answer));
    let asked = || world.net.lock().unwrap().asked.iter().filter(|url| url.contains("notifyRepoUpdate")).count();
    let notes = || world.server.store.view(0, store::Reads::Wait).unwrap().scan_meta(b"z/d/", None, 99).unwrap().into_iter().map(|one| String::from_utf8(one.0).unwrap()).collect::<Vec<_>>();
    let due_of = |note: &str| u64::from_str_radix(note.split('/').nth(2).unwrap(), 16).unwrap();
    let shift = |did: &str| {
        let note = notes().remove(0);
        let due = due_of(&note) + YEAR;
        let ahead = note.replacen(note.split('/').nth(2).unwrap(), &format!("{due:016x}"), 1);
        crate::accounts::steps::put(&world, 0, vec![(note.into_bytes(), None), (ahead.into_bytes(), Some(vec![]))]);
        change(&world, did, b"z/t/", "due", cbor::Value::Int(due as i64));
        change(&world, did, b"z/t/", "ends", cbor::Value::Int((now_ms() + YEAR + DAY) as i64));
    };
    answers(Err(Failure::Other));
    alice.note(&world, &space, "a", "x");
    world.deliver();
    let before = asked();
    shift(&alice.did);
    // It is tried at once, and from then on as it should be: the next time within some minutes, and for a day.
    world.deliver();
    assert_eq!((asked(), count(&world, &alice.did, b"z/t/")), (before + 1, 1));
    assert!(due_of(&notes()[0]) < now_ms() + DAY);
    // Another one that is new and not due yet stands before it, and hides it from nobody.
    shift(&alice.did);
    bob.note(&world, &space, "b", "x");
    world.deliver();
    assert!(notes().iter().all(|note| due_of(note) < now_ms() + DAY), "{:?}", notes());
    // However often it was tried, nobody gives it up before this process has seen a day go by.
    for hour in 1..10 {
        world.deliver_at(now_ms() + hour * 3_600_000);
    }
    assert_eq!((count(&world, &alice.did, b"z/t/"), count(&world, &bob.did, b"z/t/")), (1, 1));
    world.net.lock().unwrap().pages.remove(place);
    world.deliver_at(now_ms() + DAY);
    assert_eq!((told(&world).len(), notes().len()), (2, 0));
}

/// The clock is a year ahead while a message is tried, or behind. That gives nothing up, and makes nobody try it for longer.
#[test]
fn a_message_ends_after_a_day() {
    const DAY: i64 = 24 * 3_600_000;
    let world = World::new();
    let alice = person(&world, "alice");
    let dora = host(&world, "dora");
    let space = format!("at:space/{}/com.example.forum/main", dora.did);
    world.net.lock().unwrap().pages.insert("https://dora.zz/xrpc/com.atproto.space.notifyRepoUpdate".into(), Err(Failure::Other));
    alice.note(&world, &space, "a", "x");
    let left = || count(&world, &alice.did, b"z/t/");
    // Its day is over, as this server was off for long. It gets its four tries all the same.
    for tries in 1..=4 {
        change(&world, &alice.did, b"z/t/", "ends", cbor::Value::Int(now_ms() as i64 - DAY));
        world.deliver_at(now_ms() + 3_600_000);
        assert_eq!(left(), 1, "{tries}");
    }
    world.deliver_at(now_ms() + 3_600_000);
    assert_eq!(left(), 0);
}

fn dig_int(row: &[u8], name: &str) -> i64 {
    let limits = cbor::Limits { depth: 8, items: 10_000 };
    let Ok(map) = cbor::decode(row, &limits) else { panic!("not a map") };
    let Some(cbor::Value::Int(number)) = map.get(name) else { panic!("no {name}") };
    *number
}

/// How long this process has run.
fn process_ms() -> u64 {
    let read = |path: &str| std::fs::read_to_string(path).unwrap();
    let up: f64 = read("/proc/uptime").split(' ').next().unwrap().parse().unwrap();
    // In hundredths of a second, and the name of the program before it may have spaces.
    let began: f64 = read("/proc/self/stat").rsplit(')').next().unwrap().split(' ').nth(20).unwrap().parse().unwrap();
    ((up - began / 100.0) * 1000.0) as u64
}

/// The same for what was revoked: nobody can know whether that is over, so it stays until this process has seen an hour go by. And while the clock is behind nothing goes that is right.
#[test]
fn a_revocation_from_a_clock_that_was_ahead() {
    const YEAR: u64 = 365 * 24 * 3_600_000;
    let world = World::new();
    let bob = person(&world, "bob");
    let dora = Stranger::new(&world, "dora");
    let space = space::SpaceRef::parse(&format!("at:space/{}/com.example.forum/main", dora.did)).unwrap();
    bob.note(&world, space.as_str(), "a", "x");
    world.deliver();
    let key = any_key(Curve::P256);
    let credential = space::write_credential(&dora.key, &space, &key.public().to_did_key(), now_ms(), &[7; 16]);
    let syncer = Syncer { key, credential };
    let is_refused = || syncer.read(&world, "com.atproto.space.listRecords", space.as_str(), &bob.did, "").is(401, "CredentialRevoked", "space credential has been revoked");
    const NAME: &str = "com.atproto.space.notifyCredentialsRevoked";
    world.ask(&Ask::post(NAME, &format!(r#"{{"space":"{}","credentials":["{}"]}}"#, space.as_str(), "07".repeat(16))).bearer(&dora.token_for(&bob.did, NAME))).ok();
    let all = |prefix: &[u8]| world.server.store.view(0, store::Reads::Wait).unwrap().scan_meta(prefix, None, 99).unwrap();
    let notes = || all(b"z/d/").into_iter().map(|one| one.0).filter(|key| key[21..].starts_with(b"00000000/z/x/")).collect::<Vec<_>>();
    let (note, row) = (notes().remove(0), all(b"z/x/").remove(0));
    for back in [2 * 3_600_000, 24 * 3_600_000, YEAR] {
        world.deliver_at(now_ms() - back);
        is_refused();
    }
    let right = dig_int(&row.1, "until") as u64;
    let note_of = |until: u64| format!("z/d/{until:016x}/{}", std::str::from_utf8(&note[21..]).unwrap()).into_bytes();
    // The clock was a year ahead, or a day behind, and the next process has the right one.
    for (is_ahead, until) in [(true, right + YEAR), (false, right - 24 * 3_600_000)] {
        let mut out = Vec::new();
        cbor::encode(&cbor::map(vec![("until".into(), cbor::Value::Int(until as i64))]).unwrap(), &mut out);
        crate::accounts::steps::put(&world, 0, vec![(notes().pop().unwrap_or(note.clone()), None), (note_of(until), Some(vec![])), (row.0.clone(), Some(out))]);
        world.deliver();
        is_refused();
        // What this process has seen so far counts too, and the tests of others may have taken a while.
        world.deliver_at(now_ms() + 3_500_000 - process_ms());
        assert_eq!((all(b"z/x/").len(), notes().len()), (1, 1), "{is_ahead}");
        world.deliver_at(now_ms() + 3_611_000);
        assert_eq!((all(b"z/x/").len(), notes().len()), (0, 0), "{is_ahead}");
    }
}

/// A writer who was removed a minute ago, or a space that was deleted then, isn't one that nobody has to hear of any more, wherever the clock is for a moment.
#[test]
fn what_is_new_while_the_clock_is_behind() {
    const HOUR: u64 = 3_600_000;
    let (world, alice, bob, space) = setup(&members(r#""publicRead":true,"publicWrite":true"#));
    let other = alice.space(&world, "other", &members(""));
    bob.note(&world, &space, "a", "x");
    world.deliver();
    alice.post(&world, "com.atproto.space.removeWriter", &format!(r#"{{"space":"{space}","repo":"{}"}}"#, bob.did)).ok();
    alice.post(&world, "com.atproto.space.deleteSpace", &format!(r#"{{"space":"{other}"}}"#)).ok();
    world.deliver();
    let left = || (count(&world, &alice.did, b"z/w/"), count(&world, &alice.did, b"z/s/"), world.server.store.view(0, store::Reads::Wait).unwrap().scan_meta(b"z/d/", None, 99).unwrap().len());
    assert_eq!(left(), (1, 2, 2));
    for back in [HOUR, 100 * HOUR, 200 * HOUR, 365 * 24 * HOUR] {
        world.deliver_at(now_ms() - back);
        assert_eq!(left(), (1, 2, 2), "{back} ms behind");
    }
    world.deliver_at(now_ms() + 71 * HOUR);
    assert_eq!(left(), (1, 2, 2));
    world.deliver_at(now_ms() + 73 * HOUR);
    assert_eq!(left(), (0, 2, 1));
    world.deliver_at(now_ms() + 7 * 24 * HOUR);
    assert_eq!(left(), (0, 1, 0));
}
