//! Apps that sign with a key of their own: what they may say of their keys, what they sign, and what that is good for. `vectors/signers.json` has
//! what the reference says to each; signers.mjs makes it.

use super::attestations;
use super::pages::{account, allow_as, code_in, page, sent_to, world};
use super::proofs;
use super::pushes::{self, body, form, proof, publish, push, push_from};
use super::tokens::{
    Login, OLD_TOKEN, REVOKE, TOKEN, ask, challenge, exchange as exchange_unsigned, fields, grants, is_refused, new_verifier, number_of, refresh_as, request_uri, send_as,
    written_meanwhile,
};
use crate::accounts::proxy::services;
use crate::accounts::steps::{put, rows as rows_of};
use crate::world::{Reply, World, now_ms};
use json::Json;
use oauth::{Client, Keys, Signed, Signs, Unsigned, assertion_in, check_assertion};
use server::{Allowed, Failure, InUse, OAUTH, Why};
use std::sync::atomic::{AtomicU32, Ordering};
use store::Reads;

const ID: &str = "https://app.zz/client.json";
const HERE: &str = "https://pds.test";
/// An app that signs, and where it has its keys if they aren't in its metadata.
pub const APP: &str = "https://app.zz/signs.json";
pub const KEYS: &str = "https://app.zz/jwks.json";
const TYPE: &str = "urn:ietf:params:oauth:client-assertion-type:jwt-bearer";
const MINUTE: u64 = 60 * 1000;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;
const OTHER_SIGNER: &str = "The session was initiated with a different key than the client assertion currently used";
const UNSIGNED: &str = "client authentication method \"private_key_jwt\" required a \"client_assertion\"";

fn vectors() -> Json {
    json::parse(include_bytes!("../../vectors/signers.json"), &cbor::Limits { depth: 32, items: 1 << 20 }).ok().unwrap()
}

fn rows(vectors: &Json, name: &str) -> Vec<Vec<Json>> {
    let Some(Json::Array(rows)) = vectors.get(name).cloned() else { panic!("no {name}") };
    rows.into_iter().map(|row| if let Json::Array(row) = row { row } else { panic!("{name}: a row isn't a list") }).collect()
}

fn time(vectors: &Json) -> u64 {
    let Some(Json::Number(now)) = vectors.get("now") else { panic!("no now") };
    now.as_str().parse().unwrap()
}

fn text<'a>(json: &'a Json, name: &str) -> &'a str {
    json.get(name).and_then(Json::text).unwrap_or_else(|| panic!("no {name}"))
}

/// The thumbprint of one of the keys that the app of the vectors signs with.
fn thumbprint(vectors: &Json, which: usize) -> String {
    let Some(Json::Array(keys)) = vectors.get("keys") else { panic!("no keys") };
    text(&keys[which], "thumbprint").to_string()
}

/// What an app may say of its keys.
#[test]
fn metadata_as_the_reference_sees_them() {
    let (mut good, mut bad, mut stricter) = (0, 0, Vec::new());
    for row in rows(&vectors(), "metadata") {
        let name = row[0].text().unwrap();
        // It says that with other words where the metadata are all right and only the assertion isn't.
        let is_good = row[2].get("error").is_none_or(|error| error.text() != Some("invalid_client_metadata"));
        let ours = Client::read(ID, &row[1]);
        match (is_good, &ours) {
            (true, Ok(client)) => {
                good += 1;
                let expected = match (name, row[1].get("jwks_uri")) {
                    ("none with a key", _) => Signs::Never,
                    (_, Some(url)) => Signs::At(url.text().unwrap().to_string()),
                    (_, None) => Signs::With(std::sync::Arc::new(Keys::read(row[1].get("jwks").unwrap()).unwrap())),
                };
                assert_eq!(client.signs, expected, "{name}");
                assert!(client.size() > 256 + ID.len(), "{name}");
            }
            (false, Err(_)) => bad += 1,
            (true, Err(why)) => stricter.push(format!("{name}: {why}")),
            (false, Ok(_)) => panic!("{name}: the reference refuses it"),
        }
    }
    assert_eq!(
        stricter,
        [
            "alg none: token_endpoint_auth_signing_alg has to be ES256",
            "RS256: token_endpoint_auth_signing_alg has to be ES256",
            "only a key for RS256: jwks has no public key for ES256 with a kid",
            "a port: jwks_uri has to be https:// and the name of a public host without a port, written as a browser would send it",
        ]
    );
    assert_eq!((good, bad), (5, 18));
}

/// Which keys of a list count, and that the one that is meant is the only one of its name.
#[test]
fn lists_as_the_reference_sees_them() {
    let vectors = vectors();
    let now = time(&vectors);
    let (mut good, mut bad, mut stricter) = (0, 0, Vec::new());
    for row in rows(&vectors, "lists") {
        let name = row[0].text().unwrap();
        let ours = Keys::read(&row[1]).map(|keys| check_assertion(row[2].text().unwrap(), ID, HERE, &keys, now));
        match (row[3].get("ok").is_some(), &ours) {
            (true, Ok(Ok(signed))) => {
                good += 1;
                assert_eq!(signed.signer, thumbprint(&vectors, 0), "{name}");
            }
            (false, Err(_) | Ok(Err(_))) => {
                bad += 1;
                // Where nobody can say which key is meant, it may be there the next time.
                let wants_another = !["another key by this name"].contains(&name);
                assert!(ours.is_err() || (ours == Ok(Err(Unsigned::NoKey))) == wants_another, "{name}: {ours:?}");
            }
            (true, _) => stricter.push(name.to_string()),
            (false, _) => panic!("{name}: the reference refuses it"),
        }
    }
    assert_eq!((good, bad, stricter), (10, 33, vec!["revoked".to_string()]));

    // How many there may be, as all are looked through for each request.
    let written = |count: usize| {
        let key = match rows(&vectors, "lists")[0][1].get("keys") {
            Some(Json::Array(keys)) => keys[0].clone(),
            _ => panic!(),
        };
        Json::Object(vec![("keys".to_string(), Json::Array(vec![key; count]))])
    };
    let list = |count: usize| Keys::read(&written(count));
    assert!(list(100).is_ok_and(|keys| !keys.is_empty() && keys.size() > 100 * 100));
    assert_eq!(list(101), Err("keys has more than 100".to_string()));

    // What an app's metadata take in memory has a bound, and what they say of its keys counts there too.
    let size = |member: &str, value: Json| {
        let Json::Object(mut members) = rows(&vectors, "metadata")[0][1].clone() else { panic!() };
        members.retain(|(name, _)| name != "jwks");
        members.push((member.to_string(), value));
        Client::read(ID, &Json::Object(members)).unwrap().size()
    };
    let at = |path: &str| size("jwks_uri", Json::Text(format!("https://app.zz/{path}")));
    assert_eq!(size("jwks", written(100)) - size("jwks", written(1)), list(100).unwrap().size() - list(1).unwrap().size());
    assert_eq!(at(&"x".repeat(1000)) - at("x"), 999);
}

/// What an app signs. Where our answer is another one, OAUTH.md says why, under "Differences from the reference".
#[test]
fn assertions_as_the_reference_sees_them() {
    let vectors = vectors();
    let now = time(&vectors);
    let keys = Keys::read(vectors.get("set").unwrap()).unwrap();
    let (mut good, mut bad, mut stricter, mut milder) = (0, 0, Vec::new(), Vec::new());
    for row in rows(&vectors, "cases") {
        let (name, sent, theirs) = (row[0].text().unwrap().to_string(), &row[1], &row[3]);
        let ours = assertion_in(sent).map(|assertion| check_assertion(assertion, ID, HERE, &keys, now));
        match (theirs.get("ok").is_some(), &ours) {
            (true, Some(Ok(signed))) => {
                good += 1;
                assert_eq!(signed.signer, thumbprint(&vectors, (name == "its other key") as usize), "{name}");
            }
            (false, None) => {
                bad += 1;
                assert_eq!(text(theirs, "error"), "invalid_request", "{name}");
            }
            (false, Some(Err(Unsigned::Invalid(why)))) => {
                bad += 1;
                // In the same words, but for those that say what only one of us looks at.
                let theirs = text(theirs, "message");
                let ours = format!("Validation of \"client_assertion\" failed: {why}");
                if theirs != ours {
                    let known = ["no kid", "kid is a number", "alg none", "alg none without a signature", "alg HS256", "no alg", "two parts", "four parts", "not a token", "claims are a list", "header is a list"];
                    assert!(known.contains(&name.as_str()), "{name}: {theirs}, and ours {ours}");
                }
            }
            (false, Some(Err(Unsigned::NoKey))) => {
                bad += 1;
                assert!(text(theirs, "message").ends_with("no applicable key found in the JSON Web Key Set"), "{name}");
            }
            (true, Some(Err(_))) => stricter.push(name),
            (false, Some(Ok(_))) => milder.push(name),
            (true, None) => panic!("{name}: we don't see it"),
        }
    }
    assert_eq!(stricter, ["ES384", "RS256", "EdDSA", "crit", "empty jti", "jti is a number", "a longer jti"]);
    // For an app whose clock is wrong by up to half a minute. That it comes a second time is for the server to see.
    let clock = ["-30 s old", "-29 s old", "-1 s old", "61 s old", "89 s old", "90 s old", "ends in -29 s", "ends in -1 s", "ends in 0 s", "begins in 1 s", "begins in 29 s", "begins in 30 s", "twice"];
    assert_eq!(milder, clock);
    assert_eq!((good, bad), (19, 52));
}

/// How long it is remembered that one came: until it could be taken no more, whatever it says of its own end.
#[test]
fn until_when_an_assertion_counts() {
    let vectors = vectors();
    let now = time(&vectors);
    let keys = Keys::read(vectors.get("set").unwrap()).unwrap();
    let mut marks = Vec::new();
    for row in rows(&vectors, "cases") {
        let name = row[0].text().unwrap().to_string();
        let Some(assertion) = assertion_in(&row[1]) else { continue };
        let Ok(Signed { minute, mark, .. }) = check_assertion(assertion, ID, HERE, &keys, now) else { continue };
        // The last moment at which it is taken, and the first at which it isn't.
        let is_taken = |at: u64| check_assertion(assertion, ID, HERE, &keys, at).is_ok();
        let ends = (now..now + 200_000).step_by(500).find(|at| !is_taken(*at)).unwrap_or_else(|| panic!("{name} is good for ever"));
        assert!(!oauth::Nonces::is_past(minute, ends - 500), "{name}: forgotten while it's good");
        assert!(oauth::Nonces::is_past(minute, ends + 60_000), "{name}: kept for too long");
        marks.push((name, mark));
    }
    // Each has its own, but for the two that are the same.
    let same: Vec<&str> = marks.iter().filter(|(_, mark)| marks.iter().filter(|other| other.1 == *mark).count() > 1).map(|one| one.0.as_str()).collect();
    assert_eq!(same, ["once", "twice"]);
}

// ---- With a whole server

/// A key of an app's own, and the name that the app has for it.
pub struct Signer {
    key: proofs::Client,
    name: &'static str,
}

impl Signer {
    /// The vectors have two.
    pub fn new(which: usize) -> Signer {
        let vectors = vectors();
        let Some(Json::Array(keys)) = vectors.get("keys") else { panic!("no keys") };
        Signer { key: proofs::Client::of(&keys[which]), name: ["one", "two"][which] }
    }

    /// The same with another name.
    pub fn named(which: usize, name: &'static str) -> Signer {
        Signer { name, ..Signer::new(which) }
    }

    fn jwk(&self) -> String {
        self.key.jwk.replacen('{', &format!(r#"{{"kid":"{}","use":"sig","alg":"ES256","#, self.name), 1)
    }

    fn assertion(&self, app: &str, id: &str, audience: &str) -> String {
        let header = format!(r#"{{"alg":"ES256","kid":"{}"}}"#, self.name);
        self.key.sign_under(&header, &format!(r#"{{"iss":"{app}","sub":"{app}","aud":"{audience}","jti":"{id}","iat":{}}}"#, now_ms() / 1000))
    }

    /// One that nobody has used.
    pub fn sign(&self) -> String {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        self.assertion(APP, &format!("number {}", COUNT.fetch_add(1, Ordering::Relaxed)), HERE)
    }
}

pub fn list(keys: &[&Signer]) -> String {
    format!(r#"{{"keys":[{}]}}"#, keys.iter().map(|key| key.jwk()).collect::<Vec<_>>().join(","))
}

/// `at`: where the keys are, if the app doesn't say them itself.
pub fn papers(app: &str, at: Option<&str>, keys: &[&Signer]) -> String {
    let keys = match at {
        Some(url) => format!(r#""jwks_uri":"{url}""#),
        None => format!(r#""jwks":{}"#, list(keys)),
    };
    pushes::papers(app).replace(r#""none""#, &format!(r#""private_key_jwt","token_endpoint_auth_signing_alg":"ES256",{keys}"#))
}

fn set_page(world: &World, url: &str, page: Result<String, Failure>) {
    world.net.lock().unwrap().pages.insert(url.into(), page.map(|text| (200, text)));
}

/// The app has these keys from now on.
fn has(world: &World, keys: &[&Signer]) {
    set_page(world, APP, Ok(papers(APP, None, keys)));
}

/// The same, in a list elsewhere.
pub fn has_at(world: &World, keys: &[&Signer]) {
    set_page(world, APP, Ok(papers(APP, Some(KEYS), &[])));
    set_page(world, KEYS, Ok(list(keys)));
}

/// So long ago came all that comes from now on. After ten minutes the server asks for it again.
pub fn age(world: &World, age: u64) {
    world.net.lock().unwrap().age = age;
}

fn asked(world: &World) -> usize {
    world.net.lock().unwrap().asked.iter().filter(|url| url.starts_with("GET https://app.zz")).count()
}

pub fn signature(assertion: &str) -> [(&str, &str); 2] {
    [("client_assertion_type", TYPE), ("client_assertion", assertion)]
}

pub fn push_with(world: &World, assertion: &str) -> Reply {
    push(world, &(body(APP) + "&" + &form(&signature(assertion))))
}

/// Alice has allowed the app, which signed with this key.
fn login(world: &World, by: &Signer) -> Login {
    let verifier = new_verifier();
    let challenge = challenge(&verifier);
    let asks = [("client_id", APP), ("response_type", "code"), ("code_challenge", challenge.as_str()), ("code_challenge_method", "S256"), ("scope", "atproto"), ("redirect_uri", "https://app.zz/cb")];
    let pushed = push(world, &form(&[&asks[..], &signature(&by.sign())].concat()));
    pushed.ok_as(201);
    let answer = allow_as(world, APP, &pushed.at("request_uri"), "alice.pds.test", "alice-pass");
    Login { client: APP.into(), code: code_in(&answer), verifier }
}

fn exchange(world: &World, login: &Login, assertion: &str) -> Reply {
    send_as(world, TOKEN, &proofs::Client::new(0), &[&fields(login)[..], &signature(assertion)].concat())
}

fn refresh(world: &World, token: &str, assertion: &str) -> Reply {
    let fields = [("grant_type", "refresh_token"), ("client_id", APP), ("refresh_token", token)];
    send_as(world, TOKEN, &proofs::Client::new(0), &[&fields[..], &signature(assertion)].concat())
}

/// The refresh token of a session that the app has.
#[track_caller]
fn begin(world: &World, by: &Signer) -> String {
    exchange(world, &login(world, by), &by.sign()).ok().at("refresh_token")
}

#[track_caller]
pub fn is_unsigned(reply: &Reply, why: &str) {
    reply.is_refused(400, "invalid_client", &format!("Validation of \"client_assertion\" failed: {why}"));
}

pub const NO_KEY: &str = "no applicable key found in the JSON Web Key Set";

/// All that is there for an app that signs, and that its keys are asked for once.
#[test]
fn an_app_that_signs() {
    for has in [has, has_at] {
        let world = world();
        let (one, two) = (Signer::new(0), Signer::new(1));
        has(&world, &[&two, &one]);
        let login = login(&world, &one);
        let row = rows_of(&world, 0, "o/q/").into_iter().find_map(|row| Allowed::read(&row.1)).unwrap();
        assert_eq!(row.signer, Some(one.key.thumbprint.clone()));
        let fetches = asked(&world);
        let answer = exchange(&world, &login, &one.sign()).ok();
        let (_, grant) = &grants(&world)[0];
        assert_eq!((&grant.signer, &grant.key), (&Some(one.key.thumbprint.clone()), &proofs::Client::new(0).thumbprint));
        assert_eq!((answer.at("expires_in").as_str(), grant.ends), ("3600", grant.created + HOUR));
        let mut token = answer.at("refresh_token");
        for count in 1..4 {
            token = refresh(&world, &token, &one.sign()).ok().at("refresh_token");
            let (_, grant) = &grants(&world)[0];
            assert_eq!((grant.count, &grant.signer), (count, &Some(one.key.thumbprint.clone())));
        }
        assert_eq!((asked(&world), fetches <= 2), (fetches, true));
    }
}

/// At each place where an app says who it is. Whoever isn't it learns nothing and ends nothing, and the app goes on.
#[test]
fn who_does_not_sign_gets_nothing() {
    let world = world();
    let (one, two) = (Signer::new(0), Signer::new(1));
    has(&world, &[&one]);
    let waiting = login(&world, &one);
    let token = begin(&world, &one);
    let before = (rows_of(&world, 0, ""), rows_of(&world, number_of(&world, "alice"), "o/"));
    let other = |app: &str, audience: &str, id: &str| one.assertion(app, id, audience);
    let wrong = [
        (two.sign(), NO_KEY),
        (Signer { name: "one", ..Signer::new(1) }.sign(), "signature verification failed"),
        (other("https://app.zz/client.json", HERE, "a"), "unexpected \"iss\" claim value"),
        (other(APP, "https://other.test", "b"), "unexpected \"aud\" claim value"),
        ("nope".to_string(), "it isn't a JWT"),
    ];
    for (assertion, why) in &wrong {
        is_unsigned(&push_with(&world, assertion), why);
        is_unsigned(&exchange(&world, &waiting, assertion), why);
        is_unsigned(&refresh(&world, &token, assertion), why);
    }
    push(&world, &body(APP)).is_refused(400, "invalid_request", UNSIGNED);
    exchange_unsigned(&world, &waiting).is_refused(400, "invalid_request", UNSIGNED);
    refresh_as(&world, APP, &token).is_refused(400, "invalid_request", UNSIGNED);
    assert!((rows_of(&world, 0, ""), rows_of(&world, number_of(&world, "alice"), "o/")) == before);
    push_with(&world, &one.sign()).ok_as(201);
    exchange(&world, &waiting, &one.sign()).ok();
    refresh(&world, &token, &one.sign()).ok();
}

/// The profile wants two keys: whoever has the one of a sign-in isn't the app then.
#[test]
fn one_key_for_both() {
    let world = world();
    let both = Signer { key: proofs::Client::new(0), name: "one" };
    has(&world, &[&both]);
    push_with(&world, &both.sign()).is_refused(400, "invalid_request", "The DPoP proof must be signed with a different key than the client assertion");
}

#[test]
fn an_assertion_counts_once() {
    let world = world();
    let one = Signer::new(0);
    has(&world, &[&one]);
    let used = one.sign();
    push_with(&world, &used).ok_as(201);
    is_unsigned(&push_with(&world, &used), "jti reused");
    // Whoever saw it can't use it at another place either.
    let login = login(&world, &one);
    is_unsigned(&exchange(&world, &login, &used), "jti reused");
    // One that is wrong otherwise uses nothing up, whoever sent it.
    let same = |by: &Signer| by.assertion(APP, "the same", HERE);
    is_unsigned(&exchange(&world, &login, &same(&Signer { name: "one", ..Signer::new(1) })), "signature verification failed");
    exchange(&world, &login, &same(&one)).ok();
    is_unsigned(&push_with(&world, &same(&one)), "jti reused");
    // Another app may have the same numbers.
    let other = "https://app.zz/signs-too.json";
    set_page(&world, other, Ok(papers(other, None, &[&one])));
    push(&world, &(body(other) + "&" + &form(&signature(&one.assertion(other, "the same", HERE))))).ok_as(201);
}

/// The first proof of an app often lacks the nonce, and its library sends the rest once more as it was.
#[test]
fn a_proof_without_a_nonce_uses_up_no_assertion() {
    let world = world();
    let one = Signer::new(0);
    has(&world, &[&one]);
    let login = login(&world, &one);
    let assertion = one.sign();
    let sent = [&fields(&login)[..], &signature(&assertion)].concat();
    let blind = proof(&proofs::Client::new(0), "https://pds.test/oauth/token", None);
    world.finish(&mut ask(TOKEN, &sent, &blind).job_of(&OAUTH[3]), Reads::Cached).is_refused(400, "use_dpop_nonce", "Authorization server requires nonce in DPoP proof");
    send_as(&world, TOKEN, &proofs::Client::new(0), &sent).ok();
}

/// A job runs more than once, and its assertion counts once.
#[test]
fn an_exchange_that_takes_several_runs() {
    let world = world();
    let one = Signer::new(0);
    has(&world, &[&one]);
    let (login, number) = (login(&world, &one), number_of(&world, "alice"));
    let account = crate::accounts::steps::row(&world, number, b"a/").unwrap();
    // The row is what it was, but somebody has written it.
    written_meanwhile(&world, number, b"a/".to_vec(), Some(account));
    exchange(&world, &login, &one.sign()).ok();
}

/// It may be somebody who stole the app's other key, so it hears why, and the code waits for the one that asked for it.
#[test]
fn a_code_is_for_the_key_that_asked_for_it() {
    let world = world();
    let (one, two) = (Signer::new(0), Signer::new(1));
    has(&world, &[&one, &two]);
    let login = login(&world, &one);
    is_refused(&exchange(&world, &login, &two.sign()), OTHER_SIGNER);
    assert_eq!(grants(&world).len(), 0);
    exchange(&world, &login, &one.sign()).ok();
}

#[test]
fn a_refresh_by_another_of_its_keys_ends_the_grant() {
    let world = world();
    let (one, two) = (Signer::new(0), Signer::new(1));
    has(&world, &[&one, &two]);
    let token = begin(&world, &one);
    is_refused(&refresh(&world, &token, &two.sign()), OTHER_SIGNER);
    assert_eq!(grants(&world).len(), 0);
    is_refused(&refresh(&world, &token, &one.sign()), OLD_TOKEN);
}

/// An app takes a stolen key out of its list. What was given out for that is good for nobody then, but it's still there: a list that is empty
/// because somebody made a mistake would sign out all of the app's people otherwise.
#[test]
fn a_removed_key_refreshes_nothing() {
    for has in [has, has_at] {
        let world = world();
        let (one, two) = (Signer::new(0), Signer::new(1));
        // Each request asks for the keys anew.
        age(&world, 11 * MINUTE);
        has(&world, &[&one]);
        let token = begin(&world, &one);
        let before = grants(&world);
        has(&world, &[&two]);
        is_unsigned(&refresh(&world, &token, &one.sign()), NO_KEY);
        is_unsigned(&push_with(&world, &one.sign()), NO_KEY);
        assert!(grants(&world) == before);
        has(&world, &[&one, &two]);
        let token = refresh(&world, &token, &one.sign()).ok().at("refresh_token");
        has(&world, &[&two]);
        is_refused(&refresh(&world, &token, &two.sign()), OTHER_SIGNER);
        assert_eq!(grants(&world).len(), 0);
    }
}

/// Both ways: anybody could go on with what an app got by signing, and what it got without goes on until it's over.
#[test]
fn an_app_that_signs_no_more_or_only_now() {
    let world = world();
    let one = Signer::new(0);
    age(&world, 11 * MINUTE);
    has(&world, &[&one]);
    let (waiting, token) = (login(&world, &one), begin(&world, &one));
    publish(&world, APP);
    is_refused(&exchange_unsigned(&world, &waiting), OTHER_SIGNER);
    is_refused(&refresh_as(&world, APP, &token), OTHER_SIGNER);
    assert_eq!(grants(&world).len(), 0);

    let verifier = new_verifier();
    let answer = allow_as(&world, APP, &request_uri(&world, APP, "atproto", &verifier), "alice.pds.test", "alice-pass");
    let waiting = Login { client: APP.into(), code: code_in(&answer), verifier };
    has(&world, &[&one]);
    let token = exchange_unsigned(&world, &waiting).ok().at("refresh_token");
    refresh_as(&world, APP, &token).ok();
    assert_eq!(grants(&world)[0].1.signer, None);
}

/// That nobody answers where an app is, or where its keys are, is no reason to sign anybody out.
#[test]
fn metadata_that_are_gone_end_nothing() {
    let one = Signer::new(0);
    let no_app = format!("Unable to obtain client metadata for \"{APP}\". It has to be answered with 200, application/json, and a client_id that is this URL");
    let no_keys = format!("Unable to obtain jwks from \"{KEYS}\". It has to be answered with 200, application/json, and a list of keys");
    for (url, there, why) in [(APP, Err(Failure::Other), &no_app), (KEYS, Err(Failure::Other), &no_keys), (KEYS, Ok("{}".to_string()), &no_keys), (KEYS, Ok("<html>".to_string()), &no_keys)] {
        let world = world();
        age(&world, 11 * MINUTE);
        has_at(&world, &[&one]);
        let (waiting, token) = (login(&world, &one), begin(&world, &one));
        let before = (rows_of(&world, 0, ""), grants(&world));
        set_page(&world, url, there);
        age(&world, 0);
        push_with(&world, &one.sign()).is_refused(400, "invalid_client_metadata", why);
        exchange(&world, &waiting, &one.sign()).is_refused(400, "invalid_client_metadata", why);
        refresh(&world, &token, &one.sign()).is_refused(400, "invalid_client_metadata", why);
        assert!((rows_of(&world, 0, ""), grants(&world)) == before);
    }
}

/// The same for an app whose metadata are such by now that nobody could sign in with it, though its keys are the ones that it had. Whoever shows a space's host with them who they are gets nowhere else by that.
#[test]
fn metadata_with_only_keys_let_nobody_in() {
    let one = Signer::new(0);
    let why = format!("Invalid client metadata for \"{APP}\": token_endpoint_auth_signing_alg has to be ES256");
    for has_attested in [false, true] {
        let world = world();
        age(&world, 11 * MINUTE);
        has_at(&world, &[&one]);
        let (waiting, token) = (login(&world, &one), begin(&world, &one));
        let before = (rows_of(&world, 0, ""), grants(&world));
        set_page(&world, APP, Ok(papers(APP, Some(KEYS), &[]).replace(r#""token_endpoint_auth_signing_alg":"ES256","#, "")));
        age(&world, 0);
        if has_attested {
            let header = format!(r#"{{"alg":"ES256","typ":"atproto-client-attestation+jwt","kid":"{}"}}"#, one.name);
            let claims = format!(r#"{{"iss":"{APP}","sub":"{APP}","aud":"{}","jti":"a","exp":{}}}"#, attestations::HOST, now_ms() / 1000 + 60);
            assert_eq!(attestations::show(&world, &one.key.sign_under(&header, &claims)).ok().text(), APP);
        }
        for signed in [one.sign(), one.sign()] {
            push_with(&world, &signed).is_refused(400, "invalid_client_metadata", &why);
        }
        push(&world, &body(APP)).is_refused(400, "invalid_client_metadata", &why);
        exchange(&world, &waiting, &one.sign()).is_refused(400, "invalid_client_metadata", &why);
        refresh(&world, &token, &one.sign()).is_refused(400, "invalid_client_metadata", &why);
        // The page needs a request that was pushed, and one of another app doesn't do.
        pushes::publish(&world, "https://other.zz/client.json");
        let of_another = push(&world, &body("https://other.zz/client.json")).at("request_uri");
        for uri in ["", "https://app.zz/request", &of_another] {
            assert_eq!(page(&world, APP, uri).status, 400);
            assert_eq!(allow_as(&world, APP, uri, "alice.pds.test", "alice-pass").status, 400);
        }
        assert!((rows_of(&world, 0, ""), grants(&world)) == before);
    }
}

/// What counts as an answer from where the keys are. We want a 200, as for metadata, and take the type that RFC 7517 has for such a list.
#[test]
fn answers_from_where_the_keys_are() {
    let (mut good, mut others) = (0, Vec::new());
    for row in rows(&vectors(), "answers") {
        let name = row[0].text().unwrap();
        let world = world();
        set_page(&world, APP, Ok(papers(APP, Some(KEYS), &[])));
        if row[1] != Json::Null {
            let Some(Json::Number(status)) = row[1].get("status") else { panic!() };
            let mut net = world.net.lock().unwrap();
            net.pages.insert(KEYS.into(), Ok((status.as_str().parse().unwrap(), text(&row[1], "body").to_string())));
            // http gives the type without what follows it.
            let kind = row[1].get("type").and_then(Json::text).unwrap_or("").split(';').next().unwrap().to_string();
            net.mimes.insert(KEYS.into(), kind);
        }
        let answer = push_with(&world, &Signer::new(0).sign());
        match (row[2].get("ok").is_some(), answer.status) {
            (true, 201) => good += 1,
            (false, 400) => assert_eq!(answer.at("error"), "invalid_client_metadata", "{name}"),
            (_, status) => others.push(format!("{name}: {status}")),
        }
    }
    assert_eq!((good, others), (3, vec!["201: 400".to_string(), "jwk-set+json: 201".to_string()]));
}

/// A stranger's app may say that its keys are where another app has them. What it hears when they can't be had is remembered for both.
#[test]
fn a_failure_names_no_other_app() {
    const EVIL: &str = "https://evil.zz/client.json";
    let (world, one) = (world(), Signer::new(0));
    set_page(&world, APP, Ok(papers(APP, Some(KEYS), &[])));
    set_page(&world, EVIL, Ok(papers(EVIL, Some(KEYS), &[])));
    let whys = [EVIL, APP].map(|app| {
        let answer = push(&world, &(body(app) + "&" + &form(&signature(&one.assertion(app, "x", HERE)))));
        assert_eq!((answer.status, answer.at("error").as_str()), (400, "invalid_client_metadata"));
        answer.at("error_description")
    });
    assert!(whys[0] == whys[1] && whys[0].contains(KEYS) && !whys[0].contains("evil"), "{whys:?}");
    assert_eq!(asked(&world), 2);
}

/// The URL of the keys is a stranger's word like that of the app, and could be a method of the AppView's (`accounts::strangers::an_app_at_the_appview`).
#[test]
fn keys_at_the_appview() {
    const METHOD: &str = "https://view.zz/xrpc/app.bsky.feed.getTimeline";
    const BELOW: &str = "https://view.zz/.well-known/jwks.json";
    let one = Signer::new(0);
    for (is_on, at, is_asked) in [(false, METHOD, true), (true, METHOD, false), (true, BELOW, true)] {
        let world = World::with(|config| {
            services(config);
            (config.has_oauth, config.lookups_accounts_only) = (true, is_on);
        });
        set_page(&world, APP, Ok(papers(APP, Some(at), &[])));
        set_page(&world, at, Ok(list(&[&one])));
        // The second time it is known, whether it was asked for or not.
        for _ in 0..2 {
            let answer = push_with(&world, &one.sign());
            if is_asked {
                answer.ok_as(201);
            } else {
                let why = format!("Unable to obtain jwks from \"{at}\". It has to be answered with 200, application/json, and a list of keys");
                answer.is_refused(400, "invalid_client_metadata", &why);
            }
        }
        let questions = [format!("GET {APP}"), format!("GET {at}")];
        assert_eq!(pushes::asked(&world), questions[..1 + is_asked as usize], "{at}");
    }
}

/// Nor could it be the directory's or a relay's (`pushes::an_app_at_the_directory_or_a_relay`).
#[test]
fn keys_at_the_directory_or_a_relay() {
    let one = Signer::new(0);
    for at in ["https://plc.zz/did:plc:aaaaaaaaaaaaaaaaaaaaaaaa", "https://relay.zz/xrpc/com.atproto.sync.listRepos"] {
        for is_on in [false, true] {
            let world = World::with(|config| {
                (config.plc_url, config.crawlers) = ("https://plc.zz".into(), vec!["https://relay.zz".into()]);
                (config.has_oauth, config.lookups_accounts_only) = (true, is_on);
            });
            set_page(&world, APP, Ok(papers(APP, Some(at), &[])));
            set_page(&world, at, Ok(list(&[&one])));
            let answer = push_with(&world, &one.sign());
            if is_on {
                let why = format!("Unable to obtain jwks from \"{at}\". It has to be answered with 200, application/json, and a list of keys");
                answer.is_refused(400, "invalid_client_metadata", &why);
            } else {
                answer.ok_as(201);
            }
            let questions = [format!("GET {APP}"), format!("GET {at}")];
            assert_eq!(pushes::asked(&world), questions[..2 - is_on as usize], "{at}");
        }
    }
}

/// An app may sign with a new key at once. For that the keys are asked for again before their time, but not more than once a minute: anybody can
/// send what nobody has signed.
#[test]
fn a_new_key_is_looked_for() {
    for (has, each) in [(has as fn(&World, &[&Signer]), 1), (has_at, 2)] {
        let world = world();
        let (one, two) = (Signer::new(0), Signer::new(1));
        // What is less than a minute old is believed.
        age(&world, 30_000);
        has(&world, &[&one]);
        push_with(&world, &one.sign()).ok_as(201);
        assert_eq!(asked(&world), each);
        has(&world, &[&one, &two]);
        is_unsigned(&push_with(&world, &two.sign()), NO_KEY);
        assert_eq!(asked(&world), each);

        let world = super::pages::world();
        age(&world, 61_000);
        has(&world, &[&one]);
        push_with(&world, &one.sign()).ok_as(201);
        has(&world, &[&one, &two]);
        // For whoever has another reason to be refused nobody goes and asks.
        is_unsigned(&push_with(&world, &two.assertion(APP, "x", "https://other.test")), "unexpected \"aud\" claim value");
        assert_eq!(asked(&world), each);
        age(&world, 0);
        push_with(&world, &two.sign()).ok_as(201);
        assert_eq!(asked(&world), each + 1);
        let nobodys = || Signer { name: "three", ..Signer::new(0) }.sign();
        is_unsigned(&push_with(&world, &nobodys()), NO_KEY);
        assert_eq!(asked(&world), each + 1);

        // Nobody answers when a stranger makes us ask. The app goes on with what we knew.
        let world = super::pages::world();
        age(&world, 61_000);
        has(&world, &[&one]);
        push_with(&world, &one.sign()).ok_as(201);
        set_page(&world, if each == 1 { APP } else { KEYS }, Err(Failure::Other));
        is_unsigned(&push_with(&world, &nobodys()), NO_KEY);
        assert_eq!(asked(&world), each + 1);
        push_with(&world, &one.sign()).ok_as(201);
        assert_eq!(asked(&world), each + 1);
    }
}

/// As the reference: a quarter of a year after its last use, and two years after its beginning.
#[test]
fn how_long_a_signed_grant_lasts() {
    const QUARTER: u64 = 2191 * HOUR + 30 * MINUTE;
    const TWO_YEARS: u64 = 8 * QUARTER;
    let world = world();
    let (one, number) = (Signer::new(0), number_of(&world, "alice"));
    has(&world, &[&one]);
    let set = |token: &str, begun: u64, used: u64| {
        let (key, mut grant) = grants(&world).into_iter().find(|(key, _)| key[4..] == token[12..28]).unwrap();
        (grant.created, grant.refreshed) = (now_ms() - begun, now_ms() - used);
        put(&world, number, vec![(key.into_bytes(), Some(grant.write()))]);
    };
    let aged = |begun: u64, used: u64| {
        let token = begin(&world, &one);
        set(&token, begun, used);
        refresh(&world, &token, &one.sign())
    };
    for (begun, used) in [(QUARTER - MINUTE, QUARTER - MINUTE), (TWO_YEARS - 2 * HOUR, DAY), (TWO_YEARS - 2 * HOUR, QUARTER - MINUTE)] {
        assert_eq!(aged(begun, used).ok().at("expires_in"), "3600");
    }
    for (begun, used) in [(QUARTER, QUARTER), (QUARTER + DAY, QUARTER), (TWO_YEARS, 0), (TWO_YEARS + DAY, DAY)] {
        is_refused(&aged(begun, used), OLD_TOKEN);
    }
    let last: u64 = aged(TWO_YEARS - 10 * MINUTE, DAY).ok().at("expires_in").parse().unwrap();
    assert!((590..=600).contains(&last), "{last}");
    // Each use begins the quarter anew.
    let mut token = begin(&world, &one);
    for quarters in 1..8 {
        set(&token, quarters * (QUARTER - DAY), QUARTER - DAY);
        token = refresh(&world, &token, &one.sign()).ok().at("refresh_token");
    }
}

/// `prompt=none`: is anybody signed in already? Only an app that signs may ask that, and nobody ever is.
#[test]
fn a_question_without_a_person() {
    let world = world();
    let one = Signer::new(0);
    has(&world, &[&one]);
    let pushed = push(&world, &(body(APP) + "&prompt=none&" + &form(&signature(&one.sign()))));
    pushed.ok_as(201);
    let place = sent_to(&page(&world, APP, &pushed.at("request_uri")));
    assert_eq!(place, "https://app.zz/cb?iss=https%3A%2F%2Fpds.test&state=s%20t%26u&error=login_required&error_description=Nobody%20is%20signed%20in%20here");
}

/// It is one server for all of the app's people, and nobody else can ask in its name.
#[test]
fn how_often_an_app_that_signs_may_ask() {
    let world = World::with(|config| (config.has_oauth, config.has_rate_limits) = (true, true));
    let one = Signer::new(0);
    has(&world, &[&one]);
    for number in 0..60 {
        assert_eq!(push_with(&world, &one.sign()).status, 201, "{number}");
    }
}

/// Whoever has a token and its key may give it back. That does the app no good, if they stole them.
#[test]
fn an_app_gives_back_without_signing() {
    let world = world();
    let one = Signer::new(0);
    has(&world, &[&one]);
    let token = begin(&world, &one);
    let give = |key: &proofs::Client| send_as(&world, REVOKE, key, &[("client_id", APP), ("token", &token)]).ok();
    give(&proofs::Client::new(1));
    assert_eq!(grants(&world).len(), 1);
    give(&proofs::Client::new(0));
    assert_eq!(grants(&world).len(), 0);
}

/// Somebody here may be using it for as long as the grant can go on, which each refresh makes longer. That is written once a week.
#[test]
fn how_long_an_app_that_signs_is_known() {
    const QUARTER: u64 = 2191 * HOUR + 30 * MINUTE;
    let world = world();
    let one = Signer::new(0);
    has(&world, &[&one]);
    let name = |world: &World| rows_of(world, 0, "o/a/").remove(0).0.into_bytes();
    let until = || InUse::read(&rows_of(&world, 0, "o/a/")[0].1).unwrap().until;
    let earliest = now_ms();
    let token = begin(&world, &one);
    let first = until();
    assert!((earliest..=now_ms()).contains(&(first - QUARTER - 7 * DAY)));
    let token = refresh(&world, &token, &one.sign()).ok().at("refresh_token");
    assert_eq!(until(), first);
    let soon = now_ms() + QUARTER - 1000;
    put(&world, 0, vec![(name(&world), Some(InUse { until: soon }.write()))]);
    refresh(&world, &token, &one.sign()).ok();
    assert!((earliest..=now_ms()).contains(&(until() - QUARTER - 7 * DAY)));
    // One that doesn't sign writes it when it begins, for as long as it may last, and not when it refreshes.
    publish(&world, pushes::APP);
    let verifier = new_verifier();
    let answer = allow_as(&world, pushes::APP, &request_uri(&world, pushes::APP, "atproto", &verifier), "alice.pds.test", "alice-pass");
    let waiting = Login { client: pushes::APP.into(), code: code_in(&answer), verifier };
    let mut token = exchange_unsigned(&world, &waiting).ok().at("refresh_token");
    let rows = rows_of(&world, 0, "o/a/");
    assert_eq!(rows.len(), 2);
    for _ in 0..2 {
        token = refresh_as(&world, pushes::APP, &token).ok().at("refresh_token");
    }
    assert!(rows_of(&world, 0, "o/a/") == rows);
}

/// Apps may have their keys anywhere, so a stranger's apps can name one host that has nothing to do with them. It is asked a hundred times in five
/// minutes, whoever wants it, but for an app that somebody here may be using.
#[test]
fn whose_host_is_asked_for_keys() {
    const THERE: &str = "https://keys.zz/jwks.json";
    let one = Signer::new(0);
    let fill = |world: &World, of: &str| {
        for number in 0..100 {
            let app = format!("https://{number}.evil.zz/client.json");
            set_page(world, &app, Ok(papers(&app, Some(&format!("https://{of}/{number}.json")), &[])));
            let sent = body(&app) + "&" + &form(&signature(&one.assertion(&app, "x", HERE)));
            assert_ne!(push_from(world, &sent, &format!("2001:db8:1:{:x}::1", number / 10)).status, 201);
        }
        // With those of the app itself
        assert_eq!(world.net.lock().unwrap().asked.iter().filter(|url| url.starts_with(&format!("GET https://{of}/"))).count(), 100);
    };
    let limited = || World::with(|config| (config.has_oauth, config.has_rate_limits) = (true, true));
    let ask_from = |world: &World, ip: &str| push_from(world, &(body(APP) + "&" + &form(&signature(&one.sign()))), ip).status;

    // An app that we know, with its keys at a host that isn't its own.
    let world = limited();
    set_page(&world, APP, Ok(papers(APP, Some(THERE), &[])));
    set_page(&world, THERE, Ok(list(&[&one])));
    age(&world, 11 * MINUTE);
    assert_eq!(ask_from(&world, "203.0.113.1"), 201);
    fill(&world, "keys.zz");
    assert_eq!(ask_from(&world, "203.0.113.2"), 429);
    let used = |until: u64| vec![(b"o/a/".iter().copied().chain(encoding::hex_encode(&hash::sha256(APP.as_bytes())[..16]).into_bytes()).collect(), Some(InUse { until }.write()))];
    put(&world, 0, used(now_ms() + DAY));
    // The row has to be read from the disk. The job is the one that asks before that and after it.
    world.server.store.standin_cold(0);
    assert_eq!(ask_from(&world, "203.0.113.2"), 201);

    // One that has them at its own.
    let world = limited();
    has_at(&world, &[&one]);
    age(&world, 11 * MINUTE);
    assert_eq!(ask_from(&world, "203.0.113.1"), 201);
    fill(&world, "app.zz");
    assert_eq!(ask_from(&world, "203.0.113.2"), 201);
}

/// Somebody with an account here lets in apps with large documents. Asked for in turn, those push what another app needs out of memory, and whoever names that one has us ask again. That uses up
/// its own bound, and it goes on with what all apps share. The log names whoever let in so many.
#[test]
fn large_documents_of_others_keep_no_app_out() {
    // Without that Bob would have to come from more than one address to sign in so often.
    let world = World::with(|config| (config.has_oauth, config.has_rate_limits) = (true, false));
    account(&world, "alice");
    let other = account(&world, "bob");
    let one = Signer::new(0);
    has_at(&world, &[&one]);
    let token = begin(&world, &one);
    let nonce = pushes::nonce(&world);
    world.server.refusals.add(Why::Disk);

    let scopes: Vec<String> = (0..7500).map(|nth| format!("a:{nth}")).collect();
    let apps: Vec<String> = (0..33).map(|number| format!("https://big{number}.zz/x.json")).collect();
    for (number, app) in apps.iter().enumerate() {
        set_page(&world, app, Ok(pushes::papers(app).replace("transition:generic", &scopes.join(" "))));
        let verifier = new_verifier();
        let challenge = challenge(&verifier);
        let asks = [("client_id", app.as_str()), ("response_type", "code"), ("code_challenge", &challenge), ("code_challenge_method", "S256"), ("scope", "atproto"), ("redirect_uri", "https://app.zz/cb")];
        let pushed = pushes::push_with(&world, &form(&asks), &format!("2001:db8:1:{number:x}::1"), &nonce);
        pushed.ok_as(201);
        let answer = allow_as(&world, app, &pushed.at("request_uri"), "bob.pds.test", "bob-pass");
        exchange_unsigned(&world, &Login { client: app.clone(), code: code_in(&answer), verifier }).ok();
    }
    let line = || world.server.refusals.line(std::time::Instant::now(), true).unwrap();
    assert_eq!(line(), format!("these accounts have let in apps 10 times within a day: {other}"));

    let before = asked(&world);
    for number in 0..264 {
        let network = number / 20;
        assert_eq!(pushes::push_with(&world, &body(&apps[number % 33]), &format!("2001:db8:2:{network:x}::1"), &nonce).status, 201, "{number}");
        if number % 24 == 23 {
            let sent = body(APP) + "&" + &form(&signature(&one.sign()));
            assert_eq!(pushes::push_with(&world, &sent, &format!("2001:db8:3:{number:x}::1"), &nonce).status, 201, "{number}");
        }
    }
    // Its document and its keys, each time.
    assert_eq!(asked(&world) - before, 22);
    refresh(&world, &token, &one.sign()).ok();
    let said = line();
    assert!(said.starts_with("apps that people here use have used up their own bound ") && said.ends_with(&format!(": {APP}")), "{said}");
}
