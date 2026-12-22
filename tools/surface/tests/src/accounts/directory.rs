//! The four methods that change what the PLC directory says of an account's DID. The directory is that of `steps.rs`, which looks at each operation as the
//! real one does.

use super::mails::{age, mailed, mails, request_reset, reset, rest, someone};
use super::operator::set_handle;
use super::sessions::{account, sign_in};
use super::signup::moving;
use super::status::{DOWN, meanwhile_job, news, order};
use super::steps::{Act, Stop, Stranger, change, cid_of, fetched, ready, row, signed_anew, text, walk, walk_job};
use crate::world::{Ask, Reply, World, dig, written};
use curve::{Curve, SecretKey};
use json::Json;
use server::{Failure, Fetched, Step};
use store::Reads;

const UPDATE: &str = "com.atproto.identity.updateHandle";
const REQUEST: &str = "com.atproto.identity.requestPlcOperationSignature";
const SIGN: &str = "com.atproto.identity.signPlcOperation";
const SUBMIT: &str = "com.atproto.identity.submitPlcOperation";
const RESOLVE: &str = "com.atproto.identity.resolveHandle";
const MINUTE: u64 = 60 * 1000;

fn rename(token: &str, handle: &str) -> Ask {
    Ask::post(UPDATE, &format!(r#"{{"handle":"{handle}"}}"#)).bearer(token)
}

pub fn sign(token: &str, code: &str, more: &str) -> Ask {
    Ask::post(SIGN, &format!(r#"{{"token":"{code}"{more}}}"#)).bearer(token)
}

pub fn submit(token: &str, operation: &Json) -> Ask {
    Ask::post(SUBMIT, &format!(r#"{{"operation":{}}}"#, written(operation))).bearer(token)
}

pub fn go(world: &World, ask: &Ask) -> Reply {
    walk(world, ask, |_, _| Act::Go).reply
}

fn done(reply: &Reply) {
    assert_eq!((reply.status, reply.body.len()), (200, 0), "{}", reply.text());
}

/// What the directory has of a DID.
pub fn operations(world: &World, did: &str) -> Vec<Json> {
    world.net.lock().unwrap().plc.get(did).cloned().unwrap_or_default()
}

fn last(world: &World, did: &str) -> Json {
    operations(world, did).pop().unwrap()
}

/// Puts another operation into the directory behind our back.
pub fn put_last(world: &World, did: &str, operation: Json) {
    world.net.lock().unwrap().plc.get_mut(did).unwrap().push(operation);
}

fn names(operation: &Json) -> Vec<String> {
    let Some(Json::Array(names)) = operation.get("alsoKnownAs") else { panic!("no names") };
    names.iter().map(|name| name.text().unwrap().to_string()).collect()
}

pub fn texts(values: &[&str]) -> Json {
    Json::Array(values.iter().map(|value| Json::Text(value.to_string())).collect())
}

fn json(text: &str) -> Json {
    json::parse(text.as_bytes(), &cbor::Limits::RECORD).unwrap_or_else(|_| panic!("not JSON: {text}"))
}

/// The rotation key of the server, as `World` sets it.
fn ours() -> SecretKey {
    SecretKey::from_bytes(Curve::K256, &[7; 32]).unwrap()
}

fn key(number: u8) -> SecretKey {
    SecretKey::from_bytes(Curve::K256, &[number; 32]).unwrap()
}

/// The next operation of a DID with these changes, signed by our rotation key.
pub fn next(world: &World, did: &str, changes: &[(&str, Json)]) -> Json {
    let last = last(world, did);
    let mut all = vec![("prev", Json::Text(cid_of(&last)))];
    all.extend(changes.iter().cloned());
    signed_anew(&last, &all, &ours())
}

/// The handle in the account's own row.
fn handle_of(world: &World, did: &str) -> String {
    let number = world.server.store.account(did).unwrap();
    server::Account::read(&row(world, number, b"a/").unwrap()).unwrap().handle
}

/// The DID that a handle of ours leads to, by the row and by what others are told.
#[track_caller]
fn owner(world: &World, handle: &str) -> Option<String> {
    let row = row(world, 0, format!("h/{handle}").as_bytes()).map(|row| String::from_utf8(row[4..].to_vec()).unwrap());
    let reply = world.ask(&Ask::get(RESOLVE, &format!("handle={handle}")));
    assert_eq!(row.is_some(), reply.status == 200, "{handle}: {}", reply.text());
    if let Some(did) = &row {
        assert_eq!(&reply.at("did"), did);
    }
    row
}

/// A handle that its owner gives to this DID by DNS.
fn put_dns(world: &World, handle: &str, did: &str) {
    let url = format!("http://egress/dns/txt?name=_atproto.{handle}");
    world.net.lock().unwrap().pages.insert(url, Ok((200, format!(r#"{{"records":["did={did}"]}}"#))));
}

/// Has the code for a signature mailed.
fn code(world: &World, token: &str) -> String {
    done(&go(world, &Ask::poke(REQUEST).bearer(token)));
    mailed(world, "PLC update")
}

fn no_code(reply: &Reply) {
    reply.is(400, "InvalidToken", "Token is invalid");
}

// ---- updateHandle

#[test]
fn a_handle_changes_in_the_directory_and_then_here() {
    let world = World::new();
    let (_, did, token) = someone(&world, "alice");
    let first = last(&world, &did);
    let from = world.events().len();
    let walked = walk(&world, &rename(&token, "carol.pds.test"), |_, stop| {
        // Nobody else hears of it before the directory has it.
        assert_eq!((handle_of(&world, &did), world.events().len()), ("alice.pds.test".into(), from), "{stop:?}");
        Act::Go
    });
    done(&walked.reply);
    assert_eq!(walked.names(), ["GET plc.test", "POST plc.test"]);
    let second = last(&world, &did);
    assert_eq!(names(&second), ["at://carol.pds.test"]);
    for name in ["rotationKeys", "verificationMethods", "services", "type"] {
        assert!(second.get(name) == first.get(name), "{name}");
    }
    assert_eq!((handle_of(&world, &did).as_str(), owner(&world, "alice.pds.test")), ("carol.pds.test", None));
    assert_eq!(owner(&world, "carol.pds.test"), Some(did.clone()));
    assert_eq!(news(&world, &did, from), ["#identity carol.pds.test"]);
    assert_eq!(world.server.holds.count(), 0);

    // The old name is free, and the document that we knew is out of date.
    let other = go(&world, &Ask::post("com.atproto.server.createAccount", r#"{"handle":"alice.pds.test","email":"other@example.com"}"#)).ok();
    assert_ne!(other.at("did"), did);
    let described = go(&world, &Ask::get("com.atproto.repo.describeRepo", &format!("repo={did}"))).ok();
    assert_eq!((described.at("didDoc/alsoKnownAs/0"), described.at("handleIsCorrect")), ("at://carol.pds.test".into(), "true".into()));
}

#[test]
fn other_names_of_the_did_stay() {
    let world = World::new();
    let (_, did, token) = someone(&world, "alice");
    let given = ["https://alice.zz", "at://alice.pds.test", "at://second.zz"];
    put_last(&world, &did, next(&world, &did, &[("alsoKnownAs", texts(&given))]));
    done(&go(&world, &rename(&token, "carol.pds.test")));
    assert_eq!(names(&last(&world, &did)), ["https://alice.zz", "at://carol.pds.test", "at://second.zz"]);
    put_last(&world, &did, next(&world, &did, &[("alsoKnownAs", texts(&["https://alice.zz"]))]));
    done(&go(&world, &rename(&token, "alice.pds.test")));
    assert_eq!(names(&last(&world, &did)), ["at://alice.pds.test", "https://alice.zz"]);
}

#[test]
fn a_handle_of_the_users_own() {
    let world = World::new();
    let (_, did, token) = someone(&world, "alice");
    let (_, bob, _) = someone(&world, "bob");
    put_dns(&world, "alice.example.zz", &bob);
    let walked = walk(&world, &rename(&token, "alice.example.zz"), |_, _| Act::Go);
    walked.reply.is(400, "InvalidRequest", "External handle did not resolve to DID");
    assert!(walked.posts().is_empty() && handle_of(&world, &did) == "alice.pds.test");
    // One that a server can't be named by, or that would be ours in another way
    for (handle, name, message) in [
        ("pds.test", "InvalidHandle", None),
        ("a.b.pds.test", "InvalidHandle", None),
        ("admin.pds.test", "HandleNotAvailable", Some("Reserved handle")),
        ("bob.pds.test", "HandleNotAvailable", Some("Handle already taken: bob.pds.test")),
    ] {
        let walked = walk(&world, &rename(&token, handle), |_, _| Act::Go);
        if handle == "pds.test" {
            // Not under our domains, so somebody has to say that it is this DID's, and nobody does.
            assert_eq!((walked.reply.status, walked.posts().len()), (400, 0), "{}", walked.reply.text());
            continue;
        }
        assert_eq!((walked.reply.status, walked.reply.at("error").as_str(), walked.stops.len()), (400, name, 0), "{handle}");
        assert!(message.is_none_or(|message| walked.reply.at("message") == message), "{}", walked.reply.text());
    }

    let from = world.events().len();
    put_dns(&world, "alice.example.zz", &did);
    // The answer from before is a few milliseconds old. Whoever has just changed DNS isn't told what we knew then.
    let walked = walk(&world, &rename(&token, "Alice.Example.ZZ"), |_, _| Act::Go);
    done(&walked.reply);
    assert_eq!(walked.names(), ["GET egress", "GET plc.test", "POST plc.test"]);
    assert_eq!((handle_of(&world, &did).as_str(), owner(&world, "alice.pds.test")), ("alice.example.zz", None));
    assert_eq!((names(&last(&world, &did)), news(&world, &did, from)), (vec!["at://alice.example.zz".to_string()], vec!["#identity alice.example.zz".into()]));
}

#[test]
fn the_same_handle_again() {
    // Nothing has to change, but whoever missed the event gets another.
    let world = World::new();
    let (_, did, token) = someone(&world, "alice");
    let from = world.events().len();
    let walked = walk(&world, &rename(&token, "alice.pds.test"), |_, _| Act::Go);
    done(&walked.reply);
    assert_eq!((walked.names(), operations(&world, &did).len()), (vec!["GET plc.test".to_string()], 1));
    assert_eq!((news(&world, &did, from), owner(&world, "alice.pds.test")), (vec!["#identity alice.pds.test".to_string()], Some(did)));
}

/// A new password comes while the directory has the thief's operation. Nobody can take that back, and the thief gets no further. So the directory has a handle that we know nothing of,
/// and everybody has to see that. The owner puts it right with the handle that the account has here.
#[test]
fn sessions_that_end_while_the_directory_has_the_operation() {
    for is_answered in [true, false] {
        let world = World::new();
        let (_, did, stolen) = someone(&world, "alice");
        let is_correct = || go(&world, &Ask::get("com.atproto.repo.describeRepo", &format!("repo={did}"))).ok().at("handleIsCorrect");
        assert_eq!(is_correct(), "true");
        let from = world.events().len();
        let walked = walk(&world, &rename(&stolen, "mallory.pds.test"), |_, stop| {
            if !stop.is_post() {
                return Act::Go;
            }
            change(&world, &did, |account| account.epoch += 1);
            // Nobody asks for the document before the answer comes, or that one would be good for an hour.
            assert_eq!(is_correct(), "true");
            if is_answered {
                return Act::Go;
            }
            put_last(&world, &did, next(&world, &did, &[("alsoKnownAs", texts(&["at://mallory.pds.test"]))]));
            Act::Answer(Err(Failure::Other))
        });
        super::sessions::is_revoked(&walked.reply);
        assert_eq!((walked.posts().len(), names(&last(&world, &did))), (1, vec!["at://mallory.pds.test".to_string()]));
        assert_eq!((handle_of(&world, &did).as_str(), owner(&world, "mallory.pds.test"), world.events().len()), ("alice.pds.test", None, from));
        assert_eq!(is_correct(), "false");

        let session = go(&world, &sign_in(&did, "alice-pass")).ok().at("accessJwt");
        done(&go(&world, &rename(&session, "alice.pds.test")));
        // The first is for the thief's operation, which this request has cleared up before its own.
        assert_eq!((names(&last(&world, &did)), news(&world, &did, from)), (vec!["at://alice.pds.test".to_string()], vec!["#identity alice.pds.test".to_string(); 2]));
        assert_eq!(is_correct(), "true");
    }
}

/// The ways in which the directory can fail when it gets an operation, and whether it has it after all.
fn failures() -> Vec<(&'static str, Result<Fetched, Failure>, bool)> {
    vec![
        ("it refuses", fetched(400, r#"{"message":"no"}"#), false),
        ("it fails", fetched(500, "oh"), false),
        ("it fails, and has it", fetched(504, "oh"), true),
        ("nobody is there", Err(Failure::Unreachable), false),
        ("nothing went out", Err(Failure::Unsent), false),
        ("it says nothing", Err(Failure::Other), false),
        ("it says nothing, and has it", Err(Failure::Other), true),
    ]
}

#[test]
fn a_directory_that_fails_changes_nothing_here() {
    for (by_operator, (what, answer, has_it)) in [false, true].into_iter().flat_map(|by| failures().into_iter().map(move |failure| (by, failure))) {
        let world = World::new();
        let (_, did, token) = someone(&world, "alice");
        // The owner, and the operator for them
        let wants = |handle: &str| if by_operator { set_handle(&did, handle) } else { rename(&token, handle) };
        let from = world.events().len();
        let walked = walk(&world, &wants("carol.pds.test"), |_, stop| {
            if !stop.is_post() {
                return Act::Go;
            }
            if has_it {
                put_last(&world, &did, next(&world, &did, &[("alsoKnownAs", texts(&["at://carol.pds.test"]))]));
            }
            Act::Answer(answer.clone())
        });
        assert_eq!(walked.posts().len(), 1, "{what}");
        let is_unclear = matches!(&answer, Err(Failure::Other)) || matches!(&answer, Ok(fetched) if fetched.status >= 500);
        // Whoever has no answer looks what the directory has now.
        assert_eq!(walked.names().len(), if is_unclear { 3 } else { 2 }, "{what}");
        assert_eq!(walked.reply.status == 200, has_it, "{what}: {}", walked.reply.text());
        let now = if has_it { "carol.pds.test" } else { "alice.pds.test" };
        assert_eq!((handle_of(&world, &did).as_str(), owner(&world, now)), (now, Some(did.clone())), "{what}");
        assert_eq!(news(&world, &did, from).len(), usize::from(has_it), "{what}");
        assert_eq!(world.server.holds.count(), 0, "{what}");
        if !has_it {
            // And it can be tried again.
            done(&go(&world, &wants("carol.pds.test")));
        }
        assert_eq!(operations(&world, &did).len(), 2, "{what}");
    }
}

#[test]
fn a_directory_that_never_says_whether_it_has_it() {
    for by_operator in [false, true] {
        // Nothing changes here. The next try finds the handle there, and sends nothing.
        let world = World::new();
        let (_, did, token) = someone(&world, "alice");
        // The owner, and the operator for them
        let wants = |handle: &str| if by_operator { set_handle(&did, handle) } else { rename(&token, handle) };
        let walked = walk(&world, &wants("carol.pds.test"), |number, stop| {
            if stop.is_post() {
                put_last(&world, &did, next(&world, &did, &[("alsoKnownAs", texts(&["at://carol.pds.test"]))]));
            }
            if number == 0 { Act::Go } else { Act::Answer(Err(Failure::Other)) }
        });
        assert_eq!((walked.reply.status, walked.stops.len()), (500, 3), "{}", walked.reply.text());
        assert_eq!((handle_of(&world, &did).as_str(), owner(&world, "carol.pds.test")), ("alice.pds.test", None));
        // If it still can't say, whoever asks hears that as always.
        let away = |_: usize, stop: &Stop| if stop.is_post() { Act::Go } else { Act::Answer(fetched(500, r#"{"message":"not now"}"#)) };
        walk(&world, &wants("carol.pds.test"), away).reply.is(502, "UpstreamFailure", "not now");
        let walked = walk(&world, &wants("carol.pds.test"), |_, _| Act::Go);
        done(&walked.reply);
        // The first look clears up what the last request has left, and the second goes with that.
        assert_eq!((walked.names(), owner(&world, "carol.pds.test")), (vec!["GET plc.test".to_string(); 2], Some(did)));
    }
}

#[test]
fn a_store_that_is_busy_after_the_directory_has_it() {
    for by_operator in [false, true] {
        let world = World::new();
        let (_, did, token) = someone(&world, "alice");
        // The owner, and the operator for them
        let wants = |handle: &str| if by_operator { set_handle(&did, handle) } else { rename(&token, handle) };
        // The operator has the right of way after some, and then more tries.
        for conflicts in [1, 99] {
            let walked = walk(&world, &wants("carol.pds.test"), |_, stop| {
                world.server.store.standin_conflicts(if stop.is_post() { conflicts } else { 0 });
                Act::Go
            });
            world.server.store.standin_conflicts(0);
            assert!(walked.posts().len() <= 1);
            if conflicts == 1 {
                done(&walked.reply);
                done(&go(&world, &wants("alice.pds.test")));
            } else {
                walked.reply.is(503, "NotEnoughResources", "Not Enough Resources");
                assert_eq!(handle_of(&world, &did), "alice.pds.test");
            }
        }
        let walked = walk(&world, &wants("carol.pds.test"), |_, _| Act::Go);
        done(&walked.reply);
        assert_eq!((walked.posts().len(), handle_of(&world, &did).as_str()), (0, "carol.pds.test"));
    }
}

#[test]
fn two_that_want_one_handle() {
    // Wherever the first one is, the second is refused, and the directory hears nothing of them.
    for at in 0..2 {
        let world = World::new();
        let (_, alice, token) = someone(&world, "alice");
        let (_, bob, other) = someone(&world, "bob");
        let walked = walk(&world, &rename(&token, "carol.pds.test"), |number, _| {
            if number == at {
                let second = walk(&world, &rename(&other, "carol.pds.test"), |_, _| Act::Go);
                second.reply.is(400, "HandleNotAvailable", "Handle already taken: carol.pds.test");
                assert!(second.stops.is_empty());
                let third = walk(&world, &Ask::post("com.atproto.server.createAccount", r#"{"handle":"carol.pds.test","email":"c@example.com"}"#), |_, _| Act::Go);
                third.reply.is(400, "InvalidRequest", "Handle already taken: carol.pds.test");
                assert!(third.stops.is_empty());
            }
            Act::Go
        });
        done(&walked.reply);
        assert_eq!((owner(&world, "carol.pds.test"), handle_of(&world, &bob).as_str()), (Some(alice), "bob.pds.test"));
        assert_eq!(operations(&world, &bob).len(), 1);
        // Whoever comes after it too, and the old name is there for the taking.
        go(&world, &rename(&other, "carol.pds.test")).is(400, "HandleNotAvailable", "Handle already taken: carol.pds.test");
        done(&go(&world, &rename(&other, "alice.pds.test")));
        assert_eq!(owner(&world, "alice.pds.test"), Some(bob));
    }
    // And the other way round, the handle of somebody who is just signing up
    let world = World::new();
    let (_, _, token) = someone(&world, "alice");
    let up = Ask::post("com.atproto.server.createAccount", r#"{"handle":"carol.pds.test","email":"c@example.com"}"#);
    let walked = walk(&world, &up, |_, _| {
        go(&world, &rename(&token, "carol.pds.test")).is(400, "HandleNotAvailable", "Handle already taken: carol.pds.test");
        Act::Go
    });
    walked.reply.ok();
}

#[test]
fn somebody_takes_the_handle_without_a_hold() {
    // Such as another program, or a mistake of ours: the batch expects the row, so nobody loses a handle that they have, not even one that they got after
    // the last look at it.
    for nth in 0..2 {
        let world = World::new();
        let server = world.server.clone();
        let take = move || {
            let mut batch = crate::hose::batch();
            batch.meta.push((0, b"h/carol.pds.test".to_vec(), Some(b"\0\0\0\x63did:plc:somebody".to_vec())));
            assert!(server.store.submit(batch).is_ok());
        };
        let (_, did, token) = someone(&world, "alice");
        let walked = walk(&world, &rename(&token, "carol.pds.test"), |_, stop| {
            match (stop.is_post(), nth) {
                (false, _) => {}
                (true, 0) => take(),
                (true, nth) => world.server.store.standin_after_view(nth, Box::new(take.clone())),
            }
            Act::Go
        });
        walked.reply.is(400, "HandleNotAvailable", "Handle already taken: carol.pds.test");
        assert_eq!((handle_of(&world, &did).as_str(), row(&world, 0, b"h/carol.pds.test").unwrap().len()), ("alice.pds.test", 20), "{nth}");
    }
}

#[test]
fn an_account_changes_its_identity_once_at_a_time() {
    let world = World::new();
    let (_, did, token) = someone(&world, "alice");
    let busy = "Another request is changing the identity of this account";
    let submission = next(&world, &did, &[]);
    let walked = walk(&world, &rename(&token, "carol.pds.test"), |_, _| {
        for ask in [rename(&token, "dave.pds.test"), submit(&token, &submission)] {
            let second = walk(&world, &ask, |_, _| Act::Go);
            second.reply.is(400, "InvalidRequest", busy);
            assert!(second.stops.is_empty());
        }
        Act::Go
    });
    done(&walked.reply);
    let submission = next(&world, &did, &[]);
    let walked = walk(&world, &submit(&token, &submission), |_, _| {
        let second = walk(&world, &rename(&token, "dave.pds.test"), |_, _| Act::Go);
        second.reply.is(400, "InvalidRequest", busy);
        Act::Go
    });
    done(&walked.reply);
    assert_eq!((operations(&world, &did).len(), world.server.holds.count()), (3, 0));
}

// ---- A signature

#[test]
fn we_sign_what_follows_on_the_last_operation() {
    let world = World::new();
    let (_, did, token) = someone(&world, "alice");
    let mine = key(9).public().to_did_key();
    let first = last(&world, &did);
    let words = code(&world, &token);
    let edits = format!(
        r#","rotationKeys":["{mine}"],"alsoKnownAs":["at://alice.zz"],"verificationMethods":{{"atproto":"{mine}"}},"services":{{"atproto_pds":{{"type":"AtprotoPersonalDataServer","endpoint":"https://other.zz"}}}}"#
    );
    let walked = walk(&world, &sign(&token, &words, &edits), |_, _| Act::Go);
    assert_eq!(walked.names(), ["GET plc.test"]);
    let operation = dig(&walked.reply.ok().json(), "operation").unwrap();
    // It is all that was asked for, and the directory would take it.
    assert_eq!(text(&operation, "prev"), cid_of(&first));
    assert!(super::steps::check_update(&operations(&world, &did), &operation).is_ok());
    assert_eq!((names(&operation), text(&operation, "rotationKeys/0")), (vec!["at://alice.zz".to_string()], mine.clone()));
    assert!(text(&operation, "verificationMethods/atproto") == mine && dig(&operation, "verificationMethods/atproto_kem").is_none());
    assert_eq!(text(&operation, "services/atproto_pds/endpoint"), "https://other.zz");
    // But it doesn't have it, and nobody else hears of it.
    assert_eq!(operations(&world, &did).len(), 1);

    // What isn't named stays as it is.
    let words = code(&world, &token);
    let same = dig(&go(&world, &sign(&token, &words, "")).ok().json(), "operation").unwrap();
    for name in ["rotationKeys", "alsoKnownAs", "verificationMethods", "services"] {
        assert!(same.get(name) == first.get(name), "{name}");
    }
    let refused = |more: &str, name: &str| {
        let walked = walk(&world, &sign(&token, &code(&world, &token), more), |_, _| Act::Go);
        walked.reply.is(400, "InvalidRequest", &format!("{name} isn't as an operation has it"));
        assert!(walked.stops.is_empty());
    };
    refused(r#","verificationMethods":{"atproto":7}"#, "verificationMethods");
    refused(r#","services":{"atproto_pds":{"type":"a"}}"#, "services");
    refused(r#","services":{"atproto_pds":{"type":"a","endpoint":"b","more":"c"}}"#, "services");
}

/// The directory takes an operation that leaves nobody who can change the DID, and one that names a key twice. With what we sign somebody could go there without us, and nobody could mend it. The code stays good.
#[test]
fn nothing_is_signed_that_leaves_nobody() {
    let world = World::new();
    let (_, did, token) = someone(&world, "alice");
    let words = code(&world, &token);
    let own = ours().public().to_did_key();
    let p256 = SecretKey::from_bytes(Curve::P256, &[9; 32]).unwrap().public().to_did_key();
    let many: Vec<String> = (1..12).map(|number| key(number).public().to_did_key()).collect();
    let list = |keys: &[&str]| written(&texts(keys));
    let of = |keys: &[String]| list(&keys.iter().map(String::as_str).collect::<Vec<_>>());
    let message = "rotationKeys has to have one to ten different keys, each a did:key of secp256k1 or P-256. With none nobody could ever change this DID again";
    for keys in [list(&[]), list(&[&own, &own]), list(&["did:key:zThief"]), list(&[&own, "did:web:a.zz"]), list(&[&own["did:key:".len()..]]), of(&many)] {
        let walked = walk(&world, &sign(&token, &words, &format!(r#","rotationKeys":{keys}"#)), |_, _| Act::Go);
        walked.reply.is(400, "InvalidRequest", message);
        assert!(walked.stops.is_empty(), "{keys}");
    }
    // A key of the owner's own, of the other curve, before ours. That is how a recovery key gets there later.
    let signed = go(&world, &sign(&token, &words, &format!(r#","rotationKeys":{}"#, list(&[&p256, &own])))).ok();
    let operation = dig(&signed.json(), "operation").unwrap();
    done(&go(&world, &submit(&token, &operation)));
    assert_eq!([text(&last(&world, &did), "rotationKeys/0"), text(&last(&world, &did), "rotationKeys/1")], [p256.clone(), own.clone()]);
    // It counts for more than ours, and its next operation is as good. After that ours follows on it, and takes the key away again.
    let theirs = next(&world, &did, &[("alsoKnownAs", texts(&["at://alice.pds.test", "https://alice.zz"]))]);
    let theirs = signed_anew(&theirs, &[], &SecretKey::from_bytes(Curve::P256, &[9; 32]).unwrap());
    done(&go(&world, &submit(&token, &theirs)));
    let words = code(&world, &token);
    let signed = go(&world, &sign(&token, &words, &format!(r#","rotationKeys":{}"#, list(&[&own])))).ok();
    done(&go(&world, &submit(&token, &dig(&signed.json(), "operation").unwrap())));
    assert_eq!(names(&last(&world, &did)), ["at://alice.pds.test", "https://alice.zz"]);
    let Some(Json::Array(keys)) = last(&world, &did).get("rotationKeys").cloned() else { panic!("no keys") };
    assert_eq!(keys.len(), 1);
    // As many as the directory takes
    let words = code(&world, &token);
    go(&world, &sign(&token, &words, &format!(r#","rotationKeys":{}"#, of(&many[..10])))).ok();
}

/// No name is there twice, as the directory takes none twice.
#[test]
fn a_name_that_the_did_has_already_behind_another() {
    let world = World::new();
    let (_, did, token) = someone(&world, "alice");
    let given = ["https://alice.zz", "at://alice.pds.test", "at://carol.pds.test", "at://second.zz"];
    put_last(&world, &did, next(&world, &did, &[("alsoKnownAs", texts(&given))]));
    done(&go(&world, &rename(&token, "carol.pds.test")));
    assert_eq!(names(&last(&world, &did)), ["https://alice.zz", "at://carol.pds.test", "at://second.zz"]);
}

#[test]
fn a_code_gives_one_signature() {
    let world = World::new();
    let (_, did, token) = someone(&world, "alice");
    no_code(&go(&world, &sign(&token, "AAAAA-AAAAA", "")));
    go(&world, &sign(&token, "", "")).is(400, "InvalidRequest", "email confirmation token required to sign PLC operations");
    let words = code(&world, &token);
    // Many have it at once, and all of them have the directory's answer.
    let asks: Vec<Ask> = (0..20).map(|number| sign(&token, &words, &format!(r#","alsoKnownAs":["at://a{number}.zz"]"#))).collect();
    let mut jobs: Vec<server::Job> = asks.iter().map(|ask| ready(&world, ask, 1)).collect();
    let replies: Vec<Reply> = std::thread::scope(|scope| {
        let all: Vec<_> = jobs.iter_mut().map(|job| scope.spawn(|| walk_job(&world, job, |_, _| Act::Go).reply)).collect();
        all.into_iter().map(|one| one.join().unwrap()).collect()
    });
    let (good, bad): (Vec<&Reply>, Vec<&Reply>) = replies.iter().partition(|reply| reply.status == 200);
    assert_eq!(good.len(), 1);
    bad.into_iter().for_each(no_code);
    no_code(&go(&world, &sign(&token, &words, "")));

    // The next mail has the same one, until its time is over.
    let old = code(&world, &token);
    assert_ne!(old, words);
    let number = world.server.store.account(&did).unwrap();
    age(&world, number, "m/plc", 2 * MINUTE);
    assert_eq!(code(&world, &token), old);
    age(&world, number, "m/plc", 15 * MINUTE + 1);
    let new = code(&world, &token);
    no_code(&go(&world, &sign(&token, &old, "")));
    age(&world, number, "m/plc", 15 * MINUTE + 1);
    go(&world, &sign(&token, &new, "")).is(400, "ExpiredToken", "Token is expired");
    // And each is for its own purpose, and its own account.
    done(&go(&world, &Ask::poke("com.atproto.server.requestAccountDelete").bearer(&token)));
    let other = mailed(&world, "account deletion");
    let mine = code(&world, &token);
    no_code(&go(&world, &sign(&token, &other, "")));
    let (_, _, bob) = someone(&world, "bob");
    code(&world, &bob);
    no_code(&go(&world, &sign(&bob, &mine, "")));
    go(&world, &sign(&token, &mine, "")).ok();
}

/// A signature lasts, so the session has to be good at the moment in which it is given.
#[test]
fn a_session_that_ends_right_before_the_signature() {
    for is_reset in [true, false] {
        let world = World::new();
        let (_, did, token) = someone(&world, "alice");
        let words = code(&world, &token);
        let end = if is_reset {
            go(&world, &request_reset("alice@example.com")).ok();
            reset(&mailed(&world, "password reset"), "new-pass")
        } else {
            order(&did, DOWN)
        };
        let ends = ready(&world, &end, is_reset as usize);
        meanwhile_job(&world, ends, 0);
        let reply = go(&world, &sign(&token, &words, ""));
        if is_reset {
            reply.is(400, "ExpiredToken", "Token has been revoked");
        } else {
            reply.is(401, "AccountTakedown", "Account has been taken down");
        }
        // The owner can still use it.
        if is_reset {
            let session = go(&world, &sign_in("alice.pds.test", "new-pass")).ok().at("accessJwt");
            go(&world, &sign(&session, &words, "")).ok();
        }
    }
}

#[test]
fn nobody_guesses_a_code() {
    // Whoever stole a session has ten guesses in all, however many ask at once and from wherever.
    let world = World::new();
    let (_, _, token) = someone(&world, "alice");
    let words = code(&world, &token);
    let wrong = |number: usize| {
        let letters: String = (0..10).map(|at| (b'A' + (number >> at & 1) as u8) as char).collect();
        let mut ask = sign(&token, &format!("{}-{}", &letters[..5], &letters[5..]), "");
        ask.ip = format!("192.0.2.{}", number % 200 + 1);
        ask
    };
    let asks: Vec<Ask> = (0..64).map(wrong).collect();
    std::thread::scope(|scope| {
        for ask in &asks {
            scope.spawn(|| assert_eq!(go(&world, ask).status, 400));
        }
    });
    go(&world, &sign(&token, &words, "")).is(400, "ExpiredToken", "Token is expired");
    rest(&world);
    let words = code(&world, &token);
    go(&world, &sign(&token, &words, "")).ok();
}

#[test]
fn a_directory_that_fails_leaves_the_code() {
    let world = World::new();
    let (_, did, token) = someone(&world, "alice");
    let words = code(&world, &token);
    for answer in [Err(Failure::Other), fetched(500, "oh"), fetched(200, "{}"), fetched(200, "null"), fetched(404, r#"{"message":"DID not registered"}"#)] {
        let walked = walk(&world, &sign(&token, &words, ""), |_, _| Act::Answer(answer.clone()));
        assert_ne!(walked.reply.status, 200);
        assert!(!walked.reply.has("operation"));
    }
    // An operation that says more than we know has a CID that we can't give.
    let Json::Object(mut members) = last(&world, &did) else { unreachable!() };
    members.push(("more".into(), Json::Null));
    let more = written(&Json::Object(members));
    let walked = walk(&world, &sign(&token, &words, ""), |_, _| Act::Answer(fetched(200, &more)));
    assert_eq!(walked.reply.status, 500, "{}", walked.reply.text());
    go(&world, &sign(&token, &words, "")).ok();
}

#[test]
fn a_did_that_ended_stays_so() {
    let world = World::new();
    let (_, did, token) = someone(&world, "alice");
    let end = json(&format!(r#"{{"type":"plc_tombstone","prev":"{}"}}"#, cid_of(&last(&world, &did))));
    put_last(&world, &did, signed_anew(&end, &[], &ours()));
    let words = code(&world, &token);
    for ask in [rename(&token, "carol.pds.test"), sign(&token, &words, "")] {
        let walked = walk(&world, &ask, |_, _| Act::Go);
        walked.reply.is(400, "InvalidRequest", "Did is tombstoned");
        assert!(walked.posts().is_empty());
    }
}

/// Whoever wants to leave a server that sends no mails hears so, and what they can do instead.
#[test]
fn a_code_that_never_comes() {
    let world = World::with(|config| config.mail_from = None);
    let (_, did, token) = someone(&world, "alice");
    let walked = walk(&world, &Ask::poke(REQUEST).bearer(&token), |_, _| Act::Go);
    walked.reply.is(400, "InvalidRequest", "This server sends no mails, so nobody can get a code from it. Its operator can put a key of yours into your DID instead, and with that you can move");
    assert_eq!((walked.stops.len(), row(&world, world.server.store.account(&did).unwrap(), b"m/plc")), (0, None));
}

#[test]
fn the_mail_goes_to_the_owner() {
    let world = World::new();
    let (_, did, token) = someone(&world, "alice");
    code(&world, &token);
    assert_eq!(text(world.net.lock().unwrap().mails.last().unwrap(), "to"), "alice@example.com");
    // No code is kept for a mail that didn't go out.
    let number = world.server.store.account(&did).unwrap();
    super::steps::put(&world, number, vec![(b"m/plc".to_vec(), None)]);
    rest(&world);
    let walked = walk(&world, &Ask::poke(REQUEST).bearer(&token), |_, _| Act::Answer(fetched(502, "")));
    assert_eq!((walked.reply.status, row(&world, number, b"m/plc")), (500, None));
    change(&world, &did, |account| account.email = None);
    let walked = walk(&world, &Ask::poke(REQUEST).bearer(&token), |_, _| Act::Go);
    walked.reply.is(400, "InvalidRequest", "account does not have an email address");
    assert!(walked.stops.is_empty());
}

// ---- An operation that somebody sends

#[test]
fn an_operation_that_leaves_the_account_here_goes_on() {
    let world = World::new();
    let (_, did, token) = someone(&world, "alice");
    let from = world.events().len();
    // The owner puts a key of their own before ours, and signs with it from then on.
    let keys = [key(9).public().to_did_key(), ours().public().to_did_key()];
    let keys = texts(&[&keys[0], &keys[1]]);
    let operation = next(&world, &did, &[("rotationKeys", keys)]);
    let walked = walk(&world, &submit(&token, &operation), |_, _| Act::Go);
    done(&walked.reply);
    assert_eq!(walked.names(), ["POST plc.test"]);
    assert_eq!(cid_of(&last(&world, &did)), cid_of(&operation), "it is sent as it came");
    let second = signed_anew(&operation, &[("prev", Json::Text(cid_of(&operation)))], &key(9));
    done(&go(&world, &submit(&token, &second)));
    assert_eq!(cid_of(&last(&world, &did)), cid_of(&second));
    // The event names no handle, so whoever hears it looks into the directory.
    assert_eq!(news(&world, &did, from), ["#identity none", "#identity none"]);
    // The same again follows on nothing, and the directory says so.
    go(&world, &submit(&token, &second)).is(400, "InvalidRequest", "Operations not correctly ordered");
    assert_eq!(news(&world, &did, from).len(), 2);
}

/// Nobody hears of an identity after they heard that the account is deleted.
#[test]
fn an_account_that_is_deleted_after_the_directory_has_the_operation() {
    let world = World::new();
    let (_, did, token) = someone(&world, "alice");
    let operation = next(&world, &did, &[("alsoKnownAs", texts(&["at://alice.pds.test", "at://alice.example.com"]))]);
    go(&world, &Ask::poke("com.atproto.server.requestAccountDelete").bearer(&token)).ok();
    let words = mailed(&world, "account deletion");
    let delete = Ask::post("com.atproto.server.deleteAccount", &format!(r#"{{"did":"{did}","password":"alice-pass","token":"{words}"}}"#));
    let mut delete = Some(ready(&world, &delete, 1));
    let walked = walk(&world, &submit(&token, &operation), |_, stop| {
        if stop.is_post() {
            meanwhile_job(&world, delete.take().unwrap(), 0);
        }
        Act::Go
    });
    walked.reply.is(403, "AccountNotFound", "Account not found");
    assert!(world.server.store.account(&did).is_none());
    assert_eq!(cid_of(&last(&world, &did)), cid_of(&operation));
    // The deletion took all events from before with it.
    assert_eq!(news(&world, &did, 0), ["#account deleted"]);
}

#[test]
fn an_operation_that_takes_the_did_away_does_not() {
    let world = World::new();
    let (_, did, token) = someone(&world, "alice");
    let (_, bob, _) = someone(&world, "bob");
    let mine = key(9).public().to_did_key();
    let first = last(&world, &did);
    let with = |name: &str, path: &str, value: &str| {
        let Some(Json::Object(mut members)) = first.get(name).cloned() else { panic!() };
        members.retain(|member| member.0 != path);
        if !value.is_empty() {
            members.push((path.to_string(), if value.starts_with('{') { json(value) } else { Json::Text(value.into()) }));
        }
        Json::Object(members)
    };
    let service = |kind: &str, endpoint: &str| with("services", "atproto_pds", &format!(r#"{{"type":"{kind}","endpoint":"{endpoint}"}}"#));
    let home = "AtprotoPersonalDataServer";
    let cases: Vec<(&str, Json, &str, &str)> = vec![
        ("rotationKeys", texts(&[&mine]), "InvalidRequest", "Rotation keys do not include server's rotation key"),
        ("rotationKeys", texts(&[]), "InvalidRequest", "Rotation keys do not include server's rotation key"),
        ("services", service("Other", "https://pds.test"), "InvalidRequest", "Incorrect type on atproto_pds service"),
        ("services", json("{}"), "InvalidRequest", "Incorrect type on atproto_pds service"),
        ("services", service(home, "https://other.zz"), "InvalidRequest", "Incorrect endpoint on atproto_pds service"),
        ("services", service(home, "https://pds.test/"), "InvalidRequest", "Incorrect endpoint on atproto_pds service"),
        ("verificationMethods", with("verificationMethods", "atproto", &mine), "InvalidRequest", "Incorrect signing key"),
        ("verificationMethods", with("verificationMethods", "atproto", ""), "InvalidRequest", "Incorrect signing key"),
        ("verificationMethods", with("verificationMethods", "atproto_kem", &mine), "IncorrectKemKey", "Incorrect KEM key"),
        ("verificationMethods", with("verificationMethods", "atproto_kem", ""), "IncorrectKemKey", "Operation would remove the KEM key"),
        ("alsoKnownAs", texts(&["at://bob.pds.test"]), "InvalidRequest", "Incorrect handle in alsoKnownAs"),
        ("alsoKnownAs", texts(&["at://other.zz", "at://alice.pds.test"]), "InvalidRequest", "Incorrect handle in alsoKnownAs"),
        ("alsoKnownAs", texts(&[]), "InvalidRequest", "Incorrect handle in alsoKnownAs"),
    ];
    let from = world.events().len();
    for (name, value, error, message) in cases {
        let what = format!("{name}: {}", written(&value));
        let walked = walk(&world, &submit(&token, &next(&world, &did, &[(name, value)])), |_, _| Act::Go);
        assert_eq!((walked.reply.at("error").as_str(), walked.reply.at("message").as_str()), (error, message), "{what}");
        assert_eq!((walked.reply.status, walked.posts().len()), (400, 0), "{what}");
    }
    // Somebody else's next operation, which our own key signed, and it is right for them.
    let walked = walk(&world, &submit(&token, &next(&world, &bob, &[])), |_, _| Act::Go);
    walked.reply.is(400, "InvalidRequest", "Incorrect signing key");
    // The end of a DID, and what isn't an operation
    let end = json(&format!(r#"{{"type":"plc_tombstone","prev":"{}"}}"#, cid_of(&first)));
    let more = signed_anew(&next(&world, &did, &[]), &[("more", Json::Null)], &ours());
    for operation in [signed_anew(&end, &[], &ours()), more, json("{}"), json("[]"), json("7"), json(r#"{"type":"create"}"#)] {
        let walked = walk(&world, &submit(&token, &operation), |_, _| Act::Go);
        assert_eq!((walked.reply.status, walked.stops.len()), (400, 0), "{}: {}", written(&operation), walked.reply.text());
    }
    // One that a stranger's key signed is the directory's to refuse. It is only ever sent about the DID of the session.
    let forged = signed_anew(&next(&world, &did, &[]), &[], &key(9));
    let walked = walk(&world, &submit(&token, &forged), |_, _| Act::Go);
    walked.reply.is(400, "InvalidRequest", "Invalid signature on op");
    assert!(walked.posts().iter().all(|post| post.url == format!("https://plc.test/{}", did.replace(':', "%3A"))));
    assert_eq!((operations(&world, &did).len(), operations(&world, &bob).len(), news(&world, &did, from).len()), (1, 1, 0));
    assert_eq!(world.server.holds.count(), 0);
}

#[test]
fn a_kem_key_that_was_never_there_may_stay_away() {
    let world = World::new();
    let (_, did, token) = someone(&world, "alice");
    let signing = text(&last(&world, &did), "verificationMethods/atproto");
    let only = json(&format!(r#"{{"atproto":"{signing}"}}"#));
    put_last(&world, &did, next(&world, &did, &[("verificationMethods", only.clone())]));
    done(&go(&world, &submit(&token, &next(&world, &did, &[("verificationMethods", only)]))));
}

#[test]
fn an_answer_that_is_lost_on_the_way_back() {
    for (what, answer, has_it) in failures() {
        let world = World::new();
        let (_, did, token) = someone(&world, "alice");
        let from = world.events().len();
        let operation = next(&world, &did, &[("alsoKnownAs", texts(&["at://alice.pds.test", "at://second.zz"]))]);
        let walked = walk(&world, &submit(&token, &operation), |_, stop| {
            if stop.is_post() && has_it {
                put_last(&world, &did, operation.clone());
            }
            if stop.is_post() { Act::Answer(answer.clone()) } else { Act::Go }
        });
        assert_eq!((walked.reply.status == 200, walked.posts().len()), (has_it, 1), "{what}: {}", walked.reply.text());
        assert_eq!(news(&world, &did, from).len(), usize::from(has_it), "{what}");
    }
}

// ---- Who may do it, and where

#[test]
fn a_server_that_may_not_write_there_does_nothing() {
    let world = World::with(|config| config.plc_writes = false);
    let stranger = Stranger::new(&world, "alice");
    let made = go(&world, &moving(&stranger, "")).ok();
    let (did, token) = (made.at("did"), made.at("accessJwt"));
    let operation = json(r#"{"type":"plc_operation","rotationKeys":[],"alsoKnownAs":[],"verificationMethods":{},"services":{},"prev":null,"sig":""}"#);
    for ask in [rename(&token, "carol.pds.test"), Ask::poke(REQUEST).bearer(&token), sign(&token, "AAAAA-AAAAA", ""), submit(&token, &operation)] {
        let walked = walk(&world, &ask, |_, _| Act::Go);
        walked.reply.is(400, "InvalidRequest", "This server changes no DIDs in the PLC directory");
        assert!(walked.stops.is_empty(), "{}: {:?}", ask.nsid, walked.names());
    }
    assert_eq!((mails(&world), handle_of(&world, &did).as_str()), (0, "alice.pds.test"));
}

/// A session of an account that nobody has signed up for.
fn session_of(did: &str) -> String {
    let now = crate::world::now_ms() / 1000;
    let claims = json(&format!(r#"{{"aud":"did:web:pds.test","sub":"{did}","scope":"com.atproto.access","iat":{now},"exp":{}}}"#, now + 60));
    token::sign_hs256(&hash::HmacKey::new(b"a secret of the tests"), &json(r#"{"typ":"at+jwt","alg":"HS256"}"#), &claims)
}

#[test]
fn a_did_whose_document_is_its_owners() {
    let world = World::new();
    let did = "did:web:alice.zz";
    super::steps::settle_in(&world, did);
    change(&world, did, |account| account.email = Some("alice@example.com".into()));
    let token = session_of(did);
    let not_there = "did:web:alice.zz isn't in the PLC directory, so its owner changes its document";
    for ask in [Ask::poke(REQUEST).bearer(&token), sign(&token, "AAAAA-AAAAA", ""), submit(&token, &json("{}"))] {
        let walked = walk(&world, &ask, |_, _| Act::Go);
        walked.reply.is(400, "InvalidRequest", not_there);
        assert!(walked.stops.is_empty());
    }
    let page = |handle: &str| Ok((200, format!(r#"{{"id":"{did}","alsoKnownAs":["at://{handle}"]}}"#)));
    let url = "https://alice.zz/.well-known/did.json".to_string();
    // Whatever a stranger has just been told instead of the document, the owner doesn't wait for it to be forgotten.
    for (count, broken) in [Ok((404, String::new())), Ok((301, String::new())), Ok((200, "[]".to_string())), Err(Failure::Unsent)].into_iter().enumerate() {
        world.net.lock().unwrap().pages.insert(url.clone(), broken);
        let look = Ask::get("com.atproto.repo.describeRepo", &format!("repo={did}"));
        for asked in [1, 0] {
            let walked = walk(&world, &look, |_, _| Act::Go);
            assert_eq!((walked.reply.status, walked.names().len()), (400, asked), "{count}");
        }
        let name = format!("carol{count}.pds.test");
        world.net.lock().unwrap().pages.insert(url.clone(), page(&name));
        let walked = walk(&world, &rename(&token, &name), |_, _| Act::Go);
        done(&walked.reply);
        assert_eq!((walked.names(), owner(&world, &name).as_deref()), (vec!["GET alice.zz".to_string()], Some(did)));
    }
    world.net.lock().unwrap().pages.insert(url.clone(), page("other.pds.test"));
    let walked = walk(&world, &rename(&token, "carol.pds.test"), |_, _| Act::Go);
    walked.reply.is(400, "InvalidRequest", "DID is not properly configured for handle");
    world.net.lock().unwrap().pages.insert(url, page("carol.pds.test"));
    let walked = walk(&world, &rename(&token, "carol.pds.test"), |_, _| Act::Go);
    done(&walked.reply);
    assert_eq!((walked.names(), owner(&world, "carol.pds.test").as_deref()), (vec!["GET alice.zz".to_string()], Some(did)));
}

#[test]
fn an_older_document_does_for_all_but_a_new_name() {
    let world = World::new();
    let did = "did:web:alice.zz";
    super::steps::settle_in(&world, did);
    let token = session_of(did);
    let session = Ask::get("com.atproto.server.getSession", "").bearer(&token);
    let body = format!(r#"{{"id":"{did}"}}"#).into_bytes();
    let two_hours_ago = Fetched { status: 200, mime: "application/json".to_string(), etag: String::new(), body, at: crate::world::now_ms() - 120 * MINUTE };
    assert!(walk(&world, &session, |_, _| Act::Answer(Ok(two_hours_ago.clone()))).reply.ok().has("didDoc"));
    // Nobody can say now what it says, so the name can't change. That is no reason to go without the one that is two hours old.
    let walked = walk(&world, &rename(&token, "dave.pds.test"), |_, _| Act::Answer(fetched(301, "")));
    walked.reply.is(500, "InternalServerError", "Internal Server Error");
    for count in [1, 0] {
        let walked = walk(&world, &session, |_, _| Act::Answer(fetched(301, "")));
        assert_eq!(walked.names().len(), count);
        assert!(walked.reply.ok().has("didDoc"));
    }
}

#[test]
fn an_account_that_is_off_or_down() {
    let world = World::new();
    let (_, did, token) = someone(&world, "alice");
    change(&world, &did, |account| account.deactivated = Some(1));
    // One that has just moved here isn't on yet, and may have another name here.
    done(&go(&world, &rename(&token, "carol.pds.test")));
    let words = code(&world, &token);
    go(&world, &sign(&token, &words, "")).ok();
    // Whoever is taken down can still leave, but gets no other name.
    let words = code(&world, &token);
    change(&world, &did, |account| account.takedown = Some("case".into()));
    go(&world, &rename(&token, "dave.pds.test")).is(401, "AccountTakedown", "Account has been taken down");
    go(&world, &sign(&token, &words, "")).ok();
    change(&world, &did, |account| account.takedown = None);
    // An account that is gone has no more events, wherever the request is by then.
    for nth in 0..2 {
        let world = World::new();
        let (_, did, token) = someone(&world, "alice");
        let (server, number) = (world.server.clone(), world.server.store.account(&did).unwrap());
        let end = move || {
            let mut batch = crate::hose::batch();
            batch.deletions.push(number);
            batch.meta.push((0, b"h/alice.pds.test".to_vec(), None));
            assert!(server.store.submit(batch).is_ok());
        };
        let walked = walk(&world, &submit(&token, &next(&world, &did, &[])), |_, _| {
            if nth == 0 { end() } else { world.server.store.standin_after_view(nth, Box::new(end.clone())) }
            Act::Go
        });
        walked.reply.is(403, "AccountNotFound", "Account not found");
        // The others went with it.
        assert!(world.events().is_empty(), "{nth}");
    }
}

#[test]
fn whoever_moves_here_may_have_a_handle_of_theirs_at_once() {
    // The DID was made elsewhere, and its last operation has the old form.
    let world = World::new();
    let stranger = Stranger::new(&world, "alice");
    let made = go(&world, &moving(&stranger, r#""handle":"alice.pds.test""#)).ok();
    let theirs = stranger.key.public().to_did_key();
    let first = json(&format!(
        r#"{{"type":"create","signingKey":"{theirs}","recoveryKey":"{}","handle":"alice.old.zz","service":"old.zz","prev":null}}"#,
        ours().public().to_did_key()
    ));
    let elsewhere = signed_anew(&first, &[], &stranger.key);
    let first = signed_anew(&first, &[("service", Json::Text("pds.test".into()))], &stranger.key);
    let token = made.at("accessJwt");
    // As long as the DID says that the account lives elsewhere, its handle is that server's to change, also if our key could.
    world.net.lock().unwrap().plc.insert(stranger.did.clone(), vec![elsewhere]);
    let walked = walk(&world, &rename(&token, "carol.pds.test"), |_, _| Act::Go);
    walked.reply.is(400, "InvalidRequest", "This account's DID names another server, https://old.zz, so its handle is changed there");
    assert_eq!((walked.names(), handle_of(&world, &stranger.did).as_str()), (vec!["GET plc.test".to_string()], "alice.pds.test"));
    world.net.lock().unwrap().plc.insert(stranger.did.clone(), vec![first.clone()]);
    let walked = walk(&world, &rename(&token, "carol.pds.test"), |_, stop| match stop {
        Stop::Fetch(question) if question.is_post => {
            let sent = json(std::str::from_utf8(&question.body).unwrap());
            assert_eq!((names(&sent), text(&sent, "prev")), (vec!["at://carol.pds.test".to_string()], cid_of(&first)));
            assert_eq!(text(&sent, "services/atproto_pds/endpoint"), "https://pds.test");
            assert_eq!((text(&sent, "rotationKeys/0"), text(&sent, "rotationKeys/1")), (ours().public().to_did_key(), theirs.clone()));
            assert_eq!(text(&sent, "verificationMethods/atproto"), theirs);
            Act::Answer(fetched(200, ""))
        }
        _ => Act::Go,
    });
    done(&walked.reply);
}

#[test]
fn a_job_that_ends_lets_others_on() {
    // Whoever holds an identity loses it with their request, whatever becomes of that.
    let world = World::new();
    let (_, _, token) = someone(&world, "alice");
    let mut job = rename(&token, "carol.pds.test").job();
    assert!(matches!(job.run(&world.server, Reads::Cached), Step::Fetch(_)));
    assert_eq!(world.server.holds.count(), 2);
    drop(job);
    assert_eq!(world.server.holds.count(), 0);
    let made = account(&world, "carol");
    assert_eq!(made.at("handle"), "carol.pds.test");
}
