//! com.atproto.server.createAccount, and above all: which DIDs it tombstones.

use super::invites::invite;
use super::orphans::{orphans, settle};
use super::steps::{Act, Stop, Stranger, fetched, put, row, rows, settle_in, somebodys, text, walk};
use crate::world::{Ask, World, dig, now_ms};
use curve::{Curve, SecretKey};
use server::Failure;
use std::sync::atomic::{AtomicU32, Ordering};

const CREATE: &str = "com.atproto.server.createAccount";
const ALICE: &str = r#"{"handle":"alice.pds.test","email":"alice@example.com","password":"alice-pass"}"#;

/// `ALICE` with other members, or with some of them changed.
pub fn alice(more: &str) -> Ask {
    let Ok(json::Json::Object(mut members)) = json::parse(ALICE.as_bytes(), &cbor::Limits::RECORD) else { unreachable!() };
    let Ok(json::Json::Object(more)) = json::parse(format!("{{{more}}}").as_bytes(), &cbor::Limits::RECORD) else {
        panic!("not JSON: {more}")
    };
    for (name, value) in more {
        members.retain(|member| member.0 != name);
        members.push((name, value));
    }
    let mut body = Vec::new();
    json::write(&json::Json::Object(members), &mut body);
    Ask::post(CREATE, std::str::from_utf8(&body).unwrap())
}

/// Alice, with a DID of her own.
pub fn moving(stranger: &Stranger, more: &str) -> Ask {
    let did = format!(r#""did":"{}""#, stranger.did);
    alice(&if more.is_empty() { did } else { format!("{did},{more}") }).bearer(&stranger.token(CREATE))
}

// ---- Whatever goes wrong

const TROUBLES: [&str; 14] = [
    "none", "refused", "full", "1 conflict", "8 conflicts", "41 conflicts", "cold", "handle taken", "email taken", "unreachable", "500",
    "404", "410", "nonsense",
];

/// Lets this happen at a stop. `None`: it can't.
fn happen(world: &World, trouble: &str, stop: &Stop) -> Option<Act> {
    let store = &world.server.store;
    let is_fetch = matches!(stop, Stop::Fetch(_));
    let taken = |key: &str| put(world, 0, vec![(key.as_bytes().to_vec(), Some(somebodys(world)))]);
    match trouble {
        "none" => {}
        "refused" => return if *stop == Stop::Cold { None } else { Some(Act::Refuse) },
        "full" => store.standin_full(true),
        "cold" => store.standin_cold(0),
        "handle taken" => taken("h/alice.pds.test"),
        "email taken" => taken("e/alice@example.com"),
        "unreachable" if is_fetch => return Some(Act::Answer(Err(Failure::Other))),
        "nonsense" if is_fetch => return Some(Act::Answer(fetched(200, "{"))),
        "500" | "404" | "410" if is_fetch => return Some(Act::Answer(fetched(trouble.parse().unwrap(), "{}"))),
        "unreachable" | "nonsense" | "500" | "404" | "410" => return None,
        conflicts => store.standin_conflicts(conflicts.split(' ').next().unwrap().parse().unwrap()),
    }
    Some(Act::Go)
}

/// All operations of all DIDs that the directory heard of.
pub fn operations(world: &World) -> Vec<(String, String)> {
    let net = world.net.lock().unwrap();
    net.plc.iter().filter(|entry| !entry.1.is_empty()).map(|(did, _)| (did.clone(), net.operations(did))).collect()
}

/// What must be true after any sign-up that this server made a DID for: a DID has an account, or it ended, and there is nothing
/// left to do about it.
#[track_caller]
pub fn assert_settled(world: &World, what: &str) {
    for (did, operations) in operations(world) {
        let expected = if world.server.store.account(&did).is_some() { "plc_operation" } else { "plc_operation plc_tombstone" };
        assert_eq!(operations, expected, "{did} after {what}");
    }
    assert_eq!(world.server.holds.count(), 0, "after {what}");
    assert!(orphans(world).is_empty(), "after {what}");
}

#[test]
fn a_did_that_we_made_ends_exactly_if_the_account_does_not_come() {
    let usual = walk(&World::new(), &alice(""), |_, _| Act::Go);
    assert_eq!(usual.names(), ["make", "POST plc.test", "GET plc.test"]);
    let mut tombstones = 0;
    for at in 0..usual.stops.len() {
        for trouble in TROUBLES {
            let what = format!("{trouble} at {}", usual.names()[at]);
            let world = World::new();
            let mut is_possible = true;
            let walked = walk(&world, &alice(""), |number, stop| {
                if number != at {
                    return Act::Go;
                }
                happen(&world, trouble, stop).unwrap_or_else(|| {
                    is_possible = false;
                    Act::Go
                })
            });
            let reply = &walked.reply;
            if !is_possible {
                assert_eq!(reply.status, 200);
                continue;
            }
            let (is_post, is_get) = (at == 1, at == 2);
            match trouble {
                "none" | "1 conflict" | "8 conflicts" | "cold" => assert_eq!(reply.status, 200, "{what}: {}", reply.text()),
                "refused" | "full" | "41 conflicts" => reply.is(503, "NotEnoughResources", "Not Enough Resources"),
                "handle taken" => reply.is(400, "InvalidRequest", "Handle already taken: alice.pds.test"),
                "email taken" => reply.is(400, "InvalidRequest", "Email already taken: alice@example.com"),
                // An answer of 200 is enough from the directory.
                "nonsense" if is_post => assert_eq!(reply.status, 200, "{what}"),
                _ if is_post => reply.is(500, "InternalServerError", "Internal Server Error"),
                // The answer goes without the document.
                _ => {
                    assert!(is_get);
                    assert_eq!(reply.status, 200, "{what}: {}", reply.text());
                    assert!(!reply.has("didDoc"));
                }
            }

            let posts = walked.posts().len();
            if is_post && trouble == "nonsense" {
                // The directory of the test doesn't know of what it was made to take.
                assert_eq!(posts, 1);
                continue;
            }
            // Whether the directory has the DID: the job got as far as the POST, and nobody answered in the directory's place.
            let is_told = !matches!(trouble, "refused" | "unreachable" | "500" | "404" | "410");
            let is_made = posts > 0 && (!is_post || is_told);
            let ends = is_made && reply.status != 200;
            assert_eq!(posts, usize::from(at > 0 || is_made) + usize::from(ends), "{what}");
            if is_post && matches!(trouble, "unreachable" | "500") || is_made && trouble == "full" {
                // The directory may have it, or the store didn't take it that the DID has ended.
                assert_eq!(orphans(&world).len(), 1, "{what}");
                settle(&world);
            }
            assert_settled(&world, &what);
            assert_eq!(operations(&world).len(), usize::from(is_made), "{what}");
            tombstones += usize::from(ends);
            if reply.status == 200 {
                assert_eq!(world.server.store.account(&reply.at("did")), Some(1), "{what}");
            } else {
                assert!(rows(&world, 0, "h/").iter().all(|row| row.1.ends_with(b"somebody")), "{what}");
            }

            // Once the trouble is over, the same person can try again.
            if reply.status != 200 && !trouble.ends_with(" taken") {
                world.server.store.standin_full(false);
                world.server.store.standin_conflicts(0);
                assert_eq!(world.account("alice").at("handle"), "alice.pds.test", "{what}");
                assert_settled(&world, &what);
            }
        }
    }
    // A full store and a name that is taken, at the last two, 41 conflicts at any, and a refused GET. A store that is full before
    // the DID's row lets nothing go out.
    assert_eq!(tombstones, 10);
}

#[test]
fn nobody_ends_a_did_whose_operation_was_perhaps_not_taken() {
    // The directory took it, but its answer got lost. The job sends no tombstone, as its operation may
    // still be on its way: orphans.rs has the rest.
    let world = World::new();
    let walked = walk(&world, &alice(""), |_, stop| {
        if !stop.is_post() {
            return Act::Go;
        }
        let Stop::Fetch(question) = stop else { unreachable!() };
        assert!(super::steps::answer(&world, question).is_ok());
        Act::Answer(Err(Failure::Other))
    });
    walked.reply.is(500, "InternalServerError", "Internal Server Error");
    assert_eq!(walked.posts().len(), 1);
    assert_eq!(operations(&world)[0].1, "plc_operation");
    assert_eq!(world.server.holds.count(), 0);
    let left = orphans(&world);
    assert_eq!((left.len(), &left[0].0, left[0].1.is_claimed), (1, &operations(&world)[0].0, true));
}

#[test]
fn a_tombstone_that_fails_changes_no_answer() {
    for answer in [Err(Failure::Other), Err(Failure::NoSuchName), fetched(500, "no"), fetched(409, "")] {
        let world = World::new();
        let mut posts = 0;
        let walked = walk(&world, &alice(""), |_, stop| {
            posts += usize::from(stop.is_post());
            world.server.store.standin_conflicts(if posts == 1 && !stop.is_post() { 99 } else { 0 });
            if stop.is_post() && posts == 2 { Act::Answer(answer.clone()) } else { Act::Go }
        });
        walked.reply.is(503, "NotEnoughResources", "Not Enough Resources");
        assert_eq!(walked.posts().len(), 2);
        assert_eq!(world.server.holds.count(), 0);
        // It is tried again, however late.
        assert!(orphans(&world)[0].1.is_claimed);
    }
    // There was no room to send it.
    let world = World::new();
    let mut posts = 0;
    let walked = walk(&world, &alice(""), |_, stop| {
        posts += usize::from(stop.is_post());
        world.server.store.standin_conflicts(if posts == 1 && !stop.is_post() { 99 } else { 0 });
        if stop.is_post() && posts == 2 { Act::Refuse } else { Act::Go }
    });
    walked.reply.is(503, "NotEnoughResources", "Not Enough Resources");
    assert_eq!(walked.posts().len(), 2);
    assert!(orphans(&world)[0].1.is_claimed);
}

#[test]
fn nobody_ends_a_did_that_somebody_brought() {
    // Under a name of ours, and under one of their own that DNS or their own site gives them
    for (handle, usual) in [
        ("alice.pds.test", vec!["GET plc.test", "make"]),
        ("alice.example.zz", vec!["GET plc.test", "GET egress", "make"]),
        ("alice.other.zz", vec!["GET plc.test", "GET egress", "GET alice.other.zz", "make"]),
    ] {
        let begin = || {
            let world = World::new();
            let stranger = Stranger::new(&world, "alice");
            let mut net = world.net.lock().unwrap();
            let pages = &mut net.pages;
            let record = format!(r#"{{"records":["did={}"]}}"#, stranger.did);
            pages.insert("http://egress/dns/txt?name=_atproto.alice.example.zz".into(), Ok((200, record)));
            pages.insert("http://egress/dns/txt?name=_atproto.alice.other.zz".into(), Ok((200, r#"{"records":[]}"#.into())));
            pages.insert("https://alice.other.zz/.well-known/atproto-did".into(), Ok((200, format!("{}\n", stranger.did))));
            let ask = moving(&stranger, &format!(r#""handle":"{handle}""#));
            drop(net);
            (stranger, ask, world.server.clone(), world)
        };
        let (stranger, ask, server, world) = begin();
        let walked = walk(&world, &ask, |_, _| Act::Go);
        assert_eq!(walked.names(), usual, "{}", walked.reply.text());
        assert_eq!(walked.reply.ok().at("did"), stranger.did);
        assert!(server.store.account(&stranger.did).is_some());

        for at in 0..usual.len() {
            for trouble in TROUBLES {
                let what = format!("{handle}: {trouble} at {}", usual[at]);
                let (stranger, ask, server, world) = begin();
                let walked = walk(&world, &ask, |number, stop| {
                    if number == at { happen(&world, trouble, stop).unwrap_or(Act::Go) } else { Act::Go }
                });
                assert!(walked.posts().is_empty(), "{what}: something was sent to the directory");
                assert!(operations(&world).is_empty(), "{what}");
                assert_eq!(server.holds.count(), 0, "{what}");
                assert_eq!(server.store.account(&stranger.did).is_some(), walked.reply.status == 200, "{what}");
                if matches!(trouble, "refused" | "full" | "41 conflicts") {
                    walked.reply.is(503, "NotEnoughResources", "Not Enough Resources");
                }
            }
        }
        // And if the DID came to have an account here in the meantime
        for at in 0..usual.len() {
            let (stranger, ask, server, world) = begin();
            let other = moving(&stranger, r#""handle":"oscar.pds.test","email":"other@example.com""#);
            let walked = walk(&world, &ask, |number, _| {
                if number == at {
                    walk(&world, &other, |_, _| Act::Go).reply.ok();
                }
                Act::Go
            });
            walked.reply.is(400, "AlreadyExists", "Repo already exists");
            assert!(walked.posts().is_empty());
            assert!(server.store.account(&stranger.did).is_some());
        }
    }
}

// ---- Run again

#[test]
fn every_run_makes_the_same_account() {
    // At each stop nothing is in memory any more, and others wrote something.
    let world = World::new();
    let walked = walk(&world, &alice(""), |_, stop| {
        world.server.store.standin_cold(0);
        if *stop != Stop::Cold {
            world.server.store.standin_conflicts(2);
        }
        Act::Go
    });
    let reply = walked.reply.ok();
    assert_eq!(walked.stops.iter().filter(|stop| **stop != Stop::Cold).count(), 3);
    assert!(walked.stops.contains(&Stop::Cold));
    let did = reply.at("did");
    assert_eq!(operations(&world), [(did.clone(), "plc_operation".to_string())]);

    let number = world.server.store.account(&did).unwrap();
    let operation = world.net.lock().unwrap().plc[&did][0].clone();
    let mut secrets = Vec::new();
    for (name, method, curve) in [("k/sign", "atproto", Curve::K256), ("k/kem", "atproto_kem", Curve::P256)] {
        let key = row(&world, number, name.as_bytes()).unwrap();
        let secret: [u8; 32] = key[1..].try_into().unwrap();
        let public = SecretKey::from_bytes(curve, &secret).unwrap().public().to_did_key();
        assert_eq!(text(&operation, &format!("verificationMethods/{method}")), public);
        secrets.push(secret);
    }
    // One curve's secret would be one of the other's too.
    assert!(secrets[0] != secrets[1]);
    assert_eq!(rows(&world, number, "s/").len(), 1);
    assert_eq!(rows(&world, number, "p/").len(), 1);
    // The session is one that works, and the password too.
    world.ask(&Ask::poke("com.atproto.server.refreshSession").bearer(&reply.at("refreshJwt"))).ok();
    let sign_in = r#"{"identifier":"alice.pds.test","password":"alice-pass"}"#;
    walk(&world, &Ask::post("com.atproto.server.createSession", sign_in), |_, _| Act::Go).reply.ok();
}

// ---- Two at once

#[test]
fn only_one_of_two_goes_to_the_directory() {
    for (other, message) in [
        (r#""email":"other@example.com""#, "Handle already taken: alice.pds.test"),
        (r#""handle":"oscar.pds.test""#, "Email already taken: alice@example.com"),
        (r#""handle":"oscar.pds.test","email":"ALICE@Example.com""#, "Email already taken: ALICE@Example.com"),
    ] {
        let world = World::new();
        let walked = walk(&world, &alice(""), |_, _| {
            // At every stop of the first
            let second = walk(&world, &alice(other), |_, _| panic!("the second needs something"));
            second.reply.is(400, "InvalidRequest", message);
            Act::Go
        });
        walked.reply.ok();
        assert_eq!(world.net.lock().unwrap().plc.len(), 1);
        assert_settled(&world, "two at once");
    }

    // A second one whose email is taken lets the handle go.
    let world = World::new();
    let first = walk(&world, &alice(""), |_, _| {
        let second = alice(r#""handle":"oscar.pds.test""#);
        walk(&world, &second, |_, _| Act::Go).reply.is(400, "InvalidRequest", "Email already taken: alice@example.com");
        assert_eq!(world.server.holds.count(), 2);
        Act::Go
    });
    first.reply.ok();
    world.account("oscar");
}

#[test]
fn many_at_once_leave_no_did_without_an_account() {
    let world = World::new();
    let made = AtomicU32::new(0);
    std::thread::scope(|scope| {
        for thread in 0..4u32 {
            let (world, made) = (&world, &made);
            scope.spawn(move || {
                for round in 0..60u32 {
                    let name = format!("user{}", round / 3);
                    let email = format!("user{}@example.com", (round + thread) / 3);
                    let ask = alice(&format!(r#""handle":"{name}.pds.test","email":"{email}""#));
                    let trouble = (round * 7 + thread * 5) % 11;
                    let walked = walk(world, &ask, |number, _| {
                        std::thread::yield_now();
                        match trouble {
                            1..=3 if number == trouble as usize - 1 => Act::Refuse,
                            4 => {
                                world.server.store.standin_conflicts(1);
                                Act::Go
                            }
                            5 => {
                                world.server.store.standin_cold(0);
                                Act::Go
                            }
                            _ => Act::Go,
                        }
                    });
                    match walked.reply.status {
                        200 => drop(made.fetch_add(1, Ordering::Relaxed)),
                        400 => assert!(walked.reply.at("message").contains(" already taken: "), "{}", walked.reply.text()),
                        503 => {}
                        _ => panic!("{}", walked.reply.text()),
                    }
                }
            });
        }
    });
    assert_settled(&world, "all of it");
    let made = made.into_inner() as usize;
    // How many of the 20 names get through hangs on which thread comes first: once it was 14, mostly more. A few are enough for what follows.
    assert!(made >= 5, "{made}");
    let accounts = world.server.store.accounts_after(None, 1000);
    assert_eq!(accounts.len(), made);
    // Every name leads to one account, and that one has it.
    for (start, count) in [("h/", made), ("e/", made)] {
        let mut owners: Vec<Vec<u8>> = rows(&world, 0, start).into_iter().map(|row| row.1).collect();
        assert_eq!(owners.len(), count);
        owners.sort();
        owners.dedup();
        assert_eq!(owners.len(), count);
    }
}

// ---- Who may sign up

#[test]
fn what_is_refused_and_in_which_order() {
    let world = World::new();
    world.account("bob");
    let long = "x".repeat(257);
    let wide = "\u{1f600}".repeat(128);
    // Each has everything that is wrong with those after it, as far as that can be.
    let cases: Vec<(String, u16, &str, &str)> = vec![
        (r#""plcOp":{},"password":"","email":"x","handle":"bob.pds.test""#.into(), 400, "InvalidRequest", "Unsupported input: \"plcOp\""),
        (format!(r#""password":"{long}","email":"""#), 400, "InvalidRequest", "Password too long. Maximum length is 256 characters."),
        (format!(r#""password":"{wide}x""#), 400, "InvalidRequest", "Password too long. Maximum length is 256 characters."),
        (r#""email":"","handle":"admin.pds.test""#.into(), 400, "InvalidRequest", "Email is required"),
        (r#""email":"nope","handle":"admin.pds.test""#.into(), 400, "InvalidRequest", "This email address is not supported, please use a different email."),
        (r#""email":"a@mailinator.com""#.into(), 400, "InvalidRequest", "This email address is not supported, please use a different email."),
        (r#""handle":"alice.local""#.into(), 400, "InvalidHandle", "Handle TLD is invalid or disallowed"),
        // A slur, which has a dot after it that nobody could have there
        (r#""handle":"kike.x.pds.test""#.into(), 400, "InvalidHandle", "Inappropriate language in handle"),
        (r#""handle":"al.ice.pds.test""#.into(), 400, "InvalidHandle", "Invalid characters in handle"),
        (r#""handle":"al.pds.test""#.into(), 400, "InvalidHandle", "Handle too short"),
        (r#""handle":"abcdefghijklmnopqrs.pds.test""#.into(), 400, "InvalidHandle", "Handle too long"),
        (r#""handle":"admin.pds.test""#.into(), 400, "HandleNotAvailable", "Reserved handle"),
        (r#""handle":"alice.example.zz""#.into(), 400, "UnsupportedDomain", "Not a supported handle domain"),
        (r#""handle":"BOB.pds.test","email":"bob@example.com""#.into(), 400, "InvalidRequest", "Handle already taken: bob.pds.test"),
        (r#""email":"Bob@example.com""#.into(), 400, "InvalidRequest", "Email already taken: Bob@example.com"),
        (r#""did":"did:plc:aaaaaaaaaaaaaaaaaaaaaaaa""#.into(), 401, "AuthenticationRequired", "Missing auth to create account with did: did:plc:aaaaaaaaaaaaaaaaaaaaaaaa"),
        (r#""inviteCode":"nope""#.into(), 400, "InvalidInviteCode", "Provided invite code not available"),
    ];
    for (more, status, name, message) in &cases {
        let walked = walk(&world, &alice(more), |_, stop| panic!("{more}: it asks for {}", stop.name()));
        walked.reply.is(*status, name, message);
        assert_eq!(world.server.holds.count(), 0, "{more}");
    }
    assert_eq!(world.net.lock().unwrap().plc.len(), 1);
    // And just inside the limits
    world.ask(&alice(&format!(r#""password":"{wide}","handle":"abcdefghijklmnopqr.pds.test""#))).ok();
    world.ask(&alice(r#""email":"c@example.com","handle":"abc.pds.test""#)).ok();
}

#[test]
fn only_its_owner_brings_a_did() {
    let world = World::new();
    let (alice_of, mallory) = (Stranger::new(&world, "alice"), Stranger::new(&world, "mallory"));
    let missing = format!("Missing auth to create account with did: {}", alice_of.did);
    let ask = alice(&format!(r#""did":"{}""#, alice_of.did));
    world.ask(&ask).is(401, "AuthenticationRequired", &missing);
    world.ask(&ask.clone().bearer(&mallory.token(CREATE))).is(401, "AuthenticationRequired", &missing);
    let other = alice_of.token("com.atproto.repo.uploadBlob");
    world.ask(&ask.clone().bearer(&other)).is(401, "BadJwtLexiconMethod", &format!("bad jwt lexicon method (\"lxm\"). must match: {CREATE}"));
    assert_eq!(world.server.store.account(&alice_of.did), None);

    let made = world.ask(&ask.clone().bearer(&alice_of.token(CREATE))).ok();
    assert_eq!(made.at("did"), alice_of.did);
    assert_eq!(made.at("didDoc/id"), alice_of.did);
    let number = world.server.store.account(&alice_of.did).unwrap();
    let account = server::Account::read(&row(&world, number, b"a/").unwrap()).unwrap();
    let since = account.deactivated.unwrap();
    assert!(now_ms() - since < 60_000);
    assert_eq!(account.delete_after, Some(since + 3 * 24 * 60 * 60 * 1000));
    // The network hears of it once its owner activates it.
    assert!(world.events().is_empty());
    let session = world.ask(&Ask::get("com.atproto.server.getSession", "").bearer(&made.at("accessJwt"))).ok();
    assert_eq!((session.at("active"), session.at("status")), ("false".into(), "deactivated".into()));

    let again = moving(&alice_of, r#""handle":"alice2.pds.test","email":"alice2@example.com""#);
    world.ask(&again).is(400, "AlreadyExists", "Repo already exists");
    // A token without a DID in the body makes a new one.
    let made = world.ask(&alice(r#""handle":"alice3.pds.test","email":"alice3@example.com""#).bearer(&mallory.token(CREATE))).ok();
    assert!(made.at("did") != mallory.did);
    assert_eq!(world.net.lock().unwrap().operations(&made.at("did")), "plc_operation");
}

#[test]
fn nobody_is_asked_for_a_sign_up_that_can_not_succeed() {
    // Whoever sends a token and a handle chooses two hosts. So all that can be wrong here comes first.
    let world = World::with(|config| config.invite_required = true);
    for (code, left, is_disabled) in [("code", 9, false), ("used", 0, false), ("off", 1, true)] {
        invite(&world, code, left, is_disabled, "admin");
    }
    let bob = Stranger::resident(&world, "bob");
    let taken = somebodys(&world);
    put(&world, 0, vec![(b"h/taken.example.zz".to_vec(), Some(taken.clone())), (b"e/taken@example.com".to_vec(), Some(taken))]);
    let web = "did:web:victim.example.zz";
    let forged = |did: &str| Stranger { did: did.to_string(), key: bob.key.clone() }.token(CREATE);
    let sign_up = |did: &str, name: &str, value: &str| {
        let mut members = vec![("did", did), ("handle", "alice.example.zz"), ("inviteCode", "code")];
        members.retain(|member| member.0 != name);
        members.push((name, value));
        let members: Vec<String> = members.iter().map(|(name, value)| format!(r#""{name}":"{value}""#)).collect();
        alice(&members.join(","))
    };
    let missing = format!("Missing auth to create account with did: {web}");
    let unavailable = "Provided invite code not available";
    let long = "x".repeat(257);
    for (name, value, error, message) in [
        ("inviteCode", "", "InvalidInviteCode", "No invite code provided"),
        ("inviteCode", "nope", "InvalidInviteCode", unavailable),
        ("inviteCode", "used", "InvalidInviteCode", unavailable),
        ("inviteCode", "off", "InvalidInviteCode", unavailable),
        ("password", &long, "InvalidRequest", "Password too long. Maximum length is 256 characters."),
        ("email", "", "InvalidRequest", "Email is required"),
        ("handle", "alice.local", "InvalidHandle", "Handle TLD is invalid or disallowed"),
        ("handle", "taken.example.zz", "InvalidRequest", "Handle already taken: taken.example.zz"),
        ("email", "taken@example.com", "InvalidRequest", "Email already taken: taken@example.com"),
        ("did", "did:web:other.example.zz", "AuthenticationRequired", "Missing auth to create account with did: did:web:other.example.zz"),
    ] {
        let walked = walk(&world, &sign_up(web, name, value).bearer(&forged(web)), |_, stop| panic!("{message}: {}", stop.name()));
        walked.reply.is(if name == "did" { 401 } else { 400 }, error, message);
        assert_eq!(world.server.holds.count(), 0, "{message}");
    }
    let nobody = |ask: &Ask| walk(&world, ask, |_, stop| panic!("somebody is asked: {}", stop.name())).reply;
    let usual = |did: &str| sign_up(did, "inviteCode", "code");
    nobody(&usual(web)).is(401, "AuthenticationRequired", &missing);
    nobody(&usual(web).bearer(&forged(&format!("{web}#atproto_labeler")))).is(401, "AuthenticationRequired", &missing);
    nobody(&usual(&bob.did).bearer(&bob.token(CREATE))).is(400, "AlreadyExists", "Repo already exists");
    // Who wants a new DID, with a token that says nothing
    let new = |more: &str| alice(more).bearer(&forged(web));
    nobody(&new(r#""inviteCode":"nope""#)).is(400, "InvalidInviteCode", unavailable);
    let not_a_key = "Unsupported key type nope: Error: Incorrect prefix for did:key: nope";
    nobody(&new(r#""inviteCode":"code","recoveryKey":"nope""#)).is(400, "InvalidRequest", not_a_key);

    // One that could: first whether the token is theirs, and only then where the handle leads.
    let carol = Stranger::new(&world, "carol");
    let first = [["GET victim.example.zz"].as_slice(), &["GET plc.test", "GET egress", "GET alice.example.zz"]];
    // What was found of the handle then counts for a minute. The document may have come since, and somebody else may have asked too early.
    for (tokens, handles) in [(first[0], first[1]), (first[0], &[]), (first[0], &[])] {
        let walked = walk(&world, &usual(web).bearer(&forged(web)), |_, _| Act::Go);
        walked.reply.is(401, "AuthenticationRequired", "could not resolve iss did");
        assert_eq!(walked.names(), tokens);
        // Nobody hashes a password for them.
        let walked = walk(&world, &usual(&carol.did).bearer(&carol.token(CREATE)), |_, _| Act::Go);
        walked.reply.is(400, "InvalidRequest", "External handle did not resolve to DID");
        assert_eq!(walked.names(), handles);
    }
    assert_eq!(world.server.holds.count(), 0);
    assert_eq!(server::Invite::read(&row(&world, 0, b"i/code").unwrap()).unwrap().left, 9);

    // A token that isn't theirs makes no account, and no DID.
    let walked = walk(&world, &new(r#""inviteCode":"code""#), |_, _| Act::Go);
    walked.reply.is(401, "AuthenticationRequired", "could not resolve iss did");
    let mallory = Stranger { did: carol.did.clone(), key: bob.key.clone() };
    let walked = walk(&world, &sign_up(&carol.did, "handle", "carol.pds.test").bearer(&mallory.token(CREATE)), |_, _| Act::Go);
    walked.reply.is(401, "BadJwtSignature", "jwt signature does not match jwt issuer");
    assert!(operations(&world).is_empty() && world.server.store.account(&carol.did).is_none());
}

#[test]
fn an_upload_asks_only_for_those_who_are_here() {
    // Anybody can send a token in the name of a did:web, and that names a host.
    let world = World::new();
    let method = "com.atproto.repo.uploadBlob";
    let eve = Stranger { did: "did:web:victim.example.zz".into(), key: Stranger::new(&world, "eve").key };
    let ask = Ask::poke(method).bearer(&eve.token(method));
    walk(&world, &ask, |_, stop| panic!("somebody is asked: {}", stop.name())).reply.is(403, "AccountNotFound", "Account not found");
    settle_in(&world, &eve.did);
    let walked = walk(&world, &ask, |_, _| Act::Go);
    walked.reply.is(401, "AuthenticationRequired", "could not resolve iss did");
    assert_eq!(walked.names(), ["GET victim.example.zz"]);
}

#[test]
fn a_recovery_key_that_is_none() {
    // In the words of the reference's crypto package, which the PLC directory passes on.
    let good = "did:key:zQ3shohEB6sBd8nQRog3BWjGpLnhcnAYkMDM6grBEXjqfR9qR";
    let world = World::new();
    for (key, problem) in [
        ("nope", "Incorrect prefix for did:key: nope"),
        ("did:key:", "Incorrect prefix for multikey: "),
        ("did:key:abc", "Incorrect prefix for multikey: abc"),
        ("did:key:z", "Unsupported key type"),
        ("did:key:zabc", "Unsupported key type"),
        ("did:key:z0O", "Non-base58btc character"),
        ("did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK", "Unsupported key type"),
        (&good[..good.len() - 1], "Unsupported key type"),
        (&format!("{good}x"), "Unsupported key type"),
        (&format!(" {good}"), &format!("Incorrect prefix for did:key:  {good}")),
    ] {
        let walked = walk(&world, &alice(&format!(r#""recoveryKey":"{key}""#)), |_, _| panic!("{key}: it needs something"));
        walked.reply.is(400, "InvalidRequest", &format!("Unsupported key type {key}: Error: {problem}"));
    }
    // Nobody looks at it with a DID that somebody brings.
    let stranger = Stranger::new(&world, "alice");
    world.ask(&moving(&stranger, r#""recoveryKey":"nope""#)).ok();
    world.ask(&alice(&format!(r#""recoveryKey":"{good}","handle":"bob.pds.test","email":"bob@example.com""#))).ok();
}

#[test]
fn a_name_from_elsewhere_must_lead_to_the_did() {
    for (records, page, is_theirs) in [
        (r#"{"records":["did=THEIRS"]}"#, Err(Failure::NoSuchName), true),
        (r#"{"records":["did=did:plc:aaaaaaaaaaaaaaaaaaaaaaaa"]}"#, Ok((200, "THEIRS")), false),
        (r#"{"records":[]}"#, Ok((200, "THEIRS")), true),
        (r#"{"records":["did=THEIRS","did=THEIRS"]}"#, Err(Failure::NoSuchName), true),
        (r#"{"records":["did=THEIRS","did=did:plc:aaaaaaaaaaaaaaaaaaaaaaaa"]}"#, Ok((200, "THEIRS")), false),
        (r#"{"records":[]}"#, Ok((200, "<html>")), false),
        (r#"{"records":[]}"#, Err(Failure::Other), false),
    ] {
        let world = World::new();
        let stranger = Stranger::new(&world, "alice");
        let theirs = |text: &str| text.replace("THEIRS", &stranger.did);
        let pages = [
            ("http://egress/dns/txt?name=_atproto.alice.example.zz", Ok((200, theirs(records)))),
            ("https://alice.example.zz/.well-known/atproto-did", page.map(|(status, body)| (status, theirs(body)))),
        ];
        for (url, page) in pages {
            world.net.lock().unwrap().pages.insert(url.into(), page);
        }
        let reply = world.ask(&moving(&stranger, r#""handle":"alice.example.zz""#));
        if is_theirs {
            assert_eq!(reply.ok().at("handle"), "alice.example.zz");
        } else {
            reply.is(400, "InvalidRequest", "External handle did not resolve to DID");
        }
    }
}

#[test]
fn without_a_password_nobody_has_the_address() {
    let world = World::new();
    let ask = Ask::post(CREATE, r#"{"handle":"alice.pds.test","email":"alice@example.com"}"#);
    let walked = walk(&world, &ask, |_, _| Act::Go);
    assert_eq!(walked.names(), ["POST plc.test", "GET plc.test"]);
    let made = walked.reply.ok();
    let session = world.ask(&Ask::get("com.atproto.server.getSession", "").bearer(&made.at("accessJwt"))).ok();
    assert!(!session.has("email"));
    assert!(rows(&world, 0, "e/").is_empty());
    for password in ["", "alice-pass"] {
        let ask = Ask::post("com.atproto.server.createSession", &format!(r#"{{"identifier":"alice.pds.test","password":"{password}"}}"#));
        world.ask(&ask).is(401, "AuthenticationRequired", "Invalid identifier or password");
    }
    // So somebody else can have it, however they write it.
    let made = world.ask(&alice(r#""handle":"Bob.pds.test","email":"ALICE@Example.com""#)).ok();
    let session = world.ask(&Ask::get("com.atproto.server.getSession", "").bearer(&made.at("accessJwt"))).ok();
    assert_eq!((session.at("handle"), session.at("email")), ("bob.pds.test".into(), "alice@example.com".into()));
}

#[test]
fn a_recovery_key_comes_first() {
    let ours = SecretKey::from_bytes(Curve::K256, &[7; 32]).unwrap().public().to_did_key();
    let (own, servers) = (
        SecretKey::from_bytes(Curve::P256, &[8; 32]).unwrap().public().to_did_key(),
        SecretKey::from_bytes(Curve::K256, &[9; 32]).unwrap().public().to_did_key(),
    );
    let world = World::with(|config| config.recovery_key = Some(servers.clone()));
    let made = world.ask(&alice(&format!(r#""recoveryKey":"{own}""#))).ok();
    let operation = world.net.lock().unwrap().plc[&made.at("did")][0].clone();
    let keys: Vec<String> = (0..3).map(|at| text(&operation, &format!("rotationKeys/{at}"))).collect();
    assert_eq!(keys, [own, servers, ours]);
    assert!(dig(&operation, "rotationKeys/3").is_none());
}

/// Handles stand below another name than the server's, and that one is nobody's.
#[test]
fn a_wider_domain_leaves_the_servers_own_name() {
    let world = World::with(|config| {
        config.hostname = "hearth.zone.test".into();
        config.handle_domains = vec![".zone.test".into(), ".other.test".into()];
    });
    let sign_up = |handle: &str| {
        let body = format!(r#"{{"handle":"{handle}","email":"{handle}@example.com","password":"a-pass"}}"#);
        world.ask(&Ask::post("com.atproto.server.createAccount", &body))
    };
    for handle in ["alice.zone.test", "hearth.other.test", "Bob.Zone.test"] {
        sign_up(handle).ok();
    }
    for handle in ["hearth.zone.test", "Hearth.zone.test"] {
        sign_up(handle).is(400, "HandleNotAvailable", "Reserved handle");
    }
    sign_up("carol.hearth.zone.test").is(400, "InvalidHandle", "Invalid characters in handle");
}

/// Whoever brings a DID that atproto doesn't have, or that others would take for somebody else's, hears it before anybody is asked.
#[test]
fn dids_that_no_account_can_have() {
    let world = World::new();
    let key = SecretKey::from_bytes(Curve::K256, &[4; 32]).unwrap();
    for did in [
        "did:key:zQ3shokFTS3brHcDQrn82RUDfCZESWL1ZdCEJwekUDPQiYBme", "did:plc:short", "did:plc:AAAAAAAAAAAAAAAAAAAAAAAA", "did:plc:aaaaaaaaaaaaaaaaaaaaaaa1", "did:web:alice.zz%3A443",
        "did:web:alice.zz%3A8443", "did:web:localhost%3A8443", "did:web:localhost", "did:web:alice.zz:path", "did:web:Alice.zz", "did:web:alice.local", "did:web:alice.onion", "did:web:alice.example",
        "did:web:10.0.0.1", "did:web:alice", "did:web:alice_.zz", "did:web:pds.test",
    ] {
        let walked = walk(&world, &moving(&Stranger { did: did.to_string(), key: key.clone() }, ""), |_, _| Act::Go);
        assert!(walked.stops.is_empty(), "{did}");
        let message = format!("An account can't have this DID: {did}. It has to be a did:plc, or a did:web that is a host's name in small letters, without a port or a path");
        walked.reply.is(400, "InvalidRequest", &message);
    }
    for did in ["did:web:alice.zz", "did:web:a-1.b.zz", "did:web:xn--bcher-kva.zz"] {
        let walked = walk(&world, &moving(&Stranger { did: did.to_string(), key: key.clone() }, ""), |_, _| Act::Go);
        // There is no document, and that is the next thing.
        walked.reply.is(401, "AuthenticationRequired", "could not resolve iss did");
        assert_eq!(walked.names(), [format!("GET {}", &did["did:web:".len()..])]);
    }
}

/// The key that the server signs with is in the DID already, and no key may be there twice.
#[test]
fn a_recovery_key_that_is_there_already() {
    let ours = SecretKey::from_bytes(Curve::K256, &[7; 32]).unwrap().public().to_did_key();
    let kept = SecretKey::from_bytes(Curve::P256, &[8; 32]).unwrap().public().to_did_key();
    let world = World::with(|config| config.recovery_key = Some(kept.clone()));
    let walked = walk(&world, &alice(&format!(r#""recoveryKey":"{ours}""#)), |_, _| Act::Go);
    walked.reply.is(400, "InvalidRequest", "The recovery key is one that this server has. It has to be one of your own");
    assert!(walked.stops.is_empty());
    // The one that the operator keeps elsewhere is there once, whoever names it.
    let walked = walk(&world, &alice(&format!(r#""recoveryKey":"{kept}""#)), |_, _| Act::Go);
    let did = walked.reply.ok().at("did");
    let operation = super::directory::operations(&world, &did).pop().unwrap();
    assert_eq!([text(&operation, "rotationKeys/0"), text(&operation, "rotationKeys/1")], [kept, ours]);
    assert!(dig(&operation, "rotationKeys/2").is_none());
}

/// With domains below one another each handle belongs to the longest that it is below.
#[test]
fn a_domain_below_another() {
    for domains in [[".zz", ".pds.zz"], [".pds.zz", ".zz"]] {
        let world = World::with(|config| config.handle_domains = domains.map(String::from).to_vec());
        let up = |handle: &str, email: &str| walk(&world, &alice(&format!(r#""handle":"{handle}","email":"{email}@example.com""#)), |_, _| Act::Go).reply;
        assert_eq!(up("alice.pds.zz", "a").ok().at("handle"), "alice.pds.zz");
        assert_eq!(up("alice.zz", "b").ok().at("handle"), "alice.zz");
        up("a.b.pds.zz", "c").is(400, "InvalidHandle", "Invalid characters in handle");
        up("a.b.zz", "d").is(400, "InvalidHandle", "Invalid characters in handle");
        up("al.pds.zz", "e").is(400, "InvalidHandle", "Handle too short");
        // A name in letters that aren't ASCII is one like any other here, in the form that DNS has for it.
        assert_eq!(up("XN--bcher-KVA.pds.zz", "f").ok().at("handle"), "xn--bcher-kva.pds.zz");
    }
}
