//! Accounts that are turned off and on, and takedowns of accounts, records and blobs.

use super::sessions::{account, app_password, go, is_down, is_revoked, number_of, refresh, sign_in};
use super::mails::{confirm, mailed, request_reset, reset, token, update};
use super::signup::moving;
use super::steps::{Act, Stranger, alone, change, fetched, row, rows, text, walk};
use super::warnings::sweep_for_code;
use crate::world::{Ask, Reply, World, dig, document as document_of, now_ms};
use cbor::Value;
use curve::{Curve, SecretKey};
use server::{Failure, Job, Step};
use store::Reads;

const UPDATE: &str = "com.atproto.admin.updateSubjectStatus";
const DEACTIVATE: &str = "com.atproto.server.deactivateAccount";
const ACTIVATE: &str = "com.atproto.server.activateAccount";
const RECORD: &str = "com.example.note/a";

// ---- What others hear

/// Events from this one on, each in a line, such as `#account deactivated` or `#sync 3l...`.
#[track_caller]
pub fn news(world: &World, did: &str, from: usize) -> Vec<String> {
    let of = |event: &Value, name: &str| match event.get(name) {
        Some(Value::Text(text)) => text.clone(),
        Some(Value::Bool(flag)) => flag.to_string(),
        _ => "none".into(),
    };
    let events = world.events().split_off(from);
    let line = |(kind, event): (String, Value)| {
        assert_eq!(of(&event, if kind == "#commit" { "repo" } else { "did" }), did);
        let time = of(&event, "time");
        assert!(syntax::is_datetime(time.as_bytes()));
        match kind.as_str() {
            "#account" if of(&event, "active") == "true" => format!("#account {}", of(&event, "status").replace("none", "active")),
            "#account" => format!("#account {}", of(&event, "status")),
            "#identity" => format!("#identity {}", of(&event, "handle")),
            "#sync" => format!("#sync {}", of(&event, "rev")),
            _ => kind,
        }
    };
    events.into_iter().map(line).collect()
}

/// The account, its access token and its DID.
fn alice(world: &World) -> (Reply, String, String) {
    let made = account(world, "alice");
    let (token, did) = (made.at("accessJwt"), made.at("did"));
    (made, token, did)
}

fn status(world: &World, did: &str) -> String {
    let reply = world.ask(&Ask::get("com.atproto.admin.getSubjectStatus", &format!("did={did}")).admin()).ok();
    assert_eq!((reply.at("subject/$type"), reply.at("subject/did")), ("com.atproto.admin.defs#repoRef".into(), did.into()));
    let down = if reply.at("takedown/applied") == "true" { reply.at("takedown/ref") } else { "up".into() };
    assert_eq!(reply.has("takedown/ref"), down != "up");
    format!("{down}, {}", if reply.at("deactivated/applied") == "true" { "off" } else { "on" })
}

fn write(token: &str, did: &str) -> Ask {
    let body = format!(r#"{{"repo":"{did}","collection":"com.example.note","record":{{"$type":"com.example.note"}}}}"#);
    Ask::post("com.atproto.repo.createRecord", &body).bearer(token)
}

fn head(world: &World, did: &str) -> store::Head {
    let number = world.server.store.account(did).unwrap();
    world.server.store.view(number, Reads::Wait).unwrap().head().unwrap()
}

/// What the admin says to an account: `takedown` and `deactivated` as JSON, if any.
pub fn order(did: &str, more: &str) -> Ask {
    let subject = format!(r#""subject":{{"$type":"com.atproto.admin.defs#repoRef","did":"{did}"}}"#);
    Ask::post(UPDATE, &format!("{{{subject}{}{more}}}", if more.is_empty() { "" } else { "," })).admin()
}

pub const DOWN: &str = r#""takedown":{"applied":true,"ref":"case 7"}"#;
pub const UP: &str = r#""takedown":{"applied":false}"#;
const OFF: &str = r#""deactivated":{"applied":true}"#;
const ON: &str = r#""deactivated":{"applied":false}"#;

// ---- By the owner

#[test]
fn an_account_that_is_off() {
    let world = World::new();
    let (made, token, did) = alice(&world);
    let number = number_of(&world, &made);
    world.ask(&write(&token, &did)).ok();
    let from = world.events().len();

    let off = |body: &str| {
        let reply = world.ask(&Ask::post(DEACTIVATE, body).bearer(&token)).ok();
        assert_eq!((reply.body.len(), reply.headers.get("content-type")), (0, None));
        server::Account::read(&row(&world, number, b"a/").unwrap()).unwrap()
    };
    let start = now_ms();
    let first = off(r#"{"deleteAfter":"2030-01-01T00:00:00.000Z"}"#);
    assert!(first.deactivated.is_some_and(|at| (start..=now_ms()).contains(&at)));
    assert_eq!(first.delete_after, Some(1_893_456_000_000));

    // Others don't see it, and it can't change.
    let get = |nsid: &str, query: &str| world.ask(&Ask::get(nsid, &query.replace("DID", &did)));
    let gone = format!("Repo has been deactivated: {did}");
    get("com.atproto.sync.getLatestCommit", "did=DID").is(400, "RepoDeactivated", &gone);
    get("com.atproto.sync.getRepo", "did=DID").is(400, "RepoDeactivated", &gone);
    get("com.atproto.identity.resolveHandle", "handle=alice.pds.test").is(400, "HandleNotFound", "Unable to resolve handle");
    let shown = get("com.atproto.sync.getRepoStatus", "did=DID").ok();
    assert_eq!((shown.at("active"), shown.at("status"), shown.has("rev")), ("false".into(), "deactivated".into(), false));
    world.ask(&write(&token, &did)).is(401, "AccountDeactivated", "Account is deactivated");
    // Its owner does, may bring blobs, and may still sign in.
    world.ask(&Ask::get("com.atproto.sync.getLatestCommit", &format!("did={did}")).bearer(&token)).ok();
    world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"hello").bearer(&token)).ok();
    let session = go(&world, &sign_in("alice.pds.test", "alice-pass")).ok();
    assert_eq!((session.at("active"), session.at("status")), ("false".into(), "deactivated".into()));
    let renewed = go(&world, &refresh(&made.at("refreshJwt"))).ok();
    assert_eq!(renewed.at("status"), "deactivated");

    // Once more, and now for as long as it likes. Nobody else has to hear of that.
    let second = off("{}");
    assert_eq!((second.deactivated, second.delete_after), (first.deactivated, None));
    assert_eq!(news(&world, &did, from), ["#account deactivated"]);
    // And once more changes nothing, so nothing is written.
    let submits = world.server.store.standin_submits();
    assert!(off("{}").write() == second.write());
    assert_eq!(world.server.store.standin_submits(), submits);
    assert_eq!(status(&world, &did), "up, off");
}

#[test]
fn an_account_that_is_on_again() {
    let world = World::new();
    let (_, token, did) = alice(&world);
    world.ask(&Ask::post(DEACTIVATE, r#"{"deleteAfter":"2030-01-01T00:00:00Z"}"#).bearer(&token)).ok();
    let from = world.events().len();
    let on = walk(&world, &Ask::poke(ACTIVATE).bearer(&token), |_, _| Act::Go);
    assert_eq!((on.reply.status, on.reply.body.len()), (200, 0));
    assert_eq!(on.names(), ["GET plc.test"]);
    let number = world.server.store.account(&did).unwrap();
    let account = server::Account::read(&row(&world, number, b"a/").unwrap()).unwrap();
    assert_eq!((account.deactivated, account.delete_after, account.status()), (None, None, None));

    let rev = head(&world, &did).rev.to_text();
    let all = ["#account active".to_string(), "#identity alice.pds.test".into(), format!("#sync {rev}")];
    assert_eq!(news(&world, &did, from), all);
    // The commit itself is in the last, and nothing else.
    let Some(Value::Bytes(car)) = world.events().pop().unwrap().1.get("blocks").cloned() else { panic!("no blocks") };
    let commit = world.ask(&Ask::get("com.atproto.sync.getBlocks", &format!("did={did}&cids={}", head(&world, &did).commit.to_text()))).ok();
    assert!(car.ends_with(&commit.body[commit.body.len() - 100..]));

    // Once more changes nothing, so nobody hears anything. What is wrong with the document is still said.
    let submits = world.server.store.standin_submits();
    world.ask(&Ask::poke(ACTIVATE).bearer(&token)).ok();
    let moved = walk(&world, &Ask::poke(ACTIVATE).bearer(&token), |_, _| data(&world, &did, "https://pds.test", "https://other.zz"));
    moved.reply.is(400, "InvalidRequest", HOME);
    assert_eq!((world.server.store.standin_submits(), news(&world, &did, from)), (submits, all.to_vec()));
    // An operator can have them sent again.
    world.ask(&order(&did, ON)).ok();
    assert_eq!(news(&world, &did, from + 3), all);
    world.ask(&write(&token, &did)).ok();
    world.ask(&Ask::get("com.atproto.identity.resolveHandle", "handle=alice.pds.test")).ok();
}

/// The server that an account comes from says at nearly the same moment that it is off there, and that may be what others hear last.
#[test]
fn others_hear_a_minute_later_that_it_is_on() {
    const SOON: u64 = 60_000;
    let world = World::new();
    let (_, token, did) = alice(&world);
    let number = world.server.store.account(&did).unwrap();
    let from = std::cell::Cell::new(world.events().len());
    let off = || world.ask(&Ask::post(DEACTIVATE, "{}").bearer(&token)).ok();
    let on = || walk(&world, &Ask::poke(ACTIVATE).bearer(&token), |_, _| Act::Go).reply.ok();
    // What others heard since the last time, once this has looked at that moment, and whether something is still to be said
    let heard = |now: u64| {
        if now > 0 {
            server::sweep_again(&world.server, now);
        }
        // What others hear of an account goes with it, but for that it's gone.
        from.set(from.get().min(world.events().len()));
        let all = news(&world, &did, from.get());
        from.set(from.get() + all.len());
        (all, row(&world, 0, format!("w/{number:08x}").as_bytes()).is_some())
    };
    let all = || vec!["#account active".to_string(), "#identity alice.pds.test".into(), format!("#sync {}", head(&world, &did).rev.to_text())];

    // Who has always been here isn't said to be here.
    on();
    assert_eq!(heard(now_ms() + 2 * SOON), (vec![], false));

    off();
    on();
    assert_eq!((heard(0).0.len(), heard(now_ms() + SOON - 5000)), (4, (vec![], true)));
    // With what it has written since.
    world.ask(&write(&token, &did)).ok();
    heard(0);
    assert_eq!(heard(now_ms() + SOON), (all(), false));
    assert_eq!(heard(now_ms() + 9 * SOON), (vec![], false));

    // A row from a clock that was a year ahead waits for nobody.
    off();
    on();
    assert_eq!(heard(now_ms() - 365 * 24 * 3_600_000).1, false);

    // It counts from the last time.
    off();
    on();
    std::thread::sleep(std::time::Duration::from_millis(50));
    let first = now_ms();
    off();
    on();
    heard(0);
    assert_eq!(heard(first + SOON - 1), (vec![], true));
    assert_eq!(heard(now_ms() + SOON), (all(), false));

    // Whatever has happened to it meanwhile, nobody hears that it is on if it isn't.
    for end in [Ask::post(DEACTIVATE, "{}").bearer(&token), order(&did, DOWN), Ask::post("com.atproto.admin.deleteAccount", &format!(r#"{{"did":"{did}"}}"#)).admin()] {
        let session = go(&world, &sign_in("alice.pds.test", "alice-pass")).ok().at("accessJwt");
        world.ask(&Ask::post(DEACTIVATE, "{}").bearer(&session)).ok();
        walk(&world, &Ask::poke(ACTIVATE).bearer(&session), |_, _| Act::Go).reply.ok();
        world.ask(&end).ok();
        assert!(heard(0).1);
        assert_eq!(heard(now_ms() + SOON), (vec![], false));
        if end.body == order(&did, DOWN).body {
            world.ask(&order(&did, UP)).ok();
        }
    }
}

/// Once the DID names another server, that one's news count, and events of two servers come in no order.
#[test]
fn an_account_that_has_moved_goes_off_without_a_word() {
    let world = World::with(|config| config.hostnames_before = vec!["old.test".into()]);
    let (_, token, did) = alice(&world);
    let off = Ask::post(DEACTIVATE, "{}").bearer(&token);
    let on = || walk(&world, &Ask::poke(ACTIVATE).bearer(&token), |_, _| Act::Go).reply.ok();
    // The DID's document, with one text in the place of another
    let document = |old: &str, new: &str| {
        let body = document_of(&did, world.net.lock().unwrap().plc[&did].last().unwrap());
        assert!(body.contains(old), "no {old} in {body}");
        Act::Answer(fetched(200, &body.replace(old, new)))
    };
    let from = world.events().len();
    let walked = walk(&world, &off, |_, _| document("https://pds.test", "https://other.zz"));
    assert_eq!((walked.reply.status, walked.reply.body.len(), walked.names()), (200, 0, vec!["GET plc.test".to_string()]));
    assert_eq!((status(&world, &did), news(&world, &did, from).len()), ("up, off".into(), 0));
    // It is off all the same.
    world.ask(&write(&token, &did)).is(401, "AccountDeactivated", "Account is deactivated");
    // Whoever can't find out where the account is says it, also when there is no place to ask.
    for answer in [
        Act::Go,
        document("AtprotoPersonalDataServer", "AnotherServer"),
        // Where this server was before is no other one.
        document("https://pds.test", "https://old.test"),
        Act::Answer(fetched(200, "{")),
        Act::Answer(fetched(404, "{}")),
        Act::Answer(fetched(410, "{}")),
        Act::Answer(fetched(500, "{}")),
        Act::Answer(Err(Failure::Other)),
        Act::Answer(Err(Failure::NoSuchName)),
        Act::Refuse,
    ] {
        on();
        let from = world.events().len();
        let mut answer = Some(answer);
        walk(&world, &off, |_, _| answer.take().expect("one question")).reply.ok();
        assert_eq!((status(&world, &did), news(&world, &did, from)), ("up, off".into(), vec!["#account deactivated".to_string()]));
    }
    // An operator turns it off with a word, and nobody is asked.
    on();
    let from = world.events().len();
    walk(&world, &order(&did, OFF), |_, _| panic!("somebody is asked")).reply.ok();
    assert_eq!(news(&world, &did, from), ["#account deactivated"]);
}

/// The answer of the PLC directory for this account, with one text in the place of another.
fn data(world: &World, did: &str, old: &str, new: &str) -> Act {
    let (_, body) = world.net.lock().unwrap().aside(&server::Question::get(format!("https://plc.test/{}/data", did.replace(':', "%3A")))).unwrap();
    assert!(body.contains(old), "no {old} in {body}");
    Act::Answer(fetched(200, &body.replace(old, new)))
}

const KEYS: &str = "Server rotation key not included in PLC DID data";
const HOME: &str = "DID document atproto_pds service endpoint does not match PDS public url";
const SIGNER: &str = "DID document verification method does not match expected signing key";

#[test]
fn a_did_that_leads_elsewhere() {
    let world = World::new();
    let (_, token, did) = alice(&world);
    world.ask(&Ask::post(DEACTIVATE, "{}").bearer(&token)).ok();
    let before = (world.events().len(), world.server.store.standin_submits());
    let operation = world.net.lock().unwrap().plc[&did][0].clone();
    let ours = dig(&operation, "rotationKeys/0").unwrap().text().unwrap().to_string();
    let signing = text(&operation, "verificationMethods/atproto");
    let kem = text(&operation, "verificationMethods/atproto_kem");
    // What it says, and what is wrong with that. The first thing counts.
    let cases = [
        (ours.as_str(), kem.as_str(), KEYS),
        ("\"rotationKeys\"", "\"others\"", KEYS),
        ("https://pds.test", "https://pds.tes", HOME),
        ("https://pds.test", "https://pds.test/", HOME),
        ("https://pds.test", "http://pds.test", HOME),
        ("\"services\"", "\"others\"", HOME),
        ("\"atproto_pds\"", "\"atproto_labeler\"", HOME),
        (signing.as_str(), kem.as_str(), SIGNER),
        ("\"atproto\"", "\"another\"", SIGNER),
        ("\"verificationMethods\"", "\"others\"", SIGNER),
    ];
    let activate = Ask::poke(ACTIVATE).bearer(&token);
    let by_admin = order(&did, ON);
    for (old, new, message) in cases {
        for ask in [&activate, &by_admin] {
            walk(&world, ask, |_, _| data(&world, &did, old, new)).reply.is(400, "InvalidRequest", message);
        }
    }
    // All of it is wrong.
    walk(&world, &activate, |_, _| Act::Answer(fetched(200, "{}"))).reply.is(400, "InvalidRequest", KEYS);
    let unregistered = format!("DID not registered: {did}");
    for (answer, status, name, message) in [
        (fetched(404, "{}"), 400, "InvalidRequest", unregistered.as_str()),
        (fetched(410, "{}"), 400, "InvalidRequest", "Could not resolve DID"),
        (fetched(404, r#"{"message":"DID not available: x"}"#), 400, "InvalidRequest", "Could not resolve DID"),
        (fetched(500, "{}"), 500, "InternalServerError", "Internal Server Error"),
        (fetched(200, "{"), 500, "InternalServerError", "Internal Server Error"),
        (Err(Failure::Other), 500, "InternalServerError", "Internal Server Error"),
        (Err(Failure::NoSuchName), 500, "InternalServerError", "Internal Server Error"),
    ] {
        walk(&world, &activate, |_, _| Act::Answer(answer.clone())).reply.is(status, name, message);
    }
    assert_eq!((world.events().len(), world.server.store.standin_submits()), before);
    assert_eq!(status(&world, &did), "up, off");

    // One that is gone needs no directory.
    let number = world.server.store.account(&did).unwrap();
    let mut batch = empty();
    batch.deletions.push(number);
    assert!(world.server.store.submit(batch).is_ok());
    let nobody = |_: usize, _: &super::steps::Stop| -> Act { panic!("somebody is asked") };
    walk(&world, &activate, nobody).reply.is(400, "AccountNotFound", "user not found");
    walk(&world, &by_admin, nobody).reply.is(400, "AccountNotFound", "user not found");
    world.ask(&Ask::post(DEACTIVATE, "{}").bearer(&token)).is(400, "InvalidRequest", "Account not found");
    world.ask(&order(&did, OFF)).is(400, "InvalidRequest", "Account not found");
}

const CREDENTIALS: &str = "com.atproto.identity.getRecommendedDidCredentials";

/// The key that this server signs an account's commits with, as a `did:key`.
fn signing_key(world: &World, did: &str) -> String {
    let secret = row(world, world.server.store.account(did).unwrap(), b"k/sign").unwrap();
    SecretKey::from_bytes(Curve::K256, secret[1..].try_into().unwrap()).unwrap().public().to_did_key()
}

fn empty() -> store::Batch {
    store::Batch { expect: Vec::new(), accounts: Vec::new(), commits: Vec::new(), meta: Vec::new(), deletions: Vec::new(), events: Vec::new() }
}

/// The document of somebody who brings a DID to us, once it says that they live here.
fn arrives(world: &World, stranger: &Stranger, home: &str) {
    let key = signing_key(world, &stranger.did);
    let mut net = world.net.lock().unwrap();
    let Some(Ok((_, body))) = net.pages.get_mut(&stranger.url()) else { panic!("no document") };
    let old = body.split("Multibase\":\"").nth(1).unwrap().split('"').next().unwrap().to_string();
    *body = body.replace(&old, key.strip_prefix("did:key:").unwrap());
    let service = format!(r##""service":[{{"id":"#atproto_pds","type":"AtprotoPersonalDataServer","serviceEndpoint":"{home}"}}],"verificationMethod""##);
    *body = body.replace("\"verificationMethod\"", &service);
}

/// Gives them a did:web, with the same document.
fn move_page(world: &World, stranger: &Stranger, host: &str) -> String {
    let mut net = world.net.lock().unwrap();
    let (status, body) = net.pages.remove(&stranger.url()).unwrap().unwrap();
    let did = format!("did:web:{host}");
    net.pages.insert(format!("https://{host}/.well-known/did.json"), Ok((status, body.replace(&stranger.did, &did))));
    did
}

#[test]
fn somebody_who_moves_here_with_a_did_web() {
    let world = World::new();
    let mut stranger = Stranger::new(&world, "alice");
    let url = "https://alice.example.zz/.well-known/did.json";
    stranger.did = move_page(&world, &stranger, "alice.example.zz");

    let made = go(&world, &moving(&stranger, "")).ok();
    let token = made.at("accessJwt");
    assert!(!made.at("didDoc/id").is_empty());
    assert_eq!(world.events().len(), 0);
    let activate = Ask::poke(ACTIVATE).bearer(&token);
    let on = |answer: Act| {
        let mut answer = Some(answer);
        let walked = walk(&world, &activate, |_, _| answer.take().expect("one question"));
        assert_eq!(walked.names(), ["GET alice.example.zz"]);
        walked.reply
    };
    on(Act::Go).is(400, "InvalidRequest", HOME);
    // If the site doesn't answer we know nothing, and don't take the document from before for what it says now.
    on(Act::Answer(Err(Failure::Other))).is(500, "InternalServerError", "Internal Server Error");
    let document = |kind: &str, home: &str, key: &str| {
        format!(
            r##"{{"id":"{0}","verificationMethod":[{{"id":"#atproto","type":"Multikey","controller":"{0}","publicKeyMultibase":"{1}"}}],"service":[{{"id":"{0}#atproto_pds","type":"{kind}","serviceEndpoint":"{home}"}}]}}"##,
            stranger.did,
            key.strip_prefix("did:key:").unwrap(),
        )
    };
    // Nobody else tells them which key is to stand there.
    let ours = world.ask(&Ask::get(CREDENTIALS, "").bearer(&token)).ok().at("verificationMethods/atproto");
    assert_eq!(ours, signing_key(&world, &stranger.did));
    let theirs = stranger.key.public().to_did_key();
    const PDS: &str = "AtprotoPersonalDataServer";
    let answer = |body: String| Act::Answer(fetched(200, &body));
    on(answer(document(PDS, "https://old.example.zz", &theirs))).is(400, "InvalidRequest", HOME);
    on(answer(document("AnotherServer", "https://pds.test", &ours))).is(400, "InvalidRequest", HOME);
    on(answer(document(PDS, "https://pds.test", &theirs))).is(400, "InvalidRequest", SIGNER);
    on(answer(document(PDS, "https://pds.test", &ours).replace("#atproto\"", "#another\""))).is(400, "InvalidRequest", SIGNER);
    on(Act::Answer(fetched(404, ""))).is(400, "InvalidRequest", "Could not resolve DID");
    on(Act::Answer(fetched(200, "[]"))).is(400, "InvalidRequest", "Could not resolve DID");
    on(Act::Answer(Err(Failure::NoSuchName))).is(400, "InvalidRequest", "Could not resolve DID");
    on(Act::Answer(Err(Failure::Other))).is(400, "InvalidRequest", "Could not resolve DID");
    on(Act::Answer(Err(Failure::Unsent))).is(500, "InternalServerError", "Internal Server Error");
    assert_eq!(world.events().len(), 0);

    // One that says so is enough, whatever we knew before.
    world.net.lock().unwrap().pages.insert(url.into(), Ok((200, document(PDS, "https://pds.test", &ours))));
    on(Act::Go).ok();
    let rev = head(&world, &stranger.did).rev.to_text();
    assert_eq!(news(&world, &stranger.did, 0), ["#account active".to_string(), "#identity alice.pds.test".into(), format!("#sync {rev}")]);
    let session = go(&world, &Ask::get("com.atproto.server.getSession", "").bearer(&token)).ok();
    assert_eq!(session.at("didDoc/service/0/serviceEndpoint"), "https://pds.test");
    world.ask(&write(&token, &stranger.did)).ok();

    // And when they leave.
    let from = world.events().len();
    let off = Ask::post(DEACTIVATE, "{}").bearer(&token);
    walk(&world, &off, |_, _| answer(document(PDS, "https://other.zz", &theirs))).reply.ok();
    assert_eq!((status(&world, &stranger.did), news(&world, &stranger.did, from).len()), ("up, off".into(), 0));
}

#[test]
fn somebody_who_moves_here_with_a_did_plc() {
    let world = World::new();
    let stranger = Stranger::new(&world, "alice");
    let token = go(&world, &moving(&stranger, "")).ok().at("accessJwt");
    // Only the directory knows who may change this DID.
    let activate = Ask::poke(ACTIVATE).bearer(&token);
    let old = r#"{"rotationKeys":["did:key:zQ3sh"],"verificationMethods":{},"services":{"atproto_pds":{"type":"AtprotoPersonalDataServer","endpoint":"https://old.example.zz"}}}"#;
    walk(&world, &activate, |_, _| Act::Answer(fetched(200, old))).reply.is(400, "InvalidRequest", KEYS);
    assert_eq!(status(&world, &stranger.did), "up, off");

    // The session's document is the old one until the account is on.
    let home = |world: &World| {
        let session = go(world, &Ask::get("com.atproto.server.getSession", "").bearer(&token)).ok();
        session.has("didDoc/service/0/serviceEndpoint").then(|| session.at("didDoc/service/0/serviceEndpoint"))
    };
    assert_eq!(home(&world), None);
    arrives(&world, &stranger, "https://pds.test");
    assert_eq!(home(&world), None);
    let signing = signing_key(&world, &stranger.did);
    let rotation = world.server.config.rotation_key.public().to_did_key();
    let new = format!(
        r#"{{"rotationKeys":["did:key:zQ3sh","{rotation}"],"verificationMethods":{{"atproto":"{signing}"}},"services":{{"atproto_pds":{{"type":"AtprotoPersonalDataServer","endpoint":"https://pds.test"}}}}}}"#
    );
    walk(&world, &activate, |_, _| Act::Answer(fetched(200, &new))).reply.ok();
    assert_eq!(home(&world), Some("https://pds.test".into()));
    assert_eq!(status(&world, &stranger.did), "up, on");
    assert_eq!(world.events().len(), 3);
}

#[test]
fn what_a_did_document_should_say() {
    let ask = |token: &str| Ask::get(CREDENTIALS, "").bearer(token);
    for recovery in [None, Some("did:key:zQ3shhCGUqDKjStzuDxPkTxN6ujddP4RkEKJJouJGRRkaLGbg".to_string())] {
        let world = World::with(|config| config.recovery_key = recovery.clone());
        let (_, token, did) = alice(&world);
        let number = world.server.store.account(&did).unwrap();
        let kem = SecretKey::from_bytes(Curve::P256, row(&world, number, b"k/kem").unwrap()[1..].try_into().unwrap()).unwrap();
        let (signing, kem) = (signing_key(&world, &did), kem.public().to_did_key());
        let rotation = world.server.config.rotation_key.public().to_did_key();
        let first = recovery.map_or(String::new(), |key| format!("\"{key}\","));
        let expected = format!(
            r#"{{"alsoKnownAs":["at://alice.pds.test"],"verificationMethods":{{"atproto":"{signing}","atproto_kem":"{kem}"}},"rotationKeys":[{first}"{rotation}"],"services":{{"atproto_pds":{{"type":"AtprotoPersonalDataServer","endpoint":"https://pds.test"}}}}}}"#
        );
        assert_eq!(world.ask(&ask(&token)).ok().text(), expected);
        // An app password is enough, and the account may be in any state.
        app_password(&world, &did, "phone", "phone-pass", false);
        let phone = go(&world, &sign_in(&did, "phone-pass")).ok().at("accessJwt");
        assert_eq!(world.ask(&ask(&phone)).ok().text(), expected);
        world.ask(&order(&did, OFF)).ok();
        assert_eq!(world.ask(&ask(&token)).ok().text(), expected);
        // Somebody who was taken down and leaves asks the other server.
        world.ask(&order(&did, r#""takedown":{"applied":true}"#)).ok();
        is_down(&world.ask(&ask(&token)));
        assert_eq!(world.ask(&Ask::get(CREDENTIALS, "")).status, 401);
        let mut gone = empty();
        gone.deletions.push(number);
        world.server.store.submit(gone).unwrap();
        world.ask(&ask(&token)).is(400, "InvalidRequest", "Account not found");
    }

    // Somebody with another kind of DID, and an account that isn't on yet
    let world = World::new();
    let mut stranger = Stranger::new(&world, "alice");
    stranger.did = move_page(&world, &stranger, "alice.example.zz");
    let token = go(&world, &moving(&stranger, "")).ok().at("accessJwt");
    let answer = world.ask(&ask(&token)).ok();
    assert_eq!(answer.at("verificationMethods/atproto"), signing_key(&world, &stranger.did));
    assert!(!answer.has("rotationKeys") && answer.at("alsoKnownAs/0") == "at://alice.pds.test");
}

// ---- By a moderator

#[test]
fn a_takedown_and_its_end() {
    let world = World::new();
    let (made, token, did) = alice(&world);
    app_password(&world, &did, "phone", "phone-pass", false);
    let phone = go(&world, &sign_in("alice.pds.test", "phone-pass")).ok();
    let from = world.events().len();
    let reply = world.ask(&order(&did, DOWN)).ok();
    assert_eq!(reply.text(), format!(r#"{{"subject":{{"$type":"com.atproto.admin.defs#repoRef","did":"{did}"}},"takedown":{{"applied":true,"ref":"case 7"}}}}"#));
    assert_eq!(status(&world, &did), "case 7, on");
    is_down(&go(&world, &sign_in("alice.pds.test", "alice-pass")));
    is_down(&go(&world, &refresh(&made.at("refreshJwt"))));
    is_down(&world.ask(&write(&token, &did)));
    let gone = format!("Repo has been takendown: {did}");
    world.ask(&Ask::get("com.atproto.sync.getLatestCommit", &format!("did={did}"))).is(400, "RepoTakendown", &gone);

    // Lifted: whoever was signed in has to sign in again, with an app password too.
    assert_eq!(world.ask(&order(&did, UP)).ok().at("takedown/applied"), "false");
    assert_eq!(status(&world, &did), "up, on");
    for old in [&made, &phone] {
        is_revoked(&go(&world, &refresh(&old.at("refreshJwt"))));
    }
    for password in ["alice-pass", "phone-pass"] {
        let new = go(&world, &sign_in("alice.pds.test", password)).ok();
        let next = go(&world, &refresh(&new.at("refreshJwt"))).ok();
        // Also the token that takes the place of one is ended by the next takedown, and by its end.
        world.ask(&order(&did, UP)).ok();
        is_revoked(&go(&world, &refresh(&next.at("refreshJwt"))));
        is_revoked(&go(&world, &refresh(&new.at("refreshJwt"))));
    }
    is_revoked(&world.ask(&write(&token, &did)));

    // Sessions that a takedown ended don't stay for ever.
    let number = number_of(&world, &made);
    let sessions = |world: &World| rows(world, number, "s/").len();
    assert!(sessions(&world) > 1);
    let mut new = 0;
    while new == 0 || sessions(&world) > new {
        assert!(new < 100, "they stay");
        let session = go(&world, &sign_in("alice.pds.test", "alice-pass")).ok();
        world.ask(&write(&session.at("accessJwt"), &did)).ok();
        new += 1;
    }
    let heard = news(&world, &did, from);
    assert_eq!(heard[..4], ["#account takendown", "#account active", "#account active", "#account active"]);
    assert!(heard.len() == 4 + new && heard[4..].iter().all(|kind| kind == "#commit"));
}

#[test]
fn a_moderator_can_order_much_at_once() {
    let world = World::new();
    let (_, token, did) = alice(&world);
    let order = |more: &[&str]| world.ask(&order(&did, &more.join(",")));
    let mut from = world.events().len();
    let mut heard = |expected: &[&str]| {
        assert_eq!(news(&world, &did, from), expected);
        from = world.events().len();
    };
    order(&[DOWN, ON]).is(400, "InvalidRequest", "Cannot activate and takedown an account at the same time");
    heard(&[]);
    // Nothing is asked for, and everybody hears how it is.
    assert_eq!(order(&[]).ok().text(), format!(r#"{{"subject":{{"$type":"com.atproto.admin.defs#repoRef","did":"{did}"}}}}"#));
    heard(&["#account active"]);

    // Without a reason, the time is one.
    let start = now_ms();
    order(&[r#""takedown":{"applied":true}"#, OFF]).ok();
    let is = status(&world, &did);
    let reason = is.strip_suffix(", off").unwrap();
    assert!(syntax::is_datetime(reason.as_bytes()) && reason.starts_with("20") && now_ms() - start < 60_000);
    heard(&["#account takendown", "#account takendown"]);
    order(&[]).ok();
    heard(&["#account takendown"]);
    // Down, it can't be turned on, whoever asks, but it can be turned off.
    order(&[ON]).is(400, "AccountNotFound", "user not found");
    world.ask(&Ask::poke(ACTIVATE).bearer(&token)).is(401, "AccountTakedown", "Account has been taken down");
    // What is wrong with the document is said before that.
    let moved = walk(&world, &self::order(&did, ON), |_, _| data(&world, &did, "https://pds.test", "https://other.zz"));
    moved.reply.is(400, "InvalidRequest", HOME);
    let body = r#"{"identifier":"alice.pds.test","password":"alice-pass","allowTakendown":true}"#;
    let appeal = go(&world, &Ask::post("com.atproto.server.createSession", body)).ok().at("accessJwt");
    world.ask(&Ask::poke(ACTIVATE).bearer(&appeal)).is(400, "InvalidToken", "Bad token scope");
    heard(&[]);
    world.ask(&Ask::post(DEACTIVATE, "{}").bearer(&appeal)).ok();
    heard(&[]);

    order(&[UP]).ok();
    heard(&["#account deactivated"]);
    order(&[DOWN]).ok();
    // Both at once. If one can't be, neither is.
    world.net.lock().unwrap().fails_from = Some(0);
    order(&[UP, ON]).is(500, "InternalServerError", "Internal Server Error");
    assert_eq!(status(&world, &did), "case 7, off");
    world.net.lock().unwrap().fails_from = None;
    order(&[UP, ON]).ok();
    let rev = format!("#sync {}", head(&world, &did).rev.to_text());
    heard(&["#account takendown", "#account deactivated", "#account active", "#identity alice.pds.test", &rev]);
    order(&[UP, OFF]).ok();
    heard(&["#account active", "#account deactivated"]);
    assert_eq!(status(&world, &did), "up, off");
}

#[test]
fn subjects_that_are_not_here() {
    let world = World::new();
    let (_, _, did) = alice(&world);
    let from = world.events().len();
    let nobody = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
    let get = |query: &str| world.ask(&Ask::get("com.atproto.admin.getSubjectStatus", query).admin());
    let set = |subject: &str| world.ask(&Ask::post(UPDATE, &format!(r#"{{"subject":{{{subject}}},{DOWN}}}"#)).admin());
    let cid = "bafkreibm6jg3ux5qumhcn2b3flc3tyu6dmlb4xa7u5bf44yegnrjhc4yeq";

    get("").is(400, "InvalidRequest", "No provided subject");
    get(&format!("blob={cid}")).is(400, "InvalidRequest", "Must provide a did to request blob state");
    get(&format!("did={nobody}")).is(400, "NotFound", "Subject not found");
    get(&format!("did={nobody}&blob={cid}")).is(400, "NotFound", "Repo not found");
    get(&format!("did={did}&blob={cid}")).is(400, "NotFound", "Subject not found");
    // A CID that no blob has
    get(&format!("did={did}&blob=bafyreibm6jg3ux5qumhcn2b3flc3tyu6dmlb4xa7u5bf44yegnrjhc4yeq")).is(400, "NotFound", "Subject not found");
    get(&format!("uri=at://{nobody}/{RECORD}")).is(400, "NotFound", "Repo not found");
    for uri in [format!("at://{did}/{RECORD}"), format!("at://{did}/com.example.note"), format!("at://{did}")] {
        get(&format!("uri={uri}")).is(400, "NotFound", "Subject not found");
        set(&format!(r#""$type":"com.atproto.repo.strongRef","uri":"{uri}","cid":"{cid}""#)).ok();
    }
    let hostless = "AtUri \"at://alice.pds.test/com.example.note/a\" does not have a DID hostname";
    get("uri=at://alice.pds.test/com.example.note/a").is(400, "InvalidRequest", hostless);
    set(&format!(r#""$type":"com.atproto.repo.strongRef","uri":"at://alice.pds.test/{RECORD}","cid":"{cid}""#)).is(400, "InvalidRequest", hostless);
    let space = format!("at:space/{did}/com.example.space/a/{did}/{RECORD}");
    get(&format!("uri={space}")).is(400, "NotFound", "Subject not found");
    set(&format!(r#""$type":"com.atproto.repo.strongRef","uri":"{space}","cid":"{cid}""#)).is(400, "InvalidRequest", "Space records cannot be taken down");
    set(&format!(r#""$type":"com.atproto.repo.strongRef","uri":"at://{nobody}/{RECORD}","cid":"{cid}""#)).is(400, "NotFound", "Repo not found");
    set(&format!(r#""$type":"com.atproto.admin.defs#repoBlobRef","did":"{nobody}","cid":"{cid}""#)).is(400, "NotFound", "Repo not found");
    set(&format!(r#""$type":"com.atproto.admin.defs#repoBlobRef","did":"{did}","cid":"{cid}""#)).ok();
    set(r#""$type":"com.example.thing","did":"x""#).is(400, "InvalidRequest", "Invalid subject (com.example.thing)");
    // Without a takedown it doesn't matter what it is.
    world.ask(&Ask::post(UPDATE, r#"{"subject":{"$type":"com.example.thing"},"deactivated":{"applied":true}}"#).admin()).ok();
    assert_eq!(world.events().len(), from);
    assert_eq!(rows(&world, world.server.store.account(&did).unwrap(), "t/").len(), 0);

    // An account that isn't here is one that was deleted, as in the reference.
    for more in [DOWN, UP, ""] {
        world.ask(&order(nobody, more)).ok();
    }
    assert_eq!(news(&world, nobody, from), ["#account deleted"; 3]);
}

#[test]
fn a_record_that_is_taken_down() {
    let world = World::new();
    let (_, token, did) = alice(&world);
    let put = |note: &str| {
        let body = format!(r#"{{"repo":"{did}","collection":"com.example.note","rkey":"a","record":{{"$type":"com.example.note","note":"{note}"}}}}"#);
        world.ask(&Ask::post("com.atproto.repo.putRecord", &body).bearer(&token)).ok().at("cid")
    };
    let delete = || {
        let body = format!(r#"{{"repo":"{did}","collection":"com.example.note","rkey":"a"}}"#);
        world.ask(&Ask::post("com.atproto.repo.deleteRecord", &body).bearer(&token)).ok();
    };
    let uri = format!("at://{did}/{RECORD}");
    let set = |more: &str| world.ask(&take(&uri, "", more)).ok();
    let get = || world.ask(&Ask::get("com.atproto.admin.getSubjectStatus", &format!("uri={uri}")).admin()).ok();
    let read = || world.ask(&Ask::get("com.atproto.repo.getRecord", &format!("repo={did}&collection=com.example.note&rkey=a"))).status;
    let listed = || world.ask(&Ask::get("com.atproto.repo.listRecords", &format!("repo={did}&collection=com.example.note"))).ok().has("records/0");
    let cid = put("one");
    let from = world.events().len();

    let shown = get();
    assert_eq!((shown.at("subject/$type"), shown.at("subject/uri"), shown.at("subject/cid")), ("com.atproto.repo.strongRef".into(), uri.clone(), cid));
    assert_eq!((shown.at("takedown/applied"), shown.has("takedown/ref"), shown.has("deactivated")), ("false".into(), false, false));
    assert_eq!((read(), listed()), (200, true));
    set(DOWN);
    assert_eq!((get().at("takedown/applied"), get().at("takedown/ref")), ("true".into(), "case 7".into()));
    assert_eq!((read(), listed()), (400, false));
    set(UP);
    assert_eq!((get().at("takedown/applied"), read(), listed()), ("false".into(), 200, true));
    // Nobody hears of any of this.
    assert_eq!(world.events().len(), from);

    // A new version of it is still down, and a new record in its place isn't.
    set(DOWN);
    let second = put("two");
    assert_eq!((get().at("subject/cid"), get().at("takedown/ref"), read()), (second, "case 7".into(), 400));
    delete();
    put("three");
    assert_eq!((get().at("takedown/applied"), read(), listed()), ("false".into(), 200, true));
    // A part of a record isn't one.
    let part = format!("{uri}#/note");
    world.ask(&take(&part, "", DOWN)).ok();
    assert_eq!(read(), 200);
    world.ask(&Ask::get("com.atproto.admin.getSubjectStatus", &format!("uri={part}")).admin()).is(400, "NotFound", "Subject not found");
}

/// An order about a record or, with its CID, a blob.
pub fn take(subject: &str, cid: &str, more: &str) -> Ask {
    let subject = if cid.is_empty() {
        format!(r#""$type":"com.atproto.repo.strongRef","uri":"{subject}","cid":"bafkreibm6jg3ux5qumhcn2b3flc3tyu6dmlb4xa7u5bf44yegnrjhc4yeq""#)
    } else {
        format!(r#""$type":"com.atproto.admin.defs#repoBlobRef","did":"{subject}","cid":"{cid}""#)
    };
    Ask::post(UPDATE, &format!(r#"{{"subject":{{{subject}}},{more}}}"#)).admin()
}

#[test]
fn a_record_that_goes_while_it_is_taken_down() {
    // The two in either order, each having read what was there before the other wrote.
    for is_delete_first in [true, false] {
        let world = World::new();
        let (_, token, did) = alice(&world);
        let named = format!(r#""repo":"{did}","collection":"com.example.note","rkey":"a""#);
        let create = Ask::post("com.atproto.repo.createRecord", &format!(r#"{{{named},"record":{{"$type":"com.example.note"}}}}"#)).bearer(&token);
        world.ask(&create).ok();
        let delete = Ask::post("com.atproto.repo.deleteRecord", &format!("{{{named}}}")).bearer(&token);
        let down = take(&format!("at://{did}/{RECORD}"), "", DOWN);
        let (first, second) = if is_delete_first { (&delete, &down) } else { (&down, &delete) };
        meanwhile(&world, first);
        world.ask(second).ok();
        world.ask(&create).ok();
        let read = world.ask(&Ask::get("com.atproto.repo.getRecord", &format!("repo={did}&collection=com.example.note&rkey=a")));
        assert_eq!(read.status, 200, "the new record is taken down, delete first: {is_delete_first}");
    }
}

#[test]
fn a_blob_that_goes_while_it_is_taken_down() {
    // Whichever is first, the takedown is what stays, also for the next upload.
    for is_delete_first in [true, false] {
        let world = World::new();
        let (made, token, did) = alice(&world);
        let cid = world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"hello").bearer(&token)).ok().at("blob/ref/$link");
        let named = format!(r#""repo":"{did}","collection":"com.example.note","rkey":"a""#);
        let blob = format!(r#"{{"$type":"blob","ref":{{"$link":"{cid}"}},"mimeType":"text/plain","size":5}}"#);
        let create = format!(r#"{{{named},"record":{{"$type":"com.example.note","blob":{blob}}}}}"#);
        world.ask(&Ask::post("com.atproto.repo.createRecord", &create).bearer(&token)).ok();
        assert_eq!(rows(&world, number_of(&world, &made), "f/").len(), 1);
        let delete = Ask::post("com.atproto.repo.deleteRecord", &format!("{{{named}}}")).bearer(&token);
        let down = take(&did, &cid, DOWN);
        let (first, second) = if is_delete_first { (&delete, &down) } else { (&down, &delete) };
        meanwhile(&world, first);
        world.ask(second).ok();
        let left: Vec<_> = rows(&world, number_of(&world, &made), "f/").iter().map(|row| server::Blob::read(&row.1).unwrap()).collect();
        assert!(left.len() == 1 && left.iter().all(|blob| blob.is_gone && blob.takedown.is_some()), "delete first: {is_delete_first}");
        let again = world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"hello").bearer(&token));
        again.is(400, "InvalidRequest", "Blob has been takendown, cannot re-upload");
    }
}

#[test]
fn a_blob_that_is_taken_down() {
    let world = World::new();
    let (_, token, did) = alice(&world);
    let upload = Ask::upload("com.atproto.repo.uploadBlob", "text/plain", b"hello").bearer(&token);
    let cid = world.ask(&upload).ok().at("blob/ref/$link");
    let name = |rkey: &str| {
        let blob = format!(r#"{{"$type":"blob","ref":{{"$link":"{cid}"}},"mimeType":"text/plain","size":5}}"#);
        let body = format!(r#"{{"repo":"{did}","collection":"com.example.note","rkey":"{rkey}","record":{{"$type":"com.example.note","blob":{blob}}}}}"#);
        world.ask(&Ask::post("com.atproto.repo.putRecord", &body).bearer(&token))
    };
    name("a").ok();
    let from = world.events().len();
    let shown = || world.ask(&Ask::get("com.atproto.admin.getSubjectStatus", &format!("did={did}&blob={cid}")).admin()).ok();
    let read = |by: &str| {
        let ask = Ask::get("com.atproto.sync.getBlob", &format!("did={did}&cid={cid}"));
        world.ask(&match by {
            "admin" => ask.admin(),
            "owner" => ask.bearer(&token),
            _ => ask,
        })
    };
    assert_eq!((shown().at("subject/$type"), shown().at("subject/did"), shown().at("subject/cid")), ("com.atproto.admin.defs#repoBlobRef".into(), did.clone(), cid.clone()));
    assert_eq!((shown().at("takedown/applied"), read("").ok().text()), ("false".into(), "hello".into()));
    world.ask(&take(&did, &cid, DOWN)).ok();
    assert_eq!((shown().at("takedown/applied"), shown().at("takedown/ref")), ("true".into(), "case 7".into()));
    for by in ["", "owner", "admin"] {
        read(by).is(400, "InvalidRequest", "Blob not found");
    }
    world.ask(&upload).is(400, "InvalidRequest", "Blob has been takendown, cannot re-upload");
    name("b").is(400, "BlobNotFound", &format!("Could not find blob: {cid}"));
    world.ask(&take(&did, &cid, UP)).ok();
    assert_eq!((shown().at("takedown/applied"), read("").ok().text()), ("false".into(), "hello".into()));
    world.ask(&upload).ok();
    assert_eq!(world.events().len(), from);
    name("b").ok();
}

#[test]
fn a_moderator_has_a_token() {
    let world = World::with(|config| config.moderation = Some(crate::world::service("did:plc:tyckeee4o4e2xqffhrxd45ug")));
    let (_, _, did) = alice(&world);
    let service = Stranger::new(&world, "moderation");
    // Not the one that this server was told of
    let ask = |method: &str, stranger: &Stranger| {
        let mut ask = order(&did, DOWN);
        ask.headers.pop();
        ask.bearer(&stranger.token(method))
    };
    let stops = walk(&world, &ask(UPDATE, &service), |_, _| panic!("a stranger's document is asked for"));
    stops.reply.is(401, "UntrustedIss", "Untrusted issuer");

    let world = World::with(|config| config.moderation = Some(crate::world::service(&service.did)));
    let (_, token, did) = alice(&world);
    let service = Stranger::new(&world, "moderation");
    let ask = |method: &str, stranger: &Stranger| {
        let mut ask = order(&did, DOWN);
        ask.headers.pop();
        ask.bearer(&stranger.token(method))
    };
    go(&world, &ask(ACTIVATE, &service)).is(401, "BadJwtLexiconMethod", &format!("bad jwt lexicon method (\"lxm\"). must match: {UPDATE}"));
    let other = super::credentials::change_key(&world, &service, Curve::K256, 5);
    go(&world, &ask(UPDATE, &service)).is(401, "BadJwtSignature", "jwt signature does not match jwt issuer");
    assert_eq!(status(&world, &did), "up, on");
    go(&world, &ask(UPDATE, &other)).ok();
    assert_eq!(status(&world, &did), "case 7, on");
    // It is no account's owner.
    world.ask(&write(&other.token("com.atproto.repo.createRecord"), &did)).is(400, "InvalidToken", "Token could not be verified");
    let mut by_owner = order(&did, UP);
    by_owner.headers.pop();
    world.ask(&by_owner.clone().bearer(&token)).is(401, "BadJwtType", "Invalid jwt type \"at+jwt\"");
    world.ask(&by_owner).is(401, "AuthenticationRequired", "Authentication Required");

    // Where there is none, nobody's token will do.
    let world = World::new();
    world.ask(&by_owner.bearer(&token)).is(401, "UntrustedIss", "Untrusted issuer");
}

// ---- Two at once

/// The next batch comes after that of this request, though it was made before.
pub fn meanwhile(world: &World, ask: &Ask) {
    meanwhile_after(world, ask, 0);
}

/// The same, so many milliseconds after the first one began.
pub fn meanwhile_after(world: &World, ask: &Ask, ms: u64) {
    meanwhile_job(world, ask.job(), ms);
}

/// For one that needs something from elsewhere, once it has that.
pub fn meanwhile_job(world: &World, mut job: Job, ms: u64) {
    let server = world.server.clone();
    let hook = move || {
        std::thread::sleep(std::time::Duration::from_millis(ms));
        assert!(matches!(alone(&server, &mut job), Step::Commit(..)));
    };
    world.server.store.standin_meanwhile(Box::new(hook));
}

#[test]
fn nothing_is_written_to_an_account_that_was_just_turned_off() {
    for is_owner in [true, false] {
        let world = World::new();
        let (_, token, did) = alice(&world);
        let off = if is_owner { Ask::post(DEACTIVATE, "{}").bearer(&token) } else { order(&did, DOWN) };
        let before = head(&world, &did).commit;
        meanwhile(&world, &off);
        assert_eq!(world.ask(&write(&token, &did)).status, 401);
        assert!(head(&world, &did).commit == before);
    }
}

/// Many methods write the account's row as they read it, with one thing changed. A takedown that comes right before their batch stays.
#[test]
fn a_takedown_is_never_written_over() {
    let requests = [
        "another address", "another address, with a code", "a code at sign-in", "no code at sign-in", "the address from before",
        "a confirmed address", "a mail for a new password", "a new password", "an app password", "another name", "off", "on",
    ];
    for what in requests {
        let world = World::new();
        let (_, session, did) = alice(&world);
        let is_confirmed = |wants_code: bool| change(&world, &did, |account| (account.confirmed, account.wants_code) = (Some(1), wants_code));
        let code = || {
            assert_eq!(world.ask(&Ask::poke("com.atproto.server.requestEmailUpdate").bearer(&session)).status, 200);
            token(&mailed(&world, "email update"))
        };
        let ask = match what {
            "another address" => update(&session, "alice2@example.com", ""),
            "another address, with a code" => {
                is_confirmed(false);
                update(&session, "alice2@example.com", &code())
            }
            "a code at sign-in" => {
                is_confirmed(false);
                update(&session, "alice@example.com", r#","emailAuthFactor":true"#)
            }
            "no code at sign-in" => {
                is_confirmed(true);
                update(&session, "alice@example.com", &format!(r#","emailAuthFactor":false{}"#, code()))
            }
            "the address from before" => {
                go(&world, &update(&session, "mallory@elsewhere.example", "")).ok();
                update(&session, "alice@example.com", &token(&sweep_for_code(&world)))
            }
            "a confirmed address" => {
                go(&world, &Ask::poke("com.atproto.server.requestEmailConfirmation").bearer(&session)).ok();
                confirm(&session, "alice@example.com", &mailed(&world, "email confirmation"))
            }
            "a mail for a new password" => request_reset("alice@example.com"),
            "a new password" => {
                go(&world, &request_reset("alice@example.com")).ok();
                reset(&mailed(&world, "password reset"), "new-pass")
            }
            "an app password" => Ask::post("com.atproto.server.createAppPassword", r#"{"name":"phone"}"#).bearer(&session),
            "another name" => Ask::post("com.atproto.identity.updateHandle", r#"{"handle":"alice2.pds.test"}"#).bearer(&session),
            "off" => Ask::post(DEACTIVATE, "{}").bearer(&session),
            _ => {
                change(&world, &did, |account| account.deactivated = Some(1));
                Ask::poke(ACTIVATE).bearer(&session)
            }
        };
        meanwhile(&world, &order(&did, DOWN));
        go(&world, &ask);
        let row = row(&world, world.server.store.account(&did).unwrap(), b"a/").unwrap();
        assert!(server::Account::read(&row).unwrap().takedown.is_some(), "{what}");
    }
}

#[test]
fn of_two_orders_none_is_lost() {
    // Both read the account as it was, and then one after the other wants to write.
    let world = World::new();
    let (_, token, did) = alice(&world);
    let off = Ask::post(DEACTIVATE, "{}").bearer(&token);
    meanwhile(&world, &off);
    world.ask(&order(&did, DOWN)).ok();
    assert_eq!(status(&world, &did), "case 7, off");
    // The other way around the takedown has ended the session.
    let world = World::new();
    let (_, token, did) = alice(&world);
    meanwhile(&world, &order(&did, DOWN));
    world.ask(&Ask::post(DEACTIVATE, "{}").bearer(&token)).is(401, "AccountTakedown", "Account has been taken down");
    assert_eq!(status(&world, &did), "case 7, on");

    // Taken down while the directory is asked
    let world = World::new();
    let (_, token, did) = alice(&world);
    world.ask(&Ask::post(DEACTIVATE, "{}").bearer(&token)).ok();
    walk(&world, &Ask::poke(ACTIVATE).bearer(&token), |_, _| {
        world.ask(&order(&did, DOWN)).ok();
        Act::Go
    })
    .reply
    .is(401, "AccountTakedown", "Account has been taken down");
    assert_eq!(status(&world, &did), "case 7, off");
}

#[test]
fn a_store_that_is_slow_or_full() {
    let world = World::new();
    let (_, token, did) = alice(&world);
    let number = world.server.store.account(&did).unwrap();
    let from = world.events().len();
    for ask in [Ask::post(DEACTIVATE, "{}").bearer(&token), Ask::poke(ACTIVATE).bearer(&token), order(&did, DOWN), order(&did, UP)] {
        world.server.store.standin_cold(number);
        world.server.store.standin_full(true);
        world.ask(&ask).is(503, "NotEnoughResources", "Not Enough Resources");
        world.server.store.standin_full(false);
        world.server.store.standin_conflicts(3);
        world.ask(&ask).ok();
    }
    // Each happened once.
    let rev = head(&world, &did).rev.to_text();
    let expected = ["#account deactivated", "#account active", "#identity alice.pds.test", &format!("#sync {rev}"), "#account takendown", "#account active"];
    assert_eq!(news(&world, &did, from), expected);
}

#[test]
fn who_may_order_what() {
    let world = World::new();
    let (made, token, did) = alice(&world);
    app_password(&world, &did, "phone", "phone-pass", true);
    let phone = go(&world, &sign_in("alice.pds.test", "phone-pass")).ok().at("accessJwt");
    let from = world.server.store.standin_submits();
    for ask in [Ask::post(DEACTIVATE, "{}"), Ask::poke(ACTIVATE), Ask::poke("com.atproto.server.requestAccountDelete")] {
        world.ask(&ask).is(401, "AuthMissing", "Authentication Required");
        // Whoever finds a phone can't end the account.
        world.ask(&ask.clone().bearer(&phone)).is(400, "InvalidToken", "Bad token scope");
        world.ask(&ask.clone().bearer(&made.at("refreshJwt"))).is(400, "InvalidToken", "Token could not be verified");
        world.ask(&ask.admin()).is(400, "InvalidToken", "Unexpected authorization type");
    }
    let subject = format!("did={did}");
    for method in ["com.atproto.admin.getSubjectStatus", UPDATE] {
        let ask = if method == UPDATE { order(&did, DOWN) } else { Ask::get(method, &subject) };
        let ask = Ask { headers: ask.headers.into_iter().filter(|header| header.0 != "Authorization").collect(), ..ask };
        world.ask(&ask).is(401, "AuthenticationRequired", "Authentication Required");
        world.ask(&ask.clone().bearer(&token)).is(401, "UntrustedIss", "Untrusted issuer");
        // admin:admin-pas
        world.ask(&ask.header("Authorization", "Basic YWRtaW46YWRtaW4tcGFz")).is(401, "AuthenticationRequired", "Authentication Required");
    }
    assert_eq!(world.server.store.standin_submits(), from);
    change(&world, &did, |account| account.takedown = Some("x".into()));
    is_down(&world.ask(&Ask::poke("com.atproto.server.requestAccountDelete").bearer(&token)));
}
