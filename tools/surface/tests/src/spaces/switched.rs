//! The setting that turns spaces on, off again after they were used, and on once more.

use super::{NOTE, Syncer, members, person};
use crate::requests::{Sent, Site};
use crate::world::{Ask, World};

/// What is in the rows of an account, but for what each request writes there.
fn rows(world: &World, did: &str) -> Vec<(Vec<u8>, Vec<u8>)> {
    let number = world.server.store.account(did).unwrap();
    world.server.store.view(number, store::Reads::Wait).unwrap().scan_meta(b"z/", None, usize::MAX).unwrap()
}

#[test]
fn off_and_on_again() {
    let mut world = World::new();
    let (alice, bob) = (person(&world, "alice"), person(&world, "bob"));
    let space = alice.space(&world, "main", &members(""));
    alice.invite(&world, &space, &bob.did, true, true);
    let blob = world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"a file").bearer(&bob.token)).ok().at("blob/ref/$link");
    let file = format!(r#"{{"$type":"blob","ref":{{"$link":"{blob}"}},"mimeType":"text/plain","size":6}}"#);
    let create = |rkey: &str| format!(r#"{{"space":"{space}","repo":"{}","collection":"{NOTE}","rkey":"{rkey}","record":{{"file":{file}}}}}"#, bob.did);
    bob.post(&world, super::CREATE, &create("a")).ok();
    let (before, syncer) = (rows(&world, &bob.did), Syncer::new(&world, &space, &bob));

    world.restart(|config| config.has_spaces = false);
    // Through the driver, which looks at the setting. All that is about spaces is as something that we don't have, whoever asks.
    let site = Site::of(World::over(world.server.store.standin_copy(), |config| config.has_spaces = false));
    for route in server::ROUTES.iter().filter(|route| route.nsid.starts_with("com.atproto.space.") || route.nsid.starts_with("com.atproto.memberspace.")) {
        let target = format!("/xrpc/{}?space={space}&repo={}", route.nsid, bob.did);
        for header in [format!("Bearer {}", bob.token), "Basic YWRtaW46YWRtaW4tcGFzcw==".to_string(), format!("Atproto-Space-Credential {}", syncer.credential)] {
            let verb = if route.verb == server::Verb::Get { http::Method::Get } else { http::Method::Post };
            let reply = site.answer(&Sent::new(verb, &target).header("Authorization", &header));
            // Whoever comes without a session hears that before, as at every method that isn't here.
            let is_right = if header.starts_with("Bearer") { reply.status == 501 && reply.at("error") == "MethodNotImplemented" } else { reply.status == 400 && reply.at("error") == "InvalidToken" };
            assert!(is_right, "{}: {} {}", route.nsid, reply.status, reply.text());
        }
    }
    // The rows stay, and so does the blob, whatever happens in public.
    assert!(rows(&world, &bob.did) == before);
    let public = |rkey: &str, more: &str| format!(r#"{{"repo":"{}","collection":"{NOTE}","rkey":"{rkey}"{more}}}"#, bob.did);
    bob.post(&world, "com.atproto.repo.createRecord", &public("b", &format!(r#","record":{{"file":{file}}}"#))).ok();
    bob.post(&world, "com.atproto.repo.deleteRecord", &public("b", "")).ok();
    assert_eq!(world.ask(&Ask::get("com.atproto.sync.getBlob", &format!("did={}&cid={blob}", bob.did))).status, 400);

    world.restart(|config| config.has_spaces = true);
    let read = |nsid: &str, more: &str| bob.get(&world, nsid, &format!("space={space}&repo={}{more}", bob.did)).ok();
    assert_eq!(read("com.atproto.space.listRecords", "").at("records/0/rkey"), "a");
    assert_eq!(read("com.atproto.space.getBlob", &format!("&cid={blob}")).body, b"a file");
    bob.post(&world, super::CREATE, &create("c")).ok();
    assert_eq!(read("com.atproto.space.listRecords", "").at("records/0/rkey"), "c");
}
