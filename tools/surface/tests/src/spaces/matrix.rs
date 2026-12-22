//! Every method of spaces, and those beside them that touch what is in one, against everybody who can come. Each cell has a world of its own, so that no request sees what another has done.

use super::{Person, Syncer, any_key, members, person};
use crate::accounts::proxy::services;
use crate::accounts::steps::Stranger;
use crate::oauth::methods::{self, allowed, by, own, world as world_with_apps};
use crate::oauth::spaces::publish_type;
use crate::oauth::pushes::form;
use crate::oauth::tokens::revoke_as;
use crate::world::{Ask, World, now_ms, service};
use curve::Curve;
use std::fmt::Write;

const NOTE: &str = "com.example.note";
const OTHER: &str = "com.example.other";

/// Alice has a space for members and one that anybody may read. Bob reads and writes in the first, Carol reads, Dave was a member and has written, and Erin has nothing to do with it.
struct Scene {
    world: World,
    alice: Person,
    space: String,
    blob: String,
    callers: Vec<(&'static str, Caller)>,
}

enum Caller {
    Nobody,
    Bearer(Person),
    App(Person, String),
    Syncer(Syncer),
    /// A service token for a method, made for whom.
    Service(Stranger, &'static str, &'static str),
    Admin,
}

const BODY: &str = r#""record":{"text":"new"}"#;

/// The request of somebody who has the account `own`, about Alice's repository or about their own.
fn request(scene: &Scene, nsid: &str, repo: &str) -> Ask {
    let Scene { space, blob, alice, .. } = scene;
    let query = |more: &str| Ask::get(&format!("com.atproto.{nsid}"), &format!("space={space}{more}"));
    let post = |more: &str| Ask::post(&format!("com.atproto.{nsid}"), &format!(r#"{{"space":"{space}"{more}}}"#));
    let mine = |more: &str| post(&format!(r#","repo":"{repo}"{more}"#));
    let policy = members(r#""publicRead":true"#);
    match nsid {
        "memberspace.listMembers" | "space.exportSpaceMeta" | "space.getSpace" | "space.getDelegationToken" | "space.listWriters" => query(""),
        "space.listSpaces" => Ask::get("com.atproto.space.listSpaces", ""),
        "memberspace.putMembers" => post(r#","members":[{"did":"did:web:new.zz","read":true,"write":true}]"#),
        "memberspace.removeMembers" => post(r#","dids":["did:web:quiet.zz"]"#),
        "space.updateSpace" => post(&format!(r#","policy":{policy}"#)),
        "space.removeWriter" => post(&format!(r#","repo":"{}""#, alice.did)),
        "space.deleteSpace" => post(""),
        "space.createSpace" => Ask::post("com.atproto.space.createSpace", &format!(r#"{{"spaceType":"{}","skey":"new","policy":{policy}}}"#, super::FORUM)),
        "space.applyWrites" => mine(&format!(r#","writes":[{{"$type":"com.atproto.space.applyWrites#create","collection":"{NOTE}","rkey":"n","value":{{}}}}]"#)),
        "space.clearRecords" => mine(""),
        "space.createRecord" => mine(&format!(r#","collection":"{NOTE}","rkey":"n",{BODY}"#)),
        "space.putRecord" => mine(&format!(r#","collection":"{NOTE}","rkey":"a",{BODY}"#)),
        "space.deleteRecord" => mine(&format!(r#","collection":"{NOTE}","rkey":"a""#)),
        "space.getRecord" => query(&format!("&repo={repo}&collection={NOTE}&rkey=a")),
        "space.getBlob" => query(&format!("&repo={repo}&cid={blob}")),
        "space.getLatestCommit" | "space.getRepo" | "space.listBlobs" | "space.listRecords" | "space.listRepoOps" => query(&format!("&repo={repo}")),
        "space.importRepo" => Ask::upload("com.atproto.space.importRepo", methods::ARCHIVE, &methods::repo_file(repo)),
        "space.importSpaceMeta" => Ask::upload("com.atproto.space.importSpaceMeta", methods::ARCHIVE, &methods::meta_file(&alice.did)),
        "sync.getBlob" => Ask::get("com.atproto.sync.getBlob", &format!("did={repo}&cid={blob}")),
        "sync.listBlobs" => Ask::get("com.atproto.sync.listBlobs", &format!("did={repo}")),
        "sync.getRecord" => Ask::get("com.atproto.sync.getRecord", &format!("did={repo}&collection={NOTE}&rkey=a")),
        "repo.getRecord" => Ask::get("com.atproto.repo.getRecord", &format!("repo={repo}&collection={NOTE}&rkey=a")),
        "admin.getSubjectStatus" => Ask::get("com.atproto.admin.getSubjectStatus", &format!("did={repo}&blob={blob}")),
        "space.notifyRepoUpdate" => mine(&format!(r#","repoRev":"3kaaaaaaaaa2a","data":{{"$bytes":"{}"}}"#, "A".repeat(43))),
        "space.notifyCredentialsRevoked" => post(r#","credentials":["an id"]"#),
        other => panic!("{other}"),
    }
}

const METHODS: [&str; 32] = [
    "space.getRecord", "space.listRecords", "space.getRepo", "space.getLatestCommit", "space.listRepoOps", "space.listBlobs", "space.getBlob", "space.listWriters",
    "space.getSpace", "space.exportSpaceMeta", "memberspace.listMembers", "space.listSpaces", "space.getDelegationToken",
    "space.createRecord", "space.putRecord", "space.deleteRecord", "space.applyWrites", "space.clearRecords", "space.importRepo",
    "space.createSpace", "space.updateSpace", "space.deleteSpace", "memberspace.putMembers", "memberspace.removeMembers", "space.removeWriter", "space.importSpaceMeta",
    "space.notifyRepoUpdate", "space.notifyCredentialsRevoked", "sync.getBlob", "sync.listBlobs", "repo.getRecord", "admin.getSubjectStatus",
];

fn scene() -> Scene {
    let mut world = world_with_apps();
    let moderator = Stranger::new(&world, "mods");
    std::sync::Arc::get_mut(&mut world.server).unwrap().config.moderation = Some(service(&moderator.did));
    publish_type(&world, super::FORUM, &[]);
    let alice = Person { did: world.ask(&Ask::get("com.atproto.identity.resolveHandle", "handle=alice.pds.test")).ok().at("did"), token: own(&world) };
    let space = alice.space(&world, "main", &members(""));
    let public = alice.space(&world, "public", &members(r#""publicRead":true"#));
    let blob = world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"hello").bearer(&alice.token)).ok().at("blob/ref/$link");
    let record = format!(r#"{{"file":{{"$type":"blob","ref":{{"$link":"{blob}"}},"mimeType":"text/plain","size":5}}}}"#);
    alice.post(&world, super::CREATE, &format!(r#"{{"space":"{space}","repo":"{}","collection":"{NOTE}","rkey":"a","record":{record}}}"#, alice.did)).ok();
    alice.invite(&world, &space, "did:web:quiet.zz", true, true);
    let mut callers = vec![("nobody", Caller::Nobody)];

    let app = |scope: &str| Caller::App(alice.clone(), allowed(&world, scope));
    let about = |rest: &str| format!("atproto space:{}?authority=*&{rest}", super::FORUM);
    callers.push(("app: atproto", app("atproto")));
    callers.push(("app: generic", app("atproto transition:generic transition:chat.bsky transition:email")));
    callers.push(("app: read_self", app(&about("collection=*&action=read_self"))));
    callers.push(("app: read", app(&about("collection=*&action=read"))));
    callers.push(("app: create", app(&about(&format!("collection={NOTE}&action=create")))));
    callers.push(("app: write other", app(&about(&format!("collection={OTHER}&action=create&action=update&action=delete")))));
    callers.push(("app: write", app(&about("collection=*&action=create&action=update&action=delete"))));
    callers.push(("app: usual", app(&about("collection=*"))));
    callers.push(("app: manage", app(&about("collection=*&action=read_self&manage=create&manage=update&manage=delete"))));
    callers.push(("app: other type", app("atproto space:com.example.chat?authority=*&collection=*&manage=create&manage=update&manage=delete")));
    callers.push(("app: other key", app(&about("skey=public&collection=*&manage=create&manage=update&manage=delete"))));
    callers.push(("app: other authority", app(&format!("atproto space:{}?authority=did:web:a.zz&collection=*&manage=create&manage=update&manage=delete", super::FORUM))));
    let ended = allowed(&world, methods::ALL);
    revoke_as(&world, &format!("http://localhost?{}", form(&[("scope", methods::ALL)])), &ended).ok();
    callers.push(("app: ended", Caller::App(alice.clone(), ended)));

    for (name, more) in [("app password", ""), ("app password, privileged", r#","privileged":true"#)] {
        let password = alice.post(&world, "com.atproto.server.createAppPassword", &format!(r#"{{"name":"{name}"{more}}}"#)).ok().at("password");
        let session = world.ask(&Ask::post("com.atproto.server.createSession", &format!(r#"{{"identifier":"{}","password":"{password}"}}"#, alice.did))).ok();
        callers.push((name, Caller::Bearer(Person { did: alice.did.clone(), token: session.at("accessJwt") })));
    }
    let people: Vec<Person> = ["bob", "carol", "dave", "erin", "frank", "grace"].iter().map(|name| person(&world, name)).collect();
    let [bob, carol, dave, erin, frank, grace] = people.as_slice() else { panic!() };
    for (who, reads, writes) in [(bob, true, true), (carol, true, false), (dave, true, true), (frank, true, true), (grace, true, true)] {
        alice.invite(&world, &space, &who.did, reads, writes);
        who.note(&world, &space, "a", "mine");
    }
    let of_space = Syncer::new(&world, &space, bob);
    let of_dave = Syncer::new(&world, &space, dave);
    alice.post(&world, "com.atproto.memberspace.removeMembers", &format!(r#"{{"space":"{space}","dids":["{}"]}}"#, dave.did)).ok();
    callers.extend([("another account", erin), ("a member who writes", bob), ("a member who reads", carol), ("a former member", dave)].map(|(name, who)| (name, Caller::Bearer(who.clone()))));

    // Frank was taken down, and has a session from then. Grace has a new password, and this is a session from before.
    let down = |applied: bool| {
        let subject = format!(r#"{{"subject":{{"$type":"com.atproto.admin.defs#repoRef","did":"{}"}},"takedown":{{"applied":{applied}}}}}"#, frank.did);
        world.ask(&Ask::post("com.atproto.admin.updateSubjectStatus", &subject).admin()).ok();
    };
    down(true);
    let session = Ask::post("com.atproto.server.createSession", &format!(r#"{{"identifier":"{}","password":"frank-pass","allowTakendown":true}}"#, frank.did));
    let token = world.ask(&session).ok().at("accessJwt");
    callers.push(("taken down", Caller::Bearer(Person { did: frank.did.clone(), token })));
    callers.push(("a session from before a takedown", Caller::Bearer(frank.clone())));
    world.ask(&Ask::post("com.atproto.admin.updateAccountPassword", &format!(r#"{{"did":"{}","password":"another-pass"}}"#, grace.did)).admin()).ok();
    callers.push(("a session from before a new password", Caller::Bearer(grace.clone())));

    callers.push(("a syncer", Caller::Syncer(of_space)));
    callers.push(("a syncer that a former member let in", Caller::Syncer(of_dave)));
    callers.push(("a syncer of another space", Caller::Syncer(Syncer::new(&world, &public, erin))));
    let dora = Stranger::new(&world, "dora");
    let theirs = format!("at:space/{}/com.example.forum/main", dora.did);
    let made = |signer: &curve::SecretKey, space: &str, at: u64, id: u8| {
        let key = any_key(Curve::P256);
        let credential = space::write_credential(signer, &space::SpaceRef::parse(space).unwrap(), &key.public().to_did_key(), at, &[id; 16]);
        Caller::Syncer(Syncer { key, credential })
    };
    callers.push(("a syncer of another authority", made(&dora.key, &theirs, now_ms(), 1)));
    callers.push(("a credential that somebody else signed", made(&dora.key, &space, now_ms(), 2)));
    let number = world.server.store.account(&alice.did).unwrap();
    let row = world.server.store.view(number, store::Reads::Wait).unwrap().meta(b"k/sign").unwrap();
    let signer = row.and_then(|row| own_key(&row));
    if let Some(signer) = &signer {
        callers.push(("a credential that is over", made(signer, &space, now_ms() - 700_000, 3)));
        let revoked = made(signer, &space, now_ms(), 7);
        let name = "com.atproto.space.notifyCredentialsRevoked";
        let aud = format!("aud={}&lxm={name}", alice.did);
        let token = world.ask(&Ask::get("com.atproto.server.getServiceAuth", &aud).bearer(&alice.token)).ok().at("token");
        world.ask(&Ask::post(name, &format!(r#"{{"space":"{space}","credentials":["{}"]}}"#, "07".repeat(16))).bearer(&token)).ok();
        callers.push(("a revoked credential", revoked));
    } else {
        panic!("no key");
    }
    callers.push(("a service, for this method and Alice", Caller::Service(Stranger::new(&world, "dora"), "", "alice")));
    callers.push(("a service, for this method and us", Caller::Service(Stranger::new(&world, "dora"), "", "us")));
    callers.push(("a service, for another method", Caller::Service(Stranger::new(&world, "dora"), "com.atproto.space.getRecords", "alice")));
    callers.push(("the moderation service", Caller::Service(moderator, "", "us")));
    callers.push(("the operator", Caller::Admin));
    Scene { world, alice, space, blob, callers }
}

fn own_key(row: &[u8]) -> Option<curve::SecretKey> {
    let curve = if row[0] == 1 { Curve::K256 } else { Curve::P256 };
    curve::SecretKey::from_bytes(curve, &row[1..].try_into().ok()?)
}

fn asks(scene: &Scene, world: &World, caller: &Caller, nsid: &str, repo: &str) -> String {
    let ask = request(scene, nsid, repo);
    let full = ask.nsid.clone();
    let ask = match caller {
        Caller::Nobody => ask,
        Caller::Bearer(who) => ask.bearer(&who.token),
        Caller::App(_, token) => by(world, &ask, token),
        Caller::Syncer(syncer) => {
            let name = nsid.rsplit('.').next().unwrap();
            if ["getRecord", "getRepo", "getLatestCommit", "listRepoOps"].contains(&name) && nsid.starts_with("space.") {
                let more = if name == "getRecord" { format!("&collection={NOTE}&rkey=a") } else { String::new() };
                let reply = syncer.read(world, &full, &scene.space, repo, &more);
                return if reply.status == 200 { "yes".into() } else { format!("{} {}", reply.status, reply.at("error")) };
            } else {
                syncer.signed(ask, repo)
            }
        }
        Caller::Service(who, method, aud) => {
            let method = if method.is_empty() { full.as_str() } else { method };
            let aud = if *aud == "us" { "did:web:pds.test" } else { scene.alice.did.as_str() };
            let ask = if nsid == "space.notifyRepoUpdate" { request(scene, nsid, &who.did) } else { ask };
            ask.bearer(&who.token_for(aud, method))
        }
        Caller::Admin => ask.admin(),
    };
    let reply = match world.pass(&ask) {
        Ok(_) => return "goes on to the AppView".into(),
        Err(reply) => reply,
    };
    if reply.status == 200 { "yes".into() } else { format!("{} {}", reply.status, reply.at("error")) }
}

#[test]
fn everybody_at_every_method() {
    let mut scene = scene();
    // The copies have this one's files, and some of them remove one.
    scene.world.has_files = false;
    let moderator = Stranger::new(&scene.world, "mods").did;
    let copy = || {
        let world = World::over(scene.world.server.store.standin_copy(), |config| {
            config.has_oauth = true;
            services(config);
            config.moderation = Some(service(&moderator));
            config.blobs = scene.world.server.config.blobs.clone();
        });
        let from = scene.world.net.lock().unwrap();
        let mut to = world.net.lock().unwrap();
        (to.plc, to.pages, to.files) = (from.plc.clone(), from.pages.clone(), from.files.clone());
        drop((from, to));
        world
    };
    let mut table = String::new();
    for nsid in METHODS {
        let _ = writeln!(table, "\n{nsid}");
        let mut by_answer: Vec<(String, Vec<String>)> = Vec::new();
        for (name, caller) in &scene.callers {
            let own = match caller {
                Caller::Bearer(who) if who.did != scene.alice.did => Some(who.did.clone()),
                _ => None,
            };
            let mut aims = vec![(String::new(), scene.alice.did.clone())];
            if let Some(own) = own {
                aims = vec![(" (Alice's)".into(), scene.alice.did.clone()), (" (own)".into(), own)];
            }
            for (what, repo) in aims {
                let answer = asks(&scene, &copy(), caller, nsid, &repo);
                match by_answer.iter_mut().find(|one| one.0 == answer) {
                    Some(one) => one.1.push(format!("{name}{what}")),
                    None => by_answer.push((answer, vec![format!("{name}{what}")])),
                }
            }
        }
        for (answer, who) in by_answer {
            let _ = writeln!(table, "  {answer}: {}", who.join("; "));
        }
    }
    let known = include_str!("matrix.txt");
    let differs: Vec<&str> = table.lines().filter(|line| !known.lines().any(|one| one == *line)).collect();
    assert!(table.trim() == known.trim(), "these lines aren't in matrix.txt:\n{}\nAll of it:\n{table}", differs.join("\n"));
}


// ---- What a credential, a delegation and a signature are good for

#[test]
fn nothing_is_good_for_more_than_it_was_made_for() {
    let mut world = World::new();
    let (alice, bob) = (person(&world, "alice"), person(&world, "bob"));
    let (space, other) = (alice.space(&world, "main", &members("")), alice.space(&world, "other", &members("")));
    let bobs = bob.space(&world, "main", &members(r#""publicRead":true"#));
    for one in [&space, &other] {
        alice.invite(&world, one, &bob.did, true, true);
        alice.note(&world, one, "a", "x");
        bob.note(&world, one, "a", "x");
    }
    let list = |repo: &str| Ask::get("com.atproto.space.listRecords", &format!("space={space}&repo={repo}"));
    let syncer = Syncer::new(&world, &space, &bob);
    world.ask(&syncer.signed(list(&bob.did), &bob.did)).ok();
    // What was signed for one repository, at another one's
    assert_eq!(world.ask(&syncer.signed(list(&alice.did), &bob.did)).at("error"), "BadSpaceAudience");
    let writers = Ask::get("com.atproto.space.listWriters", &format!("space={space}"));
    assert_eq!(world.ask(&syncer.signed(writers.clone(), &bob.did)).at("error"), "BadSpaceAudience");
    // Whoever has seen such a request says that it is for somebody else.
    let mut moved = syncer.signed(list(&alice.did), &bob.did);
    moved.headers.iter_mut().filter(|one| one.0 == "atproto-space-audience").for_each(|one| one.1 = alice.did.clone());
    assert_eq!(world.ask(&moved).at("error"), "BadSpaceSignature");
    // Both audiences at once
    let twice = syncer.signed(list(&alice.did), &bob.did).header("Atproto-Space-Audience", &alice.did);
    assert_eq!(world.ask(&twice).at("error"), "BadSpaceSignature");
    // The credential alone, and with the signature of somebody else's key
    let bare = list(&bob.did).header("Authorization", &format!("Atproto-Space-Credential {}", syncer.credential)).header("Atproto-Space-Audience", &bob.did);
    assert_eq!(world.ask(&bare).at("error"), "BadSpaceSignature");
    let thief = Syncer { key: any_key(Curve::P256), credential: syncer.credential.clone() };
    assert_eq!(world.ask(&thief.signed(list(&bob.did), &bob.did)).at("error"), "BadSpaceSignature");
    assert_eq!(world.ask(&writers.clone().bearer(&syncer.credential)).at("error"), "MissingJwt");

    // Delegations: once, for one space, and for its own authority
    let holder = any_key(Curve::P256).public().to_did_key();
    let delegation = |space: &str| bob.get(&world, "com.atproto.space.getDelegationToken", &format!("space={space}")).ok().at("token");
    let with = |world: &World, space: &str, token: &str| {
        let reply = world.ask(&Ask::post(super::AUTHORIZE, &format!(r#"{{"space":"{space}","credentialKey":"{holder}","delegationToken":"{token}"}}"#)));
        if reply.status == 200 { "yes".to_string() } else { reply.at("error") }
    };
    let one = delegation(&space);
    assert_eq!([with(&world, &space, &one), with(&world, &space, &one)], ["yes", "InvalidDelegationToken"]);
    for wrong in [delegation(&other), delegation(&bobs), syncer.credential.clone(), bob.token.clone()] {
        assert_eq!(with(&world, &space, &wrong), "InvalidDelegationToken");
    }
    // A service token says less, and a delegation is none.
    let service = bob.get(&world, "com.atproto.server.getServiceAuth", &format!("aud={}&lxm={}", alice.did, super::AUTHORIZE)).ok().at("token");
    assert_eq!(with(&world, &space, &service), "InvalidDelegationToken");
    let update = Ask::post("com.atproto.space.notifyRepoUpdate", &format!(r#"{{"space":"{space}","repo":"{}","repoRev":"3kaaaaaaaaa2a","data":{{"$bytes":"{}"}}}}"#, bob.did, "A".repeat(43)));
    assert_eq!(world.ask(&update.bearer(&delegation(&space))).at("error"), "BadJwtType");
    // One from long before a start
    let old = {
        let number = world.server.store.account(&bob.did).unwrap();
        let row = world.server.store.view(number, store::Reads::Wait).unwrap().meta(b"k/sign").unwrap().unwrap();
        let (did, name) = (syntax::Did::parse(&bob.did).unwrap(), space::SpaceRef::parse(&space).unwrap());
        space::write_delegation(&own_key(&row).unwrap(), &did, &name, now_ms() - 20_000, &[9; 16])
    };
    let net = std::mem::take(&mut *world.net.lock().unwrap());
    world.restart(|_| ());
    *world.net.lock().unwrap() = net;
    assert_eq!(with(&world, &space, &old), "InvalidDelegationToken");
    // A credential outlives the start, as nothing of it is kept.
    world.ask(&syncer.signed(list(&bob.did), &bob.did)).ok();
}
