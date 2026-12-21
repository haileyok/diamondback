//! `/oauth/token` and `/oauth/revoke`: what an app gets for a code and for a refresh token, and all that ends it. The passwords are hashed by
//! `quick_hash`.

use super::pages::{ANSWERED, account, aged, allow_as, answered, code_in, says, session, sign_in, world};
use super::proofs::Client;
use super::pushes::{self, APP, LOCAL, body, form, nonce, proof, publish, push, push_from};
use crate::accounts::steps::{Act, change, put, row, rows, walk};
use crate::requests::{Sent, Site};
use crate::world::{Ask, Reply, World, dig, now_ms};
use encoding::{base64url_decode, base64url_encode, hex_encode};
use hash::{hmac_sha256, sha256};
use json::Json;
use oauth::ANSWERED_WITHIN;
use server::{Allowed, Grant, InUse, OAUTH, Spent, Step};
use std::sync::atomic::{AtomicU32, Ordering};
use store::{Batch, Reads};

pub const TOKEN: &str = "/oauth/token";
pub const REVOKE: &str = "/oauth/revoke";
const SECRET: &[u8] = b"a secret of the tests";
const MINUTE: u64 = 60 * 1000;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;
const FORM: (&str, &str) = ("Content-Type", "application/x-www-form-urlencoded");
const OTHER_APP: &str = "Token was not issued to this client";
const OTHER_KEY: &str = "DPoP proof does not match the expected JKT";
pub const OLD_CODE: &str = "Invalid code";
pub const OLD_TOKEN: &str = "Invalid refresh token";

/// What an app has while it waits for its tokens. All of ours have the first client's key.
#[derive(Clone)]
pub struct Login {
    pub client: String,
    pub code: String,
    pub verifier: String,
}

pub fn challenge(verifier: &str) -> String {
    base64url_encode(&sha256(verifier.as_bytes()))
}

/// One that nobody has used, of the least length that there may be.
pub fn new_verifier() -> String {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    format!("a-verifier._~{:030}", COUNT.fetch_add(1, Ordering::Relaxed))
}

/// What an app has got for its request.
pub fn request_uri(world: &World, client: &str, scope: &str, verifier: &str) -> String {
    let pushed = push(world, &wishes(client, scope, verifier));
    assert_eq!(pushed.status, 201, "{}", pushed.text());
    pushed.at("request_uri")
}

fn wishes(client: &str, scope: &str, verifier: &str) -> String {
    form(&[
        ("client_id", client),
        ("response_type", "code"),
        ("code_challenge", &challenge(verifier)),
        ("code_challenge_method", "S256"),
        ("scope", scope),
        ("redirect_uri", if client.starts_with("https") { "https://app.zz/cb" } else { "http://127.0.0.1:4000/" }),
    ])
}

pub fn login_with(world: &World, client: &str, name: &str, scope: &str, verifier: &str) -> Login {
    let answer = allow_as(world, client, &request_uri(world, client, scope, verifier), &format!("{name}.pds.test"), &format!("{name}-pass"));
    Login { client: client.into(), code: code_in(&answer), verifier: verifier.into() }
}

/// Alice has allowed the app.
fn login(world: &World) -> Login {
    login_with(world, APP, "alice", "atproto", &new_verifier())
}

fn redirect(login: &Login) -> &'static str {
    if login.client.starts_with("https") { "https://app.zz/cb" } else { "http://127.0.0.1:4000/" }
}

pub fn ask(path: &str, fields: &[(&str, &str)], proof: &str) -> Ask {
    let mut ask = Ask::post(path, &form(fields));
    ask.headers = vec![(FORM.0.into(), FORM.1.into()), ("DPoP".into(), proof.into())];
    ask
}

pub fn right_proof(world: &World, path: &str, key: &Client) -> String {
    proof(key, &format!("https://pds.test{path}"), Some(&nonce(world)))
}

/// An app of somebody's own at one address, with a nonce from before.
pub struct Caller<'a> {
    pub world: &'a World,
    pub ip: String,
    pub nonce: &'a str,
}

impl Caller<'_> {
    /// All of it, from the app's request to what somebody gets who says yes with this password, and what the app needs for its tokens then.
    pub fn lets_in(&self, identifier: &str, password: &str, code: &str) -> (Reply, Option<Login>) {
        let verifier = new_verifier();
        let pushed = pushes::push_with(self.world, &wishes(APP, "atproto", &verifier), &self.ip, self.nonce);
        assert_eq!(pushed.status, 201, "{}", pushed.text());
        let reply = answered(self.world, &self.ip, &pushed.at("request_uri"), identifier, password, code);
        let login = (reply.status == 303).then(|| Login { client: APP.into(), code: code_in(&reply), verifier });
        (reply, login)
    }

    fn sends(&self, path: &str, fields: &[(&str, &str)]) -> Reply {
        let mut ask = ask(path, fields, &proof(&Client::new(0), &format!("https://pds.test{path}"), Some(self.nonce)));
        ask.ip = self.ip.clone();
        let route = if path == TOKEN { &OAUTH[3] } else { &OAUTH[4] };
        self.world.finish(&mut ask.job_of(route), Reads::Cached)
    }

    pub fn begins(&self, login: &Login) -> Reply {
        self.sends(TOKEN, &fields(login))
    }

    pub fn renews(&self, token: &str) -> Reply {
        self.sends(TOKEN, &[("grant_type", "refresh_token"), ("client_id", APP), ("refresh_token", token)])
    }

    pub fn gives_back(&self, token: &str) -> Reply {
        self.sends(REVOKE, &[("client_id", APP), ("token", token)])
    }
}

/// Sends these with a right proof by this key.
pub fn send_as(world: &World, path: &str, key: &Client, fields: &[(&str, &str)]) -> Reply {
    let route = if path == TOKEN { &OAUTH[3] } else { &OAUTH[4] };
    world.finish(&mut ask(path, fields, &right_proof(world, path, key)).job_of(route), Reads::Cached)
}

fn send(world: &World, path: &str, fields: &[(&str, &str)]) -> Reply {
    send_as(world, path, &Client::new(0), fields)
}

pub fn fields(login: &Login) -> [(&str, &str); 5] {
    [
        ("grant_type", "authorization_code"),
        ("client_id", &login.client),
        ("code", &login.code),
        ("redirect_uri", redirect(login)),
        ("code_verifier", &login.verifier),
    ]
}

pub fn exchange(world: &World, login: &Login) -> Reply {
    send(world, TOKEN, &fields(login))
}

/// A session that an app has.
#[track_caller]
fn begin(world: &World) -> Reply {
    exchange(world, &login(world)).ok()
}

pub fn refresh(world: &World, token: &str) -> Reply {
    refresh_as(world, APP, token)
}

pub fn refresh_as(world: &World, client: &str, token: &str) -> Reply {
    send(world, TOKEN, &[("grant_type", "refresh_token"), ("client_id", client), ("refresh_token", token)])
}

pub fn revoke(world: &World, token: &str) -> Reply {
    revoke_as(world, APP, token)
}

pub fn revoke_as(world: &World, client: &str, token: &str) -> Reply {
    send(world, REVOKE, &[("client_id", client), ("token", token)])
}

#[track_caller]
pub fn is_refused(reply: &Reply, why: &str) {
    reply.is_refused(400, "invalid_grant", why);
}

pub fn did_of(world: &World, name: &str) -> String {
    session(world, &sign_in(&format!("{name}.pds.test"), &format!("{name}-pass"), "")).at("did")
}

pub fn number_of(world: &World, name: &str) -> u32 {
    world.server.store.account(&did_of(world, name)).unwrap()
}

/// What Alice has allowed, as the rows say.
pub fn grants(world: &World) -> Vec<(String, Grant)> {
    rows(world, number_of(world, "alice"), "o/g/").into_iter().map(|(key, value)| (key, Grant::read(&value).expect("another row"))).collect()
}

/// The claims of a token that we sign with this name.
#[track_caller]
fn claims(token: &str, name: &str) -> Json {
    let (signed, mac) = token.rsplit_once('.').unwrap();
    let ours = hmac_sha256(&hmac_sha256(SECRET, name.as_bytes()), signed.as_bytes());
    assert_eq!(base64url_decode(mac).unwrap(), ours);
    let (header, claims) = signed.split_once('.').unwrap();
    assert_eq!(base64url_decode(header).unwrap(), br#"{"typ":"at+jwt","alg":"HS256"}"#);
    json::parse(&base64url_decode(claims).unwrap(), &cbor::Limits::RECORD).ok().unwrap()
}

fn half_mac(name: &str, bytes: &[u8]) -> String {
    hex_encode(&hmac_sha256(&hmac_sha256(SECRET, name.as_bytes()), bytes)[..16])
}

/// All that an app gets when nothing is wrong, and all that is written for it.
#[test]
fn an_app_gets_its_tokens() {
    let world = world();
    let (did, number) = (did_of(&world, "alice"), number_of(&world, "alice"));
    let login = login_with(&world, APP, "alice", "atproto transition:generic", &new_verifier());
    let events = world.events().len();
    let earliest = now_ms();
    let answer = exchange(&world, &login);
    assert_eq!(answer.status, 200, "{}", answer.text());
    for (name, value) in [("content-type", "application/json"), ("cache-control", "no-store"), ("pragma", "no-cache")] {
        assert_eq!(answer.headers.get(name), Some(value));
    }
    assert!(answer.headers.get("dpop-nonce").is_some());
    let Json::Object(members) = answer.json() else { panic!("no object") };
    let names: Vec<&str> = members.iter().map(|member| member.0.as_str()).collect();
    assert_eq!(names, ["access_token", "token_type", "refresh_token", "scope", "expires_in", "sub"]);
    let said = |name: &str| answer.at(name);
    assert_eq!((said("token_type"), said("scope"), said("expires_in"), said("sub")), ("DPoP".into(), "atproto transition:generic".into(), "3600".into(), did.clone()));

    let all = grants(&world);
    let (key, grant) = &all[0];
    assert!((earliest..=now_ms()).contains(&grant.created));
    let expected = Grant {
        did: did.clone(),
        client: APP.into(),
        key: Client::new(0).thumbprint,
        signer: None,
        scope: "atproto transition:generic".into(),
        asked: None,
        created: grant.created,
        refreshed: grant.created,
        count: 0,
        part: grant.part,
        ends: grant.created + HOUR,
        epoch: 0,
    };
    let id = key.strip_prefix("o/g/").unwrap();
    assert_eq!((all.len(), id.len(), grant), (1, 16, &expected));

    // The claims are those of the reference, in the same form.
    let claims = claims(&said("access_token"), "oauth access");
    let Json::Object(members) = &claims else { panic!("no object") };
    assert_eq!(members.len(), 8);
    let claim = |name: &str| match dig(&claims, name) {
        Some(Json::Text(text) | Json::Number(text)) => text,
        _ => panic!("no {name}"),
    };
    assert_eq!(claim("jti"), format!("tok-{id}{}", hex_encode(&grant.part)));
    assert_eq!((claim("iss"), claim("aud"), claim("sub")), ("https://pds.test".into(), "did:web:pds.test".into(), did.clone()));
    assert_eq!((claim("iat"), claim("exp")), ((grant.created / 1000).to_string(), (grant.created / 1000 + 3600).to_string()));
    assert_eq!((claim("client_id"), claim("cnf/jkt")), (APP.into(), Client::new(0).thumbprint));
    // The refresh token says where its row is and how often it was refreshed, and the rest takes our key.
    let bytes = [&number.to_be_bytes()[..], &encoding::hex_decode(id).unwrap(), &[0; 4]].concat();
    assert_eq!(said("refresh_token"), format!("ref-{}{}", hex_encode(&bytes), half_mac("oauth refresh", &bytes)));

    // The request's row says what came of it, the challenge can't be used again, and the app is known here. The account has one row more.
    let request = &login.code[4..36];
    let others: Vec<(String, Vec<u8>)> = rows(&world, 0, "o/");
    let names: Vec<&str> = others.iter().map(|other| other.0.as_str()).collect();
    let app = format!("o/a/{}", hex_encode(&sha256(APP.as_bytes())[..16]));
    assert_eq!(names, [app.as_str(), &format!("o/c/{}", challenge(&login.verifier)), &format!("o/q/{request}")]);
    let spent = Spent { did, challenge: challenge(&login.verifier), grant: encoding::hex_decode(id).unwrap().try_into().unwrap() };
    let until = InUse { until: grant.created + 14 * DAY };
    assert_eq!((InUse::read(&others[0].1), others[1].1.len(), Spent::read(&others[2].1)), (Some(until), 0, Some(spent)));
    assert_eq!(world.events().len(), events);
    // Nobody who reads the rows has a token.
    let refresh = said("refresh_token");
    for (_, value) in rows(&world, 0, "o/").into_iter().chain(rows(&world, number, "o/")) {
        assert!(!String::from_utf8_lossy(&value).contains(&refresh[36..]));
    }
}

/// An app that doesn't ask for refresh tokens gets none, and has an hour.
#[test]
fn an_app_without_refresh_tokens() {
    let world = world();
    let papers = pushes::papers(APP).replace(r#","refresh_token"]"#, "]");
    assert!(!papers.contains("refresh_token"));
    world.net.lock().unwrap().pages.insert(APP.into(), Ok((200, papers)));
    let answer = begin(&world);
    assert!(!answer.has("refresh_token") && answer.has("access_token"));
}

/// Programs on this computer have no document, so there is nothing to be known of them.
#[test]
fn a_program_on_this_computer() {
    let world = world();
    let login = login_with(&world, LOCAL, "alice", "atproto", &new_verifier());
    exchange(&world, &login).ok();
    assert_eq!(rows(&world, 0, "o/a/").len(), 0);
    assert_eq!(grants(&world)[0].1.client, LOCAL);
}

// ---- Codes

#[test]
fn a_code_works_once() {
    let world = world();
    let login = login(&world);
    let first = exchange(&world, &login).ok();
    is_refused(&exchange(&world, &login), OLD_CODE);
    assert_eq!(grants(&world), []);
    is_refused(&refresh(&world, &first.at("refresh_token")), OLD_TOKEN);
    is_refused(&exchange(&world, &login), OLD_CODE);
}

/// The first half of a code is in the address of our page. Who knows that and has everything else right still has no code, before it is used and after.
#[test]
fn each_byte_of_a_codes_mac_counts() {
    let world = world();
    account(&world, "bob");
    let login = login(&world);
    let (known, mac) = login.code.split_at(36);
    let request = encoding::hex_decode(&known[4..]).unwrap();
    let mac = encoding::hex_decode(mac).unwrap();
    let mut others = vec![
        "0".repeat(32),
        half_mac("oauth code", &request),
        half_mac("oauth code", &[&request[..], did_of(&world, "bob").as_bytes()].concat()),
        half_mac("oauth refresh", &[&request[..], did_of(&world, "alice").as_bytes()].concat()),
    ];
    for at in 0..mac.len() {
        let mut other = mac.clone();
        other[at] ^= 1;
        others.push(hex_encode(&other));
    }
    let try_all = || {
        for other in &others {
            is_refused(&exchange(&world, &Login { code: format!("{known}{other}"), ..login.clone() }), OLD_CODE);
        }
    };
    try_all();
    assert_eq!(grants(&world), []);
    // None of that costs the app its code, nor what it gets for it.
    let first = exchange(&world, &login).ok();
    try_all();
    refresh(&world, &first.at("refresh_token")).ok();
}

/// Whoever comes second has seen a code that they shouldn't have, or the first one did. So the tokens end, whoever it is who comes, but no others.
#[test]
fn a_replayed_code_ends_its_grant() {
    let world = world();
    account(&world, "bob");
    let others = [begin(&world), exchange(&world, &login_with(&world, APP, "bob", "atproto", &new_verifier())).ok()];
    let login = login(&world);
    exchange(&world, &login).ok();
    assert_eq!(grants(&world).len(), 2);
    let mut fields = fields(&login);
    (fields[1].1, fields[4].1) = ("https://evil.zz/client.json", "another-verifier-that-has-its-forty-three-letters");
    is_refused(&send_as(&world, TOKEN, &Client::new(1), &fields), OLD_CODE);
    assert_eq!(grants(&world).len(), 1);
    for other in &others {
        refresh(&world, &other.at("refresh_token")).ok();
    }
}

/// The code for a request is always the same one, and the page takes answers for half an hour. So what a used code leaves has to be there for longer
/// than that, and nobody's "Allow" may write over it. Or the code would be good again.
#[test]
fn a_used_code_never_comes_back() {
    let world = world();
    account(&world, "bob");
    let verifier = new_verifier();
    for is_used in [true, false] {
        // The last minute in which it can be answered.
        let uri = aged(&request_uri(&world, APP, "atproto", if is_used { &verifier } else { "another" }), APP, ANSWERED_WITHIN - MINUTE);
        let allow = |name: &str| allow_as(&world, APP, &uri, &format!("{name}.pds.test"), &format!("{name}-pass"));
        let login = Login { client: APP.into(), code: code_in(&allow("alice")), verifier: verifier.clone() };
        if is_used {
            exchange(&world, &login).ok();
        } else {
            // Its five minutes are over, and nobody came for it.
            let key = format!("o/q/{}", &login.code[4..36]).into_bytes();
            let mut allowed = Allowed::read(&row(&world, 0, &key).unwrap()).unwrap();
            allowed.at -= 5 * MINUTE;
            put(&world, 0, vec![(key, Some(allowed.write()))]);
        }
        let left = rows(&world, 0, "o/q/");
        for later in [0, MINUTE, 6 * MINUTE, 30 * MINUTE, 35 * MINUTE] {
            server::sweep_apps(&world.server, now_ms() + later);
            for name in ["alice", "bob", "alice"] {
                says(&allow(name), 400, ANSWERED);
            }
            assert_eq!(rows(&world, 0, "o/q/"), left);
        }
        // Six minutes after the page took its last answer, or a day, it still ends what it got.
        assert_eq!(grants(&world).len(), is_used as usize);
        is_refused(&exchange(&world, &login), OLD_CODE);
        assert_eq!(grants(&world), []);
    }
}

/// Two with one code at the same moment: one is the first, and the other one the second.
#[test]
fn two_exchanges_at_once() {
    let world = world();
    let login = login(&world);
    let mut job = ask(TOKEN, &fields(&login), &right_proof(&world, TOKEN, &Client::new(0))).job_of(&OAUTH[3]);
    let server = world.server.clone();
    world.server.store.standin_meanwhile(Box::new(move || {
        assert!(matches!(job.run(&server, Reads::Wait), Step::Commit(_, response) if response.status == 200));
    }));
    is_refused(&exchange(&world, &login), OLD_CODE);
    assert_eq!(grants(&world), []);
}

/// What a code is good for is in its row, so that has to be there still when the tokens are written, whatever became of the challenge.
#[test]
fn a_code_that_goes_at_the_same_moment() {
    let world = world();
    let login = login(&world);
    let (server, key) = (world.server.clone(), format!("o/q/{}", &login.code[4..36]).into_bytes());
    world.server.store.standin_meanwhile(Box::new(move || {
        let batch = store::Batch { expect: Vec::new(), accounts: Vec::new(), commits: Vec::new(), meta: vec![(0, key, None)], deletions: Vec::new(), events: Vec::new() };
        assert!(server.store.submit(batch).is_ok());
    }));
    is_refused(&exchange(&world, &login), OLD_CODE);
    assert_eq!(grants(&world), []);
}

/// A code with these fields more is refused for this reason, and is as good as before for whoever has them right.
#[track_caller]
fn needs(world: &World, login: &Login, name: &str, wrong: &str, key: &Client, why: &str) {
    let mut fields = fields(login);
    fields.iter_mut().find(|field| field.0 == name).unwrap().1 = wrong;
    is_refused(&send_as(world, TOKEN, key, &fields), why);
    assert_eq!(grants(world), []);
}

#[test]
fn a_code_needs_its_verifier() {
    let world = world();
    let login = login(&world);
    let other = new_verifier();
    for wrong in [other.as_str(), &challenge(&login.verifier), &login.verifier.to_uppercase(), &format!("{}0", login.verifier)] {
        needs(&world, &login, "code_verifier", wrong, &Client::new(0), "Invalid code_verifier");
    }
    exchange(&world, &login).ok();
}

#[test]
fn a_code_needs_its_key() {
    let world = world();
    let login = login(&world);
    needs(&world, &login, "code", &login.code, &Client::new(1), OTHER_KEY);
    exchange(&world, &login).ok();
}

#[test]
fn a_code_needs_its_client() {
    let world = world();
    let login = login(&world);
    // These say of themselves that they have the same place for their codes.
    publish(&world, "https://app.zz/other.json");
    for other in ["https://app.zz/other.json", LOCAL, "https://app.zz/client.json/"] {
        needs(&world, &login, "client_id", other, &Client::new(0), OTHER_APP);
    }
    exchange(&world, &login).ok();
}

#[test]
fn a_code_needs_its_redirect() {
    let world = world();
    let login = login(&world);
    for other in ["https://app.zz/cb2", "https://app.zz/cb/", "https://app.zz/cb?", "https://evil.zz/cb"] {
        needs(&world, &login, "redirect_uri", other, &Client::new(0), "The redirect_uri parameter must match the one used in the authorization request");
    }
    exchange(&world, &login).ok();
    // Any port will do for a program on this computer, but only the one that it asked with.
    let login = login_with(&world, LOCAL, "alice", "atproto", &new_verifier());
    let mut fields = fields(&login);
    fields[3].1 = "http://127.0.0.1:4001/";
    is_refused(&send(&world, TOKEN, &fields), "The redirect_uri parameter must match the one used in the authorization request");
}

/// Five minutes, and as long as neither a takedown nor a new password comes in between. The row of the request has all of that.
#[test]
fn how_long_a_code_lasts() {
    let world = world();
    let did = did_of(&world, "alice");
    let with = |change: &dyn Fn(&mut Allowed)| {
        let login = login(&world);
        let key = format!("o/q/{}", &login.code[4..36]).into_bytes();
        let mut allowed = Allowed::read(&row(&world, 0, &key).unwrap()).unwrap();
        change(&mut allowed);
        put(&world, 0, vec![(key, Some(allowed.write()))]);
        exchange(&world, &login)
    };
    with(&|allowed| allowed.at = now_ms() - 5 * MINUTE + 5000).ok();
    is_refused(&with(&|allowed| allowed.at = now_ms() - 5 * MINUTE), OLD_CODE);
    let login = login(&world);
    change(&world, &did, |account| account.epoch += 1);
    is_refused(&exchange(&world, &login), OLD_CODE);
    // The account is gone.
    is_refused(&with(&|allowed| allowed.did = "did:plc:nobody".into()), OLD_CODE);
    // Or it is another one now, with the same DID, which begins with the same epoch.
    let number = number_of(&world, "alice");
    let again = |account: u32| with(&move |allowed| (allowed.account, allowed.epoch) = (account, 1));
    is_refused(&again(number + 1), OLD_CODE);
    again(number).ok();
    for code in [format!("cod-{}", "0".repeat(64)), format!("cod-{}", "g".repeat(64)), format!("ref-{}", &login.code[4..]), login.code.replace("cod-", "xxxx")] {
        is_refused(&exchange(&world, &Login { code, ..login.clone() }), OLD_CODE);
    }
}

/// The account's row changes between the look at it and the batch.
#[test]
fn a_takedown_at_the_same_moment() {
    for is_refresh in [false, true] {
        let world = world();
        let did = did_of(&world, "alice");
        let (login, first) = (login(&world), begin(&world));
        let number = number_of(&world, "alice");
        let mut account = server::Account::read(&row(&world, number, b"a/").unwrap()).unwrap();
        (account.epoch, account.takedown) = (1, Some("x".into()));
        let store = world.server.clone();
        world.server.store.standin_meanwhile(Box::new(move || {
            let meta = vec![(number, b"a/".to_vec(), Some(account.write()))];
            let batch = store::Batch { expect: Vec::new(), accounts: Vec::new(), commits: Vec::new(), meta, deletions: Vec::new(), events: Vec::new() };
            assert!(store.store.submit(batch).is_ok());
        }));
        if is_refresh {
            is_refused(&refresh(&world, &first.at("refresh_token")), OLD_TOKEN);
        } else {
            is_refused(&exchange(&world, &login), OLD_CODE);
        }
        assert_eq!(server::Account::read(&row(&world, world.server.store.account(&did).unwrap(), b"a/").unwrap()).unwrap().epoch, 1);
    }
}

/// The profile wants a new one for each session. An app that has always the same gets nowhere the second time.
#[test]
fn a_challenge_counts_once() {
    let world = world();
    let verifier = new_verifier();
    let [first, second] = [0, 1].map(|_| login_with(&world, APP, "alice", "atproto", &verifier));
    exchange(&world, &first).ok();
    is_refused(&exchange(&world, &second), "Code challenge already used");
    assert_eq!(grants(&world).len(), 1);
}

/// Nor do both get through if they come at once.
#[test]
fn one_challenge_twice_at_once() {
    let world = world();
    let verifier = new_verifier();
    let [first, second] = [0, 1].map(|_| login_with(&world, APP, "alice", "atproto", &verifier));
    let mut job = ask(TOKEN, &fields(&first), &right_proof(&world, TOKEN, &Client::new(0))).job_of(&OAUTH[3]);
    let server = world.server.clone();
    world.server.store.standin_meanwhile(Box::new(move || assert!(matches!(job.run(&server, Reads::Wait), Step::Commit(..)))));
    is_refused(&exchange(&world, &second), "Code challenge already used");
    assert_eq!(grants(&world).len(), 1);
}

// ---- Refresh tokens

#[test]
fn an_app_refreshes() {
    let world = world();
    let first = begin(&world);
    // It began half an hour ago, or a time that the refresh should leave alone might be the refresh's own.
    let (key, mut begun) = grants(&world).remove(0);
    (begun.created, begun.refreshed) = (begun.created - 30 * MINUTE, begun.refreshed - 30 * MINUTE);
    put(&world, number_of(&world, "alice"), vec![(key.into_bytes(), Some(begun.write()))]);
    let before = grants(&world);
    let earliest = now_ms();
    let second = refresh(&world, &first.at("refresh_token")).ok();
    let after = grants(&world);
    let (old, new) = (&before[0].1, &after[0].1);
    assert_eq!((after.len(), &after[0].0), (1, &before[0].0));
    assert!((earliest..=now_ms()).contains(&new.refreshed) && new.part != old.part);
    assert_eq!(new, &Grant { refreshed: new.refreshed, count: 1, part: new.part, ends: new.refreshed + HOUR, ..old.clone() });
    for (name, value) in [("scope", "atproto"), ("token_type", "DPoP"), ("expires_in", "3600")] {
        assert_eq!(second.at(name), value);
    }
    assert_eq!(second.at("sub"), first.at("sub"));
    let part = |reply: &Reply| crate::accounts::steps::text(&claims(&reply.at("access_token"), "oauth access"), "jti")[20..].to_string();
    assert_eq!((part(&first), part(&second)), (hex_encode(&old.part), hex_encode(&new.part)));
    // And again with the new one.
    let third = refresh(&world, &second.at("refresh_token")).ok();
    assert_eq!(grants(&world)[0].1.count, 2);
    let tokens = [&first, &second, &third].map(|reply| reply.at("refresh_token"));
    assert!(tokens[0] != tokens[1] && tokens[1] != tokens[2]);
}

/// Whoever has an old one stole it, or somebody stole it from them. Nobody can tell which, so it ends for both.
#[test]
fn an_old_refresh_token_ends_its_grant() {
    let world = world();
    let other = begin(&world);
    let first = begin(&world);
    let second = refresh(&world, &first.at("refresh_token")).ok();
    is_refused(&refresh(&world, &first.at("refresh_token")), "Refresh token replayed");
    is_refused(&refresh(&world, &second.at("refresh_token")), OLD_TOKEN);
    is_refused(&refresh(&world, &first.at("refresh_token")), OLD_TOKEN);
    assert_eq!(grants(&world).len(), 1);
    refresh(&world, &other.at("refresh_token")).ok();
}

/// Another batch with this row comes before the next one.
pub fn written_meanwhile(world: &World, owner: u32, key: Vec<u8>, value: Option<Vec<u8>>) {
    let server = world.server.clone();
    world.server.store.standin_meanwhile(Box::new(move || {
        let batch = Batch { expect: Vec::new(), accounts: Vec::new(), commits: Vec::new(), meta: vec![(owner, key, value)], deletions: Vec::new(), events: Vec::new() };
        assert!(server.store.submit(batch).is_ok());
    }));
}

/// The app comes with its code between the next look at the rows and what is written then.
pub fn exchange_meanwhile(world: &World, login: &Login) {
    let mut job = ask(TOKEN, &fields(login), &right_proof(world, TOKEN, &Client::new(0))).job_of(&OAUTH[3]);
    let server = world.server.clone();
    world.server.store.standin_meanwhile(Box::new(move || assert!(matches!(job.run(&server, Reads::Wait), Step::Commit(..)))));
}

#[test]
fn two_refreshes_at_once() {
    let world = world();
    let first = begin(&world);
    let token = first.at("refresh_token");
    let fields = [("grant_type", "refresh_token"), ("client_id", APP), ("refresh_token", token.as_str())];
    let mut job = ask(TOKEN, &fields, &right_proof(&world, TOKEN, &Client::new(0))).job_of(&OAUTH[3]);
    let server = world.server.clone();
    world.server.store.standin_meanwhile(Box::new(move || assert!(matches!(job.run(&server, Reads::Wait), Step::Commit(..)))));
    is_refused(&refresh(&world, &token), "Refresh token replayed");
    assert_eq!(grants(&world), []);
}

#[test]
fn a_refresh_with_another_key_ends_the_grant() {
    let world = world();
    let first = begin(&world);
    let token = first.at("refresh_token");
    let fields = [("grant_type", "refresh_token"), ("client_id", APP), ("refresh_token", token.as_str())];
    is_refused(&send_as(&world, TOKEN, &Client::new(1), &fields), OTHER_KEY);
    assert_eq!(grants(&world), []);
    is_refused(&refresh(&world, &token), OLD_TOKEN);
}

#[test]
fn a_refresh_by_another_app_ends_the_grant() {
    let world = world();
    let token = begin(&world).at("refresh_token");
    is_refused(&send(&world, TOKEN, &[("grant_type", "refresh_token"), ("client_id", LOCAL), ("refresh_token", token.as_str())]), OTHER_APP);
    assert_eq!(grants(&world), []);
}

/// Each time a row is written, so there is an end to it, and by the account: whoever has one may come from any number of addresses. No app uses up
/// what the others need, and it isn't the end of the session for the one that is over it.
#[test]
fn how_often_an_app_may_refresh() {
    let world = World::with(|config| (config.has_oauth, config.has_rate_limits) = (true, true));
    publish(&world, APP);
    account(&world, "alice");
    let first: Vec<Reply> = (0..5).map(|_| begin(&world)).collect();
    // All that it may, and then the end of it.
    let use_up = |app: &Reply, count: usize| {
        let mut last = refresh(&world, &app.at("refresh_token")).ok();
        for _ in 1..count {
            last = refresh(&world, &last.at("refresh_token")).ok();
        }
        let before = grants(&world);
        let answer = refresh(&world, &last.at("refresh_token"));
        assert_eq!((answer.status, answer.text().as_str()), (429, r#"{"error":"invalid_request","error_description":"Rate Limit Exceeded"}"#));
        assert_eq!(grants(&world), before);
        last
    };
    let last = use_up(&first[0], 100);
    // All apps together have three times as many.
    use_up(&first[1], 100);
    refresh(&world, &first[3].at("refresh_token")).ok();
    let third = use_up(&first[2], 99);
    assert_eq!(refresh(&world, &first[4].at("refresh_token")).status, 429);
    // The next one that she lets in gets its tokens all the same,
    let next = begin(&world);
    // and what ends one is no refresh. Or whoever has used up all could go on with a stolen token.
    let count = grants(&world).len();
    is_refused(&refresh(&world, &first[0].at("refresh_token")), "Refresh token replayed");
    is_refused(&send_as(&world, TOKEN, &Client::new(1), &[("grant_type", "refresh_token"), ("client_id", APP), ("refresh_token", &third.at("refresh_token"))]), OTHER_KEY);
    assert_eq!(revoke(&world, &first[1].at("refresh_token")).text(), "{}");
    assert_eq!(grants(&world).len(), count - 3);
    is_refused(&refresh(&world, &last.at("refresh_token")), OLD_TOKEN);
    assert_eq!(refresh(&world, &next.at("refresh_token")).status, 429);
    // Bob's have their own.
    account(&world, "bob");
    refresh(&world, &exchange(&world, &login_with(&world, APP, "bob", "atproto", &new_verifier())).ok().at("refresh_token")).ok();
}

/// Whoever has no points left for writing still has their apps.
#[test]
fn an_app_has_points_of_its_own() {
    let world = World::with(|config| (config.has_oauth, config.has_rate_limits) = (true, true));
    publish(&world, APP);
    account(&world, "alice");
    let number = number_of(&world, "alice");
    let session = walk(&world, &sign_in("alice.pds.test", "alice-pass", ""), |_, _| Act::Go).reply.ok();
    let writes = vec![r#"{"$type":"com.atproto.repo.applyWrites#create","collection":"a.b.c","value":{}}"#; 800].join(",");
    let body = format!(r#"{{"repo":"{}","writes":[{writes}]}}"#, session.at("did"));
    let write = Ask::post("com.atproto.repo.applyWrites", &body).bearer(&session.at("accessJwt"));
    while world.ask(&write).status != 429 {}
    assert_eq!(world.server.store.account(&session.at("did")), Some(number));
    let app = refresh(&world, &begin(&world).at("refresh_token")).ok();
    assert_eq!((grants(&world).len(), revoke(&world, &app.at("refresh_token")).status, grants(&world).len()), (1, 200, 0));
}

/// Two weeks for an app that can't sign, however often it refreshes, and its last access token ends with them.
#[test]
fn how_long_a_grant_lasts() {
    let world = world();
    let number = number_of(&world, "alice");
    let aged = |age: u64| {
        let token = begin(&world).at("refresh_token");
        let (key, mut grant) = grants(&world).into_iter().find(|(key, _)| key[4..] == token[12..28]).unwrap();
        grant.created -= age;
        put(&world, number, vec![(key.into_bytes(), Some(grant.write()))]);
        refresh(&world, &token)
    };
    assert_eq!(aged(14 * DAY - 2 * HOUR).ok().at("expires_in"), "3600");
    let last = aged(14 * DAY - 10 * MINUTE).ok();
    let left: u64 = last.at("expires_in").parse().unwrap();
    assert!((590..=600).contains(&left), "{left}");
    is_refused(&aged(14 * DAY), OLD_TOKEN);
    is_refused(&aged(100 * DAY), OLD_TOKEN);
}

/// Everything that isn't one of ours.
#[test]
fn refresh_tokens_that_are_not() {
    let world = world();
    let first = begin(&world);
    let token = first.at("refresh_token");
    let session = session(&world, &sign_in("alice.pds.test", "alice-pass", ""));
    let bytes = encoding::hex_decode(&token[4..36]).unwrap();
    // Whoever has seen one knows where the next one's row is, but its MAC takes our key, and that isn't the one of codes.
    let mut next = bytes.clone();
    next[15] = 1;
    let of = |bytes: &[u8], mac: String| format!("ref-{}{mac}", hex_encode(bytes));
    let nobodys = [&[0, 0, 0xff, 0xff][..], &bytes[4..]].concat();
    let gone = [&bytes[..4], &[7; 8], &[0; 4]].concat();
    for wrong in [
        of(&next, token[36..].to_string()),
        of(&bytes, half_mac("oauth code", &bytes)),
        of(&bytes, half_mac("oauth request", &bytes)),
        // These are by the right key. But no account has this number, and no grant of Alice's this name.
        of(&nobodys, half_mac("oauth refresh", &nobodys)),
        of(&gone, half_mac("oauth refresh", &gone)),
        token.replace("ref-", "cod-"),
        "x".repeat(68),
    ] {
        is_refused(&refresh(&world, &wrong), OLD_TOKEN);
    }
    // Each byte of its MAC counts.
    let mac = encoding::hex_decode(&token[36..]).unwrap();
    for at in 0..16 {
        let mut mac = mac.clone();
        mac[at] ^= 1;
        is_refused(&refresh(&world, &of(&bytes, hex_encode(&mac))), OLD_TOKEN);
    }
    let length = "Invalid refresh token: String must contain exactly 68 character(s) at refresh_token";
    for wrong in [first.at("access_token"), session.at("refreshJwt"), "ref-nope".into(), format!("{token}0")] {
        is_refused(&refresh(&world, &wrong), length);
    }
    assert_eq!(grants(&world).len(), 1);
    // And the other way round: none of ours opens a session.
    for ours in [first.at("access_token"), token] {
        for method in [Ask::get("com.atproto.server.getSession", ""), Ask::poke("com.atproto.server.refreshSession")] {
            let answer = walk(&world, &method.bearer(&ours), |_, _| Act::Go).reply;
            assert!(answer.status == 400 || answer.status == 401, "{}", answer.text());
        }
    }
}

// ---- The end

#[test]
fn a_takedown_ends_grants() {
    let world = world();
    let did = did_of(&world, "alice");
    let (first, waiting) = (begin(&world), login(&world));
    let order = |applied: bool| {
        let body = format!(r#"{{"subject":{{"$type":"com.atproto.admin.defs#repoRef","did":"{did}"}},"takedown":{{"applied":{applied}}}}}"#);
        walk(&world, &Ask::post("com.atproto.admin.updateSubjectStatus", &body).admin(), |_, _| Act::Go).reply.ok();
    };
    order(true);
    // Nor does it come back with the account.
    for is_down in [true, false] {
        is_refused(&refresh(&world, &first.at("refresh_token")), OLD_TOKEN);
        is_refused(&exchange(&world, &waiting), OLD_CODE);
        if is_down {
            order(false);
        }
    }
}

#[test]
fn a_new_password_ends_grants() {
    let world = world();
    let (first, waiting) = (begin(&world), login(&world));
    walk(&world, &Ask::post("com.atproto.server.requestPasswordReset", r#"{"email":"alice@example.com"}"#), |_, _| Act::Go).reply.ok();
    let code = crate::accounts::mails::mailed(&world, "password reset");
    let body = format!(r#"{{"token":"{code}","password":"alice-next"}}"#);
    walk(&world, &Ask::post("com.atproto.server.resetPassword", &body), |_, _| Act::Go).reply.ok();
    is_refused(&refresh(&world, &first.at("refresh_token")), OLD_TOKEN);
    is_refused(&exchange(&world, &waiting), OLD_CODE);
}

/// What the operator does to an account ends what its apps have wherever it ends the sessions, and nowhere else.
#[test]
fn what_the_operator_ends() {
    for (method, more, ends) in [
        ("updateAccountPassword", r#""did":"{did}","password":"from-the-operator""#, true),
        ("deleteAccount", r#""did":"{did}""#, true),
        ("updateAccountEmail", r#""account":"{did}","email":"other@example.com""#, false),
        ("disableAccountInvites", r#""account":"{did}""#, false),
    ] {
        let world = world();
        let did = did_of(&world, "alice");
        let (first, waiting) = (begin(&world), login(&world));
        let body = format!("{{{}}}", more.replace("{did}", &did));
        walk(&world, &Ask::post(&format!("com.atproto.admin.{method}"), &body).admin(), |_, _| Act::Go).reply.ok();
        let (next, exchanged) = (refresh(&world, &first.at("refresh_token")), exchange(&world, &waiting));
        if ends {
            is_refused(&next, OLD_TOKEN);
            is_refused(&exchanged, OLD_CODE);
        } else {
            next.ok();
            exchanged.ok();
        }
    }
}

/// With either token, also one that was replaced: an app that signs out has what it has.
#[test]
fn an_app_gives_them_back() {
    let world = world();
    for (name, is_old) in [("refresh_token", false), ("access_token", false), ("refresh_token", true), ("access_token", true)] {
        let first = begin(&world);
        let other = begin(&world);
        let last = if is_old { refresh(&world, &first.at("refresh_token")).ok() } else { first };
        let given = if is_old { grants(&world).len() } else { 2 };
        assert_eq!(given, 2);
        let answer = revoke(&world, &last.at(name));
        assert_eq!((answer.status, answer.text().as_str(), answer.headers.get("cache-control")), (200, "{}", Some("no-store")));
        is_refused(&refresh(&world, &last.at("refresh_token")), OLD_TOKEN);
        // The other one goes on, until it is given back too.
        let other = refresh(&world, &other.at("refresh_token")).ok();
        assert_eq!(revoke(&world, &other.at("access_token")).text(), "{}");
        assert_eq!(grants(&world), []);
    }
}

/// An access token that is over, or that another one has replaced, still says which grant it was of.
#[test]
fn old_tokens_can_be_given_back() {
    let world = world();
    let first = begin(&world);
    refresh(&world, &first.at("refresh_token")).ok();
    revoke(&world, &first.at("access_token"));
    assert_eq!(grants(&world), []);
    let first = begin(&world);
    refresh(&world, &first.at("refresh_token")).ok();
    revoke(&world, &first.at("refresh_token"));
    assert_eq!(grants(&world), []);
}

/// The answer is always the same, so that nobody learns from it what a token is good for.
#[test]
fn nobody_else_ends_them() {
    let world = world();
    let first = begin(&world);
    let session = session(&world, &sign_in("alice.pds.test", "alice-pass", ""));
    let (refresh, access) = (first.at("refresh_token"), first.at("access_token"));
    for token in [&refresh, &access] {
        let fields = [("client_id", APP), ("token", token.as_str())];
        assert_eq!(send_as(&world, REVOKE, &Client::new(1), &fields).text(), "{}");
        assert_eq!(send(&world, REVOKE, &[("client_id", LOCAL), ("token", token)]).text(), "{}");
    }
    let changed = format!("{}{}", &access[..access.len() - 1], if access.ends_with('A') { "E" } else { "A" });
    for token in ["nope", &changed, &refresh[..67], &session.at("accessJwt"), &"x".repeat(60_000)] {
        let answer = revoke(&world, token);
        assert_eq!((answer.status, answer.text().as_str()), (200, "{}"));
    }
    assert_eq!(grants(&world).len(), 1);
    send(&world, REVOKE, &[("client_id", APP)]).is_refused(400, "invalid_request", "Invalid request payload: Required at body.token");
    send(&world, REVOKE, &[("token", refresh.as_str())]).is_refused(400, "invalid_client", "Client credentials missing: client_id is required");
    // To say 200 without a proof would leave an app in the belief that it is signed out.
    let mut ask = ask(REVOKE, &[("client_id", APP), ("token", refresh.as_str())], "");
    ask.headers.pop();
    world.finish(&mut ask.job_of(&OAUTH[4]), Reads::Cached).is_refused(401, "invalid_dpop_proof", "DPoP proof required");
    assert_eq!(grants(&world).len(), 1);
}

// ---- Requests

/// An app's first proof has no nonce. It mustn't pay for that with its code, nor with its refresh token.
#[test]
fn a_proof_comes_first() {
    let world = world();
    let login = login(&world);
    let url = "https://pds.test/oauth/token";
    let key = Client::new(0);
    let send = |fields: &[(&str, &str)], proof: &str| world.finish(&mut ask(TOKEN, fields, proof).job_of(&OAUTH[3]), Reads::Cached);
    let without = |fields: &[(&str, &str)]| {
        send(fields, &proof(&key, url, None)).is_refused(400, "use_dpop_nonce", "Authorization server requires nonce in DPoP proof");
        let answer = send(fields, &right_proof(&world, "/oauth/par", &key));
        assert_eq!((answer.status, answer.at("error").as_str()), (401, "invalid_dpop_proof"));
        assert!(answer.headers.get("www-authenticate").is_some());
        let mut bare = ask(TOKEN, fields, "");
        bare.headers.pop();
        world.finish(&mut bare.job_of(&OAUTH[3]), Reads::Cached).is_refused(401, "invalid_dpop_proof", "DPoP proof required");
    };
    without(&fields(&login));
    // The same proof a second time is no second use of the code, as when a network sends a request twice.
    let once = right_proof(&world, TOKEN, &key);
    let answer = send(&fields(&login), &once).ok();
    send(&fields(&login), &once).is_refused(401, "invalid_dpop_proof", "DPoP proof replayed");
    let token = answer.at("refresh_token");
    let again = [("grant_type", "refresh_token"), ("client_id", APP), ("refresh_token", token.as_str())];
    without(&again);
    send(&again, &right_proof(&world, TOKEN, &key)).ok();
}

/// In the reference's words. An app may take `invalid_grant` for the end of its session, so nothing else has that name.
#[test]
fn what_the_endpoint_refuses() {
    let world = world();
    let kinds = "Invalid request payload: Invalid discriminator value. Expected 'authorization_code' | 'refresh_token' | 'password' | 'client_credentials' at body.grant_type";
    let verifier = "Invalid request payload: code_verifier has 43 to 128 letters, digits and -._~";
    let code = "x".repeat(68);
    let long = "x".repeat(129);
    let with = |verifier: &'static str| [("grant_type", "authorization_code"), ("code", "CODE"), ("redirect_uri", "https://app.zz/cb"), ("code_verifier", verifier)];
    let cases: Vec<(Vec<(&str, &str)>, &str)> = vec![
        (vec![], kinds),
        (vec![("grant_type", "")], kinds),
        (vec![("grant_type", "Refresh_token")], kinds),
        (vec![("grant_type", "password")], "Invalid request payload: Required at body.username; Required at body.password"),
        (vec![("grant_type", "password"), ("username", "a"), ("password", "b")], "Grant type \"password\" is not supported by the server"),
        (vec![("grant_type", "client_credentials")], "Grant type \"client_credentials\" is not supported by the server"),
        (vec![("grant_type", "authorization_code")], "Invalid request payload: Required at body.code; Required at body.redirect_uri"),
        (vec![("grant_type", "refresh_token")], "Invalid request payload: Required at body.refresh_token"),
        (vec![("grant_type", "refresh_token"), ("refresh_token", "ref-nope")], "Invalid refresh token: String must contain exactly 68 character(s) at refresh_token"),
        (vec![("grant_type", "authorization_code"), ("code", "cod-nope"), ("redirect_uri", "x")], "Invalid code: String must contain exactly 68 character(s) at code"),
        (with("").to_vec(), "code_verifier is required"),
        (with("this-one-has-one-letter-less-than-it-should").to_vec(), OLD_CODE),
        (with("this-one-has-one-letter-less-than-it-shoul").to_vec(), verifier),
        (with("a verifier with spaces is none of those that there may be").to_vec(), verifier),
    ];
    for (mut fields, why) in cases {
        fields.push(("client_id", APP));
        for field in &mut fields {
            if field.1 == "CODE" {
                field.1 = &code;
            }
        }
        is_refused(&send(&world, TOKEN, &fields), why);
    }
    let mut fields = with("").to_vec();
    (fields[1].1, fields[3].1) = (&code, &long);
    fields.push(("client_id", APP));
    is_refused(&send(&world, TOKEN, &fields), verifier);
    fields[3].1 = &long[1..];
    is_refused(&send(&world, TOKEN, &fields), OLD_CODE);
    fields.pop();
    send(&world, TOKEN, &fields).is_refused(400, "invalid_client", "Client credentials missing: client_id is required");
}

/// What goes wrong here isn't the end of anything for the app.
#[test]
fn our_own_failures_end_nothing() {
    let world = world();
    let first = begin(&world);
    world.server.store.standin_full(true);
    let answer = refresh(&world, &first.at("refresh_token"));
    assert_eq!((answer.status, answer.at("error").as_str(), answer.headers.get("retry-after")), (503, "server_error", Some("1")));
    world.server.store.standin_full(false);
    refresh(&world, &first.at("refresh_token")).ok();
}

/// Through the whole program, with JSON as with a form.
#[test]
fn from_outside() {
    let world = world();
    let login = login(&world);
    let proofs = [TOKEN, REVOKE].map(|path| right_proof(&world, path, &Client::new(0)));
    let site = Site::of(world);
    let members: Vec<String> = fields(&login).iter().map(|(name, value)| format!("\"{name}\":\"{value}\"")).collect();
    let body = format!("{{{}}}", members.join(","));
    let post = |path: &str, kind: &str, body: &str, proof: &str| {
        site.answer(&Sent::post(path, body.as_bytes()).header("Content-Type", kind).header("DPoP", proof).header("Accept-Encoding", "gzip").header("Origin", "https://app.zz"))
    };
    let answer = post(TOKEN, "application/json", &body, &proofs[0]);
    assert_eq!(answer.status, 200, "{}", answer.text());
    for name in ["etag", "content-encoding"] {
        assert_eq!(answer.headers.get(name), None);
    }
    assert_eq!(answer.headers.get("access-control-allow-origin"), Some("*"));
    let answer = post(REVOKE, FORM.1, &form(&[("client_id", APP), ("token", &answer.at("access_token"))]), &proofs[1]);
    assert_eq!((answer.status, answer.text().as_str()), (200, "{}"));
}

// ---- Rows

/// 200 for an account. Those that have ended go first, and then the one that was used the longest time ago.
#[test]
fn how_many_grants_there_may_be() {
    let world = world();
    let number = number_of(&world, "alice");
    let first = begin(&world);
    let (_, grant) = grants(&world).remove(0);
    let fill = |count: u64, change: &dyn Fn(u64, &mut Grant)| {
        let row = |number: u64| {
            let mut grant = Grant { refreshed: grant.refreshed - 1000 - number, ..grant.clone() };
            change(number, &mut grant);
            (format!("o/g/{number:016x}").into_bytes(), Some(grant.write()))
        };
        put(&world, number, (0..count).map(row).collect());
    };
    fill(197, &|_, _| {});
    let has = |name: u64| row(&world, number, format!("o/g/{name:016x}").as_bytes()).is_some();
    begin(&world);
    begin(&world);
    assert!(grants(&world).len() == 200 && has(196));
    begin(&world);
    assert!(grants(&world).len() == 200 && !has(196) && has(195));
    // Three of them are over: by a new password, by their age, and by being unreadable.
    fill(1, &|_, grant| grant.epoch = 7);
    let old = Grant { created: grant.created - 14 * DAY, ..grant.clone() };
    put(&world, number, vec![(format!("o/g/{:016x}", 1).into_bytes(), Some(old.write())), (format!("o/g/{:016x}", 2).into_bytes(), Some(vec![0xa0]))]);
    begin(&world);
    assert!(grants(&world).len() == 198 && ![0, 1, 2].iter().any(|name| has(*name)) && has(195) && has(3));
    refresh(&world, &first.at("refresh_token")).ok();
}

/// A day after the last moment at which a code could still be used, it is forgotten that there was one.
#[test]
fn old_rows_are_swept() {
    let world = world();
    let used = login(&world);
    let first = exchange(&world, &used).ok();
    login(&world);
    assert_eq!((rows(&world, 0, "o/q/").len(), rows(&world, 0, "o/c/").len()), (2, 1));
    server::sweep_apps(&world.server, now_ms() + DAY + 34 * MINUTE);
    assert_eq!((rows(&world, 0, "o/q/").len(), rows(&world, 0, "o/c/").len()), (2, 1));
    // Those of 250 more, which are older, and one that nobody can read.
    let old = |number: u64| {
        let spent = Spent { did: "did:plc:x".into(), challenge: format!("c{number}"), grant: [0; 8] };
        [(format!("o/q/{:012x}{:020x}", number, 0).into_bytes(), Some(spent.write())), (format!("o/c/c{number}").into_bytes(), Some(Vec::new()))]
    };
    put(&world, 0, (0..250).flat_map(old).chain([(b"o/q/x".to_vec(), Some(Vec::new()))]).collect());
    server::sweep_apps(&world.server, now_ms());
    assert_eq!((rows(&world, 0, "o/q/").len(), rows(&world, 0, "o/c/").len()), (3, 1));
    let submits = world.server.store.standin_submits();
    server::sweep_apps(&world.server, now_ms());
    assert_eq!(world.server.store.standin_submits(), submits);
    server::sweep_apps(&world.server, now_ms() + DAY + 35 * MINUTE);
    let names: Vec<String> = rows(&world, 0, "o/").into_iter().map(|row| row.0).collect();
    assert!(names.len() == 1 && names[0].starts_with("o/a/"), "{names:?}");
    // The app goes on with what it has.
    refresh(&world, &first.at("refresh_token")).ok();
    is_refused(&exchange(&world, &used), OLD_CODE);
}

/// As long as somebody here may be using it, which each new permission makes longer. Then its row goes, so these don't pile up.
#[test]
fn how_long_an_app_is_known() {
    let world = world();
    begin(&world);
    let (name, until) = rows(&world, 0, "o/a/").into_iter().map(|(key, value)| (key.into_bytes(), InUse::read(&value).unwrap().until)).next().unwrap();
    let set = |until: u64| put(&world, 0, vec![(name.clone(), Some(InUse { until }.write()))]);
    set(5);
    begin(&world);
    assert!(InUse::read(&row(&world, 0, &name).unwrap()).unwrap().until >= until);
    // More than two pages of others, and one that nobody can read.
    let now = now_ms();
    let other = |number: u64| (format!("o/a/{number:032x}").into_bytes(), Some(InUse { until: if number % 3 == 0 { now + 1 } else { now } }.write()));
    put(&world, 0, (0..250).map(other).chain([(b"o/a/x".to_vec(), Some(Vec::new()))]).collect());
    server::sweep_apps(&world.server, now);
    let left = rows(&world, 0, "o/a/");
    assert_eq!(left.len(), 84 + 1);
    assert!(left.iter().all(|(_, value)| InUse::read(value).unwrap().until > now));
    let submits = world.server.store.standin_submits();
    server::sweep_apps(&world.server, now);
    assert_eq!(world.server.store.standin_submits(), submits);
    // Somebody allows it at the very moment when it is to go.
    set(now);
    let (server, key) = (world.server.clone(), name.clone());
    let row_of = move |until: u64| vec![(0, key.clone(), Some(InUse { until }.write()))];
    world.server.store.standin_meanwhile(Box::new(move || {
        let batch = store::Batch { expect: Vec::new(), accounts: Vec::new(), commits: Vec::new(), meta: row_of(now + DAY), deletions: Vec::new(), events: Vec::new() };
        assert!(server.store.submit(batch).is_ok());
    }));
    server::sweep_apps(&world.server, now);
    assert_eq!(InUse::read(&row(&world, 0, &name).unwrap()), Some(InUse { until: now + DAY }));
}

/// The metadata of others at its host may be asked for as often as there is room for, and after a restart we remember no app. One that somebody
/// here may be using gets through all the same, and no other one.
#[test]
fn an_app_that_is_used_here_is_known() {
    let first = world();
    begin(&first);
    let mut row = rows(&first, 0, "o/a/").remove(0);
    for is_known in [true, false] {
        if !is_known {
            row.1 = InUse { until: now_ms() }.write();
        }
        let world = World::with(|config| (config.has_oauth, config.has_rate_limits) = (true, true));
        publish(&world, APP);
        put(&world, 0, vec![(row.0.clone().into_bytes(), Some(row.1.clone()))]);
        for number in 0..100 {
            push_from(&world, &body(&format!("https://app.zz/{number}.json")), &format!("2001:db8:1:{:x}::1", number / 20));
        }
        assert_eq!(push_from(&world, &body("https://app.zz/new.json"), "203.0.113.1").status, 429);
        assert_eq!(push_from(&world, &body(APP), "203.0.113.1").status, if is_known { 201 } else { 429 });
    }
}
