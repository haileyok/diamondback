//! Apps at the methods: what an access token lets one do, what it takes beside the token, and what ends it.

use super::pages::{account, allow_as, code_in, session, sign_in};
use super::proofs::Client;
use super::pushes::{self, APP, LOCAL, form, nonce, papers};
use super::tokens::{did_of, exchange, grants, login_with, new_verifier, number_of, refresh, refresh_as, request_uri, revoke};
use crate::accounts::proxy::{asked, entry, publish, refused, sent, services, token};
use crate::accounts::service::claims;
use crate::accounts::steps::{Act, alone, change, put, row, rows, walk};
use crate::moving::large;
use crate::requests::{Sent, Site};
use crate::world::{Ask, Reply, World, dig, now_ms, reply};
use encoding::base64url_encode;
use hash::sha256;
use http::{Admit, Handler, Incoming};
use json::Json;
use server::{Grant, Kind, ROUTES, Route, Server, Step, find_route};
use std::sync::{Arc, Mutex, OnceLock};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use store::{Batch, Reads};

/// All that an app can be allowed.
pub const ALL: &str = "atproto transition:generic rpc:at.hailey.cocoon.createAgent?aud=did:web:pds.test transition:email transition:chat.bsky account:email?action=manage account:repo?action=manage account:status?action=manage identity:* space:*?authority=*&collection=*&manage=create&manage=update&manage=delete";
const SESSION: &str = "com.atproto.server.getSession";
const SERVICE_AUTH: &str = "com.atproto.server.getServiceAuth";
const NOTE: &str = "com.example.note";
/// The type of Alice's space, and its key.
const FORUM: &str = "com.example.forum";
const KEY: &str = "main";
const NO_NONCE: &str = "Authorization server requires nonce in DPoP proof";

/// With other servers to ask, an app, and Alice.
pub fn world() -> World {
    let world = World::with(|config| {
        config.has_oauth = true;
        services(config);
    });
    pushes::publish(&world, APP);
    account(&world, "alice");
    asked(&world);
    world
}

/// The access token of an app that asked for this and got it.
#[track_caller]
pub fn allowed(world: &World, scope: &str) -> String {
    allowed_by(world, "alice", scope)
}

#[track_caller]
pub fn allowed_by(world: &World, name: &str, scope: &str) -> String {
    let app = format!("http://localhost?{}", form(&[("scope", scope)]));
    let answer = exchange(world, &login_with(world, &app, name, scope, &new_verifier())).ok();
    assert_eq!(answer.at("scope"), scope);
    asked(world);
    answer.at("access_token")
}

/// The key of the app that `allowed` lets in.
pub fn app_key() -> Client {
    Client::new(0)
}

/// A proof for this token, by this key.
pub fn proof(key: &Client, verb: &str, url: &str, nonce: &str, token: &str) -> String {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let id = COUNT.fetch_add(1, Ordering::Relaxed);
    let digest = base64url_encode(&sha256(token.as_bytes()));
    key.sign(&format!(r#"{{"jti":"method {id}","htm":"{verb}","htu":"{url}","iat":{},"nonce":"{nonce}","ath":"{digest}"}}"#, now_ms() / 1000))
}

pub fn url(ask: &Ask) -> String {
    format!("https://pds.test/xrpc/{}", ask.nsid)
}

fn verb(ask: &Ask) -> &'static str {
    if ask.body.is_some() { "POST" } else { "GET" }
}

/// The same request from an app that has this token.
pub fn by(world: &World, ask: &Ask, token: &str) -> Ask {
    by_with(&nonce(world), ask, token)
}

pub fn by_with(nonce: &str, ask: &Ask, token: &str) -> Ask {
    let proof = proof(&Client::new(0), verb(ask), &url(ask), nonce, token);
    ask.clone().header("Authorization", &format!("DPoP {token}")).header("DPoP", &proof)
}

pub fn go(world: &World, ask: &Ask, token: &str) -> Reply {
    world.ask(&by(world, ask, token))
}

fn get_session() -> Ask {
    Ask::get(SESSION, "")
}

/// Alice makes a space and writes in it, so that the methods of spaces have one to be about. Its type lists no collection, so what an app is allowed there stays as it asked for it.
fn make_a_space(world: &World) {
    super::spaces::publish_type(world, FORUM, &[]);
    let (did, own) = (did_of(world, "alice"), own(world));
    let policy = r#"{"$type":"com.atproto.memberspace.policy"}"#;
    world.ask(&Ask::post("com.atproto.space.createSpace", &format!(r#"{{"spaceType":"{FORUM}","skey":"{KEY}","policy":{policy}}}"#)).bearer(&own)).ok();
    world.ask(&Ask::post("com.atproto.space.createRecord", &format!(r#"{{"space":"at:space/{did}/{FORUM}/{KEY}","repo":"{did}","collection":"{NOTE}","rkey":"a","record":{{}}}}"#)).bearer(&own)).ok();
    asked(world);
}

pub const ARCHIVE: &str = "application/vnd.dasl.star";

fn named(did: &str) -> (syntax::Did, space::SpaceRef) {
    let did = if did.is_empty() { "did:web:a.zz" } else { did };
    (syntax::Did::parse(did).unwrap(), space::SpaceRef::parse(&format!("at:space/{did}/{FORUM}/{KEY}")).unwrap())
}

/// An archive of this account's repository in the space, with one record.
pub fn repo_file(did: &str) -> Vec<u8> {
    let (repo, space) = named(did);
    let mut record = Vec::new();
    cbor::encode(&cbor::map(vec![("$type".to_string(), cbor::Value::Text(NOTE.into()))]).unwrap(), &mut record);
    let path = format!("{NOTE}/b");
    let mut all = space::SetHash::empty();
    all.change(path.as_bytes(), None, Some(&cbor::Cid::of(cbor::Codec::DagCbor, &record)));
    let mut file = Vec::new();
    let mut writer = space::RepoWriter::new(&space::Commit { repo, space, rev: syntax::Tid::parse("3kaaaaaaaaa2a").unwrap(), data: all.digest() }, &mut file);
    assert!(writer.record(path.as_bytes(), &record, &mut file));
    writer.finish(&mut file);
    file
}

/// An archive of what the space's authority keeps.
pub fn meta_file(did: &str) -> Vec<u8> {
    let mut file = Vec::new();
    let policy = cbor::map(vec![("$type".to_string(), cbor::Value::Text("com.atproto.memberspace.policy".into()))]).unwrap();
    space::MetaWriter::new(&named(did).1, &policy, &mut file).finish(&mut file);
    file
}

/// The session of Alice herself.
pub fn own(world: &World) -> String {
    session(world, &sign_in("alice.pds.test", "alice-pass", "")).ok().at("accessJwt")
}

fn write(action: &str, collection: &str) -> String {
    let value = if action == "delete" { "" } else { r#","value":{}"# };
    format!(r#"{{"$type":"com.atproto.repo.applyWrites#{action}","collection":"{collection}","rkey":"a-{action}"{value}}}"#)
}

fn writes(did: &str, items: &[String]) -> Ask {
    Ask::post("com.atproto.repo.applyWrites", &format!(r#"{{"repo":"{did}","writes":[{}]}}"#, items.join(",")))
}

// ---- What each method asks for

/// What an app needs for a method.
#[derive(Clone, Copy, PartialEq)]
pub enum Needs {
    /// Any app gets in.
    None,
    These(&'static [&'static str]),
    /// None does, and is told so.
    No(&'static str),
}

const UNSUPPORTED: Needs = Needs::No("OAuth credentials are not supported for this endpoint");
const NOT_THE_ADDRESS: Needs = Needs::No("Use the account manager interface to update email address associated with an account");
const EMAIL: Needs = Needs::These(&["account:email?action=manage"]);
const IDENTITY: Needs = Needs::These(&["identity:*"]);

/// A right request for each method that takes a session, and what an app is to need for it, with `DID` for that of the account. The words are the reference's.
pub fn all(did: &str) -> Vec<(Ask, Needs)> {
    let feed = "at://did:web:feeds.zz/app.bsky.feed.generator/x";
    let body = |text: &str| text.replace("{did}", did);
    let named = format!("did={did}");
    let cid = "bafkreihdwdcefgh4dqkjv67uzcmw7ojee6xedzdetojuzjevtenxquvyku";
    let push = r#"{"serviceDid":"did:web:view.zz","token":"t","platform":"ios","appId":"a"}"#;
    // Alice's space, and the repository of the same account there
    let space = format!("space=at:space/{did}/{FORUM}/{KEY}");
    let repo = format!("{space}&repo={did}");
    let there = |members: &str| format!(r#"{{"space":"at:space/{did}/{FORUM}/{KEY}"{}}}"#, members.replace("{did}", did));
    const POLICY: &str = r#""policy":{"$type":"com.atproto.memberspace.policy","publicRead":true}"#;
    const READS: Needs = Needs::These(&["space:com.example.forum?authority=DID&skey=main&action=read_self"]);
    const MANAGES: Needs = Needs::These(&["space:com.example.forum?authority=DID&skey=main&action=read_self&manage=update"]);
    const CREATES: Needs = Needs::These(&["space:com.example.forum?authority=DID&skey=main&collection=com.example.note&action=create"]);
    /// It is told nothing of what there is. One that may delete all that there is gets in too.
    const CLEARS: Needs = Needs::These(&["space:com.example.forum?authority=DID&skey=main&collection=*&action=delete"]);
    const DELETES: Needs = Needs::These(&["space:com.example.forum?authority=DID&skey=main&collection=com.example.note&action=delete"]);
    vec![
        (Ask::get("app.bsky.actor.getPreferences", ""), Needs::These(&["rpc:app.bsky.actor.getPreferences?aud=did:web:view.zz%23bsky_appview"])),
        (Ask::get("app.bsky.actor.getProfile", "actor=a.zz"), Needs::These(&["rpc:app.bsky.actor.getProfile?aud=did:web:view.zz%23bsky_appview"])),
        (Ask::get("app.bsky.actor.getProfiles", "actors=a.zz"), Needs::These(&["rpc:app.bsky.actor.getProfiles?aud=did:web:view.zz%23bsky_appview"])),
        (Ask::post("app.bsky.actor.putPreferences", r#"{"preferences":[]}"#), Needs::These(&["rpc:app.bsky.actor.putPreferences?aud=did:web:view.zz%23bsky_appview"])),
        (Ask::get("app.bsky.feed.getActorLikes", "actor=a.zz"), Needs::These(&["rpc:app.bsky.feed.getActorLikes?aud=did:web:view.zz%23bsky_appview"])),
        (Ask::get("app.bsky.feed.getAuthorFeed", "actor=a.zz"), Needs::These(&["rpc:app.bsky.feed.getAuthorFeed?aud=did:web:view.zz%23bsky_appview"])),
        (
            Ask::get("app.bsky.feed.getFeed", &format!("feed={feed}")),
            Needs::These(&["rpc:app.bsky.feed.getFeed?aud=did:web:view.zz%23bsky_appview", "rpc:app.bsky.feed.getFeedSkeleton?aud=did:web:view.zz%23bsky_appview"]),
        ),
        (Ask::get("app.bsky.feed.getPostThread", &format!("uri={feed}")), Needs::These(&["rpc:app.bsky.feed.getPostThread?aud=did:web:view.zz%23bsky_appview"])),
        (Ask::get("app.bsky.feed.getTimeline", ""), Needs::These(&["rpc:app.bsky.feed.getTimeline?aud=did:web:view.zz%23bsky_appview"])),
        (Ask::post("app.bsky.notification.registerPush", push), Needs::These(&["rpc:app.bsky.notification.registerPush?aud=did:web:view.zz%23bsky_notif"])),
        (Ask::post("app.bsky.notification.unregisterPush", push), Needs::These(&["rpc:app.bsky.notification.unregisterPush?aud=did:web:view.zz%23bsky_notif"])),
        (Ask::get("com.atproto.identity.getRecommendedDidCredentials", ""), Needs::None),
        (Ask::poke("com.atproto.identity.requestPlcOperationSignature"), IDENTITY),
        (Ask::post("com.atproto.identity.signPlcOperation", "{}"), IDENTITY),
        (Ask::post("com.atproto.identity.submitPlcOperation", r#"{"operation":{}}"#), IDENTITY),
        (Ask::post("com.atproto.identity.refreshIdentity", &body(r#"{"identifier":"{did}"}"#)), Needs::These(&["identity:handle"])),
        (Ask::post("com.atproto.identity.updateHandle", r#"{"handle":"alice-new.pds.test"}"#), Needs::These(&["identity:handle"])),
        (Ask::get("com.atproto.memberspace.listMembers", &space), READS),
        (Ask::post("com.atproto.memberspace.putMembers", &there(r#","members":[{"did":"did:web:a.zz","read":true,"write":true}]"#)), MANAGES),
        (Ask::post("com.atproto.memberspace.removeMembers", &there(r#","dids":["did:web:a.zz"]"#)), MANAGES),
        (
            Ask::post("com.atproto.moderation.createReport", r#"{"reasonType":"com.atproto.moderation.defs#reasonSpam","subject":{"$type":"com.atproto.admin.defs#repoRef","did":"did:web:a.zz"}}"#),
            Needs::These(&["rpc:com.atproto.moderation.createReport?aud=did:web:reports.zz%23atproto_labeler"]),
        ),
        (writes(did, &[write("create", NOTE)]), Needs::These(&["repo:com.example.note?action=create"])),
        (Ask::post("com.atproto.repo.createRecord", &body(r#"{"repo":"{did}","collection":"com.example.note","record":{}}"#)), Needs::These(&["repo:com.example.note?action=create"])),
        (Ask::post("com.atproto.repo.deleteRecord", &body(r#"{"repo":"{did}","collection":"com.example.note","rkey":"a"}"#)), Needs::These(&["repo:com.example.note?action=delete"])),
        (Ask::upload("com.atproto.repo.importRepo", "application/vnd.ipld.car", b"x"), Needs::These(&["account:repo?action=manage"])),
        (Ask::get("com.atproto.repo.listMissingBlobs", ""), Needs::None),
        (
            Ask::post("com.atproto.repo.putRecord", &body(r#"{"repo":"{did}","collection":"com.example.note","rkey":"a","record":{}}"#)),
            Needs::These(&["repo:com.example.note?action=create", "repo:com.example.note?action=update"]),
        ),
        (Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"hello"), Needs::These(&["blob:text/plain"])),
        (Ask::poke("com.atproto.server.activateAccount"), Needs::No("Account reactivation is not available with OAuth credentials. Sign in to your account management page to reactivate.")),
        (Ask::get("com.atproto.server.checkAccountStatus", ""), Needs::None),
        (Ask::post("com.atproto.server.confirmEmail", r#"{"email":"alice@example.com","token":"x"}"#), EMAIL),
        (Ask::post("com.atproto.server.createAppPassword", r#"{"name":"x"}"#), UNSUPPORTED),
        (Ask::post("com.atproto.server.deactivateAccount", "{}"), Needs::These(&["account:status?action=manage"])),
        (Ask::get(SERVICE_AUTH, "aud=did:web:a.zz%23x&lxm=com.example.thing"), Needs::These(&["rpc:com.example.thing?aud=did:web:a.zz%23x"])),
        (Ask::get("com.atproto.server.getAccountInviteCodes", ""), UNSUPPORTED),
        (get_session(), Needs::None),
        (Ask::post("at.hailey.cocoon.createAgent", "{}"), Needs::These(&["rpc:at.hailey.cocoon.createAgent?aud=did:web:pds.test", "repo:link.ident.endorsement?action=create"])),
        (Ask::get("com.atproto.server.listAppPasswords", ""), UNSUPPORTED),
        (Ask::poke("com.atproto.server.requestAccountDelete"), UNSUPPORTED),
        (Ask::poke("com.atproto.server.requestEmailConfirmation"), EMAIL),
        (Ask::poke("com.atproto.server.requestEmailUpdate"), NOT_THE_ADDRESS),
        (Ask::post("com.atproto.server.revokeAppPassword", r#"{"name":"x"}"#), UNSUPPORTED),
        (Ask::post("com.atproto.server.updateEmail", r#"{"email":"other@example.com"}"#), NOT_THE_ADDRESS),
        (Ask::post("com.atproto.space.applyWrites", &there(r#","repo":"{did}","writes":[{"$type":"com.atproto.space.applyWrites#create","collection":"com.example.note","value":{}}]"#)), CREATES),
        (Ask::post("com.atproto.space.clearRecords", &there(r#","repo":"{did}""#)), CLEARS),
        (Ask::post("com.atproto.space.createRecord", &there(r#","repo":"{did}","collection":"com.example.note","record":{}"#)), CREATES),
        (
            Ask::post("com.atproto.space.createSpace", &format!(r#"{{"spaceType":"{FORUM}","skey":"other",{POLICY}}}"#)),
            Needs::These(&["space:com.example.forum?authority=DID&skey=other&action=read_self&manage=create"]),
        ),
        (Ask::post("com.atproto.space.deleteRecord", &there(r#","repo":"{did}","collection":"com.example.note","rkey":"a""#)), DELETES),
        (Ask::post("com.atproto.space.deleteSpace", &there("")), Needs::These(&["space:com.example.forum?authority=DID&skey=main&action=read_self&manage=delete"])),
        (Ask::get("com.atproto.space.exportSpaceMeta", &space), READS),
        (Ask::get("com.atproto.space.getBlob", &format!("{repo}&cid={cid}")), READS),
        (Ask::get("com.atproto.space.getDelegationToken", &space), Needs::These(&["space:com.example.forum?authority=DID&skey=main&action=read"])),
        (Ask::get("com.atproto.space.getLatestCommit", &repo), READS),
        (Ask::get("com.atproto.space.getRecord", &format!("{repo}&collection=com.example.note&rkey=a")), READS),
        (Ask::get("com.atproto.space.getRepo", &repo), READS),
        (Ask::get("com.atproto.space.getSpace", &space), READS),
        // All that is there goes, so it takes all that there is.
        (
            Ask::upload("com.atproto.space.importRepo", ARCHIVE, &repo_file(did)),
            Needs::These(&[
                "space:com.example.forum?authority=DID&skey=main&action=read",
                "space:com.example.forum?authority=DID&skey=main&collection=*&action=create",
                "space:com.example.forum?authority=DID&skey=main&collection=*&action=update",
                "space:com.example.forum?authority=DID&skey=main&collection=*&action=delete",
            ]),
        ),
        (
            Ask::upload("com.atproto.space.importSpaceMeta", ARCHIVE, &meta_file(did)),
            Needs::These(&["space:com.example.forum?authority=DID&skey=main&action=read_self&manage=create", "space:com.example.forum?authority=DID&skey=main&action=read_self&manage=update"]),
        ),
        (Ask::get("com.atproto.space.listBlobs", &repo), READS),
        (Ask::get("com.atproto.space.listRecords", &repo), READS),
        (Ask::get("com.atproto.space.listRepoOps", &repo), READS),
        // All of them, so nothing less will do.
        (Ask::get("com.atproto.space.listSpaces", ""), Needs::These(&["space:*?authority=*&action=read_self"])),
        // It is there already, so this isn't about creating one.
        (
            Ask::post("com.atproto.space.putRecord", &there(r#","repo":"{did}","collection":"com.example.note","rkey":"a","record":{"x":1}"#)),
            Needs::These(&["space:com.example.forum?authority=DID&skey=main&collection=com.example.note&action=create&action=update"]),
        ),
        (Ask::post("com.atproto.space.removeWriter", &there(r#","repo":"{did}""#)), MANAGES),
        (Ask::post("com.atproto.space.updateSpace", &there(&format!(",{POLICY}"))), MANAGES),
        (Ask::get("com.atproto.sync.getBlob", &format!("{named}&cid={cid}")), Needs::None),
        (Ask::get("com.atproto.sync.getBlocks", &format!("{named}&cids={cid}")), Needs::None),
        (Ask::get("com.atproto.sync.getCheckout", &named), Needs::None),
        (Ask::get("com.atproto.sync.getHead", &named), Needs::None),
        (Ask::get("com.atproto.sync.getLatestCommit", &named), Needs::None),
        (Ask::get("com.atproto.sync.getRecord", &format!("{named}&collection=com.example.note&rkey=a")), Needs::None),
        (Ask::get("com.atproto.sync.getRepo", &named), Needs::None),
        (Ask::get("com.atproto.sync.listBlobs", &named), Needs::None),
        (Ask::get("com.atproto.temp.checkSignupQueue", ""), UNSUPPORTED),
        (Ask::get("at.hailey.diamondback.getPull", ""), UNSUPPORTED),
        (Ask::poke("at.hailey.diamondback.startPull"), UNSUPPORTED),
        (Ask::poke("at.hailey.diamondback.stopPull"), UNSUPPORTED),
        // Not ours.
        (Ask::get("app.bsky.graph.getFollows", "actor=a.zz"), Needs::These(&["rpc:app.bsky.graph.getFollows?aud=did:web:view.zz%23bsky_appview"])),
        (Ask::post("com.example.thing", "{}"), Needs::These(&["rpc:com.example.thing?aud=did:web:view.zz%23bsky_appview"])),
        (Ask::post("tools.ozone.moderation.emitEvent", "{}"), Needs::These(&["rpc:tools.ozone.moderation.emitEvent?aud=did:web:mods.zz%23atproto_labeler"])),
        (Ask::get("chat.bsky.convo.getLog", "").header("Atproto-Proxy", "did:web:chat.zz#bsky_chat"), Needs::These(&["rpc:chat.bsky.convo.getLog?aud=did:web:chat.zz%23bsky_chat"])),
    ]
    .into_iter()
    .map(|(mut ask, needs)| {
        for pair in &mut ask.query {
            pair.1 = pair.1.replace("%23", "#");
        }
        (ask, needs)
    })
    .collect()
}

/// What came of it, if it isn't that the app may not: the status, or 0 if it goes on to another server.
fn outcome(world: &World, ask: &Ask, token: &str) -> Result<u16, (u16, String, String)> {
    let reply = match world.pass(&by(world, ask, token)) {
        Ok(_) => return Ok(0),
        Err(reply) => reply,
    };
    if reply.status == 401 || reply.status == 403 || reply.status >= 500 {
        return Err((reply.status, reply.at("error"), reply.at("message")));
    }
    Ok(reply.status)
}

/// A feed that did:web:maker.zz makes.
fn feed(world: &World) {
    let page = r#"{"uri":"at://x","value":{"did":"did:web:maker.zz"}}"#;
    let place = "https://view.zz/xrpc/com.atproto.repo.getRecord?repo=did%3Aweb%3Afeeds.zz&collection=app.bsky.feed.generator&rkey=x";
    world.net.lock().unwrap().pages.insert(place.into(), Ok((200, page.into())));
}

pub fn chat_world() -> World {
    let mut world = world();
    let alice = did_of(&world, "alice");
    world.trust(&[&alice]);
    feed(&world);
    publish(&world, "did:web:chat.zz", &entry("#bsky_chat", "https://chat.zz"));
    make_a_space(&world);
    world
}

/// What a new app hears, until it has asked for each permission that is named as missing. The permissions, or why none helps.
fn needs_of(number: usize) -> (Ask, Result<Vec<String>, String>) {
    // What one of them does to the account isn't for the next to see.
    let world = chat_world();
    let did = did_of(&world, "alice");
    let ask = all(&did).remove(number).0;
    let mut scope = "atproto".to_string();
    let mut found = Vec::new();
    loop {
        let heard = outcome(&world, &ask, &allowed(&world, &scope));
        let elsewhere: Vec<String> = asked(&world).into_iter().filter(|url| !url.contains("plc.test")).collect();
        match heard {
            Ok(_) => return (ask, Ok(found)),
            Err((403, name, why)) if name == "ScopeMissingError" => {
                assert_eq!(elsewhere, [] as [String; 0], "{} asks others before it refuses", ask.nsid);
                let missing = why.strip_prefix("Missing required scope \"").and_then(|rest| rest.strip_suffix('"')).expect("no scope").to_string();
                // Nobody reads a file of an app that may do this in no space at all, so it hears of any space. This one is enough.
                let is_file = ask.nsid.starts_with("com.atproto.space.import");
                let missing = if is_file { missing.replace("space:*?authority=*", &format!("space:{FORUM}?authority={did}&skey={KEY}")) } else { missing };
                assert!(!found.contains(&missing.replace(&did, "DID")), "{}: {missing} doesn't help", ask.nsid);
                scope = format!("{scope} {missing}");
                // Each world has a DID of its own.
                found.push(missing.replace(&did, "DID"));
            }
            Err((status, name, why)) => {
                assert_eq!((status, name.as_str(), outcome(&world, &ask, &allowed(&world, ALL))), (403, "Forbidden", Err((status, name.clone(), why.clone()))), "{}", ask.nsid);
                return (ask, Err(why));
            }
        }
    }
}

/// Of all methods, and as the server says it: `vectors/methods.md` is this table. `METHODS_TABLE=FILE` writes it.
#[test]
fn what_each_method_needs() {
    let probe = chat_world();
    let did = did_of(&probe, "alice");
    let known = all(&did);
    let mut rows = Vec::new();
    for (number, (_, expected)) in known.iter().enumerate() {
        let (ask, found) = needs_of(number);
        let heard: Result<Vec<&str>, &str> = found.as_ref().map(|all| all.iter().map(|one| one.as_str()).collect()).map_err(|why| why.as_str());
        match expected {
            Needs::None => assert_eq!(heard, Ok(vec![]), "{}", ask.nsid),
            Needs::These(scopes) => assert_eq!(heard, Ok(scopes.to_vec()), "{}", ask.nsid),
            Needs::No(why) => assert_eq!(heard, Err(*why), "{}", ask.nsid),
        }
        let query: Vec<String> = known[number].0.query.iter().map(|(name, value)| format!("{name}={value}")).collect();
        let body = String::from_utf8(ask.body.clone().unwrap_or_default()).unwrap_or_else(|_| "an archive".to_string());
        let service = ask.headers.iter().find(|pair| pair.0 == "Atproto-Proxy").map_or(String::new(), |pair| format!("Atproto-Proxy: {}", pair.1));
        let with = [query.join("&"), body.replace(&did_in(&body), "DID"), service].concat().replace(&did, "DID");
        let needs = match &found {
            Ok(scopes) if scopes.is_empty() => "any app".to_string(),
            Ok(scopes) => scopes.iter().map(|scope| format!("`{scope}`")).collect::<Vec<_>>().join(" and "),
            Err(why) => format!("**no app**: 403 {why}"),
        };
        rows.push((ask.nsid.clone(), format!("| {}{} | {} | {} |", ask.nsid, if find_route(&ask.nsid).is_some() { "" } else { " (not ours)" }, if with.is_empty() { with } else { format!("`{with}`") }, needs)));
    }
    let token = allowed(&probe, ALL);
    for route in ROUTES.iter().filter(|route| !known.iter().any(|one| one.0.nsid == route.nsid)) {
        rows.push((route.nsid.to_string(), format!("| {} | | {} |", route.nsid, without_a_session(&probe, route, &token))));
    }
    rows.sort();
    let mut table = "# What an app needs for each method\n\nWritten by the test `what_each_method_needs`, which asks the server with each token, until it isn't told any more that a permission is missing. It fails if this file says\nsomething else. AppView, moderation and reports are view.zz, mods.zz and reports.zz there.\n\n| Method | asked with | an app needs, beside `atproto` |\n|---|---|---|\n".to_string();
    for (_, row) in rows {
        table += &row;
        table.push('\n');
    }
    if let Some(file) = std::env::var_os("METHODS_TABLE") {
        std::fs::write(file, &table).unwrap();
    }
    assert!(table == include_str!("../../vectors/methods.md"), "vectors/methods.md isn't what the server does (METHODS_TABLE=FILE writes it):\n{table}");
}

/// The DID in a body, or a text that isn't there.
fn did_in(body: &str) -> String {
    body.find("did:plc:").map_or("\u{0}".into(), |at| body[at..].chars().take(32).collect())
}

/// What a method that takes no session does with an app's token: it doesn't look at it, or refuses it like any other.
fn without_a_session(world: &World, route: &Route, token: &str) -> String {
    // Parameters come before the token, so a GET that lacks one never gets as far as that.
    let query = match route.nsid {
        "com.atproto.admin.getAccountInfo" => "did=did:web:a.zz",
        "com.atproto.admin.getAccountInfos" => "dids=did:web:a.zz",
        "com.atproto.space.listWriters" => "space=at:space/did:web:a.zz/com.example.forum/main",
        _ => "",
    };
    let ask = if route.verb == server::Verb::Get { Ask::get(route.nsid, query) } else { Ask::poke(route.nsid) };
    let (with, without) = (go(world, &ask, token), world.ask(&ask));
    if matches!(route.auth, server::Auth::Admin | server::Auth::Moderator | server::Auth::Credential | server::Auth::Server) {
        assert_eq!(with.status, 401, "{}: {}", route.nsid, with.text());
    }
    if (with.status, with.text()) == (without.status, without.text()) {
        return if with.status == 401 { "**no app**: 401 as for nobody".into() } else { "takes no session, and doesn't look at the token".into() };
    }
    assert_eq!(with.status, 401, "{}: {} and {}", route.nsid, with.text(), without.text());
    format!("**no app**: 401 {}", with.at("message"))
}

/// So whoever adds a method that takes a session finds that an app doesn't get in, and has to say in `all` if one is to.
#[test]
fn a_method_that_nobody_thought_of_takes_no_app() {
    let world = world();
    let token = allowed(&world, ALL);
    let known: Vec<String> = all("did:web:a.zz").into_iter().map(|one| one.0.nsid).collect();
    let others: Vec<&Route> = ROUTES.iter().filter(|route| !known.iter().any(|name| name == route.nsid)).collect();
    for route in &others {
        without_a_session(&world, route, &token);
    }
    assert_eq!(others.len() + known.iter().filter(|name| find_route(name).is_some()).count(), ROUTES.len());
    let is_other = |name: &str| others.iter().any(|route| route.nsid == name);
    assert!(is_other("com.atproto.server.deleteAccount") && is_other("com.atproto.server.createSession"));
}

/// The last thing that stands between a handler with a mistake and an app.
#[test]
fn a_handler_that_forgets_to_ask_gives_nothing() {
    static ROUTE: OnceLock<Route> = OnceLock::new();
    // For this name the handler is to ask, and this handler doesn't, as its own lets any app in.
    let named = find_route("com.atproto.repo.createRecord").unwrap();
    let forgetful = find_route("com.atproto.repo.listMissingBlobs").unwrap();
    let route = ROUTE.get_or_init(|| Route { nsid: named.nsid, kind: Kind::Method, verb: forgetful.verb, auth: forgetful.auth, body: forgetful.body, limit: forgetful.limit, floor_ms: 0, is_secret: false, is_loose: false, handler: forgetful.handler });
    let world = world();
    let ask = Ask::get(named.nsid, "");
    let reply = world.finish(&mut by(&world, &ask, &allowed(&world, ALL)).job_of(route), Reads::Cached);
    reply.is(500, "InternalServerError", "Internal Server Error");
    assert!(reply.headers.get("dpop-nonce").is_some());
    // For somebody with a session there was nothing to forget.
    world.finish(&mut ask.bearer(&own(&world)).job_of(route), Reads::Cached).ok();
}

// ---- The token and its proof

/// Whose key it is decides, and nothing about the token but its row.
#[test]
fn another_keys_proof() {
    let world = world();
    let token = allowed(&world, "atproto");
    let (ask, nonce) = (get_session(), nonce(&world));
    let by_other = proof(&Client::new(1), "GET", &url(&ask), &nonce, &token);
    let reply = world.ask(&ask.clone().header("Authorization", &format!("DPoP {token}")).header("DPoP", &by_other));
    reply.is(401, "invalid_token", "Invalid DPoP key binding");
    assert_eq!(reply.headers.get("www-authenticate"), Some("DPoP algs=\"ES256\", error=\"invalid_token\", error_description=\"Invalid DPoP key binding\""));
    // Nor is it remembered, or whoever has only a token could fill the table for nothing.
    world.ask(&ask.clone().header("Authorization", &format!("DPoP {token}")).header("DPoP", &by_other)).is(401, "invalid_token", "Invalid DPoP key binding");
    go(&world, &ask, &token).ok();
}

/// Whoever has the token alone can't leave out that there should be a proof.
#[test]
fn as_a_bearer_token() {
    let world = world();
    let token = allowed(&world, ALL);
    let ask = get_session();
    world.ask(&ask.clone().bearer(&token)).is(400, "InvalidToken", "Token could not be verified");
    // Nor does a proof make one of a session's tokens.
    let own = own(&world);
    let reply = world.ask(&by(&world, &ask, &own));
    reply.is(401, "invalid_token", "missing required \"iss\" claim");
}

#[test]
fn a_proof_is_for_one_request() {
    let world = world();
    let token = allowed(&world, ALL);
    let other = allowed(&world, ALL);
    let (ask, nonce, key) = (get_session(), nonce(&world), Client::new(0));
    let here = url(&ask);
    let send = |proofs: &[&str]| {
        let ask = ask.clone().header("Authorization", &format!("DPoP {token}"));
        world.ask(&proofs.iter().fold(ask, |ask, proof| ask.header("DPoP", proof)))
    };
    let right = proof(&key, "GET", &here, &nonce, &token);
    let head = |name: &str, why: &str| format!("DPoP algs=\"ES256\", error=\"{name}\"{why}");
    for (proofs, name, why) in [
        (vec![], "invalid_dpop_proof", "DPoP proof required"),
        (vec![""], "invalid_dpop_proof", "DPoP header cannot be empty"),
        (vec![right.as_str(), right.as_str()], "invalid_dpop_proof", "DPoP header must contain a single proof"),
        (vec![&proof(&key, "POST", &here, &nonce, &token)], "invalid_dpop_proof", "DPoP \"htm\" mismatch"),
        (vec![&proof(&key, "GET", "https://pds.test/xrpc/com.atproto.server.checkAccountStatus", &nonce, &token)], "invalid_dpop_proof", "DPoP \"htu\" mismatch"),
        (vec![&proof(&key, "GET", "https://other.test/xrpc/com.atproto.server.getSession", &nonce, &token)], "invalid_dpop_proof", "DPoP \"htu\" mismatch"),
        (vec![&proof(&key, "GET", &here, &nonce, &other)], "invalid_dpop_proof", "DPoP \"ath\" mismatch"),
        (vec![&proof(&key, "GET", &here, "", &token)], "use_dpop_nonce", NO_NONCE),
        (vec![&proof(&key, "GET", &here, "x", &token)], "use_dpop_nonce", "DPoP \"nonce\" mismatch"),
    ] {
        let reply = send(&proofs);
        reply.is(401, name, why);
        let why = if why.contains('"') { String::new() } else { format!(", error_description=\"{why}\"") };
        assert_eq!(reply.headers.get("www-authenticate"), Some(head(name, &why).as_str()));
    }
    // None of these has used it up.
    send(&[&right]).ok();
    send(&[&right]).is(401, "invalid_dpop_proof", "DPoP proof replayed");
    // Where the request goes to is told without the query, whichever way an app writes it.
    let listed = Ask::get("com.atproto.sync.listBlobs", &format!("did={}", did_of(&world, "alice")));
    for ending in ["", "?did=x"] {
        let proof = proof(&key, "GET", &format!("{}{ending}", url(&listed)), &nonce, &token);
        world.ask(&listed.clone().header("Authorization", &format!("dpop {token}")).header("DPoP", &proof)).ok();
    }
}

/// A job may run many times, and the proof counts once for all of them.
#[test]
fn a_request_that_takes_several_runs() {
    let world = world();
    let token = allowed(&world, ALL);
    let ask = by(&world, &Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"hello"), &token);
    let mut job = ask.job();
    assert!(matches!(job.run(&world.server, Reads::Cached), Step::Keep));
    assert!(job.keep(&world.server));
    world.finish(&mut job, Reads::Cached).ok();
    world.ask(&ask).is(401, "invalid_dpop_proof", "DPoP proof replayed");
}

/// Whether it goes well or not. Pages elsewhere have to be let see it.
#[test]
fn every_answer_has_a_nonce_for_the_next_proof() {
    let world = world();
    let token = allowed(&world, "atproto transition:generic");
    let good = nonce(&world);
    let has = |reply: &Reply| {
        let next = reply.headers.get("dpop-nonce").expect("no nonce").to_string();
        let shown: Vec<&[u8]> = (0..reply.headers.len()).map(|i| reply.headers.at(i)).filter(|(name, _)| name.eq_ignore_ascii_case(b"access-control-expose-headers")).map(|(_, value)| value).collect();
        assert!(shown.contains(&b"DPoP-Nonce".as_slice()));
        assert!(reply.headers.get("cache-control").unwrap().starts_with("private"));
        next
    };
    let ask = get_session();
    let first = has(&world.ask(&ask.clone().header("Authorization", &format!("DPoP {token}"))));
    assert_eq!(first, good);
    has(&world.ask(&ask.clone().header("Authorization", "DPoP x")));
    has(&go(&world, &ask, &token).ok());
    has(&go(&world, &Ask::get("com.atproto.server.listAppPasswords", ""), &token));
    let note = format!(r#"{{"repo":"{}","collection":"{NOTE}","record":{{}}}}"#, did_of(&world, "alice"));
    has(&go(&world, &Ask::post("com.atproto.repo.createRecord", &note), &token).ok());
    has(&go(&world, &Ask::get("com.atproto.sync.getRepo", &format!("did={}", did_of(&world, "alice"))), &token).ok());
    // Another server's answer, too.
    let mut job = by(&world, &Ask::get("app.bsky.graph.getFollows", "actor=a.zz"), &token).job();
    assert!(matches!(job.run(&world.server, Reads::Cached), Step::Pass(_)));
    has(&reply(job.passed(http::Response::text(200, "theirs"))));
    // Nobody else needs one.
    assert_eq!(world.ask(&ask.bearer(&own(&world))).ok().headers.get("dpop-nonce"), None);
}

/// The way of a stranger's token through the parts that cost something.
#[test]
fn a_token_that_we_did_not_make() {
    let world = world();
    let token = allowed(&world, ALL);
    let ask = get_session();
    let sent = by(&world, &ask, &token);
    let parts: Vec<&str> = token.split('.').collect();
    for (name, forged, why) in [
        ("another end", format!("{}.{}.{}", parts[0], parts[1], base64url_encode(&[7; 32])), "signature verification failed"),
        ("other claims", format!("{}.{}.{}", parts[0], base64url_encode(b"{}"), parts[2]), "signature verification failed"),
        ("no signature", format!("{}.{}.", parts[0], parts[1]), "signature verification failed"),
        ("a refresh token", format!("ref-{}", "0".repeat(64)), "Malformed token"),
        ("nothing", "x".into(), "Malformed token"),
    ] {
        let mut ask = sent.clone();
        ask.headers[0].1 = format!("DPoP {forged}");
        let reply = world.ask(&ask);
        assert_eq!((reply.status, reply.at("message").as_str()), (401, why), "{name}");
    }
    // The proof is as good as before, so nobody looked at it.
    world.ask(&sent).ok();
}

// ---- What ends a token

#[test]
fn the_token_before_the_last_refresh() {
    let world = world();
    let first = exchange(&world, &login_with(&world, APP, "alice", "atproto", &new_verifier())).ok();
    let (ask, old) = (get_session(), first.at("access_token"));
    go(&world, &ask, &old).ok();
    let next = refresh(&world, &first.at("refresh_token")).ok();
    go(&world, &ask, &old).is(401, "invalid_token", "Invalid token");
    go(&world, &ask, &next.at("access_token")).ok();
    revoke(&world, &next.at("refresh_token")).ok();
    go(&world, &ask, &next.at("access_token")).is(401, "invalid_token", "Invalid token");
}

/// The second at which it ends belongs to nobody. `alter` writes a token with other times, as our own server would sign it.
#[test]
fn how_long_a_token_lasts() {
    let world = world();
    let token = allowed(&world, "atproto");
    let ends_in = |ms: i64| with_end(&token, now_ms() as i64 + ms).0;
    let ask = get_session();
    go(&world, &ask, &ends_in(5000)).ok();
    for late in [0, -1000, -3_600_000] {
        go(&world, &ask, &ends_in(late)).is(401, "invalid_token", "\"exp\" claim timestamp check failed");
    }
}

/// The same token, but good until then, in whole seconds, and when that is.
pub fn with_end(token: &str, end: i64) -> (String, u64) {
    let key = hash::HmacKey::new(&hash::hmac_sha256(b"a secret of the tests", b"oauth access"));
    let mut read = oauth::Access::read(token, &key).unwrap();
    read.ends = (end / 1000 * 1000) as u64;
    (read.text("https://pds.test", "did:web:pds.test", &key), read.ends)
}

/// It is good for what began while it was. Otherwise an app would have to know how long we take.
#[test]
fn a_request_that_outlives_its_token() {
    let world = world();
    let (token, end) = with_end(&allowed(&world, ALL), now_ms() as i64 + 1800);
    let ask = Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"hello");
    let mut job = by(&world, &ask, &token).job();
    assert!(matches!(job.run(&world.server, Reads::Wait), Step::Keep) && job.keep(&world.server));
    while now_ms() < end {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    world.finish(&mut job, Reads::Wait).ok();
    go(&world, &ask, &token).is(401, "invalid_token", "\"exp\" claim timestamp check failed");
}

/// Fourteen days after it began, though each refresh gave it another hour. The row says so, and not only the token.
#[test]
fn a_grant_that_is_over_ends_its_token() {
    let world = world();
    let token = allowed(&world, "atproto");
    let (number, day) = (number_of(&world, "alice"), 24 * 60 * 60 * 1000);
    let (key, grant) = grants(&world).remove(0);
    let ask = get_session();
    put(&world, number, vec![(key.clone().into(), Some(Grant { created: now_ms() - 14 * day + 5000, ..grant.clone() }.write()))]);
    go(&world, &ask, &token).ok();
    put(&world, number, vec![(key.into(), Some(Grant { created: now_ms() - 14 * day, ..grant }.write()))]);
    go(&world, &ask, &token).is(401, "invalid_token", "Invalid token");
}

/// What gets everybody out of an account.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum End {
    /// By a code from a mail.
    Password,
    Takedown,
    /// Once more, after the takedown is over.
    Release,
    Deletion,
    /// Another account has the DID now.
    Successor,
}

/// All that apps have is no good from then on: the tokens of the first day, those of the last refresh, and a code that is still waiting. It isn't that
/// they run out some time later: no time goes by here.
#[test]
fn what_ends_all_apps() {
    for end in [End::Password, End::Takedown, End::Release, End::Deletion, End::Successor] {
        let world = chat_world();
        let (did, number) = (did_of(&world, "alice"), number_of(&world, "alice"));
        let app = format!("http://localhost?{}", form(&[("scope", ALL)]));
        let login = || login_with(&world, &app, "alice", ALL, &new_verifier());
        let first = exchange(&world, &login()).ok();
        let last = refresh_as(&world, &app, &exchange(&world, &login()).ok().at("refresh_token")).ok();
        let waiting = login();
        let nothing_yet = go(&world, &get_session(), &first.at("access_token")).ok();
        go(&world, &get_session(), &last.at("access_token")).ok();
        assert_eq!((nothing_yet.at("did"), grants(&world).len()), (did.clone(), 2));

        put_an_end(&world, &did, end);
        asked(&world);
        let (left, events) = (left_of(&world, number), world.events().len());
        for token in [first.at("access_token"), last.at("access_token")] {
            // Also at those that no app gets into: a token that is no good is never told what a good one may do.
            for (ask, _) in all(&did) {
                refused(&world, &by(&world, &ask, &token)).is(401, "invalid_token", "Invalid token");
            }
        }
        for token in [first.at("refresh_token"), last.at("refresh_token")] {
            refresh_as(&world, &app, &token).is_refused(400, "invalid_grant", "Invalid refresh token");
        }
        exchange(&world, &waiting).is_refused(400, "invalid_grant", "Invalid code");
        assert_eq!((left_of(&world, number), world.events().len()), (left, events), "{end:?}");

        // Whoever has the account now lets in an app as before, and that wakes up none of the others.
        let password = match end {
            End::Password => "alice-next",
            End::Release => "alice-pass",
            End::Takedown | End::Deletion | End::Successor => continue,
        };
        let uri = request_uri(&world, &app, ALL, &new_verifier());
        code_in(&allow_as(&world, &app, &uri, "alice.pds.test", password));
        refused(&world, &by(&world, &get_session(), &last.at("access_token"))).is(401, "invalid_token", "Invalid token");
    }
}

/// All rows of an account, which may be gone.
fn left_of(world: &World, number: u32) -> Vec<(String, Vec<u8>)> {
    if world.server.store.view(number, Reads::Wait).is_some() { rows(world, number, "") } else { Vec::new() }
}

pub fn put_an_end(world: &World, did: &str, end: End) {
    let done = |ask: &Ask| walk(world, ask, |_, _| Act::Go).reply.ok();
    let order = |applied: bool| {
        let body = format!(r#"{{"subject":{{"$type":"com.atproto.admin.defs#repoRef","did":"{did}"}},"takedown":{{"applied":{applied}}}}}"#);
        done(&Ask::post("com.atproto.admin.updateSubjectStatus", &body).admin());
    };
    match end {
        End::Password => {
            done(&Ask::post("com.atproto.server.requestPasswordReset", r#"{"email":"alice@example.com"}"#));
            let code = crate::accounts::mails::mailed(world, "password reset");
            done(&Ask::post("com.atproto.server.resetPassword", &format!(r#"{{"token":"{code}","password":"alice-next"}}"#)));
        }
        End::Takedown => order(true),
        End::Release => {
            order(true);
            order(false);
        }
        End::Deletion | End::Successor => {
            let number = number_of(world, "alice");
            let account = row(world, number, b"a/").unwrap();
            done(&Ask::poke("com.atproto.server.requestAccountDelete").bearer(&own(world)));
            let code = crate::accounts::mails::mailed(world, "account deletion");
            done(&Ask::post("com.atproto.server.deleteAccount", &format!(r#"{{"did":"{did}","password":"alice-pass","token":"{code}"}}"#)));
            assert_eq!(left_of(world, number), []);
            if end == End::Successor {
                let next = number + 1;
                let (accounts, meta) = (vec![(next, did.to_string())], vec![(next, b"a/".to_vec(), Some(account))]);
                let batch = Batch { expect: Vec::new(), accounts, commits: Vec::new(), meta, deletions: Vec::new(), events: Vec::new() };
                assert!(world.server.store.submit(batch).is_ok());
                assert_eq!(world.server.store.account(did), Some(next));
            }
        }
    }
}

/// The look at the token comes before the work, and whoever puts an app out may do so in between. So every batch counts only as long as the app has its access. Each
/// method that writes for apps at all is tried, and says so by what it does without that.
#[test]
fn nothing_is_written_once_an_app_is_out() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Meanwhile {
        /// The account's row is written, but the app keeps what it has.
        Nothing,
        /// A new password, or a takedown
        Epoch,
        Revoked,
        /// The app has another token by now. This one was good when the request came.
        Refreshed,
    }
    let methods = all("did:web:a.zz").len();
    let mut writes = Vec::new();
    for at in 0..methods {
        for what in [Meanwhile::Nothing, Meanwhile::Epoch, Meanwhile::Revoked, Meanwhile::Refreshed] {
            let world = chat_world();
            let (did, number) = (did_of(&world, "alice"), number_of(&world, "alice"));
            let (ask, needs) = all(&did).swap_remove(at);
            if matches!(needs, Needs::No(_)) {
                break;
            }
            let ask = by(&world, &ask, &allowed(&world, ALL));
            let (key, grant) = grants(&world).remove(0);
            let mut account = server::Account::read(&row(&world, number, b"a/").unwrap()).unwrap();
            account.epoch += (what == Meanwhile::Epoch) as u64;
            let mut meta = vec![(number, b"a/".to_vec(), Some(account.write()))];
            match what {
                Meanwhile::Nothing | Meanwhile::Epoch => {}
                Meanwhile::Revoked => meta = vec![(number, key.into_bytes(), None)],
                Meanwhile::Refreshed => meta = vec![(number, key.into_bytes(), Some(Grant { part: [7; 8], count: 1, ..grant }.write()))],
            }
            let everything = move |server: &server::Server| {
                let of = |owner: u32| server.store.view(owner, Reads::Wait).unwrap().scan_meta(b"", None, 100_000).unwrap();
                // One of them only tells others to look again.
                let events = server.store.events_after(store::Position(0), usize::MAX, Reads::Wait).unwrap().events.len();
                (of(0), of(number), server.store.view(number, Reads::Wait).unwrap().head().unwrap().commit, events)
            };
            let after = Arc::new(Mutex::new(None));
            let (server, seen) = (world.server.clone(), after.clone());
            world.server.store.standin_meanwhile(Box::new(move || {
                let batch = Batch { expect: Vec::new(), accounts: Vec::new(), commits: Vec::new(), meta, deletions: Vec::new(), events: Vec::new() };
                assert!(server.store.submit(batch).is_ok());
                *seen.lock().unwrap() = Some(everything(&server));
            }));
            // What goes on to another server isn't written here.
            let Err(reply) = world.pass(&ask) else { break };
            let Some(after) = after.lock().unwrap().take() else {
                assert!(what == Meanwhile::Nothing, "{} {what:?}: {}", ask.nsid, reply.text());
                break;
            };
            let is_same = everything(&world.server) == after;
            if matches!(what, Meanwhile::Nothing | Meanwhile::Refreshed) {
                assert!(reply.status == 200 && !is_same, "{} {what:?}: {}", ask.nsid, reply.text());
                if what == Meanwhile::Nothing {
                    writes.push(ask.nsid.clone());
                }
            } else {
                reply.is(401, "invalid_token", "Invalid token");
                assert!(is_same, "{} {what:?}", ask.nsid);
            }
        }
    }
    // The others have nothing to write here, such as a record to delete. What they write goes the same way.
    let names = [
        "identity.requestPlcOperationSignature", "identity.refreshIdentity", "identity.updateHandle", "memberspace.putMembers", "repo.applyWrites", "repo.createRecord", "repo.putRecord", "repo.uploadBlob", "server.deactivateAccount", "server.requestEmailConfirmation",
        "space.applyWrites", "space.clearRecords", "space.createRecord", "space.createSpace", "space.deleteRecord", "space.deleteSpace", "space.importRepo", "space.importSpaceMeta",
        "space.putRecord", "space.removeWriter", "space.updateSpace",
    ];
    writes.retain(|name| name != "at.hailey.cocoon.createAgent");
    assert_eq!((writes.remove(0).as_str(), writes), ("app.bsky.actor.putPreferences", names.map(|name| format!("com.atproto.{name}")).to_vec()));
}

/// A service that an app gives a token for this server, to upload something for the person, say, gets in for no longer than the app itself, whatever time the token names.
#[test]
fn a_service_token_ends_with_its_app() {
    const UPLOAD: &str = "com.atproto.repo.uploadBlob";
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Then {
        Nothing,
        Refreshed,
        Revoked,
        Over,
        Epoch,
        /// The same right before the blob is written
        RevokedMeanwhile,
    }
    let upload = |token: &str| Ask::upload(UPLOAD, "text/plain", b"hello").bearer(token);
    let query = |aud: &str| Ask::get(SERVICE_AUTH, &format!("aud={aud}&lxm={UPLOAD}&exp={}", now_ms() / 1000 + 3000));
    for then in [Then::Nothing, Then::Refreshed, Then::Revoked, Then::Over, Then::Epoch, Then::RevokedMeanwhile] {
        let world = world();
        let alice = session(&world, &sign_in("alice.pds.test", "alice-pass", "")).ok();
        let (number, app) = (number_of(&world, "alice"), allowed(&world, &format!("atproto rpc:{UPLOAD}?aud=*")));
        // The app itself may not even upload.
        go(&world, &Ask::upload(UPLOAD, "text/plain", b"hello"), &app).is(403, "ScopeMissingError", "Missing required scope \"blob:text/plain\"");
        let token = go(&world, &query("did:web:pds.test"), &app).ok().at("token");
        let (key, grant) = grants(&world).remove(0);
        assert!(matches!(claims(&world, &alice, &token).get("grant"), Some(Json::Text(id)) if *id == key[4..]));
        // To others it says nothing of that, and a session's own says nothing to us.
        for (ask, app) in [(query("did:web:view.zz"), Some(&app)), (query("did:web:pds.test#atproto_pds"), Some(&app)), (query("did:web:pds.test"), None)] {
            let reply = match app {
                Some(app) => go(&world, &ask, app),
                None => world.ask(&ask.bearer(&own(&world))),
            };
            assert!(claims(&world, &alice, &reply.ok().at("token")).get("grant").is_none());
        }
        world.ask(&upload(&token)).ok();

        let key = key.into_bytes();
        let row = match then {
            Then::Nothing => Some(grant.write()),
            Then::Refreshed => Some(Grant { part: [7; 8], count: 1, ..grant }.write()),
            Then::Over => Some(Grant { created: now_ms() - 14 * 24 * 60 * 60 * 1000, ..grant }.write()),
            Then::Revoked | Then::RevokedMeanwhile => None,
            Then::Epoch => {
                change(&world, &alice.at("did"), |account| account.epoch += 1);
                Some(grant.write())
            }
        };
        let write = move |server: &Server| {
            let batch = Batch { expect: Vec::new(), accounts: Vec::new(), commits: Vec::new(), meta: vec![(number, key, row)], deletions: Vec::new(), events: Vec::new() };
            assert!(server.store.submit(batch).is_ok());
        };
        if then == Then::RevokedMeanwhile {
            let server = world.server.clone();
            world.server.store.standin_meanwhile(Box::new(move || write(&server)));
        } else {
            write(&world.server);
        }
        let blobs = || rows(&world, number, "f/").len();
        assert_eq!(blobs(), 1);
        let reply = world.ask(&Ask::upload(UPLOAD, "text/plain", b"more").bearer(&token));
        if matches!(then, Then::Nothing | Then::Refreshed) {
            assert_eq!((reply.ok().status, blobs()), (200, 2));
        } else {
            crate::accounts::sessions::is_revoked(&reply);
            assert_eq!(blobs(), 1, "{then:?}");
        }
    }
}

/// The moderation service may have its account here, and an app that it lets in is no moderator for that. What else takes that service's word here shows what nobody else may see.
#[test]
fn an_app_is_no_moderator() {
    const PREFS: &str = "app.bsky.actor.getPreferences";
    let mut world = world();
    account(&world, "bob");
    Arc::get_mut(&mut world.server).unwrap().config.moderation = Some(crate::world::service(&did_of(&world, "alice")));
    publish(&world, "did:web:pds.test", &entry("#atproto_pds", "https://pds.test"));
    let app = allowed(&world, &format!("{ALL} rpc:{PREFS}?aud=*"));
    let bob = did_of(&world, "bob");
    for method in ["app.bsky.actor.getPreferences", "APP.bsky.Actor.getPreferences", "com.atproto.admin.getSubjectStatus"] {
        let message = format!("insufficient access to request a service auth token for the following method: {method}");
        go(&world, &Ask::get(SERVICE_AUTH, &format!("aud=did:web:pds.test&lxm={method}")), &app).is(400, "InvalidRequest", &message);
    }
    // An AppView may have it for whoever is signed in.
    go(&world, &Ask::get(SERVICE_AUTH, &format!("aud=did:web:view.zz&lxm={PREFS}")), &app).ok();
    // Itself it reads what its own account has, whoever's it asks for.
    let birth = r#"{"$type":"app.bsky.actor.defs#personalDetailsPref","birthDate":"1990-03-04T00:00:00.000Z"}"#;
    let bobs = session(&world, &sign_in("bob.pds.test", "bob-pass", "")).ok();
    world.ask(&Ask::post("app.bsky.actor.putPreferences", &format!(r#"{{"preferences":[{birth}]}}"#)).bearer(&bobs.at("accessJwt"))).ok();
    let seen = go(&world, &Ask::get(PREFS, &format!("did={bob}")), &app).ok();
    assert_eq!(seen.text(), r#"{"preferences":[]}"#);
    let to_us = Ask::get(PREFS, &format!("did={bob}")).header("Atproto-Proxy", "did:web:pds.test#atproto_pds");
    let Err(refused) = world.pass(&by(&world, &to_us, &app)) else { panic!("it goes to ourselves, as a moderator") };
    refused.is(400, "InvalidToken", "Bad token method");
    assert!(world.pass(&to_us.bearer(&own(&world))).is_ok());
    // The service itself is one, with its own password.
    let token = world.ask(&Ask::get(SERVICE_AUTH, &format!("aud=did:web:pds.test&lxm={PREFS}")).bearer(&own(&world))).ok().at("token");
    let seen = world.ask(&Ask::get(PREFS, &format!("did={bob}")).bearer(&token)).ok();
    assert!(seen.text().contains("1990-03-04"), "{}", seen.text());
}

/// A repository's file may take hours to come, and an account has one at a time. If the app that sends it is out, nobody waits for the rest, also if nothing comes any more.
#[test]
fn a_file_ends_with_its_app() {
    let world = world();
    let alice = number_of(&world, "alice");
    for has_new_password in [false, true] {
        let token = allowed(&world, "atproto account:repo?action=manage");
        let id = grants(&world).pop().unwrap().0;
        let ask = Ask::upload("com.atproto.repo.importRepo", "application/vnd.ipld.car", b"").header("Content-Length", "1000000");
        let mut job = large::job_for(&by(&world, &ask, &token), Incoming::standin_stalls(&[b'x'; 1000]));
        assert!(matches!(job.run(&world.server, Reads::Cached), Step::Receive));
        let (says, said) = std::sync::mpsc::channel();
        let server = world.server.clone();
        std::thread::spawn(move || {
            let fault = job.receive(&server).err().unwrap();
            says.send((job, fault)).unwrap();
        });
        // It has looked once by then.
        assert!(said.recv_timeout(Duration::from_millis(2500)).is_err());
        if has_new_password {
            change(&world, &did_of(&world, "alice"), |account| account.epoch += 1);
        } else {
            put(&world, alice, vec![(id.into_bytes(), None)]);
        }
        let (mut job, fault) = said.recv_timeout(Duration::from_secs(10)).expect("it still waits");
        let Step::Answer(response) = job.give_up(&world.server, fault) else { panic!("it wants something else") };
        let reply = reply(response);
        reply.is(401, "invalid_token", "Invalid token");
        assert!(reply.headers.get("www-authenticate").is_some_and(|text| text.starts_with("DPoP")));
        drop(job);
        large::nothing_is_left(&world);
    }
}

/// The account's sessions and its apps share eight places among the requests to other servers, so an app doesn't take a stranger's.
#[test]
fn an_app_takes_the_places_of_its_account() {
    let world = world();
    let app = allowed(&world, ALL);
    let holder = |ask: &Ask| {
        let mut job = ask.job();
        let _ = job.run(&world.server, Reads::Wait);
        job.holder().map(|holder| holder.to_string())
    };
    let ask = Ask::get("app.bsky.graph.getFollows", "actor=a.zz");
    assert_eq!([holder(&by(&world, &ask, &app)), holder(&ask.bearer(&own(&world)))], [(); 2].map(|_| Some(did_of(&world, "alice"))));
}

/// One that names an app is for this server alone to read, and it takes no other for it.
#[test]
fn what_a_service_token_says_of_its_app() {
    let world = world();
    let alice = session(&world, &sign_in("alice.pds.test", "alice-pass", "")).ok();
    allowed(&world, "atproto");
    let id = grants(&world).remove(0).0[4..].to_string();
    let signer = crate::accounts::service::key(&world, &alice);
    let upload = |world: &World, grant: &str| {
        let now = now_ms() / 1000;
        let text = format!(r#"{{"iss":"{}","aud":"did:web:pds.test","exp":{},"iat":{now},"lxm":"com.atproto.repo.uploadBlob","jti":"x"{grant}}}"#, alice.at("did"), now + 60);
        let Ok(claims) = json::parse(text.as_bytes(), &cbor::Limits::RECORD) else { unreachable!() };
        world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"hello").bearer(&token::sign_service(&signer, &claims)))
    };
    upload(&world, "").ok();
    upload(&world, &format!(r#","grant":"{id}""#)).ok();
    for other in ["7", "null", "[]", "\"\"", "\"zz\"", &format!("\"{}\"", &id[2..]), &format!("\"{id}00\"")] {
        upload(&world, &format!(r#","grant":{other}"#)).is(401, "BadJwt", "poorly formatted jwt");
    }
    crate::accounts::sessions::is_revoked(&upload(&world, r#","grant":"0102030405060708""#));
    // Without the setting no app has anything.
    let mut world = world;
    Arc::get_mut(&mut world.server).unwrap().config.has_oauth = false;
    crate::accounts::sessions::is_revoked(&upload(&world, &format!(r#","grant":"{id}""#)));
    upload(&world, "").ok();
}

/// From now on this app changes the account before each batch that comes, as often as the store lets it. `seen` gets how each time ended.
fn storm(world: &World, token: String, seen: Arc<Mutex<Vec<u16>>>) {
    let nonce = nonce(world);
    fn next(server: Arc<Server>, nonce: String, token: String, seen: Arc<Mutex<Vec<u16>>>) {
        let store = server.clone();
        store.store.standin_meanwhile(Box::new(move || {
            let count = seen.lock().unwrap().len();
            assert!(count < 100, "without an end");
            // The same once more would change nothing.
            let ask = Ask::post("com.atproto.server.deactivateAccount", &format!(r#"{{"deleteAfter":"2030-01-01T00:00:{:02}.000Z"}}"#, count % 60));
            let (Step::Commit(_, response) | Step::Answer(response)) = alone(&server, &mut by_with(&nonce, &ask, &token).job()) else { panic!("it needs something") };
            seen.lock().unwrap().push(response.status);
            next(server, nonce, token, seen);
        }));
    }
    next(world.server.clone(), nonce, token, seen);
}

/// Whoever stole an app's token, or the app itself, may change the account so fast that whoever wants to put it out always comes too late. Then apps wait, as sessions do.
#[test]
fn an_app_that_changes_the_account_all_the_time() {
    let world = world();
    let did = did_of(&world, "alice");
    let token = allowed(&world, ALL);
    let order = Ask::post("com.atproto.admin.updateSubjectStatus", &format!(r#"{{"subject":{{"$type":"com.atproto.admin.defs#repoRef","did":"{did}"}},"takedown":{{"applied":true}}}}"#)).admin();
    let sign_in = Ask::post("com.atproto.server.createSession", r#"{"identifier":"alice.pds.test","password":"alice-pass"}"#);
    for ask in [&sign_in, &order] {
        let seen = Arc::new(Mutex::new(Vec::new()));
        storm(&world, token.clone(), seen.clone());
        walk(&world, ask, |_, _| Act::Go).reply.ok();
        world.server.store.standin_meanwhile(Box::new(|| ()));
        // Four times the app is first, and then it waits.
        assert_eq!(*seen.lock().unwrap(), [200, 200, 200, 200, 503], "{}", ask.nsid);
        assert_eq!(world.server.holds.count(), 0);
    }
    go(&world, &get_session(), &token).is(401, "invalid_token", "Invalid token");
}

/// One that is off for a while still has its apps.
#[test]
fn an_account_that_is_off_keeps_its_apps() {
    let world = world();
    let token = allowed(&world, ALL);
    go(&world, &Ask::post("com.atproto.server.deactivateAccount", "{}"), &token).ok();
    assert_eq!(go(&world, &get_session(), &token).ok().at("status"), "deactivated");
}

/// A person who is taken down can still report something, and ask to be let go. That isn't for their apps, even if one is left that shouldn't be.
#[test]
fn an_app_of_somebody_who_is_taken_down() {
    let world = world();
    let token = allowed(&world, ALL);
    change(&world, &did_of(&world, "alice"), |account| account.takedown = Some("x".into()));
    let report = r#"{"reasonType":"com.atproto.moderation.defs#reasonAppeal","subject":{"$type":"com.atproto.admin.defs#repoRef","did":"did:web:a.zz"}}"#;
    let ask = by(&world, &Ask::post("com.atproto.moderation.createReport", report), &token);
    refused(&world, &ask).is(401, "AccountTakedown", "Account has been taken down");
}

/// Only what the person saw counts. What the app says of itself later is for the next time that it asks.
#[test]
fn more_scopes_in_the_metadata_add_none() {
    let world = world();
    let token = exchange(&world, &login_with(&world, APP, "alice", "atproto", &new_verifier())).ok().at("access_token");
    let more = papers(APP).replace("atproto transition:generic", &format!("{ALL} repo:*"));
    world.net.lock().unwrap().pages.insert(APP.into(), Ok((200, more)));
    let note = Ask::post("com.atproto.repo.createRecord", &format!(r#"{{"repo":"{}","collection":"{NOTE}","record":{{}}}}"#, did_of(&world, "alice")));
    go(&world, &note, &token).is(403, "ScopeMissingError", "Missing required scope \"repo:com.example.note?action=create\"");
    assert!(!go(&world, &get_session(), &token).ok().has("email"));
}

#[test]
fn without_the_setting_no_token_is_good() {
    let world = world();
    let token = allowed(&world, ALL);
    let ask = by(&world, &get_session(), &token);
    let off = World::new();
    let reply = off.ask(&ask);
    reply.is(401, "invalid_token", "signature verification failed");
    assert_eq!(reply.headers.get("dpop-nonce"), None);
}

// ---- What an app may do

/// Each kind of write in each collection, whichever method it comes by, and nothing of a commit if one of its writes may not be.
#[test]
fn an_app_writes_what_it_may() {
    let world = world();
    let did = did_of(&world, "alice");
    let token = allowed(&world, "atproto repo:com.example.note?action=create&action=delete repo:com.example.list?action=update");
    let missing = |collection: &str, action: &str| format!("Missing required scope \"repo:{collection}?action={action}\"");
    let of = write;
    let count = || world.events().len();
    let before = count();
    for (items, collection, action) in [
        (vec![of("update", NOTE)], NOTE, "update"),
        (vec![of("create", "com.example.list")], "com.example.list", "create"),
        (vec![of("create", NOTE), of("delete", "com.example.list")], "com.example.list", "delete"),
        (vec![of("create", NOTE), of("delete", NOTE), of("create", "com.example.other")], "com.example.other", "create"),
        // Whoever may write one of two that start alike may not write the other.
        (vec![of("create", "com.example.notes")], "com.example.notes", "create"),
    ] {
        go(&world, &writes(&did, &items), &token).is(403, "ScopeMissingError", &missing(collection, action));
    }
    // A commit without a write is for whoever may write anything.
    go(&world, &writes(&did, &[]), &token).is(403, "ScopeMissingError", &missing("*", "update"));
    assert_eq!(count(), before);
    go(&world, &writes(&did, &[of("create", NOTE)]), &token).ok();
    let delete = Ask::post("com.atproto.repo.deleteRecord", &format!(r#"{{"repo":"{did}","collection":"{NOTE}","rkey":"a-create"}}"#));
    go(&world, &delete, &token).ok();
    go(&world, &writes(&did, &[]), &allowed(&world, "atproto repo:*?action=update")).ok();
    assert_eq!(count(), before + 3);
}

/// As many as an app may name, each with a scope of its own. A list like this is what the largest app that we know of asks for.
#[test]
fn an_app_with_a_long_list() {
    let world = world();
    let rpc: String = (0..60).map(|number| format!(" rpc:org.example.part.doSomething{number}?aud=did:web:service{}.example.com%23example_service", number % 5)).collect();
    let repo: String = (0..39).map(|number| format!(" repo:org.example.kind{number}")).collect();
    let scope = format!("atproto{rpc}{repo}");
    assert!(scope.len() > 5000);
    world.net.lock().unwrap().pages.insert(APP.into(), Ok((200, papers(APP).replace("atproto transition:generic", &scope))));
    let answer = exchange(&world, &login_with(&world, APP, "alice", &scope, &new_verifier())).ok();
    assert_eq!(answer.at("scope"), scope);
    let next = refresh(&world, &answer.at("refresh_token")).ok();
    assert_eq!(next.at("scope"), scope);
    let write = |collection: &str| go(&world, &writes(&did_of(&world, "alice"), &[write("create", collection)]), &next.at("access_token"));
    write("org.example.kind38").ok();
    write("org.example.kind39").is(403, "ScopeMissingError", "Missing required scope \"repo:org.example.kind39?action=create\"");
    let ask = |number: u32| Ask::get(SERVICE_AUTH, &format!("aud=did:web:service4.example.com#example_service&lxm=org.example.part.doSomething{number}"));
    go(&world, &ask(59), &next.at("access_token")).ok();
    go(&world, &ask(58), &next.at("access_token")).is(403, "ScopeMissingError", "Missing required scope \"rpc:org.example.part.doSomething58?aud=did:web:service4.example.com%23example_service\"");
}

/// Another account's things are as far away as from that account's owner.
#[test]
fn an_app_acts_for_one_account() {
    let world = world();
    let bob = account(&world, "bob");
    let token = allowed(&world, ALL);
    let note = Ask::post("com.atproto.repo.createRecord", &format!(r#"{{"repo":"{bob}","collection":"{NOTE}","record":{{}}}}"#));
    go(&world, &note, &token).is(401, "AuthenticationRequired", "Authentication Required");
    let bobs = allowed_by(&world, "bob", ALL);
    go(&world, &Ask::post("com.atproto.server.deactivateAccount", "{}"), &bobs).ok();
    let repo = Ask::get("com.atproto.sync.getRepo", &format!("did={bob}"));
    go(&world, &repo, &bobs).ok();
    go(&world, &repo, &token).is(400, "RepoDeactivated", &format!("Repo has been deactivated: {bob}"));
    // The parameter is the moderation service's.
    let put = Ask::post("app.bsky.actor.putPreferences", r#"{"preferences":[{"$type":"app.bsky.actor.defs#adultContentPref","enabled":true}]}"#);
    go(&world, &put, &bobs).ok();
    let seen = go(&world, &Ask::get("app.bsky.actor.getPreferences", &format!("did={bob}")), &token).ok();
    assert_eq!(seen.text(), r#"{"preferences":[]}"#);
}

#[test]
fn an_app_sees_the_address_only_if_it_may() {
    let world = world();
    let whole = world.ask(&get_session().bearer(&own(&world))).ok();
    for (scope, sees) in [
        ("atproto", false),
        ("atproto transition:generic transition:chat.bsky", false),
        ("atproto account:status?action=manage account:repo?action=manage", false),
        ("atproto transition:email", true),
        ("atproto account:email", true),
        ("atproto account:email?action=manage", true),
    ] {
        let seen = go(&world, &get_session(), &allowed(&world, scope)).ok();
        let expected = if sees {
            whole.text()
        } else {
            whole.text().replace(r#""email":"alice@example.com","emailConfirmed":false,"emailAuthFactor":false,"#, "")
        };
        assert_eq!(seen.text(), expected, "{scope}");
        assert_eq!(seen.text().contains("email"), sees);
    }
}

/// As an app password: the birth date is for the account's owner.
#[test]
fn an_app_does_not_see_the_birth_date() {
    let world = world();
    let (own, token) = (own(&world), allowed(&world, ALL));
    let born = r#"{"$type":"app.bsky.actor.defs#personalDetailsPref","birthDate":"2000-01-01T00:00:00.000Z"}"#;
    let list = |prefs: &str| Ask::post("app.bsky.actor.putPreferences", &format!(r#"{{"preferences":[{prefs}]}}"#));
    let get = Ask::get("app.bsky.actor.getPreferences", "");
    world.ask(&list(born).bearer(&own)).ok();
    let seen = go(&world, &get, &token).ok().text();
    assert!(!seen.contains("birthDate") && seen.contains(r#""isOverAge18":true"#), "{seen}");
    go(&world, &list(born), &token).is(400, "InvalidRequest", "Do not have authorization to set preferences: app.bsky.actor.defs#personalDetailsPref");
    // What it can't see it doesn't take away.
    go(&world, &list(""), &token).ok();
    assert!(world.ask(&get.bearer(&own)).ok().text().contains("birthDate"));
}

/// What it says that the file is counts, as in the reference, and not what we find in it.
#[test]
fn an_app_uploads_what_it_may() {
    let world = world();
    let token = allowed(&world, "atproto blob:image/*");
    let upload = |mime: &str| go(&world, &Ask::upload("com.atproto.repo.uploadBlob", mime, mime.as_bytes()), &token);
    upload("image/png").ok();
    upload("Image/SVG+xml; charset=utf-8").ok();
    for (mime, named) in [("text/plain", "text/plain"), ("*/*", "*/*"), ("image/*", "image/*"), ("images/png", "images/png"), ("application/octet-stream", "application/octet-stream")] {
        upload(mime).is(403, "ScopeMissingError", &format!("Missing required scope \"blob:{named}\""));
    }
}

/// The permission is for a service and a method, and so is the token that goes there.
#[test]
fn an_app_asks_whom_it_may() {
    let world = chat_world();
    let alice = world.ask(&get_session().bearer(&own(&world))).ok();
    let ask = Ask::get("app.bsky.graph.getFollows", "actor=a.zz");
    let to = |service: &str| ask.clone().header("Atproto-Proxy", service);
    let one = allowed(&world, "atproto rpc:app.bsky.graph.getFollows?aud=did:web:chat.zz%23bsky_chat");
    let request = sent(&world, &by(&world, &to("did:web:chat.zz#bsky_chat"), &one));
    assert_eq!(request.url, "https://chat.zz/xrpc/app.bsky.graph.getFollows?actor=a.zz");
    assert_eq!(token(&world, &alice, &request), ("did:web:chat.zz".into(), "app.bsky.graph.getFollows".into()));
    assert_eq!((request.headers.get("dpop"), request.headers.get("dpop-nonce")), (None, None));
    asked(&world);
    for (ask, named) in [(ask.clone(), "view.zz%23bsky_appview"), (to("did:web:chat.zz#other"), "chat.zz%23other"), (to("did:web:who.zz#bsky_chat"), "who.zz%23bsky_chat")] {
        let ask = by(&world, &ask, &one);
        asked(&world);
        refused(&world, &ask).is(403, "ScopeMissingError", &format!("Missing required scope \"rpc:app.bsky.graph.getFollows?aud=did:web:{named}\""));
    }
    // Everything but the chats, however they are written.
    let generic = allowed(&world, "atproto transition:generic");
    sent(&world, &by(&world, &to("did:web:chat.zz#bsky_chat"), &generic));
    for method in ["chat.bsky.convo.getLog", "Chat.Bsky.convo.getLog"] {
        let ask = by(&world, &Ask::get(method, "").header("Atproto-Proxy", "did:web:chat.zz#bsky_chat"), &generic);
        refused(&world, &ask).is(403, "ScopeMissingError", &format!("Missing required scope \"rpc:{method}?aud=did:web:chat.zz%23bsky_chat\""));
    }
    // What nobody gets a token for, whatever they may. We have all of these methods ourselves.
    let all = allowed(&world, ALL);
    refused(&world, &by(&world, &Ask::get("com.atproto.server.getAccountInviteCodes", ""), &all)).is(403, "Forbidden", "OAuth credentials are not supported for this endpoint");
}

/// A token that an app can carry elsewhere is for one method, and for none with which it would be more than the person has read.
#[test]
fn tokens_for_other_servers() {
    let world = world();
    let alice = world.ask(&get_session().bearer(&own(&world))).ok();
    let (all, named) = (
        allowed(&world, "atproto transition:generic transition:chat.bsky"),
        // The two that aren't written as the method is are other names, and say nothing on the page.
        allowed(&world, "atproto rpc:*?aud=did:web:a.zz%23x rpc:com.atproto.admin.updateSubjectStatus?aud=* rpc:com.atproto.server.CreateAccount?aud=*"),
    );
    let ask = |method: &str| Ask::get(SERVICE_AUTH, &if method.is_empty() { "aud=did:web:a.zz#x".into() } else { format!("aud=did:web:a.zz#x&lxm={method}") });
    let insufficient = "insufficient access to request a service auth token for";
    for token in [&all, &named] {
        for method in ["com.example.thing", "chat.bsky.convo.getLog"] {
            let made = go(&world, &ask(method), token).ok().at("token");
            let claims = claims(&world, &alice, &made);
            assert!(dig(&claims, "aud") == Some(Json::Text("did:web:a.zz#x".into())) && dig(&claims, "lxm") == Some(Json::Text(method.into())));
        }
        for method in ["com.atproto.admin.updateSubjectStatus", "com.atproto.server.createAccount", "Com.Atproto.Admin.x", "com.atproto.server.CreateAccount"] {
            go(&world, &ask(method), token).is(400, "InvalidRequest", &format!("{insufficient} the following method: {method}"));
        }
        go(&world, &ask(""), token).is(400, "InvalidRequest", &format!("{insufficient} every method. lxm must name one"));
    }
    // Its owner may.
    world.ask(&ask("com.atproto.admin.updateSubjectStatus").bearer(&own(&world))).ok();
    let elsewhere = Ask::get(SERVICE_AUTH, "aud=did:web:b.zz#x&lxm=com.example.thing");
    go(&world, &elsewhere, &named).is(403, "ScopeMissingError", "Missing required scope \"rpc:com.example.thing?aud=did:web:b.zz%23x\"");
}

const LEAVE: &str = "rpc:com.atproto.server.createAccount?aud=*";

fn leaves(aud: &str) -> Ask {
    Ask::get(SERVICE_AUTH, &format!("aud={aud}&lxm=com.atproto.server.createAccount"))
}

/// Somebody moves to another server with an app that signs in here, such as a web page for that. It gets the token for it only if the page has said so to them: `tokens_for_other_servers`
/// has what doesn't count. What it gets is good for that one method, and for the server that it names.
#[test]
fn an_app_that_moves_an_account_away() {
    let world = world();
    let alice = world.ask(&get_session().bearer(&own(&world))).ok();
    // On the page it is the first of all, and marked, also among ten others.
    let others: Vec<String> = (0..10).map(|number| format!("rpc:com.example.get{number}?aud=*")).collect();
    let scope = format!("atproto {} {LEAVE}", others.join(" "));
    let app = format!("http://localhost?{}", form(&[("scope", &scope)]));
    let page = super::pages::page(&world, &app, &request_uri(&world, &app, &scope, "x")).ok().text();
    let first = page.find("<li").expect("no list");
    let words = r#"<li class="grave"><strong>Careful:</strong> Open an account with your identity on any other server. That is how an account moves away</li>"#;
    assert!(page[first..].starts_with(words), "{page}");
    let token = allowed(&world, &format!("atproto transition:generic {LEAVE}"));
    let before = now_ms() / 1000;
    let claims = claims(&world, &alice, &go(&world, &leaves("did:web:new.zz"), &token).ok().at("token"));
    let text = |name: &str| dig(&claims, name).and_then(|it| it.text().map(str::to_string));
    assert_eq!((text("aud"), text("lxm"), text("iss")), (Some("did:web:new.zz".into()), Some("com.atproto.server.createAccount".into()), Some(alice.at("did"))));
    let Some(Json::Number(ends)) = dig(&claims, "exp") else { panic!("no end") };
    let ends: u64 = ends.parse().unwrap();
    assert!((before + 59..=before + 62).contains(&ends), "{ends} and {before}");
    go(&world, &Ask::get(SERVICE_AUTH, &format!("aud=did:web:new.zz&lxm=com.atproto.server.createAccount&exp={}", before + 3700)), &token).is(400, "BadExpiration", "cannot request a token with an expiration more than an hour in the future");
    // Nowhere but where the person allowed it, and never here.
    let one = allowed(&world, "atproto rpc:com.atproto.server.createAccount?aud=did:web:new.zz%23atproto_pds");
    go(&world, &leaves("did:web:new.zz#atproto_pds"), &one).ok();
    go(&world, &leaves("did:web:other.zz#atproto_pds"), &one).is(403, "ScopeMissingError", "Missing required scope \"rpc:com.atproto.server.createAccount?aud=did:web:other.zz%23atproto_pds\"");
    // Nor does it help there that the app may do much else.
    for more in ["transition:generic", "rpc:*?aud=did:web:other.zz%23atproto_pds"] {
        let both = allowed(&world, &format!("atproto {more} rpc:com.atproto.server.createAccount?aud=did:web:new.zz%23atproto_pds"));
        go(&world, &leaves("did:web:new.zz#atproto_pds"), &both).ok();
        let insufficient = "insufficient access to request a service auth token for the following method: com.atproto.server.createAccount";
        go(&world, &leaves("did:web:other.zz#atproto_pds"), &both).is(400, "InvalidRequest", insufficient);
    }
    go(&world, &leaves("did:web:pds.test"), &token).is(400, "InvalidRequest", "may not generate createAccount tokens for this server");
}

/// It is over with the app's access: once its person ends that, with a new password, and for an account that is taken down, also if a grant were left.
#[test]
fn nobody_leaves_with_an_app_that_is_out() {
    for how in ["ended at /account", "a new password", "taken down", "nothing"] {
        let world = world();
        let token = allowed(&world, &format!("atproto {LEAVE}"));
        go(&world, &leaves("did:web:new.zz"), &token).ok();
        match how {
            "ended at /account" => {
                let list = super::list::seen_from(&world, "198.51.100.9", "alice.pds.test", "alice-pass", "");
                assert!(list.text().contains("Open an account with your identity on any other server."), "{}", list.text());
                assert_eq!(super::list::end_from(&world, "198.51.100.9", &list).unwrap().status, 200);
            }
            "a new password" => {
                let body = format!(r#"{{"did":"{}","password":"from-the-operator"}}"#, did_of(&world, "alice"));
                walk(&world, &Ask::post("com.atproto.admin.updateAccountPassword", &body).admin(), |_, _| Act::Go).reply.ok();
            }
            "taken down" => change(&world, &did_of(&world, "alice"), |account| account.takedown = Some("x".into())),
            _ => {}
        }
        let reply = go(&world, &leaves("did:web:new.zz"), &token);
        assert_eq!(reply.status, if how == "nothing" { 200 } else { 401 }, "{how}: {}", reply.text());
    }
}

/// A feed is asked for by the AppView, with a token that it gets from us. Until the app may, nobody hears of it.
#[test]
fn a_feed_takes_two_permissions() {
    let world = world();
    let alice = world.ask(&get_session().bearer(&own(&world))).ok();
    let ask = Ask::get("app.bsky.feed.getFeed", "feed=at://did:web:feeds.zz/app.bsky.feed.generator/x");
    feed(&world);
    let both = allowed(&world, "atproto rpc?lxm=app.bsky.feed.getFeed&lxm=app.bsky.feed.getFeedSkeleton&aud=did:web:view.zz%23bsky_appview");
    let request = sent(&world, &by(&world, &ask, &both));
    assert_eq!(token(&world, &alice, &request), ("did:web:maker.zz".into(), "app.bsky.feed.getFeedSkeleton".into()));
}

/// A repository's file is megabytes long, and read only for whoever may have a session, or be an app.
#[test]
fn an_app_may_send_a_repositorys_file() {
    let site = Site::of(world());
    let world = &site.world;
    let token = allowed(world, "atproto account:repo?action=manage");
    let forged = format!("{}{}", &token[..token.len() - 1], if token.ends_with('A') { 'E' } else { 'A' });
    let admit = |site: &Site, scheme: &str, token: &str| {
        let authorization = format!("{scheme} {token}");
        let proof = proof(&Client::new(0), "POST", "https://pds.test/xrpc/com.atproto.repo.importRepo", &nonce(world), token);
        let sent = Sent::post("/xrpc/com.atproto.repo.importRepo", b"").header("Content-Length", "1000").header("Authorization", &authorization).header("DPoP", &proof);
        matches!(site.pds.admit(&site.head(&sent)), Admit::Body { .. })
    };
    assert!(admit(&site, "DPoP", &token) && admit(&site, "dpop", &token));
    assert!(!admit(&site, "DPoP", &forged) && !admit(&site, "Bearer", &token) && !admit(&site, "DPoP", &own(world)));
    assert!(!admit(&Site::of(World::new()), "DPoP", &token));
}

/// Limits go by the account, whoever acts for it.
#[test]
fn an_app_and_its_person_share_their_limits() {
    let world = World::with(|config| {
        config.has_oauth = true;
        config.has_rate_limits = true;
    });
    pushes::publish(&world, APP);
    account(&world, "alice");
    let token = allowed(&world, ALL);
    let left = |reply: Reply| reply.ok().headers.get("ratelimit-remaining").expect("no limit").parse::<u32>().unwrap();
    let rename = |to: &str| Ask::post("com.atproto.identity.updateHandle", &format!(r#"{{"handle":"{to}.pds.test"}}"#));
    assert_eq!(left(world.ask(&rename("alice-one").bearer(&own(&world)))), 9);
    assert_eq!(left(go(&world, &rename("alice-two"), &token)), 8);
}

fn with_limits() -> World {
    let world = World::with(|config| {
        config.has_oauth = true;
        config.has_rate_limits = true;
        services(config);
    });
    pushes::publish(&world, APP);
    account(&world, "alice");
    make_a_space(&world);
    world
}

/// An app hears "you may not" as often as it likes, and that costs its person nothing, at no method: they have as much left there as if the app had never asked.
#[test]
fn what_an_app_may_not_costs_its_person_nothing() {
    let left = |tries: usize| {
        let world = with_limits();
        let (token, own) = (allowed(&world, "atproto"), own(&world));
        // An answer names the limit that has the least left. So this uses up as much of the account's points as makes them that one, and not the address's requests.
        let note = Ask::post("com.atproto.repo.createRecord", &format!(r#"{{"repo":"{}","collection":"{NOTE}","record":{{}}}}"#, did_of(&world, "alice")));
        for _ in 0..850 {
            let mut ask = note.clone().bearer(&own);
            ask.ip = "192.0.2.50".into();
            world.ask(&ask).ok();
        }
        let methods: Vec<Ask> = all(&did_of(&world, "alice")).into_iter().map(|one| one.0).collect();
        let refused = |ask: &Ask| world.pass(&by(&world, ask, &token)).err().is_some_and(|reply| reply.status == 403);
        let refusals: usize = methods.iter().map(|ask| (0..tries).filter(|_| refused(ask)).count()).sum();
        // By the account. The others are the address's.
        let standing = |reply: Reply| {
            let [policy, left] = ["ratelimit-policy", "ratelimit-remaining"].map(|name| reply.headers.get(name).unwrap_or("").to_string());
            (!["3000;w=300", "6000;w=300", "15000;w=300"].contains(&policy.as_str())).then(|| format!("{policy} {left}"))
        };
        let left: Vec<(String, String)> =
            methods.iter().filter_map(|ask| Some((ask.nsid.clone(), world.pass(&ask.clone().bearer(&own)).err().and_then(standing)?))).collect();
        (refusals, left)
    };
    let (usual, after) = (left(0), left(3));
    // All but those for which a sign-in is enough.
    assert_eq!((usual.0, after.0), (0, 3 * all("").iter().filter(|one| !matches!(one.1, Needs::None)).count()));
    assert_eq!(usual.1, after.1);
    assert!(usual.1.len() > 10, "{:?}", usual.1);
}

/// The same in spaces. To write anything in public is no permission to write there, so whoever has only that pays by itself.
#[test]
fn an_app_that_may_write_in_no_space_pays_by_itself() {
    let world = with_limits();
    let did = did_of(&world, "alice");
    let note = Ask::post("com.atproto.space.createRecord", &format!(r#"{{"space":"at:space/{did}/{FORUM}/{KEY}","repo":"{did}","collection":"{NOTE}","record":{{}}}}"#));
    let missing = format!("Missing required scope \"space:{FORUM}?authority={did}&skey={KEY}&collection={NOTE}&action=create\"");
    let public = allowed(&world, "atproto repo:* transition:generic");
    let nonce = nonce(&world);
    let ask = |number: u32| {
        let mut ask = by_with(&nonce, &note, &public);
        ask.ip = format!("192.0.2.{}", number / 1000);
        world.ask(&ask)
    };
    for number in 0..1666 {
        ask(number).is(403, "ScopeMissingError", &missing);
    }
    ask(1666).is(429, "RateLimitExceeded", "Rate Limit Exceeded");
    // The owner has all of theirs.
    world.ask(&note.clone().bearer(&own(&world))).ok();
}

/// Only the body says which records an app wants to write, so somebody has to pay for reading that: the app, if it may write to none.
#[test]
fn an_app_that_may_write_nothing_pays_by_itself() {
    let world = with_limits();
    const MISSING: &str = "Missing required scope \"repo:com.example.note?action=create\"";
    let note = Ask::post("com.atproto.repo.createRecord", &format!(r#"{{"repo":"{}","collection":"{NOTE}","record":{{}}}}"#, did_of(&world, "alice")));
    let (reads, writes) = (allowed(&world, "atproto blob:*/*"), allowed(&world, "atproto repo:com.example.other"));
    // One for all of them, or this would ask for more than one address may.
    let nonce = nonce(&world);
    let ask = |token: &str, number: u32| {
        let mut ask = by_with(&nonce, &note, token);
        ask.ip = format!("192.0.2.{}", number / 1000);
        world.ask(&ask)
    };
    for number in 0..1666 {
        ask(&reads, number).is(403, "ScopeMissingError", MISSING);
    }
    ask(&reads, 1666).is(429, "RateLimitExceeded", "Rate Limit Exceeded");
    // Those of others are as they were: of another such app, the owner, and an app that may write something.
    ask(&allowed(&world, "atproto"), 0).is(403, "ScopeMissingError", MISSING);
    world.ask(&note.clone().bearer(&own(&world))).ok();
    // A large body that isn't JSON costs something by itself, and that is the app's too.
    let (broken, other) = (Ask::post("com.atproto.repo.createRecord", &format!("{{\"a\":\"{}\"", "x".repeat(900_000))), allowed(&world, "atproto"));
    let ask_broken = || {
        let mut ask = by_with(&nonce, &broken, &other);
        ask.ip = "192.0.2.90".into();
        world.ask(&ask).status
    };
    let answers: Vec<u16> = (0..120).map(|_| ask_broken()).collect();
    assert!((answers[0], answers[119]) == (400, 429), "{answers:?}");
    world.ask(&note.clone().bearer(&own(&world))).ok();
    // That one uses the account's, for what it is refused too.
    for number in 0..1664 {
        ask(&writes, number + 3000).is(403, "ScopeMissingError", MISSING);
    }
    world.ask(&note.clone().bearer(&own(&world))).is(429, "RateLimitExceeded", "Rate Limit Exceeded");
}
