//! What the server says about itself, whose a handle is, and DID documents that are old, gone or nonsense.

use super::steps::{Act, Stop, Stranger, change, fetched, walk};
use crate::world::{Ask, Reply, World, now_ms, service};
use json::Json;
use server::{Failure, Fetched};

const HOUR: u64 = 60 * 60 * 1000;

#[test]
fn a_server_describes_itself() {
    let world = World::new();
    let ask = Ask::get("com.atproto.server.describeServer", "");
    assert_eq!(
        world.ask(&ask).ok().text(),
        r#"{"did":"did:web:pds.test","availableUserDomains":[".pds.test"],"inviteCodeRequired":false,"blobUploadLimit":100000,"links":{},"contact":{}}"#
    );
    let world = World::with(|config| {
        config.invite_required = true;
        config.privacy_url = Some("https://a.zz/p".into());
        config.terms_url = Some("https://a.zz/t".into());
        config.contact_email = Some("us@a.zz".into());
    });
    assert_eq!(
        world.ask(&ask).ok().text(),
        r#"{"did":"did:web:pds.test","availableUserDomains":[".pds.test"],"inviteCodeRequired":true,"blobUploadLimit":100000,"links":{"privacyPolicy":"https://a.zz/p","termsOfService":"https://a.zz/t"},"contact":{"email":"us@a.zz"}}"#
    );
}

fn resolve(handle: &str) -> Ask {
    Ask::get("com.atproto.identity.resolveHandle", &format!("handle={handle}"))
}

#[test]
fn handles_of_ours() {
    let world = World::new();
    let did = world.account("alice").at("did");
    let asked = world.net.lock().unwrap().asked.len();
    for handle in ["alice.pds.test", "ALICE.pds.test"] {
        assert_eq!(world.ask(&resolve(handle)).ok().at("did"), did);
    }
    let unknown = |handle: &str| world.ask(&resolve(handle)).is(400, "HandleNotFound", "Unable to resolve handle");
    for handle in ["bob.pds.test", "a.b.pds.test", "pds.test", "PDS.test"] {
        unknown(handle);
    }
    change(&world, &did, |account| account.deactivated = Some(1));
    unknown("alice.pds.test");
    change(&world, &did, |account| (account.deactivated, account.takedown) = (None, Some("x".into())));
    unknown("alice.pds.test");
    // Nobody else was asked.
    assert_eq!(world.net.lock().unwrap().asked.len(), asked);
}

#[test]
fn handles_of_others() {
    const DID: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
    const OTHER: &str = "did:web:other.zz";
    let none = || fetched(200, r#"{"records":[]}"#);
    let records = |all: &[&str]| {
        let all: Vec<String> = all.iter().map(|record| format!("\"{record}\"")).collect();
        fetched(200, &format!(r#"{{"records":[{}]}}"#, all.join(",")))
    };
    let away = || Err(Failure::Other);
    // What DNS says, what the site says if it is asked, and whose the handle is
    let cases: Vec<(Result<Fetched, Failure>, Option<Result<Fetched, Failure>>, Option<&str>)> = vec![
        (records(&["did=did:web:other.zz"]), None, Some(OTHER)),
        (records(&["v=spf1", "did=did:web:other.zz", "x did=y"]), None, Some(OTHER)),
        // The record is the last word, also if it isn't a DID.
        (records(&["did=nonsense"]), None, None),
        (records(&["did=did:web:other.zz", "did=did:web:third.zz"]), Some(fetched(200, DID)), Some(DID)),
        (records(&["did="]), Some(fetched(200, DID)), Some(DID)),
        (none(), Some(fetched(200, DID)), Some(DID)),
        (none(), Some(fetched(200, &format!("\u{feff}  {DID} \r\nmore\n"))), Some(DID)),
        // Whatever its status is
        (none(), Some(fetched(404, DID)), Some(DID)),
        (none(), Some(fetched(200, "<!doctype html>")), None),
        (none(), Some(fetched(200, "")), None),
        (none(), Some(fetched(200, &format!("\n{DID}"))), None),
        (none(), Some(fetched(200, &"x".repeat(100_000))), None),
        (none(), Some(Ok(Fetched { status: 200, mime: "application/json".to_string(), body: vec![0xff, 0xfe, 0], at: now_ms() })), None),
        (none(), Some(away()), None),
        (none(), Some(Err(Failure::NoSuchName)), None),
        (Err(Failure::NoSuchName), Some(fetched(200, DID)), Some(DID)),
        (away(), Some(fetched(200, DID)), Some(DID)),
        (fetched(502, ""), Some(fetched(200, DID)), Some(DID)),
        (away(), Some(away()), None),
    ];
    for (number, (dns, site, owner)) in cases.into_iter().enumerate() {
        let world = World::new();
        let walked = walk(&world, &resolve("Alice.Example.zz"), |at, _| Act::Answer(if at == 0 { dns.clone() } else { site.clone().unwrap() }));
        let mut names = vec!["GET egress"];
        if site.is_some() {
            names.push("GET alice.example.zz");
        }
        assert_eq!(walked.names(), names, "case {number}");
        match owner {
            Some(did) => assert_eq!(walked.reply.ok().at("did"), did, "case {number}"),
            None => walked.reply.is(400, "InvalidRequest", "Unable to resolve handle"),
        }
        // For a minute nobody asks again for a handle that is nobody's. Anybody can ask for any, without credentials. One that is
        // somebody's is asked for each time.
        let again = walk(&world, &resolve("alice.example.zz"), |_, _| Act::Answer(records(&["did=did:web:other.zz"])));
        assert_eq!(again.names().len(), usize::from(owner.is_some()), "case {number}");
        assert_eq!(again.reply.status == 200, owner.is_some());
    }
    // An answer of the proxy that isn't one is a fault of ours.
    let world = World::new();
    let walked = walk(&world, &resolve("alice.example.zz"), |_, _| Act::Answer(fetched(200, "[]")));
    walked.reply.is(500, "InternalServerError", "Internal Server Error");
}

#[test]
fn where_there_is_an_appview_it_says_whose_a_handle_is() {
    const DID: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
    const URL: &str = "https://view.zz/xrpc/com.atproto.identity.resolveHandle?handle=alice.example.zz";
    let world = World::with(|config| config.appview = Some(service("did:web:view.zz")));
    for (answer, owner) in [
        (fetched(200, &format!(r#"{{"did":"{DID}"}}"#)), Some(DID)),
        (fetched(200, r#"{"did":"nonsense"}"#), None),
        (fetched(200, r#"{"did":1}"#), None),
        (fetched(200, "{}"), None),
        (fetched(200, "not JSON"), None),
        (fetched(400, &format!(r#"{{"error":"InvalidRequest","message":"Unable to resolve handle","did":"{DID}"}}"#)), None),
        (fetched(302, &format!(r#"{{"did":"{DID}"}}"#)), None),
        (fetched(429, "{}"), None),
        (fetched(500, "{}"), None),
        (Err(Failure::Unsent), None),
        (Err(Failure::Other), None),
        // It is asked each time, also after it knew nobody.
        (fetched(200, &format!(r#"{{"did":"{DID}"}}"#)), Some(DID)),
    ] {
        let mut asked = Vec::new();
        let walked = walk(&world, &resolve("Alice.Example.zz").bearer("x").header("Cookie", "a=b"), |_, stop| {
            let Stop::Fetch(question) = stop else { return Act::Go };
            asked.push((question.url.clone(), question.headers.clone()));
            Act::Answer(answer.clone())
        });
        // Nobody else, and it doesn't hear for whom.
        assert_eq!(asked, [(URL.to_string(), vec![("Accept".to_string(), "application/json".to_string())])]);
        match owner {
            Some(did) => assert_eq!(walked.reply.ok().at("did"), did),
            None => walked.reply.is(400, "InvalidRequest", "Unable to resolve handle"),
        }
    }
    // Of its own handles this server knows more.
    let did = world.account("alice").at("did");
    let nobody = |handle: &str| walk(&world, &resolve(handle), |_, stop| panic!("{:?}", matches!(stop, Stop::Fetch(_)))).reply;
    assert_eq!(nobody("alice.pds.test").ok().at("did"), did);
    nobody("bob.pds.test").is(400, "HandleNotFound", "Unable to resolve handle");
}

#[test]
fn no_handle_leads_anywhere_else() {
    let world = World::new();
    let stranger = Stranger::new(&world, "alice");
    for handle in [
        "a.zz/path", "a.zz?x=y", "a.zz#x", "me@a.zz", "a.zz:80", "a..zz", ".zz", "a.zz.", "a", "127.0.0.1", "[::1]", "a%2Fb.zz", "a b.zz",
        "a.zz\\u0000", "a.zz\\r\\nHost: b", "\u{e4}.zz", "xn--.zz", "-a.zz", "*.zz", "_atproto.a.zz",
    ] {
        let mut urls = Vec::new();
        let mut look = |_: usize, stop: &Stop| {
            if let Stop::Fetch(question) = stop {
                urls.push(question.url.clone());
            }
            Act::Go
        };
        let plain = handle.replace("\\u0000", "\0").replace("\\r\\n", "\r\n");
        walk(&world, &resolve(&plain), &mut look);
        let body = format!(r#"{{"handle":"{handle}","email":"a@example.com","password":"x","did":"{}"}}"#, stranger.did);
        let create = "com.atproto.server.createAccount";
        walk(&world, &Ask::post(create, &body).bearer(&stranger.token(create)), &mut look);
        let is_name = |text: &str| text.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b".-".contains(&byte));
        for url in urls {
            let rest = url.strip_prefix("http://egress/dns/txt?name=_atproto.");
            let rest = rest.or_else(|| url.strip_prefix("https://")?.strip_suffix("/.well-known/atproto-did"));
            assert!(url == stranger.url() || rest.is_some_and(|rest| rest == plain && is_name(rest)), "{handle} leads to {url}");
        }
    }
}

// ---- Documents that we remember

/// Asks for a session, and says whether the document was in it, and how many questions that took.
fn has_document(world: &World, token: &str, answer: impl Fn() -> Act) -> (bool, usize) {
    let ask = Ask::get("com.atproto.server.getSession", "").bearer(token);
    let walked = walk(world, &ask, |_, _| answer());
    let count = walked.stops.len();
    (walked.reply.ok().has("didDoc"), count)
}

/// An account whose document we have since `age` ago.
fn remembered(age: u64) -> (World, String) {
    let world = World::new();
    let token = remember(&world, age).at("accessJwt");
    (world, token)
}

/// Its createAccount answer.
fn remember(world: &World, age: u64) -> Reply {
    let body = r#"{"handle":"alice.pds.test","email":"alice@example.com","password":"x"}"#;
    let made = walk(world, &Ask::post("com.atproto.server.createAccount", body), |_, stop| match stop {
        Stop::Fetch(question) if !question.is_post => {
            let net = world.net.lock().unwrap();
            let (did, operations) = net.plc.iter().next().unwrap();
            let body = crate::world::document(did, operations.last().unwrap()).into_bytes();
            Act::Answer(Ok(Fetched { status: 200, mime: "application/json".to_string(), body, at: now_ms() - age }))
        }
        _ => Act::Go,
    });
    let made = made.reply.ok();
    assert!(made.has("didDoc"));
    made
}

#[test]
fn a_session_has_no_document_unless_the_operator_wants_it() {
    let world = World::with(|config| config.documents_in_sessions = false);
    // It is old enough that whoever wants it has to ask for it.
    let made = remember(&world, 2 * HOUR);
    let create = Ask::post("com.atproto.server.createSession", r#"{"identifier":"alice.pds.test","password":"x"}"#);
    let refresh = Ask::poke("com.atproto.server.refreshSession").bearer(&made.at("refreshJwt"));
    let get = Ask::get("com.atproto.server.getSession", "").bearer(&made.at("accessJwt"));
    let mut names = "accessJwt active did email emailAuthFactor emailConfirmed handle refreshJwt";
    for ask in [create, refresh, get] {
        if ask.body.is_none() {
            names = "active did email emailAuthFactor emailConfirmed handle";
        }
        let walked = walk(&world, &ask, |_, _| Act::Go);
        assert!(!walked.stops.iter().any(|stop| matches!(stop, Stop::Fetch(_))), "{}", ask.nsid);
        let Json::Object(members) = walked.reply.ok().json() else { panic!() };
        let mut found: Vec<String> = members.into_iter().map(|member| member.0).collect();
        found.sort();
        assert_eq!(found.join(" "), names, "{}", ask.nsid);
    }
}

#[test]
fn documents_that_are_old() {
    let minute = 60 * 1000;
    let is_away = || Act::Answer(Err(Failure::Other));
    // For an hour nobody asks again.
    let (world, token) = remembered(HOUR - minute);
    assert_eq!(has_document(&world, &token, is_away), (true, 0));
    // Then somebody does, once.
    let (world, token) = remembered(HOUR + minute);
    assert_eq!(has_document(&world, &token, || Act::Go), (true, 1));
    assert_eq!(has_document(&world, &token, || Act::Go), (true, 0));

    // It lasts for a day if nobody answers, and while that is so not everybody waits for it.
    for answer in [Err(Failure::Other), Err(Failure::NoSuchName), fetched(500, "{}"), fetched(200, "{"), fetched(200, r#"{"id":"did:plc:x"}"#), fetched(301, "")] {
        let (world, token) = remembered(24 * HOUR - minute);
        assert_eq!(has_document(&world, &token, || Act::Answer(answer.clone())), (true, 1));
        assert_eq!(has_document(&world, &token, is_away), (true, 0));
        let (world, token) = remembered(24 * HOUR + minute);
        assert_eq!(has_document(&world, &token, || Act::Answer(answer.clone())), (false, 1));
        // Then there is none, and nobody waits to hear that again. Nor does whoever signs in.
        assert_eq!(has_document(&world, &token, || Act::Go), (false, 0));
        let sign_in = Ask::post("com.atproto.server.createSession", r#"{"identifier":"alice.pds.test","password":"x"}"#);
        let walked = walk(&world, &sign_in, |_, _| Act::Go);
        assert!(!walked.names().iter().any(|name| name.starts_with("GET")), "{:?}", walked.names());
        assert!(!walked.reply.ok().has("didDoc"));
    }

    // Whoever knows says that the DID ended.
    for status in [404, 410] {
        let (world, token) = remembered(2 * HOUR);
        assert_eq!(has_document(&world, &token, || Act::Answer(fetched(status, "{}"))), (false, 1));
        // For a minute nobody asks again.
        assert_eq!(has_document(&world, &token, is_away), (false, 0));
    }
}

// ---- Documents that nobody could give us

const CREATE: &str = "com.atproto.server.createAccount";
const UPLOAD: &str = "com.atproto.repo.uploadBlob";
const TAKE_DOWN: &str = "com.atproto.admin.updateSubjectStatus";

/// What a directory can say if it can't say what it knows, and whether whoever sent a token should try again.
fn failures() -> [(Result<Fetched, Failure>, bool); 10] {
    [
        (fetched(500, "{}"), true),
        (fetched(503, ""), true),
        (fetched(429, r#"{"message":"Too many requests"}"#), true),
        (fetched(403, ""), true),
        (fetched(301, ""), true),
        (Err(Failure::Other), true),
        (Err(Failure::Unreachable), true),
        (Err(Failure::Unsent), true),
        (Err(Failure::NoSuchName), true),
        (fetched(200, "{"), false),
    ]
}

/// The answer, and how often the directory was asked for it, which says `answer` each time.
fn told(world: &World, ask: &Ask, answer: &Result<Fetched, Failure>) -> (Reply, usize) {
    let mut count = 0;
    let walked = walk(world, ask, |_, stop| match stop {
        Stop::Fetch(question) => {
            assert!(question.url.starts_with("https://plc.test/did%3Aplc%3A") && !question.is_post, "{}", question.url);
            count += 1;
            Act::Answer(answer.clone())
        }
        _ => Act::Go,
    });
    (walked.reply, count)
}

/// Somebody who brings their DID.
fn sign_up(stranger: &Stranger, token: &str) -> Ask {
    let body = format!(r#"{{"handle":"alice.pds.test","email":"a@example.com","password":"x","did":"{}"}}"#, stranger.did);
    Ask::post(CREATE, &body).bearer(token)
}

/// Each method that asks for a document whoever sends it, in the name of `one`, who has an account here and is the moderation service.
fn ways(one: &Stranger) -> [(Ask, &'static str); 3] {
    let subject = format!(r#"{{"subject":{{"$type":"com.atproto.admin.defs#repoRef","did":"{}"}},"takedown":{{"applied":true}}}}"#, one.did);
    let query = format!("repo={}", one.did);
    [
        (Ask::get("com.atproto.repo.describeRepo", &query), "400 InvalidRequest Could not resolve DID: "),
        (Ask::post(UPLOAD, "x").header("Content-Type", "text/plain").bearer(&one.token(UPLOAD)), ""),
        (Ask::post(TAKE_DOWN, &subject).bearer(&one.token(TAKE_DOWN)), ""),
    ]
}

/// A server that has just started, where alice has her account and is the moderation service too.
fn just_started() -> (World, Stranger) {
    let did = Stranger::new(&World::new(), "alice").did;
    let world = World::with(|config| config.moderation = Some(service(&did)));
    let alice = Stranger::resident(&world, "alice");
    (world, alice)
}

#[test]
fn a_directory_that_refuses_us_is_not_asked_by_everybody() {
    for (answer, may_pass) in failures() {
        for first in 0..3 {
            let (world, alice) = just_started();
            let ways = ways(&alice);
            let (reply, count) = told(&world, &ways[first].0, &answer);
            assert_eq!(count, 1);
            // Whichever way the next one takes, nobody is asked, and each hears just what the first one would have.
            for (at, (ask, start)) in ways.iter().enumerate() {
                let (next, count) = told(&world, ask, &answer);
                assert_eq!(count, 0, "{} after {}", ask.nsid, ways[first].0.nsid);
                let said = format!("{} {} {}", next.status, next.at("error"), next.at("message"));
                if at == first {
                    assert_eq!((next.status, next.text()), (reply.status, reply.text()));
                }
                match (start.is_empty(), may_pass) {
                    (false, _) => assert!(said.starts_with(start), "{said}"),
                    // It may be a good token, and so nobody says that it isn't.
                    (true, true) => assert_eq!(said, "500 InternalServerError Internal Server Error"),
                    (true, false) => assert_eq!(said, "401 AuthenticationRequired could not resolve iss did"),
                }
            }
        }
    }
}

#[test]
fn a_thousand_questions_are_one() {
    for (answer, _) in failures() {
        let (world, alice) = just_started();
        let ask = &ways(&alice)[0].0;
        let mut texts = Vec::new();
        let mut count = 0;
        for _ in 0..1000 {
            let (reply, more) = told(&world, ask, &answer);
            count += more;
            texts.push(format!("{} {}", reply.status, reply.text()));
        }
        texts.dedup();
        assert_eq!((count, texts.len()), (1, 1), "{texts:?}");
        // One DID's failure is no other's.
        let bob = Stranger::resident(&world, "bob");
        let (reply, count) = told(&world, &ways(&bob)[0].0, &answer);
        assert_eq!((reply.status, count), (400, 1));
    }
}

/// Anybody can ask for the document of somebody who is about to sign up, or to move in, and so be told a moment too early that there is none. The owner doesn't wait for that.
#[test]
fn nobody_waits_for_what_somebody_else_was_told() {
    let gone = [(fetched(404, "{}"), false), (fetched(410, "{}"), false)];
    for (answer, may_pass) in failures().into_iter().chain(gone) {
        let world = World::new();
        let alice = Stranger::new(&world, "alice");
        let says = if may_pass { (500, "Internal Server Error") } else { (401, "could not resolve iss did") };
        // The first one is asked for as anybody is. From then on it is as with wrong tokens, ten a minute.
        for count in 0..=11 {
            // Somebody who has no key of alice's
            let good = alice.token(CREATE);
            let wrong = format!("{}x{}", &good[..good.len() - 8], &good[good.len() - 7..]);
            let (reply, asked) = told(&world, &sign_up(&alice, &wrong), &answer);
            assert_eq!((reply.status, reply.at("message").as_str()), says);
            assert_eq!(asked, usize::from(count < 11), "{count}");
        }

        // As often as that is no more than anybody could need, and until then there is no wait.
        for (early, is_in) in [(0, true), (1, true), (10, true), (11, false)] {
            let world = World::new();
            let alice = Stranger::new(&world, "alice");
            for _ in 0..early {
                told(&world, &sign_up(&alice, &alice.token(CREATE)), &answer);
            }
            let walked = walk(&world, &sign_up(&alice, &alice.token(CREATE)), |_, _| Act::Go);
            let count = walked.names().iter().filter(|name| *name == "GET plc.test").count();
            if is_in {
                let made = walked.reply.ok();
                assert_eq!((made.at("did"), made.has("didDoc")), (alice.did.clone(), true), "after {early}");
                // The key and the document in the answer are from the same one.
                assert_eq!(count, 1);
                // Whoever wants it from now on gets it.
                assert_eq!(has_document(&world, &made.at("accessJwt"), || Act::Answer(answer.clone())), (true, 0));
            } else {
                assert_eq!((walked.reply.status, walked.reply.at("message").as_str(), count), (says.0, says.1, 0));
            }
        }
    }
}

#[test]
fn what_is_no_document() {
    let old = 25 * HOUR;
    for (member, is_one) in [
        (r#""service":[]"#, true),
        (r#""service":{}"#, false),
        (r#""service":[{"id":"x"}]"#, false),
        (r#""alsoKnownAs":"at://alice.pds.test""#, false),
        (r#""verificationMethod":[1]"#, false),
        (r#""@context":5"#, false),
        (r#""another":5"#, true),
    ] {
        let world = World::new();
        let made = remember(&world, old);
        let body = format!(r#"{{"id":"{}",{member}}}"#, made.at("did"));
        assert_eq!(has_document(&world, &made.at("accessJwt"), || Act::Answer(fetched(200, &body))), (is_one, 1), "{member}");
    }
}

/// What we send, and how far others may lead us.
#[test]
fn how_others_are_asked() {
    let world = World::new();
    let stranger = Stranger::new(&world, "alice");
    let mut asked = Vec::new();
    let mut note = |stop: &Stop| {
        if let Stop::Fetch(question) = stop {
            let accept = question.headers.iter().find(|header| header.0 == "Accept").map(|header| header.1.clone());
            asked.push((question.url.clone(), accept, question.redirects));
        }
    };
    walk(&world, &resolve("alice.example.zz"), |_, stop| {
        note(stop);
        Act::Go
    });
    let create = "com.atproto.server.createAccount";
    let body = format!(r#"{{"handle":"alice.pds.test","email":"a@example.com","password":"x","did":"{}"}}"#, stranger.did);
    walk(&world, &Ask::post(create, &body).bearer(&stranger.token(create)), |_, stop| {
        note(stop);
        Act::Go
    })
    .reply
    .ok();
    let document = Some("application/did+ld+json,application/json".to_string());
    // Sites send their visitors from a name to www. before it. A document has to be where it belongs.
    assert_eq!(asked[1], ("https://alice.example.zz/.well-known/atproto-did".into(), None, 5));
    assert!(asked[0].0.starts_with("http://egress/dns/txt?") && asked[0].2 == 0);
    assert!(asked.len() > 2 && asked[2..].iter().all(|one| *one == (stranger.url(), document.clone(), 0)), "{asked:?}");
}
