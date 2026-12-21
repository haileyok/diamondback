//! Who can have others asked for what isn't here, by the two methods that take anybody: getRecord and resolveHandle. As it is, everybody can. With
//! `lookups_accounts_only` it's for whoever is signed in, and the AppView hears of nobody else, whatever they send.

use super::proxy::{Site, answered, asked, begin, refused, sent, services};
use super::sessions::{app_password, sign_in};
use super::steps::{Act, Stop, change, fetched, walk};
use crate::oauth::methods::{all, allowed, by, by_with};
use crate::oauth::pushes::{self, body, push_from};
use crate::world::{Ask, Reply, World, now_ms};
use curve::{Curve, SecretKey};
use http::Method;
use server::{Config, ROUTES, Verb, route_for};

const RECORD: &str = "com.atproto.repo.getRecord";
const HANDLE: &str = "com.atproto.identity.resolveHandle";
const DID: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
const THEIRS: &str = "repo=did:plc:aaaaaaaaaaaaaaaaaaaaaaaa&collection=app.bsky.feed.post&rkey=x";
const NAME: &str = "https://view.zz/xrpc/com.atproto.identity.resolveHandle?handle=alice.example.zz";

fn on(config: &mut Config) {
    services(config);
    config.lookups_accounts_only = true;
}

fn record() -> Ask {
    Ask::get(RECORD, THEIRS)
}

fn handle() -> Ask {
    Ask::get(HANDLE, "handle=alice.example.zz")
}

#[track_caller]
fn has_no_record(reply: &Reply) {
    reply.is(400, "InvalidRequest", "Could not locate record");
}

#[track_caller]
fn has_no_handle(reply: &Reply) {
    reply.is(400, "InvalidRequest", "Unable to resolve handle");
}

/// Whether the AppView heard of this request, and what else came of it.
fn reaches_the_appview(world: &World, ask: &Ask, method: Method) -> bool {
    let went = match world.pass_job(&mut ask.job_as(route_for(&ask.nsid), method)) {
        Ok((request, _)) => request.url.starts_with("https://view.zz/"),
        Err(_) => false,
    };
    asked(world).iter().any(|url| url.contains("//view.zz/")) || went
}

// ---- Nobody

/// Every method that we have and some that we don't, each with what it takes, from whoever isn't signed in.
#[test]
fn nobody_reaches_the_appview() {
    for is_on in [false, true] {
        let (world, alice, session) = begin(if is_on { on } else { services });
        change(&world, &alice.at("did"), |account| account.epoch += 1);
        let mut asks: Vec<Ask> = all(&alice.at("did")).into_iter().map(|one| one.0).collect();
        let query = "repo=did:web:a.zz&collection=app.bsky.feed.post&rkey=x&handle=a.zz&did=did:web:a.zz&dids=did:web:a.zz&account=did:web:a.zz&email=a@b.zz";
        let members = r#"{"repo":"did:web:a.zz","handle":"a.zz","did":"did:web:a.zz","account":"did:web:a.zz","identifier":"a.zz","email":"a@b.zz","password":"x","token":"x","hostname":"a.zz","useCount":1}"#;
        for route in ROUTES.iter().filter(|route| !asks.iter().any(|ask| ask.nsid == route.nsid)).collect::<Vec<_>>() {
            asks.push(if route.verb == Verb::Get { Ask::get(route.nsid, query) } else { Ask::post(route.nsid, members) });
        }
        // Others that the AppView has, some of which it answers for anybody
        for nsid in ["com.atproto.label.queryLabels", "app.bsky.actor.searchActors", "app.bsky.feed.getPosts", "x", ""] {
            asks.push(Ask::get(nsid, query));
        }
        assert!(asks.len() > ROUTES.len());
        // Another way to write one of ours
        asks.push(Ask::get("com.atproto.repo.getrecord", query));
        let mut went = Vec::new();
        for ask in &asks {
            let basic = ask.clone().admin();
            let asks = [ask.clone(), ask.clone().bearer("x"), ask.clone().bearer(&session), ask.clone().header("Authorization", "nonsense"), basic, ask.clone().header("Cookie", "a=b")];
            let methods: &[Method] = if ask.body.is_some() { &[Method::Post] } else { &[Method::Get, Method::Head] };
            for method in methods {
                let count = asks.iter().filter(|ask| reaches_the_appview(&world, ask, *method)).count();
                if count > 0 {
                    went.push((ask.nsid.as_str(), *method == Method::Head, count));
                }
            }
        }
        went.sort();
        let all = [HANDLE, RECORD, "com.atproto.repo.getrecord"].iter().flat_map(|nsid| [(*nsid, false, 6), (*nsid, true, 6)]).collect();
        assert_eq!(went, if is_on { vec![] } else { all }, "with the setting: {is_on}");
    }
}

/// With an AppView and without one. And nobody else is asked, neither DNS nor the handle's own server.
#[test]
fn who_is_not_signed_in_hears_that_there_is_nothing() {
    for change in [on, |config: &mut Config| config.lookups_accounts_only = true] {
        let (world, _, _) = begin(change);
        for (name, value) in [
            ("X-Nothing", ""),
            ("Authorization", ""),
            ("Authorization", "Basic YWRtaW46YWRtaW4tcGFzcw=="),
            ("Authorization", "Bearer"),
            ("Authorization", "Bearer a b"),
            ("Authorization", "nonsense"),
            ("Authorization", "atproto-space-credential x"),
            ("Authorization", "\u{e9}"),
            ("Cookie", "a=b"),
            ("Atproto-Proxy", "did:web:view.zz#bsky_appview"),
        ] {
            let heard = refused(&world, &record().header(name, value));
            has_no_record(&heard);
            let heard = [heard, refused(&world, &handle().header(name, value))];
            has_no_handle(&heard[1]);
            for reply in heard {
                // It's another answer for whoever is signed in, but without an AppView there is no other for a record.
                let is_private = reply.headers.get("cache-control") == Some("private");
                assert_eq!(is_private, world.server.config.appview.is_some() || reply.at("message") == "Unable to resolve handle", "{name}: {value}");
            }
        }
        // It doesn't have to be somebody else's.
        refused(&world, &Ask::get(HANDLE, "handle=nobody.pds.test")).is(400, "HandleNotFound", "Unable to resolve handle");
    }
}

/// What is here is for all, also for whoever has a token that isn't good.
#[test]
fn what_is_here_is_for_anybody() {
    let (world, alice, session) = begin(on);
    let note = format!(r#"{{"repo":"{}","collection":"com.example.note","rkey":"a","record":{{"text":"b"}}}}"#, alice.at("did"));
    world.ask(&Ask::post("com.atproto.repo.createRecord", &note).bearer(&session)).ok();
    for header in ["", "Bearer x", "DPoP x", "nonsense"] {
        let record = Ask::get(RECORD, "repo=alice.pds.test&collection=com.example.note&rkey=a").header("Authorization", header);
        assert_eq!(world.ask(&record).ok().at("value/text"), "b");
        let missing = Ask::get(RECORD, "repo=alice.pds.test&collection=com.example.note&rkey=b").header("Authorization", header);
        assert_eq!(refused(&world, &missing).at("error"), "RecordNotFound");
        assert_eq!(world.ask(&Ask::get(HANDLE, "handle=alice.pds.test").header("Authorization", header)).ok().at("did"), alice.at("did"));
    }
    assert_eq!(asked(&world), [""; 0]);
}

/// As at any other method. credentials.rs has every kind of token, and what follows is what ends a good one.
#[test]
fn a_token_that_is_over_is_told_so() {
    let (world, alice, session) = begin(on);
    let did = alice.at("did");
    let both = |token: &str| [refused(&world, &record().bearer(token)), refused(&world, &handle().bearer(token))];
    sent(&world, &record().bearer(&session));
    for reply in both(&alice.at("refreshJwt")) {
        reply.is(400, "InvalidToken", "Token could not be verified");
    }
    change(&world, &did, |account| account.takedown = Some("x".into()));
    for reply in both(&session) {
        reply.is(401, "AccountTakedown", "Account has been taken down");
    }
    change(&world, &did, |account| (account.takedown, account.epoch) = (None, 1));
    for reply in both(&session) {
        reply.is(400, "ExpiredToken", "Token has been revoked");
        assert_eq!(reply.headers.get("cache-control"), Some("private"));
    }
}

/// It ends while the AppView has the question.
#[test]
fn a_session_that_ends_meanwhile() {
    let (world, alice, session) = begin(on);
    let walked = walk(&world, &handle().bearer(&session), |_, stop| {
        assert_eq!(stop.name(), "GET view.zz");
        change(&world, &alice.at("did"), |account| account.epoch += 1);
        Act::Answer(fetched(200, &format!(r#"{{"did":"{DID}"}}"#)))
    });
    walked.reply.is(400, "ExpiredToken", "Token has been revoked");
}

// ---- Whoever is signed in

#[test]
fn who_is_signed_in_is_served() {
    let (world, alice, own) = begin(on);
    let did = alice.at("did");
    world.net.lock().unwrap().pages.insert(NAME.into(), Ok((200, format!(r#"{{"did":"{DID}"}}"#))));
    app_password(&world, &did, "one", "aaaa-bbbb-cccc-dddd", false);
    app_password(&world, &did, "two", "eeee-ffff-gggg-hhhh", true);
    let program = |password: &str| walk(&world, &sign_in("alice.pds.test", password), |_, _| Act::Go).reply.ok().at("accessJwt");
    let sessions = [own, program("aaaa-bbbb-cccc-dddd"), program("eeee-ffff-gggg-hhhh")];
    asked(&world);
    for is_off in [false, true] {
        change(&world, &did, |account| account.deactivated = is_off.then_some(1));
        for session in &sessions {
            for method in [Method::Get, Method::Head] {
                // Here too the AppView doesn't hear for whom.
                let ask = record().bearer(session).header("Accept-Language", "fr");
                let Ok((request, _)) = world.pass_job(&mut ask.job_as(route_for(RECORD), method)) else { panic!("it isn't passed on") };
                assert_eq!((request.method == method, request.url), (true, format!("https://view.zz/xrpc/{RECORD}?{THEIRS}")));
                assert_eq!((request.headers.get("authorization"), request.headers.get("accept-language")), (None, Some("fr")));
            }
            let mut questions = Vec::new();
            let walked = walk(&world, &handle().bearer(session), |_, stop| {
                let Stop::Fetch(question) = stop else { return Act::Go };
                questions.push((question.url.clone(), question.headers.clone()));
                Act::Answer(fetched(200, &format!(r#"{{"did":"{DID}"}}"#)))
            });
            assert_eq!(questions, [(NAME.to_string(), vec![("Accept".to_string(), "application/json".to_string())])]);
            assert_eq!(walked.reply.ok().at("did"), DID);
        }
    }

    // Without an AppView it's the handle's own server that knows.
    let (world, _, session) = begin(|config| config.lookups_accounts_only = true);
    has_no_record(&refused(&world, &record().bearer(&session)));
    let walked = walk(&world, &handle().bearer(&session), |_, _| Act::Answer(fetched(200, &format!(r#"{{"records":["did={DID}"]}}"#))));
    assert_eq!((walked.names(), walked.reply.ok().at("did").as_str()), (vec!["GET egress".to_string()], DID));
}

/// An app that somebody has let in is as good as they are. It needs no permission, as it could ask the AppView itself.
#[test]
fn an_app_is_served_too() {
    let world = World::with(|config| {
        on(config);
        config.has_oauth = true;
    });
    crate::oauth::pages::account(&world, "alice");
    let token = allowed(&world, "atproto");
    world.net.lock().unwrap().pages.insert(NAME.into(), Ok((200, format!(r#"{{"did":"{DID}"}}"#))));

    let good = by(&world, &record(), &token);
    let request = sent(&world, &good);
    assert_eq!((request.headers.get("authorization"), request.headers.get("dpop")), (None, None));
    assert_eq!(world.ask(&by(&world, &handle(), &token)).ok().at("did"), DID);
    assert_eq!(asked(&world), [format!("GET {NAME}")]);

    // A proof counts once. One without a nonce gets that, or an app would never know which.
    refused(&world, &good).is(401, "invalid_dpop_proof", "DPoP proof replayed");
    for ask in [record(), handle()] {
        let first = refused(&world, &by_with("old", &ask, &token));
        assert_eq!((first.status, first.at("error").as_str()), (401, "use_dpop_nonce"));
        let nonce = first.headers.get("dpop-nonce").expect("no nonce").to_string();
        let again = by_with(&nonce, &ask, &token);
        if ask.nsid == RECORD { drop(sent(&world, &again)) } else { drop(world.ask(&again).ok()) }
        asked(&world);
        refused(&world, &by(&world, &ask, "abc")).is(401, "invalid_token", "Malformed token");
        // Without a proof
        let bare = refused(&world, &ask.clone().header("Authorization", &format!("DPoP {token}")));
        assert_eq!(bare.status, 401, "{}", bare.text());
    }
    change(&world, &crate::oauth::tokens::did_of(&world, "alice"), |account| account.takedown = Some("x".into()));
    for ask in [record(), handle()] {
        refused(&world, &by(&world, &ask, &token)).is(401, "AccountTakedown", "Account has been taken down");
    }

    // As it is without the setting nobody looks.
    let world = World::with(services);
    sent(&world, &record().header("Authorization", "DPoP abc"));
}

// ---- Under the driver

/// All that one address may ask in five minutes, and not one connection to the egress proxy.
#[test]
fn a_flood_leads_nowhere() {
    let site = Site::with(on);
    for number in 0..1500 {
        let method = if number % 3 == 0 { Method::Head } else { Method::Get };
        for (nsid, status) in [(format!("{RECORD}?repo=did:web:h{number}.zz&collection=app.bsky.feed.post&rkey=x"), 400), (format!("{HANDLE}?handle=h{number}.example.zz"), 400)] {
            assert_eq!(answered(site.begin_from("192.0.2.7", method, &nsid, &[])).status, status, "{nsid}");
        }
    }
    assert!(site.is_quiet());
    // The same questions with a session are asked, and no cache gives the answer to anybody else.
    let answer = site.begin(Method::Get, &format!("{RECORD}?{THEIRS}"), &[], &site.session);
    let question = site.next();
    assert_eq!(question.first, format!("GET https://view.zz/xrpc/{RECORD}?{THEIRS} HTTP/1.1"));
    assert!(!question.headers.contains_key("authorization"));
    question.answer(200, "Content-Type: application/json\r\n", br#"{"uri":"at://x"}"#);
    let answer = answered(answer).ok();
    assert_eq!((answer.at("uri").as_str(), answer.headers.get("cache-control")), ("at://x", Some("private")));
}

// ---- What strangers name themselves

/// The URL of an app is a stranger's word, and could be a method of the AppView's. What it says of itself may still be wanted, as for a DID.
#[test]
fn an_app_at_the_appview() {
    let world = |is_on: bool| {
        let world = World::with(|config| {
            services(config);
            (config.has_oauth, config.lookups_accounts_only) = (true, is_on);
        });
        for id in ["https://app.zz/client.json", "https://view.zz/client.json", "https://view.zz/.well-known/client.json", "https://other.view.zz/client.json"] {
            pushes::publish(&world, id);
        }
        world
    };
    let reaches = |world: &World, id: &str, ip: &str| {
        let answer = push_from(world, &body(id), ip);
        let questions = asked(world);
        assert!(questions.is_empty() || questions == [format!("GET {id}")], "{questions:?}");
        (answer.status, !questions.is_empty())
    };
    let view = ["https://view.zz/xrpc/app.bsky.feed.getTimeline", "https://view.zz/%78rpc/app.bsky.feed.getTimeline?limit=1", "https://view.zz//xrpc/x", "https://view.zz/XRPC/x"];
    let off = world(false);
    for id in view {
        assert_eq!(reaches(&off, id, "192.0.2.1"), (400, true), "{id}");
    }
    let on = world(true);
    for (number, id) in view.iter().enumerate() {
        let answer = push_from(&on, &body(id), &format!("192.0.2.{number}"));
        let why = format!("Unable to obtain client metadata for \"{id}\". It has to be answered with 200, application/json, and a client_id that is this URL");
        answer.is_refused(400, "invalid_client_metadata", &why);
        assert_eq!(asked(&on), [""; 0]);
    }
    assert_eq!(reaches(&on, "https://view.zz/client.json", "192.0.2.20"), (400, false));
    for id in ["https://app.zz/client.json", "https://view.zz/.well-known/client.json", "https://other.view.zz/client.json"] {
        assert_eq!(reaches(&on, id, "192.0.2.21"), (201, true), "{id}");
    }
    // The AppView may be written in another way in the settings, and another port is somebody else.
    for (url, is_theirs) in [("https://VIEW.zz:443", true), ("https://view.zz:8443", false), ("https://view.zz.example.zz", false)] {
        let world = World::with(|config| {
            config.appview = Some(server::Service { did: "did:web:view.zz".into(), url: url.into() });
            (config.has_oauth, config.lookups_accounts_only) = (true, true);
        });
        assert_eq!(reaches(&world, "https://view.zz/xrpc/x", "192.0.2.1"), (400, !is_theirs), "{url}");
    }
    // It counts all the same.
    let last = (0..21).map(|number| reaches(&on, &format!("https://view.zz/xrpc/{number}"), "192.0.2.22").0).collect::<Vec<_>>();
    assert_eq!((last[19], last[20]), (400, 429));
}

/// Whoever signs up with a DID has its document looked for, also if its host is the AppView's.
#[test]
fn a_did_at_the_appview() {
    for change in [services, on] {
        let (world, _, _) = begin(change);
        let now = now_ms() / 1000;
        let claims = format!(r#"{{"iss":"did:web:view.zz","aud":"did:web:pds.test","exp":{},"iat":{now},"lxm":"com.atproto.server.createAccount","jti":"x"}}"#, now + 60);
        let Ok(claims) = json::parse(claims.as_bytes(), &cbor::Limits::RECORD) else { unreachable!() };
        let token = token::sign_service(&SecretKey::from_bytes(Curve::K256, &[7; 32]).unwrap(), &claims);
        let ask = Ask::post("com.atproto.server.createAccount", r#"{"handle":"carol.pds.test","email":"c@example.com","did":"did:web:view.zz"}"#).bearer(&token);
        world.ask(&ask).is(401, "AuthenticationRequired", "could not resolve iss did");
        assert_eq!(asked(&world), ["GET https://view.zz/.well-known/did.json"]);
    }
}
