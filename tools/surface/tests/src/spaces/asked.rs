//! What the reference's own tests of spaces (tools/reference-tests) ask, and where our answer was another one.

use super::{NOTE, members, person};
use crate::accounts::steps::Stranger;
use crate::world::{Ask, World, service};
use cbor::{Cid, Codec};
use space::{Commit, RepoWriter, SetHash, SpaceRef};
use syntax::{Did, Tid};

/// An operator who looks for a record in a space hears its CID, and that it isn't taken down, as nobody can do that. The moderation service hears nothing of it.
#[test]
fn a_record_in_a_space_as_a_moderators_subject() {
    let mut world = World::new();
    let (alice, bob) = (person(&world, "alice"), person(&world, "bob"));
    let space = alice.space(&world, "main", &members(""));
    let cid = bob.note(&world, &space, "a", "one");
    let uri = format!("{space}/{}/{NOTE}/a", bob.did);
    let status = |world: &World, uri: &str| world.ask(&Ask::get("com.atproto.admin.getSubjectStatus", &format!("uri={uri}")).admin());
    assert_eq!(status(&world, &uri).ok().text(), format!(r#"{{"subject":{{"$type":"com.atproto.repo.strongRef","uri":"{uri}","cid":"{cid}"}},"takedown":{{"applied":false}}}}"#));
    for other in [
        format!("{space}/{}/{NOTE}/b", bob.did),
        format!("{space}/{}/{NOTE}/a", alice.did),
        format!("at:space/{}/com.example.forum/other/{}/{NOTE}/a", alice.did, bob.did),
    ] {
        status(&world, &other).is(400, "NotFound", "Subject not found");
    }
    status(&world, &format!("{space}/did:plc:aaaaaaaaaaaaaaaaaaaaaaaa/{NOTE}/a")).is(400, "NotFound", "Repo not found");
    let moderator = Stranger::new(&world, "mods");
    std::sync::Arc::get_mut(&mut world.server).unwrap().config.moderation = Some(service(&moderator.did));
    let nsid = "com.atproto.admin.getSubjectStatus";
    let theirs = |uri: &str| world.ask(&Ask::get(nsid, &format!("uri={uri}")).bearer(&moderator.token(nsid)));
    theirs(&uri).is(400, "NotFound", "Subject not found");
    // It may ask, for what is public.
    let public = world.ask(&Ask::post("com.atproto.repo.createRecord", &format!(r#"{{"repo":"{}","collection":"{NOTE}","rkey":"a","record":{{"text":"one"}}}}"#, bob.did)).bearer(&bob.token)).ok();
    assert_eq!(theirs(&public.at("uri")).ok().at("takedown/applied"), "false");
    std::sync::Arc::get_mut(&mut world.server).unwrap().config.has_spaces = false;
    status(&world, &uri).is(400, "NotFound", "Subject not found");
}

/// A file with a record that DRISL would write in another way.
#[test]
fn a_file_whose_record_is_not_canonical() {
    let world = World::new();
    let (alice, bob) = (person(&world, "alice"), person(&world, "bob"));
    let space = SpaceRef::parse(&bob.space(&world, "main", &members(""))).unwrap();
    let import = |record: &[u8]| {
        let mut hash = SetHash::empty();
        let path = format!("{NOTE}/a");
        hash.change(path.as_bytes(), None, Some(&Cid::of(Codec::DagCbor, record)));
        let commit = Commit { repo: Did::parse(&alice.did).unwrap(), space: space.clone(), rev: Tid::parse("3kaaaaaaaaa2a").unwrap(), data: hash.digest() };
        let mut file = Vec::new();
        let mut writer = RepoWriter::new(&commit, &mut file);
        assert!(writer.record(path.as_bytes(), record, &mut file));
        writer.finish(&mut file);
        world.ask(&Ask::upload("com.atproto.space.importRepo", "application/vnd.dasl.star", &file).bearer(&alice.token))
    };
    let wrong = format!("record is not canonical DRISL at {NOTE}/a");
    // `text` is shorter than `$type`, so it goes first.
    import(b"\xa2\x65$type\x70com.example.note\x64text\x61a").is(400, "InvalidRepoFile", &wrong);
    import(b"\xa1").is(400, "InvalidRepoFile", &wrong);
    // No map, which is another matter
    import(b"\x61a").is(400, "InvalidRepoFile", &format!("invalid record at {NOTE}/a"));
    import(b"\xa2\x64text\x61a\x65$type\x70com.example.note").ok();
}
