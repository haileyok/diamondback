//! `internal.pds.*`, with which an operator prepares accounts for spaces.

use super::{Person, person};
use crate::world::{Ask, Reply, World};
use json::Json;

fn ask(world: &World, method: &str, body: &str) -> Reply {
    world.ask(&Ask::post(&format!("internal.pds.{method}SpacesMigration"), body).admin())
}

fn about(world: &World, method: &str, did: &str) -> Reply {
    ask(world, method, &format!(r#"{{"did":"{did}"}}"#))
}

/// Changes what the directory has of the DID.
fn directory(world: &World, did: &str, change: impl FnOnce(&mut Vec<(String, Json)>)) {
    let mut net = world.net.lock().unwrap();
    let Json::Object(members) = net.plc.get_mut(did).unwrap().last_mut().unwrap() else { panic!("no operation") };
    change(members);
}

fn put(members: &mut [(String, Json)], name: &str, value: &str) {
    members.iter_mut().find(|one| one.0 == name).unwrap().1 = json::parse(value.as_bytes(), &cbor::Limits::RECORD).ok().unwrap();
}

fn keys(world: &World, who: &Person) -> (String, String) {
    let all = who.get(world, "com.atproto.identity.getRecommendedDidCredentials", "").ok();
    (all.at("verificationMethods/atproto"), all.at("verificationMethods/atproto_kem"))
}

#[test]
fn the_keys_that_an_account_has() {
    let world = World::new();
    let alice = person(&world, "alice");
    let (signing, kem) = keys(&world, &alice);
    let before = world.server.store.standin_submits();
    let made = about(&world, "prepare", &alice.did).ok();
    assert_eq!((made.at("signingKey"), made.at("kemKey")), (signing.clone(), kem.clone()));
    assert_eq!(world.server.store.standin_submits(), before, "there was nothing to do");

    // An account that has none gets one, and keeps it.
    let number = world.server.store.account(&alice.did).unwrap();
    let batch = store::Batch { expect: vec![], accounts: vec![], commits: vec![], meta: vec![(number, b"k/kem".to_vec(), None)], deletions: vec![], events: vec![] };
    world.server.store.submit(batch).ok().unwrap();
    let new = about(&world, "prepare", &alice.did).ok().at("kemKey");
    assert!(new.starts_with("did:key:zDna") && new != kem);
    assert_eq!((about(&world, "prepare", &alice.did).ok().at("kemKey"), keys(&world, &alice).1), (new.clone(), new));
    for method in ["prepare", "complete", "check"] {
        about(&world, method, "did:web:a.zz").is(400, "NotFound", "Repo not found");
    }
}

#[test]
fn what_the_document_says_of_it() {
    let world = World::new();
    let alice = person(&world, "alice");
    let (signing, kem) = keys(&world, &alice);
    let check = || {
        let reply = about(&world, "check", &alice.did).ok();
        assert_eq!((reply.at("did"), reply.at("kemKey"), reply.at("storeMigrated")), (alice.did.clone(), kem.clone(), "true".to_string()));
        assert_eq!(reply.at("recordedKemKeyState"), if reply.at("kemPublished") == "true" { "published".to_string() } else if reply.has("unpublishableReason") { reply.at("unpublishableReason") } else { "pending".into() });
        reply.at("recordedKemKeyState")
    };
    assert_eq!(check(), "published");
    let ours = world.server.config.rotation_key.public().to_did_key();
    let other = super::any_key(curve::Curve::P256).public().to_did_key();
    directory(&world, &alice.did, |all| put(all, "verificationMethods", &format!(r#"{{"atproto":"{signing}"}}"#)));
    assert_eq!(check(), "pending");
    about(&world, "complete", &alice.did).is(400, "KemKeyNotPublished", "KEM key not published");
    directory(&world, &alice.did, |all| put(all, "verificationMethods", &format!(r#"{{"atproto":"{signing}","atproto_kem":"{other}"}}"#)));
    assert_eq!(check(), "pending");
    directory(&world, &alice.did, |all| put(all, "verificationMethods", &format!(r#"{{"atproto":"{other}"}}"#)));
    assert_eq!(check(), "signing-key-not-held");
    directory(&world, &alice.did, |all| put(all, "rotationKeys", &format!(r#"["{other}"]"#)));
    assert_eq!(check(), "rotation-key-not-held");
    // It counts whoever has written it there.
    directory(&world, &alice.did, |all| put(all, "verificationMethods", &format!(r#"{{"atproto":"{signing}","atproto_kem":"{kem}"}}"#)));
    assert_eq!(check(), "published");
    directory(&world, &alice.did, |all| put(all, "rotationKeys", &format!(r#"["{ours}"]"#)));

    // Then everybody who follows the account hears that they have to look at it again.
    let events = world.events().len();
    about(&world, "complete", &alice.did).ok();
    let all = world.events();
    assert_eq!((all.len(), all.last().unwrap().0.as_str()), (events + 1, "#identity"));

    directory(&world, &alice.did, |all| {
        put(all, "type", r#""plc_tombstone""#);
    });
    assert_eq!(check(), "tombstoned");
    // Without the directory nobody can say, and what was seen before stays.
    world.net.lock().unwrap().fails_from = Some(0);
    assert_eq!(about(&world, "check", &alice.did).status, 500);
}

#[test]
fn how_many_there_are() {
    let world = World::new();
    let count = |name: &str| {
        let reply = ask(&world, "recount", "{}").ok();
        assert_eq!((reply.at(&format!("stored/{name}")), reply.at("fixed")), (reply.at(&format!("recounted/{name}")), "false".to_string()));
        reply.at(&format!("stored/{name}")).parse::<u32>().unwrap()
    };
    assert_eq!(count("total"), 0);
    let all: Vec<Person> = ["alice", "bob", "carol", "dave"].iter().map(|name| person(&world, name)).collect();
    // One that its owner has taken into their own hands
    let other = super::any_key(curve::Curve::P256).public().to_did_key();
    directory(&world, &all[3].did, |all| put(all, "rotationKeys", &format!(r#"["{other}"]"#)));
    directory(&world, &all[3].did, |all| put(all, "verificationMethods", "{}"));
    all[2].post(&world, "com.atproto.server.deactivateAccount", "{}").ok();
    assert_eq!([count("total"), count("storesMigrated"), count("keysPublished"), count("unpublishable"), count("deactivated")], [4, 4, 0, 0, 1]);
    about(&world, "check", &all[0].did).ok();
    about(&world, "complete", &all[1].did).ok();
    about(&world, "check", &all[3].did).ok();
    assert_eq!([count("total"), count("keysPublished"), count("unpublishable"), count("deactivated"), count("failing"), count("sweepFailing")], [4, 2, 1, 1, 0, 0]);
    // What was seen of a key that the account hasn't any more counts for nothing.
    let number = world.server.store.account(&all[0].did).unwrap();
    let batch = store::Batch { expect: vec![], accounts: vec![], commits: vec![], meta: vec![(number, b"k/kem".to_vec(), None)], deletions: vec![], events: vec![] };
    world.server.store.submit(batch).ok().unwrap();
    about(&world, "prepare", &all[0].did).ok();
    assert_eq!(count("keysPublished"), 1);
}

/// They are the operator's, and don't depend on the setting.
#[test]
fn whose_they_are() {
    let world = World::with(|config| config.has_spaces = false);
    let alice = person(&world, "alice");
    for method in ["prepare", "complete", "check", "recount"] {
        let body = if method == "recount" { r#"{"fix":true}"#.to_string() } else { format!(r#"{{"did":"{}"}}"#, alice.did) };
        let name = format!("internal.pds.{method}SpacesMigration");
        assert_eq!(world.ask(&Ask::post(&name, &body)).status, 401, "{method}");
        assert_eq!(world.ask(&Ask::post(&name, &body).bearer(&alice.token)).status, 401, "{method}");
        ask(&world, method, &body).ok();
    }
}
