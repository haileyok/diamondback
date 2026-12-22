//! Apps whose requests come slowly. A proof is good for some minutes, and a body may take longer, so the proof is looked at and used up while only the head is here
//! (`Pds::admit`). What else may end meanwhile is looked at when all of it is.

use super::methods::{End, allowed, allowed_by, own, proof, put_an_end, url, with_end, world};
use super::proofs::Client;
use super::pushes::{APP, nonce};
use super::tokens::{did_of, exchange, login_with, new_verifier, number_of, refresh, revoke};
use crate::accounts::proxy::services;
use crate::accounts::steps::{change, row};
use crate::requests::{Sent, Site};
use crate::world::{Ask, Reply, World, now_ms, reply};
use encoding::base64url_encode;
use hash::sha256;
use http::{Admit, Answered, Handler, Head, Request, RequestBody};
use server::Step;
use std::sync::OnceLock;
use std::time::Duration;
use store::Reads;

const MANY: &str = "atproto blob:*/* repo:* account:repo?action=manage";
const UPLOAD: &str = "com.atproto.repo.uploadBlob";
/// The most seconds that a proof may be old.
const OLD: u64 = 190;
/// One of this age is good for three seconds more at least, as this machine may be busy, and not after five.
const NEARLY_OLD: u64 = OLD - 4;
const UNTIL_OLD: u64 = 5000;

fn picture() -> Ask {
    Ask::upload(UPLOAD, "text/plain", b"slowly, over a thin line")
}

/// A head with this token and a proof that was made so many seconds ago by this key.
fn head_by(site: &Site, ask: &Ask, token: &str, key: &Client, age: u64) -> Head {
    head_of(site, ask, token, key, age, &nonce(&site.world))
}

fn head_of(site: &Site, ask: &Ask, token: &str, key: &Client, age: u64, nonce: &str) -> Head {
    head_with(site, ask, token, &[&aged(ask, token, key, age, nonce)])
}

fn aged(ask: &Ask, token: &str, key: &Client, age: u64, nonce: &str) -> String {
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let id = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (digest, at) = (base64url_encode(&sha256(token.as_bytes())), now_ms() / 1000 - age);
    key.sign(&format!(r#"{{"jti":"head {id}","htm":"POST","htu":"{}","iat":{at},"nonce":"{nonce}","ath":"{digest}"}}"#, url(ask)))
}

fn head_with(site: &Site, ask: &Ask, token: &str, proofs: &[&str]) -> Head {
    let (target, authorization) = (format!("/xrpc/{}", ask.nsid), format!("DPoP {token}"));
    let mut sent = Sent::post(&target, ask.body.as_deref().unwrap()).header("Authorization", &authorization);
    for (name, value) in &ask.headers {
        sent = sent.header(name, value);
    }
    for proof in proofs {
        sent = sent.header("DPoP", proof);
    }
    site.head(&sent)
}

fn head(site: &Site, ask: &Ask, token: &str) -> Head {
    head_by(site, ask, token, &Client::new(0), 0)
}

/// `Some`: nobody waits for its body, and this is the answer.
fn refused(site: &Site, head: &Head) -> Option<Reply> {
    match site.pds.admit(head) {
        // An app may send all of its body before it looks, and then it needs the time for that.
        Admit::Refuse { max, response } => {
            assert_eq!(max, site.world.server.config.blob_limit);
            Some(reply(response))
        }
        Admit::Answer(_) => panic!("the connection of a slow app would break before it has read why"),
        Admit::Body { .. } => None,
        Admit::Stream | Admit::Either { .. } => panic!("it wants the body as it comes"),
    }
}

/// The rest of it is here.
fn comes(site: &Site, head: Head, ask: &Ask) -> Reply {
    let (sender, answer) = http::Reply::standin();
    site.pds.handle(Request { head, body: RequestBody::Bytes(ask.body.clone().unwrap()) }, sender);
    match answer.recv_timeout(Duration::from_secs(20)).expect("no answer") {
        Answered::Response(response) => reply(response),
        Answered::Upgrade(_) => panic!("a WebSocket"),
    }
}

fn wait_until(time: u64) {
    std::thread::sleep(Duration::from_millis(time.saturating_sub(now_ms())));
}

/// A proof that is good for some seconds more, and a body that takes longer.
#[test]
fn a_body_may_take_longer_than_its_proof_is_good() {
    let site = Site::of(world());
    let token = allowed(&site.world, MANY);
    let ask = picture();
    let slow = head_by(&site, &ask, &token, &Client::new(0), NEARLY_OLD);
    let end = now_ms() + UNTIL_OLD;
    assert!(refused(&site, &slow).is_none());
    wait_until(end);
    comes(&site, slow, &ask).ok();
    // One that begins now with such a proof is told so before it sends its body.
    let late = refused(&site, &head_by(&site, &ask, &token, &Client::new(0), OLD + 2)).expect("a proof that is too old");
    assert_eq!((late.status, late.at("error").as_str()), (401, "invalid_dpop_proof"));
}

/// The word that `admit` leaves for `handle` is all that says that somebody has looked. Without it everything is looked at when the body is here.
#[test]
fn without_the_word_the_job_looks_itself() {
    let site = Site::of(world());
    let token = allowed(&site.world, MANY);
    let (ask, key) = (picture(), Client::new(0));
    // Nobody has seen these heads.
    comes(&site, head(&site, &ask, &token), &ask).ok();
    let old = comes(&site, head_by(&site, &ask, &token, &key, OLD + 2), &ask);
    assert_eq!((old.status, old.at("error").as_str()), (401, "invalid_dpop_proof"));
    // Its proof has been used, and nothing says for what.
    let mut seen = head(&site, &ask, &token);
    assert!(refused(&site, &seen).is_none());
    seen.note = OnceLock::new();
    comes(&site, seen, &ask).is(401, "invalid_dpop_proof", "DPoP proof replayed");
}

/// An import goes by the time at which it began, so that its token is good to its end. But a proof that nobody has looked at goes by the clock, as what was used is
/// forgotten by that.
#[test]
fn an_import_that_had_to_wait_has_an_old_proof() {
    let world = world();
    let token = allowed(&world, MANY);
    let import = |wait: u64| {
        let ask = Ask::upload("com.atproto.repo.importRepo", "application/vnd.ipld.car", b"no file");
        let proof = aged(&ask, &token, &Client::new(0), NEARLY_OLD, &nonce(&world));
        let mut job = ask.header("Authorization", &format!("DPoP {token}")).header("DPoP", &proof).job();
        world.server.store.standin_cold(number_of(&world, "alice"));
        let end = now_ms() + wait;
        assert!(matches!(job.run(&world.server, Reads::Cached), Step::Cold));
        wait_until(end);
        world.finish(&mut job, Reads::Wait)
    };
    assert_eq!(import(0).status, 400);
    let late = import(UNTIL_OLD);
    assert_eq!((late.status, late.at("error").as_str()), (401, "invalid_dpop_proof"));
}

/// Whichever comes to its end first, and also after both.
#[test]
fn a_proof_counts_for_one_of_two_heads() {
    let site = Site::of(world());
    let token = allowed(&site.world, MANY);
    let ask = picture();
    let nonce = nonce(&site.world);
    let digest = base64url_encode(&sha256(token.as_bytes()));
    let proof = Client::new(0).sign(&format!(r#"{{"jti":"both","htm":"POST","htu":"{}","iat":{},"nonce":"{nonce}","ath":"{digest}"}}"#, url(&ask), now_ms() / 1000));
    let both = [head_with(&site, &ask, &token, &[&proof]), head_with(&site, &ask, &token, &[&proof])];
    let seen: Vec<Option<Reply>> = std::thread::scope(|scope| {
        let running: Vec<_> = both.iter().map(|head| scope.spawn(|| refused(&site, head))).collect();
        running.into_iter().map(|one| one.join().unwrap()).collect()
    });
    let refusals: Vec<&Reply> = seen.iter().flatten().collect();
    assert_eq!(refusals.len(), 1);
    refusals[0].is(401, "invalid_dpop_proof", "DPoP proof replayed");
    let [first, second] = both;
    comes(&site, if seen[0].is_none() { first } else { second }, &ask).ok();
    refused(&site, &head_with(&site, &ask, &token, &[&proof])).unwrap().is(401, "invalid_dpop_proof", "DPoP proof replayed");
}

/// Nothing that ends an app's access waits for a body.
#[test]
fn what_ends_while_the_body_comes() {
    for end in [None, Some(End::Password), Some(End::Takedown), Some(End::Release), Some(End::Deletion), Some(End::Successor)] {
        let site = Site::of(world());
        let world = &site.world;
        let (did, number) = (did_of(world, "alice"), number_of(world, "alice"));
        let answer = exchange(world, &login_with(world, APP, "alice", "atproto", &new_verifier())).ok();
        // It may not even send this. But whether it still is anybody comes first.
        let ask = picture();
        let head = head(&site, &ask, &answer.at("access_token"));
        assert!(refused(&site, &head).is_none());
        match end {
            None => drop(revoke(world, &answer.at("refresh_token")).ok()),
            Some(end) => put_an_end(world, &did, end),
        }
        let said = comes(&site, head, &ask);
        assert_eq!((said.status, said.at("error").as_str(), said.at("message").as_str()), (401, "invalid_token", "Invalid token"), "{end:?}");
        assert!(row(world, number, b"b/").is_none());
    }
}

/// It is good for what began while it was, and so is one that a refresh has replaced in the meantime.
#[test]
fn a_token_that_ends_while_the_body_comes() {
    let site = Site::of(world());
    let world = &site.world;
    let ask = picture();
    let (token, end) = with_end(&allowed(world, MANY), now_ms() as i64 + 2500);
    let slow = head(&site, &ask, &token);
    assert!(refused(&site, &slow).is_none());
    wait_until(end);
    comes(&site, slow, &ask).ok();
    refused(&site, &head(&site, &ask, &token)).unwrap().is(401, "invalid_token", "\"exp\" claim timestamp check failed");

    let app = format!("http://localhost?{}", super::pushes::form(&[("scope", MANY)]));
    let first = exchange(world, &login_with(world, &app, "alice", MANY, &new_verifier())).ok();
    let slow = head(&site, &ask, &first.at("access_token"));
    assert!(refused(&site, &slow).is_none());
    super::tokens::refresh_as(world, &app, &first.at("refresh_token")).ok();
    comes(&site, slow, &ask).ok();
    refused(&site, &head(&site, &ask, &first.at("access_token"))).unwrap().is(401, "invalid_token", "Invalid token");
}

/// An event loop doesn't wait for a grant that isn't in memory. The proof is used up all the same, and the rest is looked at later.
#[test]
fn a_grant_that_is_not_in_memory() {
    let site = Site::of(world());
    let world = &site.world;
    let app = format!("http://localhost?{}", super::pushes::form(&[("scope", MANY)]));
    let first = exchange(world, &login_with(world, &app, "alice", MANY, &new_verifier())).ok();
    let (ask, number, token) = (picture(), number_of(world, "alice"), first.at("access_token"));
    let cold = |head: &Head| {
        world.server.store.standin_cold(number);
        assert!(refused(&site, head).is_none());
        assert!(head.note.get().is_some());
    };
    let slow = head_by(&site, &ask, &token, &Client::new(0), NEARLY_OLD);
    let end = now_ms() + UNTIL_OLD;
    cold(&slow);
    wait_until(end);
    comes(&site, slow, &ask).ok();

    let of_another = head_by(&site, &ask, &token, &Client::new(1), 0);
    cold(&of_another);
    comes(&site, of_another, &ask).is(401, "invalid_token", "Invalid DPoP key binding");

    super::tokens::refresh_as(world, &app, &first.at("refresh_token")).ok();
    let before = head(&site, &ask, &token);
    cold(&before);
    comes(&site, before, &ask).is(401, "invalid_token", "Invalid token");
}

/// A body whose length nobody knew before. `admit` has used up the proof for it.
#[test]
fn one_that_turns_out_to_be_too_long() {
    let site = Site::of(world());
    let token = allowed(&site.world, MANY);
    let mut ask = Ask::upload(UPLOAD, "text/plain", b"");
    ask = ask.header("Transfer-Encoding", "chunked");
    let head = head(&site, &ask, &token);
    assert_eq!(head.content_length(), None);
    assert!(refused(&site, &head).is_none() && head.note.get().is_some());
    let said = reply(site.pds.too_large(&head));
    assert_eq!((said.status, said.at("error").as_str()), (413, "PayloadTooLarge"), "{}", said.text());
}

/// The same words before the body as after it, and what an app needs to try again.
#[test]
fn what_is_wrong_is_said_before_the_body() {
    let site = Site::of(world());
    let token = allowed(&site.world, MANY);
    let ask = picture();
    let wrong = |proofs: &[&str]| {
        let early = refused(&site, &head_with(&site, &ask, &token, proofs)).expect("it waits for the body");
        let late = comes(&site, head_with(&site, &ask, &token, proofs), &ask);
        assert_eq!((early.status, early.text()), (late.status, late.text()));
        for name in ["www-authenticate", "dpop-nonce", "cache-control", "vary", "access-control-expose-headers", "access-control-allow-origin", "content-type"] {
            assert_eq!(early.headers.get(name), late.headers.get(name), "{name}");
        }
        assert!(early.headers.get("dpop-nonce").is_some());
        early.at("error")
    };
    assert_eq!(wrong(&[]), "invalid_dpop_proof");
    assert_eq!(wrong(&["", ""]), "invalid_dpop_proof");
    let digest = base64url_encode(&sha256(token.as_bytes()));
    let without = Client::new(0).sign(&format!(r#"{{"jti":"none","htm":"POST","htu":"{}","iat":{},"ath":"{digest}"}}"#, url(&ask), now_ms() / 1000));
    assert_eq!(wrong(&[&without]), "use_dpop_nonce");
    assert_eq!(wrong(&[&aged(&ask, &token, &Client::new(1), 0, &nonce(&site.world))]), "invalid_token");
}

/// Where no app gets in, or nothing is waited for, nobody looks at what it brings, and nothing fails because of it.
#[test]
fn where_nobody_looks_before_the_body() {
    let site = Site::of(world());
    let token = allowed(&site.world, MANY);
    let ask = Ask::post("com.atproto.server.resetPassword", r#"{"token":"AAAAA-AAAAA","password":"another-pass"}"#);
    let head = head_with(&site, &ask, &token, &[]);
    assert!(refused(&site, &head).is_none() && head.note.get().is_none());
    assert_eq!(comes(&site, head, &ask).at("error"), "InvalidToken");
    // Any method for another server takes one, and a short body for it waits here too. A long one doesn't.
    let ask = Ask::post("app.bsky.graph.muteActor", r#"{"actor":"did:plc:abcdefghijklmnopqrstuvwx"}"#);
    let short = self::head(&site, &ask, &token);
    assert!(refused(&site, &short).is_none() && short.note.get().is_some());
    let long = self::head(&site, &Ask::post("app.bsky.graph.muteActor", &"a".repeat(70_000)), &token);
    assert!(matches!(site.pds.admit(&long), Admit::Stream) && long.note.get().is_none());
    // Nor at a session's token, or at a body that has come already: there is none.
    let own = own(&site.world);
    for (scheme, token, body) in [("Bearer", &own, b"hello".as_slice()), ("DPoP", &token, b"")] {
        let authorization = format!("{scheme} {token}");
        let sent = Sent::post("/xrpc/com.atproto.repo.uploadBlob", body).header("Authorization", &authorization).header("Content-Type", "text/plain");
        let head = site.head(&sent);
        assert!(refused(&site, &head).is_none() && head.note.get().is_none());
    }
    // A length of nothing is one too.
    let empty = self::head(&site, &Ask::upload(UPLOAD, "text/plain", b"").header("Content-Length", "0"), &token);
    assert_eq!(empty.content_length(), Some(0));
    assert!(refused(&site, &empty).is_none() && empty.note.get().is_none());
}

/// With OAuth off nobody looks at a token that is from before that. The job says what it says to any header that it doesn't know.
#[test]
fn nobody_looks_with_oauth_off() {
    let token = allowed(&world(), MANY);
    let site = Site::of(World::new());
    super::pages::account(&site.world, "alice");
    let ask = picture();
    let head = head(&site, &ask, &token);
    assert!(refused(&site, &head).is_none() && head.note.get().is_none());
    let said = comes(&site, head, &ask);
    assert_eq!((said.status, said.headers.get("dpop-nonce")), (401, None), "{}", said.text());
}

/// One in which each address may ask only so often, and a token.
fn limited() -> (Site, String) {
    let site = Site::of(World::with(|config| {
        config.has_oauth = true;
        config.has_rate_limits = true;
        services(config);
    }));
    super::pushes::publish(&site.world, APP);
    super::pages::account(&site.world, "alice");
    let token = allowed_by(&site.world, "alice", MANY);
    (site, token)
}

/// Whoever leaves before the body has had a proof looked at and remembered, so that counts. A request whose body does come has counted once.
#[test]
fn heads_count_without_their_bodies() {
    let (site, token) = limited();
    let ask = Ask::upload(UPLOAD, "no type", b"slowly");
    // To ask for one counts too.
    let nonce = nonce(&site.world);
    let mut looked_at = 0;
    loop {
        let head = head_of(&site, &ask, &token, &Client::new(0), 0, &nonce);
        assert!(refused(&site, &head).is_none());
        if head.note.get().is_none() {
            assert_eq!(comes(&site, head, &ask).status, 429);
            break;
        }
        looked_at += 1;
        assert!(looked_at <= 3000);
        // Whatever becomes of it
        if looked_at <= 500 {
            assert_eq!(comes(&site, head, &ask).status, 400);
        }
    }
    assert!(looked_at > 2900, "{looked_at}");
}

/// One that has counted may go on, however many come from its address before its body is here.
#[test]
fn others_that_come_meanwhile_take_nothing_from_it() {
    let (site, token) = limited();
    let ask = picture();
    let head = head(&site, &ask, &token);
    assert!(refused(&site, &head).is_none() && head.note.get().is_some());
    let mut other = Ask::get("com.atproto.server.describeServer", "");
    other.ip = head.client.unwrap().to_string();
    let mut others = 0;
    while site.world.ask(&other).status == 200 {
        others += 1;
        assert!(others <= 3000);
    }
    assert!(others > 2900, "{others}");
    assert_eq!(site.world.ask(&other).status, 429);
    let answer = comes(&site, head, &ask);
    assert_eq!(answer.status, 200, "{}", answer.text());
    assert_eq!(answer.headers.get("ratelimit-remaining"), Some("0"));
}

/// Whoever fetches all repositories may ask twice as often, by a limit that counts only once we know who asks. That isn't for apps: their proofs cost something before that.
#[test]
fn a_repository_for_an_app_counts_like_all_else() {
    let (site, token) = limited();
    let query = format!("did={}", did_of(&site.world, "alice"));
    let plain = Ask::get("com.atproto.sync.getRepo", &query);
    let ask = plain.clone().header("Authorization", &format!("DPoP {token}"));
    let right = proof(&Client::new(0), "GET", &url(&ask), &nonce(&site.world), &token);
    let mut refusals = 0;
    while site.world.ask(&ask).status == 401 {
        refusals += 1;
        assert!(refusals <= 3000);
    }
    assert!(refusals > 2900, "{refusals}");
    // Nobody looks at a right one either.
    assert_eq!(site.world.ask(&ask.clone().header("DPoP", &right)).status, 429);
    // And a crawler goes on, from the same address.
    site.world.ask(&plain).ok();
}

/// Each refusal counts among the requests of its address. After those nobody looks at a proof any more, and the job says why.
#[test]
fn refusals_count_too() {
    let (site, token) = limited();
    let ask = picture();
    let mut told = 0;
    while refused(&site, &head_with(&site, &ask, &token, &[])).is_some() {
        told += 1;
        assert!(told <= 3000);
    }
    assert!(told > 2900, "{told}");
    assert_eq!(comes(&site, head_with(&site, &ask, &token, &[]), &ask).status, 429);
}
