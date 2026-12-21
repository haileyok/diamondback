//! What an account has set for app.bsky, and who may see and set which of it.

use super::proxy::{all, asked, entry, publish, refused, sent, services, token as token_of};
use super::sessions::{account, app_password, go, number_of, sign_in};
use super::status::meanwhile;
use super::steps::{Stranger, change, put, row};
use crate::world::{Ask, Reply, World, service};
use cbor::Value;
use curve::{Curve, SecretKey};
use http::{Body, Method};
use server::Step;
use store::{Batch, Reads};

const GET: &str = "app.bsky.actor.getPreferences";
const PUT: &str = "app.bsky.actor.putPreferences";
const VIEW: &str = "did:web:view.zz";
const OTHER: &str = "did:web:other.zz#bsky_appview";
const TAGS: &str = r#"{"$type":"app.bsky.actor.defs#interestsPref","tags":["b","a"]}"#;
const ADULT: &str = r#"{"$type":"app.bsky.actor.defs#adultContentPref","enabled":true}"#;

fn born(date: &str) -> String {
    format!(r#"{{"$type":"app.bsky.actor.defs#personalDetailsPref","birthDate":"{date}"}}"#)
}

fn age(years: [bool; 3]) -> String {
    let [a, b, c] = years;
    format!(r#"{{"isOverAge13":{a},"isOverAge16":{b},"isOverAge18":{c},"$type":"app.bsky.actor.defs#declaredAgePref"}}"#)
}

fn list(prefs: &[&str]) -> String {
    format!(r#"{{"preferences":[{}]}}"#, prefs.join(","))
}

fn set(token: &str, prefs: &[&str]) -> Ask {
    Ask::post(PUT, &list(prefs)).bearer(token)
}

fn seen(world: &World, token: &str) -> String {
    let reply = world.ask(&Ask::get(GET, "").bearer(token)).ok();
    assert_eq!(all(&reply.headers).get("cache-control").map(|it| it.as_str()), Some("private"));
    assert_eq!(reply.headers.get("content-type"), Some("application/json; charset=utf-8"));
    reply.text()
}

/// An answer that says nothing but that it is done.
#[track_caller]
fn done(world: &World, ask: &Ask) {
    let reply = world.ask(ask).ok();
    assert!(reply.body.is_empty() && reply.headers.get("content-type").is_none());
}

/// A world with an AppView, an account, its session, and those of an app password without and with the privilege.
fn begin() -> (World, Reply, String, [String; 2]) {
    let world = World::with(services);
    let alice = account(&world, "alice");
    let did = alice.at("did");
    let session = |password: &str| go(&world, &sign_in("alice.pds.test", password)).ok().at("accessJwt");
    app_password(&world, &did, "plain", "aaaa-bbbb-cccc-dddd", false);
    app_password(&world, &did, "privileged", "eeee-ffff-gggg-hhhh", true);
    let apps = [session("aaaa-bbbb-cccc-dddd"), session("eeee-ffff-gggg-hhhh")];
    let token = alice.at("accessJwt");
    asked(&world);
    (world, alice, token, apps)
}

fn stored(world: &World, account: &Reply) -> Option<String> {
    row(world, number_of(world, account), b"n/").map(|row| String::from_utf8(row).unwrap())
}

/// The year that it is, as the server sees it.
fn year(world: &World) -> i32 {
    let events = world.events();
    let Some(Value::Text(time)) = events[events.len() - 1].1.get("time") else { panic!("no time") };
    time[..4].parse().unwrap()
}

/// A row can be 299 KB, and what it costs to parse goes by what is in it. So an event loop leaves a long one to the disk's thread, whoever wants it.
#[test]
fn an_event_loop_parses_no_long_row() {
    let (world, alice, token, _) = begin();
    let number = number_of(&world, &alice);
    for (length, is_long) in [(16 << 10, false), ((16 << 10) + 1, true)] {
        let start = r#"[{"$type":"app.bsky.actor.defs#x","a":""#;
        let row = format!("{start}{}\"}}]", "x".repeat(length - start.len() - 3));
        assert_eq!(row.len(), length);
        put(&world, number, vec![(b"n/".to_vec(), Some(row.clone().into_bytes()))]);
        for ask in [Ask::get(GET, "").bearer(&token), set(&token, &[TAGS])] {
            assert_eq!(matches!(ask.job().run(&world.server, Reads::Cached), Step::Cold), is_long, "{length}, {}", ask.nsid);
        }
        put(&world, number, vec![(b"n/".to_vec(), Some(row.clone().into_bytes()))]);
        assert_eq!(seen(&world, &token), format!(r#"{{"preferences":{row}}}"#));
        done(&world, &set(&token, &[TAGS]));
        assert_eq!(seen(&world, &token), list(&[TAGS]));
    }
}

#[test]
fn what_is_set_is_there() {
    let (world, alice, token, _) = begin();
    let bob = account(&world, "bob").at("accessJwt");
    asked(&world);
    assert_eq!(seen(&world, &token), list(&[]));
    // Also what nobody has heard of, and twice the same; and a record can't have such a number.
    let odd = r#"{"$type":"app.bsky.x.y#z","n":1.5,"a":[null,{"b":"\ud83d\ude00\ud800"}]}"#;
    let same = r#"{"$type":"app.bsky.x.y#z","n":1.5,"a":[null,{"b":"😀\ud800"}]}"#;
    let bare = r#"{"$type":"app.bsky"}"#;
    done(&world, &set(&token, &[TAGS, odd, bare, ADULT, bare]));
    assert_eq!(seen(&world, &token), list(&[TAGS, same, bare, ADULT, bare]));
    assert_eq!(seen(&world, &bob), list(&[]));
    // All of it at once
    done(&world, &set(&token, &[ADULT]));
    assert_eq!(seen(&world, &token), list(&[ADULT]));
    done(&world, &set(&token, &[]));
    assert_eq!(seen(&world, &token), list(&[]));
    assert_eq!(asked(&world), [""; 0]);

    // No event, and no commit
    assert_eq!(world.events().len(), 8);
    done(&world, &set(&token, &[TAGS]));
    assert_eq!(world.events().len(), 8);
    // The same once more isn't written again.
    let submits = world.server.store.standin_submits();
    done(&world, &set(&token, &[TAGS]));
    assert_eq!(world.server.store.standin_submits(), submits);
    // From the disk
    let number = number_of(&world, &alice);
    world.server.store.standin_cold(number);
    assert_eq!(seen(&world, &token), list(&[TAGS]));
    world.server.store.standin_cold(number);
    done(&world, &set(&token, &[ADULT, TAGS]));
    assert_eq!(stored(&world, &alice), Some(format!("[{ADULT},{TAGS}]")));
}

#[test]
fn an_app_password_does_not_hear_when_somebody_was_born() {
    let (world, alice, token, apps) = begin();
    let birth = born("1990-05-04T00:00:00.000Z");
    let grown = age([true; 3]);
    done(&world, &set(&token, &[TAGS, &birth, ADULT]));
    assert_eq!(seen(&world, &token), list(&[TAGS, &birth, ADULT, &grown]));
    for app in &apps {
        assert_eq!(seen(&world, app), list(&[TAGS, ADULT, &grown]));
        // Nor can it say something else
        let other = born("2020-05-04T00:00:00.000Z");
        let message = "Do not have authorization to set preferences: app.bsky.actor.defs#personalDetailsPref";
        world.ask(&set(app, &[TAGS, &other])).is(400, "InvalidRequest", message);
        world.ask(&set(app, &[&other, ADULT, &birth])).is(400, "InvalidRequest", &format!("{message}, app.bsky.actor.defs#personalDetailsPref"));
        assert_eq!(seen(&world, &token), list(&[TAGS, &birth, ADULT, &grown]));
    }
    // What it can't see stays when it sets the rest.
    done(&world, &set(&apps[0], &[ADULT]));
    assert_eq!(seen(&world, &token), list(&[&birth, ADULT, &grown]));
    done(&world, &set(&apps[1], &[]));
    assert_eq!(seen(&world, &token), list(&[&birth, &grown]));
    assert_eq!(stored(&world, &alice), Some(format!("[{birth}]")));
    // A client sends back what it was given. The age is none that anybody can set.
    done(&world, &set(&apps[0], &[&age([false; 3]), TAGS, &grown]));
    assert_eq!(seen(&world, &apps[0]), list(&[TAGS, &grown]));
    done(&world, &set(&token, &[&grown, TAGS]));
    assert_eq!((seen(&world, &token), stored(&world, &alice)), (list(&[TAGS]), Some(format!("[{TAGS}]"))));
}

#[test]
fn how_old_somebody_is() {
    let (world, alice, token, _) = begin();
    let now = year(&world);
    let shown = |prefs: &[&str]| {
        done(&world, &set(&token, prefs));
        let reply = seen(&world, &token);
        reply.strip_prefix(&list(prefs)[..list(prefs).len() - 2]).unwrap().trim_start_matches(',').trim_end_matches("]}").to_string()
    };
    for (years, is) in [
        (0, [false, false, false]),
        (12, [false, false, false]),
        (13, [true, false, false]),
        (15, [true, false, false]),
        (16, [true, true, false]),
        (17, [true, true, false]),
        (18, [true, true, true]),
        (100, [true, true, true]),
        (-1, [false, false, false]),
    ] {
        // That birthday has been this year, whatever day it is.
        assert_eq!(shown(&[&born(&format!("{}-01-01T00:00:00Z", now - years))]), age(is), "{years}");
    }
    // The first one counts, and one that says nothing hides all others.
    let (old, young) = (born("1990-05-04T00:00:00Z"), born(&format!("{now}-01-01T00:00:00Z")));
    let nothing = r#"{"$type":"app.bsky.actor.defs#personalDetailsPref"}"#;
    assert_eq!(shown(&[TAGS, &old, &young]), age([true; 3]));
    assert_eq!(shown(&[&young, &old]), age([false; 3]));
    assert_eq!(shown(&[nothing, &old]), "");
    assert_eq!(shown(&[TAGS]), "");
    // Nobody gets a date that is none in there now, but it would be no reason to stop.
    put(&world, number_of(&world, &alice), vec![(b"n/".to_vec(), Some(format!("[{}]", born("x")).into_bytes()))]);
    assert_eq!(seen(&world, &token), list(&[&born("x"), &age([false; 3])]));
}

#[test]
fn what_nobody_can_set() {
    let (world, alice, token, apps) = begin();
    done(&world, &set(&token, &[TAGS]));
    let personal = born("1990-05-04T00:00:00Z");
    let outside = "Some preferences are not in the app.bsky namespace";
    for (prefs, message) in [
        (vec![r#"{"$type":"com.example.x"}"#], outside),
        (vec![ADULT, r#"{"$type":"app.bskyx.y"}"#], outside),
        (vec![r#"{"$type":"app.bsk"}"#, ADULT], outside),
        (vec![r#"{"$type":"App.bsky.x"}"#], outside),
        (vec![r#"{"$type":"app.bsky#x"}"#], outside),
        // What an app password may not set comes after that.
        (vec![&personal, r#"{"$type":"com.example.x"}"#], outside),
    ] {
        world.ask(&set(&apps[0], &prefs)).is(400, "InvalidRequest", message);
    }
    for prefs in [vec!["{}"], vec![ADULT, r#"{"$type":1}"#], vec!["1"], vec!["null"], vec![r#"{"$type":"app.bsky.actor.defs#adultContentPref","enabled":1}"#], vec![&born("1990")]] {
        let reply = world.ask(&set(&token, &prefs));
        assert_eq!((reply.status, reply.at("error").as_str()), (400, "InvalidRequest"), "{prefs:?}");
    }
    // What the lexicon has a value for needn't be said, and then it is kept with it.
    done(&world, &set(&token, &[TAGS, r#"{"$type":"app.bsky.actor.defs#adultContentPref"}"#]));
    assert_eq!(seen(&world, &token), list(&[TAGS, &ADULT.replace("true", "false")]));
    done(&world, &set(&token, &[TAGS]));
    for body in ["{}", r#"{"preferences":{}}"#, "[]", r#"{"preferences":null}"#] {
        assert_eq!(world.ask(&Ask::post(PUT, body).bearer(&token)).status, 400, "{body}");
    }
    assert_eq!(stored(&world, &alice), Some(format!("[{TAGS}]")));
}

#[test]
fn whoever_is_taken_down_can_still_read() {
    let (world, alice, token, apps) = begin();
    let (did, birth) = (alice.at("did"), born("1990-05-04T00:00:00Z"));
    done(&world, &set(&token, &[&birth, TAGS]));
    change(&world, &did, |account| account.deactivated = Some(1));
    done(&world, &set(&token, &[&birth, ADULT]));
    done(&world, &set(&apps[0], &[TAGS]));
    assert_eq!(seen(&world, &token), list(&[&birth, TAGS, &age([true; 3])]));

    change(&world, &did, |account| (account.epoch, account.takedown) = (1, Some("x".into())));
    let body = r#"{"identifier":"alice.pds.test","password":"alice-pass","allowTakendown":true}"#;
    let down = go(&world, &Ask::post("com.atproto.server.createSession", body)).ok().at("accessJwt");
    // It doesn't say whether it came with the account's own password, so it sees what an app password does.
    assert_eq!(seen(&world, &down), list(&[TAGS, &age([true; 3])]));
    for ask in [set(&token, &[ADULT]), set(&apps[0], &[ADULT]), Ask::get(GET, "").bearer(&token)] {
        world.ask(&ask).is(401, "AccountTakedown", "Account has been taken down");
    }
    world.ask(&set(&down, &[ADULT])).is(400, "InvalidToken", "Bad token scope");
    assert_eq!(stored(&world, &alice), Some(format!("[{birth},{TAGS}]")));

    // Gone
    let deletions = vec![number_of(&world, &alice)];
    let batch = Batch { expect: Vec::new(), accounts: Vec::new(), commits: Vec::new(), meta: Vec::new(), deletions, events: Vec::new() };
    assert!(world.server.store.submit(batch).is_ok());
    world.ask(&Ask::get(GET, "").bearer(&token)).is(400, "NotFound", "Repo not found");
    world.ask(&set(&token, &[ADULT])).is(403, "AccountNotFound", "Account not found");
}

#[test]
fn nobody_else_sees_or_sets_them() {
    let (world, alice, token, _) = begin();
    done(&world, &set(&token, &[TAGS]));
    let stranger = Stranger::new(&world, "stranger");
    let did = alice.at("did");
    for ask in [Ask::get(GET, &format!("did={did}")), Ask::post(PUT, &list(&[ADULT]))] {
        refused(&world, &ask).is(401, "AuthMissing", "Authentication Required");
        refused(&world, &ask.clone().admin()).is(400, "InvalidToken", "Unexpected authorization type");
        refused(&world, &ask.clone().bearer(&stranger.token(&ask.nsid))).is(400, "InvalidToken", "Token could not be verified");
        let reply = refused(&world, &ask.clone().bearer(&alice.at("refreshJwt")));
        assert_eq!((reply.status, reply.at("error").as_str()), (400, "InvalidToken"));
        let reply = refused(&world, &ask.clone().header("Authorization", "Bearer"));
        reply.is(400, "InvalidToken", "Malformed authorization header");
        // As in the reference
        assert_eq!(reply.headers.get("cache-control"), if ask.nsid == GET { Some("private") } else { None });
    }
    // The parameter is the moderators', and nobody else gets anything by it.
    let bob = account(&world, "bob").at("accessJwt");
    assert_eq!(world.ask(&Ask::get(GET, &format!("did={did}")).bearer(&bob)).ok().text(), list(&[]));
    assert_eq!(stored(&world, &alice), Some(format!("[{TAGS}]")));
}

#[test]
fn a_moderator_sees_them_all() {
    let mods = Stranger::new(&World::new(), "moderation");
    let world = World::with(|config| {
        config.appview = Some(service(VIEW));
        config.moderation = Some(service(&mods.did));
        config.any_service = true;
    });
    let mods = Stranger::new(&world, "moderation");
    let alice = account(&world, "alice");
    let (did, token) = (alice.at("did"), alice.at("accessJwt"));
    let birth = born("1990-05-04T00:00:00Z");
    done(&world, &set(&token, &[TAGS, &birth]));
    change(&world, &did, |account| account.takedown = Some("x".into()));
    let ask = |query: &str| Ask::get(GET, query).bearer(&mods.token(GET));
    let whole = list(&[TAGS, &birth, &age([true; 3])]);
    let reply = world.ask(&ask(&format!("did={did}"))).ok();
    assert_eq!((reply.text(), reply.headers.get("cache-control")), (whole.clone(), Some("private")));
    assert_eq!(world.ask(&ask(&format!("did=&did={did}&x=1"))).ok().text(), whole);
    for query in [String::new(), "did=".into(), "did=alice.pds.test".into(), format!("did={did}&did={did}"), format!("DID={did}")] {
        world.ask(&ask(&query)).is(400, "InvalidRequest", "Invalid or missing did parameter");
    }
    world.ask(&ask("did=did:plc:aaaaaaaaaaaaaaaaaaaaaaaa")).is(400, "NotFound", "Repo not found");
    // They are the ones that are here.
    asked(&world);
    let elsewhere = ask(&format!("did={did}")).header("Atproto-Proxy", OTHER);
    refused(&world, &elsewhere).is(400, "InvalidRequest", "Moderator requests cannot be proxied to other app views");

    // What isn't right about its token isn't said, since it could have been a session's.
    let unverified = |ask: &Ask| world.ask(ask).is(400, "InvalidToken", "Token could not be verified");
    unverified(&Ask::get(GET, &format!("did={did}")).bearer(&mods.token(PUT)));
    unverified(&Ask::get(GET, &format!("did={did}")).bearer(&format!("{}x", mods.token(GET))));
    let liar = Stranger { did: mods.did.clone(), key: SecretKey::from_bytes(Curve::K256, &[5; 32]).unwrap() };
    unverified(&Ask::get(GET, &format!("did={did}")).bearer(&liar.token(GET)));
    // And it sets nothing.
    unverified(&Ask::post(PUT, &list(&[])).bearer(&mods.token(PUT)));
    assert_eq!(stored(&world, &alice), Some(format!("[{TAGS},{birth}]")));
}

#[test]
fn whoever_uses_another_appview_has_theirs_there() {
    let (world, alice, token, apps) = begin();
    publish(&world, "did:web:other.zz", &entry("#bsky_appview", "https://other.zz"));
    done(&world, &set(&token, &[TAGS]));
    let named = |ask: Ask, to: &str| ask.header("Atproto-Proxy", to);
    // Ours, whether or not it is named
    for to in ["", "did:web:view.zz#bsky_appview"] {
        let reply = world.ask(&named(Ask::get(GET, "").bearer(&token), to)).ok();
        assert_eq!(reply.text(), list(&[TAGS]));
        done(&world, &named(set(&token, &[TAGS]), to));
    }
    assert_eq!(asked(&world), [""; 0]);

    let request = sent(&world, &named(Ask::get(GET, "").bearer(&token), OTHER));
    assert_eq!((request.url.as_str(), request.method == Method::Get), ("https://other.zz/xrpc/app.bsky.actor.getPreferences", true));
    assert_eq!(token_of(&world, &alice, &request), ("did:web:other.zz".into(), GET.into()));
    let ask = named(set(&token, &[ADULT, &born("1990-05-04T00:00:00Z")]), OTHER);
    let request = sent(&world, &ask);
    assert_eq!((request.url.as_str(), request.method == Method::Post), ("https://other.zz/xrpc/app.bsky.actor.putPreferences", true));
    assert_eq!(token_of(&world, &alice, &request), ("did:web:other.zz".into(), PUT.into()));
    assert!(matches!(&request.body, Body::Bytes(bytes) if Some(bytes) == ask.body.as_ref()));
    // Nothing of it is here.
    assert_eq!(stored(&world, &alice), Some(format!("[{TAGS}]")));
    sent(&world, &named(Ask::get(GET, "").bearer(&apps[0]), OTHER));
    asked(&world);

    // The walls are those of every request that goes on.
    let twice = named(named(Ask::get(GET, "").bearer(&token), "did:web:view.zz#bsky_appview"), "did:web:view.zz#bsky_appview");
    refused(&world, &twice).is(400, "InvalidRequest", "proxy header cannot contain spaces");
    refused(&world, &named(Ask::get(GET, "").bearer(&token), VIEW)).is(400, "InvalidRequest", "no service id specified in proxy header");
    refused(&world, &named(set(&token, &["{}"]), OTHER));
    change(&world, &alice.at("did"), |account| account.takedown = Some("x".into()));
    for ask in [Ask::get(GET, "").bearer(&token), set(&token, &[ADULT])] {
        refused(&world, &named(ask, OTHER)).is(401, "AccountTakedown", "Account has been taken down");
    }
}

/// Nothing leaves this server, and nothing is kept that an AppView would be asked for, unless the operator names one.
#[test]
fn without_an_appview_there_are_none() {
    let world = World::new();
    let alice = account(&world, "alice");
    let token = alice.at("accessJwt");
    asked(&world);
    for ask in [Ask::get(GET, "").bearer(&token), set(&token, &[TAGS])] {
        for to in ["", OTHER, "did:web:api.bsky.app#bsky_appview"] {
            let reply = refused(&world, &ask.clone().header("Atproto-Proxy", to));
            let message = if to.is_empty() { format!("No service configured for {}", ask.nsid) } else { "this server doesn't pass requests on to that service".into() };
            reply.is(400, "InvalidRequest", &message);
        }
    }
    assert_eq!(stored(&world, &alice), None);
}

#[test]
fn two_at_once() {
    // The owner sets the birth date while an app password sets the rest, which must not bring back the old one.
    let (world, alice, token, apps) = begin();
    let (one, two) = (born("1990-05-04T00:00:00Z"), born("1991-05-04T00:00:00Z"));
    done(&world, &set(&token, &[&one]));
    meanwhile(&world, &set(&token, &[&two, TAGS]));
    done(&world, &set(&apps[0], &[ADULT]));
    assert_eq!(stored(&world, &alice), Some(format!("[{two},{ADULT}]")));

    // And somebody takes the account down.
    let did = alice.at("did");
    let order = format!(r#"{{"subject":{{"$type":"com.atproto.admin.defs#repoRef","did":"{did}"}},"takedown":{{"applied":true}}}}"#);
    meanwhile(&world, &Ask::post("com.atproto.admin.updateSubjectStatus", &order).admin());
    world.ask(&set(&token, &[TAGS])).is(401, "AccountTakedown", "Account has been taken down");
    assert_eq!(stored(&world, &alice), Some(format!("[{two},{ADULT}]")));
}
