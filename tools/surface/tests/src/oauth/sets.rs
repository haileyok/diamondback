//! Permission sets: what an app gets for `include:<set>`, whom we ask for that, and what counts as an answer. `vectors/sets.json` has what the reference makes
//! of the same lexicons and proofs; sets.mjs makes it.

use super::methods::by;
use super::pages::{account, allow_as, code_in, sent_to};
use super::proofs::Client;
use super::pushes::{asked, body, form, publish, push, push_from, push_with, right};
use super::tokens::{TOKEN, ask, did_of, exchange, grants, login_with, new_verifier, number_of, refresh_as, request_uri, right_proof};
use crate::accounts::proxy::services;
use crate::accounts::steps::{Act, Stop, put, walk_job};
use crate::world::{Ask, Reply, World, now_ms};
use cbor::{Cid, Codec, Value, encode};
use curve::{Curve, SecretKey};
use hash::sha256;
use json::Json;
use mst::{BlockError, Blocks, Tree};
use oauth::{Set, expand, renew, sets_in};
use server::{Failure, Fetched, InUse, Job, OAUTH, Question, Refusals, Step, Why};
use std::sync::Arc;
use std::time::Duration;
use store::Reads;

pub const APP: &str = "https://app.zz/sets.json";
pub const COLLECTION: &str = "com.atproto.lexicon.schema";
const FULL: &str = "com.example.authFull";
const VIEW: &str = "did:web:view.zz#view";
const MINUTE: u64 = 60 * 1000;
pub const DAY: u64 = 24 * 60 * MINUTE;

fn vectors() -> Json {
    json::parse(include_bytes!("../../vectors/sets.json"), &cbor::Limits { depth: 32, items: 1 << 20 }).ok().unwrap()
}

fn rows(vectors: &Json, name: &str) -> Vec<Vec<Json>> {
    let Some(Json::Array(rows)) = vectors.get(name).cloned() else { panic!("no {name}") };
    rows.into_iter().map(|row| if let Json::Array(row) = row { row } else { panic!("{name}: a row isn't a list") }).collect()
}

fn value(json: &Json) -> Value {
    json::to_value(json).ok().unwrap()
}

/// What an app gets for these scopes if this is the lexicon.
fn granted(scope: &str, lexicon: &Json) -> Option<String> {
    let set = Arc::new(Set::read(FULL, &value(lexicon))?);
    assert_eq!(sets_in(scope), [FULL]);
    expand(scope, &[(FULL.to_string(), set)])
}

/// Each scope that comes out has to be one that we read as such: or the app would be told that it has what we then refuse it.
#[test]
fn what_a_set_lists_as_the_reference_sees_it() {
    let (mut good, mut bad, mut milder) = (0, 0, Vec::new());
    for row in rows(&vectors(), "listed") {
        let (name, scope) = (row[0].text().unwrap(), row[1].text().unwrap());
        let ours = granted(scope, &row[2]);
        match (row[3].text(), &ours) {
            (Some(theirs), Some(ours)) => {
                assert_eq!(ours, theirs, "{name}");
                assert!(ours.is_empty() || ours.split(' ').all(|one| oauth::Scope::read(one).is_some()), "{name}: {ours}");
                good += 1;
            }
            (None, None) => bad += 1,
            (None, Some(_)) => milder.push(name.to_string()),
            (Some(_), None) => panic!("{name}: the reference takes it"),
        }
    }
    // Of the rest of a lexicon we read nothing.
    assert_eq!((good, bad, milder), (33, 16, vec!["a title that is a number".to_string(), "something wrong beside it".to_string()]));
}

/// Whoever has the set may change it tomorrow, so an account doesn't move away by what one lists, not even by one under the method's own name.
#[test]
fn no_set_moves_an_account_away() {
    let listed_by = |id: &str, methods: &str| {
        let set = Arc::new(Set::read(id, &value(&lexicon(id, &format!(r#"{{"type":"permission","resource":"rpc","aud":"*","lxm":[{methods}]}}"#)))).unwrap());
        expand(&format!("atproto include:{id}"), &[(id.to_string(), set)]).unwrap()
    };
    let listed = |methods: &str| listed_by("com.atproto.server.authFull", methods);
    assert_eq!(listed(r#""com.atproto.server.createAccount","com.atproto.server.getSession""#), "rpc:com.atproto.server.getSession?aud=* atproto");
    assert_eq!(listed(r#""com.atproto.server.createAccount""#), "atproto");
    // Nor does one make agents.
    assert_eq!(listed_by("at.hailey.cocoon.authFull", r#""at.hailey.cocoon.createAgent","at.hailey.cocoon.other""#), "rpc:at.hailey.cocoon.other?aud=* atproto");
}

/// How much there may be.
#[test]
fn how_much_a_set_lists() {
    let many = |count: usize| {
        let names: Vec<String> = (0..count).map(|number| format!("\"com.example.n{number}\"")).collect();
        lexicon(FULL, &format!(r#"{{"type":"permission","resource":"rpc","inheritAud":true,"lxm":[{}]}}"#, names.join(",")))
    };
    assert!(Set::read(FULL, &value(&many(1000))).is_some_and(|set| set.size() > 1000 * 60));
    assert!(Set::read(FULL, &value(&many(1001))).is_none());
    // What it takes in memory, as tools/oauth/memory.py measures it: a permission for each name costs more than one for all.
    let apart = |count: usize| vec![r#"{"type":"permission","resource":"repo","collection":["com.example.n"],"action":["create","delete"]}"#; count].join(",");
    assert!(Set::read(FULL, &value(&lexicon(FULL, &apart(100)))).is_some_and(|set| set.size() > 100 * 220));
    // 32 KB for all of them together: each time that a set is named it is there again, for another service.
    let scope = |count: usize| (0..count).map(|number| format!("include:{FULL}?aud=did:web:a{number}.zz%23view")).collect::<Vec<_>>().join(" ");
    let long = |count: usize| granted(&scope(count), &many(300)).map(|scope| scope.len());
    assert!(long(5).is_some_and(|length| length > 28_000 && length <= 32 * 1024), "{:?}", long(5));
    assert_eq!(long(6), None);
}

// ---- Where a set is

fn lexicon(id: &str, permissions: &str) -> Json {
    let text = format!(r#"{{"$type":"{COLLECTION}","lexicon":1,"id":"{id}","defs":{{"main":{{"type":"permission-set","permissions":[{permissions}]}}}}}}"#);
    json::parse(text.as_bytes(), &cbor::Limits { depth: 16, items: 1 << 14 }).ok().unwrap()
}

struct Nothing;

impl Blocks for Nothing {
    fn get(&self, _: &Cid) -> Result<Vec<u8>, BlockError> {
        Err(BlockError::Missing)
    }
}

/// What `com.atproto.sync.getRecord` answers for this record.
fn proof(did: &str, key: &SecretKey, id: &str, record: &Json) -> Vec<u8> {
    let mut bytes = Vec::new();
    encode(&value(record), &mut bytes);
    let cid = Cid::of(Codec::DagCbor, &bytes);
    let mut tree = Tree::empty();
    assert!(tree.put(&Nothing, format!("{COLLECTION}/{id}").as_bytes(), cid).is_ok());
    let mut blocks = Vec::new();
    let data = tree.finish(&mut blocks);
    let text = |text: &str| Value::Text(text.into());
    let commit = |signature: Option<Vec<u8>>| {
        let mut members = vec![("did", text(did)), ("rev", text("3kkkkkkkkkk2a")), ("data", Value::Link(data)), ("prev", Value::Null), ("version", Value::Int(3))];
        members.extend(signature.map(|signature| ("sig", Value::Bytes(signature))));
        let mut bytes = Vec::new();
        encode(&cbor::map(members.into_iter().map(|(name, value)| (name.to_string(), value)).collect()).unwrap(), &mut bytes);
        bytes
    };
    let commit = commit(Some(key.sign(&sha256(&commit(None))).to_vec()));
    let root = Cid::of(Codec::DagCbor, &commit);
    let mut out = Vec::new();
    car::write_header(&root, &mut out);
    blocks.push((root, commit));
    blocks.push((cid, bytes));
    for (cid, bytes) in &blocks {
        car::write_block(cid, bytes, &mut out);
    }
    out
}

fn key(number: u8) -> SecretKey {
    SecretKey::from_bytes(Curve::P256, &[number; 32]).unwrap()
}

/// The questions for a set under `com.example.`.
pub fn at(url: &str) -> String {
    match url {
        "dns" => "http://egress/dns/txt?name=_lexicon.example.com".into(),
        "did" => "https://lexicons.zz/.well-known/did.json".into(),
        id => format!("https://home.zz/xrpc/com.atproto.sync.getRecord?did=did:web:lexicons.zz&collection={COLLECTION}&rkey={id}"),
    }
}

fn set_page(world: &World, url: &str, text: &str) {
    world.net.lock().unwrap().pages.insert(at(url), Ok((200, text.into())));
}

fn document(key: &SecretKey, home: &str) -> String {
    let key = key.public().to_did_key().replace("did:key:", "");
    format!(
        r##"{{"id":"did:web:lexicons.zz","verificationMethod":[{{"id":"#atproto","type":"Multikey","controller":"did:web:lexicons.zz","publicKeyMultibase":"{key}"}}],"service":[{{"id":"#atproto_pds","type":"AtprotoPersonalDataServer","serviceEndpoint":"{home}"}}]}}"##
    )
}

/// Whoever has `example.com` publishes this under their name.
fn publish_set(world: &World, id: &str, permissions: &str) {
    publish_lexicon(world, id, &lexicon(id, permissions));
}

/// Any lexicon.
pub fn publish_lexicon(world: &World, id: &str, record: &Json) {
    set_page(world, "dns", r#"{"records":["v=spf1 -all","did=did:web:lexicons.zz"]}"#);
    set_page(world, "did", &document(&key(1), "https://home.zz"));
    let file = proof("did:web:lexicons.zz", &key(1), id, record);
    world.net.lock().unwrap().files.insert(at(id), file);
}

/// One of many owners has a set.
fn name(number: usize) -> String {
    format!("com.example{number}.authFull")
}

fn publish_of(world: &World, number: usize, permissions: &str) {
    let mut net = world.net.lock().unwrap();
    let did = format!("did:web:l{number}.zz");
    net.pages.insert(format!("http://egress/dns/txt?name=_lexicon.example{number}.com"), Ok((200, format!(r#"{{"records":["did={did}"]}}"#))));
    let document = document(&key(1), &format!("https://h{number}.zz")).replace("did:web:lexicons.zz", &did);
    net.pages.insert(format!("https://l{number}.zz/.well-known/did.json"), Ok((200, document)));
    let file = proof(&did, &key(1), &name(number), &lexicon(&name(number), permissions));
    net.files.insert(format!("https://h{number}.zz/xrpc/com.atproto.sync.getRecord?did={did}&collection={COLLECTION}&rkey={}", name(number)), file);
}

pub fn take_away(world: &World, id: &str) {
    assert!(world.net.lock().unwrap().files.remove(&at(id)).is_some());
}

/// An app that may ask for all of these.
pub fn publish_app(world: &World, scopes: &str) {
    let papers = super::pushes::papers(APP).replace("transition:generic", scopes);
    world.net.lock().unwrap().pages.insert(APP.into(), Ok((200, papers)));
}

fn asks_for(scope: &str) -> String {
    body(APP).replace("scope=atproto", &form(&[("scope", scope)]))
}

pub fn push_for(world: &World, scope: &str) -> Reply {
    push(world, &asks_for(scope))
}

fn job_for(world: &World, scope: &str) -> Job {
    right(world, &asks_for(scope)).job_of(&OAUTH[0])
}

const REPO: &str = r#"{"type":"permission","resource":"repo","collection":["com.example.note"],"action":["create"]}"#;
const RPC: &str = r#"{"type":"permission","resource":"rpc","inheritAud":true,"lxm":["com.example.getThing"]}"#;

/// With an app that names a set, and Alice.
fn world() -> World {
    let world = super::pushes::world();
    publish(&world, super::pushes::APP);
    publish_app(&world, &format!("include:{FULL} include:{FULL}?aud=did:web:view.zz%23view include:com.example.authNone blob:*/*"));
    publish_set(&world, FULL, &format!("{REPO},{RPC}"));
    account(&world, "alice");
    world.net.lock().unwrap().asked.clear();
    world
}

pub fn questions(world: &World) -> Vec<String> {
    let found = asked(world).iter().map(|one| one.replace("GET ", "")).collect();
    world.net.lock().unwrap().asked.clear();
    found
}

const NO_SET: &str = "Unable to resolve the permission set \"com.example.authFull\"";

#[test]
fn an_app_gets_what_its_set_lists() {
    let world = world();
    let scope = format!("atproto blob:*/* include:{FULL}?aud=did:web:view.zz%23view");
    let uri = request_uri(&world, APP, &scope, "x");
    assert_eq!(questions(&world), [APP.to_string(), at("dns"), at("did"), at(FULL)]);

    // The person sees what is in it, whose word that is, and that it may change.
    let page = super::pages::page(&world, APP, &uri).ok().text();
    for words in [
        "<li>Create records of these kinds: com.example.note</li>",
        "<li>Ask the service did:web:view.zz#view as you for: com.example.getThing</li>",
        "<li>Upload files of any type</li>",
        "<p>Some of this is what <code>com.example.authFull</code> lists today. Whoever has <strong>example.com</strong> may change that, but only for things whose names start with <code>com.example</code>, and for all that is in spaces of a type whose name does.</p>",
    ] {
        assert!(page.contains(words), "{page}");
    }

    let login = login_with(&world, APP, "alice", &scope, &new_verifier());
    let tokens = exchange(&world, &login).ok();
    let whole = "repo:com.example.note?action=create rpc:com.example.getThing?aud=did:web:view.zz%23view atproto blob:*/*";
    assert_eq!(tokens.at("scope"), whole);
    let held = grants(&world).remove(0).1;
    assert_eq!((held.scope.as_str(), held.asked.as_deref()), (whole, Some(scope.as_str())));

    let did = did_of(&world, "alice");
    let create = |collection: &str| Ask::post("com.atproto.repo.createRecord", &format!(r#"{{"repo":"{did}","collection":"{collection}","record":{{}}}}"#));
    let go = |ask: &Ask| world.ask(&by(&world, ask, &tokens.at("access_token")));
    go(&create("com.example.note")).ok();
    go(&create("com.example.other")).is(403, "ScopeMissingError", "Missing required scope \"repo:com.example.other?action=create\"");
    let service_auth = |method: &str| go(&Ask::get("com.atproto.server.getServiceAuth", &format!("aud={VIEW}&lxm={method}")));
    service_auth("com.example.getThing").ok();
    service_auth("com.example.getOther").is(403, "ScopeMissingError", "Missing required scope \"rpc:com.example.getOther?aud=did:web:view.zz%23view\"");
    // Nobody was asked again for all that.
    assert_eq!(questions(&world), Vec::<String>::new());

    // Who names no service gets none, and who names no set isn't told about any.
    let tokens = exchange(&world, &login_with(&world, APP, "alice", &format!("atproto include:{FULL}"), &new_verifier())).ok();
    assert_eq!(tokens.at("scope"), "repo:com.example.note?action=create atproto");
    let page = super::pages::page(&world, APP, &request_uri(&world, APP, "atproto", "x")).ok().text();
    assert!(!page.contains("lists today"), "{page}");
}

/// The proofs of the reference, whole: from the name to the answer that the app gets.
#[test]
fn proofs_as_the_reference_sees_them() {
    let vectors = vectors();
    let (mut good, mut bad) = (0, 0);
    for row in rows(&vectors, "proven") {
        let [name, key, file] = [0, 1, 2].map(|at| row[at].text().unwrap());
        let world = super::pushes::world();
        publish_app(&world, &format!("include:{FULL}"));
        {
            let mut net = world.net.lock().unwrap();
            net.pages.insert(at("dns"), Ok((200, r#"{"records":["did=did:web:example.com"]}"#.into())));
            let document = document(&self::key(1), "https://home.zz").replace("lexicons.zz", "example.com");
            let ours = self::key(1).public().to_did_key().replace("did:key:", "");
            net.pages.insert("https://example.com/.well-known/did.json".into(), Ok((200, document.replace(&ours, &key.replace("did:key:", "")))));
            net.files.insert(at(FULL).replace("lexicons.zz", "example.com"), encoding::base64_decode(file).unwrap());
        }
        let answer = push_for(&world, &format!("atproto include:{FULL}"));
        match row[3].text() {
            Some(scopes) => {
                assert_eq!((answer.status, scopes), (201, "repo:com.example.a"), "{name}: {}", answer.text());
                good += 1;
            }
            None => {
                assert_eq!((answer.status, answer.at("error"), answer.at("error_description")), (400, "invalid_scope".into(), NO_SET.into()), "{name}");
                bad += 1;
            }
        }
    }
    assert_eq!((good, bad), (5, 20));
}

/// One text for whatever is wrong, and nobody is asked again at once.
#[test]
fn a_set_that_nobody_has() {
    let home = |home: &str| document(&key(1), home);
    let without = |what: &str| home("https://home.zz").replace(what, "another");
    let cases: Vec<(&str, &str, Result<String, Failure>, usize)> = vec![
        ("no name", "dns", Err(Failure::NoSuchName), 1),
        ("no DNS", "dns", Err(Failure::Other), 1),
        ("no record", "dns", Ok(r#"{"records":[]}"#.into()), 1),
        ("another record", "dns", Ok(r#"{"records":["dd=did:web:lexicons.zz","x"]}"#.into()), 1),
        ("two records", "dns", Ok(r#"{"records":["did=did:web:lexicons.zz","did=did:web:other.zz"]}"#.into()), 1),
        ("no DID", "dns", Ok(r#"{"records":["did=lexicons.zz"]}"#.into()), 1),
        ("a DID of another kind", "dns", Ok(r#"{"records":["did=did:key:zQ3shokFTS3brHcDQrn82RUDfCZESWL1ZdCEJwekUDPQiYBme"]}"#.into()), 1),
        ("a DID with a port", "dns", Ok(r#"{"records":["did=did:web:lexicons.zz%3A8080"]}"#.into()), 1),
        ("a DID with the usual port", "dns", Ok(r#"{"records":["did=did:web:lexicons.zz%3A443"]}"#.into()), 1),
        ("a DID that the directory can't have", "dns", Ok(r#"{"records":["did=did:plc:lexicons"]}"#.into()), 1),
        ("no document", "did", Err(Failure::NoSuchName), 2),
        ("a document that is none", "did", Ok("{}".into()), 2),
        ("no key", "did", Ok(without("#atproto\",\"type\":\"Multikey")), 2),
        ("no server", "did", Ok(without("#atproto_pds")), 2),
        ("no https", "did", Ok(home("http://home.zz")), 2),
        ("a port", "did", Ok(home("https://home.zz:8443")), 2),
        ("an address", "did", Ok(home("https://10.0.0.1")), 2),
        ("a name of our own network", "did", Ok(home("https://localhost")), 2),
        ("a user", "did", Ok(home("https://a@home.zz")), 2),
        ("no record there", FULL, Err(Failure::Other), 3),
        ("an answer that isn't a CAR file", FULL, Ok("{}".into()), 3),
    ];
    for (name, place, page, count) in cases {
        let world = world();
        {
            let mut net = world.net.lock().unwrap();
            net.files.remove(&at(place));
            net.pages.insert(at(place), page.map(|text| (200, text)));
        }
        let ask = || push_for(&world, &format!("atproto include:{FULL}"));
        ask().is_refused(400, "invalid_scope", NO_SET);
        assert_eq!(questions(&world).len(), 1 + count, "{name}");
        ask().is_refused(400, "invalid_scope", NO_SET);
        assert_eq!(questions(&world).len(), 0, "{name}");
    }

    // Another status says that it isn't there either, though the right file comes with it.
    for (status, answers) in [(200, 201), (404, 400), (206, 400), (500, 400)] {
        let world = world();
        let file = world.net.lock().unwrap().files[&at(FULL)].clone();
        let walk = walk_job(&world, &mut job_for(&world, &format!("atproto include:{FULL}")), |_, stop| match stop {
            Stop::Fetch(question) if question.url == at(FULL) => Act::Answer(Ok(Fetched { status, mime: String::new(), etag: String::new(), body: file.clone(), at: now_ms() })),
            _ => Act::Go,
        });
        assert_eq!(walk.reply.status, answers, "{status}");
        // An app that doesn't name it gets on.
        push_for(&world, "atproto").ok_as(201);
    }
}

/// What may be read, for how long, and that nothing says who wanted it.
#[test]
fn what_we_ask_of_whoever_has_a_set() {
    let world = world();
    let walk = walk_job(&world, &mut job_for(&world, &format!("atproto include:{FULL}")), |_, _| Act::Go);
    let asked: Vec<&Question> = walk.stops.iter().map(|stop| if let Stop::Fetch(question) = stop { question } else { panic!("{stop:?}") }).collect();
    assert_eq!(asked.iter().map(|question| question.url.clone()).collect::<Vec<_>>(), [APP.to_string(), at("dns"), at("did"), at(FULL)]);
    let question = asked[3];
    assert_eq!((question.is_post, question.body.len(), question.headers.len()), (false, 0, 0));
    assert_eq!((question.most, question.redirects, question.timeout_ms), (131_072, 0, 5000));
}

/// The document of a DID names the server that has its records, and that could be the host of the AppView, the directory or a relay. With `lookups_accounts_only` it isn't asked for that.
#[test]
fn a_set_at_the_appview() {
    for home in ["view.zz", "plc.zz", "relay.zz"] {
        for (is_on, questions, status) in [(false, 4, 201), (true, 3, 400)] {
            let world = World::with(|config| {
                services(config);
                (config.plc_url, config.crawlers) = ("https://plc.zz".into(), vec!["https://relay.zz".into()]);
                (config.has_oauth, config.lookups_accounts_only) = (true, is_on);
            });
            publish_app(&world, &format!("include:{FULL}"));
            publish_set(&world, FULL, REPO);
            set_page(&world, "did", &document(&key(1), &format!("https://{home}")));
            let mut net = world.net.lock().unwrap();
            let file = net.files.remove(&at(FULL)).unwrap();
            net.files.insert(at(FULL).replace("home.zz", home), file);
            drop(net);
            // The second time it is known, whether it was asked for or not.
            for count in [questions, 0] {
                let answer = push_for(&world, &format!("atproto include:{FULL}"));
                assert_eq!((answer.status, self::questions(&world).len()), (status, count), "{home}, {is_on}: {}", answer.text());
                if is_on {
                    answer.is_refused(400, "invalid_scope", NO_SET);
                }
            }
        }
    }
}

/// A document that we have may be older than the key.
#[test]
fn a_new_key_of_whoever_has_the_set() {
    let none = "com.example.authNone";
    for (is_said, status) in [(false, 400), (true, 201)] {
        let world = world();
        push_for(&world, &format!("atproto include:{FULL}")).ok_as(201);
        questions(&world);
        world.net.lock().unwrap().files.insert(at(none), proof("did:web:lexicons.zz", &key(2), none, &lexicon(none, "")));
        if is_said {
            set_page(&world, "did", &document(&key(2), "https://home.zz"));
        }
        let answer = push_for(&world, &format!("atproto include:{none}"));
        assert_eq!((answer.status, questions(&world)), (status, vec![at("dns"), at(none), at("did")]), "{}", answer.text());
    }

    // Whoever has a name can sign with any key at all, so we don't ask for each of those.
    let world = world();
    publish_app(&world, &(0..13).map(|number| format!("include:com.example.a{number}")).collect::<Vec<_>>().join(" "));
    push_for(&world, "atproto").ok_as(201);
    questions(&world);
    let documents: Vec<usize> = (0..13).map(|number| {
        let id = format!("com.example.a{number}");
        world.net.lock().unwrap().files.insert(at(&id), proof("did:web:lexicons.zz", &key(2), &id, &lexicon(&id, "")));
        push_for(&world, &format!("atproto include:{id}")).is_refused(400, "invalid_scope", &NO_SET.replace(FULL, &id));
        questions(&world).iter().filter(|url| **url == at("did")).count()
    }).collect();
    assert_eq!(documents, [vec![1; 11], vec![0; 2]].concat());
}

fn begin(world: &World) -> Reply {
    exchange(world, &login_with(world, APP, "alice", &format!("atproto include:{FULL}"), &new_verifier())).ok()
}

/// All answers that come from now on came so long ago.
pub fn age(world: &World, age: u64) {
    world.net.lock().unwrap().age = age;
}

/// Whoever has the set may give the app more or less, within what is theirs. It counts from the next refresh on, once we have looked, which is once a day.
#[test]
fn a_set_that_changes() {
    let world = world();
    age(&world, DAY - MINUTE);
    let first = begin(&world);
    assert_eq!(first.at("scope"), "repo:com.example.note?action=create atproto");
    questions(&world);
    publish_set(&world, FULL, &REPO.replace("create", "delete"));
    let second = refresh_as(&world, APP, &first.at("refresh_token")).ok();
    assert_eq!((second.at("scope"), questions(&world)), (first.at("scope"), vec![]));

    let world = self::world();
    age(&world, DAY);
    let first = begin(&world);
    questions(&world);
    publish_set(&world, FULL, &REPO.replace("create", "delete"));
    let second = refresh_as(&world, APP, &first.at("refresh_token")).ok();
    assert_eq!(second.at("scope"), "repo:com.example.note?action=delete atproto");
    assert_eq!(questions(&world).last(), Some(&at(FULL)));
    let held = grants(&world).remove(0).1;
    assert_eq!((held.scope, held.asked), (second.at("scope"), Some(format!("atproto include:{FULL}"))));
    let did = did_of(&world, "alice");
    let create = Ask::post("com.atproto.repo.createRecord", &format!(r#"{{"repo":"{did}","collection":"com.example.note","record":{{}}}}"#));
    world.ask(&by(&world, &create, &second.at("access_token"))).is(403, "ScopeMissingError", "Missing required scope \"repo:com.example.note?action=create\"");
}

/// A set of so many methods, each of which makes 36 letters of what the app may do.
fn much(count: usize) -> String {
    vec![RPC.replace("getThing", "getEverything").replace("\"inheritAud\":true", "\"aud\":\"*\""); count].join(",")
}

/// What somebody has allowed stays, though the set be gone, too large, or not to be asked for just now.
#[test]
fn a_set_that_is_gone_ends_nothing() {
    for change in ["gone", "too much", "too often"] {
        let world = world();
        age(&world, 91 * DAY);
        let first = begin(&world);
        age(&world, 0);
        match change {
            "gone" => take_away(&world, FULL),
            "too much" => publish_set(&world, FULL, &much(1000)),
            _ => {
                for number in 0..20 {
                    push_from(&world, &body(&format!("https://b{number}.zz/x.json")), "192.0.2.1");
                }
            }
        }
        let second = refresh_as(&world, APP, &first.at("refresh_token")).ok();
        assert_eq!(second.at("scope"), "repo:com.example.note?action=create atproto", "{change}");
        // The same in the row, so that it goes on like this.
        let third = refresh_as(&world, APP, &second.at("refresh_token")).ok();
        assert_eq!((third.at("scope"), grants(&world).remove(0).1.scope), (second.at("scope"), second.at("scope")), "{change}");
        // But for somebody new it has to be there.
        let answer = push_for(&world, &format!("atproto include:{FULL}"));
        let expected = match change {
            "gone" => (400, "invalid_scope", NO_SET),
            "too much" => (400, "invalid_scope", "The permission sets list too much"),
            _ => (429, "invalid_request", "Rate Limit Exceeded"),
        };
        answer.is_refused(expected.0, expected.1, expected.2);
    }
}

/// All that an app may do has 32 KB: 910 times 36 letters and the ` atproto` behind them are one less.
#[test]
fn how_much_the_sets_may_come_to() {
    let world = world();
    publish_set(&world, FULL, &much(910));
    assert_eq!(begin(&world).at("scope").len(), 32 * 1024 - 1);
    let world = self::world();
    publish_set(&world, FULL, &much(911));
    push_for(&world, &format!("atproto include:{FULL}")).is_refused(400, "invalid_scope", "The permission sets list too much");
}

/// It was there when the app asked, and not any more when the person comes. The app hears it, as it hears a no.
#[test]
fn a_set_that_goes_while_somebody_reads() {
    let world = world();
    age(&world, 91 * DAY);
    let uri = request_uri(&world, APP, &format!("atproto include:{FULL}"), "x");
    age(&world, 0);
    take_away(&world, FULL);
    let mut link = Ask::get("/oauth/authorize", "");
    link.query = vec![("client_id".into(), APP.into()), ("request_uri".into(), uri.clone())];
    let shown = walk_job(&world, &mut link.job_of(&OAUTH[1]), |_, _| Act::Go).reply;
    let place = "https://app.zz/cb?iss=https%3A%2F%2Fpds.test&error=invalid_scope&error_description=Unable%20to%20resolve%20the%20permission%20set%20%22com.example.authFull%22";
    assert_eq!(sent_to(&shown), place);
    assert_eq!(sent_to(&allow_as(&world, APP, &uri, "alice.pds.test", "alice-pass")), place);
    assert_eq!(grants(&world), []);
}

/// A set that somebody uses is found without asking, also while others name many, and what it takes to ask is counted as for apps.
#[test]
fn how_often_we_ask_for_sets() {
    let world = world();
    let scope = |number: usize| format!("atproto include:com.example.a{number}");
    let sets: Vec<String> = (0..150).map(|number| format!("include:com.example.a{number}")).collect();
    publish_app(&world, &sets.join(" "));
    push_for(&world, "atproto").ok_as(201);
    let ask = |number: usize, ip: &str| push_from(&world, &asks_for(&scope(number)), ip).status;
    // One address: 20 in five minutes
    let found: Vec<u16> = (0..22).map(|number| ask(number, "192.0.2.7")).collect();
    assert_eq!((found.iter().filter(|status| **status == 400).count(), &found[20..]), (20, &[429, 429][..]));
    // One host: 100, whoever asks
    let found: Vec<u16> = (22..150).map(|number| ask(number, &format!("198.51.100.{}", number / 10))).collect();
    assert_eq!(found.iter().filter(|status| **status == 400).count(), 80);
    let records = questions(&world).iter().filter(|url| url.starts_with("https://home.zz/")).count();
    assert_eq!(records, 100);
    // But for an app that somebody here may be using
    let key = format!("o/a/{}", encoding::hex_encode(&sha256(APP.as_bytes())[..16])).into_bytes();
    put(&world, 0, vec![(key, Some(InUse { until: now_ms() + DAY }.write()))]);
    assert_eq!(ask(149, "203.0.113.1"), 400);
    assert_eq!(questions(&world).last(), Some(&at("com.example.a149")));
}

/// Each set takes three of the questions that strangers have for all apps, so there is no more than two hundred of these in five minutes, whoever has them.
#[test]
fn sets_count_with_all_that_strangers_ask() {
    let world = world();
    let scope = |number: usize| format!("atproto include:com.example.a{number}");
    let sets: Vec<String> = (0..150).map(|number| format!("include:com.example.a{number}")).collect();
    publish_app(&world, &sets.join(" "));
    push_for(&world, "atproto").ok_as(201);
    let ask = |number: usize, ip: &str| push_from(&world, &asks_for(&scope(number)), ip).status;
    // The app's own document was one, and so are these. That leaves 95.
    for number in 0..504 {
        push_from(&world, &body(&format!("https://b{number}.zz/x.json")), &format!("2001:db8:0:{:x}::1", number / 20));
    }
    let found: Vec<u16> = (0..40).map(|number| ask(number, &format!("198.51.100.{}", number / 10))).collect();
    assert_eq!((found.iter().filter(|status| **status == 400).count(), &found[31..]), (31, &[429; 9][..]));
    // Two are left, which is one too few for a set.
    assert_eq!([1, 2, 3].map(|number| push_from(&world, &body(&format!("https://c{number}.zz/x.json")), "203.0.113.1").status), [400, 400, 429]);
    let key = format!("o/a/{}", encoding::hex_encode(&sha256(APP.as_bytes())[..16])).into_bytes();
    put(&world, 0, vec![(key, Some(InUse { until: now_ms() + DAY }.write()))]);
    assert_eq!(ask(39, "203.0.113.1"), 400);
}

/// Somebody here has let in an app whose document names hundreds of sets, and DNS leads them all to one host. Thirty of them in five minutes are its own, also if that host was asked for a hundred,
/// or if all that apps may ask is used up. After that it goes on like an app that nobody uses, so no host is asked more often for it than for strangers. The log names it, once, and as one that
/// may have done nothing.
#[test]
fn an_app_that_is_used_has_a_bound_of_its_own() {
    for (has_limits, is_full) in [(true, false), (false, false), (true, true)] {
        let world = World::with(|config| (config.has_oauth, config.has_rate_limits) = (true, has_limits));
        let nonce = super::pushes::nonce(&world);
        let [used, other, new] = ["https://used.zz/sets.json?a=b", "https://other.zz/sets.json", "https://new.zz/sets.json"];
        let sets: Vec<String> = (0..200).map(|number| format!("include:com.example.a{number}")).collect();
        for app in [used, other, new] {
            let papers = super::pushes::papers(app).replace("transition:generic", &sets.join(" "));
            world.net.lock().unwrap().pages.insert(app.into(), Ok((200, papers)));
        }
        for app in [used, other] {
            let key = format!("o/a/{}", encoding::hex_encode(&sha256(app.as_bytes())[..16])).into_bytes();
            put(&world, 0, vec![(key, Some(InUse { until: now_ms() + DAY }.write()))]);
        }
        // Whoever is asked there has none of them, but for one.
        publish_set(&world, "com.example.a199", REPO);
        let mut address = 0;
        let mut ask = |app: &str, scope: &str| {
            address += 1;
            push_with(&world, &asks_for(scope).replace(&form(&[("client_id", APP)]), &form(&[("client_id", app)])), &format!("2001:db8:0:{address:x}::1"), &nonce).status
        };
        if is_full {
            let mut others = (0..).map(|number| format!("https://b{number}.zz/x.json"));
            while world.server.limits.has_questions(1, now_ms()) {
                ask(&others.next().unwrap(), "atproto");
            }
        }
        // The first line after a while is in the log at once, so another one has to come before those that we want to see.
        world.server.refusals.add(Why::Disk);
        let mut asks = |app: &str, sets: std::ops::Range<usize>| {
            questions(&world);
            let found: Vec<u16> = sets.map(|number| ask(app, &format!("atproto include:com.example.a{number}"))).collect();
            (found, questions(&world).iter().filter(|url| url.starts_with("https://home.zz/")).count())
        };
        let line = || world.server.refusals.line(std::time::Instant::now(), true);
        let first = "apps that people here use have used up their own bound for questions to other servers, and go on with what all apps share. ";
        assert_eq!(asks(used, 199..200), (vec![201], 1));
        assert_eq!(asks(used, 0..29), (vec![400; 29], 29));
        assert_eq!(line(), None);
        if is_full {
            assert_eq!(asks(used, 29..60), (vec![429; 31], 0));
            let said = line().unwrap();
            assert!(said.starts_with(&format!("requests refused since the last such line: 31 (429, as too much was asked of other servers for apps). {first}")), "{said}");
            assert!(said.ends_with(": https://used.zz/sets.json"), "{said}");
            // It goes on with what we have, and so do its people. Only once is it named.
            assert_eq!(asks(used, 198..200), (vec![429, 201], 0));
            assert_eq!(line().unwrap(), "requests refused since the last such line: 1 (429, as too much was asked of other servers for apps)");
            // No other app that is used feels it.
            assert_eq!(asks(other, 60..90), (vec![400; 30], 30));
            assert_eq!(asks(new, 90..130), (vec![429; 40], 0));
            continue;
        }
        assert_eq!(asks(used, 29..60), (vec![400; 31], 31));
        let said = line().unwrap();
        assert!(said.starts_with(first) && said.ends_with(": https://used.zz/sets.json"), "{said}");
        // 39 more, and the host was asked for a hundred. Now the two are like strangers there, but for the thirty of the other one.
        assert_eq!(asks(used, 60..110), ([vec![400; 39], vec![429; 11]].concat(), 39));
        assert_eq!(asks(new, 110..120), (vec![429; 10], 0));
        assert_eq!(asks(other, 120..160), ([vec![400; 30], vec![429; 10]].concat(), 30));
        assert_eq!(asks(used, 198..200), (vec![429, 201], 0));
        let said = line().unwrap();
        assert!(said.starts_with(first) && said.ends_with(": https://other.zz/sets.json"), "{said}");
    }
}

/// The same for what it says of itself, which goes by another count.
#[test]
fn how_often_we_ask_for_an_app_that_is_used() {
    for is_full in [false, true] {
        let world = World::with(|config| (config.has_oauth, config.has_rate_limits) = (true, true));
        let nonce = super::pushes::nonce(&world);
        // After ten minutes each of these is asked for again.
        age(&world, 11 * MINUTE);
        let [used, other] = ["https://used.zz/x.json", "https://other.zz/x.json"];
        for app in [used, other] {
            publish(&world, app);
            let key = format!("o/a/{}", encoding::hex_encode(&sha256(app.as_bytes())[..16])).into_bytes();
            put(&world, 0, vec![(key, Some(InUse { until: now_ms() + DAY }.write()))]);
        }
        let ask = |app: &str, number: usize| push_with(&world, &body(app), &format!("2001:db8:0:{number:x}::1"), &nonce).status;
        let mut others = 100..;
        while is_full && world.server.limits.has_questions(1, now_ms()) {
            let number = others.next().unwrap();
            ask(&format!("https://b{number}.zz/x.json"), number);
        }
        questions(&world);
        let found: Vec<u16> = (0..25).map(|number| ask(used, number)).collect();
        assert_eq!(found, [vec![201; 20], vec![if is_full { 429 } else { 201 }; 5]].concat());
        assert_eq!((questions(&world).len(), ask(other, 25)), (if is_full { 20 } else { 25 }, 201));
    }
}

/// Strangers take the places among the questions with slow documents of their own, and then name an app that somebody here uses. Nobody is asked, so it counts for nothing of the app's, at whichever
/// of its questions that happens.
#[test]
fn what_nobody_could_be_asked_counts_for_no_app() {
    let used = || {
        let world = world();
        let key = format!("o/a/{}", encoding::hex_encode(&sha256(APP.as_bytes())[..16])).into_bytes();
        put(&world, 0, vec![(key, Some(InUse { until: now_ms() + DAY }.write()))]);
        world
    };
    let scope = format!("atproto include:{FULL}");
    let mut address = 0;
    // There is no place for the first question that has these words in it.
    let mut refused = |world: &World, words: &str| {
        address += 1;
        let mut ask = right(world, &asks_for(&scope));
        ask.ip = format!("2001:db8:0:{address:x}::1");
        let answer = walk_job(world, &mut ask.job_of(&OAUTH[0]), |_, stop| match stop {
            Stop::Fetch(question) if question.url.contains(words) => Act::Refuse,
            _ => Act::Go,
        });
        assert!(matches!(answer.stops.last(), Some(Stop::Fetch(question)) if question.url.contains(words)), "{words}: {:?}", answer.stops);
        assert_eq!(answer.reply.status, 503);
    };
    // How many sets, and how many documents, the app may have us ask for after that.
    let left = |world: &World| [true, false].map(|is_set| (0..50).filter(|_| world.server.limits.take_own(APP, is_set, now_ms()).is_some()).count());

    // Also if the same request had us ask for the app's document, which did find a place.
    for (words, papers) in [("app.zz", 20), ("/dns/", 19), ("did.json", 19), ("getRecord", 19)] {
        let world = used();
        refused(&world, words);
        assert_eq!(left(&world), [30, papers], "{words}");
    }

    let world = used();
    for _ in 0..25 {
        refused(&world, "app.zz");
    }
    for words in ["/dns/", "did.json", "getRecord"] {
        for _ in 0..15 {
            refused(&world, words);
        }
    }
    push_for(&world, &scope).ok_as(201);
    assert_eq!(left(&world), [29, 19]);

    // Nor does it count if somebody is refused who has asked for too much. This is one document and nineteen sets, and then ten more.
    let world = used();
    let sets: Vec<String> = (0..29).map(|number| format!("include:com.example.a{number}")).collect();
    publish_app(&world, &sets.join(" "));
    let found: Vec<u16> = sets.iter().map(|set| push_from(&world, &asks_for(&format!("atproto {set}")), "192.0.2.7").status).collect();
    assert_eq!((found, left(&world)), ([vec![400; 19], vec![429; 10]].concat(), [11, 19]));

    // What was asked stays counted, though there is no place for something else after it, such as for the password. The answers are two days old here, so the set is asked for each time.
    let world = used();
    age(&world, 2 * DAY);
    let uri = request_uri(&world, APP, &scope, "x");
    let sent = form(&[("client_id", APP), ("request_uri", &uri), ("identifier", "alice.pds.test"), ("password", "alice-pass"), ("answer", "allow")]);
    let mut ask = Ask::post("/oauth/authorize", &sent);
    ask.headers = vec![("Content-Type".into(), "application/x-www-form-urlencoded".into()), ("Origin".into(), "https://pds.test".into())];
    let answer = walk_job(&world, &mut ask.job_of(&OAUTH[2]), |_, stop| if matches!(stop, Stop::Check(_)) { Act::Refuse } else { Act::Go });
    assert_eq!((answer.reply.status, answer.stops.len()), (503, 4), "{:?}", answer.stops);
    assert_eq!(left(&world), [28, 19]);
}

/// Strangers push things out of our memory with large documents of their own, also the one who had us ask for an app's. If that's an app that somebody here uses, they can't: it would have to
/// be asked for again, and that would use up what the app may have us ask.
#[test]
fn strangers_push_out_nothing_that_is_used() {
    for is_used in [true, false] {
        let world = world();
        let nonce = super::pushes::nonce(&world);
        if is_used {
            let key = format!("o/a/{}", encoding::hex_encode(&sha256(APP.as_bytes())[..16])).into_bytes();
            put(&world, 0, vec![(key, Some(InUse { until: now_ms() + DAY }.write()))]);
        }
        let first = "2001:db8:0:1::1";
        let sets = [asks_for(&format!("atproto include:{FULL}")), asks_for("atproto include:com.example.authNone")];
        let ask = || sets.each_ref().map(|sent| push_with(&world, sent, first, &nonce).status);
        assert_eq!((ask(), questions(&world).len()), ([201, 400], 6));
        assert_eq!((ask(), questions(&world).len()), ([201, 400], 0));
        // Each of these is more than half of a megabyte by our reckoning.
        let scopes: Vec<String> = (0..12_000).map(|nth| format!("a:{nth}")).collect();
        for number in 0..24 {
            let id = format!("https://big{number}.zz/x.json");
            let papers = super::pushes::papers(&id).replace("transition:generic", &scopes.join(" "));
            world.net.lock().unwrap().pages.insert(id.clone(), Ok((200, papers)));
            let place = if number < 6 { first.to_string() } else { format!("2001:db8:0:{number:x}::1") };
            assert_eq!(push_with(&world, &body(&id), &place, &nonce).status, 201);
        }
        questions(&world);
        assert_eq!((ask(), questions(&world).len()), ([201, 400], if is_used { 0 } else { 5 }));
    }
}

/// Strangers choose the names, and a line has 4096 bytes.
#[test]
fn how_many_apps_one_line_names() {
    let refusals = Refusals::new();
    refusals.add(Why::Disk);
    let line = || refusals.line(std::time::Instant::now(), true);
    refusals.name_app("https://a.zz/x.json", || false);
    assert_eq!(line(), None);
    // Whoever has no room there is still news for the next line.
    let mut asked = 0;
    for number in 0..12 {
        let is_news = || {
            asked += 1;
            true
        };
        refusals.name_app(&format!("https://a{number}.zz/{}", "x".repeat(2000)), is_news);
        refusals.name_account(&format!("did:plc:{number}{}", "x".repeat(2000)));
    }
    let said = line().unwrap();
    let counts = ["https://a", "https://a9.zz/x", "did:plc:", "did:plc:9x"].map(|words| said.matches(words).count());
    assert_eq!((asked, counts, said.len() < 4096, said.starts_with("apps that people here use "), line()), (10, [10, 1, 10, 1], true, true, None), "{said}");
}

/// A set that we have had is good for 90 days. After one day we look again, and if we may not just now, or somebody else is about to, it stays as it was.
#[test]
fn an_old_set_is_better_than_none() {
    let scope = format!("atproto include:{FULL}");
    let old = || {
        let world = world();
        age(&world, 2 * DAY);
        push_for(&world, &scope).ok_as(201);
        age(&world, 0);
        // What it says of itself is only good for ten minutes.
        push_for(&world, "atproto").ok_as(201);
        questions(&world);
        world
    };
    let get = |world: &World, ip: &str| push_from(world, &asks_for(&scope), ip).ok_as(201);

    // One address has asked for too much.
    let world = old();
    for number in 0..20 {
        push_from(&world, &body(&format!("https://b{number}.zz/x.json")), "192.0.2.7");
    }
    questions(&world);
    get(&world, "192.0.2.7");
    assert_eq!(questions(&world), Vec::<String>::new());
    get(&world, "192.0.2.8");
    assert_eq!(questions(&world).last(), Some(&at(FULL)));

    // The host that has it was asked too often.
    let world = old();
    for number in 0..100 {
        push_from(&world, &body(&format!("https://home.zz/{number}.json")), &format!("198.51.100.{}", number / 10));
    }
    questions(&world);
    get(&world, "192.0.2.8");
    assert!(!questions(&world).contains(&at(FULL)));

    // Somebody is about to ask, and nobody else does so until they have an answer.
    let world = old();
    let walk = walk_job(&world, &mut job_for(&world, &scope), |_, _| {
        let before = asked(&world).len();
        get(&world, "192.0.2.8");
        assert_eq!(asked(&world).len(), before);
        Act::Go
    });
    assert_eq!((walk.reply.status, walk.stops.len()), (201, 3));
}

/// Ten addresses fill our memory with what a hundred and sixty apps say of themselves, and none of them has a right request. What somebody uses stays.
#[test]
fn a_flood_takes_no_set_away() {
    let world = world();
    push_for(&world, &format!("atproto include:{FULL}")).ok_as(201);
    for number in 0..160 {
        let id = format!("https://a{number}.zz/x.json");
        let places: Vec<String> = (0..100).map(|nth| format!("\"https://app.zz/{nth}/{}\"", "x".repeat(600))).collect();
        let papers = super::pushes::papers(&id).replace("\"https://app.zz/cb\"", &places.join(","));
        world.net.lock().unwrap().pages.insert(id.clone(), Ok((200, papers)));
        assert_eq!(push_from(&world, &body(&id), &format!("2001:db8:0:{:x}::1", number / 16)).status, 400);
    }
    questions(&world);
    push_for(&world, &format!("atproto include:{FULL}")).ok_as(201);
    assert_eq!(questions(&world), Vec::<String>::new());
}

#[test]
fn how_many_sets_an_app_may_name() {
    let world = World::with(|config| (config.has_oauth, config.has_rate_limits) = (true, true));
    let include = |count: usize| (0..count).map(|number| format!("include:{}", name(number))).collect::<Vec<_>>().join(" ");
    publish_app(&world, &include(17));
    for number in 0..17 {
        publish_of(&world, number, "");
    }
    push_for(&world, &format!("atproto {}", include(17))).is_refused(400, "invalid_scope", "An app may name 16 permission sets at most");
    assert_eq!(questions(&world).len(), 1);
    // Three questions for each, which is more than any other request may have. It begins again after each of them, and is one request all the same: of 50
    // that one address may send for an app in five minutes.
    for number in 1..51 {
        let answer = push_for(&world, &format!("atproto {}", include(16)));
        assert_eq!((answer.status, questions(&world).len()), (if number < 50 { 201 } else { 429 }, if number == 1 { 48 } else { 0 }), "{number}");
    }
}

/// What an app goes on with, set by set: what each one says now, or what it gave before.
#[test]
fn what_a_refresh_keeps() {
    let set = |id: &str, permissions: &str| (id.to_string(), Arc::new(Set::read(id, &value(&lexicon(id, permissions))).unwrap()));
    let records = |names: &[&str]| {
        let names: Vec<String> = names.iter().map(|name| format!("\"{name}\"")).collect();
        format!(r#"{{"type":"permission","resource":"repo","collection":[{}]}}"#, names.join(","))
    };
    let scope = "include:a.one.x include:b.two.x?aud=did:web:view.zz%23view repo:b.two.own atproto";
    let before = "repo:a.one.old repo:b.two.old rpc:b.two.ask?aud=did:web:view.zz%23view repo:b.two.own atproto";
    let one = set("a.one.x", &records(&["a.one.new"]));
    let two = set("b.two.x", &records(&["b.two.new"]));
    for (known, expected) in [
        (vec![], before.to_string()),
        (vec![one.clone(), two.clone()], "repo:a.one.new repo:b.two.new repo:b.two.own atproto".into()),
        // Nobody keeps what the first owner has taken out because the second one's set is gone, nor the other way round.
        (vec![one.clone()], before.replace("one.old", "one.new")),
        (vec![two.clone()], "repo:a.one.old repo:b.two.new repo:b.two.own atproto".into()),
        // One that lists too much stays as it was, wherever it stands, and the other doesn't.
        (vec![set("a.one.x", &much(1000).replace("com.example.", "a.one.longer.")), two.clone()], "repo:a.one.old repo:b.two.new repo:b.two.own atproto".into()),
        (vec![one.clone(), set("b.two.x", &much(1000).replace("com.example.", "b.two.longer."))], before.replace("one.old", "one.new")),
    ] {
        assert_eq!(renew(scope, &known, before), expected);
    }
    // What isn't of a set's group didn't come from it, nor did what isn't about records or requests.
    let odd = "repo:a.oneother.x repo:a.one repo?collection=a.one.a&collection=a.two.b repo:* rpc:*?aud=did:web:view.zz%23view blob:*/* transition:generic repo:a.one.deeper.y";
    assert_eq!(renew("include:a.one.x atproto", &[], odd), "repo:a.one.deeper.y atproto");
    // Two sets under one domain: what either gave is there once.
    assert_eq!(renew("include:a.one.x include:a.one.y atproto", &[], "repo:a.one.b repo:a.one.c atproto"), "repo:a.one.b repo:a.one.c atproto");
}

/// An app names a set of somebody else's and one of its own, and takes its own away.
#[test]
fn an_app_keeps_nothing_by_a_set_of_its_own() {
    let world = world();
    let records = |number: usize, name: &str| format!(r#"{{"type":"permission","resource":"repo","collection":["com.example{number}.{name}"]}}"#);
    let scope = format!("atproto include:{} include:{}", name(0), name(1));
    publish_app(&world, &scope.replace("atproto ", ""));
    publish_of(&world, 0, &format!("{},{}", records(0, "good"), records(0, "bad")));
    publish_of(&world, 1, &records(1, "own"));
    age(&world, 91 * DAY);
    let first = exchange(&world, &login_with(&world, APP, "alice", &scope, &new_verifier())).ok();
    assert_eq!(first.at("scope"), "repo:com.example0.good repo:com.example0.bad repo:com.example1.own atproto");
    age(&world, 0);
    publish_of(&world, 0, &records(0, "good"));
    world.net.lock().unwrap().pages.insert("http://egress/dns/txt?name=_lexicon.example1.com".into(), Ok((200, r#"{"records":[]}"#.into())));
    let second = refresh_as(&world, APP, &first.at("refresh_token")).ok();
    assert_eq!(second.at("scope"), "repo:com.example0.good repo:com.example1.own atproto");
}

/// An app doesn't wait long for the answer to a refresh, and to ask again with the same token ends its grant. So other people's servers have little time to say what a set lists.
#[test]
fn a_refresh_has_little_time_for_sets() {
    let world = world();
    let scope = format!("atproto include:{} include:{} include:{}", name(0), name(1), name(2));
    publish_app(&world, &scope.replace("atproto ", ""));
    let publish = |what: &str| (0..3).for_each(|number| publish_of(&world, number, &format!(r#"{{"type":"permission","resource":"repo","collection":["com.example{number}.{what}"]}}"#)));
    publish("old");
    age(&world, 91 * DAY);
    let first = exchange(&world, &login_with(&world, APP, "alice", &scope, &new_verifier())).ok();
    age(&world, 0);
    publish("new");
    questions(&world);
    let refresh = |token: &str, wait: u64| {
        let mut times = Vec::new();
        let fields = [("grant_type", "refresh_token"), ("client_id", APP), ("refresh_token", token)];
        let mut job = ask(TOKEN, &fields, &right_proof(&world, TOKEN, &Client::new(0))).job_of(&OAUTH[3]);
        let reply = walk_job(&world, &mut job, |_, stop| {
            if let Stop::Fetch(question) = stop {
                times.push(question.timeout_ms);
                std::thread::sleep(Duration::from_millis(wait));
            }
            Act::Go
        }).reply.ok();
        (reply.at("scope"), reply.at("refresh_token"), times)
    };
    // An answer comes after more than a second. Nothing else is asked then.
    let (scope, token, times) = refresh(&first.at("refresh_token"), 1050);
    assert_eq!((scope, times), (first.at("scope"), vec![2000]));
    // For ten seconds nobody asks for that set again. There is enough time for the second, and the next time for the third.
    let (scope, token, times) = refresh(&token, 550);
    assert_eq!((scope, times), (first.at("scope").replace("1.old", "1.new"), vec![2000; 2]));
    let (scope, _, times) = refresh(&token, 0);
    assert_eq!((scope, times), (first.at("scope").replace("1.old", "1.new").replace("2.old", "2.new"), vec![2000; 2]));
}

const OLD: &str = "repo:com.example1.old atproto";
const NEW: &str = "repo:com.example1.new atproto";

/// The app was let in with a set, and we have started again since then. What that lists is another thing by now. Gives the refresh token.
fn let_in_before(world: &World) -> String {
    publish_app(world, &format!("include:{FULL} include:{}", name(1)));
    let token = begin(world).at("refresh_token");
    let (key, mut grant) = grants(world).remove(0);
    (grant.scope, grant.asked) = (OLD.into(), Some(format!("atproto include:{}", name(1))));
    put(world, number_of(world, "alice"), vec![(key.into_bytes(), Some(grant.write()))]);
    publish_of(world, 1, r#"{"type":"permission","resource":"repo","collection":["com.example1.new"]}"#);
    token
}

fn refresh_of(world: &World, ip: &str, token: &str) -> Job {
    let fields = [("grant_type", "refresh_token"), ("client_id", APP), ("refresh_token", token)];
    let mut ask = ask(TOKEN, &fields, &right_proof(world, TOKEN, &Client::new(0)));
    ask.ip = ip.into();
    ask.job_of(&OAUTH[3])
}

/// What the app may do after a refresh from this address, and how many questions that took. `failure`: of whatever is asked at such a place.
fn refresh_from(world: &World, ip: &str, token: &mut String, failure: Option<(&str, Failure)>) -> (String, usize) {
    let walk = walk_job(world, &mut refresh_of(world, ip, token), |_, stop| match (stop, failure) {
        (Stop::Fetch(question), Some((place, failure))) if question.url.contains(place) => Act::Answer(Err(failure)),
        _ => Act::Go,
    });
    let reply = walk.reply.ok();
    *token = reply.at("refresh_token");
    (reply.at("scope"), walk.stops.len())
}

/// That a refresh gets no answer in its short time says nothing to whoever has more. But if there is no such name, that is so for everybody.
#[test]
fn a_refresh_that_is_short_of_time() {
    for (place, count, failure, is_known) in [("dns", 1, Failure::Other, false), ("h1.zz", 3, Failure::Other, false), ("dns", 1, Failure::NoSuchName, true), ("h1.zz", 3, Failure::Unreachable, true)] {
        let world = world();
        let mut token = let_in_before(&world);
        let mut refresh = || refresh_from(&world, "203.0.113.5", &mut token, Some((place, failure)));
        assert_eq!(refresh(), (OLD.into(), count), "{place}, {failure:?}");
        // Whoever comes for the next refresh doesn't have to wait for that again.
        assert_eq!(refresh(), (OLD.into(), 0), "{place}, {failure:?}");
        let pushed = push_for(&world, &format!("atproto include:{}", name(1)));
        assert_eq!((pushed.status, refresh()), if is_known { (400, (OLD.into(), 0)) } else { (201, (NEW.into(), 0)) }, "{place}, {failure:?}: {}", pushed.text());
    }
}

/// Two that find out nothing and aren't in the way of the next one, which hears what has changed. One asks and doesn't wait for the answers, and the other is from an address that may ask for
/// nothing more.
#[test]
fn a_refresh_that_finds_out_nothing() {
    let world = world();
    let mut token = let_in_before(&world);
    let mut asks = 0;
    let gone = walk_job(&world, &mut refresh_of(&world, "203.0.113.4", &token), |_, _| {
        asks += 1;
        if asks < 3 { Act::Go } else { Act::Refuse }
    });
    assert_eq!((gone.reply.status, asks), (503, 3));
    for number in 0..20 {
        assert_eq!(push_from(&world, &body(&format!("https://x{number}.zz/c.json")), "203.0.113.6").status, 400);
    }
    assert_eq!(refresh_from(&world, "203.0.113.6", &mut token, None), (OLD.into(), 0));
    // The document of whoever has the set is there from the first of them.
    assert_eq!(refresh_from(&world, "203.0.113.5", &mut token, None), (NEW.into(), 2));
}

/// Somebody looks for the set right now. Whoever begins waits for that, and a refresh goes on with what it had.
#[test]
fn a_refresh_waits_for_nobody() {
    let mut world = world();
    let first = begin(&world);
    // As long as there is an old one nobody waits. After a start there is none.
    world.restart(|_| {});
    publish_app(&world, &format!("include:{FULL}"));
    publish_set(&world, FULL, &REPO.replace("create", "delete"));
    push_for(&world, "atproto").ok_as(201);
    questions(&world);
    let mut scopes = Vec::new();
    let mut token = first.at("refresh_token");
    let walk = walk_job(&world, &mut job_for(&world, &format!("atproto include:{FULL}")), |_, _| {
        let count = asked(&world).len();
        let answer = refresh_as(&world, APP, &token).ok();
        token = answer.at("refresh_token");
        scopes.push(answer.at("scope"));
        assert_eq!(asked(&world).len(), count);
        Act::Go
    });
    assert_eq!((walk.reply.status, scopes), (201, vec![first.at("scope"); 3]));
    assert_eq!(refresh_as(&world, APP, &token).ok().at("scope"), "repo:com.example.note?action=delete atproto");
}

/// Two that each wait for the other's set would wait for ever. So whoever goes on with the next set keeps nobody waiting for the last one.
#[test]
fn nobody_waits_for_who_waits() {
    let world = world();
    let scope = |numbers: &[usize]| numbers.iter().fold("atproto".to_string(), |scope, number| format!("{scope} include:{}", name(*number)));
    publish_app(&world, &scope(&[0, 1]).replace("atproto ", ""));
    (0..2).for_each(|number| publish_of(&world, number, ""));
    age(&world, 2 * DAY);
    push_for(&world, &scope(&[0])).ok_as(201);
    age(&world, 0);
    push_for(&world, "atproto").ok_as(201);
    // This address may ask for nothing more, and goes by the old one.
    for number in 0..20 {
        push_from(&world, &body(&format!("https://b{number}.zz/x.json")), "192.0.2.7");
    }
    let start = |numbers: &[usize], ip: &str| {
        let mut ask = right(&world, &asks_for(&scope(numbers)));
        ask.ip = ip.into();
        let mut job = ask.job_of(&OAUTH[0]);
        let step = job.run(&world.server, Reads::Wait);
        (job, step)
    };
    let (first, step) = start(&[1], "192.0.2.8");
    assert!(matches!(step, Step::Fetch(question) if question.url.contains("example1.com")));
    let (_second, step) = start(&[0, 1], "192.0.2.7");
    assert!(matches!(step, Step::Join(name) if name.contains("example1.")));
    let (_third, step) = start(&[0], "192.0.2.9");
    assert!(matches!(step, Step::Fetch(question) if question.url.contains("example0.com")));
    // The first one ends without an answer, and somebody else may begin.
    drop(first);
    assert!(matches!(start(&[1], "192.0.2.8").1, Step::Fetch(_)));
}

/// The code is for what the person saw, whatever the set says when the app comes for it.
#[test]
fn a_set_that_changes_after_the_consent() {
    let world = world();
    age(&world, 2 * DAY);
    let verifier = new_verifier();
    let uri = request_uri(&world, APP, &format!("atproto include:{FULL}"), &verifier);
    let code = code_in(&allow_as(&world, APP, &uri, "alice.pds.test", "alice-pass"));
    publish_set(&world, FULL, &REPO.replace("create", "delete"));
    let login = super::tokens::Login { client: APP.into(), code, verifier };
    assert_eq!(exchange(&world, &login).ok().at("scope"), "repo:com.example.note?action=create atproto");
}
