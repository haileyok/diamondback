//! `/oauth/authorize`: what a person sees, what they can answer, and what somebody who isn't them can do with it. The passwords are hashed by
//! `quick_hash`, but for one test.

use super::pushes::{self, APP, LOCAL, body, form, opened, publish, push};
use super::tokens::{number_of, written_meanwhile};
use crate::accounts::sessions::app_row;
use crate::accounts::steps::{Act, Stop, Walk, change, put, quick_hash, row, rows, text, walk, walk_job};
use crate::requests::{Sent, Site};
use crate::world::{Ask, Reply, World, now_ms};
use encoding::{base64_encode, hex_encode};
use hash::{HmacKey, hmac_sha256, sha256};
use http::Method;
use oauth::{ANSWERED_WITHIN, LIVES, Request};
use server::{Account, Allowed, Failure, OAUTH, Pauses, Pending};
use std::sync::atomic::Ordering;
use store::Batch;

const PATH: &str = "/oauth/authorize";
const HERE: &str = "https://pds.test";
const MINUTE: u64 = 60 * 1000;
const FORM: (&str, &str) = ("Content-Type", "application/x-www-form-urlencoded");
pub const WRONG: &str = "Invalid identifier or password";
pub const ANSWERED: &str = "This has been answered already. Go back to the app, and start again if you still need to.";
const GONE: &str = "This link has run out, or isn't whole. Go back to the app and start again.";
const ELSEWHERE: &str = "This form came from another page. Go back to the app and start again.";

/// With an app, and Alice.
pub fn world() -> World {
    let world = pushes::world();
    publish(&world, APP);
    account(&world, "alice");
    world
}

pub fn account(world: &World, name: &str) -> String {
    let body = format!(r#"{{"handle":"{name}.pds.test","email":"{name}@example.com","password":"{name}-pass"}}"#);
    walk(world, &Ask::post("com.atproto.server.createAccount", &body), |_, _| Act::Go).reply.ok().at("did")
}

pub fn sign_in(identifier: &str, password: &str, code: &str) -> Ask {
    Ask::post("com.atproto.server.createSession", &format!(r#"{{"identifier":"{identifier}","password":"{password}","authFactorToken":"{code}"}}"#))
}

pub fn session(world: &World, ask: &Ask) -> Reply {
    walk(world, ask, |_, _| Act::Go).reply
}

/// What an app has got for its request, with these members more.
fn ask_for(world: &World, client: &str, more: &[(&str, &str)]) -> String {
    let answer = push(world, &format!("{}&{}", body(client), form(more)));
    assert_eq!(answer.status, 201, "{}", answer.text());
    answer.at("request_uri")
}

fn link(client: &str, uri: &str) -> Ask {
    let mut ask = Ask::get(PATH, "");
    ask.query = vec![("client_id".into(), client.into()), ("request_uri".into(), uri.into())];
    ask
}

/// The page that somebody sees who follows the app's link.
pub fn page(world: &World, client: &str, uri: &str) -> Reply {
    walk_job(world, &mut link(client, uri).job_of(&OAUTH[1]), |_, stop| panic!("it wants {stop:?}")).reply
}

/// A form as our own page sends it.
fn filled(fields: &[(&str, &str)]) -> Ask {
    let mut ask = Ask::post(PATH, &form(fields));
    ask.headers = vec![(FORM.0.into(), FORM.1.into()), ("Origin".into(), HERE.into()), ("Sec-Fetch-Site".into(), "same-origin".into()), ("Sec-Fetch-Dest".into(), "document".into())];
    ask
}

fn send(world: &World, ask: &Ask) -> Walk {
    walk_job(world, &mut ask.job_of(&OAUTH[2]), |_, _| Act::Go)
}

pub fn allow_as(world: &World, client: &str, uri: &str, identifier: &str, password: &str) -> Reply {
    let fields = [("client_id", client), ("request_uri", uri), ("identifier", identifier), ("password", password), ("answer", "allow")];
    send(world, &filled(&fields)).reply
}

/// What somebody at this address gets who says yes to an app's request with this password.
pub fn answered(world: &World, ip: &str, uri: &str, identifier: &str, password: &str, code: &str) -> Reply {
    let mut fields = vec![("client_id", APP), ("request_uri", uri), ("identifier", identifier), ("password", password), ("answer", "allow")];
    if !code.is_empty() {
        fields.push(("code", code));
    }
    let mut ask = filled(&fields);
    ask.ip = ip.into();
    send(world, &ask).reply
}

fn allow(world: &World, uri: &str) -> Reply {
    allow_as(world, APP, uri, "alice.pds.test", "alice-pass")
}

/// What somebody gets who says no.
pub fn deny_as(world: &World, client: &str, uri: &str) -> Reply {
    send(world, &filled(&[("client_id", client), ("request_uri", uri), ("identifier", ""), ("password", ""), ("answer", "deny")])).reply
}

fn deny(uri: &str) -> Ask {
    filled(&[("client_id", APP), ("request_uri", uri), ("identifier", ""), ("password", ""), ("answer", "deny")])
}

/// Where the browser is sent.
#[track_caller]
pub fn sent_to(answer: &Reply) -> String {
    assert_eq!((answer.status, answer.body.len()), (303, 0), "{}", answer.text());
    answer.headers.get("location").expect("no place").to_string()
}

#[track_caller]
pub fn code_in(answer: &Reply) -> String {
    let place = sent_to(answer);
    place.split_once("&code=").unwrap_or_else(|| panic!("{place}")).1.to_string()
}

/// A page that says this, and sends nobody anywhere.
#[track_caller]
pub fn says(answer: &Reply, status: u16, words: &str) {
    assert!(answer.headers.get("location").is_none() && answer.headers.get("content-type") == Some("text/html; charset=utf-8"));
    assert_eq!(answer.status, status, "{}", answer.text());
    let text = answer.text();
    assert!(text.contains(&format!(">{}</p>", escaped(words))), "{text}");
}

pub fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// The attributes of each tag with this name, as a browser reads them, in our own way of writing them. Fails for whatever isn't written so.
pub fn tags(page: &str, name: &str) -> Vec<Vec<(String, String)>> {
    let mut found = Vec::new();
    for part in page.split(&format!("<{name}")).skip(1) {
        let (mut rest, mut attributes) = (part, Vec::new());
        while let Some(more) = rest.strip_prefix(' ') {
            let end = more.find(['=', ' ', '>']).unwrap();
            let key = more[..end].to_string();
            let value = match more[end..].strip_prefix("=\"") {
                Some(quoted) => {
                    let (value, after) = quoted.split_once('"').unwrap();
                    rest = after;
                    value.replace("&quot;", "\"").replace("&#39;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
                }
                None => {
                    rest = &more[end..];
                    String::new()
                }
            };
            attributes.push((key, value));
        }
        assert!(rest.starts_with('>'), "{rest}");
        found.push(attributes);
    }
    found
}

/// What the form of a page would send, as far as it is filled in.
pub fn fields(page: &Reply) -> Vec<(String, String)> {
    let of = |tag: &[(String, String)], key: &str| tag.iter().find(|pair| pair.0 == key).map(|pair| pair.1.clone()).unwrap_or_default();
    tags(&page.text(), "input").iter().map(|tag| (of(tag, "name"), of(tag, "value"))).collect()
}

pub fn names(page: &Reply) -> Vec<String> {
    fields(page).into_iter().map(|field| field.0).collect()
}

fn allowed(world: &World) -> Vec<(String, Allowed)> {
    rows(world, 0, "o/").into_iter().map(|(key, value)| (key, Allowed::read(&value).expect("another row"))).collect()
}

fn key() -> HmacKey {
    HmacKey::new(&hmac_sha256(b"a secret of the tests", b"oauth request"))
}

/// The same request, but for this.
fn altered(uri: &str, client: &str, change: impl FnOnce(&mut Request)) -> String {
    let mut request = Request::open(uri, client, &key(), LIVES, now_ms()).unwrap();
    change(&mut request);
    request.seal(&key()).unwrap()
}

/// As if it had come so long ago.
pub fn aged(uri: &str, client: &str, ms: u64) -> String {
    altered(uri, client, |request| request.id[..6].copy_from_slice(&(now_ms() - ms).to_be_bytes()[2..]))
}

/// With `prompt=none`, for which an app has to sign its requests. None can yet.
fn silent(uri: &str, client: &str) -> String {
    altered(uri, client, |request| request.is_silent = true)
}

/// All that the page and the form do when nothing is wrong, as a browser would go through them.
#[test]
fn a_person_says_yes() {
    let world = world();
    let answer = push(&world, &body(APP));
    let (uri, request) = (answer.at("request_uri"), opened(&answer, APP));
    let page = page(&world, APP, &uri);
    assert_eq!(page.status, 200);
    let text = page.text();
    assert!(text.contains("<h1>Let app.zz use your account at pds.test?</h1><p>Its address is <code>https://app.zz/client.json</code>.</p>"), "{text}");
    assert_eq!(tags(&text, "form"), [[("method".into(), "post".into()), ("action".into(), PATH.into())]]);
    assert_eq!(names(&page), ["client_id", "request_uri", "identifier", "password"]);
    let buttons: Vec<(String, String)> = tags(&text, "button").iter().map(|tag| tag[1].clone()).collect();
    assert_eq!(buttons, [("value".into(), "allow".into()), ("value".into(), "deny".into())]);

    let mut fields = fields(&page);
    fields[2].1 = "alice.pds.test".into();
    fields[3].1 = "alice-pass".into();
    fields.push(("answer".into(), "allow".into()));
    let fields: Vec<(&str, &str)> = fields.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect();
    let did = session(&world, &sign_in("alice.pds.test", "alice-pass", "")).at("did");
    let number = world.server.store.account(&did).unwrap();
    let (events, before) = (world.events().len(), rows(&world, number, ""));
    let earliest = now_ms();
    let walked = send(&world, &filled(&fields));
    assert_eq!(walked.names(), ["check"]);

    let code = code_in(&walked.reply);
    assert_eq!(sent_to(&walked.reply), format!("https://app.zz/cb?iss=https%3A%2F%2Fpds.test&state=s%20t%26u&code={code}"));
    // As long as the reference's, whose own schema counts the letters. The second half takes our key.
    let id = hex_encode(&request.id);
    let mac = HmacKey::new(&hmac_sha256(b"a secret of the tests", b"oauth code")).mac(&[&request.id[..], did.as_bytes()].concat());
    assert_eq!((code.len(), code.as_str()), (68, format!("cod-{id}{}", hex_encode(&mac[..16])).as_str()));
    // One row, which has all that the code will be good for. The account's own say only that an app may come, and nobody hears of it.
    let all = allowed(&world);
    let (name, row) = &all[0];
    let expected = Allowed {
        at: row.at,
        did,
        account: number,
        epoch: 0,
        client: hex_encode(&sha256(APP.as_bytes())),
        redirect: "https://app.zz/cb".into(),
        scope: "atproto".into(),
        asked: None,
        challenge: "c".into(),
        key: request.key.clone(),
        signer: None,
        refreshes: true,
        mailed: None,
    };
    assert_eq!((all.len(), name.as_str(), row), (1, format!("o/q/{id}").as_str(), &expected));
    assert!((earliest..=now_ms()).contains(&row.at));
    let mut after = rows(&world, number, "");
    let waits = after.iter().position(|(name, _)| *name == format!("o/w/{id}")).map(|at| Pending::read(&after.remove(at).1).unwrap());
    assert_eq!((world.events().len(), after == before, waits), (events, true, Some(Pending { client: APP.into() })));
    // Nobody who reads the rows has the code.
    assert!(!String::from_utf8_lossy(&rows(&world, 0, "o/")[0].1).contains(&code[36..]));
}

/// The same once with real hashes and through the driver, which knows how long an answer has to take.
#[test]
fn through_the_driver() {
    let world = pushes::world();
    publish(&world, APP);
    world.account("alice");
    let uri = ask_for(&world, APP, &[]);
    let site = Site::of(world);
    let target = format!("{PATH}?client_id={APP}&request_uri={uri}");
    assert_eq!(site.answer(&Sent::get(&target)).status, 200);
    let fields = [("client_id", APP), ("request_uri", &uri), ("identifier", "alice.pds.test"), ("password", "alice-pass"), ("answer", "allow")];
    let sent = form(&fields);
    let begun = std::time::Instant::now();
    code_in(&site.answer(&Sent::post(PATH, sent.as_bytes()).header(FORM.0, FORM.1).header("Origin", HERE)));
    let wrong = sent.replace("alice%2Dpass", "nope");
    assert_ne!(wrong, sent);
    says(&site.answer(&Sent::post(PATH, wrong.as_bytes()).header(FORM.0, FORM.1).header("Origin", HERE)), 400, WRONG);
    assert!(begun.elapsed().as_millis() >= 700);
}

#[test]
fn a_person_says_no() {
    let world = world();
    let uri = ask_for(&world, APP, &[]);
    let answer = walk_job(&world, &mut deny(&uri).job_of(&OAUTH[2]), |_, stop| panic!("it wants {stop:?}")).reply;
    let expected = "https://app.zz/cb?iss=https%3A%2F%2Fpds.test&state=s%20t%26u&error=access_denied&error_description=The%20user%20rejected%20the%20request";
    assert_eq!(sent_to(&answer), expected);
    assert_eq!(allowed(&world).len(), 0);
    // Somebody else's browser, or a second thought: nothing was decided for good.
    code_in(&allow(&world, &uri));
}

/// An app that knows several servers has to see whose answer it is (RFC 9207), whatever the answer is and however it is given.
#[test]
fn each_redirect_names_us() {
    let world = world();
    let papers = |id: &str, redirect: &str| pushes::papers(id).replace("https://app.zz/cb", redirect);
    let with_query = "https://app.zz/query.json";
    world.net.lock().unwrap().pages.insert(with_query.into(), Ok((200, papers(with_query, "https://app.zz/cb?a=b"))));
    for (client, more, start) in [
        (APP, &[][..], "https://app.zz/cb?iss=https%3A%2F%2Fpds.test&state=s%20t%26u&"),
        (APP, &[("response_mode", "fragment")], "https://app.zz/cb#iss=https%3A%2F%2Fpds.test&state=s%20t%26u&"),
        (with_query, &[], "https://app.zz/cb?a=b&iss=https%3A%2F%2Fpds.test&state=s%20t%26u&"),
        (with_query, &[("response_mode", "fragment")], "https://app.zz/cb?a=b#iss=https%3A%2F%2Fpds.test&state=s%20t%26u&"),
    ] {
        let uri = ask_for(&world, client, more);
        let told = sent_to(&allow_as(&world, client, &uri, "alice.pds.test", "alice-pass"));
        assert!(told.strip_prefix(start).is_some_and(|rest| rest.starts_with("code=cod-")), "{told}");
        let other = ask_for(&world, client, more);
        let fields = [("client_id", client), ("request_uri", &other), ("answer", "deny")];
        let told = sent_to(&send(&world, &filled(&fields)).reply);
        assert!(told.strip_prefix(start).is_some_and(|rest| rest.starts_with("error=access_denied&")), "{told}");
        let silent = silent(&ask_for(&world, client, more), client);
        let told = sent_to(&page(&world, client, &silent));
        assert_eq!(told, format!("{start}error=login_required&error_description=Nobody%20is%20signed%20in%20here"));
    }
    // A request without a state gets none back.
    let plain = body(APP).replace("&state=s%20t%26u", "");
    assert!(!plain.contains("state"));
    let uri = push(&world, &plain).at("request_uri");
    assert!(sent_to(&allow(&world, &uri)).starts_with("https://app.zz/cb?iss=https%3A%2F%2Fpds.test&code=cod-"));
}

/// Whatever is wrong with the link, nobody is sent anywhere: not even to a place that is written in it.
#[test]
fn no_redirect_without_a_request() {
    let world = world();
    let uri = ask_for(&world, APP, &[]);
    let one = |query: Vec<(&str, &str)>| {
        let mut ask = Ask::get(PATH, "");
        ask.query = query.into_iter().map(|(name, value)| (name.into(), value.into())).collect();
        walk_job(&world, &mut ask.job_of(&OAUTH[1]), |_, stop| panic!("it wants {stop:?}")).reply
    };
    let (client, right) = (("client_id", APP), ("request_uri", uri.as_str()));
    let aside = ("redirect_uri", "https://evil.zz/");
    let lacks = |name: &str| format!("The link needs one {name}. Go back to the app and start again.");
    says(&one(vec![aside]), 400, &lacks("client_id"));
    says(&one(vec![client, aside]), 400, &lacks("request_uri"));
    says(&one(vec![right, aside]), 400, &lacks("client_id"));
    says(&one(vec![client, client, right]), 400, &lacks("client_id"));
    says(&one(vec![client, right, right]), 400, &lacks("request_uri"));
    let changed = format!("{}{}", &uri[..uri.len() - 1], if uri.ends_with('A') { "Q" } else { "A" });
    for wrong in ["", "nope", "https://evil.zz/request", &changed] {
        says(&one(vec![client, ("request_uri", wrong), aside]), 400, GONE);
        says(&allow(&world, wrong), 400, GONE);
        says(&send(&world, &deny(wrong)).reply, 400, GONE);
    }
    says(&one(vec![("client_id", LOCAL), right]), 400, GONE);
    says(&allow_as(&world, LOCAL, &uri, "alice.pds.test", "alice-pass"), 400, GONE);
    // What else is in the link counts for nothing.
    let page = one(vec![client, right, aside]);
    assert!(page.status == 200 && !page.text().contains("evil"));

    // An app has five minutes to send somebody here, and they have half an hour, as they may have to find a password or wait for a mail.
    assert_eq!(self::page(&world, APP, &aged(&uri, APP, LIVES - MINUTE)).status, 200);
    let old = aged(&uri, APP, LIVES);
    says(&self::page(&world, APP, &old), 400, GONE);
    code_in(&allow(&world, &old));
    sent_to(&send(&world, &deny(&aged(&uri, APP, ANSWERED_WITHIN - MINUTE))).reply);
    for ask in [deny(&aged(&uri, APP, ANSWERED_WITHIN)), filled(&[("client_id", APP), ("request_uri", &aged(&uri, APP, ANSWERED_WITHIN)), ("answer", "allow")])] {
        let walked = send(&world, &ask);
        says(&walked.reply, 400, GONE);
        assert!(walked.stops.is_empty());
    }
}

/// Where a form can come from that isn't ours. Nothing is looked at in one: not the password, and not whether the request is there.
#[track_caller]
fn from_elsewhere(world: &World, fields: &[(&str, &str)]) {
    let from = |headers: &[(&str, &str)]| {
        let mut ask = filled(fields);
        ask.headers.truncate(1);
        for (name, value) in headers {
            ask = ask.header(name, value);
        }
        walk_job(world, &mut ask.job_of(&OAUTH[2]), |_, _| Act::Go)
    };
    let site = |site: &'static str| ("Sec-Fetch-Site", site);
    for headers in [
        &[("Origin", "https://evil.zz")][..],
        &[("Origin", "https://evil.zz"), site("same-origin")],
        &[("Origin", "https://app.zz"), site("cross-site")],
        // Another service of ours, or an account's page under its handle
        &[("Origin", "https://alice.pds.test"), site("same-site")],
        &[("Origin", "https://pds.test.evil.zz")],
        &[("Origin", "https://pds.test:8443")],
        &[("Origin", "http://pds.test")],
        &[("Origin", "https://pds.test/")],
        // A page in a sandbox, or one that hides where it is
        &[("Origin", "null")],
        &[("Origin", "null"), site("same-origin")],
        &[("Origin", "")],
        &[("Origin", HERE), ("Origin", "https://evil.zz")],
        &[("Origin", "https://evil.zz"), ("Origin", HERE)],
        // One that says nothing of it at all
        &[],
        &[site("cross-site")],
        &[site("same-site")],
        &[site("none")],
        &[site("same-origin"), site("cross-site")],
    ] {
        let walked = from(headers);
        assert!(walked.stops.is_empty() && allowed(world).is_empty(), "{headers:?}");
        says(&walked.reply, 403, ELSEWHERE);
    }
    for place in ["iframe", "frame", "object", "embed", "empty", "image", ""] {
        let walked = from(&[("Origin", HERE), site("same-origin"), ("Sec-Fetch-Dest", place)]);
        assert!(walked.stops.is_empty() && allowed(world).is_empty(), "{place}");
        says(&walked.reply, 403, "This page can't be part of another one.");
    }
    for headers in [&[("Origin", HERE)][..], &[site("same-origin")], &[("Origin", HERE), site("same-origin"), ("Sec-Fetch-Dest", "document")]] {
        sent_to(&from(headers).reply);
    }
}

/// It would sign somebody in to an account of the attacker's, whose password is in it.
#[test]
fn a_form_from_elsewhere() {
    let world = world();
    let uri = ask_for(&world, APP, &[]);
    from_elsewhere(&world, &[("client_id", APP), ("request_uri", &uri), ("identifier", "alice.pds.test"), ("password", "alice-pass"), ("answer", "allow")]);
    assert_eq!(allowed(&world).len(), 1);
}

/// It needs no password, so nothing but the origin stands between it and the app.
#[test]
fn a_denial_from_elsewhere() {
    let world = world();
    from_elsewhere(&world, &[("client_id", APP), ("request_uri", &ask_for(&world, APP, &[])), ("answer", "deny")]);
}

/// A page elsewhere can't have ours in it.
#[test]
fn a_page_in_a_page() {
    let world = world();
    let uri = ask_for(&world, APP, &[]);
    let open = |place: &str| walk_job(&world, &mut link(APP, &uri).header("Sec-Fetch-Dest", place).job_of(&OAUTH[1]), |_, _| Act::Go).reply;
    assert_eq!(open("document").status, 200);
    for place in ["iframe", "frame", "object", "embed", "empty", ""] {
        says(&open(place), 403, "This page can't be part of another one.");
    }
}

/// What a browser is told, with every answer. And the page has nothing in it that a browser would run or fetch.
#[test]
fn the_pages_headers() {
    let world = world();
    let uri = ask_for(&world, APP, &[]);
    let silent = silent(&uri, APP);
    let site = Site::of(world);
    let link = |uri: &str| format!("{PATH}?client_id={APP}&request_uri={uri}");
    let long = "a=".to_string() + &"x".repeat(16 * 1024);
    let ours = |body: &'static [u8]| Sent::post(PATH, body).header("Origin", HERE).header(FORM.0, FORM.1);
    let denial = form(&[("client_id", APP), ("request_uri", &uri), ("answer", "deny")]);
    let guess = form(&[("client_id", APP), ("request_uri", &uri), ("identifier", "alice.pds.test"), ("password", "nope"), ("answer", "allow")]);
    let mut style = String::new();
    for (sent, status) in [
        (Sent::get(&link(&uri)), 200),
        (Sent::new(Method::Head, &link(&uri)), 200),
        (Sent::get(&link(&silent)), 303),
        (Sent::get(&link("nope")), 400),
        (Sent::get(PATH), 400),
        (Sent::get(&link(&uri)).header("Sec-Fetch-Dest", "iframe"), 403),
        (Sent::post(PATH, denial.as_bytes()).header("Origin", HERE).header(FORM.0, FORM.1), 303),
        (Sent::post(PATH, guess.as_bytes()).header("Origin", HERE).header(FORM.0, FORM.1), 400),
        (Sent::post(PATH, b"answer=deny"), 403),
        (ours(b"client_id=a&client_id=b"), 400),
        (Sent::post(PATH, b"{}").header("Origin", HERE).header("Content-Type", "application/json"), 415),
        (Sent::post(PATH, long.as_bytes()).header("Origin", HERE).header(FORM.0, FORM.1), 413),
    ] {
        // No page is packed: what is in it could be guessed by its length.
        let answer = site.answer(&sent.header("Accept-Encoding", "gzip"));
        assert_eq!(answer.status, status, "{}", answer.text());
        let get = |name: &str| answer.headers.get(name).unwrap_or("-");
        for (name, value) in [
            // Whoever stands in between may neither keep it nor put anything into it.
            ("cache-control", "no-store, no-transform"),
            ("etag", "-"),
            ("x-frame-options", "DENY"),
            ("x-content-type-options", "nosniff"),
            // With `no-referrer` our own form would come from `null`. No other site gets one either way.
            ("referrer-policy", if status == 303 { "no-referrer" } else { "same-origin" }),
            ("cross-origin-opener-policy", "same-origin"),
            ("cross-origin-resource-policy", "same-origin"),
            ("strict-transport-security", "max-age=63072000"),
            ("access-control-allow-origin", "-"),
            ("set-cookie", "-"),
            ("content-encoding", "-"),
        ] {
            assert_eq!(get(name), value, "{name} of {status}");
        }
        assert!(["camera", "geolocation", "microphone", "payment", "usb"].iter().all(|name| get("permissions-policy").contains(&format!("{name}=()"))));
        if status == 303 {
            continue;
        }
        assert_eq!(get("content-type"), "text/html; charset=utf-8");
        let page = answer.text();
        style = page.split_once("<style>").unwrap().1.split_once("</style>").unwrap().0.to_string();
        let policy = format!("default-src 'none'; style-src 'sha256-{}='; base-uri 'none'; frame-ancestors 'none'", base64_encode(&sha256(style.as_bytes())));
        assert_eq!(get("content-security-policy"), policy);
        assert_eq!(page.matches("<style").count(), 1);
        for loud in ["<script", "<a", "<img", "<link", "<iframe", "<object", "<base", "src=", "href=", "style=", "javascript:", "@import", "url("] {
            assert!(!page.contains(loud), "{loud} in {page}");
        }
        assert!(!page.split('<').any(|tag| tag.split('>').next().unwrap().contains(" on")), "{page}");
    }
    assert!(style.starts_with(":root{") && style.ends_with('}'));
}

/// Whatever somebody else could have written: it is text wherever it stands, and comes back as it was.
#[test]
fn the_page_escapes() {
    let world = world();
    // What an app's address may have in it, which isn't much, and the types that it names, which may be anything.
    let odd = "https://app.zz/a&lt;b&amp;c=d/client.json";
    let papers = pushes::papers(odd).replace("atproto transition", "atproto blob:a/%3Cimg%0Aonerror='x'%3E%22&amp; transition");
    world.net.lock().unwrap().pages.insert(odd.into(), Ok((200, papers)));
    let answer = push(&world, &body(odd).replace("&scope=atproto", "&scope=atproto%20blob:a/%253Cimg%250Aonerror='x'%253E%2522%26amp;"));
    assert_eq!(answer.status, 201, "{}", answer.text());
    let uri = answer.at("request_uri");
    let page = self::page(&world, odd, &uri);
    let written = "https://app.zz/a&amp;lt;b&amp;amp;c=d/client.json";
    assert_eq!((page.text().matches(odd).count(), page.text().matches(written).count()), (0, 2));
    assert!(page.text().contains("<li>Upload files of these types: a/&lt;img%0Aonerror=&#39;x&#39;&gt;&quot;&amp;amp;</li>"), "{}", page.text());
    assert_eq!(fields(&page)[..2], [("client_id".into(), odd.into()), ("request_uri".into(), uri.clone())]);
    // What was written into the form is shown again.
    let nasty = "\"><script>alert(1)</script><p class='\u{e9}'>&amp;";
    let answer = allow_as(&world, odd, &uri, nasty, "nope");
    says(&answer, 400, WRONG);
    assert!(!answer.text().contains("<script") && answer.text().contains(&escaped(nasty)));
    assert_eq!(fields(&answer), [("client_id", odd), ("request_uri", &uri), ("identifier", nasty), ("password", "")].map(|(name, value)| (name.to_string(), value.to_string())));
    // The password never is.
    assert!(!answer.text().contains("nope"));
}

/// An app can call itself anything. What we show is where its metadata are, since nobody else can have it there.
#[test]
fn who_the_page_says_the_app_is() {
    let world = pushes::world();
    let named = |id: &str, redirect: &str, more: &str| {
        let papers = pushes::papers(id).replace("https://app.zz/cb", redirect).replace(r#"{"client_id""#, &format!(r#"{{{more}"client_id""#));
        world.net.lock().unwrap().pages.insert(id.into(), Ok((200, papers)));
        let answer = push(&world, &body(id));
        assert_eq!(answer.status, 201, "{}", answer.text());
        page(&world, id, &answer.at("request_uri")).text()
    };
    let more = r#""client_name":"Bluesky","client_uri":"https://app.zz","logo_uri":"https://app.zz/logo.png","tos_uri":"https://app.zz/tos","policy_uri":"https://app.zz/policy","#;
    let text = named("https://app.zz/named.json", "https://app.zz/cb", more);
    for word in ["Bluesky", "logo", "tos", "policy"] {
        assert!(!text.contains(word), "{word}");
    }
    assert!(text.contains("<h1>Let app.zz use your account") && !text.contains("afterwards") && !text.contains("this computer"));
    // The browser goes on to somewhere else than the page has said so far.
    let text = named("https://app.zz/other.json", "https://elsewhere.zz/cb", "");
    assert!(text.contains("<p>Your browser goes to <strong>elsewhere.zz</strong> afterwards.</p>"));
    let text = named("https://app.zz/own.json", "zz.app:/cb", r#""application_type":"native","#);
    assert!(text.contains("<p>Your browser opens the app on this device afterwards that has registered <strong>zz.app</strong>.</p>"));
    let warning = "<p class=\"bad\">The answer goes to a program on this computer. We can't see which one it is.";
    let text = named("https://app.zz/native.json", "http://127.0.0.1/cb", r#""application_type":"native","#);
    assert!(text.contains("<h1>Let app.zz use") && text.contains(warning), "{text}");
    // Anybody can be `http://localhost`.
    let local = "http://localhost?scope=atproto";
    let uri = ask_for(&world, local, &[("redirect_uri", "http://127.0.0.1:4000/")]);
    let text = page(&world, local, &uri).text();
    assert!(text.contains("<h1>Let a program on this computer use your account") && text.contains("<code>http://localhost?scope=atproto</code>"));
    assert!(text.contains(warning));
}

/// The app may know whom it wants. Then nobody else gets in, and above all nobody else's password is looked at: the limits have counted a guess at
/// the one whom the form names.
#[test]
fn another_account_than_the_app_asked_for() {
    let world = world();
    let did = account(&world, "bob");
    let uri = ask_for(&world, APP, &[("login_hint", "Alice.pds.test")]);
    let page = page(&world, APP, &uri);
    let input = &tags(&page.text(), "input")[2];
    assert!(input.contains(&("value".into(), "alice.pds.test".into())) && input.contains(&("readonly".into(), String::new())), "{input:?}");
    for other in ["bob.pds.test", did.as_str(), "", "alice@example.com"] {
        let fields = [("client_id", APP), ("request_uri", &uri), ("identifier", other), ("password", "bob-pass"), ("answer", "allow")];
        let walked = send(&world, &filled(&fields));
        says(&walked.reply, 400, "The app has asked for another account. Go back to it and start again.");
        assert!(walked.stops.is_empty() && allowed(&world).is_empty());
    }
    code_in(&allow(&world, &uri));
    // Without one, whoever writes theirs in their own way is found.
    for written in [" alice.pds.test ", "@Alice.pds.test", "alice@example.com", "ALICE@example.com"] {
        let uri = ask_for(&world, APP, &[]);
        code_in(&allow_as(&world, APP, &uri, written, "alice-pass"));
    }
}

/// Whoever fails learns the same, and waits for the same, whatever the reason is.
#[test]
fn failures_look_alike() {
    let world = world();
    let uri = ask_for(&world, APP, &[]);
    let (down, careful) = (account(&world, "down"), account(&world, "careful"));
    change(&world, &down, |account| account.takedown = Some("x".into()));
    change(&world, &careful, |account| (account.confirmed, account.wants_code) = (Some(1), true));
    let mut seen = Vec::new();
    for identifier in ["alice.pds.test", "nobody.pds.test", "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa", "nobody@example.com", "not a name", "", "down.pds.test", "careful.pds.test"] {
        let fields = [("client_id", APP), ("request_uri", &uri), ("identifier", identifier), ("password", "nope"), ("answer", "allow")];
        let walked = send(&world, &filled(&fields));
        says(&walked.reply, 400, WRONG);
        let page = walked.reply.text().replace(&format!("value=\"{identifier}\"></label>"), "value=\"\"></label>");
        seen.push((page, walked.names()));
    }
    assert_eq!(seen[0].1, ["check"]);
    assert!(seen.iter().all(|one| *one == seen[0]));
    assert_eq!((world.net.lock().unwrap().mails.len(), allowed(&world).len()), (0, 0));
    // A hint is filled in whether or not there is such an account.
    let hinted = |name: &str| {
        let uri = ask_for(&world, APP, &[("login_hint", name)]);
        page(&world, APP, &uri).text().replace(&uri, "").replace(name, "")
    };
    assert_eq!(hinted("alice.pds.test"), hinted("nobody.pds.test"));
}

/// One count for both doors, by address and account.
#[test]
fn guesses_count_with_create_session() {
    let world = World::with(|config| (config.has_oauth, config.has_rate_limits) = (true, true));
    publish(&world, APP);
    account(&world, "alice");
    account(&world, "bob");
    let uri = ask_for(&world, APP, &[]);
    let at_page = |identifier: &str, ip: &str| {
        let mut ask = filled(&[("client_id", APP), ("request_uri", &uri), ("identifier", identifier), ("password", "nope"), ("answer", "allow")]);
        ask.ip = ip.into();
        send(&world, &ask)
    };
    let (here, there) = ("192.0.2.1", "192.0.2.2");
    for number in 0..30 {
        // However somebody writes it.
        let written = ["alice.pds.test", "Alice.PDS.test", " alice.pds.test", "@alice.pds.test"][number % 4];
        if number % 3 == 0 {
            session(&world, &sign_in("alice.pds.test", "nope", "")).is(401, "AuthenticationRequired", WRONG);
        } else {
            says(&at_page(written, here).reply, 400, WRONG);
        }
    }
    session(&world, &sign_in("alice.pds.test", "alice-pass", "")).is(429, "RateLimitExceeded", "Rate Limit Exceeded");
    let walked = at_page("alice.pds.test", here);
    says(&walked.reply, 429, "Wait a few minutes. Then go back to the app and start again.");
    assert!(walked.stops.is_empty());
    says(&at_page("alice.pds.test", there).reply, 400, WRONG);
    says(&at_page("bob.pds.test", here).reply, 400, WRONG);
    // And the other way round.
    for _ in 0..29 {
        says(&at_page("bob.pds.test", here).reply, 400, WRONG);
    }
    session(&world, &sign_in("bob.pds.test", "bob-pass", "")).is(429, "RateLimitExceeded", "Rate Limit Exceeded");
}

/// To look at the page costs a MAC and a read, and tells nobody anything. All the same nobody needs it more often than this.
#[test]
fn how_often_the_page_may_be_opened() {
    let world = World::with(|config| (config.has_oauth, config.has_rate_limits) = (true, true));
    publish(&world, APP);
    let uri = ask_for(&world, APP, &[]);
    for _ in 0..50 {
        assert_eq!(page(&world, APP, &uri).status, 200);
    }
    says(&page(&world, APP, &uri), 429, "Wait a few minutes. Then go back to the app and start again.");
    let mut other = link(APP, &uri);
    other.ip = "192.0.2.2".into();
    assert_eq!(walk_job(&world, &mut other.job_of(&OAUTH[1]), |_, _| Act::Go).reply.status, 200);
}

// ---- A second factor

/// Alice's account wants a code from now on.
fn careful() -> (World, String, u32) {
    let world = world();
    let did = session(&world, &sign_in("alice.pds.test", "alice-pass", "")).at("did");
    change(&world, &did, |account| (account.confirmed, account.wants_code) = (Some(1), true));
    let number = world.server.store.account(&did).unwrap();
    (world, did, number)
}

/// The code in the last mail.
pub fn mailed(world: &World) -> String {
    let net = world.net.lock().unwrap();
    text(net.mails.last().expect("no mail"), "subject").strip_prefix("Your pds.test sign-in code is ").unwrap().to_string()
}

fn mails(world: &World) -> usize {
    world.net.lock().unwrap().mails.len()
}

fn allow_with(world: &World, uri: &str, password: &str, code: &str) -> Walk {
    let fields = [("client_id", APP), ("request_uri", uri), ("identifier", "alice.pds.test"), ("password", password), ("code", code), ("answer", "allow")];
    send(world, &filled(&fields))
}

pub const NOT_IT: &str = "That isn't the code from the last mail. Leave the field empty if you need another mail.";
const OLD: &str = "That code doesn't work any more. Leave the field empty to have another one mailed.";
pub const MAILED: &str = "A code was mailed to a***e@e***m. Enter it, and your password once more.";

#[test]
fn the_page_wants_the_code_too() {
    let (world, _, number) = careful();
    let uri = ask_for(&world, APP, &[]);
    let answer = allow(&world, &uri);
    says(&answer, 200, MAILED);
    // The same form, with a field more, and without the password.
    assert_eq!(names(&answer), ["client_id", "request_uri", "identifier", "password", "code"]);
    assert_eq!((fields(&answer)[2].1.as_str(), fields(&answer)[3].1.as_str()), ("alice.pds.test", ""));
    assert_eq!((allowed(&world).len(), mails(&world)), (0, 1));
    let code = mailed(&world);
    // The code alone is worth nothing, nor does it say that the password was right.
    let wrong = allow_with(&world, &uri, "nope", &code);
    says(&wrong.reply, 400, WRONG);
    assert_eq!(names(&wrong.reply).len(), 5);
    let answer = allow_with(&world, &uri, "alice-pass", "AAAAA-AAAAA").reply;
    says(&answer, 400, NOT_IT);
    assert_eq!((names(&answer).len(), allowed(&world).len()), (5, 0));
    // As phones fill it in
    code_in(&allow_with(&world, &uri, "alice-pass", &format!(" {} ", code.to_lowercase())).reply);
    assert_eq!((allowed(&world).len(), rows(&world, number, "m/").len(), mails(&world)), (1, 0, 1));

    // Nobody knows whether this mail went out. So there is no other one for a while, and the page says so.
    let uri = ask_for(&world, APP, &[]);
    let lost = walk_job(&world, &mut filled(&[("client_id", APP), ("request_uri", &uri), ("identifier", "alice.pds.test"), ("password", "alice-pass"), ("answer", "allow")]).job_of(&OAUTH[2]), |_, stop| {
        if let Stop::Fetch(_) = stop { Act::Answer(Err(Failure::Other)) } else { Act::Go }
    });
    says(&lost.reply, 500, "Go back to the app, and try again in a moment.");
    says(&allow(&world, &uri), 429, "A mail went to this address a moment ago. Wait two minutes before you ask for another");
    *world.server.pauses.lock().unwrap() = Pauses::new();
    says(&allow(&world, &uri), 200, MAILED);
    let mut row = server::Mailed::read(&row(&world, number, b"m/factor").unwrap()).unwrap();
    row.created -= 15 * MINUTE;
    put(&world, number, vec![(b"m/factor".to_vec(), Some(row.write()))]);
    says(&allow_with(&world, &uri, "alice-pass", &mailed(&world)).reply, 400, OLD);
}

/// Ten guesses at a code, and not ten at each door.
#[test]
fn wrong_codes_count_with_create_session() {
    let (world, ..) = careful();
    let uri = ask_for(&world, APP, &[]);
    says(&allow(&world, &uri), 200, MAILED);
    let code = mailed(&world);
    for _ in 0..5 {
        says(&allow_with(&world, &uri, "alice-pass", "AAAAA-AAAAA").reply, 400, NOT_IT);
        session(&world, &sign_in("alice.pds.test", "alice-pass", "AAAAA-AAAAA")).is(400, "InvalidToken", "Token is invalid");
    }
    says(&allow_with(&world, &uri, "alice-pass", &code).reply, 400, OLD);
    session(&world, &sign_in("alice.pds.test", "alice-pass", &code)).is(400, "ExpiredToken", "Token is expired");
    assert_eq!(allowed(&world).len(), 0);
}

#[test]
fn a_code_is_spent_for_both() {
    for is_page_first in [true, false] {
        let (world, ..) = careful();
        let uri = ask_for(&world, APP, &[]);
        says(&allow(&world, &uri), 200, MAILED);
        let code = mailed(&world);
        if is_page_first {
            code_in(&allow_with(&world, &uri, "alice-pass", &code).reply);
            session(&world, &sign_in("alice.pds.test", "alice-pass", &code)).is(400, "InvalidToken", "Token is invalid");
        } else {
            session(&world, &sign_in("alice.pds.test", "alice-pass", &code)).ok();
            says(&allow_with(&world, &uri, "alice-pass", &code).reply, 400, NOT_IT);
        }
        assert_eq!(allowed(&world).len(), is_page_first as usize);
    }
}

/// What the owner's password opens, and nothing less.
#[test]
fn who_cannot_let_an_app_in() {
    let (world, did, number) = careful();
    put(&world, number, vec![(b"w/phone".to_vec(), Some(app_row(&world, &did, "phone-pass", true)))]);
    session(&world, &sign_in("alice.pds.test", "phone-pass", "")).ok();
    let uri = ask_for(&world, APP, &[]);
    // It doesn't cause a mail either.
    for code in ["", "AAAAA-AAAAA"] {
        says(&allow_with(&world, &uri, "phone-pass", code).reply, 400, "App passwords don't work here. Use the password of your account.");
    }
    assert_eq!((allowed(&world).len(), mails(&world)), (0, 0));

    change(&world, &did, |account| account.takedown = Some("x".into()));
    says(&allow(&world, &uri), 200, MAILED);
    says(&allow_with(&world, &uri, "alice-pass", &mailed(&world)).reply, 400, "This account has been taken down");
    assert_eq!((allowed(&world).len(), rows(&world, number, "m/").len()), (0, 0));
}

// ---- Once

/// The browser goes by the last answer only, so it has to be the same one.
#[test]
fn whoever_presses_twice() {
    let world = world();
    account(&world, "bob");
    let uri = ask_for(&world, APP, &[]);
    let first = sent_to(&allow(&world, &uri));
    let at = allowed(&world);
    assert_eq!(sent_to(&allow(&world, &uri)), first);
    assert_eq!(allowed(&world), at);
    // But only for the one who did, with their password.
    says(&allow_as(&world, APP, &uri, "alice.pds.test", "nope"), 400, WRONG);
    says(&allow_as(&world, APP, &uri, "bob.pds.test", "bob-pass"), 400, ANSWERED);
    says(&page(&world, APP, &uri), 400, ANSWERED);
    // The next request has another code, and so has the next person.
    let next = ask_for(&world, APP, &[]);
    let codes = [first.rsplit_once('=').unwrap().1.to_string(), code_in(&allow(&world, &next))];
    assert!(codes[0][36..] != codes[1][36..]);

    let (name, row) = &at[0];
    let with = |change: fn(&mut Allowed)| {
        let mut row = row.clone();
        change(&mut row);
        put(&world, 0, vec![(name.clone().into_bytes(), Some(row.write()))]);
        allow(&world, &uri)
    };
    assert_eq!(sent_to(&with(|row| row.at = now_ms() - 5 * MINUTE + 5000)), first);
    says(&with(|row| row.at = now_ms() - 5 * MINUTE), 400, ANSWERED);
    // A takedown or a new password came in between.
    says(&with(|row| row.epoch += 1), 400, ANSWERED);
    // Alice has deleted her account, and made another one with the same DID.
    says(&with(|row| row.account += 1), 400, ANSWERED);
}

/// Her password was right a moment ago. Before the answer is written the account is taken down, has another password, or is gone: nobody is let in, and
/// nothing is written, neither for the request nor at the account.
#[test]
fn an_account_that_changes_meanwhile() {
    for (change, words) in [("takedown", "This account has been taken down"), ("password", WRONG), ("deletion", WRONG)] {
        let world = world();
        let number = number_of(&world, "alice");
        let uri = ask_for(&world, APP, &[]);
        let mut account = Account::read(&row(&world, number, b"a/").unwrap()).unwrap();
        account.epoch += 1;
        if change == "takedown" {
            account.takedown = Some("spam".into());
        }
        let mut batch = Batch { expect: Vec::new(), accounts: Vec::new(), commits: Vec::new(), meta: vec![(number, b"a/".to_vec(), Some(account.write()))], deletions: Vec::new(), events: Vec::new() };
        match change {
            "password" => batch.meta.push((number, b"p/".to_vec(), Some(quick_hash("another", &[7; 16]).into_bytes()))),
            "deletion" => (batch.meta, batch.deletions) = (Vec::new(), vec![number]),
            _ => {}
        }
        let server = world.server.clone();
        world.server.store.standin_meanwhile(Box::new(move || assert!(server.store.submit(batch).is_ok())));
        says(&allow(&world, &uri), 400, words);
        assert_eq!(allowed(&world).len(), 0, "{change}");
        if change != "deletion" {
            assert_eq!(rows(&world, number, "o/"), [], "{change}");
        }
    }
}

/// Each time a row is written, so there is an end to it, from however many addresses she comes.
#[test]
fn how_many_apps_a_day() {
    let world = World::with(|config| (config.has_oauth, config.has_rate_limits) = (true, true));
    publish(&world, APP);
    account(&world, "alice");
    let bob = account(&world, "bob");
    let number = world.server.store.account(&bob).unwrap();
    let uri = ask_for(&world, APP, &[]);
    for _ in 0..99 {
        assert!(world.server.limits.let_in(number, 0, now_ms()).0);
    }
    // It counts once, though somebody has written the same row meanwhile, and taken it away, so the request has to start again.
    let id = Request::open(&uri, APP, &key(), LIVES, now_ms()).unwrap().id;
    written_meanwhile(&world, 0, format!("o/q/{}", hex_encode(&id)).into_bytes(), None);
    let answer = allow_as(&world, APP, &uri, "bob.pds.test", "bob-pass");
    code_in(&answer);
    assert_eq!(world.server.refusals.line(std::time::Instant::now(), true), None);
    // The same answer again writes nothing.
    assert_eq!(sent_to(&allow_as(&world, APP, &uri, "bob.pds.test", "bob-pass")), sent_to(&answer));
    let next = ask_for(&world, APP, &[]);
    says(&allow_as(&world, APP, &next, "bob.pds.test", "bob-pass"), 429, "This account has let in as many apps as it may within a day.");
    assert_eq!(allowed(&world).len(), 1);
    code_in(&allow(&world, &next));
    // Whoever had his last password hasn't used up what he may do with the new one.
    change(&world, &bob, |account| account.epoch += 1);
    code_in(&allow_as(&world, APP, &ask_for(&world, APP, &[]), "bob.pds.test", "bob-pass"));
}

/// The first time uses up the code from the mail, and the second one has the same in it.
#[test]
fn whoever_presses_twice_with_a_code() {
    let (world, did, _) = careful();
    let bob = account(&world, "bob");
    change(&world, &bob, |account| (account.confirmed, account.wants_code) = (Some(1), true));
    let uri = ask_for(&world, APP, &[]);
    says(&allow(&world, &uri), 200, MAILED);
    let code = mailed(&world);
    // The first press comes in between when the second one is about to be written.
    let as_sent = [("client_id", APP), ("request_uri", &uri), ("identifier", "alice.pds.test"), ("password", "alice-pass"), ("code", &code), ("answer", "allow")];
    let mut job = filled(&as_sent).job_of(&OAUTH[2]);
    let server::Step::Hash(question) = job.run(&world.server, store::Reads::Wait) else { panic!("no hash") };
    job.hashed(question, server::Hashed::Checked(true));
    let server = world.server.clone();
    world.server.store.standin_meanwhile(Box::new(move || assert!(matches!(job.run(&server, store::Reads::Wait), server::Step::Commit(..)))));
    let first = sent_to(&allow_with(&world, &uri, "alice-pass", &code).reply);
    let (at, mails_before) = (allowed(&world), mails(&world));
    assert_eq!(at[0].1.mailed, Some(hex_encode(&sha256(code.as_bytes()))));
    for _ in 0..2 {
        assert_eq!(sent_to(&allow_with(&world, &uri, "alice-pass", &format!(" {code} ")).reply), first);
    }
    // That goes for nothing else: not for another password, code, account or request, nor for a session.
    says(&allow_with(&world, &uri, "nope", &code).reply, 400, WRONG);
    says(&allow_with(&world, &uri, "alice-pass", "AAAAA-AAAAA").reply, 400, NOT_IT);
    says(&allow_with(&world, &ask_for(&world, APP, &[]), "alice-pass", &code).reply, 400, NOT_IT);
    let bobs = filled(&[("client_id", APP), ("request_uri", &uri), ("identifier", "bob.pds.test"), ("password", "bob-pass"), ("code", &code), ("answer", "allow")]);
    says(&send(&world, &bobs).reply, 400, NOT_IT);
    session(&world, &sign_in("alice.pds.test", "alice-pass", &code)).is(400, "InvalidToken", "Token is invalid");
    assert_eq!((allowed(&world), mails(&world)), (at.clone(), mails_before));
    // Without the code it is a new sign-in, which gets a mail and lets nobody in.
    *world.server.pauses.lock().unwrap() = Pauses::new();
    says(&allow(&world, &uri), 200, MAILED);
    assert_eq!((allowed(&world), at[0].1.did.as_str()), (at.clone(), did.as_str()));
    // Whoever needed none the first time does now, if their account has come to want one.
    change(&world, &bob, |account| account.wants_code = false);
    let next = ask_for(&world, APP, &[]);
    code_in(&allow_as(&world, APP, &next, "bob.pds.test", "bob-pass"));
    change(&world, &bob, |account| account.wants_code = true);
    says(&allow_as(&world, APP, &next, "bob.pds.test", "bob-pass"), 200, "A code was mailed to b***b@e***m. Enter it, and your password once more.");
}

/// Whoever is asked sees first what can cost them most, and marked, wherever in a long list an app has put it.
#[test]
fn what_matters_most_is_at_the_top() {
    for (scope, words) in [("repo:*", "Create, change and delete records of every kind"), ("transition:generic", "Create, change and delete anything that you publish")] {
        let world = world();
        let single = |from: usize| (from..from + 48).map(|number| format!("rpc:zz.app.n?aud=did:web:n{number}.zz%23n")).collect::<Vec<_>>().join(" ");
        let scopes = format!("atproto {} {scope} {} repo:app.bsky.graph.follow?action=delete", single(0), single(48));
        world.net.lock().unwrap().pages.insert(APP.into(), Ok((200, pushes::papers(APP).replace("atproto transition:generic", &scopes))));
        let request = form(&[("client_id", APP), ("response_type", "code"), ("code_challenge", "c"), ("code_challenge_method", "S256"), ("scope", &scopes)]);
        let answer = push(&world, &request);
        assert_eq!(answer.status, 201, "{}", answer.text());
        let text = page(&world, APP, &answer.at("request_uri")).text();
        assert!(text.contains(&format!("<ul><li class=\"grave\"><strong>Careful:</strong> {words}")), "{text}");
        assert_eq!(text.matches("<li").count(), if scope == "repo:*" { 99 } else { 101 });
        // What can lose somebody a part of what they have comes before all that can't.
        let at = |what: &str| text.find(what).unwrap();
        assert!(at("<li>Delete records of these kinds: app.bsky.graph.follow</li>") < at("<li>See which account this is") && at("<li>See which") < at("<li>Ask the service"), "{text}");
    }
}

/// Two people answer the same request at once: one of them has allowed it, and the other one hears so.
#[test]
fn two_answers_at_once() {
    let world = world();
    account(&world, "bob");
    let uri = ask_for(&world, APP, &[]);
    let fields = [("client_id", APP), ("request_uri", &uri), ("identifier", "bob.pds.test"), ("password", "bob-pass"), ("answer", "allow")];
    let mut job = filled(&fields).job_of(&OAUTH[2]);
    let server = world.server.clone();
    // Bob's is ready, and is written just before Alice's.
    let server::Step::Hash(question) = job.run(&world.server, store::Reads::Wait) else { panic!("no hash") };
    job.hashed(question, server::Hashed::Checked(true));
    let is_done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let done = is_done.clone();
    world.server.store.standin_meanwhile(Box::new(move || {
        assert!(matches!(job.run(&server, store::Reads::Wait), server::Step::Commit(..)));
        done.store(true, Ordering::SeqCst);
    }));
    says(&allow(&world, &uri), 400, ANSWERED);
    assert!(is_done.load(Ordering::SeqCst));
    let all = allowed(&world);
    assert_eq!((all.len(), all[0].1.did.clone()), (1, session(&world, &sign_in("bob.pds.test", "bob-pass", "")).at("did")));
}

/// There is no cookie that a page elsewhere could ride on, nor one that would let the next person at the same computer in.
#[test]
fn nobody_is_signed_in_already() {
    let world = world();
    let uri = ask_for(&world, APP, &[]);
    let answer = allow(&world, &uri);
    code_in(&answer);
    assert_eq!(answer.headers.get("set-cookie"), None);
    let next = ask_for(&world, APP, &[]);
    let page = page(&world, APP, &next);
    assert_eq!((fields(&page)[2].1.as_str(), names(&page).contains(&"password".to_string())), ("", true));
    // Nor does it help to leave the password out, whoever was here before.
    let fields = [("client_id", APP), ("request_uri", next.as_str()), ("identifier", "alice.pds.test"), ("answer", "allow")];
    says(&send(&world, &filled(&fields)).reply, 400, WRONG);
    // An app that asks for `prompt=none` is told so without a page, and nobody can allow such a request.
    let silent = silent(&next, APP);
    assert!(sent_to(&self::page(&world, APP, &silent)).contains("&error=login_required&"));
    says(&allow(&world, &silent), 400, "This isn't an answer that our page gives. Go back to the app and start again.");
    for answer in ["", "yes", "Allow"] {
        let fields = [("client_id", APP), ("request_uri", next.as_str()), ("identifier", "alice.pds.test"), ("password", "alice-pass"), ("answer", answer)];
        says(&send(&world, &filled(&fields)).reply, 400, "This isn't an answer that our page gives. Go back to the app and start again.");
    }
    assert_eq!(allowed(&world).len(), 1);
}

/// Our own mistakes and too many requests: a person gets a page for these too, and not what is inside.
#[test]
fn when_something_is_wrong_here() {
    let world = world();
    let uri = ask_for(&world, APP, &[]);
    world.net.lock().unwrap().no_hashes = true;
    let fields = [("client_id", APP), ("request_uri", &uri), ("identifier", "alice.pds.test"), ("password", "alice-pass"), ("answer", "allow")];
    let answer = walk_job(&world, &mut filled(&fields).job_of(&OAUTH[2]), |_, _| Act::Refuse).reply;
    says(&answer, 503, "Go back to the app, and try again in a moment.");
    assert_eq!(answer.headers.get("retry-after"), Some("1"));
}

#[test]
fn verbs() {
    let site = Site::of(world());
    for (path, verbs) in [(PATH, "OPTIONS, GET, HEAD, POST"), ("/oauth/par", "OPTIONS, POST"), ("/oauth/token", "OPTIONS, POST"), ("/oauth/revoke", "OPTIONS, POST")] {
        let answer = site.answer(&Sent::new(Method::Put, path));
        assert_eq!((answer.status, answer.headers.get("allow")), (405, Some(verbs)));
    }
    assert_eq!(site.answer(&Sent::get("/oauth/par")).headers.get("allow"), Some("OPTIONS, POST"));
}
