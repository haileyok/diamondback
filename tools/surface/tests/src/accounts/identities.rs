//! What the operator has changed in the DIDs of accounts here: another address of the server, another rotation key, other keys of the accounts. The directory is that of `steps.rs`, which looks at each
//! operation as the real one does. `tools/surface/dids.py` does the same with the real one's code and the whole program.

use super::directory::{go, next, operations, texts};
use super::service::key;
use super::sessions::{account, number_of};
use super::status::{DOWN, order};
use super::steps::{Act, Stranger, answer, change, cid_of, fetched, put, row, rows, signed_anew, text, walk};
use crate::sync::Car;
use crate::world::{Ask, Reply, World, now_ms};
use cbor::Value;
use curve::{Curve, PublicKey, SecretKey};
use json::Json;
use server::{Config, Failure, Fetched, Finding, Names, NextKeys, NextRound, Question, Round, Sending, finish_sent, go_round, note_name};
use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use store::{Reads, Ticket};

const HOUR: u64 = 60 * 60 * 1000;
const MINUTE: u64 = 60 * 1000;

/// Another name than the one that `World` has.
fn moved(config: &mut Config) {
    config.hostname = "new.test".into();
    config.did = "did:web:new.test".into();
    config.url = "https://new.test".into();
    config.handle_domains = vec![".new.test".into()];
    config.hostnames_before = vec!["pds.test".into()];
}

/// The process ends, and another begins on the same data, with the same world around it.
fn restart(world: &mut World, change: impl FnOnce(&mut Config)) {
    let net = std::mem::take(&mut *world.net.lock().unwrap());
    world.restart(change);
    *world.net.lock().unwrap() = net;
}

fn operator(path: &str, body: &str) -> Ask {
    Ask::post(path, body).admin()
}

/// What the operator hears of one account.
#[track_caller]
fn one(world: &World, did: &str, more: &str) -> Reply {
    ask_operator(world, &operator("/operator/identity", &format!(r#"{{"did":"{did}"{more}}}"#)))
}

fn route(ask: &Ask) -> &'static server::Route {
    let verb = if ask.body.is_some() { server::Verb::Post } else { server::Verb::Get };
    server::OPERATOR.iter().find(|route| route.nsid == ask.nsid && route.verb == verb).unwrap()
}

fn ask_operator(world: &World, ask: &Ask) -> Reply {
    super::steps::walk_job(world, &mut ask.job_of(route(ask)), |_, _| Act::Go).reply
}

/// The state of the last round, and what it has found, by the first part of the handle.
fn state(world: &World) -> Reply {
    ask_operator(world, &Ask::get("/operator/identities", "").admin()).ok()
}

fn found(world: &World) -> Vec<(String, String)> {
    let state = state(world);
    let mut found = Vec::new();
    while state.has(&format!("found/{}", found.len())) {
        let at = format!("found/{}", found.len());
        found.push((state.at(&format!("{at}/handle")).split('.').next().unwrap().to_string(), state.at(&format!("{at}/is"))));
    }
    found.sort();
    found
}

fn pairs(all: &[(&str, &str)]) -> Vec<(String, String)> {
    all.iter().map(|(name, is)| (name.to_string(), is.to_string())).collect()
}

/// Goes on with a round until it has nothing to do any more, or waits for so long that `patience` is over. Gives the pauses that it made. `ask` answers its questions.
fn run<A: Fn(Question) -> Result<Fetched, Failure>>(world: &World, patience: u64, ask: &A) -> Vec<u64> {
    let (mut pauses, mut now) = (Vec::new(), now_ms());
    for _ in 0..10_000 {
        match go_round(&world.server, now, ask, &|_: Ticket| ()) {
            NextRound::Now => {}
            NextRound::In(pause) => {
                pauses.push(pause);
                if pause > patience {
                    return pauses;
                }
                now += pause;
            }
            NextRound::Never => return pauses,
        }
    }
    panic!("a round never ended");
}

fn begin(world: &World, body: &str) {
    ask_operator(world, &operator("/operator/identities", body)).ok();
}

/// A whole round. Gives what was sent to the directory.
fn round(world: &World, body: &str) -> Vec<String> {
    let sent = RefCell::new(Vec::new());
    begin(world, body);
    run(world, HOUR, &|question: Question| {
        if question.is_post {
            sent.borrow_mut().push(question.url.strip_prefix("https://plc.test/").unwrap().replace("%3A", ":"));
        }
        answer(world, &question)
    });
    assert_eq!(state(world).at("round/state"), "over");
    sent.into_inner()
}

const LOOK: &str = r#"{"pause":0}"#;
const SEND: &str = r#"{"send":true,"pause":0}"#;

fn last(world: &World, did: &str) -> Json {
    operations(world, did).pop().unwrap()
}

/// Puts another operation into the directory behind our back.
fn put_last(world: &World, did: &str, operation: Json) {
    world.net.lock().unwrap().plc.get_mut(did).unwrap().push(operation);
}

fn handle_of(world: &World, did: &str) -> String {
    let number = world.server.store.account(did).unwrap();
    server::Account::read(&row(world, number, b"a/").unwrap()).unwrap().handle
}

/// The events about one account, each in a line.
fn told(world: &World, did: &str, from: usize) -> Vec<String> {
    let of = |event: &Value, name: &str| if let Some(Value::Text(text)) = event.get(name) { text.clone() } else { String::new() };
    let events = world.events().split_off(from).into_iter().filter(|(_, event)| of(event, "did") == did || of(event, "repo") == did);
    let line = |(kind, event): (String, Value)| match kind.as_str() {
        "#account" => format!("#account {}", if event.get("active").is_some_and(|flag| matches!(flag, Value::Bool(true))) { "active".to_string() } else { of(&event, "status") }),
        "#identity" => format!("#identity {}", of(&event, "handle")),
        _ => kind,
    };
    events.map(line).collect()
}

/// `json` as a JSON object without some of its members, for a comparison.
fn without(operation: &Json, names: &[&str]) -> Vec<(String, Json)> {
    let Json::Object(members) = operation else { panic!("not an object") };
    let mut left: Vec<(String, Json)> = members.iter().filter(|member| !names.contains(&member.0.as_str())).cloned().collect();
    left.sort_by(|one, other| one.0.cmp(&other.0));
    left
}

/// Whether two operations say the same but for these members.
fn is_same_but(one: &Json, other: &Json, names: &[&str]) -> bool {
    without(one, names) == without(other, names)
}

fn rotation(world: &World, did: &str) -> Vec<String> {
    let Some(Json::Array(keys)) = last(world, did).get("rotationKeys").cloned() else { panic!("no keys") };
    keys.iter().map(|key| key.text().unwrap().to_string()).collect()
}

fn secret(number: u8) -> SecretKey {
    SecretKey::from_bytes(Curve::K256, &[number; 32]).unwrap()
}

fn did_key(number: u8) -> String {
    secret(number).public().to_did_key()
}

/// The commit that others get of an account, and whether this key has signed it.
fn is_signed_by(world: &World, did: &str, key: &PublicKey) -> bool {
    let number = world.server.store.account(did).unwrap();
    let view = world.server.store.view(number, Reads::Wait).unwrap();
    let block = view.block(&view.head().unwrap().commit).unwrap().unwrap();
    let Ok(Value::Map(mut members)) = cbor::decode(&block, &cbor::Limits::RECORD) else { panic!("no commit") };
    let at = members.iter().position(|member| member.0 == "sig").unwrap();
    let Value::Bytes(signature) = members.remove(at).1 else { panic!("no signature") };
    let mut unsigned = Vec::new();
    cbor::encode(&Value::Map(members), &mut unsigned);
    key.verify(&hash::sha256(&unsigned), &signature.try_into().unwrap())
}

fn records(world: &World, did: &str) -> usize {
    Car::of(world.ask(&Ask::get("com.atproto.sync.getRepo", &format!("did={did}")))).records().len()
}

fn write(world: &World, made: &Reply) {
    let body = format!(r#"{{"repo":"{}","collection":"com.example.note","record":{{"$type":"com.example.note"}}}}"#, made.at("did"));
    go(world, &Ask::post("com.atproto.repo.createRecord", &body).bearer(&made.at("accessJwt"))).ok();
}

// ---- Another address

/// One of each kind that a round can meet. Everybody was here when the server was called pds.test.
struct Town {
    world: World,
    dids: Vec<(&'static str, String)>,
}

impl Town {
    fn new() -> Town {
        let mut world = World::new();
        let mut dids = Vec::new();
        for name in ["alice", "bob", "carol", "dave", "erin", "frank", "grace", "heidi", "ivan", "judy"] {
            dids.push((name, account(&world, name).at("did")));
        }
        let did = |name: &str| dids.iter().find(|one| one.0 == name).unwrap().1.clone();
        // Bob's handle is a domain of his own.
        world.net.lock().unwrap().pages.insert("http://egress/dns/txt?name=_atproto.bob.example.zz".into(), Ok((200, format!(r#"{{"records":["did={}"]}}"#, did("bob")))));
        go(&world, &super::operator::set_handle(&did("bob"), "bob.example.zz")).ok();
        // Carol has moved to another server, and our key can still change her DID.
        let away = r#"{"atproto_pds":{"type":"AtprotoPersonalDataServer","endpoint":"https://other.zz"}}"#;
        put_last(&world, &did("carol"), next(&world, &did("carol"), &[("services", parsed(away))]));
        // Dave has ended his.
        let end = signed_anew(&parsed(&format!(r#"{{"type":"plc_tombstone","prev":"{}"}}"#, cid_of(&last(&world, &did("dave"))))), &[], &secret(7));
        put_last(&world, &did("dave"), end);
        // Nobody knows of Erin's.
        world.net.lock().unwrap().plc.remove(&did("erin"));
        // Frank has taken our key out of his.
        put_last(&world, &did("frank"), next(&world, &did("frank"), &[("rotationKeys", texts(&[&did_key(9)]))]));
        // Grace has put a signing key of her own into hers, as somebody does who is about to leave without our help.
        let methods = parsed(&format!(r#"{{"atproto":"{}"}}"#, did_key(8)));
        put_last(&world, &did("grace"), next(&world, &did("grace"), &[("verificationMethods", methods)]));
        // Ivan is turned off, and Judy taken down.
        change(&world, &did("ivan"), |account| account.deactivated = Some(5));
        go(&world, &order(&did("judy"), DOWN)).ok();
        restart(&mut world, moved);
        // Somebody new has Heidi's name below the present one.
        let new = Ask::post("com.atproto.server.createAccount", r#"{"handle":"heidi.new.test","email":"other@example.com"}"#);
        go(&world, &new).ok();
        Town { world, dids }
    }

    fn did(&self, name: &str) -> String {
        self.dids.iter().find(|one| one.0 == name).unwrap().1.clone()
    }
}

fn parsed(text: &str) -> Json {
    json::parse(text.as_bytes(), &cbor::Limits::RECORD).unwrap_or_else(|_| panic!("not JSON: {text}"))
}

#[test]
fn a_look_sends_nothing_and_says_what_would_be_done() {
    let town = Town::new();
    let world = &town.world;
    let before = (world.net.lock().unwrap().plc.clone(), world.events().len(), rows(world, 0, "h/"));
    assert_eq!(round(world, LOOK), Vec::<String>::new());
    let expected = [
        ("alice", "would change"), ("bob", "would change"), ("carol", "elsewhere"), ("dave", "ended"), ("erin", "unknown"), ("frank", "locked"), ("grace", "differs"),
        ("heidi", "would change"), ("ivan", "would change"), ("judy", "would change"),
    ];
    assert_eq!(found(world), pairs(&expected));
    let state = state(world);
    assert_eq!((state.at("server"), state.at("before/0"), state.at("round/do"), state.at("round/send")), ("https://new.test".into(), "https://pds.test".into(), "renew".into(), "false".into()));
    // The new Heidi is right.
    assert_eq!([state.at("round/seen"), state.at("round/counts/right"), state.at("round/counts/would change"), state.at("round/counts/elsewhere")], ["11", "1", "5", "1"]);
    assert!(world.net.lock().unwrap().plc == before.0);
    assert_eq!((world.events().len(), rows(world, 0, "h/")), (before.1, before.2));
    assert_eq!((rows(world, 0, "k/i/").len(), world.server.holds.count()), (0, 0));

    // What it says of each, as it does for one alone
    let alice = one(world, &town.did("alice"), "").ok();
    assert_eq!([alice.at("changes/0/what"), alice.at("changes/0/from"), alice.at("changes/0/to")], ["server", "https://pds.test", "https://new.test"]);
    assert_eq!([alice.at("changes/1/what"), alice.at("changes/1/from"), alice.at("changes/1/to")], ["handle", "alice.pds.test", "alice.new.test"]);
    let bob = one(world, &town.did("bob"), "").ok();
    assert!(bob.has("changes/0") && !bob.has("changes/1") && !bob.has("differs"), "{}", bob.text());
    assert_eq!(one(world, &town.did("carol"), "").ok().at("home"), "https://other.zz");
    let grace = one(world, &town.did("grace"), "").ok();
    assert_eq!([grace.at("differs/0/what"), grace.at("differs/0/from")], ["signing key".to_string(), did_key(8)]);
    let heidi = one(world, &town.did("heidi"), "").ok();
    assert_eq!((heidi.at("changes/0/what").as_str(), heidi.has("changes/1")), ("server", false));
    assert_eq!(heidi.at("said"), "heidi.new.test is another account's here, so this one's handle stays as it was");
}

#[test]
fn everybody_who_lives_here_gets_one_operation_that_says_the_new_address() {
    let town = Town::new();
    let world = &town.world;
    let before: Vec<Json> = ["alice", "bob", "heidi", "ivan", "judy"].iter().map(|name| last(world, &town.did(name))).collect();
    let lengths = |world: &World| -> Vec<usize> { town.dids.iter().map(|one| operations(world, &one.1).len()).collect() };
    let (counts, from) = (lengths(world), world.events().len());
    let mut sent = round(world, SEND);
    sent.sort();
    let mut expected: Vec<String> = ["alice", "bob", "heidi", "ivan", "judy"].iter().map(|name| town.did(name)).collect();
    expected.sort();
    assert_eq!(sent, expected);
    let expected = [
        ("alice", "changed"), ("bob", "changed"), ("carol", "elsewhere"), ("dave", "ended"), ("erin", "unknown"), ("frank", "locked"), ("grace", "differs"),
        ("heidi", "changed"), ("ivan", "changed"), ("judy", "changed"),
    ];
    assert_eq!(found(world), pairs(&expected));

    for (at, (name, handle)) in [("alice", "alice.new.test"), ("bob", "bob.example.zz"), ("heidi", "heidi.pds.test"), ("ivan", "ivan.new.test"), ("judy", "judy.new.test")].into_iter().enumerate() {
        let (did, was) = (town.did(name), &before[at]);
        let now = last(world, &did);
        assert_eq!((text(&now, "services/atproto_pds/endpoint").as_str(), text(&now, "alsoKnownAs/0")), ("https://new.test", format!("at://{handle}")), "{name}");
        assert!(is_same_but(&now, was, &["prev", "sig", "services", "alsoKnownAs"]), "{name}");
        assert_eq!(handle_of(world, &did), handle);
        assert_eq!(row(world, 0, format!("h/{handle}").as_bytes()).map(|row| row[4..].to_vec()), Some(did.clone().into_bytes()), "{name}");
        // A relay that knows nobody at this name hears all that it needs.
        let expected = match name {
            "ivan" => vec!["#account deactivated".to_string()],
            "judy" => vec!["#account takendown".to_string()],
            _ => vec!["#account active".to_string(), "#sync".to_string()],
        };
        assert_eq!(told(world, &did, from), [vec![format!("#identity {handle}")], expected].concat(), "{name}");
    }
    for name in ["alice.pds.test", "ivan.pds.test", "judy.pds.test"] {
        assert!(row(world, 0, format!("h/{name}").as_bytes()).is_none(), "{name}");
    }
    for name in ["carol", "dave", "erin", "frank", "grace"] {
        assert_eq!(told(world, &town.did(name), from), Vec::<String>::new(), "{name}");
        assert_eq!(handle_of(world, &town.did(name)), format!("{name}.pds.test"));
    }
    let gained: Vec<usize> = lengths(world).iter().zip(&counts).map(|(now, before)| now - before).collect();
    assert_eq!(gained, [1, 1, 0, 0, 0, 0, 0, 1, 1, 1]);
    assert_eq!((rows(world, 0, "k/i/").len(), world.server.holds.count()), (0, 0));

    // And once more there is nothing to do.
    let from = world.events().len();
    assert_eq!(round(world, SEND), Vec::<String>::new());
    assert_eq!((world.events().len(), state(world).at("round/counts/right").as_str()), (from, "5"));
    // Heidi's name is still the old one, and nothing else is.
    assert_eq!(found(world).iter().filter(|one| one.1 == "differs").map(|one| one.0.as_str()).collect::<Vec<_>>(), ["grace", "heidi"]);
}

/// Only the very address counts, the present one or one from before. Whatever only looks like it may be somebody else's.
#[test]
fn no_other_address_is_taken_for_one_of_ours() {
    let mut world = World::new();
    let did = account(&world, "alice").at("did");
    restart(&mut world, |config| {
        moved(config);
        config.hostnames_before.push("older.test".into());
    });
    for home in [
        "https://notpds.test", "https://sub.pds.test", "http://pds.test", "https://pds.test/", "https://pds.test:8443", "https://pds.test.zz", "https://PDS.test", "https://pds.test@other.zz", "https://other.zz/https://pds.test",
        "https://anew.test", "https://new.test.zz", "http://new.test", "https://new.test/xrpc", "pds.test", "https://", "",
    ] {
        put_last(&world, &did, next(&world, &did, &[("services", parsed(&format!(r#"{{"atproto_pds":{{"type":"AtprotoPersonalDataServer","endpoint":"{home}"}}}}"#)))]));
        let count = operations(&world, &did).len();
        for task in ["renew", "publish", "rekey"] {
            assert_eq!(one(&world, &did, &format!(r#","do":"{task}","send":true"#)).ok().at("is"), "elsewhere", "{home}");
        }
        assert_eq!(operations(&world, &did).len(), count, "{home}");
    }
    for home in ["https://older.test", "https://pds.test"] {
        put_last(&world, &did, next(&world, &did, &[("services", parsed(&format!(r#"{{"atproto_pds":{{"type":"AtprotoPersonalDataServer","endpoint":"{home}"}}}}"#)))]));
        assert_eq!(one(&world, &did, "").ok().at("is"), "would change", "{home}");
    }
}

/// What else a DID says of its names stays, in its order. Only one that would be there twice goes, as the directory takes none twice.
#[test]
fn other_names_of_a_did_stay() {
    for (names, after) in [
        (vec!["at://alice.pds.test", "https://a.zz", "at://second.zz"], vec!["at://alice.new.test", "https://a.zz", "at://second.zz"]),
        (vec!["https://a.zz", "at://alice.pds.test", "at://alice.new.test", "https://b.zz"], vec!["https://a.zz", "at://alice.new.test", "https://b.zz"]),
    ] {
        let mut world = World::new();
        let did = account(&world, "alice").at("did");
        put_last(&world, &did, next(&world, &did, &[("alsoKnownAs", texts(&names))]));
        restart(&mut world, moved);
        assert_eq!(round(&world, SEND), [did.clone()]);
        assert!(last(&world, &did).get("alsoKnownAs") == Some(&texts(&after)), "{after:?}");
    }
}

/// Somebody starts a copy of the data under another name while the server that it is from goes on. What is written in the directory then would take everybody away from that one.
#[test]
fn a_copy_takes_nobody_away_from_a_server_that_is_still_there() {
    const OLD: &str = "https://pds.test/xrpc/com.atproto.server.describeServer";
    const MESSAGE: &str = "A server that calls itself did:web:pds.test still answers at https://pds.test. If these data are a copy of its data, this would take its accounts away from it. End that server first, or say `\"anyway\": true`";
    for (page, answers) in [
        (Ok((200, r#"{"did":"did:web:pds.test","availableUserDomains":[]}"#)), "another server"),
        (Ok((200, r#"{"did":"did:web:new.test"}"#)), "this server"),
        (Ok((200, r#"{"did":"did:web:third.test"}"#)), "something else"),
        (Ok((200, "<html>")), "something else"),
        (Ok((404, r#"{"did":"did:web:pds.test"}"#)), "something else"),
        (Err(Failure::NoSuchName), "nobody"),
        (Err(Failure::Unreachable), "nobody"),
        (Err(Failure::Unsent), "not known"),
        (Err(Failure::Other), "not known"),
    ] {
        for task in ["renew", "publish", "rekey"] {
            let mut world = World::new();
            let did = account(&world, "alice").at("did");
            restart(&mut world, moved);
            let ask = |ask: &Ask| {
                super::steps::walk_job(&world, &mut ask.job_of(route(ask)), |_, stop| match stop {
                    super::steps::Stop::Fetch(question) if question.url == OLD => Act::Answer(match page {
                        Ok((status, body)) => fetched(status, body),
                        Err(failure) => Err(failure),
                    }),
                    _ => Act::Go,
                })
                .reply
            };
            let is_there = answers == "another server";
            let more = |more: &str| format!(r#"{{"do":"{task}"{more}}}"#);
            // One account alone
            let alone = |more: &str| ask(&operator("/operator/identity", &format!(r#"{{"did":"{did}","do":"{task}"{more}}}"#)));
            assert_eq!(alone("").ok().at("is"), "would change");
            if is_there {
                alone(r#","send":true"#).is(409, "ServerStillThere", MESSAGE);
                alone(r#","send":true,"anyway":false"#).is(409, "ServerStillThere", MESSAGE);
            }
            // A round
            let sent = ask(&operator("/operator/identities", &more(r#","send":true"#)));
            if is_there {
                sent.is(409, "ServerStillThere", MESSAGE);
                assert!(row(&world, 0, b"k/a").is_none());
            } else {
                assert_eq!(sent.ok().at("addressesBefore/0/answers"), answers);
                put(&world, 0, vec![(b"k/a".to_vec(), None)]);
            }
            let look = ask(&operator("/operator/identities", &more(""))).ok();
            assert_eq!([look.at("addressesBefore/0/address"), look.at("addressesBefore/0/answers")], ["https://pds.test", answers]);
            assert_eq!(operations(&world, &did).len(), 1);
            put(&world, 0, vec![(b"k/a".to_vec(), None)]);
            // The operator knows better.
            if is_there {
                ask(&operator("/operator/identities", &more(r#","send":true,"anyway":true"#))).ok();
            }
            assert_eq!(alone(r#","send":true,"anyway":true"#).ok().at("is"), "changed");
            assert_eq!(text(&last(&world, &did), "services/atproto_pds/endpoint"), "https://new.test");
        }
    }
    // Whatever else is done at an account asks nobody at the old address.
    let mut world = World::new();
    let did = account(&world, "alice").at("did");
    restart(&mut world, |config| config.hostnames_before = vec!["old.test".into()]);
    let ask = operator("/operator/identity", &format!(r#"{{"did":"{did}","do":"rekey","send":true}}"#));
    let walked = super::steps::walk_job(&world, &mut ask.job_of(route(&ask)), |_, _| Act::Go);
    assert_eq!((walked.reply.at("is").as_str(), walked.names().iter().all(|name| name.ends_with(" plc.test"))), ("changed", true));
}

/// A directory that doesn't look at `If-Match` could take an operation that undoes a later one. It is known by its answers, and nothing is sent there without the operator's word.
#[test]
fn a_directory_that_may_not_look_at_if_match() {
    const MESSAGE: &str = "The PLC directory's answer has no ETag that names the last operation of this DID, so it may not look at If-Match either. Then an operation of ours could undo another one that it hasn't told us of. \
        Nothing was sent. If you know better, say `\"anyway\": true`";
    for (tag, is_fine) in [("\"CID\"", true), ("W/\"CID\"", true), ("", false), ("CID", false), ("\"\"", false), ("W/\"2c9-oHq0Kz\"", false), ("\"CIDx\"", false), ("\"other\"", false)] {
        let mut world = World::new();
        let dids: Vec<String> = ["alice", "bob"].iter().map(|name| account(&world, name).at("did")).collect();
        restart(&mut world, moved);
        let other = cid_of(&last(&world, &dids[1]));
        let ask = |question: Question| {
            let mut answer = answer(&world, &question);
            if let (Ok(answer), true) = (&mut answer, question.url.ends_with("/log/last")) {
                answer.etag = tag.replace("CID", answer.etag.trim_matches('"')).replace("other", &other);
            }
            answer
        };
        let alone = |more: &str| {
            let one = operator("/operator/identity", &format!(r#"{{"did":"{}"{more}}}"#, dids[0]));
            super::steps::walk_job(&world, &mut one.job_of(route(&one)), |_, stop| if let super::steps::Stop::Fetch(question) = stop { Act::Answer(ask(question.clone())) } else { Act::Go }).reply
        };
        let sent = || dids.iter().map(|did| operations(&world, did).len()).collect::<Vec<_>>();
        // Whoever only looks needs none.
        assert_eq!(alone("").ok().at("is"), "would change", "{tag}");
        begin(&world, SEND);
        run(&world, HOUR, &ask);
        if is_fine {
            assert_eq!((state(&world).at("round/state").as_str(), sent()), ("over", vec![2, 2]), "{tag}");
            continue;
        }
        assert_eq!([state(&world).at("round/state"), state(&world).at("round/why"), state(&world).at("round/seen")], ["stands", MESSAGE, "0"], "{tag}");
        alone(r#","send":true"#).is(409, "DirectoryWithoutIfMatch", MESSAGE);
        assert_eq!((sent(), rows(&world, 0, "k/i/").len()), (vec![1, 1], 0), "{tag}");
        // It stands again if somebody only has it go on. And in the next process it has the operator's word still.
        ask_operator(&world, &operator("/operator/identities/go-on", "{}")).ok();
        run(&world, HOUR, &ask);
        assert_eq!((state(&world).at("round/state").as_str(), sent()), ("stands", vec![1, 1]), "{tag}");
        assert_eq!(alone(r#","send":true,"anyway":true"#).ok().at("is"), "changed");
        ask_operator(&world, &operator("/operator/identities", r#"{"send":true,"anyway":true}"#)).ok();
        run(&world, HOUR, &ask);
        assert_eq!((state(&world).at("round/state").as_str(), sent()), ("over", vec![2, 2]), "{tag}");
    }
}

/// How long a round takes at most, for whoever waits for it.
#[test]
fn how_long_a_round_takes() {
    for (an_hour, more, minutes) in [
        (None, r#","pause":0"#, "1"), (None, r#","pause":60000"#, "4"), (Some(20), r#","pause":0"#, "1"), (Some(1), r#","pause":0"#, "120"), (Some(2), r#","pause":0"#, "60"), (Some(3), r#","pause":60000"#, "4"),
        // A look sends nothing.
        (Some(1), r#","pause":0,"send":false"#, "1"),
    ] {
        let mut world = World::new();
        for name in ["alice", "bob", "carol"] {
            account(&world, name);
        }
        restart(&mut world, |config| {
            moved(config);
            config.plc_operations_an_hour = an_hour;
        });
        let body = format!(r#"{{"send":true{more}}}"#).replace(r#""send":true,"pause":0,"send":false"#, r#""pause":0"#);
        let begun = ask_operator(&world, &operator("/operator/identities", &body)).ok();
        assert_eq!([begun.at("round/accounts"), begun.at("round/seen"), begun.at("round/minutesLeft")], ["3", "0", minutes], "{an_hour:?} {body}");
        run(&world, 25 * HOUR, &|question: Question| answer(&world, &question));
        let over = state(&world);
        assert!(over.at("round/seen") == "3" && !over.text().contains("minutesLeft"));
    }
}

/// The directory is others' too. So there is a pause after each account, as long as the operator says.
#[test]
fn a_round_takes_its_time() {
    for (said, pause) in [("", 500), (r#","pause":0"#, 0), (r#","pause":60000"#, 60_000)] {
        let mut world = World::new();
        for name in ["alice", "bob", "carol"] {
            account(&world, name);
        }
        restart(&mut world, moved);
        begin(&world, &format!(r#"{{"send":true{said}}}"#));
        assert_eq!(run(&world, HOUR, &|question: Question| answer(&world, &question)), [pause; 3], "{said}");
        assert_eq!(found(&world).len(), 3);
    }
}

/// One by one, as the operator can do it too. What it writes is compared with what it has read, which no round's is (`expected.rs`).
#[test]
fn one_account_alone() {
    let town = Town::new();
    let world = &town.world;
    for (name, is) in [
        ("alice", "changed"), ("bob", "changed"), ("carol", "elsewhere"), ("dave", "ended"), ("erin", "unknown"), ("frank", "locked"), ("grace", "differs"),
        ("heidi", "changed"), ("ivan", "changed"), ("judy", "changed"),
    ] {
        assert_eq!(one(world, &town.did(name), r#","send":true"#).ok().at("is"), is, "{name}");
        // Again it is right, but for those whom it wasn't for.
        let again = one(world, &town.did(name), r#","send":true"#).ok().at("is");
        assert_eq!(again, if name == "heidi" { "differs" } else if is == "changed" { "right" } else { is }, "{name}");
    }
    assert_eq!((handle_of(world, &town.did("alice")).as_str(), rows(world, 0, "k/r/").len()), ("alice.new.test", 0));
}

/// A token that somebody got while the server had its old name, at the server with the new one.
#[test]
fn sessions_go_on_under_another_name() {
    let mut world = World::new();
    let made = account(&world, "alice");
    let (did, token) = (made.at("did"), made.at("accessJwt"));
    restart(&mut world, moved);
    let session = Ask::get("com.atproto.server.getSession", "").bearer(&token);
    assert_eq!(world.ask(&session).ok().at("did"), did);
    let renewed = world.ask(&Ask::poke("com.atproto.server.refreshSession").bearer(&made.at("refreshJwt"))).ok();
    assert_eq!(world.ask(&Ask::get("com.atproto.server.getSession", "").bearer(&renewed.at("accessJwt"))).ok().at("did"), did);
    // Not if nobody has said that this was our name
    restart(&mut world, |config| {
        moved(config);
        config.hostnames_before = Vec::new();
    });
    world.ask(&session).is(400, "InvalidToken", "Token could not be verified");
    world.ask(&Ask::get("com.atproto.server.getSession", "").bearer(&renewed.at("accessJwt"))).ok();
}

/// While the old name still leads here, whoever asks there for a handle below it hears whose it is.
#[test]
fn handles_below_the_old_name() {
    let asks = |site: &crate::requests::Site, host: &'static str| site.answer(&crate::requests::Sent::get("/.well-known/atproto-did").header("Host", host));
    let mut made = Vec::new();
    for is_done in [false, true] {
        let mut world = World::new();
        let did = account(&world, "alice").at("did");
        restart(&mut world, moved);
        // Before there is a whole server, which would go on with the round itself.
        if is_done {
            round(&world, SEND);
        }
        let site = crate::requests::Site::of(world);
        let (old, new) = (asks(&site, "alice.pds.test"), asks(&site, "alice.new.test"));
        let (here, gone) = if is_done { (new, old) } else { (old, new) };
        assert_eq!((here.text(), gone.status), (did, 404), "{is_done}");
        made.push(site);
    }
    let site = made.remove(0);
    // Nobody gets a new one there.
    let new = Ask::post("com.atproto.server.createAccount", r#"{"handle":"bob.pds.test","email":"bob@example.com"}"#);
    go(&site.world, &new).is(400, "UnsupportedDomain", "Not a supported handle domain");
}

// ---- What can go wrong

/// The process ends wherever it is, and the next one goes on. Whatever happens, each DID gets one operation, our rows say what it says, and others have heard of it.
#[test]
fn a_round_that_is_killed_goes_on() {
    struct Killed;
    let mut was_killed = 0;
    for at in 0..40 {
        for after_it_has_come in [false, true] {
            let mut world = World::new();
            let dids: Vec<String> = ["alice", "bob", "carol"].iter().map(|name| account(&world, name).at("did")).collect();
            restart(&mut world, moved);
            let from = world.events().len();
            begin(&world, SEND);
            let count = Cell::new(0);
            let kill = |question: Question| {
                count.set(count.get() + 1);
                if count.get() == at + 1 && !after_it_has_come {
                    std::panic::panic_any(Killed);
                }
                let answer = answer(&world, &question);
                if count.get() == at + 1 {
                    std::panic::panic_any(Killed);
                }
                answer
            };
            // As the program does it at each start and from then on
            let ended = catch_unwind(AssertUnwindSafe(|| run(&world, HOUR, &kill)));
            was_killed += usize::from(ended.is_err());
            assert!(ended.is_ok() || at < 6);
            restart(&mut world, moved);
            let ask = |question: Question| answer(&world, &question);
            finish_sent(&world.server, now_ms(), true, &ask, &|_: Ticket| ());
            run(&world, HOUR, &ask);
            let what = format!("killed at question {at}, {after_it_has_come}");
            assert_eq!((state(&world).at("round/state"), state(&world).at("round/seen")), ("over".into(), "3".into()), "{what}");
            for (did, name) in dids.iter().zip(["alice", "bob", "carol"]) {
                assert_eq!(operations(&world, did).len(), 2, "{what}: {name}");
                assert_eq!(text(&last(&world, did), "alsoKnownAs/0"), format!("at://{name}.new.test"), "{what}");
                assert_eq!(handle_of(&world, did), format!("{name}.new.test"), "{what}");
                let told = told(&world, did, from);
                assert_eq!(told[..3], [format!("#identity {name}.new.test"), "#account active".into(), "#sync".into()], "{what}");
            }
            assert!(rows(&world, 0, "k/i/").is_empty(), "{what}");
        }
    }
    // Two questions for each account, before and after each
    assert_eq!(was_killed, 12);
}

#[test]
fn a_directory_that_is_away_is_asked_ever_less_often() {
    for (failure, words) in [
        (Err(Failure::Unreachable), "The PLC directory can't be reached, or the egress proxy lets nothing more out to it for now"),
        (fetched(429, "{}"), "The PLC directory answered 429"),
        (fetched(503, "oh"), "The PLC directory answered 503"),
        (fetched(403, "<html>"), "The PLC directory answered 403"),
    ] {
        for when in ["it is asked", "it gets an operation"] {
            let mut world = World::new();
            let dids: Vec<String> = ["alice", "bob"].iter().map(|name| account(&world, name).at("did")).collect();
            restart(&mut world, moved);
            begin(&world, SEND);
            let is_away = Cell::new(true);
            let ask = |question: Question| if is_away.get() && question.is_post == (when == "it gets an operation") { failure.clone() } else { answer(&world, &question) };
            let pauses = run(&world, 0, &ask);
            assert_eq!(pauses, [MINUTE], "{words}");
            let state = state(&world);
            assert_eq!([state.at("round/state"), state.at("round/why"), state.at("round/seen")], ["waits", words, "0"]);
            // 1 minute, 2, 4, up to an hour. Nobody else's DID is asked for meanwhile.
            for minutes in [2, 4, 8, 16, 32, 60, 60] {
                let due = Round::read(&row(&world, 0, b"k/a").unwrap()).unwrap().next;
                assert_eq!(go_round(&world.server, due - 5000, &|_: Question| panic!("it is asked too soon"), &|_: Ticket| ()), NextRound::In(5000));
                let next = go_round(&world.server, due, &ask, &|_: Ticket| ());
                assert!(matches!(next, NextRound::In(pause) if pause.abs_diff(minutes * MINUTE) < 5000), "{next:?}, {minutes}");
            }
            // Once it is there again all goes on.
            is_away.set(false);
            let mut round = Round::read(&row(&world, 0, b"k/a").unwrap()).unwrap();
            round.next = 1;
            put(&world, 0, vec![(b"k/a".to_vec(), Some(round.write()))]);
            run(&world, HOUR, &ask);
            assert_eq!((super::identities::state(&world).at("round/state"), dids.iter().map(|did| operations(&world, did).len()).sum::<usize>()), ("over".into(), 4), "{words}");
        }
    }
}

/// One DID that the directory won't have changed for now keeps nobody else waiting, and gets its turn later. One whose operation it refuses for good is listed.
#[test]
fn one_that_the_directory_refuses_does_not_keep_the_others() {
    let mut world = World::new();
    let dids: Vec<String> = ["alice", "bob", "carol", "dave"].iter().map(|name| account(&world, name).at("did")).collect();
    restart(&mut world, moved);
    let often = Cell::new(2);
    let ask = |question: Question| {
        let is_about = |at: usize| question.is_post && question.url.replace("%3A", ":").ends_with(&dids[at]);
        if is_about(0) && often.get() > 0 {
            often.set(often.get() - 1);
            return fetched(400, r#"{"message":"To many operations within last hour (max 10)"}"#);
        }
        if is_about(1) {
            return fetched(400, r#"{"message":"Not a valid operation: x"}"#);
        }
        answer(&world, &question)
    };
    begin(&world, SEND);
    let pauses = run(&world, 0, &ask);
    assert!(pauses.last().unwrap().abs_diff(HOUR) < 10_000, "{pauses:?}");
    assert_eq!(found(&world), pairs(&[("alice", "too often"), ("bob", "refused"), ("carol", "changed"), ("dave", "changed")]));
    assert!(state(&world).has("found/0/again"));
    let state = state(&world);
    assert_eq!([state.at("round/state"), state.at("round/seen"), state.at("round/counts/refused")], ["runs", "4", "1"]);
    // Nothing is left of what was noted before they were refused.
    assert!(rows(&world, 0, "k/i/").is_empty());
    // An hour later the first is tried again, and an hour after that.
    for is in ["too often", "changed"] {
        for (key, value) in rows(&world, 0, "k/r/") {
            let mut finding = Finding::read(&value).unwrap();
            finding.next = finding.next.min(1);
            put(&world, 0, vec![(key.into_bytes(), Some(finding.write()))]);
        }
        run(&world, 0, &ask);
        assert_eq!(found(&world)[0].1, is);
    }
    let state = super::identities::state(&world);
    assert_eq!([state.at("round/state"), state.at("round/seen"), state.at("round/counts/changed")], ["over", "4", "3"]);
    assert_eq!(dids.iter().map(|did| operations(&world, did).len()).collect::<Vec<_>>(), [2, 1, 2, 2]);
}

/// Somebody else's operation gets there between our look and ours. Then ours is worth nothing, and whatever theirs says decides what comes next.
#[test]
fn somebody_is_faster_at_the_directory() {
    let away = r#"{"atproto_pds":{"type":"AtprotoPersonalDataServer","endpoint":"https://other.zz"}}"#;
    for (theirs, is, count) in [
        (("alsoKnownAs", texts(&["at://alice.pds.test", "https://alice.zz"])), "changed", 3),
        (("services", parsed(away)), "elsewhere", 2),
    ] {
        for refusal in [None, Some(409), Some(412)] {
            let mut world = World::new();
            let did = account(&world, "alice").at("did");
            restart(&mut world, moved);
            let operation = next(&world, &did, &[theirs.clone()]);
            let is_first = Cell::new(true);
            let ask = |question: Question| {
                if question.is_post && is_first.replace(false) {
                    put_last(&world, &did, operation.clone());
                    if let Some(status) = refusal {
                        return fetched(status, r#"{"message":"If-Match does not match the most recent operation"}"#);
                    }
                    // The stand-in for the directory wants the header to be right.
                    return fetched(400, r#"{"message":"Operations not correctly ordered"}"#);
                }
                answer(&world, &question)
            };
            begin(&world, SEND);
            let pauses = run(&world, MINUTE, &ask);
            assert!(pauses.iter().any(|pause| *pause > 0 && *pause <= 5500), "{pauses:?}");
            assert_eq!((found(&world), operations(&world, &did).len()), (pairs(&[("alice", is)]), count), "{refusal:?}");
            assert!(rows(&world, 0, "k/i/").is_empty());
        }
    }
}

/// An answer that is lost: the directory has it, or not.
#[test]
fn an_answer_that_is_lost() {
    for has_it in [true, false] {
        let mut world = World::new();
        let did = account(&world, "alice").at("did");
        restart(&mut world, moved);
        let is_first = Cell::new(true);
        let ask = |question: Question| {
            if question.is_post && is_first.replace(false) {
                if has_it {
                    assert!(answer(&world, &question).is_ok());
                }
                return Err(Failure::Other);
            }
            answer(&world, &question)
        };
        begin(&world, SEND);
        let pauses = run(&world, HOUR, &ask);
        assert_eq!(pauses.contains(&MINUTE), !has_it, "{pauses:?}");
        assert_eq!((found(&world), operations(&world, &did).len(), handle_of(&world, &did).as_str()), (pairs(&[("alice", "changed")]), 2, "alice.new.test"));
    }
}

/// A round is the operator's: they stop it, and have it go on. One that sends keys doesn't go on by itself in another process, as nobody can say whether these data are a copy.
#[test]
fn a_round_that_is_stopped() {
    let mut world = World::new();
    let names = ["alice", "bob", "carol"];
    let dids: Vec<String> = names.iter().map(|name| account(&world, name).at("did")).collect();
    let call = |world: &World, path: &str| ask_operator(world, &operator(path, "{}"));
    call(&world, "/operator/identities/stop").is(409, "NoRound", "No round is under way");
    call(&world, "/operator/identities/go-on").is(409, "NoRound", "No round is under way");
    begin(&world, r#"{"do":"rekey","send":true,"pause":0}"#);
    ask_operator(&world, &operator("/operator/identities", LOOK)).is(409, "RoundUnderWay", "Another round is under way. POST /operator/identities/stop ends it");
    let ask = |question: Question| answer(&world, &question);
    while Round::read(&row(&world, 0, b"k/a").unwrap()).unwrap().seen == 0 {
        go_round(&world.server, now_ms(), &ask, &|_: Ticket| ());
    }
    call(&world, "/operator/identities/stop").ok();
    let nobody = |_: Question| -> Result<Fetched, Failure> { panic!("somebody is asked") };
    assert_eq!(go_round(&world.server, now_ms(), &nobody, &|_: Ticket| ()), NextRound::Never);
    assert_eq!([state(&world).at("round/state"), state(&world).at("round/why")], ["stands", "the operator has stopped it"]);
    call(&world, "/operator/identities/go-on").ok();
    while Round::read(&row(&world, 0, b"k/a").unwrap()).unwrap().seen == 1 {
        go_round(&world.server, now_ms(), &ask, &|_: Ticket| ());
    }
    restart(&mut world, |_| ());
    assert_eq!(run(&world, HOUR, &nobody), Vec::<u64>::new());
    assert_eq!([state(&world).at("round/state"), state(&world).at("round/why"), state(&world).at("round/seen")], ["stands", "the server was started again", "2"]);
    call(&world, "/operator/identities/go-on").ok();
    run(&world, HOUR, &|question: Question| answer(&world, &question));
    assert_eq!(found(&world), pairs(&[("alice", "changed"), ("bob", "changed"), ("carol", "changed")]));
    assert_eq!(dids.iter().map(|did| operations(&world, did).len()).collect::<Vec<_>>(), [2, 2, 2]);

    // One for another address goes on, but only under the name that it was for.
    restart(&mut world, moved);
    begin(&world, SEND);
    restart(&mut world, |config| {
        moved(config);
        config.hostname = "third.test".into();
        config.url = "https://third.test".into();
    });
    assert_eq!(run(&world, HOUR, &nobody), Vec::<u64>::new());
    assert_eq!(state(&world).at("round/state"), "stands");
    // Nor where nothing may be written
    restart(&mut world, |config| {
        moved(config);
        config.plc_writes = false;
    });
    call(&world, "/operator/identities/go-on").is(400, "InvalidRequest", "This server changes no DIDs in the PLC directory (DIAMONDBACK_PLC_WRITES)");
}

/// The operator stops a round while it is at an account. That one is brought to its end, and none comes after it.
#[test]
fn a_round_that_is_stopped_in_the_middle_of_an_account() {
    let mut world = World::new();
    let dids: Vec<String> = ["alice", "bob"].iter().map(|name| account(&world, name).at("did")).collect();
    restart(&mut world, moved);
    begin(&world, SEND);
    let ask = |question: Question| {
        if question.is_post {
            ask_operator(&world, &operator("/operator/identities/stop", "{}")).ok();
        }
        answer(&world, &question)
    };
    let sent = || dids.iter().map(|did| operations(&world, did).len()).collect::<Vec<_>>();
    assert_eq!((run(&world, HOUR, &ask), state(&world).at("round/state").as_str(), sent()), (vec![], "stands", vec![2, 1]));
    ask_operator(&world, &operator("/operator/identities/go-on", "{}")).ok();
    run(&world, HOUR, &|question: Question| answer(&world, &question));
    assert_eq!((found(&world), sent()), (pairs(&[("alice", "changed"), ("bob", "changed")]), vec![2, 2]));
    assert_eq!(state(&world).at("round/seen"), "2");
}

/// Without the operator's word for it nothing is sent, and a look needs no such word.
#[test]
fn a_server_that_may_not_write_there_only_looks() {
    let mut world = World::new();
    let did = account(&world, "alice").at("did");
    restart(&mut world, |config| {
        moved(config);
        config.plc_writes = false;
    });
    ask_operator(&world, &operator("/operator/identities", SEND)).is(400, "InvalidRequest", "This server changes no DIDs in the PLC directory (DIAMONDBACK_PLC_WRITES). Without `send` it only looks");
    one(&world, &did, r#","send":true"#).is(400, "InvalidRequest", "This server changes no DIDs in the PLC directory");
    assert_eq!(round(&world, LOOK), Vec::<String>::new());
    assert_eq!(found(&world), pairs(&[("alice", "would change")]));
    let key = go(&world, &Ask::post("com.atproto.server.reserveSigningKey", &format!(r#"{{"did":"{did}"}}"#))).ok().at("signingKey");
    set_key(&world, &did, &key).is(400, "InvalidRequest", "This server changes no DIDs in the PLC directory");
    assert_eq!(operations(&world, &did).len(), 1);
}

#[test]
fn what_the_operator_may_say() {
    let world = World::new();
    let did = account(&world, "alice").at("did");
    let say = |path: &str, body: &str| ask_operator(&world, &operator(path, body));
    for (path, body, words) in [
        ("/operator/identities", r#"{"realy":true}"#, r#""realy" isn't one of these: do, send, pause, anyway"#),
        ("/operator/identities", r#"{"do":"end"}"#, "`do` has to be renew, publish or rekey"),
        ("/operator/identities", r#"{"do":"finish"}"#, "`do` has to be renew, publish or rekey"),
        ("/operator/identities", r#"{"do":1}"#, "`do` has to be renew, publish or rekey"),
        ("/operator/identities", r#"{"send":"true"}"#, "`send` has to be true or false"),
        ("/operator/identities", r#"{"pause":-1}"#, "`pause` has to be a number of milliseconds, 60000 at most"),
        ("/operator/identities", r#"{"pause":60001}"#, "`pause` has to be a number of milliseconds, 60000 at most"),
        ("/operator/identities/stop", r#"{"now":true}"#, r#"There is nothing to say here, and "now" was said"#),
        ("/operator/identities", r#"{"anyway":"yes"}"#, "`anyway` has to be true or false"),
        ("/operator/identity", "{}", "`did` has to be there"),
        ("/operator/identity", r#"{"did":"x","sent":true}"#, r#""sent" isn't one of these: did, do, send, recoveryKey, anyway"#),
    ] {
        say(path, body).is(400, "InvalidRequest", words);
    }
    one(&world, "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa", "").is(400, "AccountNotFound", "Account not found");
    // By its handle too
    assert_eq!(one(&world, "alice.pds.test", "").ok().at("did"), did);
    for (query, words) in [("is=x&more=1", r#""more" isn't one of these: is, cursor, limit"#), ("limit=0", "`limit` has to be from 1 to 500"), ("limit=501", "`limit` has to be from 1 to 500"), ("cursor=x", "Malformed cursor")] {
        ask_operator(&world, &Ask::get("/operator/identities", query).admin()).is(400, "InvalidRequest", words);
    }
    assert!(row(&world, 0, b"k/a").is_none() && operations(&world, &did).len() == 1);
}

#[test]
fn what_a_round_has_found_comes_in_pages() {
    let mut world = World::new();
    for number in 0..7 {
        account(&world, &format!("user{number}"));
    }
    restart(&mut world, moved);
    round(&world, LOOK);
    let page = |query: &str| ask_operator(&world, &Ask::get("/operator/identities", query).admin()).ok();
    let (mut seen, mut cursor) = (Vec::new(), String::new());
    for expected in [3, 3, 1] {
        let page = page(&format!("limit=3{cursor}"));
        let count = (0..).take_while(|at| page.has(&format!("found/{at}"))).count();
        assert_eq!(count, expected);
        seen.extend((0..count).map(|at| page.at(&format!("found/{at}/handle"))));
        assert_eq!(page.has("cursor"), expected == 3);
        if expected == 3 {
            cursor = format!("&cursor={}", page.at("cursor"));
        }
    }
    assert_eq!(seen, (0..7).map(|number| format!("user{number}.pds.test")).collect::<Vec<_>>());
    assert!(!page("is=changed").has("found/0") && page("is=would change").has("found/6"));
    // Another round begins with nothing found.
    round(&world, SEND);
    round(&world, LOOK);
    assert!(!page("").has("found/0") && rows(&world, 0, "k/r/").is_empty());
}

/// What is noted about an account goes with it.
#[test]
fn a_deleted_account_is_in_no_list() {
    let mut world = World::new();
    let did = account(&world, "alice").at("did");
    account(&world, "bob");
    restart(&mut world, moved);
    round(&world, LOOK);
    let number = world.server.store.account(&did).unwrap();
    let sending = Sending { did: did.clone(), at: 1, operation: "x".into(), handle: None, epoch: 0, moves: false, round: None };
    put(&world, 0, vec![(format!("k/i/{number:08x}").into_bytes(), Some(sending.write()))]);
    go(&world, &super::operator::delete(&did)).ok();
    assert_eq!((found(&world), rows(&world, 0, "k/i/").len()), (pairs(&[("bob", "would change")]), 0));
    // Nor does one that goes between two steps of a round end it.
    begin(&world, LOOK);
    let bob = world.server.store.accounts_after(None, 9).pop().unwrap().1;
    go(&world, &super::operator::delete(&bob)).ok();
    run(&world, HOUR, &|question: Question| answer(&world, &question));
    assert_eq!((state(&world).at("round/state"), state(&world).at("round/seen")), ("over".into(), "0".into()));
}

/// The log says it when the server has another name than at its last start, and the operator sees the names that nobody has set.
#[test]
fn a_server_remembers_its_names() {
    let mut world = World::new();
    note_name(&world.server);
    note_name(&world.server);
    let names = |world: &World| Names::read(&row(world, 0, b"k/h").unwrap()).unwrap().0;
    assert_eq!(names(&world), ["pds.test"]);
    restart(&mut world, |config| {
        moved(config);
        config.hostnames_before = Vec::new();
    });
    note_name(&world.server);
    assert_eq!(names(&world), ["pds.test", "new.test"]);
    assert_eq!(state(&world).at("alsoRanAs/0"), "pds.test");
    restart(&mut world, moved);
    assert!(!state(&world).has("alsoRanAs"));
    // The names don't grow without end, and one that comes back is there once.
    for number in 0..30 {
        restart(&mut world, |config| config.hostname = format!("n{number}.test"));
        note_name(&world.server);
    }
    restart(&mut world, |config| config.hostname = "n20.test".into());
    note_name(&world.server);
    let names = names(&world);
    assert_eq!((names.len(), names.last().unwrap().as_str(), names.iter().filter(|name| *name == "n20.test").count()), (20, "n20.test", 1));
}

// ---- The server's rotation key

fn rekeyed(config: &mut Config) {
    config.rotation_key = SecretKey::from_bytes(Curve::P256, &[6; 32]).unwrap();
    config.rotation_keys_before = vec![secret(7), secret(5)];
}

#[test]
fn another_rotation_key_takes_the_place_of_the_one_before() {
    let mut world = World::new();
    let made = account(&world, "alice");
    let (alice, bob, carol) = (made.at("did"), account(&world, "bob").at("did"), account(&world, "carol").at("did"));
    // Bob has a key of his own before ours, and one behind it.
    put_last(&world, &bob, next(&world, &bob, &[("rotationKeys", texts(&[&did_key(9), &did_key(7), &did_key(8)]))]));
    // Carol's has two of ours from before.
    put_last(&world, &carol, next(&world, &carol, &[("rotationKeys", texts(&[&did_key(5), &did_key(7)]))]));
    restart(&mut world, rekeyed);
    let present = world.server.config.rotation_key.public().to_did_key();
    assert!(present.starts_with("did:key:zDna"));
    // Before the round the old key still signs for those that name it, whatever is to change.
    go(&world, &Ask::post("com.atproto.identity.updateHandle", r#"{"handle":"alicia.pds.test"}"#).bearer(&made.at("accessJwt"))).ok();
    assert_eq!((rotation(&world, &alice), text(&last(&world, &alice), "alsoKnownAs/0").as_str()), (vec![did_key(7)], "at://alicia.pds.test"));
    // And counts as ours.
    let status = |world: &World| go(world, &Ask::get("com.atproto.server.checkAccountStatus", "").bearer(&made.at("accessJwt"))).ok().at("validDid");
    assert_eq!(status(&world), "true");
    let operation = next(&world, &alice, &[("alsoKnownAs", texts(&["at://alicia.pds.test", "https://alice.zz"]))]);
    go(&world, &super::directory::submit(&made.at("accessJwt"), &operation)).ok();

    let before = [last(&world, &alice), last(&world, &bob), last(&world, &carol)];
    let from = world.events().len();
    assert_eq!(round(&world, SEND).len(), 3);
    assert_eq!(rotation(&world, &alice), [present.clone()]);
    assert_eq!(rotation(&world, &bob), [did_key(9), present.clone(), did_key(8)]);
    assert_eq!(rotation(&world, &carol), [present.clone()]);
    for (did, before) in [&alice, &bob, &carol].into_iter().zip(&before) {
        assert!(is_same_but(&last(&world, did), before, &["prev", "sig", "rotationKeys"]));
        // Nothing of it is in the document, but whoever keeps the log looks again.
        assert_eq!(told(&world, did, from).len(), 1);
    }
    // From then on the new one signs, also when nobody knows the old one any more.
    restart(&mut world, |config| {
        rekeyed(config);
        config.rotation_keys_before = Vec::new();
    });
    go(&world, &Ask::post("com.atproto.identity.updateHandle", r#"{"handle":"alice.pds.test"}"#).bearer(&made.at("accessJwt"))).ok();
    assert_eq!((status(&world).as_str(), round(&world, SEND).len()), ("true", 0));
}

/// On a server that sends no mail the owner can't have one signed, so the operator puts it there for them.
#[test]
fn the_operator_adds_a_recovery_key() {
    let world = World::new();
    let did = account(&world, "alice").at("did");
    let kept = SecretKey::from_bytes(Curve::P256, &[9; 32]).unwrap();
    let kept = kept.public().to_did_key();
    let before = last(&world, &did);
    let say = |key: &str, more: &str| one(&world, &did, &format!(r#","recoveryKey":"{key}"{more}"#));
    let look = say(&kept, "").ok();
    assert_eq!([look.at("is"), look.at("changes/0/what"), look.at("changes/0/to")], ["would change", "recovery key", &kept]);
    assert_eq!(operations(&world, &did).len(), 1);
    assert_eq!(say(&kept, r#","send":true"#).ok().at("is"), "changed");
    assert_eq!(rotation(&world, &did), [kept.clone(), did_key(7)]);
    assert!(is_same_but(&last(&world, &did), &before, &["prev", "sig", "rotationKeys"]));
    // It is there already. Another one comes before it, and one that is there goes to the first place.
    assert_eq!(say(&kept, r#","send":true"#).ok().at("is"), "right");
    say(&did_key(8), r#","send":true"#).ok();
    say(&kept, r#","send":true"#).ok();
    assert_eq!(rotation(&world, &did), [kept.clone(), did_key(8), did_key(7)]);
    for number in 20..22 {
        say(&did_key(number), r#","send":true"#).ok();
    }
    say(&did_key(30), r#","send":true"#).is(400, "InvalidRequest", "This DID has 5 rotation keys already, and did:plc allows no more than 5");
    // One that is there already can still go to the first place.
    say(&kept, r#","send":true"#).ok();
    assert_eq!(rotation(&world, &did), [kept.clone(), did_key(21), did_key(20), did_key(8), did_key(7)]);
    say(&did_key(7), "").is(400, "InvalidRequest", "That key is this server's own");
    say("did:key:zThief", "").is(400, "InvalidRequest", "`recoveryKey` has to be the public half of a secp256k1 or P-256 key, as did:key:z..");
    let web = of_the_web(&world, "bob.zz", "bob.pds.test").at("did");
    one(&world, &web, &format!(r#","recoveryKey":"{kept}""#)).is(400, "InvalidRequest", "did:web:bob.zz isn't in the PLC directory, so its owner changes its document");
}

/// A key and an address at once are one operation.
#[test]
fn everything_that_is_new_goes_into_one_operation() {
    let mut world = World::new();
    let did = account(&world, "alice").at("did");
    restart(&mut world, |config| {
        moved(config);
        rekeyed(config);
    });
    assert_eq!(round(&world, SEND), [did.clone()]);
    let last = last(&world, &did);
    assert_eq!([text(&last, "services/atproto_pds/endpoint"), text(&last, "alsoKnownAs/0"), text(&last, "rotationKeys/0")], ["https://new.test".into(), "at://alice.new.test".into(), world.server.config.rotation_key.public().to_did_key()]);
}

// ---- Keys of the accounts

fn set_key(world: &World, did: &str, key: &str) -> Reply {
    go(world, &Ask::post("com.atproto.admin.updateAccountSigningKey", &format!(r#"{{"did":"{did}","signingKey":"{key}"}}"#)).admin())
}

fn reserve(world: &World, did: &str) -> String {
    go(world, &Ask::post("com.atproto.server.reserveSigningKey", &format!(r#"{{"did":"{did}"}}"#))).ok().at("signingKey")
}

/// All that has to be so once an account has another signing key.
#[track_caller]
fn has_key(world: &World, made: &Reply, named: &str, count: usize) {
    let did = made.at("did");
    let own = key(world, made).public();
    assert_eq!((own.to_did_key().as_str(), text(&last(world, &did), "verificationMethods/atproto").as_str()), (named, named));
    assert!(is_signed_by(world, &did, &own));
    assert_eq!(records(world, &did), count);
    let number = number_of(world, made);
    assert!(row(world, number, b"k/next").is_none() && rows(world, 0, "k/i/").is_empty());
    assert_eq!(go(world, &Ask::get("com.atproto.server.checkAccountStatus", "").bearer(&made.at("accessJwt"))).ok().at("validDid"), "true");
    // A token for another server is signed with it.
    let token = go(world, &Ask::get("com.atproto.server.getServiceAuth", "aud=did:web:other.zz&lxm=com.example.x").bearer(&made.at("accessJwt"))).ok().at("token");
    super::service::claims(world, made, &token);
}

#[test]
fn the_operator_gives_an_account_another_signing_key() {
    let world = World::new();
    let made = account(&world, "alice");
    let did = made.at("did");
    write(&world, &made);
    let old = key(&world, &made).public();
    assert!(is_signed_by(&world, &did, &old));
    let words = "This server doesn't have the secret of that key. com.atproto.server.reserveSigningKey with the account's DID gives one that it has";
    let bob = account(&world, "bob").at("did");
    for wrong in [did_key(3), reserve(&world, &bob), go(&world, &Ask::post("com.atproto.server.reserveSigningKey", "{}")).ok().at("signingKey")] {
        set_key(&world, &did, &wrong).is(400, "InvalidRequest", words);
    }
    set_key(&world, "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa", &did_key(3)).is(400, "InvalidRequest", "Account not found");
    assert_eq!(operations(&world, &did).len(), 1);

    // A token for ourselves from before, which ends with the key that signed it
    let token = go(&world, &Ask::get("com.atproto.server.getServiceAuth", "aud=did:web:pds.test&lxm=com.atproto.repo.uploadBlob").bearer(&made.at("accessJwt"))).ok().at("token");
    let upload = |name: &str| world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "a/b", name.as_bytes()).bearer(&token));
    upload("before").ok();

    let (before, from) = (last(&world, &did), world.events().len());
    let next = reserve(&world, &did);
    let ask = Ask::post("com.atproto.admin.updateAccountSigningKey", &format!(r#"{{"did":"{did}","signingKey":"{next}"}}"#)).admin();
    let walked = walk(&world, &ask, |_, stop| {
        if stop.is_post() {
            // The secret is here before anybody hears of the key, and the account still has the old one.
            let waiting = NextKeys::read(&row(&world, number_of(&world, &made), b"k/next").unwrap()).unwrap();
            assert_eq!(waiting.signing.unwrap().public().to_did_key(), next);
            assert_eq!(key(&world, &made).public().to_did_key(), old.to_did_key());
            assert_eq!((rows(&world, 0, "k/i/").len(), world.events().len()), (1, from));
        }
        Act::Go
    });
    assert_eq!((walked.reply.status, walked.reply.body.len(), walked.names()), (200, 0, vec!["GET plc.test".to_string(), "POST plc.test".into()]));
    has_key(&world, &made, &next, 1);
    assert!(!is_signed_by(&world, &did, &old));
    assert!(is_same_but(&last(&world, &did), &before, &["prev", "sig", "verificationMethods"]));
    assert_eq!(text(&last(&world, &did), "verificationMethods/atproto_kem"), text(&before, "verificationMethods/atproto_kem"));
    assert_eq!(told(&world, &did, from), ["#identity alice.pds.test", "#sync"]);
    // It was reserved for this once.
    assert!(rows(&world, 0, "d/s/").len() == 2 && reserve(&world, &did) != next);
    assert_eq!(upload("after").status, 401);

    // The next commit follows on the one that the event told of.
    write(&world, &made);
    let events = world.events();
    let of = |event: &Value, name: &str| if let Some(Value::Text(text)) = event.get(name) { text.clone() } else { panic!("no {name}") };
    let (sync, commit) = (&events[events.len() - 2], &events[events.len() - 1]);
    assert_eq!((sync.0.as_str(), commit.0.as_str()), ("#sync", "#commit"));
    assert_eq!(of(&commit.1, "since"), of(&sync.1, "rev"));
    has_key(&world, &made, &next, 2);

    // The key that it has is nothing new, unless somebody has changed it in the directory.
    let from = world.events().len();
    set_key(&world, &did, &next).ok();
    assert_eq!((operations(&world, &did).len(), world.events().len()), (2, from));
    let methods = parsed(&format!(r#"{{"atproto":"{}"}}"#, did_key(8)));
    put_last(&world, &did, super::directory::next(&world, &did, &[("verificationMethods", methods)]));
    set_key(&world, &did, &next).ok();
    assert_eq!((text(&last(&world, &did), "verificationMethods/atproto"), told(&world, &did, from)), (next, vec!["#identity alice.pds.test".to_string()]));
}

/// Whoever is about to get another key and writes at that moment: no commit is signed with a key that has gone.
#[test]
fn a_write_while_the_key_changes() {
    let world = World::new();
    let made = account(&world, "alice");
    let did = made.at("did");
    let next = reserve(&world, &did);
    let body = format!(r#"{{"repo":"{did}","collection":"com.example.note","record":{{"$type":"com.example.note"}}}}"#);
    let write = || Ask::post("com.atproto.repo.createRecord", &body).bearer(&made.at("accessJwt"));
    // The write has its tree, signed with the old key, when the new one gets there first.
    let mut change = Some(super::steps::ready(&world, &Ask::post("com.atproto.admin.updateAccountSigningKey", &format!(r#"{{"did":"{did}","signingKey":"{next}"}}"#)).admin(), 2));
    super::status::meanwhile_job(&world, change.take().unwrap(), 0);
    go(&world, &write()).ok();
    has_key(&world, &made, &next, 1);
    // And the other way round: the write comes between the directory and our rows. That commit is the old key's, and the next one makes good for it.
    let other = reserve(&world, &did);
    let ask = Ask::post("com.atproto.admin.updateAccountSigningKey", &format!(r#"{{"did":"{did}","signingKey":"{other}"}}"#)).admin();
    let walked = walk(&world, &ask, |_, stop| {
        if stop.is_post() {
            super::status::meanwhile_job(&world, write().job(), 0);
        }
        Act::Go
    });
    walked.reply.ok();
    has_key(&world, &made, &other, 2);
}

/// An import that is written in parts goes on after the account has another key, and until it is at its end nobody can use the half of a repository that is there.
#[test]
fn another_key_while_an_import_is_under_way() {
    let world = World::new();
    let made = account(&world, "alice");
    let (did, number) = (made.at("did"), number_of(&world, &made));
    change(&world, &did, |account| account.deactivated = Some(1));
    let head = || world.server.store.view(number, Reads::Wait).unwrap().head().unwrap().commit.to_text();
    let before = head();
    // As one of its parts leaves it
    let coming = cbor::map(vec![("at".into(), Value::Text(before.clone())), ("began".into(), Value::Int(1)), ("commit".into(), Value::Text("the file's".into()))]).unwrap();
    put(&world, number, vec![(b"c/".to_vec(), Some(crate::world::encoded(&coming)))]);
    let activate = || go(&world, &Ask::poke("com.atproto.server.activateAccount").bearer(&made.at("accessJwt")));
    let next = reserve(&world, &did);
    set_key(&world, &did, &next).ok();
    assert!(head() != before && key(&world, &made).public().to_did_key() == next);
    let reply = activate();
    assert!(reply.status == 400 && reply.at("message").starts_with("The repository isn't whole"), "{}", reply.text());
    // One that somebody else has ended doesn't come back to life by this.
    put(&world, number, vec![(b"c/".to_vec(), Some(crate::world::encoded(&coming)))]);
    set_key(&world, &did, &reserve(&world, &did)).ok();
    activate().ok();
}

/// What the owner does, with a key that the server has reserved for the DID, and nothing but the methods that there are.
#[test]
fn the_owner_takes_another_signing_key() {
    for (by_us, kind) in [(true, "plc"), (false, "plc"), (false, "web")] {
        let world = World::new();
        let made = if kind == "plc" { account(&world, "alice") } else { of_the_web(&world, "alice.zz", "alice.pds.test") };
        let (did, token) = (made.at("did"), made.at("accessJwt"));
        write(&world, &made);
        let next = reserve(&world, &did);
        let from = world.events().len();
        if kind == "web" {
            put_document(&world, "alice.zz", "alice.pds.test", "https://pds.test", &next);
        } else {
            let kem = text(&last(&world, &did), "verificationMethods/atproto_kem");
            let methods = parsed(&format!(r#"{{"atproto":"{next}","atproto_kem":"{kem}"}}"#));
            let operation = super::directory::next(&world, &did, &[("verificationMethods", methods)]);
            if by_us {
                go(&world, &super::directory::submit(&token, &operation)).ok();
                assert_eq!(told(&world, &did, from), ["#identity ", "#sync"]);
                has_key(&world, &made, &next, 1);
                continue;
            }
            // Sent to the directory without us
            put_last(&world, &did, operation);
        }
        let status = || go(&world, &Ask::get("com.atproto.server.checkAccountStatus", "").bearer(&token)).ok().at("validDid");
        assert_eq!(status(), "false");
        // This is what has the server look.
        go(&world, &Ask::poke("com.atproto.server.activateAccount").bearer(&token)).ok();
        assert_eq!((status().as_str(), told(&world, &did, from)), ("true", vec!["#account active".to_string(), "#identity alice.pds.test".into(), "#sync".into()]));
        assert_eq!(key(&world, &made).public().to_did_key(), next);
        assert!(is_signed_by(&world, &did, &key(&world, &made).public()) && records(&world, &did) == 1);
        // And once more there is nothing new.
        go(&world, &Ask::poke("com.atproto.server.activateAccount").bearer(&token)).ok();
        assert_eq!(world.events().len(), from + 3);
    }
    // A key that nobody has reserved for this DID is nobody's here, whatever a document says.
    let world = World::new();
    let made = account(&world, "alice");
    let (did, bob) = (made.at("did"), account(&world, "bob").at("did"));
    // Also if another one waits here for it
    reserve(&world, &did);
    for foreign in [did_key(3), reserve(&world, &bob)] {
        let methods = parsed(&format!(r#"{{"atproto":"{foreign}"}}"#));
        let operation = super::directory::next(&world, &did, &[("verificationMethods", methods)]);
        go(&world, &super::directory::submit(&made.at("accessJwt"), &operation)).is(400, "InvalidRequest", "Incorrect signing key");
        put_last(&world, &did, operation);
        let words = "DID document verification method does not match expected signing key";
        go(&world, &Ask::poke("com.atproto.server.activateAccount").bearer(&made.at("accessJwt"))).is(400, "InvalidRequest", words);
    }
}

/// The process ends when the directory has the new key and our rows have the old one. Every commit from then on would be worth nothing.
#[test]
fn a_key_that_the_directory_has_and_we_do_not_is_taken_over() {
    for way in ["the operator", "a round", "the owner"] {
        let mut world = World::new();
        let made = account(&world, "alice");
        let did = made.at("did");
        write(&world, &made);
        let next = reserve(&world, &did);
        let from = world.events().len();
        if way == "a round" {
            begin(&world, r#"{"do":"rekey","send":true}"#);
            let ask = |question: Question| {
                let answer = answer(&world, &question);
                if question.is_post {
                    std::panic::panic_any("killed");
                }
                answer
            };
            assert!(catch_unwind(AssertUnwindSafe(|| run(&world, HOUR, &ask))).is_err());
        } else {
            let ask = if way == "the operator" {
                Ask::post("com.atproto.admin.updateAccountSigningKey", &format!(r#"{{"did":"{did}","signingKey":"{next}"}}"#)).admin()
            } else {
                let kem = text(&last(&world, &did), "verificationMethods/atproto_kem");
                let methods = parsed(&format!(r#"{{"atproto":"{next}","atproto_kem":"{kem}"}}"#));
                super::directory::submit(&made.at("accessJwt"), &super::directory::next(&world, &did, &[("verificationMethods", methods)]))
            };
            // The operator's has a question before it.
            drop(super::steps::ready(&world, &ask, if way == "the operator" { 2 } else { 1 }));
        }
        let named = text(&last(&world, &did), "verificationMethods/atproto");
        assert_ne!(key(&world, &made).public().to_did_key(), named, "{way}");
        assert_eq!(world.events().len(), from, "{way}");
        // Keys that are only reserved may go when there are too many. By then this one isn't only reserved.
        let reserved = rows(&world, 0, "d/s/").into_iter().map(|row| (row.0.into_bytes(), None)).collect::<Vec<_>>();
        assert_eq!(reserved.len(), 1);
        put(&world, 0, reserved);
        restart(&mut world, |_| ());
        let ask = |question: Question| answer(&world, &question);
        // Whatever the round itself does then
        finish_sent(&world.server, now_ms(), true, &ask, &|_: Ticket| ());
        has_key(&world, &made, &named, 1);
        assert_eq!(told(&world, &did, from), ["#identity alice.pds.test", "#sync"], "{way}");
        if way == "a round" {
            // It goes on when the operator says so, and has this account behind it.
            assert_eq!([state(&world).at("round/state"), state(&world).at("round/why")], ["stands", "the server was started again"]);
            ask_operator(&world, &operator("/operator/identities/go-on", "{}")).ok();
            run(&world, HOUR, &ask);
            assert_eq!((found(&world), operations(&world, &did).len()), (pairs(&[("alice", "changed")]), 2));
        }
    }
}

/// The same, and before anybody has cleared that up the next request about this DID comes. It does so itself, first of all: if the directory refuses what comes next, the key would be lost with the note about it.
#[test]
fn the_next_request_clears_up_what_the_one_before_has_left() {
    for (way, status, handle, count) in [
        ("the same again", 400, "alice", 2),
        ("another handle", 200, "carol", 3),
        ("another handle, which the directory refuses", 400, "alice", 2),
        ("the operator's look", 200, "alice", 2),
        ("the operator's renewal", 200, "alice", 2),
        ("the operator with the same key", 200, "alice", 2),
        ("new keys", 200, "alice", 3),
    ] {
        let mut world = World::new();
        let made = account(&world, "alice");
        let (did, token) = (made.at("did"), made.at("accessJwt"));
        write(&world, &made);
        let next = reserve(&world, &did);
        let from = world.events().len();
        let kem = text(&last(&world, &did), "verificationMethods/atproto_kem");
        let methods = parsed(&format!(r#"{{"atproto":"{next}","atproto_kem":"{kem}"}}"#));
        let ask = super::directory::submit(&token, &super::directory::next(&world, &did, &[("verificationMethods", methods)]));
        drop(super::steps::ready(&world, &ask, 1));
        restart(&mut world, |_| ());
        assert_eq!((rows(&world, 0, "k/i/").len(), operations(&world, &did).len()), (1, 2), "{way}");
        let rename = Ask::post("com.atproto.identity.updateHandle", r#"{"handle":"carol.pds.test"}"#).bearer(&token);
        let answer = match way {
            "the same again" => go(&world, &ask),
            "another handle" => go(&world, &rename),
            "another handle, which the directory refuses" => {
                walk(&world, &rename, |_, stop| if stop.is_post() { Act::Answer(fetched(400, r#"{"message":"not this one"}"#)) } else { Act::Go }).reply
            }
            "the operator's look" => one(&world, &did, ""),
            "the operator's renewal" => one(&world, &did, r#","send":true"#),
            "the operator with the same key" => set_key(&world, &did, &next),
            _ => one(&world, &did, r#","do":"rekey","send":true"#),
        };
        assert_eq!((answer.status, operations(&world, &did).len(), handle_of(&world, &did)), (status, count, format!("{handle}.pds.test")), "{way}: {}", answer.text());
        if way == "the operator's look" {
            // It changes nothing, so the note is still there.
            assert_eq!((answer.at("is").as_str(), rows(&world, 0, "k/i/").len(), world.events().len()), ("would change", 1, from));
            continue;
        }
        let named = text(&last(&world, &did), "verificationMethods/atproto");
        assert_eq!(named == next, count == 2 || way == "another handle", "{way}");
        has_key(&world, &made, &named, 1);
        // What the first one has left has its own two events.
        let told = told(&world, &did, from);
        assert_eq!(told[..2], ["#identity alice.pds.test", "#sync"], "{way}");
        assert_eq!(told[2..].join(" "), match count { 2 => "", _ if way == "another handle" => "#identity carol.pds.test", _ => "#identity alice.pds.test #sync" }, "{way}");
    }
}

/// A handle that the directory got before the process ended, or the store had no room for it.
#[test]
fn a_handle_that_the_directory_has_and_we_do_not() {
    for has_new_password in [false, true] {
        for is_taken in [false, true] {
            let mut world = World::new();
            let made = account(&world, "alice");
            let did = made.at("did");
            let from = world.events().len();
            let ask = Ask::post("com.atproto.identity.updateHandle", r#"{"handle":"carol.pds.test"}"#).bearer(&made.at("accessJwt"));
            drop(super::steps::ready(&world, &ask, 2));
            assert_eq!((handle_of(&world, &did).as_str(), text(&last(&world, &did), "alsoKnownAs/0").as_str()), ("alice.pds.test", "at://carol.pds.test"));
            if has_new_password {
                // Then nobody knows whether the owner wanted this.
                change(&world, &did, |account| account.epoch += 1);
            }
            if is_taken {
                go(&world, &Ask::post("com.atproto.server.createAccount", r#"{"handle":"carol.pds.test","email":"c@example.com"}"#)).ok();
            }
            restart(&mut world, |_| ());
            let ask = |question: Question| answer(&world, &question);
            // Not by whoever comes along while a request may still be at it
            finish_sent(&world.server, now_ms(), false, &ask, &|_: Ticket| ());
            assert_eq!(rows(&world, 0, "k/i/").len(), 1);
            finish_sent(&world.server, now_ms(), true, &ask, &|_: Ticket| ());
            let handle = if has_new_password || is_taken { "alice.pds.test" } else { "carol.pds.test" };
            assert_eq!((handle_of(&world, &did).as_str(), rows(&world, 0, "k/i/").len()), (handle, 0));
            assert_eq!(told(&world, &did, from), [format!("#identity {handle}")]);
            assert_eq!(operations(&world, &did).len(), 2);
        }
    }
}

/// What was noted before an operation that never got there goes without a word, and stays while the directory can't say what it has.
#[test]
fn what_was_noted_about_an_operation_that_never_came() {
    let mut world = World::new();
    let made = account(&world, "alice");
    let did = made.at("did");
    let from = world.events().len();
    let ask = Ask::post("com.atproto.identity.updateHandle", r#"{"handle":"carol.pds.test"}"#).bearer(&made.at("accessJwt"));
    let mut job = super::steps::ready(&world, &ask, 1);
    assert!(matches!(world.run(&mut job, Reads::Cached), server::Step::Publish(..)));
    drop(job);
    restart(&mut world, |_| ());
    finish_sent(&world.server, now_ms(), true, &|_: Question| Err(Failure::Unreachable), &|_: Ticket| ());
    assert_eq!(rows(&world, 0, "k/i/").len(), 1);
    finish_sent(&world.server, now_ms(), true, &|question: Question| answer(&world, &question), &|_: Ticket| ());
    assert_eq!((rows(&world, 0, "k/i/").len(), world.events().len(), operations(&world, &did).len(), handle_of(&world, &did).as_str()), (0, from, 1, "alice.pds.test"));
}

/// The reference's `rotate-keys`: it publishes the keys that the server has, if the directory has others or none.
#[test]
fn keys_that_somebody_has_changed_are_published_again() {
    let world = World::new();
    let made = account(&world, "alice");
    let did = made.at("did");
    let first = operations(&world, &did)[0].clone();
    let kem = text(&first, "verificationMethods/atproto_kem");
    let own = text(&first, "verificationMethods/atproto");
    let mut count = 1;
    for (theirs, is) in [
        (format!(r#"{{"atproto":"{}","atproto_kem":"{kem}"}}"#, did_key(8)), "changed"),
        (format!(r#"{{"atproto":"{own}"}}"#), "changed"),
        (format!(r#"{{"atproto":"{own}","atproto_kem":"did:key:zDnaeSnSe1Hz4iR3Hka1ouGUvi7uzCVk7KgwNpAqXFz2qJoZs"}}"#), "changed"),
        ("{}".to_string(), "changed"),
        (format!(r#"{{"atproto":"{own}","atproto_kem":"{kem}"}}"#), "right"),
        (format!(r#"{{"atproto":"{own}","atproto_kem":"{kem}","more":"{}"}}"#, did_key(3)), "right"),
    ] {
        put_last(&world, &did, next(&world, &did, &[("verificationMethods", parsed(&theirs))]));
        let answer = one(&world, &did, r#","do":"publish","send":true"#).ok();
        assert_eq!(answer.at("is"), is, "{theirs}");
        count += 1 + usize::from(is == "changed");
        assert_eq!(operations(&world, &did).len(), count);
        let now = last(&world, &did);
        assert_eq!([text(&now, "verificationMethods/atproto"), text(&now, "verificationMethods/atproto_kem")], [own.clone(), kem.clone()]);
    }
    // Not for an account that has gone elsewhere
    let away = r#"{"atproto_pds":{"type":"AtprotoPersonalDataServer","endpoint":"https://other.zz"}}"#;
    put_last(&world, &did, next(&world, &did, &[("services", parsed(away)), ("verificationMethods", parsed(&format!(r#"{{"atproto":"{}"}}"#, did_key(8))))]));
    for task in ["renew", "publish", "rekey"] {
        assert_eq!(one(&world, &did, &format!(r#","do":"{task}","send":true"#)).ok().at("is"), "elsewhere");
    }
    set_key(&world, &did, &own).is(400, "InvalidRequest", "This account's DID names another server, https://other.zz");
    assert_eq!(operations(&world, &did).len(), count + 1);
}

/// New keys for everybody, as after somebody may have had a copy of the data.
#[test]
fn everybody_gets_new_keys() {
    let world = World::new();
    let made: Vec<Reply> = ["alice", "bob"].iter().map(|name| account(&world, name)).collect();
    let mut seen: Vec<String> = Vec::new();
    for reply in &made {
        write(&world, reply);
        let last = last(&world, &reply.at("did"));
        seen.extend([text(&last, "verificationMethods/atproto"), text(&last, "verificationMethods/atproto_kem")]);
    }
    // One is turned off meanwhile: nobody reads its commits, but it needs the new key when it comes back.
    change(&world, &made[1].at("did"), |account| account.deactivated = Some(1));
    round(&world, r#"{"do":"rekey","pause":0}"#);
    assert_eq!(found(&world), pairs(&[("alice", "would change"), ("bob", "would change")]));
    let from = world.events().len();
    assert_eq!(round(&world, r#"{"do":"rekey","send":true,"pause":0}"#).len(), 2);
    for reply in &made {
        let last = last(&world, &reply.at("did"));
        let (sign, kem) = (text(&last, "verificationMethods/atproto"), text(&last, "verificationMethods/atproto_kem"));
        assert!(!seen.contains(&sign) && !seen.contains(&kem) && kem.starts_with("did:key:zDna"));
        let own = SecretKey::from_bytes(Curve::P256, &row(&world, number_of(&world, reply), b"k/kem").unwrap()[1..].try_into().unwrap()).unwrap();
        assert_eq!(own.public().to_did_key(), kem);
        seen.extend([sign, kem]);
    }
    assert_eq!(told(&world, &made[0].at("did"), from), ["#identity alice.pds.test", "#sync"]);
    assert_eq!(told(&world, &made[1].at("did"), from), ["#identity bob.pds.test"]);
    has_key(&world, &made[0], &seen[4], 1);
    assert!(is_signed_by(&world, &made[1].at("did"), &key(&world, &made[1]).public()));
}

// ---- did:web

/// Puts the document of a did:web where it belongs.
fn put_document(world: &World, host: &str, handle: &str, home: &str, key: &str) {
    let did = format!("did:web:{host}");
    let body = format!(
        r##"{{"id":"{did}","alsoKnownAs":["at://{handle}"],"verificationMethod":[{{"id":"{did}#atproto","type":"Multikey","controller":"{did}","publicKeyMultibase":"{}"}}],"service":[{{"id":"#atproto_pds","type":"AtprotoPersonalDataServer","serviceEndpoint":"{home}"}}]}}"##,
        key.strip_prefix("did:key:").unwrap(),
    );
    world.net.lock().unwrap().pages.insert(format!("https://{host}/.well-known/did.json"), Ok((200, body)));
}

/// An account with a did:web that its owner brought, and that is on.
fn of_the_web(world: &World, host: &str, handle: &str) -> Reply {
    let owner = Stranger { did: format!("did:web:{host}"), key: secret(4) };
    put_document(world, host, handle, "https://old.zz", &did_key(4));
    let made = go(world, &super::signup::moving(&owner, &format!(r#""handle":"{handle}","email":"{host}@example.com""#))).ok();
    let wanted = go(world, &Ask::get("com.atproto.identity.getRecommendedDidCredentials", "").bearer(&made.at("accessJwt"))).ok();
    assert!(!wanted.has("rotationKeys"));
    let own = wanted.at("verificationMethods/atproto");
    put_document(world, host, handle, &wanted.at("services/atproto_pds/endpoint"), &own);
    go(world, &Ask::poke("com.atproto.server.activateAccount").bearer(&made.at("accessJwt"))).ok();
    made
}

/// Nobody here can change their documents, so the round says what has to be in them, and what is right is told to others.
#[test]
fn accounts_whose_document_is_their_owners() {
    let mut world = World::new();
    let alice = of_the_web(&world, "alice.zz", "alice.pds.test");
    of_the_web(&world, "bob.zz", "bob.pds.test");
    let did = alice.at("did");
    let own = key(&world, &alice).public().to_did_key();
    restart(&mut world, moved);
    let from = world.events().len();
    assert_eq!(round(&world, SEND), Vec::<String>::new());
    assert_eq!(found(&world), pairs(&[("alice", "its owner's"), ("bob", "its owner's")]));
    let report = one(&world, &did, "").ok();
    assert_eq!([report.at("differs/0/what"), report.at("differs/0/from"), report.at("differs/0/to")], ["server", "https://pds.test", "https://new.test"]);
    assert_eq!([report.at("differs/1/what"), report.at("differs/1/from"), report.at("differs/1/to")], ["handle", "alice.pds.test", "alice.new.test"]);
    assert_eq!((told(&world, &did, from), handle_of(&world, &did).as_str()), (vec![], "alice.pds.test"));
    // The owner does it, and the next round takes the handle over and tells others.
    put_document(&world, "alice.zz", "alice.new.test", "https://new.test", &own);
    assert_eq!(one(&world, &did, "").ok().at("is"), "would change");
    assert_eq!(one(&world, &did, r#","send":true"#).ok().at("is"), "changed");
    assert_eq!((told(&world, &did, from), handle_of(&world, &did).as_str()), (vec!["#identity alice.new.test".to_string(), "#account active".into(), "#sync".into()], "alice.new.test"));
    // What else a document can be
    for (page, words) in [
        (Ok((404, String::new())), "It has no document that anybody can get"),
        (Err(Failure::NoSuchName), "It has no document that anybody can get"),
        (Ok((200, "{}".to_string())), "Poorly formatted DID Document"),
    ] {
        world.net.lock().unwrap().pages.insert("https://alice.zz/.well-known/did.json".into(), page);
        let report = one(&world, &did, r#","send":true"#).ok();
        assert_eq!([report.at("is"), report.at("said")], ["its owner's", words]);
    }
    // The operator's word alone gives such an account no key.
    let next = reserve(&world, &did);
    put_document(&world, "alice.zz", "alice.new.test", "https://new.test", &own);
    set_key(&world, &did, &next).is(400, "InvalidRequest", "DID is not properly configured for signing key");
    put_document(&world, "alice.zz", "alice.new.test", "https://new.test", &next);
    set_key(&world, &did, &next).ok();
    assert!(key(&world, &alice).public().to_did_key() == next && is_signed_by(&world, &did, &key(&world, &alice).public()));
}

/// No operation of ours could follow on it, as its CID is over all of it.
#[test]
fn an_entry_with_a_member_that_we_do_not_know() {
    let mut world = World::new();
    let did = account(&world, "alice").at("did");
    let operation = next(&world, &did, &[("more", Json::Text("x".into()))]);
    put_last(&world, &did, operation);
    restart(&mut world, moved);
    assert_eq!(round(&world, SEND), Vec::<String>::new());
    let state = state(&world);
    assert_eq!([state.at("found/0/is"), state.at("found/0/said")], ["locked", "Its last operation has something in it that this server doesn't know, so none can follow on it"]);
    assert!(!state.has("found/0/changes"));
}

/// The directory was away while the clock was a year ahead. The round goes on once it is right again, and so does an account that has to have another try.
#[test]
fn a_round_by_a_clock_that_was_ahead() {
    let mut world = World::new();
    let did = account(&world, "alice").at("did");
    restart(&mut world, moved);
    begin(&world, SEND);
    assert_eq!(run(&world, 0, &|_: Question| Err(Failure::Unreachable)), [MINUTE]);
    let mut round = Round::read(&row(&world, 0, b"k/a").unwrap()).unwrap();
    round.next += 365 * 24 * HOUR;
    put(&world, 0, vec![(b"k/a".to_vec(), Some(round.write()))]);
    let is_often = Cell::new(true);
    let ask = |question: Question| if question.is_post && is_often.get() { fetched(400, r#"{"message":"To many operations within last hour (max 10)"}"#) } else { answer(&world, &question) };
    let pauses = run(&world, 0, &ask);
    assert!(pauses.last().unwrap().abs_diff(HOUR) < 10_000, "{pauses:?}");
    is_often.set(false);
    let number = world.server.store.account(&did).unwrap();
    let key = format!("k/r/{number:08x}").into_bytes();
    let mut finding = server::Finding::read(&row(&world, 0, &key).unwrap()).unwrap();
    finding.next += 365 * 24 * HOUR;
    put(&world, 0, vec![(key, Some(finding.write()))]);
    run(&world, 0, &ask);
    assert_eq!((state(&world).at("round/state"), operations(&world, &did).len()), ("over".into(), 2));
}
