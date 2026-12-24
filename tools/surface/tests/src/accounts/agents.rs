//! at.hailey.cocoon.createAgent, and what an agent's account can't do.

use super::directory::operations;
use super::mails::{self, request_reset, update};
use super::orphans::{orphans, settle};
use super::sessions::{account, app_password, go, sign_in};
use super::signup::assert_settled;
use super::status::{DOWN, order};
use super::steps::{Act, Stop, change, check_operation, fetched, row, rows, text, walk};
use super::proxy::services;
use crate::oauth::methods::{allowed, by};
use crate::oauth::pages;
use crate::oauth::pushes::{self, APP, form};
use crate::oauth::tokens::{Login, exchange, new_verifier, request_uri};
use crate::requests::{Sent, Site};
use crate::spaces::{NOTE, PUT_MEMBERS, Person, members};
use crate::world::{Ask, Reply, World, dig};
use crate::yubikeys;
use json::Json;
use server::{Failure, Step};
use std::sync::Arc;
use store::Reads;

const CREATE: &str = "at.hailey.cocoon.createAgent";
const ENDORSEMENT: &str = "link.ident.endorsement";
/// A recovery key of somebody's own.
const OWN: &str = "did:key:zQ3shokFTS3brHcDQrn82RUDfCZESWL1ZdCEJwekUDPQiYBme";

/// Alice, who may make agents.
fn world() -> (World, Person) {
    world_with(|_| ())
}

fn world_with(change: impl FnOnce(&mut server::Config)) -> (World, Person) {
    let mut world = World::with(change);
    let made = account(&world, "alice");
    let alice = Person { did: made.at("did"), token: made.at("accessJwt") };
    world.trust(&[&alice.did]);
    (world, alice)
}

fn ask(token: &str, body: &str) -> Ask {
    Ask::post(CREATE, body).bearer(token)
}

/// An agent of Alice's, and what she hears of it.
fn agent(world: &World, alice: &Person, body: &str) -> Reply {
    go(world, &ask(&alice.token, body)).ok()
}

fn signed_in(world: &World, made: &Reply) -> Person {
    let session = go(world, &sign_in(&made.at("did"), &made.at("password"))).ok();
    Person { did: made.at("did"), token: session.at("accessJwt") }
}

fn list(operation: &Json, name: &str) -> Vec<String> {
    let Some(Json::Array(all)) = operation.get(name) else { panic!("no {name}") };
    all.iter().map(|one| one.text().unwrap().to_string()).collect()
}

fn endorsement(world: &World, principal: &str, agent: &str) -> Reply {
    world.ask(&Ask::get("com.atproto.repo.getRecord", &format!("repo={principal}&collection={ENDORSEMENT}&rkey={agent}")))
}

/// How many DIDs the directory has heard of.
fn dids(world: &World) -> usize {
    world.net.lock().unwrap().plc.values().filter(|operations| !operations.is_empty()).count()
}

fn kinds(world: &World) -> Vec<(String, String)> {
    let of = |body: &cbor::Value| match body.get("did").or(body.get("repo")) {
        Some(cbor::Value::Text(did)) => did.clone(),
        _ => String::new(),
    };
    world.events().into_iter().map(|(kind, body)| (kind, of(&body))).collect()
}

// ---- What there is afterwards

#[test]
fn an_agent_says_whose_it_is_and_so_does_its_principal() {
    let (world, alice) = world_with(|config| config.invite_required = false);
    let before = kinds(&world).len();
    let made = agent(&world, &alice, &format!(r#"{{"handle":"Helper.pds.test","recoveryKey":"{OWN}"}}"#));
    let (did, password) = (made.at("did"), made.at("password"));
    assert_eq!((made.at("handle"), made.at("endorsed")), ("helper.pds.test".into(), "true".into()));
    assert_eq!(made.at("endorsement"), format!("at://{}/{ENDORSEMENT}/{did}", alice.did));
    let letters: Vec<&str> = password.split('-').collect();
    assert!(letters.len() == 2 && letters.iter().all(|part| part.len() == 12 && part.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())), "{password}");
    let Json::Object(members) = made.json() else { panic!() };
    assert_eq!(members.iter().map(|member| member.0.as_str()).collect::<Vec<_>>(), ["did", "handle", "password", "endorsement", "endorsed"]);

    let all = operations(&world, &did);
    check_operation(&did, &[], &all[0]);
    assert_eq!((all.len(), list(&all[0], "alsoKnownAs")), (1, vec!["at://helper.pds.test".to_string(), format!("https://ident.link/agent-of/{}", alice.did)]));
    let ours = world.server.config.rotation_key.public().to_did_key();
    assert_eq!(list(&all[0], "rotationKeys"), [OWN, &ours]);
    let record = endorsement(&world, &alice.did, &did).ok();
    assert_eq!((record.at("value/$type"), record.at("value/agent")), (ENDORSEMENT.to_string(), did.clone()));
    let Some(Json::Object(members)) = dig(&record.json(), "value") else { panic!() };
    assert_eq!(members.len(), 2);

    // Everybody hears of both, and of the account before its principal says that it knows it.
    let new = kinds(&world).split_off(before);
    let expected = [("#identity", &did), ("#account", &did), ("#commit", &did), ("#sync", &did), ("#commit", &alice.did)];
    assert_eq!(new, expected.map(|(kind, did)| (kind.to_string(), did.clone())));

    // The password is nowhere but in the answer.
    for owner in [0, world.server.store.account(&did).unwrap(), world.server.store.account(&alice.did).unwrap()] {
        for (key, value) in rows(&world, owner, "") {
            let text = String::from_utf8_lossy(&value).into_owned() + &key;
            assert!(!text.contains(&password) && !text.contains(letters[0]) && !text.contains(letters[1]), "{owner} {key}");
        }
    }
    assert_settled(&world, "an agent");
    let number = world.server.store.account(&did).unwrap();
    assert_eq!(row(&world, number, b"g/of").unwrap(), marked(&alice.did));
    assert_eq!(server::Account::read(&row(&world, number, b"a/").unwrap()).unwrap().email, None);
    let own = world.server.store.account(&alice.did).unwrap();
    assert_eq!(row(&world, own, b"g/of"), None);
}

/// What says that an account is this one's agent.
fn marked(principal: &str) -> Vec<u8> {
    let mut row = Vec::new();
    cbor::encode(&cbor::map(vec![("did".to_string(), cbor::Value::Text(principal.to_string()))]).unwrap(), &mut row);
    row
}

#[test]
fn one_without_a_name_and_a_key() {
    let (world, alice) = world();
    let (one, two) = (agent(&world, &alice, "{}"), agent(&world, &alice, "{}"));
    for made in [&one, &two] {
        let handle = made.at("handle");
        let name = handle.strip_prefix("a-").unwrap().strip_suffix(".pds.test").unwrap().to_string();
        assert!(name.len() == 10 && name.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit()), "{handle}");
        assert_eq!(list(&operations(&world, &made.at("did"))[0], "rotationKeys"), [world.server.config.rotation_key.public().to_did_key()]);
    }
    assert!(one.at("handle") != two.at("handle") && one.at("password") != two.at("password") && one.at("did") != two.at("did"));
}

#[test]
fn it_works_like_any_other_account() {
    let (world, alice) = world();
    let made = agent(&world, &alice, "{}");
    let robot = signed_in(&world, &made);
    let session = robot.get(&world, "com.atproto.server.getSession", "").ok();
    assert_eq!((session.at("handle"), session.at("active"), session.has("email")), (made.at("handle"), "true".into(), false));
    let wrong = go(&world, &sign_in(&robot.did, "wrong"));
    wrong.is(401, "AuthenticationRequired", "Invalid identifier or password");
    let body = format!(r#"{{"repo":"{}","collection":"{NOTE}","rkey":"a","record":{{"text":"beep"}}}}"#, robot.did);
    robot.post(&world, "com.atproto.repo.createRecord", &body).ok();
    assert_eq!(kinds(&world).pop().unwrap(), ("#commit".to_string(), robot.did.clone()));
    let file = world.ask(&Ask::get("com.atproto.sync.getRepo", &format!("did={}", robot.did))).ok();
    assert!(file.body.windows(4).any(|part| part == b"beep"));

    // A space of its principal
    let space = alice.space(&world, "lounge", &members(""));
    let write = format!(r#"{{"space":"{space}","repo":"{}","collection":"{NOTE}","rkey":"here","record":{{"text":"online"}}}}"#, robot.did);
    let at = format!("space={space}&repo={}&collection={NOTE}&rkey=here", robot.did);
    alice.post(&world, PUT_MEMBERS, &format!(r#"{{"space":"{space}","members":[{{"did":"{}","read":true,"write":true}}]}}"#, robot.did)).ok();
    robot.post(&world, crate::spaces::CREATE, &write).ok();
    assert_eq!(robot.get(&world, "com.atproto.space.getRecord", &at).ok().at("value/text"), "online");

    // An operator may give it another handle, and it still says whose it is.
    let name = |handle: &str| Ask::post("com.atproto.admin.updateAccountHandle", &format!(r#"{{"did":"{}","handle":"{handle}"}}"#, robot.did)).admin();
    go(&world, &name("robot.pds.test")).ok();
    let last = operations(&world, &robot.did).pop().unwrap();
    assert_eq!(list(&last, "alsoKnownAs"), ["at://robot.pds.test".to_string(), format!("https://ident.link/agent-of/{}", alice.did)]);

    // And delete it. All of its rows go, and the record stays, which is its principal's.
    let number = world.server.store.account(&robot.did).unwrap();
    go(&world, &Ask::post("com.atproto.admin.deleteAccount", &format!(r#"{{"did":"{}"}}"#, robot.did)).admin()).ok();
    assert!(world.server.store.view(number, Reads::Wait).is_none() && world.server.store.account(&robot.did).is_none());
    assert_eq!(kinds(&world).pop().unwrap(), ("#account".to_string(), robot.did.clone()));
    endorsement(&world, &alice.did, &robot.did).ok();
}

// ---- Who may make one

/// Nothing goes out, and nothing is written.
#[track_caller]
fn is_refused(world: &World, ask: &Ask, status: u16, name: &str, message: &str) {
    let before = (dids(world), world.server.store.standin_submits());
    go(world, ask).is(status, name, message);
    assert_eq!((dids(world), world.server.store.standin_submits(), world.server.holds.count()), (before.0, before.1, 0), "{message}");
}

const NOT_YOU: &str = "this account may not create agents here";

#[test]
fn only_those_whom_the_operator_names() {
    let (mut world, alice) = world();
    let bob = account(&world, "bob");
    is_refused(&world, &ask(&bob.at("accessJwt"), "{}"), 403, "Forbidden", NOT_YOU);
    agent(&world, &alice, "{}");
    world.trust(&[&bob.at("did")]);
    is_refused(&world, &ask(&alice.token, "{}"), 403, "Forbidden", NOT_YOU);
    go(&world, &ask(&bob.at("accessJwt"), "{}")).ok();
    world.trust(&[]);
    is_refused(&world, &ask(&bob.at("accessJwt"), "{}"), 403, "Forbidden", NOT_YOU);

    world.trust(&[&alice.did]);
    is_refused(&world, &Ask::post(CREATE, "{}"), 401, "AuthMissing", "Authentication Required");
    is_refused(&world, &Ask::post(CREATE, "{}").admin(), 400, "InvalidToken", "Unexpected authorization type");
    // Another server's token, and one that Alice had made for this very method
    let token = |method: &str| alice.get(&world, "com.atproto.server.getServiceAuth", &format!("aud=did:web:pds.test&lxm={method}")).ok().at("token");
    is_refused(&world, &ask(&token(CREATE), "{}"), 400, "InvalidToken", "Token could not be verified");
    // It is off, and then it takes no new DID.
    Arc::get_mut(&mut world.server).unwrap().config.plc_writes = false;
    is_refused(&world, &ask(&alice.token, "{}"), 400, "InvalidRequest", "This server makes no new DIDs in the PLC directory");
}

/// Without anybody in the settings there is no such method, and nobody else is asked.
#[test]
fn a_setting_has_to_name_somebody() {
    let (world, alice) = world();
    for (principals, status) in [(vec![], 501), (vec!["did:web:other.zz".to_string()], 403)] {
        for name in [CREATE, "At.Hailey.Cocoon.CREATEAGENT"] {
            let site = Site::of(World::over(world.server.store.standin_copy(), |config| {
                services(config);
                config.agent_principals = principals.clone();
            }));
            let (target, token) = (format!("/xrpc/{name}"), format!("Bearer {}", alice.token));
            let reply = site.answer(&Sent::post(&target, b"{}").header("Authorization", &token).header("Content-Type", "application/json"));
            assert_eq!((reply.status, dids(&site.world)), (status, 0), "{}", reply.text());
        }
    }
}

#[test]
fn nobody_who_is_off_or_down() {
    let (world, alice) = world();
    alice.post(&world, "com.atproto.server.deactivateAccount", "{}").ok();
    is_refused(&world, &ask(&alice.token, "{}"), 401, "AccountDeactivated", "Account is deactivated");
    world.ask(&Ask::poke("com.atproto.server.activateAccount").bearer(&alice.token)).ok();
    agent(&world, &alice, "{}");
    world.ask(&order(&alice.did, DOWN)).ok();
    is_refused(&world, &ask(&alice.token, "{}"), 401, "AccountTakedown", "Account has been taken down");
    let down = go(&world, &Ask::post("com.atproto.server.createSession", &format!(r#"{{"identifier":"{}","password":"alice-pass","allowTakendown":true}}"#, alice.did))).ok();
    is_refused(&world, &ask(&down.at("accessJwt"), "{}"), 400, "InvalidToken", "Bad token scope");
}

#[test]
fn no_code_is_needed_and_nothing_that_is_sent_says_whose_it_is() {
    let (mut world, alice) = world();
    let bob = account(&world, "bob").at("did");
    let more = format!(
        r#"{{"alsoKnownAs":["https://ident.link/agent-of/{bob}"],"principal":"{bob}","agentOf":"{bob}","did":"{bob}","email":"robot@example.com","password":"mine","inviteCode":"none","plcOp":{{}}}}"#
    );
    Arc::get_mut(&mut world.server).unwrap().config.invite_required = true;
    let made = agent(&world, &alice, &more);
    let did = made.at("did");
    assert!(did != bob && made.at("password") != "mine");
    assert_eq!(list(&operations(&world, &did)[0], "alsoKnownAs"), [format!("at://{}", made.at("handle")), format!("https://ident.link/agent-of/{}", alice.did)]);
    let number = world.server.store.account(&did).unwrap();
    assert_eq!((row(&world, number, b"g/of"), rows(&world, 0, "u/").len(), rows(&world, 0, "e/robot").len()), (Some(marked(&alice.did)), 0, 0));
}

#[test]
fn what_an_app_password_may_do() {
    let (world, alice) = world();
    for (name, password, is_privileged) in [("phone", "aaaa-bbbb-cccc-dddd", false), ("desk", "eeee-ffff-gggg-hhhh", true)] {
        app_password(&world, &alice.did, name, password, is_privileged);
        let token = go(&world, &sign_in(&alice.did, password)).ok().at("accessJwt");
        assert_eq!(go(&world, &ask(&token, "{}")).ok().at("endorsed"), "true");
    }
}

#[test]
fn what_an_app_needs() {
    let mut world = World::with(|config| {
        config.has_oauth = true;
        services(config);
    });
    pushes::publish(&world, APP);
    let did = pages::account(&world, "alice");
    world.trust(&[&did]);
    let rpc = format!("rpc:{CREATE}?aud=did:web:pds.test");
    let repo = format!("repo:{ENDORSEMENT}");
    let missing = |scope: &str| format!("Missing required scope \"{scope}\"");
    let creates = format!("repo:{ENDORSEMENT}?action=create");
    for (scope, lacks) in [
        (format!("atproto {rpc} {repo}"), None),
        (format!("atproto {rpc} {creates}"), None),
        (format!("atproto rpc:{CREATE}?aud=* {repo}"), None),
        (format!("atproto rpc?lxm=com.example.a&lxm={CREATE}&aud=* transition:generic"), None),
        // Only by its name
        ("atproto transition:generic".to_string(), Some(&rpc)),
        (format!("atproto rpc:*?aud=did:web:pds.test%23x {repo}"), Some(&rpc)),
        ("atproto".to_string(), Some(&rpc)),
        (format!("atproto {repo}"), Some(&rpc)),
        (format!("atproto {rpc}"), Some(&creates)),
        (format!("atproto {rpc} repo:{ENDORSEMENT}?action=update&action=delete"), Some(&creates)),
        (format!("atproto {rpc} repo:com.example.note"), Some(&creates)),
        (format!("atproto rpc:{CREATE}?aud=did:web:other.zz {repo}"), Some(&rpc)),
        (format!("atproto rpc:com.example.other?aud=* {repo}"), Some(&rpc)),
    ] {
        let ask = by(&world, &Ask::post(CREATE, "{}"), &allowed(&world, &scope));
        match lacks {
            None => assert_eq!(world.ask(&ask).ok().at("endorsed"), "true", "{scope}"),
            Some(lacks) => {
                let before = dids(&world);
                world.ask(&ask).is(403, "ScopeMissingError", &missing(lacks));
                assert_eq!(dids(&world), before);
            }
        }
    }
}

/// All that a program asks for that makes agents and lets them into a space of their own.
#[test]
fn an_app_that_makes_agents() {
    let mut world = World::with(|config| {
        config.has_oauth = true;
        services(config);
    });
    pushes::publish(&world, APP);
    crate::oauth::spaces::publish_type(&world, "com.example.lounge", &["com.example.presence"]);
    let did = pages::account(&world, "alice");
    world.trust(&[&did]);
    let scope = format!("atproto rpc:{CREATE}?aud=did:web:pds.test repo:{ENDORSEMENT} space:com.example.lounge?collection=com.example.presence&action=read&manage=create&manage=update");
    let app = format!("http://localhost?{}", form(&[("scope", &scope)]));
    let verifier = new_verifier();
    let uri = request_uri(&world, &app, &scope, &verifier);
    let page = pages::page(&world, &app, &uri).ok().text();
    assert!(page.contains("Make accounts on your server for programs, each of which says that it acts for you, and sign in to them"), "{page}");
    let answer = pages::allow_as(&world, &app, &uri, "alice.pds.test", "alice-pass");
    let token = exchange(&world, &Login { client: app, code: pages::code_in(&answer), verifier }).ok().at("access_token");
    let post = |nsid: &str, body: &str| go(&world, &by(&world, &Ask::post(nsid, body), &token)).ok();
    let made = post(CREATE, "{}");
    let space = post("com.atproto.space.createSpace", &format!(r#"{{"spaceType":"com.example.lounge","skey":"main","policy":{}}}"#, members(""))).at("space");
    post(PUT_MEMBERS, &format!(r#"{{"space":"{space}","members":[{{"did":"{}","read":true,"write":true}}]}}"#, made.at("did")));
    let robot = signed_in(&world, &made);
    let write = format!(r#"{{"space":"{space}","repo":"{}","collection":"com.example.presence","rkey":"self","record":{{"state":"online"}}}}"#, robot.did);
    robot.post(&world, crate::spaces::CREATE, &write).ok();
}

#[test]
fn what_is_no_handle_and_no_key() {
    let (world, alice) = world_with(|config| config.handle_domains.push(".example.org".into()));
    let ends = "an agent's handle ends in .pds.test or .example.org";
    for (body, name, message) in [
        (r#"{"handle":"robot.elsewhere.zz"}"#, "InvalidHandle", ends),
        (r#"{"handle":""}"#, "InvalidHandle", ends),
        (r#"{"handle":".pds.test"}"#, "InvalidHandle", ends),
        (r#"{"handle":"pds.test"}"#, "InvalidHandle", ends),
        (r#"{"handle":"a_b_c.pds.test"}"#, "InvalidHandle", ends),
        (r#"{"handle":"a.b.pds.test"}"#, "InvalidHandle", "Invalid characters in handle"),
        (r#"{"handle":"ab.pds.test"}"#, "InvalidHandle", "Handle too short"),
        (r#"{"handle":"abcdefghijklmnopqrstuvwxyz.pds.test"}"#, "InvalidHandle", "Handle too long"),
        (r#"{"handle":"admin.pds.test"}"#, "HandleNotAvailable", "Reserved handle"),
        (r#"{"handle":"ALICE.pds.test"}"#, "HandleNotAvailable", "Handle already taken: alice.pds.test"),
        (r#"{"handle":7}"#, "InvalidRequest", "handle has to be a text"),
        (r#"{"handle":null}"#, "InvalidRequest", "handle has to be a text"),
        (r#"{"recoveryKey":["x"]}"#, "InvalidRequest", "recoveryKey has to be a text"),
        ("[]", "InvalidRequest", "The body has to be a JSON object"),
    ] {
        is_refused(&world, &ask(&alice.token, body), 400, name, message);
    }
    let ours = world.server.config.rotation_key.public().to_did_key();
    for key in ["", "robot", "did:key:zzz", &ours] {
        let reply = go(&world, &ask(&alice.token, &format!(r#"{{"recoveryKey":"{key}"}}"#)));
        assert_eq!((reply.status, reply.at("error"), dids(&world)), (400, "InvalidRequest".into(), 1), "{key}");
    }
    assert_eq!(agent(&world, &alice, r#"{"handle":"robot.example.org"}"#).at("handle"), "robot.example.org");
}

#[test]
fn so_many_in_an_hour() {
    // Also where there are no other limits
    let (mut world, alice) = world_with(|config| config.agents_an_hour = 3);
    let bob = account(&world, "bob");
    world.trust(&[&alice.did, &bob.at("did")]);
    // What is refused before that costs nothing.
    go(&world, &ask(&alice.token, r#"{"handle":"alice.pds.test"}"#));
    for _ in 0..3 {
        agent(&world, &alice, "{}");
    }
    is_refused(&world, &ask(&alice.token, "{}"), 429, "RateLimitExceeded", "at most 3 agents an hour");
    go(&world, &ask(&bob.at("accessJwt"), "{}")).ok();
    // The directory never forgets a DID, so one that didn't come counts too.
    let walked = walk(&world, &ask(&bob.at("accessJwt"), "{}"), |_, stop| if stop.is_post() { Act::Answer(fetched(400, "no")) } else { Act::Go });
    assert_eq!(walked.reply.status, 500);
    go(&world, &ask(&bob.at("accessJwt"), "{}")).ok();
    is_refused(&world, &ask(&bob.at("accessJwt"), "{}"), 429, "RateLimitExceeded", "at most 3 agents an hour");
}

// ---- What an agent can't do

const IDENTITY: &str = "agent accounts can't change their identity";
const EMAIL: &str = "agent accounts can't change their email address";
const LEAVES: &str = "agent accounts can't move to another server";

/// Whatever would change who it is, by method.
fn attempts(did: &str) -> Vec<(Ask, &'static str)> {
    let identity = |method: &str| format!("com.atproto.identity.{method}");
    let auth = |more: &str| Ask::get("com.atproto.server.getServiceAuth", &format!("aud=did:web:other.zz{more}"));
    vec![
        (Ask::get(&identity("getRecommendedDidCredentials"), ""), IDENTITY),
        (Ask::poke(&identity("requestPlcOperationSignature")), IDENTITY),
        (Ask::post(&identity("signPlcOperation"), r#"{"token":"AAAAA-AAAAA","alsoKnownAs":[]}"#), IDENTITY),
        (Ask::post(&identity("submitPlcOperation"), r#"{"operation":{}}"#), IDENTITY),
        (Ask::post(&identity("updateHandle"), r#"{"handle":"other.pds.test"}"#), IDENTITY),
        (Ask::post(&identity("refreshIdentity"), &format!(r#"{{"identifier":"{did}"}}"#)), IDENTITY),
        (Ask::poke("com.atproto.server.requestEmailUpdate"), EMAIL),
        (Ask::post("com.atproto.server.updateEmail", r#"{"email":"mine@example.com"}"#), EMAIL),
        (auth("&lxm=com.atproto.server.createAccount"), LEAVES),
        (auth("&lxm=com.atproto.server.createaccount"), LEAVES),
        (auth(""), LEAVES),
        (Ask::post(CREATE, "{}"), "agents can't create agents"),
    ]
}

#[test]
fn an_agent_can_not_change_who_it_is() {
    let (mut world, alice) = world();
    let made = agent(&world, &alice, "{}");
    let robot = signed_in(&world, &made);
    // The operator's word doesn't help it either.
    world.trust(&[&alice.did, &robot.did]);
    for (name, password, is_privileged) in [("phone", "aaaa-bbbb-cccc-dddd", false), ("desk", "eeee-ffff-gggg-hhhh", true)] {
        app_password(&world, &robot.did, name, password, is_privileged);
    }
    let token = |password: &str| go(&world, &sign_in(&robot.did, password)).ok().at("accessJwt");
    let (phone, desk) = (token("aaaa-bbbb-cccc-dddd"), token("eeee-ffff-gggg-hhhh"));
    let mut count = 0;
    for (what, message) in attempts(&robot.did) {
        for (token, is_own) in [(&robot.token, true), (&phone, false), (&desk, false)] {
            let before = (operations(&world, &robot.did).len(), world.events().len(), dids(&world));
            let reply = go(&world, &what.clone().bearer(token));
            assert_eq!((operations(&world, &robot.did).len(), world.events().len(), dids(&world)), before, "{}", what.nsid);
            // Some of these take no app password from anybody.
            if is_own || reply.at("message") != "Bad token scope" {
                reply.is(403, "Forbidden", message);
                count += 1;
            }
        }
    }
    assert!(count > 25, "{count}");
    // Each method about the identity that takes a session is among them.
    let takes = |route: &&server::Route| route.nsid.starts_with("com.atproto.identity.") && !matches!(route.auth, server::Auth::None);
    for route in server::ROUTES.iter().filter(takes) {
        assert!(attempts("").iter().any(|(ask, _)| ask.nsid == route.nsid), "{}", route.nsid);
    }
    // What isn't about that it may have.
    robot.get(&world, "com.atproto.server.getServiceAuth", "aud=did:web:other.zz&lxm=com.example.read").ok();
    assert_eq!(mails::mails(&world), 0);
    // And its principal may do all of it.
    go(&world, &Ask::poke("com.atproto.identity.requestPlcOperationSignature").bearer(&alice.token)).ok();
    alice.get(&world, "com.atproto.server.getServiceAuth", "aud=did:web:other.zz&lxm=com.atproto.server.createAccount").ok();
}

#[test]
fn an_agents_app_can_not_either() {
    let mut world = World::with(|config| {
        config.has_oauth = true;
        services(config);
    });
    pushes::publish(&world, APP);
    let alice = account(&world, "alice");
    world.trust(&[&alice.at("did")]);
    let made = go(&world, &ask(&alice.at("accessJwt"), r#"{"handle":"robot.pds.test"}"#)).ok();
    world.trust(&[&alice.at("did"), &made.at("did")]);
    let all = "atproto transition:generic account:email?action=manage account:status?action=manage identity:* rpc:com.atproto.server.createAccount?aud=* rpc:at.hailey.cocoon.createAgent?aud=*";
    let app = format!("http://localhost?{}", form(&[("scope", all)]));
    let verifier = new_verifier();
    let uri = request_uri(&world, &app, all, &verifier);
    let answer = pages::allow_as(&world, &app, &uri, &made.at("handle"), &made.at("password"));
    let token = exchange(&world, &Login { client: app, code: pages::code_in(&answer), verifier }).ok().at("access_token");
    let mut count = 0;
    for (what, message) in attempts(&made.at("did")) {
        let reply = world.ask(&by(&world, &what, &token));
        // No app may change anybody's address.
        if message == EMAIL {
            assert_eq!(reply.status, 403);
            continue;
        }
        reply.is(403, "Forbidden", message);
        count += 1;
    }
    assert_eq!(count, 10);
    assert_eq!(operations(&world, &made.at("did")).len(), 1);
}

// ---- Addresses

#[test]
fn nobody_has_an_address_like_an_agents() {
    let (world, alice) = world();
    let robot = agent(&world, &alice, "{}").at("did");
    let refused = "This email address is not supported, please use a different email.";
    for email in ["robot@agents.invalid", "robot@Agents.Invalid", "a@b.agents.invalid", "a@agents\u{3002}invalid"] {
        let sign_up = format!(r#"{{"handle":"bob.pds.test","email":"{email}","password":"bob-pass"}}"#);
        is_refused(&world, &Ask::post("com.atproto.server.createAccount", &sign_up), 400, "InvalidRequest", refused);
        is_refused(&world, &update(&alice.token, email, ""), 400, "InvalidRequest", refused);
        let set = |did: &str, email: &str| Ask::post("com.atproto.admin.updateAccountEmail", &format!(r#"{{"account":"{did}","email":"{email}"}}"#)).admin();
        is_refused(&world, &set(&alice.did, email), 400, "InvalidRequest", refused);
        is_refused(&world, &set(&robot, "robot@example.com"), 400, "InvalidRequest", "agent accounts have no email address");
    }
    // Those are somebody's.
    go(&world, &update(&alice.token, "alice@myagents.invalid", "")).ok();
    let sign_up = r#"{"handle":"bob.pds.test","email":"bob@agents.invalid.com","password":"bob-pass"}"#;
    go(&world, &Ask::post("com.atproto.server.createAccount", sign_up)).ok();
}

/// A program from before knows nothing of agents, and let this one have an address.
#[test]
fn no_mail_goes_to_an_agent() {
    let (world, alice) = world();
    let made = agent(&world, &alice, "{}");
    let robot = signed_in(&world, &made);
    let number = world.server.store.account(&robot.did).unwrap();
    let message = |did: &str| Ask::post("com.atproto.admin.sendEmail", &format!(r#"{{"recipientDid":"{did}","content":"hello","senderDid":"did:web:pds.test"}}"#)).admin();
    let deletion = || Ask::poke("com.atproto.server.requestAccountDelete").bearer(&robot.token);
    let confirmation = || Ask::poke("com.atproto.server.requestEmailConfirmation").bearer(&robot.token);
    for ask in [message(&robot.did), deletion(), confirmation()] {
        go(&world, &ask).is(400, "InvalidRequest", "account does not have an email address");
    }
    change(&world, &robot.did, |account| account.email = Some("robot@example.com".into()));
    let email = [&number.to_be_bytes()[..], robot.did.as_bytes()].concat();
    super::steps::put(&world, 0, vec![(b"e/robot@example.com".to_vec(), Some(email))]);
    for ask in [message(&robot.did), deletion(), confirmation(), request_reset("robot@example.com")] {
        go(&world, &ask).is(400, "InvalidRequest", "agent accounts have no email address");
    }
    assert_eq!(mails::mails(&world), 0);
    go(&world, &message(&alice.did)).ok();
    assert_eq!(mails::mails(&world), 1);
}

/// The same one let it change that address again without a code, and the one before would hear of it.
#[test]
fn no_warning_goes_to_an_agent() {
    let (world, alice) = world();
    let made = agent(&world, &alice, "{}");
    let robot = signed_in(&world, &made);
    let number = world.server.store.account(&robot.did).unwrap();
    let mark = |value: Option<Vec<u8>>| super::steps::put(&world, number, vec![(b"g/of".to_vec(), value)]);
    for is_agent in [true, false] {
        mark(None);
        change(&world, &robot.did, |account| (account.email, account.readdressed) = (Some("first@example.com".into()), None));
        go(&world, &update(&robot.token, if is_agent { "second@example.com" } else { "third@example.com" }, "")).ok();
        assert_eq!(rows(&world, 0, "y/").len(), 1);
        if is_agent {
            mark(Some(marked(&alice.did)));
        }
        let sent = std::cell::Cell::new(0);
        server::sweep_warnings(&world.server, crate::world::now_ms(), &|question| {
            sent.set(sent.get() + 1);
            super::steps::answer(&world, &question)
        });
        assert_eq!((sent.get(), rows(&world, 0, "y/").len()), (i32::from(!is_agent), 0));
    }
}

// ---- Whatever goes wrong

/// Whatever happens at any moment: a DID has an account and its principal's record, or neither, and then it ends.
#[test]
fn an_agent_comes_with_its_record_or_not_at_all() {
    let (first, alice) = world();
    let usual = walk(&first, &ask(&alice.token, "{}"), |_, _| Act::Go);
    assert_eq!(usual.names(), ["make", "POST plc.test"]);
    let conflicts = |world: &World, count: usize| world.server.store.standin_conflicts(count as _);
    let mut seen = (0, 0);
    for at in 0..usual.stops.len() {
        for trouble in ["none", "refused", "full", "1", "41", "unreachable", "500", "404", "her write", "her password", "her takedown", "she is off", "her key"] {
            let (world, alice) = world();
            let mut is_possible = true;
            let walked = walk(&world, &ask(&alice.token, "{}"), |number, stop| {
                if number != at {
                    return Act::Go;
                }
                let is_fetch = matches!(stop, Stop::Fetch(_));
                match trouble {
                    "none" => {}
                    "refused" => return Act::Refuse,
                    "full" => world.server.store.standin_full(true),
                    "1" | "41" => conflicts(&world, trouble.parse().unwrap()),
                    "unreachable" if is_fetch => return Act::Answer(Err(Failure::Other)),
                    "500" | "404" if is_fetch => return Act::Answer(fetched(trouble.parse().unwrap(), "{}")),
                    "unreachable" | "500" | "404" => is_possible = false,
                    "her write" => {
                        let body = format!(r#"{{"repo":"{}","collection":"{NOTE}","record":{{}}}}"#, alice.did);
                        alice.post(&world, "com.atproto.repo.createRecord", &body).ok();
                    }
                    "her password" => drop(go(&world, &Ask::post("com.atproto.admin.updateAccountPassword", &format!(r#"{{"did":"{}","password":"another"}}"#, alice.did)).admin()).ok()),
                    "her takedown" => drop(world.ask(&order(&alice.did, DOWN)).ok()),
                    "she is off" => drop(alice.post(&world, "com.atproto.server.deactivateAccount", "{}").ok()),
                    _ => {
                        let number = world.server.store.account(&alice.did).unwrap();
                        let same = row(&world, number, b"k/sign");
                        super::steps::put(&world, number, vec![(b"k/sign".to_vec(), same)]);
                    }
                }
                Act::Go
            });
            let what = format!("{trouble} at {}", usual.names()[at]);
            let is_fine = !is_possible || matches!(trouble, "none" | "1" | "her write" | "her key");
            assert_eq!(walked.reply.status == 200, is_fine, "{what}: {}", walked.reply.text());
            if !orphans(&world).is_empty() {
                settle(&world);
            }
            assert_settled(&world, &what);
            // The first one is Alice herself.
            let agents: Vec<String> = world.net.lock().unwrap().plc.keys().filter(|did| **did != alice.did).cloned().collect();
            assert_eq!(world.server.store.accounts_after(None, 10).len(), 1 + usize::from(is_fine), "{what}");
            for did in &agents {
                let record = endorsement(&world, &alice.did, did);
                assert_eq!((record.status == 200, world.server.store.account(did).is_some()), (is_fine, is_fine), "{what}");
            }
            if is_fine {
                assert_eq!((walked.reply.at("endorsed"), agents.len()), ("true".into(), 1), "{what}");
                signed_in(&world, &walked.reply);
                seen.0 += 1;
            } else {
                seen.1 += agents.len();
            }
        }
    }
    // Those that the directory had, and that ended
    assert!(seen.0 >= 8 && seen.1 >= 4, "{seen:?}");
}

/// The process dies after the directory has the DID.
#[test]
fn a_process_that_ends_halfway_leaves_neither() {
    let (mut world, alice) = world();
    let mut job = super::steps::ready(&world, &ask(&alice.token, "{}"), 1);
    let Step::Publish(_, question) = job.run(&world.server, Reads::Cached) else { panic!("nothing goes out") };
    super::steps::answer(&world, &question).unwrap();
    drop(job);
    let did = orphans(&world)[0].0.clone();
    world.restart(|_| ());
    world.trust(&[&alice.did]);
    assert!(world.server.store.account(&did).is_none() && endorsement(&world, &alice.did, &did).status == 400);
    // As after any sign-up that ended so: nobody can tell this from a copy of the data, so it's the operator who says what becomes of it.
    assert!(server::unclear_orphans(&world.server).is_some_and(|line| line.contains(&did)));
    let made = agent(&world, &alice, "{}");
    assert_eq!((made.at("endorsed"), made.at("did") != did), ("true".into(), true));
}

/// The principal's repository is full: the account is there, and she can write the record when there is room again.
#[test]
fn an_agent_without_its_record() {
    let (mut world, alice) = world();
    Arc::get_mut(&mut world.server).unwrap().config.account_data = 10;
    let before = kinds(&world).len();
    let made = agent(&world, &alice, "{}");
    let did = made.at("did");
    assert_eq!((made.at("endorsed"), made.has("endorsement"), endorsement(&world, &alice.did, &did).status), ("false".into(), false, 400));
    assert!(kinds(&world)[before..].iter().all(|event| event.1 == did));
    assert_settled(&world, "an agent without its record");
    Arc::get_mut(&mut world.server).unwrap().config.account_data = 3_000_000_000;
    signed_in(&world, &made);
    let body = format!(r#"{{"repo":"{}","collection":"{ENDORSEMENT}","rkey":"{did}","record":{{"$type":"{ENDORSEMENT}","agent":"{did}"}}}}"#, alice.did);
    alice.post(&world, "com.atproto.repo.putRecord", &body).ok();
    assert_eq!(endorsement(&world, &alice.did, &did).ok().at("value/agent"), did);
}

/// Her other writes come first each time. The DID doesn't end for that: the agent comes without the record.
#[test]
fn she_writes_all_the_time() {
    for (count, is_endorsed) in [(29, true), (30, false), (39, false)] {
        let (world, alice) = world();
        let walked = walk(&world, &ask(&alice.token, "{}"), |_, stop| {
            if stop.is_post() {
                world.server.store.standin_conflicts(count);
            }
            Act::Go
        });
        let made = walked.reply.ok();
        assert_eq!((made.at("endorsed"), made.has("endorsement")), (is_endorsed.to_string(), is_endorsed), "{count}");
        assert_eq!(endorsement(&world, &alice.did, &made.at("did")).status == 200, is_endorsed);
        assert_settled(&world, "she writes all the time");
        assert_eq!(operations(&world, &made.at("did")).len(), 1);
        signed_in(&world, &made);
    }
}

/// Of those that one principal asks for at once each has its turn, so none is sent to the directory whose record comes too late. What else she writes doesn't wait, nor does another principal.
#[test]
fn one_after_the_other() {
    let (mut world, alice) = world();
    let bob = account(&world, "bob");
    world.trust(&[&alice.did, &bob.at("did")]);
    let run = |job: &mut server::Job| job.run(&world.server, Reads::Wait);
    let waits = |job: &mut server::Job| matches!(run(job), Step::Join(name) if name == format!("agents of {}", alice.did));
    let named = r#"{"handle":"robot.pds.test"}"#;
    let mut second = ask(&alice.token, named).job();
    let mut made = None;
    let walked = walk(&world, &ask(&alice.token, named), |_, stop| {
        if stop.is_post() {
            let before = dids(&world);
            // However often it has to wait anew
            assert!((0..20).all(|_| waits(&mut second)) && waits(&mut ask(&alice.token, "{}").job()));
            assert_eq!(dids(&world), before);
            made = Some(go(&world, &ask(&bob.at("accessJwt"), "{}")).ok());
            let body = format!(r#"{{"repo":"{}","collection":"{NOTE}","record":{{"text":"meanwhile"}}}}"#, alice.did);
            alice.post(&world, "com.atproto.repo.createRecord", &body).ok();
        }
        Act::Go
    });
    for (made, principal) in [(walked.reply.ok(), &alice.did), (made.unwrap(), &bob.at("did"))] {
        assert_eq!(made.at("endorsed"), "true");
        assert_eq!(endorsement(&world, principal, &made.at("did")).ok().at("value/agent"), made.at("did"));
    }
    // It looks anew: the name is taken by now.
    let Step::Answer(response) = run(&mut second) else { panic!("it isn't its turn") };
    crate::world::reply(response).is(400, "HandleNotAvailable", "Handle already taken: robot.pds.test");
    assert_settled(&world, "one after the other");
}

/// The next one goes on whatever became of the one before: refused before or by the directory, ended with its DID, or lost.
#[test]
fn whoever_ends_lets_the_next_one_on() {
    let (world, alice) = world();
    for count in 0..=1 {
        drop(super::steps::ready(&world, &ask(&alice.token, "{}"), count));
        agent(&world, &alice, "{}");
    }
    is_refused(&world, &ask(&alice.token, r#"{"handle":"alice.pds.test"}"#), 400, "HandleNotAvailable", "Handle already taken: alice.pds.test");
    agent(&world, &alice, "{}");
    for answer in [fetched(400, "no"), Err(Failure::Other)] {
        let walked = walk(&world, &ask(&alice.token, "{}"), |_, stop| if stop.is_post() { Act::Answer(answer.clone()) } else { Act::Go });
        assert_eq!(walked.reply.status, 500);
        agent(&world, &alice, "{}");
    }
}

/// Its principal has the password and nothing else, so a key would put them out. One that came with a program that doesn't know agents can go.
#[test]
fn an_agent_gets_no_yubikey() {
    let (world, alice) = world_with(|config| (config.has_oauth, config.yubico) = (true, yubikeys::yubico()));
    let made = agent(&world, &alice, "{}");
    let number = world.server.store.account(&made.at("did")).unwrap();
    let page = |touch: &str| yubikeys::shown_to(&world, &made.at("handle"), &made.at("password"), touch);
    let mut key = yubikeys::new_key(&world, 1);
    let refused = |ticket: &str, touch: &str| pages::says(&yubikeys::add(&world, ticket, touch, "mine"), 403, "This is the account of an automated agent, and those can't have a YubiKey.");
    refused(&yubikeys::ticket(&page("")), &key.touch());
    assert_eq!(row(&world, number, b"y/"), None);
    signed_in(&world, &made);

    super::steps::put(&world, number, vec![(b"g/of".to_vec(), None)]);
    assert_eq!(yubikeys::add(&world, &yubikeys::ticket(&page("")), &key.touch(), "mine").status, 200);
    super::steps::put(&world, number, vec![(b"g/of".to_vec(), Some(marked(&alice.did)))]);
    assert_ne!(go(&world, &sign_in(&made.at("did"), &made.at("password"))).status, 200);
    let ticket = yubikeys::ticket(&page(&key.touch()));
    refused(&ticket, &yubikeys::new_key(&world, 2).touch());
    assert_eq!(yubikeys::remove(&world, &ticket, &key).status, 200);
    signed_in(&world, &made);
}
