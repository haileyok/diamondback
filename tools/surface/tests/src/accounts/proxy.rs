//! What goes on to other servers, as whom, and what comes back from them. `crates/server/DESIGN.md`, "The way through to other
//! servers", has the list of what is checked.

use super::service::{PROTECTED, claims};
use super::sessions::{app_password, go, sign_in};
use super::steps::Stranger;
use crate::world::{Ask, Reply, World, reply, service};
use http::{Admit, Answered, Body, ClientRequest, Handler, Head, Headers, Method, Request, RequestBody};
use json::Json;
use server::{Config, ELSEWHERE, Failure, Pds, Service, route_for};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, OnceLock};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

/// What every answer from elsewhere has.
pub const WALLS: [(&str, &str); 2] = [("x-content-type-options", "nosniff"), ("content-security-policy", "default-src 'none'; sandbox")];

const LIKES: &str = "app.bsky.feed.getLikes";
const MUTE: &str = "app.bsky.graph.muteActor";
const CHATS: &str = "chat.bsky.convo.listConvos";
const REPORT: &str = "com.atproto.moderation.createReport";
const VIEW: &str = "did:web:view.zz";
const MODS: &str = "did:web:mods.zz";
const CHAT: &str = "did:web:chat.zz";

pub fn services(config: &mut Config) {
    config.appview = Some(service(VIEW));
    config.moderation = Some(service(MODS));
    config.reports = Some(service("did:web:reports.zz"));
    config.any_service = true;
}

/// Puts a document where it is looked for.
pub fn publish(world: &World, did: &str, services: &str) {
    let url = match did.strip_prefix("did:web:") {
        Some(host) => format!("https://{host}/.well-known/did.json"),
        None => format!("https://plc.test/{}", did.replace(':', "%3A")),
    };
    let page = format!(r#"{{"id":"{did}","service":[{services}]}}"#);
    world.net.lock().unwrap().pages.insert(url, Ok((200, page)));
}

pub fn entry(id: &str, url: &str) -> String {
    format!(r#"{{"id":"{id}","type":"X","serviceEndpoint":"{url}"}}"#)
}

/// A world with an account and its session.
pub fn begin(change: impl FnOnce(&mut Config)) -> (World, Reply, String) {
    let world = World::with(change);
    let alice = world.account("alice");
    let session = alice.at("accessJwt");
    publish(&world, CHAT, &entry("#bsky_chat", "https://chat.zz"));
    world.net.lock().unwrap().asked.clear();
    (world, alice, session)
}

pub fn asked(world: &World) -> Vec<String> {
    std::mem::take(&mut world.net.lock().unwrap().asked)
}

#[track_caller]
pub fn sent(world: &World, ask: &Ask) -> ClientRequest {
    match world.pass(ask) {
        Ok((request, _)) => request,
        Err(reply) => panic!("{} {}", reply.status, reply.text()),
    }
}

/// It isn't passed on, and nobody else hears of it either.
#[track_caller]
pub fn refused(world: &World, ask: &Ask) -> Reply {
    let Err(reply) = world.pass(ask) else { panic!("{} is passed on", ask.nsid) };
    assert_eq!(asked(world), [""; 0], "somebody was asked");
    reply
}

pub fn all(headers: &Headers) -> BTreeMap<String, String> {
    let one = |i: usize| (headers.at(i).0.to_ascii_lowercase(), headers.at(i).1.to_vec());
    let texts = (0..headers.len()).map(one).map(|(name, value)| (String::from_utf8(name).unwrap(), String::from_utf8(value).unwrap()));
    let all: BTreeMap<String, String> = texts.collect();
    assert_eq!(all.len(), headers.len(), "a header is there twice");
    all
}

fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect()
}

fn text(claims: &Json, name: &str) -> String {
    claims.get(name).and_then(|it| it.text()).unwrap_or_else(|| panic!("no {name}")).to_string()
}

/// For whom the request's token is, and for what. It is the account's own, it is short, and there is nothing else in it.
#[track_caller]
pub fn token(world: &World, account: &Reply, request: &ClientRequest) -> (String, String) {
    let token = request.headers.get("authorization").unwrap().strip_prefix("Bearer ").unwrap();
    let claims = claims(world, account, token);
    let Json::Object(members) = &claims else { unreachable!() };
    assert_eq!(members.iter().map(|member| member.0.as_str()).collect::<Vec<_>>(), ["iat", "iss", "aud", "exp", "lxm", "jti"]);
    let seconds = |name: &str| match claims.get(name) {
        Some(Json::Number(number)) => number.parse::<u64>().unwrap(),
        _ => panic!("no {name}"),
    };
    assert_eq!(seconds("exp"), seconds("iat") + 60);
    (text(&claims, "aud"), text(&claims, "lxm"))
}

// ---- Who may, and for what

#[test]
fn a_token_is_for_the_method_and_the_service_that_get_it() {
    let (world, alice, session) = begin(services);
    let named = |nsid: &str, to: &str| {
        let ask = Ask::get(nsid, "").bearer(&session);
        if to.is_empty() { ask } else { ask.header("Atproto-Proxy", to) }
    };
    publish(&world, "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa", &entry("did:plc:aaaaaaaaaaaaaaaaaaaaaaaa#feeds", "https://feeds.zz:8443/"));
    // One that says that its server is the AppView
    publish(&world, "did:web:evil.zz", &entry("#bsky_appview", "https://view.zz"));
    publish(&world, VIEW, &entry("#other", "https://other.zz"));
    publish(&world, MODS, &entry("#atproto_labeler", "https://label.zz"));
    for (nsid, to, url, aud) in [
        (LIKES, "", "https://view.zz", VIEW),
        (CHATS, "", "https://view.zz", VIEW),
        ("com.example.Thing", "", "https://view.zz", VIEW),
        ("com.atproto.label.queryLabels", "", "https://view.zz", VIEW),
        ("COM.atproto.label.queryLabels", "did:web:mods.zz#atproto_labeler", "https://label.zz", MODS),
        ("com.atprotos.server.x", "", "https://view.zz", VIEW),
        (CHATS, "did:web:chat.zz#bsky_chat", "https://chat.zz", CHAT),
        (LIKES, "did:web:chat.zz#bsky_chat", "https://chat.zz", CHAT),
        (LIKES, "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa#feeds", "https://feeds.zz:8443", "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa"),
        (LIKES, "did:web:view.zz#bsky_appview", "https://view.zz", VIEW),
        (LIKES, "did:web:view.zz#other", "https://other.zz", VIEW),
        (LIKES, "did:web:evil.zz#bsky_appview", "https://view.zz", "did:web:evil.zz"),
        ("tools.ozone.moderation.emitEvent", "", "https://mods.zz", MODS),
        ("tools.ozone.team.listMembers", "", "https://mods.zz", MODS),
        ("tools.ozone.nope", "", "https://view.zz", VIEW),
        ("tools.ozone.team.listMembers", "did:web:chat.zz#bsky_chat", "https://chat.zz", CHAT),
    ] {
        let request = sent(&world, &named(nsid, to));
        assert_eq!(request.url, format!("{url}/xrpc/{nsid}"), "{nsid} {to}");
        assert_eq!(token(&world, &alice, &request), (aud.to_string(), nsid.to_string()), "{nsid} {to}");
    }
    // The AppView's document isn't needed for what the operator said of it.
    asked(&world);
    sent(&world, &named(LIKES, "did:web:view.zz#bsky_appview"));
    assert_eq!(asked(&world), [""; 0]);
}

#[test]
fn nobody_goes_through_without_a_session() {
    let (world, alice, session) = begin(services);
    let stranger = Stranger::new(&world, "stranger");
    let own = world.ask(&Ask::get("com.atproto.server.getServiceAuth", "aud=did:web:pds.test").bearer(&session)).ok().at("token");
    // Nor can anybody without one have us look for a DID.
    for to in ["", "did:web:chat.zz#bsky_chat", "did:web:chat.zz#nope", "did:web:private.zz#x", "nonsense"] {
        let ask = Ask::get(LIKES, "").header("Atproto-Proxy", to);
        refused(&world, &ask).is(401, "AuthMissing", "Authentication Required");
        refused(&world, &ask.clone().admin()).is(400, "InvalidToken", "Unexpected authorization type");
        for token in [alice.at("refreshJwt"), own.clone(), stranger.token(LIKES), format!("{session}x"), "x".into()] {
            let reply = refused(&world, &ask.clone().bearer(&token));
            assert_eq!((reply.status, reply.at("error").as_str()), (400, "InvalidToken"), "{to} {token}");
        }
        let deleted = Ask::poke("com.atproto.server.requestAccountDelete").header("Atproto-Proxy", to);
        refused(&world, &deleted).is(401, "AuthMissing", "Authentication Required");
    }
}

#[test]
fn nobody_can_manage_an_account_elsewhere() {
    let (world, _, session) = begin(services);
    for method in PROTECTED {
        for nsid in [method.to_string(), method.to_uppercase(), method.replace("server", "Server")] {
            let ask = Ask::get(&nsid, "").bearer(&session).header("Atproto-Proxy", "did:web:chat.zz#bsky_chat");
            // It is ours, or will be.
            assert!(!std::ptr::eq(route_for(&nsid), &ELSEWHERE), "{nsid}");
            // And if it weren't
            for ask in [ask.clone(), Ask { body: Some(b"{}".to_vec()), ..ask }] {
                let Err(reply) = world.pass_job(&mut ask.job_of(&ELSEWHERE)) else { panic!("{nsid} is passed on") };
                reply.is(400, "InvalidToken", "Bad token method");
                assert_eq!(asked(&world), [""; 0]);
            }
        }
    }
}

#[test]
fn what_is_ours_stays_here() {
    let (world, _, session) = begin(services);
    for route in &server::ROUTES {
        for nsid in [route.nsid.to_string(), route.nsid.to_uppercase()] {
            assert!(std::ptr::eq(route_for(&nsid), route), "{nsid}");
        }
    }
    // What isn't written yet has passwords, codes and private data in it.
    for nsid in [
        "com.atproto.server.resetPassword", "com.atproto.server.RESETPassword", "com.atproto.server.createAppPassword", "com.atproto.repo.importRepo",
        "com.atproto.identity.submitPlcOperation", "com.atproto.admin.getAccountInfo",
        "com.atproto.space.getRecord", "COM.atproto.space.x", "com.atproto.memberspace.x", "internal.pds.x", "com.atproto.server.reserveSigningKey",
        // Nor does anybody get what we have never heard of, if it could be about an account here.
        "com.atproto.admin.searchAccounts", "com.atproto.admin.rotateKeys", "Com.Atproto.Admin.x", "com.atproto.server.x", "com.atproto.identity.x",
        "com.atproto.repo.x", "com.atproto.sync.x", "com.atproto.sync.subscribeRepos", "com.atproto.temp.revokeAccountCredentials", "com.atproto.x.y",
        "com.atproto.labels.x", "com.atproto.moderation.x", "com.atproto.temp.x",
    ] {
        for ask in [Ask::get(nsid, ""), Ask::post(nsid, r#"{"password":"secret"}"#)] {
            let ask = ask.bearer(&session).header("Atproto-Proxy", "did:web:chat.zz#bsky_chat");
            // One that somebody has written since says something else.
            let reply = refused(&world, &ask);
            assert!(reply.status == 501 || server::find_route(nsid).is_some(), "{nsid}: {}", reply.text());
        }
    }
}

#[test]
fn an_app_password_reads_no_messages() {
    let (world, alice, _) = begin(services);
    app_password(&world, &alice.at("did"), "reader", "aaaa-bbbb-cccc-dddd", false);
    app_password(&world, &alice.at("did"), "chatter", "eeee-ffff-gggg-hhhh", true);
    let session = |password: &str| go(&world, &sign_in("alice.pds.test", password)).ok().at("accessJwt");
    let (plain, privileged) = (session("aaaa-bbbb-cccc-dddd"), session("eeee-ffff-gggg-hhhh"));
    asked(&world);
    for nsid in [CHATS, "CHAT.bsky.convo.getLog", "chat.Bsky.nope"] {
        for to in ["", "did:web:chat.zz#bsky_chat", "did:web:unknown.zz#x"] {
            let ask = Ask::get(nsid, "").header("Atproto-Proxy", to);
            refused(&world, &ask.clone().bearer(&plain)).is(400, "InvalidToken", "Bad token method");
        }
        let request = sent(&world, &Ask::get(nsid, "").bearer(&privileged).header("Atproto-Proxy", "did:web:chat.zz#bsky_chat"));
        assert_eq!(token(&world, &alice, &request), (CHAT.into(), nsid.into()));
        asked(&world);
    }
    // For everything else it is as good as the password.
    for nsid in [LIKES, "chat.bskyish.convo.listConvos"] {
        assert_eq!(token(&world, &alice, &sent(&world, &Ask::get(nsid, "").bearer(&plain))), (VIEW.into(), nsid.into()));
    }
    sent(&world, &report(&alice).bearer(&plain));
}

/// A report on the account itself.
fn report(account: &Reply) -> Ask {
    let subject = format!(r#"{{"$type":"com.atproto.admin.defs#repoRef","did":"{}"}}"#, account.at("did"));
    Ask::post(REPORT, &format!(r#"{{"reasonType":"com.atproto.moderation.defs#reasonAppeal",  "subject":{subject}}}"#))
}

#[test]
fn whoever_is_taken_down_may_only_object() {
    let (world, alice, before) = begin(services);
    let did = alice.at("did");
    let order = format!(r#"{{"subject":{{"$type":"com.atproto.admin.defs#repoRef","did":"{did}"}},"takedown":{{"applied":true}}}}"#);
    world.ask(&Ask::post("com.atproto.admin.updateSubjectStatus", &order).admin()).ok();
    let body = r#"{"identifier":"alice.pds.test","password":"alice-pass","allowTakendown":true}"#;
    let session = world.ask(&Ask::post("com.atproto.server.createSession", body)).ok().at("accessJwt");
    asked(&world);
    for nsid in [LIKES, CHATS, "tools.ozone.moderation.emitEvent", "tools.ozone.inboxes.x", "com.example.thing"] {
        for to in ["", "did:web:chat.zz#bsky_chat", "did:web:unknown.zz#x"] {
            let ask = Ask::get(nsid, "").bearer(&session).header("Atproto-Proxy", to);
            refused(&world, &ask).is(400, "InvalidToken", "Bad token scope");
            // A session from before gets nowhere.
            let ask = Ask::get(nsid, "").bearer(&before).header("Atproto-Proxy", to);
            refused(&world, &ask).is(401, "AccountTakedown", "Account has been taken down");
        }
    }
    // Not even there, where the owner can object
    let appeal = "tools.ozone.inbox.appealActionedSubject";
    for ask in [Ask::post(appeal, "{}"), report(&alice)] {
        refused(&world, &ask.bearer(&before)).is(401, "AccountTakedown", "Account has been taken down");
    }
    // But whoever signs in again with the password can, by a report and at the moderation service itself.
    assert_eq!(token(&world, &alice, &sent(&world, &Ask::post(appeal, "{}").bearer(&session))), (MODS.into(), appeal.into()));
    let request = sent(&world, &report(&alice).bearer(&session));
    assert_eq!(token(&world, &alice, &request), ("did:web:reports.zz".into(), REPORT.into()));
}

#[test]
fn a_report_is_read_before_it_goes_on() {
    let (world, alice, session) = begin(services);
    let ask = report(&alice).bearer(&session);
    let request = sent(&world, &ask);
    assert_eq!((request.url.as_str(), request.method == Method::Post), ("https://reports.zz/xrpc/com.atproto.moderation.createReport", true));
    // Just as it came
    assert!(matches!(&request.body, Body::Bytes(bytes) if Some(bytes) == ask.body.as_ref()));
    assert_eq!(request.headers.get("content-type"), Some("application/json"));
    let elsewhere = sent(&world, &ask.clone().header("Atproto-Proxy", "did:web:chat.zz#bsky_chat"));
    assert_eq!(token(&world, &alice, &elsewhere), (CHAT.into(), REPORT.into()));
    asked(&world);
    refused(&world, &report(&alice)).is(401, "AuthMissing", "Authentication Required");
    assert_eq!(refused(&world, &Ask::post(REPORT, "{}").bearer(&session)).at("error"), "InvalidRequest");
    assert_eq!(refused(&world, &Ask::post(REPORT, "x").bearer(&session)).status, 400);

    // Whoever moderates gets the reports, unless there is somebody else for them.
    let (world, alice, session) = begin(|config| config.appview = Some(service(VIEW)));
    refused(&world, &report(&alice).bearer(&session)).is(400, "InvalidRequest", &format!("No service configured for {REPORT}"));
}

// ---- Where to

#[test]
fn a_header_that_names_no_service() {
    let (world, _, session) = begin(services);
    publish(&world, "did:web:odd.zz", r##"{"id":"#object","type":"X","serviceEndpoint":{"url":"https://a.zz"}},{"id":"nohash","type":"X","serviceEndpoint":"https://a.zz"}"##);
    publish(&world, "did:web:wrong.zz", "");
    world.net.lock().unwrap().pages.insert("https://liar.zz/.well-known/did.json".into(), Ok((200, format!(r#"{{"id":"{CHAT}"}}"#))));
    let ask = |to: &str| Ask::get(LIKES, "").bearer(&session).header("Atproto-Proxy", to);
    for (to, message) in [
        ("did:web:chat.zz", "no service id specified in proxy header"),
        ("did:web:chat.zz#", "no service id specified in proxy header"),
        ("#bsky_chat", "no did specified in proxy header"),
        ("#", "no did specified in proxy header"),
        ("did:web:chat.zz#a#b", "invalid proxy header format"),
        ("did:web:chat.zz #bsky_chat", "proxy header cannot contain spaces"),
        ("did:web:chat.zz#bsky_chat, did:web:chat.zz#x", "invalid proxy header format"),
        ("nope#bsky_chat", "could not resolve proxy did"),
        ("did:key:zabc#x", "could not resolve proxy did"),
        ("did:web:chat.zz:path#x", "could not resolve proxy did"),
        ("did:web:chat.zz%2Fpath#x", "could not resolve proxy did"),
        ("did:web:me%40chat.zz#x", "could not resolve proxy did"),
        ("https://chat.zz#x", "could not resolve proxy did"),
        ("did:web:ch\u{e4}t.zz#x", "could not resolve proxy did"),
    ] {
        refused(&world, &ask(to)).is(400, "InvalidRequest", message);
    }
    // Two headers are one with a comma and a space.
    let two = ask("did:web:chat.zz#bsky_chat").header("Atproto-Proxy", "did:web:view.zz#bsky_appview");
    refused(&world, &two).is(400, "InvalidRequest", "proxy header cannot contain spaces");
    for (to, message) in [
        ("did:web:chat.zz#nope", "could not resolve proxy did service url"),
        ("did:web:chat.zz#Bsky_chat", "could not resolve proxy did service url"),
        ("did:web:odd.zz#object", "could not resolve proxy did service url"),
        ("did:web:odd.zz#nohash", "could not resolve proxy did service url"),
        ("did:web:wrong.zz#atproto", "could not resolve proxy did service url"),
        ("did:web:liar.zz#bsky_chat", "could not resolve proxy did"),
        ("did:web:unknown.zz#x", "could not resolve proxy did"),
        ("did:plc:aaaaaaaaaaaaaaaaaaaaaaaa#x", "could not resolve proxy did"),
    ] {
        let Err(reply) = world.pass(&ask(to)) else { panic!("{to} is passed on") };
        reply.is(400, "InvalidRequest", message);
        assert!(asked(&world).iter().all(|question| question.contains("/did.json") || question.contains("plc.test")), "{to}");
    }
    // Whatever is wrong with the host that a did:web names, nobody hears what. Only for our own part it is no mistake of theirs.
    for (number, failure) in [Failure::NoSuchName, Failure::Unreachable, Failure::Other, Failure::Unsent].into_iter().enumerate() {
        let host = format!("silent{number}.zz");
        world.net.lock().unwrap().pages.insert(format!("https://{host}/.well-known/did.json"), Err(failure));
        for _ in 0..2 {
            let Err(reply) = world.pass(&ask(&format!("did:web:{host}#x"))) else { panic!() };
            if failure == Failure::Unsent {
                reply.is(500, "InternalServerError", "Internal Server Error");
            } else {
                reply.is(400, "InvalidRequest", "could not resolve proxy did");
            }
        }
        // And for a while the host isn't asked again.
        assert_eq!(asked(&world).len(), 1, "{failure:?}");
    }
    // What we know of a host outlasts that. It is asked again after an hour.
    world.net.lock().unwrap().age = 2 * 60 * 60 * 1000;
    publish(&world, "did:web:old.zz", &entry("#x", "https://old.zz"));
    let old = ask("did:web:old.zz#x");
    assert_eq!(sent(&world, &old).url, "https://old.zz/xrpc/app.bsky.feed.getLikes");
    world.net.lock().unwrap().pages.insert("https://old.zz/.well-known/did.json".into(), Err(Failure::Unreachable));
    asked(&world);
    for count in [1, 0] {
        assert_eq!(sent(&world, &old).url, "https://old.zz/xrpc/app.bsky.feed.getLikes");
        assert_eq!(asked(&world).len(), count);
    }
    // Nobody can say yet whether that DID is right.
    world.net.lock().unwrap().fails_from = Some(0);
    let Err(reply) = world.pass(&ask("did:plc:bbbbbbbbbbbbbbbbbbbbbbbb#x")) else { panic!() };
    reply.is(500, "InternalServerError", "Internal Server Error");
}

#[test]
fn no_document_leads_into_our_network() {
    let (world, _, session) = begin(services);
    for (number, url) in [
        "https://127.0.0.1", "https://127.0.0.1:2583", "https://10.0.0.1", "https://169.254.169.254", "https://[::1]", "https://[::ffff:10.0.0.1]",
        "https://2130706433", "https://0x7f000001", "https://0x7f.0.0.1", "https://127.1", "https://localhost", "https://LOCALHOST.", "https://a.localhost",
        "https://a.LocalHost:80", "https://egress", "https://intranet:8080", "http://chat.zz", "http://egress/mail", "https://chat.zz/path", "https://chat.zz//",
        "https://chat.zz?x", "https://chat.zz/?x=", "https://chat.zz#x", "https://me@chat.zz", "https://me:pw@chat.zz", "https://chat.zz@10.0.0.1",
        "https://chat.zz:", "https://chat.zz:x", "https://chat.zz:123456", "https://chat.zz\\\\@10.0.0.1", "https://ch%61t.zz", "https://chat.zz\\r\\nX: y",
        "https://chat.zz ", " https://chat.zz", "https://", "https:chat.zz", "https:///chat.zz", "ftp://chat.zz", "chat.zz", "", "file:///etc/passwd",
        "https://1.2.3.4.", "https://a.1x",
    ].into_iter().enumerate() {
        let did = format!("did:web:s{number}.zz");
        publish(&world, &did, &entry("#x", url));
        let ask = Ask::get(LIKES, "").bearer(&session).header("Atproto-Proxy", &format!("{did}#x"));
        let Err(reply) = world.pass(&ask) else { panic!("{url} is asked") };
        reply.is(502, "UpstreamFailure", "Upstream service unreachable");
        assert_eq!(asked(&world), [format!("GET https://s{number}.zz/.well-known/did.json")]);
    }
}

#[test]
fn only_known_services_unless_the_operator_says_so() {
    let (world, alice, session) = begin(|config| {
        services(config);
        config.any_service = false;
    });
    publish(&world, MODS, &entry("#atproto_labeler", "https://mods.zz"));
    let ask = |to: &str| Ask::get(LIKES, "").bearer(&session).header("Atproto-Proxy", to);
    for to in ["did:web:chat.zz#bsky_chat", "did:web:unknown.zz#x", "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa#x", "did:web:view.zz.evil.zz#bsky_appview"] {
        refused(&world, &ask(to)).is(400, "InvalidRequest", "this server doesn't pass requests on to that service");
    }
    for (to, aud) in [("did:web:view.zz#bsky_appview", VIEW), ("did:web:mods.zz#atproto_labeler", MODS)] {
        assert_eq!(token(&world, &alice, &sent(&world, &ask(to))).0, aud);
    }

    // As it is without any settings
    let (world, alice, session) = begin(|_| ());
    let ask = |to: &str| Ask::get(LIKES, "").bearer(&session).header("Atproto-Proxy", to);
    refused(&world, &ask("")).is(400, "InvalidRequest", "No service configured for app.bsky.feed.getLikes");
    refused(&world, &ask("did:web:chat.zz#bsky_chat")).is(400, "InvalidRequest", "this server doesn't pass requests on to that service");
    refused(&world, &report(&alice).bearer(&session)).is(400, "InvalidRequest", &format!("No service configured for {REPORT}"));
    let elsewhere = "repo=did:plc:aaaaaaaaaaaaaaaaaaaaaaaa&collection=app.bsky.feed.post&rkey=x";
    refused(&world, &Ask::get("com.atproto.repo.getRecord", elsewhere)).is(400, "InvalidRequest", "Could not locate record");
}

#[test]
fn a_record_from_elsewhere_is_asked_for_as_nobody() {
    let (world, _, session) = begin(services);
    let query = "repo=did:plc:aaaaaaaaaaaaaaaaaaaaaaaa&collection=app.bsky.feed.post&rkey=x";
    let ask = Ask::get("com.atproto.repo.getRecord", query).header("Cookie", "a=b").header("Accept-Language", "fr");
    for ask in [
        ask.clone(),
        ask.clone().bearer(&session),
        // Anybody can ask for this, so nobody chooses who gets the question.
        ask.clone().header("Atproto-Proxy", "did:web:chat.zz#bsky_chat"),
        ask.clone().header("Atproto-Proxy", "nonsense"),
    ] {
        let request = sent(&world, &ask);
        assert_eq!(request.url, format!("https://view.zz/xrpc/com.atproto.repo.getRecord?{query}"));
        let headers = [
            ("accept-language", "fr"), ("accept-encoding", "identity"), ("egress-timeout-ms", "10000"), ("egress-max-body", "10485760"),
            ("egress-redirects", "0"),
        ];
        assert_eq!(all(&request.headers), map(&headers));
        assert_eq!(asked(&world), [""; 0]);
    }
    // What is here isn't anybody else's to answer.
    let mine = world.pass(&Ask::get("com.atproto.repo.getRecord", "repo=alice.pds.test&collection=app.bsky.feed.post&rkey=x"));
    assert_eq!(mine.err().unwrap().at("error"), "RecordNotFound");
}

// ---- What goes along

/// All that a client could try to have passed on, but for what is.
const PRIVATE: [(&str, &str); 22] = [
    ("Cookie", "a=b"), ("Set-Cookie", "a=b"), ("DPoP", "x"), ("Proxy-Authorization", "Basic x"), ("X-Forwarded-For", "192.0.2.9"),
    ("Forwarded", "for=192.0.2.9"), ("X-Real-IP", "192.0.2.9"), ("CF-Connecting-IP", "192.0.2.9"), ("User-Agent", "x"), ("Referer", "https://x.zz"),
    ("Origin", "https://x.zz"), ("Host", "evil.zz"), ("Connection", "X-Atproto-Thing"), ("Keep-Alive", "timeout=5"), ("TE", "trailers"),
    ("Trailer", "X"), ("Upgrade", "h2c"), ("Expect", "100-continue"), ("If-None-Match", "\"e\""), ("X-Custom", "x"),
    ("Egress-Redirects", "5"), ("Egress-Max-Body", "1"),
];

#[test]
fn only_what_is_listed_goes_along() {
    let (world, _, session) = begin(services);
    let mut ask = Ask::get(LIKES, "uri=at%3A%2F%2Fx&a=%20&a=+&b&&c=%C3%A9&d=a/b&e=%").bearer(&session);
    for (name, value) in PRIVATE {
        ask = ask.header(name, value);
    }
    let asked = [("Accept-Language", "fr,en;q=0.5"), ("Atproto-Accept-Labelers", "did:plc:abc;redact"), ("X-Bsky-Topics", "a,b"), ("X-Atproto-Thing", "1"), ("Accept-Encoding", "br")];
    for (name, value) in asked {
        ask = ask.header(name, value);
    }
    let get = ask.clone().header("Content-Type", "text/plain").header("Content-Encoding", "gzip");
    let get = Ask { body: Some(b"stays here".to_vec()), ..get };
    let Ok((mut get, limits)) = world.pass_job(&mut get.job_as(route_for(LIKES), Method::Get)) else { panic!("it isn't passed on") };
    assert_eq!((limits.head_ms, limits.pause_ms, limits.gather, limits.whole_ms), (12_000, 30_000, None, Some(120_000)));
    assert!(get.method == Method::Get && matches!(get.body, Body::Empty));
    // The query as it was sent: `Ask` writes it as `a=b`.
    assert_eq!(get.url, "https://view.zz/xrpc/app.bsky.feed.getLikes?uri=at%3A%2F%2Fx&a=%20&a=+&b=&c=%C3%A9&d=a/b&e=%");
    let authorization = get.headers.get("authorization").unwrap().to_string();
    assert!(!authorization.contains(&session));
    get.headers.remove("authorization");
    let mut expected = map(&[("egress-timeout-ms", "10000"), ("egress-max-body", "10485760"), ("egress-redirects", "0")]);
    expected.extend(asked.iter().map(|(name, value)| (name.to_ascii_lowercase(), value.to_string())));
    assert_eq!(all(&get.headers), expected);

    ask.nsid = MUTE.into();
    let mut post = Ask { body: Some(b"\x1f\x8bjunk".to_vec()), ..ask }.header("Content-Type", "x/y; a=b").header("Content-Encoding", "gzip");
    let mut with_body = sent(&world, &post);
    assert!(with_body.method == Method::Post && matches!(&with_body.body, Body::Bytes(bytes) if bytes == b"\x1f\x8bjunk"));
    with_body.headers.remove("authorization");
    expected.extend(map(&[("content-type", "x/y; a=b"), ("content-encoding", "gzip"), ("content-length", "6"), ("egress-timeout-ms", "60000")]));
    assert_eq!(all(&with_body.headers), expected);

    post.body = Some(Vec::new());
    let without = sent(&world, &post);
    assert!(without.method == Method::Post && matches!(without.body, Body::Empty));
}

// ---- Under the driver

const PATIENCE: Duration = Duration::from_secs(20);

/// A request that the egress proxy got, as far as its head.
pub struct Sent {
    pub first: String,
    pub headers: BTreeMap<String, String>,
    reader: BufReader<TcpStream>,
}

impl Sent {
    fn read(stream: TcpStream) -> Option<Sent> {
        let mut reader = BufReader::new(stream);
        let mut lines = Vec::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).ok()?;
            match line.trim_end() {
                "" => break,
                line => lines.push(line.to_string()),
            }
        }
        let headers = lines.iter().skip(1).filter_map(|line| line.split_once(": ")).map(|(name, value)| (name.to_ascii_lowercase(), value.to_string()));
        Some(Sent { first: lines.first()?.clone(), headers: headers.collect(), reader })
    }

    pub fn body(&mut self, length: usize) -> Vec<u8> {
        let mut body = vec![0; length];
        self.reader.read_exact(&mut body).unwrap();
        body
    }

    pub fn write(&mut self, bytes: &[u8]) {
        let _ = self.reader.get_mut().write_all(bytes);
    }

    /// An answer whose length is said.
    pub fn answer(mut self, status: u16, headers: &str, body: &[u8]) {
        let head = format!("HTTP/1.1 {status} X\r\n{headers}Content-Length: {}\r\n\r\n", body.len());
        self.write(&[head.as_bytes(), body].concat());
    }

    /// Whether the other side has closed the connection by now, or does soon.
    fn is_left(&mut self) -> bool {
        self.reader.get_ref().set_read_timeout(Some(PATIENCE)).unwrap();
        matches!(self.reader.read(&mut [0; 1]), Ok(0))
    }
}

pub struct Site {
    pub world: World,
    pds: Arc<Pds>,
    proxy: Receiver<Sent>,
    pub alice: Reply,
    pub session: String,
}

impl Site {
    pub fn new() -> Site {
        Site::with(services)
    }

    pub fn with(change: impl FnOnce(&mut Config)) -> Site {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, proxy) = channel();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Some(asked) = Sent::read(stream.unwrap()) else { continue };
                if sender.send(asked).is_err() {
                    return;
                }
            }
        });
        Site::at(address, proxy, change)
    }

    fn at(address: SocketAddr, proxy: Receiver<Sent>, change: impl FnOnce(&mut Config)) -> Site {
        let (world, alice, session) = begin(|config| {
            change(config);
            config.egress = address;
        });
        let pds = Arc::new(Pds::new(world.server.clone()));
        Site { world, pds, proxy, alice, session }
    }

    #[track_caller]
    pub fn next(&self) -> Sent {
        self.proxy.recv_timeout(PATIENCE).expect("nobody asks")
    }

    /// Whether nobody has asked anything that a test didn't take with `next`.
    pub fn is_quiet(&self) -> bool {
        self.proxy.try_recv().is_err()
    }

    pub fn begin(&self, method: Method, nsid: &str, more: &[(&str, &str)], session: &str) -> Receiver<Answered> {
        let session = format!("Bearer {session}");
        self.begin_from("192.0.2.9", method, nsid, &[&[("Authorization", session.as_str())], more].concat())
    }

    /// `nsid` may have a query behind it.
    pub fn begin_from(&self, ip: &str, method: Method, nsid: &str, all: &[(&str, &str)]) -> Receiver<Answered> {
        let mut headers = Headers::new();
        for (name, value) in all {
            headers.add(name, value);
        }
        let target = format!("/xrpc/{nsid}");
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        let query = query.split('&').filter_map(|pair| pair.split_once('=')).map(|(name, value)| (name.into(), value.into())).collect();
        let peer: SocketAddr = "127.0.0.1:1234".parse().unwrap();
        let client = Some(ip.parse().unwrap());
        let head = Head { method, target: target.clone(), path: path.into(), query, headers, peer, client, upgrades: false, note: OnceLock::new() };
        assert!(matches!(self.pds.admit(&head), Admit::Body { .. }));
        let (sender, answer) = http::Reply::standin();
        self.pds.handle(Request { head, body: RequestBody::Bytes(Vec::new()) }, sender);
        answer
    }

    /// With the account's session, and a body that is JSON.
    pub fn post(&self, nsid: &str, body: &str) -> Receiver<Answered> {
        let mut headers = Headers::new();
        headers.add("Authorization", &format!("Bearer {}", self.session));
        headers.add("Content-Type", "application/json");
        headers.add("Content-Length", &body.len().to_string());
        let (path, peer) = (format!("/xrpc/{nsid}"), "127.0.0.1:1234".parse().unwrap());
        let client = Some("192.0.2.9".parse().unwrap());
        let head = Head { method: Method::Post, target: path.clone(), path, query: Vec::new(), headers, peer, client, upgrades: false, note: OnceLock::new() };
        assert!(matches!(self.pds.admit(&head), Admit::Body { .. }));
        let (sender, answer) = http::Reply::standin();
        self.pds.handle(Request { head, body: RequestBody::Bytes(body.as_bytes().to_vec()) }, sender);
        answer
    }

    fn get(&self, more: &[(&str, &str)]) -> Receiver<Answered> {
        self.begin(Method::Get, LIKES, more, &self.session)
    }

    /// What the client gets if the other server answers with this, bytes for bytes, and then closes.
    #[track_caller]
    fn relay(&self, more: &[(&str, &str)], pieces: &[&[u8]]) -> Reply {
        let answer = self.get(more);
        let mut sent = self.next();
        for (number, piece) in pieces.iter().enumerate() {
            if number > 0 {
                thread::sleep(Duration::from_millis(5));
            }
            sent.write(piece);
        }
        drop(sent);
        answered(answer)
    }
}

#[track_caller]
fn response(receiver: Receiver<Answered>) -> http::Response {
    match receiver.recv_timeout(PATIENCE).expect("no answer") {
        Answered::Response(response) => response,
        Answered::Upgrade(_) => panic!("a WebSocket"),
    }
}

#[track_caller]
pub fn answered(receiver: Receiver<Answered>) -> Reply {
    reply(response(receiver))
}

#[track_caller]
fn until(what: &str, mut is_so: impl FnMut() -> bool) {
    let end = Instant::now() + PATIENCE;
    while !is_so() {
        assert!(Instant::now() < end, "never: {what}");
        thread::sleep(Duration::from_millis(1));
    }
}

pub fn packed(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    gzip::Compressor::new().gzip(bytes, &mut out);
    out
}

pub const JSON: &str = "Content-Type: application/json; charset=utf-8\r\n";

#[test]
fn only_what_is_listed_comes_back() {
    let site = Site::new();
    let head = "HTTP/1.1 200 X\r\nContent-Type: application/json; charset=utf-8\r\nAtproto-Repo-Rev: 3kaaaaaaaaa2a\r\n\
        Atproto-Content-Labelers: did:plc:x\r\nContent-Language: fr\r\nRetry-After: 1\r\nContent-Length: 2\r\n\
        Set-Cookie: a=b\r\nLocation: https://x.zz/\r\nEtag: \"e\"\r\nVary: X\r\nCache-Control: public, max-age=5\r\nX-Custom: 1\r\n\
        Access-Control-Allow-Origin: https://x.zz\r\nAccess-Control-Allow-Credentials: true\r\nLast-Modified: Thu, 01 Jan 2026 00:00:00 GMT\r\n\
        Connection: close\r\nKeep-Alive: timeout=5\r\nServer: x\r\nWWW-Authenticate: Basic\r\nLink: <x>\r\nStrict-Transport-Security: max-age=1\r\n\
        Content-Security-Policy: x\r\nClear-Site-Data: \"*\"\r\nRefresh: 0; url=https://x.zz\r\nService-Worker-Allowed: /\r\n\r\n";
    let expected = [
        ("access-control-allow-origin", "*"), ("cache-control", "private"), ("vary", "Authorization, Accept-Encoding"),
        ("content-type", "application/json; charset=utf-8"), ("atproto-repo-rev", "3kaaaaaaaaa2a"), ("atproto-content-labelers", "did:plc:x"),
        ("content-language", "fr"), ("retry-after", "1"), WALLS[0], WALLS[1],
    ];
    let whole = site.relay(&[("If-None-Match", "*")], &[head.as_bytes(), b"{}"].concat().chunks(4096).collect::<Vec<_>>());
    assert_eq!((whole.status, whole.text().as_str()), (200, "{}"));
    assert_eq!(all(&whole.headers), map(&expected));
    // As a stream it has its length still.
    let answer = site.get(&[("If-None-Match", "*")]);
    let mut sent = site.next();
    sent.write(head.as_bytes());
    let begun = response(answer);
    sent.write(b"{}");
    let slow = reply(begun);
    assert_eq!((slow.status, slow.text().as_str()), (200, "{}"));
    let mut expected = map(&expected);
    expected.insert("content-length".into(), "2".into());
    assert_eq!(all(&slow.headers), expected);
}

#[test]
fn what_comes_back_is_what_was_sent() {
    let site = Site::new();
    // As one that has nothing to say, or not here
    let html = "Content-Type: text/html\r\nContent-Security-Policy: script-src *\r\nX-Content-Type-Options: x\r\n";
    for (status, headers, body) in [
        (200, "", ""), (302, "Location: https://elsewhere.zz/\r\n", ""), (200, "Content-Type: image/png\r\nContent-Disposition: inline\r\n", "\u{0}png"),
        (200, html, "<script>alert(1)</script>"), (200, "", "<script>alert(1)</script>"),
    ] {
        let reply = site.relay(&[], &[format!("HTTP/1.1 {status} X\r\n{headers}Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes()]);
        assert_eq!((reply.status, reply.text().as_str()), (status, body));
        assert!(reply.headers.get("location").is_none() && reply.headers.get("content-disposition").is_none());
        // To a browser it is a page of ours, so it may do nothing.
        for (name, value) in WALLS {
            assert_eq!((reply.headers.count(name), reply.headers.get(name)), (1, Some(value)), "{status} {headers}");
        }
    }
    // In chunks, and long
    let long: Vec<u8> = (0..300_000u32).map(|i| (i * 7919 % 251) as u8).collect();
    let answer = site.get(&[("Accept-Encoding", "gzip")]);
    let mut sent = site.next();
    sent.write(b"HTTP/1.1 200 X\r\nContent-Type: image/jpeg\r\nTransfer-Encoding: chunked\r\n\r\n");
    let response = response(answer);
    let mut body = long.clone();
    let writer = thread::spawn(move || {
        while !body.is_empty() {
            let rest = body.split_off(body.len().min(40_001));
            sent.write(&[format!("{:x}\r\n", body.len()).as_bytes(), &body, b"\r\n"].concat());
            body = rest;
        }
        sent.write(b"0\r\n\r\n");
    });
    let reply = reply(response);
    writer.join().unwrap();
    assert!(reply.body == long, "{} bytes", reply.body.len());
    assert!(reply.headers.get("content-encoding").is_none());
}

#[test]
fn an_answer_goes_on_while_it_comes() {
    let site = Site::new();
    let answer = site.get(&[]);
    let mut sent = site.next();
    sent.write(b"HTTP/1.1 200 X\r\nContent-Type: application/json\r\nContent-Length: 10\r\n\r\n[1,");
    let Body::Stream(mut source) = response(answer).body else { panic!("it was held back") };
    let waker = http::Waker::standin();
    source.start(waker.clone());
    let mut read = |length: usize| {
        let mut all = Vec::new();
        while all.len() < length {
            match source.next(1 << 16) {
                http::Next::Data(bytes) => all.extend_from_slice(&bytes),
                http::Next::Wait => drop(waker.standin_wait(100)),
                http::Next::End | http::Next::Fail => panic!("it ended after {} bytes", all.len()),
            }
        }
        all
    };
    assert_eq!(read(3), b"[1,");
    sent.write(b"2,3,4");
    assert_eq!(read(5), b"2,3,4");
    sent.write(b",5");
    assert_eq!(read(2), b",5");
}

#[test]
fn an_answer_that_breaks_off_does_not_look_whole() {
    let site = Site::new();
    let answer = site.get(&[]);
    let mut sent = site.next();
    sent.write(b"HTTP/1.1 200 X\r\nContent-Type: application/json\r\nContent-Length: 10\r\n\r\n[1,");
    drop(sent);
    let Body::Stream(mut source) = response(answer).body else { panic!("it was held back") };
    source.start(http::Waker::standin());
    until("it fails", || match source.next(1 << 16) {
        http::Next::End => panic!("it ended well"),
        http::Next::Fail => true,
        _ => false,
    });
}

#[test]
fn what_is_compressed_on_the_way() {
    let site = Site::new();
    let numbers: Vec<String> = (0..2000u64).map(|i| (i * 7919 * 7919 % 100_003).to_string()).collect();
    let body = format!("[{}]", numbers.join(","));
    let packed_text = packed(body.as_bytes());
    // Long enough to be packed again
    assert!(packed_text.len() > 1024);
    let gzip = ("Accept-Encoding", "gzip");
    let answer = |headers: &str, body: &[u8]| [format!("HTTP/1.1 200 X\r\n{headers}Content-Length: {}\r\n\r\n", body.len()).as_bytes(), body].concat();
    let plain = answer(JSON, body.as_bytes());
    for pieces in [vec![&plain[..]], vec![&plain[..200], &plain[200..]]] {
        let reply = site.relay(&[gzip], &pieces);
        assert_eq!(reply.headers.get("content-encoding"), Some("gzip"));
        assert!(reply.headers.get("content-length").is_none());
        assert_eq!(gzip::gunzip(&reply.body, 1 << 20).ok(), Some(body.clone().into_bytes()));
        // Whoever can't read that gets it as it came.
        assert_eq!(site.relay(&[], &pieces).text(), body);
    }
    // Once is enough.
    let packed_already = answer(&format!("{JSON}Content-Encoding: gzip\r\n"), &packed_text);
    for pieces in [vec![&packed_already[..]], vec![&packed_already[..90], &packed_already[90..]]] {
        let reply = site.relay(&[gzip], &pieces);
        assert_eq!((reply.headers.get("content-encoding"), reply.headers.count("content-encoding")), (Some("gzip"), 1));
        assert!(reply.body == packed_text);
        assert_eq!(reply.headers.get("vary"), Some("Authorization, Accept-Encoding"));
    }
    // Nor is it worth it for this.
    let short = answer(JSON, b"[1234,5678]");
    for pieces in [vec![&short[..]], vec![&short[..short.len() - 5], &short[short.len() - 5..]]] {
        let reply = site.relay(&[gzip], &pieces);
        assert_eq!((reply.text().as_str(), reply.headers.get("content-encoding")), ("[1234,5678]", None));
    }
}

#[test]
fn nobody_hears_why_a_server_cannot_be_reached() {
    let site = Site::new();
    let unreachable = (502, "UpstreamFailure", "Upstream service unreachable");
    // The egress proxy says this of a name that leads to a private address, and much else.
    for error in ["forbidden-address", "no-such-name", "dns-failure", "bad-target", "connect-failure", "tls-failure", "timeout", "too-large", "?"] {
        let head = format!("HTTP/1.1 502 X\r\nEgress-Error: {error}\r\nContent-Type: text/plain\r\nContent-Length: 8\r\n\r\n10.0.0.1");
        let reply = site.relay(&[], &[head.as_bytes()]);
        reply.is(unreachable.0, unreachable.1, unreachable.2);
        let said = format!("{:?} {}", all(&reply.headers), reply.text());
        assert!(!said.contains(error) && !said.contains("10.0") && !said.contains("egress"), "{said}");
    }
    let hung_up = site.relay(&[], &[]);
    hung_up.is(unreachable.0, unreachable.1, unreachable.2);
    let nonsense = site.relay(&[], &[b"nonsense\r\n\r\n"]);
    nonsense.is(unreachable.0, unreachable.1, unreachable.2);

    // Nobody listens there.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let site = Site::at(address, channel().1, services);
    answered(site.get(&[])).is(unreachable.0, unreachable.1, unreachable.2);
}

#[test]
fn an_error_is_told_in_our_words() {
    let site = Site::new();
    let long = format!(r#"{{"error":"Long","message":"m","more":"{}"}}"#, "x".repeat(300_000));
    let packed_text = packed(br#"{"error":"Packed","message":"yes"}"#);
    let bomb = packed(long.as_bytes());
    let deep = format!(r#"{{"error":"Deep","message":"m","more":{}{}}}"#, "[".repeat(100), "]".repeat(100));
    let gzip = "Content-Encoding: gzip\r\n";
    let cases: Vec<(u16, String, &[u8], u16, &str, &str)> = vec![
        (400, JSON.into(), br#"{"error":"NotFound","message":"nope","extra":1}"#, 400, "NotFound", "nope"),
        (400, "Content-Type: Application/Problem+JSON\r\n".into(), br#"{"error":"A","message":"b"}"#, 400, "A", "b"),
        (404, String::new(), br#"{"error":"NotFound"}"#, 404, "NotFound", "XRPC Not Supported"),
        (400, JSON.into(), br#"{"error":"","message":7}"#, 400, "InvalidRequest", "Invalid Request"),
        (400, "Content-Type: text/html\r\n".into(), br#"{"error":"A","message":"b"}"#, 400, "InvalidRequest", "Invalid Request"),
        (418, JSON.into(), b"<h1>no</h1>", 418, "InvalidRequest", "Invalid Request"),
        (401, JSON.into(), b"", 401, "AuthenticationRequired", "Authentication Required"),
        (429, JSON.into(), br#"{"error":"X","message":"m"}"#, 429, "X", "m"),
        // The mistake isn't ours.
        (500, JSON.into(), br#"{"error":"X","message":"m"}"#, 502, "X", "m"),
        (500, JSON.into(), b"{}", 502, "UpstreamFailure", "Upstream Failure"),
        (501, JSON.into(), b"{}", 501, "MethodNotImplemented", "Method Not Implemented"),
        (503, JSON.into(), br#"{"error":"X","message":"m"}"#, 503, "X", "m"),
        (504, JSON.into(), b"[]", 504, "UpstreamTimeout", "Upstream Timeout"),
        (599, JSON.into(), b"null", 599, "UpstreamFailure", "Upstream Failure"),
        (400, format!("{JSON}{gzip}"), &packed_text, 400, "Packed", "yes"),
        (400, format!("{JSON}{gzip}"), b"{}", 400, "InvalidRequest", "Invalid Request"),
        (400, format!("{JSON}{gzip}"), &bomb, 400, "InvalidRequest", "Invalid Request"),
        (400, format!("{JSON}Content-Encoding: br\r\n"), br#"{"error":"A","message":"b"}"#, 400, "InvalidRequest", "Invalid Request"),
        (400, JSON.into(), long.as_bytes(), 400, "InvalidRequest", "Invalid Request"),
        (400, JSON.into(), deep.as_bytes(), 400, "InvalidRequest", "Invalid Request"),
    ];
    for (status, headers, body, to, name, message) in cases {
        let more = "Set-Cookie: a=b\r\nRetry-After: 7\r\nAtproto-Repo-Rev: x\r\nX-Custom: 1\r\nContent-Language: fr\r\n";
        let head = format!("HTTP/1.1 {status} X\r\n{headers}{more}Content-Length: {}\r\n\r\n", body.len());
        let whole = [head.as_bytes(), body].concat();
        // It comes at once, or in pieces.
        for pieces in [vec![&whole[..]], vec![head.as_bytes(), &body[..body.len() / 2], &body[body.len() / 2..]]] {
            let reply = site.relay(&[("Accept-Encoding", "gzip")], &pieces);
            reply.is(to, name, message);
            let Json::Object(members) = reply.json() else { unreachable!() };
            assert_eq!(members.len(), 2);
            let expected = [
                ("content-type", "application/json; charset=utf-8"), ("access-control-allow-origin", "*"), ("cache-control", "private"),
                ("vary", "Authorization, Accept-Encoding"), WALLS[0], WALLS[1],
            ];
            assert_eq!(all(&reply.headers), map(&expected), "{status} {name}");
        }
    }
    // It says that there is more, and hangs up.
    let head = format!("HTTP/1.1 400 X\r\n{JSON}Content-Length: 100\r\n\r\n");
    site.relay(&[], &[head.as_bytes(), br#"{"error":"A","message":"b"}"#]).is(400, "InvalidRequest", "Invalid Request");
}

#[test]
fn an_answer_to_head_has_a_length_and_nothing_else() {
    let site = Site::new();
    let answer = site.begin(Method::Head, LIKES, &[("Accept-Encoding", "gzip")], &site.session);
    let sent = site.next();
    assert_eq!(sent.first, "HEAD https://view.zz/xrpc/app.bsky.feed.getLikes HTTP/1.1");
    { sent }.write(format!("HTTP/1.1 200 X\r\n{JSON}Content-Length: 5000\r\n\r\n").as_bytes());
    let response = response(answer);
    assert!(response.status == 200 && matches!(response.body, Body::Empty));
    assert_eq!((response.headers.get("content-length"), response.headers.get("content-encoding")), (Some("5000"), None));
}

#[test]
fn one_account_cannot_take_every_place() {
    const EACH: usize = 32;
    let site = Site::new();
    let bob = site.world.account("bob").at("accessJwt");
    let from = |session: &str| site.begin(Method::Get, LIKES, &[], session);
    let mut waiting: Vec<_> = (0..EACH).map(|_| (from(&site.session), site.next())).collect();
    let is_full = || answered(from(&site.session)).is(503, "NotEnoughResources", "Not Enough Resources");
    is_full();
    let theirs = from(&bob);
    site.next().answer(200, JSON, b"{}");
    answered(theirs).ok();

    // An answer that is there gives the place back.
    let (answer, sent) = waiting.pop().unwrap();
    sent.answer(200, JSON, b"{}");
    answered(answer).ok();
    waiting.push((from(&site.session), site.next()));
    is_full();

    // One that is still coming keeps it, until it has ended or nobody wants it any more.
    for is_wanted in [true, false] {
        let (answer, mut sent) = waiting.pop().unwrap();
        sent.write(format!("HTTP/1.1 200 X\r\n{JSON}Content-Length: 4\r\n\r\n[1").as_bytes());
        let response = response(answer);
        is_full();
        if is_wanted {
            sent.write(b"2]");
            assert_eq!(reply(response).text(), "[12]");
        } else {
            drop(response);
            assert!(sent.is_left());
        }
        waiting.push((from(&site.session), site.next()));
        is_full();
    }

    // Who has no session counts by network, and doesn't take anything from those who have one.
    let nobody = |ip: &str| {
        let query = "repo=did:plc:aaaaaaaaaaaaaaaaaaaaaaaa&collection=app.bsky.feed.post&rkey=x";
        site.begin_from(ip, Method::Get, &format!("com.atproto.repo.getRecord?{query}"), &[])
    };
    // An eighth of what is free: 15 with 114 left of 128.
    let theirs: Vec<_> = (0..15).map(|_| (nobody("192.0.2.1"), site.next())).collect();
    answered(nobody("192.0.2.1")).is(503, "NotEnoughResources", "Not Enough Resources");
    let other = nobody("192.0.2.2");
    site.next().answer(200, JSON, b"{}");
    answered(other).ok();
    drop(theirs);

    // Another account makes no more of an address than an eighth: 57 with 456 left of 512.
    let theirs: Vec<_> = (EACH..57).map(|_| (from(&bob), site.next())).collect();
    answered(from(&bob)).is(503, "NotEnoughResources", "Not Enough Resources");
    let session = format!("Bearer {bob}");
    let elsewhere = site.begin_from("192.0.2.10", Method::Get, LIKES, &[("Authorization", &session)]);
    site.next().answer(200, JSON, b"{}");
    answered(elsewhere).ok();
    drop(theirs);

    let line = site.world.server.refusals.line(Instant::now(), true).unwrap();
    assert!(line.contains(" 7 (no place among the requests that are passed on)"), "{line}");
}

/// Over sockets, since only a connection makes a body that is still coming.
#[test]
fn a_long_body_goes_on_while_it_comes() {
    let site = Site::new();
    let door = Door::open(&site);
    let part = vec![b'x'; 100_000];
    for is_chunked in [false, true] {
        let mut client = door.post(MUTE, if is_chunked { None } else { Some(2 * part.len()) });
        let piece = if is_chunked { chunk(&part) } else { part.clone() };
        client.write_all(&piece).unwrap();
        // The other server has all of the first part before the client sends the second.
        let mut sent = site.next();
        assert_eq!(sent.first, format!("POST https://view.zz/xrpc/{MUTE} HTTP/1.1"));
        assert_eq!((sent.headers.get("content-type").map(|it| it.as_str()), sent.headers.contains_key("content-length")), (Some("x/y"), !is_chunked));
        let mut first = 0;
        while first < part.len() {
            first += read_part(&mut sent, is_chunked, part.len() - first);
        }
        client.write_all(&piece).unwrap();
        let mut second = 0;
        while second < part.len() {
            second += read_part(&mut sent, is_chunked, part.len() - second);
        }
        if is_chunked {
            client.write_all(b"0\r\n\r\n").unwrap();
            assert_eq!(sent.body(5), b"0\r\n\r\n");
        }
        sent.answer(200, JSON, b"{\"is\":\"done\"}");
        assert!(hear(&mut client, "{\"is\":\"done\"}").starts_with("HTTP/1.1 200 "));
    }
    // Without a session nobody gets that far.
    let mut client = TcpStream::connect(door.address).unwrap();
    client.write_all(format!("POST /xrpc/{MUTE} HTTP/1.1\r\nHost: pds.test\r\nContent-Length: 200000\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
    client.shutdown(std::net::Shutdown::Write).unwrap();
    let mut answer = String::new();
    client.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 401 ") && answer.contains("AuthMissing"), "{answer}");
    assert!(site.is_quiet());
}

/// The server on a port.
struct Door {
    address: SocketAddr,
    session: String,
    stop: http::Stop,
    server: Option<thread::JoinHandle<()>>,
}

impl Door {
    fn open(site: &Site) -> Door {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let mut options = http::ServerOptions::new();
        let stop = http::Stop::new();
        options.stop = Some(stop.clone());
        let pds = site.pds.clone();
        let server = Some(thread::spawn(move || http::serve(listener, pds, &options).unwrap()));
        Door { address, session: site.session.clone(), stop, server }
    }

    /// The head of a request with a body of this length, or with one in chunks.
    fn post(&self, nsid: &str, length: Option<usize>) -> TcpStream {
        let mut client = TcpStream::connect(self.address).unwrap();
        client.set_read_timeout(Some(PATIENCE)).unwrap();
        let framing = length.map_or("Transfer-Encoding: chunked".into(), |length| format!("Content-Length: {length}"));
        let session = &self.session;
        let head = format!("POST /xrpc/{nsid} HTTP/1.1\r\nHost: pds.test\r\nAuthorization: Bearer {session}\r\nContent-Type: x/y\r\n{framing}\r\n\r\n");
        client.write_all(head.as_bytes()).unwrap();
        client
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        self.stop.stop();
        let _ = self.server.take().unwrap().join();
    }
}

fn chunk(bytes: &[u8]) -> Vec<u8> {
    [format!("{:x}\r\n", bytes.len()).as_bytes(), bytes, b"\r\n"].concat()
}

/// What the client gets, up to the end that it has to have.
#[track_caller]
fn hear(client: &mut TcpStream, end: &str) -> String {
    let mut answer = Vec::new();
    while !answer.ends_with(end.as_bytes()) {
        let mut bytes = [0; 4096];
        let count = client.read(&mut bytes).unwrap_or(0);
        assert!(count > 0, "{}", String::from_utf8_lossy(&answer));
        answer.extend_from_slice(&bytes[..count]);
    }
    String::from_utf8(answer).unwrap()
}

const TOO_LONG: &str = "{\"error\":\"PayloadTooLarge\",\"message\":\"request entity too large\"}";
const TOO_SLOW: &str = "{\"error\":\"RequestTimeout\",\"message\":\"The body came too slowly\"}";

#[test]
fn a_body_has_an_end() {
    const MOST: usize = 300_000;
    let site = Site::with(|config| {
        services(config);
        config.pass_limit = MOST as u64;
    });
    let door = Door::open(&site);
    let body = vec![b'x'; MOST];
    // One that says so asks nobody. That it may not go on at all is said first.
    let mut client = door.post(MUTE, Some(MOST + 1));
    assert!(hear(&mut client, TOO_LONG).starts_with("HTTP/1.1 413 "));
    let mut client = door.post("com.atproto.server.activateAccounts", Some(MOST + 1));
    assert!(hear(&mut client, "}").starts_with("HTTP/1.1 501 "));
    let mut client = TcpStream::connect(door.address).unwrap();
    client.write_all(format!("POST /xrpc/{MUTE} HTTP/1.1\r\nHost: pds.test\r\nContent-Length: {}\r\n\r\n", MOST + 1).as_bytes()).unwrap();
    assert!(hear(&mut client, "}").starts_with("HTTP/1.1 401 "));
    assert!(site.is_quiet());

    // One that doesn't is counted, and the other server never hears that it had an end.
    for more in [0, 1] {
        let mut client = door.post(MUTE, None);
        client.write_all(&chunk(&body)).unwrap();
        let mut sent = site.next();
        if more > 0 {
            client.write_all(&chunk(b"y")).unwrap();
            assert!(hear(&mut client, TOO_LONG).starts_with("HTTP/1.1 413 "));
            let mut all = Vec::new();
            sent.reader.read_to_end(&mut all).unwrap();
            assert!(all.len() <= MOST + 1000 && all.ends_with(b"x\r\n"), "{}", String::from_utf8_lossy(&all[all.len() - 20..]));
        } else {
            client.write_all(b"0\r\n\r\n").unwrap();
            let mut size = 0;
            while size < MOST {
                size += read_part(&mut sent, true, MOST - size);
            }
            assert_eq!(sent.body(5), b"0\r\n\r\n");
            sent.answer(200, JSON, b"{\"is\":\"done\"}");
            hear(&mut client, "{\"is\":\"done\"}");
        }
    }
    // And one that says that it is just as long as it may be goes on.
    let mut client = door.post(MUTE, Some(MOST));
    client.write_all(&body).unwrap();
    let mut sent = site.next();
    assert_eq!(sent.body(MOST), body);
    sent.answer(200, JSON, b"{}");
    hear(&mut client, "\r\n\r\n{}");
}

/// It takes ten seconds, and there is no clock here that a test could turn. So all of them are slow at the same time.
#[test]
fn a_body_that_comes_too_slowly_loses_its_place() {
    let site = Site::new();
    let door = Door::open(&site);
    let began = Instant::now();
    // How much the client sends at first, how much after that, how often and how many times, and after how long it has to hear that it is over.
    let slow = |first: usize, later: usize, every: Duration, times: usize, end: f64| {
        let mut client = door.post(MUTE, Some(1 << 20));
        client.write_all(&vec![b'x'; first]).unwrap();
        let sent = site.next();
        let mut writer = client.try_clone().unwrap();
        thread::spawn(move || {
            for _ in 0..times {
                thread::sleep(every);
                if writer.write_all(&vec![b'x'; later]).is_err() {
                    return;
                }
            }
        });
        let ended = thread::spawn(move || {
            let answer = hear(&mut client, TOO_SLOW);
            assert!(answer.starts_with("HTTP/1.1 408 "), "{answer}");
            let time = began.elapsed().as_secs_f64();
            assert!((end - 0.1..end + 1.5).contains(&time), "{time} and not {end}");
        });
        (ended, sent)
    };
    let tenth = Duration::from_millis(100);
    let silent = slow(0, 0, tenth, 0, 10.0);
    // What it sent at once gives it 10 s more in all, but not at a time.
    let quick_at_first = slow(160 << 10, 0, tenth, 0, 10.0);
    let a_byte_at_a_time = slow(0, 1, tenth, 1000, 10.0);
    // It was woken once when it wasn't over yet.
    let silent_later = slow(0, 32 << 10, Duration::from_secs(1), 1, 11.0);
    // 20 KiB each second is more than 16, so this one goes on. It has sent 200 KiB when the others end.
    let mut steady = door.post(MUTE, Some(1 << 20));
    let mut theirs = site.next();
    for _ in 0..115 {
        steady.write_all(&[b'x'; 2 << 10]).unwrap();
        thread::sleep(tenth);
    }
    for (ended, mut sent) in [silent, quick_at_first, a_byte_at_a_time, silent_later] {
        ended.join().unwrap();
        let mut all = Vec::new();
        sent.reader.read_to_end(&mut all).unwrap();
        assert!(all.len() < 1 << 20);
    }
    steady.write_all(&vec![b'x'; (1 << 20) - 115 * (2 << 10)]).unwrap();
    theirs.body(1 << 20);
    theirs.answer(200, JSON, b"{}");
    hear(&mut steady, "\r\n\r\n{}");
}

/// Some of the body: a piece of at most so many bytes, or a chunk of it.
fn read_part(sent: &mut Sent, is_chunked: bool, most: usize) -> usize {
    if !is_chunked {
        return sent.body(most).len();
    }
    let mut line = String::new();
    sent.reader.read_line(&mut line).unwrap();
    let length = usize::from_str_radix(line.trim(), 16).unwrap();
    assert!(length <= most && sent.body(length + 2).ends_with(b"\r\n"));
    length
}
