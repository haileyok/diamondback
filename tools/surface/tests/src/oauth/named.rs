//! Apps that the operator doesn't let in, by a list of those that may come (`Config::oauth_apps`) or of those that may not (`oauth_refused`): nothing is asked for because of them, and one
//! that was let in before is out with its next request, whatever it has.

use super::list::{end_app, seen_from};
use super::methods::{go, own};
use super::pages::{account, allow_as, code_in, deny_as, page, says};
use super::proofs::Client;
use super::pushes::{self, APP, LOCAL, asked, body, publish};
use super::tokens::{Login, OLD_CODE, OLD_TOKEN, REVOKE, TOKEN, exchange, fields, grants, is_refused, login_with, new_verifier, number_of, refresh_as, request_uri, revoke_as, send_as};
use crate::accounts::proxy::services;
use crate::accounts::steps::rows;
use crate::requests::{Sent, Site};
use crate::world::{Ask, Net, Reply, World, now_ms};
use http::{Admit, Handler};
use server::Config;

const SCOPE: &str = "atproto transition:generic";
const SESSION: &str = "com.atproto.server.getSession";
const UPLOAD: &str = "com.atproto.repo.uploadBlob";
const NOT_NAMED: &str = "The operator of this server doesn't let this app in";
const NOT_LET_IN: &str = "The operator of this server doesn't let that app in.";
const NOT_NOW: &str = "This server doesn't let the app in now, so it can do nothing here. If that changes, it can go on as before, unless you end its access.";
const STILL_CAN: &str = "It hasn't used that yet, but still can.";

fn lets_in(apps: &[&str]) -> impl Fn(&mut Config) {
    let apps = apps.iter().map(|app| app.to_string()).collect::<Vec<_>>();
    move |config| {
        services(config);
        (config.has_oauth, config.oauth_apps) = (true, Some(apps.clone()));
    }
}

/// Any app but these.
fn refuses(apps: &[&str]) -> impl Fn(&mut Config) {
    let apps = apps.iter().map(|app| app.to_string()).collect::<Vec<_>>();
    move |config| {
        services(config);
        (config.has_oauth, config.oauth_apps, config.oauth_refused) = (true, None, apps.clone());
    }
}

/// Both ways to have the first app out while the second one stays.
fn both_ways() -> [Box<dyn Fn(&mut Config)>; 2] {
    [Box::new(lets_in(&[LOCAL])), Box::new(refuses(&[APP]))]
}

/// With these apps on its list, and Alice.
fn world(apps: &[&str]) -> World {
    let world = World::with(lets_in(apps));
    publish(&world, APP);
    account(&world, "alice");
    world
}

/// Another start, with other settings. The other servers are as they were, and nobody has asked them for anything yet.
fn starts_with(world: &mut World, change: impl Fn(&mut Config)) {
    let net = std::mem::take(&mut *world.net.lock().unwrap());
    world.restart(change);
    *world.net.lock().unwrap() = Net { asked: vec![], ..net };
}

#[track_caller]
fn isnt_named(reply: &Reply) {
    reply.is_refused(400, "unauthorized_client", NOT_NAMED);
}

fn begin(world: &World, client: &str) -> Login {
    login_with(world, client, "alice", SCOPE, &new_verifier())
}

/// Letter for letter: whoever compares names in any other way has to know which are the same to every server that has such a document.
#[test]
fn no_app_but_the_named_ones() {
    let world = world(&[APP, LOCAL]);
    // What they show is somebody else's, so that it's right in every other way, and nothing of it ends.
    let (code, tokens) = (begin(&world, APP), exchange(&world, &begin(&world, APP)).ok());
    world.net.lock().unwrap().asked.clear();
    let others = [
        "https://app.zz/other.json",
        "https://APP.zz/client.json",
        "https://app.zz:443/client.json",
        "https://app.zz/client.json?",
        "https://app.zz/client.json/",
        "https://app.zz/client.jso",
        "https://app.zz/./client.json",
        " https://app.zz/client.json",
        "https://app.zz/client.json http://localhost",
        "http://localhost",
        "http://localhost/",
        "http://localhost?scope=atproto",
        "http://localhost?scope=atproto%20transition:generic&redirect_uri=http://127.0.0.1/",
        // Neither is one that couldn't be the name of an app.
        "https://127.0.0.1/client.json",
        "nope",
    ];
    for other in others {
        publish(&world, other);
        // With a proof or without one: nobody has to do anything for this answer.
        isnt_named(&pushes::send(&world, &pushes::ask(&body(other))));
        isnt_named(&pushes::push(&world, &body(other)));
        isnt_named(&send_as(&world, TOKEN, &Client::new(0), &fields(&Login { client: other.into(), ..code.clone() })));
        isnt_named(&refresh_as(&world, other, &tokens.at("refresh_token")));
        says(&page(&world, other, "urn:ietf:params:oauth:request_uri:x"), 400, NOT_LET_IN);
        says(&allow_as(&world, other, "urn:ietf:params:oauth:request_uri:x", "alice.pds.test", "alice-pass"), 400, NOT_LET_IN);
    }
    assert_eq!(asked(&world), Vec::<String>::new());
    // Those on the list go on, and nothing of theirs has ended.
    exchange(&world, &code).ok();
    refresh_as(&world, APP, &tokens.at("refresh_token")).ok();
    [APP, LOCAL].map(|app| exchange(&world, &begin(&world, app)).ok());
}

/// Whether the head of an upload by this app gets as far as its body.
fn may_send(site: &Site, token: &str) -> bool {
    let bytes = b"a picture";
    let asks = super::methods::by(&site.world, &Ask::upload(UPLOAD, "text/plain", bytes), token);
    let target = format!("/xrpc/{UPLOAD}");
    let sent = asks.headers.iter().fold(Sent::post(&target, bytes), |sent, (name, value)| sent.header(name, value));
    match site.pds.admit(&site.head(&sent)) {
        Admit::Body { .. } => true,
        Admit::Refuse { response, .. } => {
            assert_eq!((response.status, response.headers.get("www-authenticate").is_some_and(|why| why.contains("invalid_token"))), (401, true));
            false
        }
        _ => panic!("neither"),
    }
}

/// Its tokens, a code that it hasn't used yet, a request that nobody has answered yet, and what a service got from it for this server.
#[test]
fn an_app_that_is_taken_off_the_list() {
    both_ways().into_iter().for_each(is_out);
}

fn is_out(without_it: Box<dyn Fn(&mut Config)>) {
    let mut world = world(&[APP, LOCAL]);
    let (tokens, theirs) = (exchange(&world, &begin(&world, APP)).ok(), exchange(&world, &begin(&world, LOCAL)).ok());
    let (access, mut refresh) = (tokens.at("access_token"), tokens.at("refresh_token"));
    let service = {
        let query = format!("aud=did:web:pds.test&lxm={UPLOAD}&exp={}", now_ms() / 1000 + 3000);
        go(&world, &Ask::get("com.atproto.server.getServiceAuth", &query), &access).ok().at("token")
    };
    let uploads = |world: &World| world.ask(&Ask::upload(UPLOAD, "text/plain", b"a picture").bearer(&service));
    let get_session = |world: &World, access: &str| go(world, &Ask::get(SESSION, ""), access);
    uploads(&world).ok();
    let waits = begin(&world, APP);
    let unanswered = request_uri(&world, APP, SCOPE, &new_verifier());
    let (alice, before) = (number_of(&world, "alice"), grants(&world).len());
    let kept = |world: &World| rows(world, alice, "o/");

    starts_with(&mut world, without_it);
    let stored = kept(&world);
    let reply = get_session(&world, &access);
    assert_eq!((reply.status, reply.at("error").as_str()), (401, "invalid_token"));
    uploads(&world).is(400, "ExpiredToken", "Token has been revoked");
    isnt_named(&refresh_as(&world, APP, &refresh));
    isnt_named(&exchange(&world, &waits));
    isnt_named(&pushes::push(&world, &body(APP)));
    says(&page(&world, APP, &unanswered), 400, NOT_LET_IN);
    says(&allow_as(&world, APP, &unanswered, "alice.pds.test", "alice-pass"), 400, NOT_LET_IN);
    // It would send the browser to an address of the app's.
    says(&deny_as(&world, APP, &unanswered), 400, NOT_LET_IN);
    // Nobody has asked for its document, and nothing of what it was allowed is gone: the operator may have made a mistake.
    assert!(!asked(&world).iter().any(|question| question.contains("app.zz")), "{:?}", asked(&world));
    assert_eq!((kept(&world) == stored, grants(&world).len()), (true, before));
    // The other app, and Alice herself, notice nothing.
    get_session(&world, &theirs.at("access_token")).ok();
    refresh_as(&world, LOCAL, &theirs.at("refresh_token")).ok();
    world.ask(&Ask::get(SESSION, "").bearer(&own(&world))).ok();

    // Its name is back, and so is all it had.
    starts_with(&mut world, lets_in(&[LOCAL, APP]));
    get_session(&world, &access).ok();
    uploads(&world).ok();
    refresh = refresh_as(&world, APP, &refresh).ok().at("refresh_token");
    exchange(&world, &waits).ok();
    code_in(&allow_as(&world, APP, &unanswered, "alice.pds.test", "alice-pass"));
    refresh_as(&world, APP, &refresh).ok();
}

/// Nobody waits for the body of an app that isn't let in.
#[test]
fn the_head_of_an_upload_by_such_an_app() {
    for apps in [[LOCAL, APP], [LOCAL, "https://app.zz/other.json"]] {
        let mut world = world(&[APP]);
        let access = exchange(&world, &begin(&world, APP)).ok().at("access_token");
        starts_with(&mut world, lets_in(&apps));
        assert_eq!(may_send(&Site::of(world), &access), apps[1] == APP);
    }
}

/// Since it would be good again some day, whoever has let it in sees it, is told how it is, and can end it now.
#[test]
fn what_is_seen_and_ended_of_such_an_app() {
    both_ways().into_iter().for_each(is_seen);
}

fn is_seen(without_it: Box<dyn Fn(&mut Config)>) {
    let mut world = world(&[APP, LOCAL]);
    let (tokens, theirs) = (exchange(&world, &begin(&world, APP)).ok(), exchange(&world, &begin(&world, LOCAL)).ok());
    let waits = [begin(&world, APP), begin(&world, LOCAL)];
    let list = |world: &World| seen_from(world, "192.0.2.1", "alice.pds.test", "alice-pass", "");
    let count = |page: &Reply, words: &str| page.text().matches(words).count();
    let seen = |page: &Reply| [count(page, "<section>"), count(page, "https://app.zz/client.json"), count(page, "doesn't let the app in now"), count(page, "but still can")];
    assert_eq!(seen(&list(&world)), [4, 2, 0, 2]);

    starts_with(&mut world, without_it);
    let mut page = list(&world);
    assert_eq!(seen(&page), [4, 2, 2, 1]);
    assert!(page.text().contains(NOT_NOW) && page.text().contains(STILL_CAN));
    // Each section says it of its own app.
    for section in page.text().split("<section>").skip(1) {
        assert_eq!(section.contains(NOT_NOW), section.contains(APP), "{section}");
        assert_eq!(section.contains("It hasn't used that yet"), section.contains("within the last 5 minutes"), "{section}");
    }
    for left in [[3, 1, 1], [2, 0, 0]] {
        page = end_app(&world, &page, APP);
        assert_eq!((page.status, seen(&page)[..3] == left), (200, true), "{:?}", seen(&page));
    }

    starts_with(&mut world, lets_in(&[APP, LOCAL]));
    is_refused(&refresh_as(&world, APP, &tokens.at("refresh_token")), OLD_TOKEN);
    is_refused(&exchange(&world, &waits[0]), OLD_CODE);
    refresh_as(&world, LOCAL, &theirs.at("refresh_token")).ok();
    exchange(&world, &waits[1]).ok();
}

/// An app may give back what it has, and what somebody else has got hold of ends, whether or not the app is let in at the moment.
#[test]
fn such_an_app_can_still_be_ended() {
    let ends = |end: &dyn Fn(&World, &Reply, &Login)| {
        let mut world = world(&[APP, LOCAL]);
        let login = begin(&world, APP);
        let tokens = exchange(&world, &login).ok();
        starts_with(&mut world, lets_in(&[LOCAL]));
        end(&world, &tokens, &login);
        let is_over = grants(&world).is_empty();
        starts_with(&mut world, lets_in(&[APP, LOCAL]));
        let reply = refresh_as(&world, APP, &tokens.at("refresh_token"));
        assert_eq!(reply.status, if is_over { 400 } else { 200 });
        is_over
    };
    // By either token, as ever: RFC 7009 has no answer that would say it isn't let in.
    for name in ["refresh_token", "access_token"] {
        assert!(ends(&|world, tokens, _| drop(revoke_as(world, APP, &tokens.at(name)).ok())), "{name}");
    }
    // By another key, or in the name of another app, it's no more than before.
    assert!(!ends(&|world, tokens, _| drop(send_as(world, REVOKE, &Client::new(1), &[("client_id", APP), ("token", &tokens.at("refresh_token"))]))));
    assert!(!ends(&|world, tokens, _| drop(revoke_as(world, LOCAL, &tokens.at("refresh_token")).ok())));
    // An app that is let in shows what isn't its own.
    assert!(ends(&|world, tokens, _| is_refused(&refresh_as(world, LOCAL, &tokens.at("refresh_token")), "Token was not issued to this client")));
    assert!(ends(&|world, _, login| is_refused(&exchange(world, &Login { client: LOCAL.into(), ..login.clone() }), OLD_CODE)));
    // Nothing is looked at for the app itself, so nothing ends either.
    assert!(!ends(&|world, tokens, _| isnt_named(&refresh_as(world, APP, &tokens.at("refresh_token")))));
}

/// Without a list any app is let in, but for those that are refused: by a name without a query with any that somebody may put behind it, and by one with a query just so.
#[test]
fn any_app_but_the_refused_ones() {
    let world = World::with(refuses(&["https://bad.zz/client.json", "https://app.zz/client.json?a=b", "http://localhost?scope=atproto"]));
    for refused in ["https://bad.zz/client.json", "https://bad.zz/client.json?", "https://bad.zz/client.json?a=b", "https://app.zz/client.json?a=b", "http://localhost?scope=atproto"] {
        publish(&world, refused);
        isnt_named(&pushes::send(&world, &pushes::ask(&body(refused))));
        says(&page(&world, refused, "urn:ietf:params:oauth:request_uri:x"), 400, NOT_LET_IN);
    }
    assert_eq!(asked(&world), Vec::<String>::new());
    let others = ["https://any.zz/client.json", "https://bad.zz/client.jsonx", "https://bad.zz/client", "https://a.bad.zz/client.json", APP, "https://app.zz/client.json?a=bc"];
    for other in others {
        publish(&world, other);
        assert_eq!(pushes::push(&world, &body(other)).status, 201, "{other}");
    }
    request_uri(&world, LOCAL, SCOPE, &new_verifier());

    // Whoever is on both lists is refused. And nobody at all comes from a localhost that is refused.
    let both = World::with(|config| {
        lets_in(&[APP, LOCAL])(config);
        config.oauth_refused = vec![APP.into()];
    });
    isnt_named(&pushes::send(&both, &pushes::ask(&body(APP))));
}

/// A program on somebody's computer has two spellings for each of its names. Whoever refuses one has refused the other too, and all of them with the bare name. Whoever lets one in
/// has let in that one, letter for letter, as with any app.
#[test]
fn both_spellings_of_a_program_on_a_computer() {
    const SAME: &str = "redirect_uri=http://127.0.0.1/cb";
    let names = ["http://localhost", "http://localhost?", "http://localhost/", "http://localhost/?", &format!("http://localhost?{SAME}"), &format!("http://localhost/?{SAME}")];
    let is_in = |world: &World, name: &str| {
        let answer = pushes::send(world, &pushes::ask(&body(name)));
        if answer.at("error") == "unauthorized_client" {
            isnt_named(&answer);
            return false;
        }
        let place = if name.contains(SAME) { "http://127.0.0.1/cb" } else { "http://127.0.0.1/" };
        let answer = pushes::push(world, &format!("{}&{}", body(name), pushes::form(&[("redirect_uri", place)])));
        assert_eq!(answer.status, 201, "{name}: {}", answer.text());
        true
    };
    let found = |refused: &[&str], named: Option<&[&str]>| {
        let world = World::with(|config| {
            refuses(refused)(config);
            config.oauth_apps = named.map(|names| names.iter().map(|name| name.to_string()).collect());
        });
        names.map(|name| is_in(&world, name))
    };
    assert_eq!(found(&[], None), [true; 6]);
    for name in ["http://localhost", "http://localhost/"] {
        assert_eq!(found(&[name], None), [false; 6], "{name}");
        // Also if somebody has named them all.
        assert_eq!(found(&[name], Some(&names)), [false; 6], "{name}");
    }
    for name in &names[4..] {
        assert_eq!(found(&[name], None), [true, true, true, true, false, false], "{name}");
    }
    for (number, name) in names.iter().enumerate() {
        let mut one = [false; 6];
        one[number] = true;
        assert_eq!(found(&[], Some(&[name])), one, "{name}");
    }
    // The page and the tokens go by the same.
    let world = World::with(|config| {
        refuses(&["http://localhost"])(config);
        config.oauth_apps = Some([&[APP], &names[..]].concat().iter().map(|name| name.to_string()).collect());
    });
    for name in names {
        isnt_named(&refresh_as(&world, name, &"x".repeat(68)));
        says(&page(&world, name, "urn:ietf:params:oauth:request_uri:x"), 400, NOT_LET_IN);
    }
    assert_eq!(asked(&world), Vec::<String>::new());
}
