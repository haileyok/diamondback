//! Records: writing and reading them. What is expected is what the reference does.

use crate::world::{Ask, Reply, World, dig, now_ms};
use cbor::{Cid, Codec, Value};
use curve::{Curve, PublicKey, SecretKey};
use json::Json;
use server::{Account, Blob, Step};
use store::{Batch, Reads};
use syntax::{Did, Tid};

const POST: &str = "app.bsky.feed.post";
pub const NOTE: &str = "com.example.note";
const LIKE: &str = "app.bsky.feed.like";
const FOLLOW: &str = "app.bsky.graph.follow";
const PROFILE: &str = "app.bsky.actor.profile";
/// A CID that nothing here has.
const UNKNOWN: &str = "bafyreidfayvfuwqa7qlnopdjiqrxzs6blmoeu4rujcjtnci5beludirz2a";

/// A server with an account, `alice`.
pub struct Home {
    pub world: World,
    pub did: String,
    pub token: String,
    pub number: u32,
}

impl Home {
    pub fn new() -> Home {
        Home::of(World::new())
    }

    pub fn of(world: World) -> Home {
        let made = world.account("alice");
        let (did, token) = (made.at("did"), made.at("accessJwt"));
        let number = world.server.store.account(&did).unwrap();
        Home { world, did, token, number }
    }

    /// `rest` is the body's members after `repo`.
    pub fn write(&self, method: &str, rest: &str) -> Reply {
        let body = format!(r#"{{"repo":"{}",{rest}}}"#, self.did);
        self.world.ask(&Ask::post(&format!("com.atproto.repo.{method}"), &body).bearer(&self.token))
    }

    pub fn create(&self, collection: &str, rkey: &str, record: &str) -> Reply {
        self.write("createRecord", &format!(r#""collection":"{collection}","rkey":"{rkey}","record":{record}"#))
    }

    pub fn put(&self, collection: &str, rkey: &str, record: &str, rest: &str) -> Reply {
        self.write("putRecord", &format!(r#""collection":"{collection}","rkey":"{rkey}","record":{record}{rest}"#))
    }

    pub fn delete(&self, collection: &str, rkey: &str, rest: &str) -> Reply {
        self.write("deleteRecord", &format!(r#""collection":"{collection}","rkey":"{rkey}"{rest}"#))
    }

    pub fn get(&self, collection: &str, rkey: &str) -> Reply {
        let query = format!("repo={}&collection={collection}&rkey={rkey}", self.did);
        self.world.ask(&Ask::get("com.atproto.repo.getRecord", &query))
    }

    pub fn uri(&self, key: &str) -> String {
        format!("at://{}/{key}", self.did)
    }

    pub fn view(&self) -> store::View {
        self.world.server.store.view(self.number, store::Reads::Wait).unwrap()
    }

    /// The head as text: commit and rev.
    pub fn head(&self) -> (String, String) {
        let head = self.view().head().unwrap();
        (head.commit.to_text(), head.rev.to_text())
    }

    /// An applyWrites with these writes. `rest` is what the body has after them.
    pub fn apply(&self, writes: &[String], rest: &str) -> Reply {
        self.write("applyWrites", &format!(r#""writes":[{}]{rest}"#, writes.join(",")))
    }

    pub fn list(&self, collection: &str, rest: &str) -> Reply {
        let query = format!("repo={}&collection={collection}{rest}", self.did);
        self.world.ask(&Ask::get("com.atproto.repo.listRecords", &query))
    }

    /// The rkeys that a page has, and its cursor.
    #[track_caller]
    pub fn page(&self, collection: &str, rest: &str) -> (Vec<String>, Option<String>) {
        let page = self.list(collection, rest).ok();
        let Some(Json::Array(records)) = dig(&page.json(), "records") else { panic!("no records") };
        let rkeys = (0..records.len()).map(|i| page.at(&format!("records/{i}/uri")).rsplit('/').next().unwrap().to_string());
        (rkeys.collect(), if page.has("cursor") { Some(page.at("cursor")) } else { None })
    }

    /// Writes rows as if some other part of the server had.
    pub fn set(&self, rows: Vec<(String, Option<Vec<u8>>)>) {
        let meta = rows.into_iter().map(|(key, value)| (self.number, key.into_bytes(), value)).collect();
        let batch = Batch { expect: vec![], accounts: vec![], commits: vec![], meta, deletions: vec![], events: vec![] };
        assert!(self.world.server.store.submit(batch).is_ok());
    }

    /// The keys of the rows that start so, with a space for each zero byte.
    pub fn rows(&self, start: &str) -> Vec<String> {
        let rows = self.view().scan_meta(start.as_bytes(), None, 1000).unwrap();
        rows.iter().map(|row| String::from_utf8(row.0.clone()).unwrap().replace('\0', " ")).collect()
    }

    /// A blob as uploadBlob leaves it, and how a record names it.
    pub fn upload(&self, bytes: &[u8]) -> (String, String) {
        let cid = Cid::of(Codec::Raw, bytes);
        let row = Blob { mime: "image/png".into(), size: bytes.len() as u64, is_temporary: true, by: None, created: 1, takedown: None, is_gone: false };
        self.set(vec![(format!("f/{}", cid.to_text()), Some(row.write()))]);
        assert!(self.world.server.files.keep(self.number, &cid, "x", bytes).is_ok());
        (cid.to_text(), blob(&cid.to_text(), "image/png", bytes.len()))
    }

    pub fn blob(&self, cid: &str) -> Option<Blob> {
        self.view().meta(format!("f/{cid}").as_bytes()).unwrap().map(|row| Blob::read(&row).unwrap())
    }

    pub fn has_file(&self, cid: &str) -> bool {
        self.world.server.files.open(self.number, &Cid::from_text(cid).unwrap()).is_ok()
    }

    /// Changes the account's row.
    pub fn change(&self, change: impl FnOnce(&mut Account)) {
        let mut account = Account::read(&self.view().meta(b"a/").unwrap().unwrap()).unwrap();
        change(&mut account);
        self.set(vec![("a/".into(), Some(account.write()))]);
    }

    /// The operations of each #commit after the first `skip` events, as `create a/b`.
    pub fn commits(&self, skip: usize) -> Vec<Vec<String>> {
        let mut found = Vec::new();
        for (kind, body) in self.world.events().into_iter().skip(skip) {
            assert_eq!(kind, "#commit");
            let Some(Value::Array(ops)) = body.get("ops") else { panic!("no ops") };
            found.push(ops.iter().map(|op| format!("{} {}", text(op, "action"), text(op, "path"))).collect());
        }
        found
    }
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    match value.get(key) {
        Some(Value::Text(text)) => text,
        _ => panic!("no {key}"),
    }
}

fn post(words: &str) -> String {
    format!(r#"{{"$type":"{POST}","text":"{words}","createdAt":"2026-01-01T00:00:00.000Z"}}"#)
}

pub fn note(rest: &str) -> String {
    format!(r#"{{"$type":"{NOTE}"{rest}}}"#)
}

fn blob(cid: &str, mime: &str, size: usize) -> String {
    format!(r#"{{"$type":"blob","ref":{{"$link":"{cid}"}},"mimeType":"{mime}","size":{size}}}"#)
}

fn like(uri: &str) -> String {
    format!(r#"{{"$type":"{LIKE}","subject":{{"uri":"{uri}","cid":"{UNKNOWN}"}},"createdAt":"2026-01-01T00:00:00Z"}}"#)
}

fn follow(did: &str) -> String {
    format!(r#"{{"$type":"{FOLLOW}","subject":"{did}","createdAt":"2026-01-01T00:00:00Z"}}"#)
}

pub fn create(collection: &str, rkey: &str, value: &str) -> String {
    let kind = "com.atproto.repo.applyWrites#create";
    format!(r#"{{"$type":"{kind}","collection":"{collection}","rkey":"{rkey}","value":{value}}}"#)
}

pub fn update(collection: &str, rkey: &str, value: &str) -> String {
    create(collection, rkey, value).replace("#create", "#update")
}

pub fn delete(collection: &str, rkey: &str) -> String {
    format!(r#"{{"$type":"com.atproto.repo.applyWrites#delete","collection":"{collection}","rkey":"{rkey}"}}"#)
}

/// How many events a new account has.
const SIGNUP: usize = 4;

/// 256 levels of arrays and objects below a record are the most that the reference takes (MAX_CBOR_NESTED_LEVELS), wherever in the body the record is.
#[test]
fn a_record_may_be_256_levels_deep() {
    let home = Home::new();
    // The record is a level of its own, and so is each array in it.
    let record = |levels: usize| format!(r#"{{"$type":"{NOTE}","deep":{}{}}}"#, "[".repeat(levels), "]".repeat(levels));
    let write = |rkey: &str, levels| format!(r#""writes":[{{"$type":"com.atproto.repo.applyWrites#create","collection":"{NOTE}","rkey":"{rkey}","value":{}}}]"#, record(levels));
    home.create(NOTE, "a", &record(256)).ok();
    home.put(NOTE, "b", &record(256), "").ok();
    home.write("applyWrites", &write("c", 256)).ok();
    for rkey in ["a", "b", "c"] {
        assert!(home.get(NOTE, rkey).ok().text().contains(&format!(r#""deep":{}{}"#, "[".repeat(256), "]".repeat(256))));
    }
    for levels in [257, 258, 4000] {
        for answer in [home.create(NOTE, "d", &record(levels)), home.put(NOTE, "d", &record(levels), ""), home.write("applyWrites", &write("d", levels))] {
            answer.is(400, "InvalidRequest", "Input is too deeply nested");
        }
    }
}

#[test]
fn a_record_is_created_read_changed_and_deleted() {
    let home = Home::new();
    let before = home.head();
    let made = home.create(POST, "3kaaaaaaaaa2b", &post("one")).ok();
    assert_eq!(made.at("uri"), home.uri("app.bsky.feed.post/3kaaaaaaaaa2b"));
    // {"text", "$type", "createdAt"}, the shortest key first
    let mut block = b"\xa3\x64text\x63one\x65$type\x72app.bsky.feed.post\x69createdAt\x78\x18".to_vec();
    block.extend_from_slice(b"2026-01-01T00:00:00.000Z");
    assert_eq!(made.at("cid"), Cid::of(Codec::DagCbor, &block).to_text());
    assert_eq!(made.at("validationStatus"), "valid");
    assert_eq!((made.at("commit/cid"), made.at("commit/rev")), home.head());
    assert!(before.1 < made.at("commit/rev"));

    let got = home.get(POST, "3kaaaaaaaaa2b").ok();
    assert_eq!(got.at("uri"), made.at("uri"));
    assert_eq!(got.at("cid"), made.at("cid"));
    assert_eq!(got.at("value/text"), "one");

    let changed = home.put(POST, "3kaaaaaaaaa2b", &post("two"), "").ok();
    assert_ne!(changed.at("cid"), made.at("cid"));
    assert_eq!(home.get(POST, "3kaaaaaaaaa2b").at("value/text"), "two");

    let gone = home.delete(POST, "3kaaaaaaaaa2b", "").ok();
    assert_eq!((gone.at("commit/cid"), gone.at("commit/rev")), home.head());
    let uri = home.uri("app.bsky.feed.post/3kaaaaaaaaa2b");
    home.get(POST, "3kaaaaaaaaa2b").is(400, "RecordNotFound", &format!("Could not locate record: {uri}"));
    let key = "app.bsky.feed.post/3kaaaaaaaaa2b";
    assert_eq!(home.commits(SIGNUP), [[format!("create {key}")], [format!("update {key}")], [format!("delete {key}")]]);
}

#[test]
fn writes_that_change_nothing_make_no_commit() {
    let home = Home::new();
    let made = home.create(POST, "3kaaaaaaaaa2b", &post("one")).ok();
    let (head, events) = (home.head(), home.world.events().len());
    let submits = home.world.server.store.standin_submits();
    // Not even a wrong swap matters then.
    let wrong = format!(r#","swapCommit":"{UNKNOWN}""#);
    for swap in ["", &wrong, &wrong.replace("swapCommit", "swapRecord")] {
        let put = home.put(POST, "3kaaaaaaaaa2b", &post("one"), swap).ok();
        assert_eq!(put.text(), format!(r#"{{"uri":"{}","cid":"{}","validationStatus":"valid"}}"#, made.at("uri"), made.at("cid")));
        assert_eq!(home.delete(POST, "3kaaaaaaaaa2c", swap).ok().text(), "{}");
    }
    assert_eq!(home.head(), head);
    assert_eq!(home.world.events().len(), events);
    assert_eq!(home.world.server.store.standin_submits(), submits);
}

#[test]
fn swaps_are_checked_in_order() {
    let home = Home::new();
    let first = home.create(POST, "3kaaaaaaaaa2b", &post("one")).ok();
    let (head, events) = (home.head().0, home.world.events().len());
    let commit = |cid: &str| format!(r#","swapCommit":"{cid}""#);
    let record = |cid: &str| format!(r#","swapRecord":"{cid}""#);
    let (at_commit, at_record) = (format!("Commit was at {head}"), format!("Record was at {}", first.at("cid")));

    let put = |rkey: &str, rest: &str| home.put(POST, rkey, &post("two"), rest);
    put("3kaaaaaaaaa2b", &commit(UNKNOWN)).is(400, "InvalidSwap", &at_commit);
    put("3kaaaaaaaaa2b", &record(UNKNOWN)).is(400, "InvalidSwap", &at_record);
    put("3kaaaaaaaaa2b", r#","swapRecord":null"#).is(400, "InvalidSwap", &at_record);
    put("3kaaaaaaaaa2b", &(record(UNKNOWN) + &commit(UNKNOWN))).is(400, "InvalidSwap", &at_commit);
    put("3kaaaaaaaaa2c", &record(UNKNOWN)).is(400, "InvalidSwap", "Record was at null");
    // A CID of a kind that no record and no commit has is still another one.
    let old = "QmYwAPJzv5CZsnA625s3Xf2nemtYgPpHdWEz79ojWnPbdG";
    put("3kaaaaaaaaa2b", &commit(old)).is(400, "InvalidSwap", &at_commit);
    put("3kaaaaaaaaa2b", &record(old)).is(400, "InvalidSwap", &at_record);
    let delete = |rest: &str| home.delete(POST, "3kaaaaaaaaa2b", rest);
    delete(&commit(UNKNOWN)).is(400, "InvalidSwap", &at_commit);
    delete(&record(UNKNOWN)).is(400, "InvalidSwap", &at_record);
    delete(&(record(UNKNOWN) + &commit(UNKNOWN))).is(400, "InvalidSwap", &at_commit);
    let create = |rkey: &str, rest: &str| {
        home.write("createRecord", &format!(r#""collection":"{POST}","rkey":"{rkey}","record":{}{rest}"#, post("three")))
    };
    create("3kaaaaaaaaa2d", &commit(UNKNOWN)).is(400, "InvalidSwap", &at_commit);
    // The swap comes before what the repository says, and the record before the swap.
    create("3kaaaaaaaaa2b", &commit(UNKNOWN)).is(400, "InvalidSwap", &at_commit);
    let bad = r#""collection":"app.bsky.feed.post","rkey":"3kaaaaaaaaa2d","record":{"$type":"app.bsky.feed.like"}"#;
    let message = "Invalid $type: expected app.bsky.feed.post, got app.bsky.feed.like";
    home.write("createRecord", &(bad.to_string() + &commit(UNKNOWN))).is(400, "InvalidRequest", message);
    assert_eq!((home.head().0, home.world.events().len()), (head.clone(), events));

    put("3kaaaaaaaaa2b", &(record(&first.at("cid")) + &commit(&head))).ok();
    put("3kaaaaaaaaa2c", r#","swapRecord":null"#).ok();
    create("3kaaaaaaaaa2d", &commit(&home.head().0)).ok();
    let now = home.get(POST, "3kaaaaaaaaa2b").at("cid");
    delete(&(record(&now) + &commit(&home.head().0))).ok();
    assert_eq!(home.page(POST, "").0, ["3kaaaaaaaaa2d", "3kaaaaaaaaa2c"]);
}

/// A record whose block has so many bytes, with its rkey in the text so that no two are the same.
fn sized(rkey: &str, block: usize) -> String {
    let record = |length: usize| note(&format!(r#","x":"{rkey}{}""#, "x".repeat(length)));
    let least = note(&format!(r#","x":"{rkey}""#));
    let mut bytes = Vec::new();
    json::to_cbor(&json::parse(least.as_bytes(), &cbor::Limits::RECORD).ok().unwrap(), &mut bytes).ok().unwrap();
    // The text has 1 byte before it there, and 3 if it is long.
    record(block - bytes.len() - 2)
}

#[test]
fn large_records_cost_more_points() {
    let home = Home::of(World::with(|config| config.has_rate_limits = true));
    let left = |reply: &Reply| -> u32 {
        assert_eq!(reply.headers.get("ratelimit-policy"), Some("5000;w=3600"));
        reply.headers.get("ratelimit-remaining").unwrap().parse().unwrap()
    };
    // Up to here a client's own limit is the nearer one. Too many writes at once are refused, and cost all the same.
    let refused = home.apply(&vec![create(NOTE, "a", "{}"); 800], "");
    refused.is(400, "InvalidRequest", "Too many writes. Max: 200");
    let before = std::cell::Cell::new(left(&refused));
    assert_eq!(before.get(), 2600);
    let costs = |reply: Reply, points: u32| -> Reply {
        let now = left(&reply);
        assert_eq!(before.replace(now) - now, points, "{}", reply.text());
        reply
    };
    let length = |rkey: &str| home.view().record(format!("{NOTE}/{rkey}").as_bytes()).unwrap().unwrap().bytes.len();

    for (block, more) in [(19_999, 0), (20_000, 0), (20_001, 1), (40_000, 1), (40_001, 2)] {
        let rkey = block.to_string();
        costs(home.create(NOTE, &rkey, &sized(&rkey, block)), 3 + more).ok();
        assert_eq!(length(&rkey), block);
        costs(home.put(NOTE, &rkey, &sized("x", block), ""), 2 + more).ok();
        assert_eq!(length(&rkey), block);
        // It puts what is there already.
        costs(home.put(NOTE, &rkey, &sized("x", block), ""), 2 + more).ok();
        // What is refused, for whatever reason, costs the same.
        let old = format!(r#","swapCommit":"{UNKNOWN}""#);
        assert_eq!(costs(home.put(NOTE, &rkey, &sized("y", block), &old), 2 + more).status, 400);
        assert_eq!(costs(home.create(NOTE, &rkey, &sized(&rkey, block)), 3 + more).status, 400);
        assert_eq!(costs(home.create(POST, &rkey, &sized(&rkey, block)), 3 + more).status, 400);
        costs(home.delete(NOTE, &rkey, ""), 1).ok();

        // Each write by itself, and the same again if the last one is refused
        let writes = [
            create(NOTE, &rkey, &sized(&rkey, block)),
            create(NOTE, "small", "{}"),
            update(NOTE, &rkey, &sized("y", block)),
            delete(NOTE, "small"),
        ];
        costs(home.apply(&writes, ""), 9 + 2 * more).ok();
        assert_eq!(length(&rkey), block);
        assert_eq!(costs(home.apply(&writes, ""), 9 + 2 * more).status, 400);
    }

    // A record with less points left than it costs isn't written, and what was left is gone with it.
    while before.get() > 60 {
        costs(home.apply(&vec![delete(NOTE, "a"); 20], ""), 20);
    }
    let (head, events) = (home.head(), home.world.events().len());
    // 1,170,000 bytes, so it costs 3 and 58 more.
    let large = format!("{{\"x\":[{}0]}}", "9e9,".repeat(130_000));
    let refused = home.create(NOTE, "large", &large);
    refused.is(429, "RateLimitExceeded", "Rate Limit Exceeded");
    assert_eq!(left(&refused), 0);
    assert_eq!((home.head(), home.world.events().len()), (head, events));
    home.create(NOTE, "tiny", "{}").is(429, "RateLimitExceeded", "Rate Limit Exceeded");
}

#[test]
fn large_records_cost_nothing_without_limits() {
    let home = Home::new();
    for number in 0..110 {
        // They would cost 5,720 points.
        let reply = home.create(NOTE, &format!("r{number}"), &sized("large", 980_001)).ok();
        assert_eq!(reply.headers.get("ratelimit-remaining"), None);
    }
}

#[test]
fn only_the_owner_writes() {
    let home = Home::new();
    let bob = home.world.account("bob");
    let body = |repo: &str| format!(r#"{{"repo":"{repo}","collection":"{POST}","rkey":"3kaaaaaaaaa2b","record":{}}}"#, post("one"));
    let ask = |repo: &str| home.world.ask(&Ask::post("com.atproto.repo.createRecord", &body(repo)).bearer(&home.token));
    ask(&bob.at("did")).is(401, "AuthenticationRequired", "Authentication Required");
    ask("bob.pds.test").is(401, "AuthenticationRequired", "Authentication Required");
    ask("did:plc:aaaaaaaaaaaaaaaaaaaaaaaa").is(403, "AccountNotFound", "Account not found");
    ask("ALICE.pds.test").ok();
    home.change(|account| account.deactivated = Some(1));
    ask(&home.did).is(401, "AccountDeactivated", "Account is deactivated");
    home.change(|account| account.takedown = Some("x".into()));
    ask(&home.did).is(401, "AccountTakedown", "Account has been taken down");
    assert_eq!(home.commits(2 * SIGNUP).len(), 1);
}

#[test]
fn records_are_validated_if_the_client_wants_it() {
    let home = Home::new();
    let write = |collection: &str, rkey: &str, record: &str, validate: &str| {
        let rkey = if rkey.is_empty() { String::new() } else { format!(r#""rkey":"{rkey}","#) };
        home.write("createRecord", &format!(r#""collection":"{collection}",{rkey}"record":{record}{validate}"#))
    };
    let (yes, no) = (r#","validate":true"#, r#","validate":false"#);
    let refused = |reply: Reply, message: &str| reply.is(400, "InvalidRequest", message);
    assert_eq!(write(POST, "", &post("x"), yes).ok().at("validationStatus"), "valid");
    assert!(!write(POST, "", &post("x"), no).ok().has("validationStatus"));

    assert_eq!(write(NOTE, "a", &note(""), "").ok().at("validationStatus"), "unknown");
    refused(write(NOTE, "b", &note(""), yes), "Unknown lexicon type: com.example.note");
    assert!(!write(NOTE, "b", &note(""), no).ok().has("validationStatus"));

    let empty = r#"{"$type":"app.bsky.feed.post"}"#;
    for wish in ["", yes] {
        let reply = write(POST, "", empty, wish);
        assert_eq!(reply.status, 400);
        assert!(reply.at("message").starts_with("Invalid app.bsky.feed.post record: "), "{}", reply.text());
        assert!(reply.at("message").contains("$.record"), "{}", reply.text());
        assert!(write(POST, "no-tid", &post("x"), wish).at("message").starts_with("Invalid record key for app.bsky.feed.post: "));
    }
    write(POST, "", empty, no).ok();
    write(POST, "no-tid", &post("x"), no).ok();

    // A record gets the type that it lacks, before anybody looks at it.
    let made = write(NOTE, "c", r#"{"x":1}"#, "").ok();
    assert_eq!(made.at("cid"), write(NOTE, "d", &note(r#","x":1"#), "").ok().at("cid"));
    assert_eq!(home.get(NOTE, "c").at("value/$type"), NOTE);

    refused(write(NOTE, "e", &post("x"), no), "Invalid $type: expected com.example.note, got app.bsky.feed.post");
    refused(write(NOTE, "kike", &note(""), no), "Unacceptable slur in record key");
    refused(write(POST, "kike", &post("x"), ""), "Unacceptable slur in record key");
    refused(write(NOTE, "kike", &post("x"), ""), "Invalid $type: expected com.example.note, got app.bsky.feed.post");
}

#[test]
fn half_a_surrogate_pair() {
    let home = Home::new();
    let half = r"\ud83d";
    // Where no lexicon knows it, it becomes U+FFFD, and the CID is of that.
    let made = home.create(NOTE, "a", &note(&format!(r#","x":"a{half}""#))).ok();
    assert_eq!(made.at("cid"), home.create(NOTE, "b", &note(",\"x\":\"a\u{fffd}\"")).ok().at("cid"));
    assert_eq!(home.get(NOTE, "a").at("value/x"), "a\u{fffd}");
    let reply = home.create(POST, "3kaaaaaaaaa2b", &post(half));
    assert_eq!(reply.status, 400);
    assert!(reply.at("message").contains("lone surrogate"), "{}", reply.text());
    // It is there, so it is another type and not a missing one.
    let reply = home.create(NOTE, "c", &format!(r#"{{"$type":"{half}"}}"#));
    reply.is(400, "InvalidRequest", "Invalid $type: expected com.example.note, got \u{fffd}");
}

#[test]
fn a_second_like_of_a_post_replaces_the_first() {
    let home = Home::new();
    let (one, two) = ("at://did:plc:aaaaaaaaaaaaaaaaaaaaaaaa/app.bsky.feed.post/3kaaaaaaaaa2b", "at://bob.test/app.bsky.feed.post/a");
    home.create(LIKE, "3kaaaaaaaaa2a", &like(one)).ok();
    home.create(LIKE, "3kaaaaaaaaa2b", &like(two)).ok();
    assert_eq!(home.rows("l/"), [format!("l/{LIKE} {two} 3kaaaaaaaaa2b"), format!("l/{LIKE} {one} 3kaaaaaaaaa2a")]);
    let made = home.create(LIKE, "3kaaaaaaaaa2c", &like(one)).ok();
    assert_eq!(made.at("uri"), home.uri(&format!("{LIKE}/3kaaaaaaaaa2c")));
    assert_eq!(home.page(LIKE, "").0, ["3kaaaaaaaaa2c", "3kaaaaaaaaa2b"]);
    let ops = [format!("delete {LIKE}/3kaaaaaaaaa2a"), format!("create {LIKE}/3kaaaaaaaaa2c")];
    assert_eq!(home.commits(SIGNUP + 2), [ops]);

    // Nobody looks for older ones without validation, nor for a put or an applyWrites. All count for the next create.
    let body = format!(r#""collection":"{LIKE}","rkey":"3kaaaaaaaaa2d","validate":false,"record":{}"#, like(one));
    home.write("createRecord", &body).ok();
    home.put(LIKE, "3kaaaaaaaaa2e", &like(one), "").ok();
    home.apply(&[create(LIKE, "3kaaaaaaaaa2f", &like(one)), create(LIKE, "3kaaaaaaaaa2g", &like(one))], "").ok();
    assert_eq!(home.page(LIKE, "").0.len(), 6);
    // Also the one whose place the new one takes.
    home.create(LIKE, "3kaaaaaaaaa2e", &like(one)).ok();
    assert_eq!(home.page(LIKE, "").0, ["3kaaaaaaaaa2e", "3kaaaaaaaaa2b"]);
    assert_eq!(home.rows("l/"), [format!("l/{LIKE} {two} 3kaaaaaaaaa2b"), format!("l/{LIKE} {one} 3kaaaaaaaaa2e")]);

    // A put moves the link, and a delete takes it away.
    home.put(LIKE, "3kaaaaaaaaa2e", &like(two), "").ok();
    home.delete(LIKE, "3kaaaaaaaaa2b", "").ok();
    assert_eq!(home.rows("l/"), [format!("l/{LIKE} {two} 3kaaaaaaaaa2e")]);
}

#[test]
fn links_of_every_kind() {
    let home = Home::new();
    let did = "did:plc:bbbbbbbbbbbbbbbbbbbbbbbb";
    let long = format!("at://{did}/app.bsky.feed.post/{}", "a".repeat(200));
    for (collection, record) in [
        ("app.bsky.graph.follow", follow(did)),
        ("app.bsky.graph.block", follow(did).replace("follow", "block")),
        ("app.bsky.feed.repost", like(&long).replace("feed.like", "feed.repost")),
        (LIKE, like(&long)),
    ] {
        home.create(collection, "3kaaaaaaaaa2a", &record).ok();
        home.create(collection, "3kaaaaaaaaa2b", &record).ok();
        assert_eq!(home.page(collection, "").0, ["3kaaaaaaaaa2b"]);
        assert_eq!(home.rows(&format!("l/{collection}\0")).len(), 1);
    }
    // The subject is found behind members with maps and arrays in them, and only at the top.
    let deep = r#""a":{"b":[{"subject":"x"},[1,{"c":{"d":2}}]],"subject":"did:plc:cccccccccccccccccccccccc"},"b":[[],{}],"subject""#;
    let record = follow(did).replace(r#""subject""#, deep).replace("bbbbbbbb", "dddddddd");
    let body = format!(r#""collection":"{FOLLOW}","rkey":"deep","validate":false,"record":{record}"#);
    home.write("createRecord", &body).ok();
    assert_eq!(home.rows(&format!("l/{FOLLOW}\0did:plc:d")), [format!("l/{FOLLOW} did:plc:dddddddddddddddddddddddd deep")]);
    home.delete(FOLLOW, "deep", "").ok();
    // What isn't about anything links to nothing, and neither do other collections.
    let odd = [r#""x""#, r#"{"uri":"x"}"#, r#"["did:plc:bbbbbbbbbbbbbbbbbbbbbbbb"]"#, "null", r#"{"$link":"bafkreigh2akiscaildcqabsyg3dfr6chu3fgpregiymsck7e7aqa4s52zy"}"#];
    for (i, subject) in odd.iter().enumerate() {
        for collection in [LIKE, FOLLOW] {
            let record = format!(r#""collection":"{collection}","rkey":"odd-{i}","validate":false,"record":{{"a":[{{"subject":1}}],"subject":{subject}}}"#);
            home.write("createRecord", &record).ok();
        }
    }
    home.create(NOTE, "a", &note(&format!(r#","subject":"{did}""#))).ok();
    assert_eq!(home.rows("l/").len(), 4);
}

#[test]
fn too_many_older_likes() {
    let home = Home::new();
    let did = "did:plc:bbbbbbbbbbbbbbbbbbbbbbbb";
    let all: Vec<String> = (0..200).map(|i| create(FOLLOW, &format!("f{i}"), &follow(did))).collect();
    home.apply(&all, r#","validate":false"#).ok();
    let head = home.head();
    home.create(FOLLOW, "3kaaaaaaaaa2a", &follow(did)).is(400, "InvalidRequest", "Too many writes. Max: 200");
    assert_eq!(home.head(), head);
    home.delete(FOLLOW, "f7", "").ok();
    home.create(FOLLOW, "3kaaaaaaaaa2a", &follow(did)).ok();
    assert_eq!(home.page(FOLLOW, "").0, ["3kaaaaaaaaa2a"]);
    assert_eq!(home.rows("l/").len(), 1);
}

#[test]
fn a_blob_lives_as_long_as_a_record_names_it() {
    let home = Home::new();
    let (cid, named) = home.upload(b"picture");
    let with = |named: &str| note(&format!(r#","a":[{{"b":{named}}}]"#));
    let rev = home.create(NOTE, "a", &with(&named)).ok().at("commit/rev");
    assert!(!home.blob(&cid).unwrap().is_temporary);
    assert_eq!(home.rows("x/"), [format!("x/{cid} {NOTE}/a")]);
    let row = home.view().meta(format!("x/{cid}\0{NOTE}/a").as_bytes()).unwrap().unwrap();
    assert_eq!(row, rev.as_bytes());

    // Twice in one record is one use. An update that keeps it renews its rev.
    home.create(NOTE, "b", &note(&format!(r#","x":{named},"y":{named}"#))).ok();
    assert_eq!(home.rows("x/").len(), 2);
    let rev = home.put(NOTE, "a", &note(&format!(r#","x":{named}"#)), "").ok().at("commit/rev");
    let row = home.view().meta(format!("x/{cid}\0{NOTE}/a").as_bytes()).unwrap().unwrap();
    assert_eq!(row, rev.as_bytes());

    home.delete(NOTE, "a", "").ok();
    assert_eq!(home.rows("x/"), [format!("x/{cid} {NOTE}/b")]);
    assert!(home.blob(&cid).is_some() && home.has_file(&cid));
    // An update can be the last to let go of it.
    home.put(NOTE, "b", &note(""), "").ok();
    assert_eq!(home.rows("x/"), [String::new(); 0]);
    assert!(home.blob(&cid).is_none() && !home.has_file(&cid));
    let message = format!("Could not find blob: {cid}");
    home.create(NOTE, "a", &with(&named)).is(400, "BlobNotFound", &message);

    // What only looks like a blob doesn't use one, and so its end isn't the blob's.
    let (cid, named) = home.upload(b"another");
    home.create(NOTE, "c", &with(&named.replace(r#""blob""#, r#""blot""#))).ok();
    home.create(NOTE, "d", &with(&named.replace("mimeType", "mimeTypo").replace(r#""blob""#, r#""blot""#))).ok();
    home.delete(NOTE, "c", "").ok();
    home.delete(NOTE, "d", "").ok();
    assert!(home.blob(&cid).unwrap().is_temporary && home.has_file(&cid));
}

#[test]
fn a_blob_has_to_be_as_the_record_says() {
    let home = Home::new();
    let (cid, named) = home.upload(b"picture");
    let (head, start) = (home.head(), home.rows(""));
    let create = |rkey: &str, blobs: &str| home.create(NOTE, rkey, &note(&format!(r#","x":[{blobs}]"#)));
    let mime = "Referenced Mimetype does not match stored blob. Expected: image/png, Got: image/jpeg";
    create("a", &blob(&cid, "image/jpeg", 8)).is(400, "InvalidMimeType", mime);
    let size = "Referenced Size does not match stored blob. Expected: 7, Got: 8";
    create("a", &blob(&cid, "image/png", 8)).is(400, "InvalidSize", size);
    let gone = |n: u8| Cid::of(Codec::Raw, &[n]).to_text();
    // The reference looks at the last one first.
    let both = format!("{},{}", blob(&gone(1), "a/b", 1), blob(&gone(2), "a/b", 1));
    create("a", &both).is(400, "BlobNotFound", &format!("Could not find blob: {}", gone(2)));
    let old = format!(r#"{{"cid":"{cid}","mimeType":"image/png"}}"#);
    let message = format!("Legacy blobs are not allowed ({cid})");
    create("a", &format!("{named},{old}")).is(400, "InvalidRequest", &message);
    assert_eq!((home.head(), home.rows("")), (head, start));

    create("a", &named).ok();
    // Once it is permanent, nobody compares.
    create("b", &blob(&cid, "image/jpeg", 8)).ok();
    let mut row = home.blob(&cid).unwrap();
    row.takedown = Some("x".into());
    home.set(vec![(format!("f/{cid}"), Some(row.write()))]);
    create("c", &named).is(400, "BlobNotFound", &format!("Could not find blob: {cid}"));
    // Whoever has a blob that is taken down can still let go of it. What is left of it can't be named either.
    home.delete(NOTE, "a", "").ok();
    assert!(home.has_file(&cid));
    home.delete(NOTE, "b", "").ok();
    assert!(home.blob(&cid).unwrap().is_gone && !home.has_file(&cid));
    create("c", &named).is(400, "BlobNotFound", &format!("Could not find blob: {cid}"));
}

#[test]
fn blobs_in_one_apply_writes() {
    let home = Home::new();
    let with = |named: &str| note(&format!(r#","x":{named}"#));
    let (one, named_one) = home.upload(b"one");
    let (two, named_two) = home.upload(b"two");
    home.apply(&[create(NOTE, "a", &with(&named_one)), create(NOTE, "b", &with(&named_one))], "").ok();

    // One record lets go of it and another takes it up.
    home.apply(&[delete(NOTE, "a"), update(NOTE, "b", &with(&named_two)), create(NOTE, "c", &with(&named_one))], "").ok();
    assert_eq!(home.rows("x/").len(), 2);
    assert!(home.has_file(&one) && home.has_file(&two) && !home.blob(&one).unwrap().is_temporary);
    // The same record again
    home.apply(&[delete(NOTE, "c"), create(NOTE, "c", &with(&named_one))], "").ok();
    assert!(home.rows("x/").contains(&format!("x/{one} {NOTE}/c")) && home.has_file(&one));
    // Both of its records go at once, and what a write names that another undoes stays as it was.
    let (three, named_three) = home.upload(b"three");
    home.apply(&[create(NOTE, "d", &with(&named_one)), create(NOTE, "e", &with(&named_three))], "").ok();
    home.apply(&[delete(NOTE, "c"), create(NOTE, "f", &with(&named_one)), delete(NOTE, "f"), delete(NOTE, "d")], "").ok();
    assert!(home.blob(&one).is_none() && !home.has_file(&one));
    let mut left = [format!("x/{two} {NOTE}/b"), format!("x/{three} {NOTE}/e")];
    left.sort();
    assert_eq!(home.rows("x/"), left);
    let (four, named_four) = home.upload(b"four");
    home.apply(&[create(NOTE, "g", &with(&named_four)), delete(NOTE, "g")], "").ok();
    assert!(home.blob(&four).unwrap().is_temporary);
    // Many uses of one blob, of which some go and one stays
    let many: Vec<String> = (0..10).map(|i| create(NOTE, &format!("m{i}"), &with(&named_two))).collect();
    home.apply(&many, "").ok();
    let most: Vec<String> = (0..10).map(|i| delete(NOTE, &format!("m{i}"))).collect();
    home.apply(&most, "").ok();
    assert!(home.has_file(&two));
    home.delete(NOTE, "b", "").ok();
    assert!(!home.has_file(&two) && home.blob(&two).is_none());
}

#[test]
fn a_profile_may_name_its_pictures_in_the_old_form() {
    let home = Home::new();
    let (cid, named) = home.upload(b"picture");
    let old = format!(r#"{{"$type":"{PROFILE}","avatar":{{"cid":"{cid}","mimeType":"image/png"}}}}"#);
    let put = |record: &str| home.put(PROFILE, "self", record, "");
    // Only the update of a profile, so a new one has to be right.
    assert_eq!(put(&old).status, 400);
    put(&format!(r#"{{"$type":"{PROFILE}"}}"#)).ok();
    let made = put(&old).ok();
    assert_eq!(home.get(PROFILE, "self").at("value/avatar/size"), "7");
    assert!(!home.blob(&cid).unwrap().is_temporary);
    let new = format!(r#"{{"$type":"{PROFILE}","avatar":{named}}}"#);
    assert_eq!(put(&new).ok().at("cid"), made.at("cid"));
    let other = Cid::of(Codec::Raw, b"other").to_text();
    put(&old.replace(&cid, &other)).is(400, "InvalidRequest", "Blob not found");
}

#[test]
fn apply_writes_does_all_or_nothing() {
    let home = Home::new();
    let reply = home.apply(&[create(NOTE, "a", &note("")), create(POST, "3kaaaaaaaaa2b", &post("one"))], "").ok();
    assert_eq!((reply.at("commit/cid"), reply.at("commit/rev")), home.head());
    let first = &home.get(NOTE, "a");
    let made = r#"{"cid":"CID","uri":"URI","validationStatus":"unknown","$type":"com.atproto.repo.applyWrites#createResult"}"#;
    let made = made.replace("CID", &first.at("cid")).replace("URI", &first.at("uri"));
    assert!(reply.text().contains(&format!(r#""results":[{made},"#)), "{}", reply.text());
    assert_eq!(reply.at("results/1/validationStatus"), "valid");

    let reply = home.apply(&[update(NOTE, "a", &note(r#","x":1"#)), delete(POST, "3kaaaaaaaaa2b"), create(NOTE, "b", &note(""))], "").ok();
    assert_eq!(reply.at("results/0/$type"), "com.atproto.repo.applyWrites#updateResult");
    assert!(reply.text().contains(r#"{"$type":"com.atproto.repo.applyWrites#deleteResult"}"#));
    assert_eq!(home.commits(SIGNUP + 1), [["update com.example.note/a", "delete app.bsky.feed.post/3kaaaaaaaaa2b", "create com.example.note/b"]]);

    let (head, events) = (home.head(), home.world.events().len());
    let refused = |writes: &[String], message: &str| home.apply(writes, "").is(400, "InvalidRequest", message);
    refused(&[create(NOTE, "c", &note("")), create(NOTE, "a", &note(""))], "invalid write: a record already exists at com.example.note/a");
    refused(&[create(NOTE, "c", &note("")), create(NOTE, "c", &note(""))], "invalid write: a record already exists at com.example.note/c");
    refused(&[create(NOTE, "c", &note("")), update(NOTE, "d", &note(""))], "invalid write: no record to update at com.example.note/d");
    refused(&vec![create(NOTE, "a", "{}"); 201], "Too many writes. Max: 200");
    let reply = home.apply(&[create(NOTE, "c", &note("")), create(POST, "3kaaaaaaaaa2c", "{}")], "");
    assert_eq!(reply.status, 400);
    assert!(reply.at("message").contains("$.writes[1].record"), "{}", reply.text());
    let reply = home.apply(&[create(NOTE, "a", &note(""))], &format!(r#","swapCommit":"{UNKNOWN}""#));
    reply.is(400, "InvalidSwap", &format!("Commit was at {}", head.0));
    assert_eq!((home.head(), home.world.events().len()), (head, events));
    assert_eq!(home.page(NOTE, "").0, ["b", "a"]);
}

#[test]
fn apply_writes_always_commits() {
    let home = Home::new();
    home.create(NOTE, "a", &note("")).ok();
    let mut before = home.head();
    let nothing: [String; 0] = [];
    for writes in [
        vec![],
        vec![delete(NOTE, "z")],
        vec![update(NOTE, "a", &note(""))],
        vec![create(NOTE, "z", &note("")), delete(NOTE, "z")],
        vec![delete(NOTE, "a"), create(NOTE, "a", &note(""))],
    ] {
        let reply = home.apply(&writes, "").ok();
        assert_eq!((reply.at("commit/cid"), reply.at("commit/rev")), home.head());
        assert!(before.1 < home.head().1 && before.0 != home.head().0);
        before = home.head();
        assert_eq!(home.commits(SIGNUP + 1).last().unwrap(), &nothing);
    }
    // Several without a key get one each.
    let bare = create(NOTE, "x", &note("")).replace(r#""rkey":"x","#, "");
    let reply = home.apply(&vec![bare; 200], "").ok();
    let mut uris: Vec<String> = (0..200).map(|i| reply.at(&format!("results/{i}/uri"))).collect();
    assert!(uris.is_sorted());
    uris.dedup();
    assert_eq!(uris.len(), 200);
    // And no later record gets one of these.
    let made = home.write("createRecord", &format!(r#""collection":"{NOTE}","record":{}"#, note(""))).ok();
    assert!(uris[199] < made.at("uri"));
}

/// Each event's blocks are a CAR whose root is a commit that the account's key signed, and whose records are in it.
#[test]
fn commits_are_signed_and_events_have_their_blocks() {
    let home = Home::new();
    home.create(POST, "3kaaaaaaaaa2b", &post("one")).ok();
    let made = home.put(POST, "3kaaaaaaaaa2b", &post("two"), "").ok();
    let operation = home.world.net.lock().unwrap().plc[&home.did][0].clone();
    let key = dig(&operation, "verificationMethods/atproto").unwrap();
    let key = PublicKey::from_did_key(key.text().unwrap()).unwrap();
    let mut since = String::new();
    for (kind, event) in home.world.events().into_iter().filter(|event| event.0 == "#commit") {
        assert_eq!((kind.as_str(), text(&event, "repo")), ("#commit", home.did.as_str()));
        let (Some(Value::Link(root)), Some(Value::Bytes(car))) = (event.get("commit"), event.get("blocks")) else { panic!() };
        let mut blocks = std::collections::HashMap::new();
        let mut reader = car::Reader::new(car).unwrap_or_else(|_| panic!("no CAR"));
        while let Some((cid, bytes)) = reader.next().unwrap_or_else(|_| panic!("a bad block")) {
            blocks.insert(cid.to_text(), bytes.to_vec());
        }
        let Ok(Value::Map(mut commit)) = cbor::decode(&blocks[&root.to_text()], &cbor::Limits::RECORD) else { panic!() };
        let at = commit.iter().position(|member| member.0 == "sig").unwrap();
        let Value::Bytes(signature) = commit.remove(at).1 else { panic!() };
        let mut unsigned = Vec::new();
        cbor::encode(&Value::Map(commit.clone()), &mut unsigned);
        assert!(key.verify(&hash::sha256(&unsigned), &signature.try_into().unwrap()));
        assert_eq!(text(&Value::Map(commit), "rev"), text(&event, "rev"));
        let Some(Value::Array(ops)) = event.get("ops") else { panic!() };
        for op in ops {
            let Some(Value::Link(cid)) = op.get("cid") else { panic!() };
            assert!(blocks.contains_key(&cid.to_text()));
        }
        if !since.is_empty() {
            assert_eq!(text(&event, "since"), since);
        }
        since = text(&event, "rev").to_string();
    }
    assert_eq!(since, made.at("commit/rev"));
}

#[test]
fn a_run_that_comes_again_writes_the_same_record() {
    let home = Home::new();
    let store = &home.world.server.store;
    let before = home.head();
    store.standin_cold(home.number);
    store.standin_cold(0);
    store.standin_conflicts(3);
    home.write("createRecord", &format!(r#""collection":"{NOTE}","record":{}"#, note(""))).ok();
    assert_eq!(home.commits(SIGNUP).len(), 1);
    assert_eq!(home.page(NOTE, "").0.len(), 1);
    assert!(before.1 < home.head().1);
    store.standin_conflicts(9);
    home.create(NOTE, "x", &note("")).is(503, "NotEnoughResources", "Not Enough Resources");
    store.standin_conflicts(0);
    assert_eq!(home.commits(SIGNUP).len(), 1);

    // Older likes that are too large for the loop to read send the run to another thread, after it has drawn its key.
    let uri = "at://bob.test/app.bsky.feed.post/a";
    let large = like(uri).replace("createdAt", &format!(r#"x":"{}","createdAt"#, "x".repeat(900_000)));
    for i in 0..5 {
        let body = format!(r#""collection":"{LIKE}","rkey":"large-{i}","validate":false,"record":{large}"#);
        home.write("createRecord", &body).ok();
    }
    let ask = |record: &str| {
        let body = format!(r#"{{"repo":"{}","collection":"{LIKE}","record":{record}}}"#, home.did);
        Ask::post("com.atproto.repo.createRecord", &body).bearer(&home.token)
    };
    let mut first = ask(&like(uri)).job();
    assert!(matches!(first.run(&home.world.server, Reads::Cached), Step::Cold));
    let second = home.world.ask(&ask(&like("at://bob.test/app.bsky.feed.post/b"))).ok();
    let first = home.world.finish(&mut first, Reads::Wait).ok();
    assert!(first.at("uri") < second.at("uri"), "the second run drew another key");
    assert_eq!(home.page(LIKE, "").0.len(), 2);
}

/// Each write here has two faults or more, and the answer names the one that the reference meets first.
#[test]
fn the_first_fault_is_the_one_that_counts() {
    let home = Home::new();
    home.create(NOTE, "a", &note("")).ok();
    let head = home.head();
    let invalid = |reply: Reply, start: &str| {
        assert_eq!((reply.status, reply.at("error").as_str()), (400, "InvalidRequest"), "{}", reply.text());
        assert!(reply.at("message").starts_with(start), "{}", reply.text());
    };
    let gone = blob(&Cid::of(Codec::Raw, b"gone").to_text(), "image/png", 4);
    let old = format!(r#"{{"cid":"{UNKNOWN}","mimeType":"image/png"}}"#);
    let bad_post = format!(r#"{{"$type":"{POST}","x":{old}}}"#);
    let swap = format!(r#","swapCommit":"{UNKNOWN}""#);
    let swapped = format!("Commit was at {}", head.0);

    // The key's slur, what the lexicon says, a blob in the old form
    invalid(home.create(POST, "kike", &bad_post), "Unacceptable slur in record key");
    invalid(home.create(POST, "3kaaaaaaaaa2b", &bad_post), "Invalid app.bsky.feed.post record: ");
    // A bad record of a later write, before the swap
    invalid(home.apply(&[create(NOTE, "a", &note("")), create(NOTE, "b", &note(&format!(r#","x":{old}"#)))], &swap), "Legacy blobs");
    // The swap, what the repository says, the size, the blobs
    let named = note(&format!(r#","x":{gone}"#));
    home.apply(&[create(NOTE, "a", &named)], &swap).is(400, "InvalidSwap", &swapped);
    invalid(home.apply(&[create(NOTE, "a", &named)], ""), "invalid write: a record already exists at com.example.note/a");
    let large = |i: u32| create(NOTE, &format!("large-{i}"), &note(&format!(r#","x":{gone},"y":"{i}{}""#, "x".repeat(900_000))));
    invalid(home.apply(&[large(0), large(1), create(NOTE, "a", &note(""))], ""), "invalid write: a record already exists");
    invalid(home.apply(&[large(0), large(1), large(2)], ""), "Too many writes. Max event size: 2MB");
    assert_eq!(home.apply(&[large(0), large(1)], "").at("error"), "BlobNotFound");
    // Too many older ones, before the swap
    let did = "did:plc:bbbbbbbbbbbbbbbbbbbbbbbb";
    assert_eq!(home.head(), head);
    home.apply(&(0..200).map(|i| create(FOLLOW, &format!("f{i}"), &follow(did))).collect::<Vec<_>>(), r#","validate":false"#).ok();
    let body = format!(r#""collection":"{FOLLOW}","rkey":"3kaaaaaaaaa2b","record":{}{swap}"#, follow(did));
    invalid(home.write("createRecord", &body), "Too many writes. Max: 200");
}

/// Asks, and makes a change after the handler has read its rows and before it writes. If the other thread is too slow, the change
/// comes before it reads, which has to give the same answer.
fn change_in_between(home: &Home, method: &str, body: &str, change: impl FnOnce()) -> Reply {
    std::thread::scope(|scope| {
        // A commit takes its rev right before the store gets it.
        let clock = home.world.server.tids.lock().unwrap();
        let asking = scope.spawn(|| home.write(method, body));
        std::thread::sleep(std::time::Duration::from_millis(100));
        change();
        drop(clock);
        asking.join().unwrap()
    })
}

#[test]
fn a_rev_may_be_ahead_of_the_clock() {
    let home = Home::new();
    let number = |rev: &str| Tid::parse(rev).unwrap().as_u64();
    let commit_at = |rev: u64| {
        let (view, did) = (home.view(), Did::parse(&home.did).unwrap());
        let key = SecretKey::from_bytes(Curve::K256, &[9; 32]).unwrap();
        let applied = repo::apply(home.number, &did, view.head().as_ref(), &view.blocks(), vec![], &key, Tid::from_u64(rev));
        let commits = vec![applied.unwrap_or_else(|_| panic!("no commit")).commit];
        let batch = Batch { expect: vec![], accounts: vec![], commits, meta: vec![], deletions: vec![], events: vec![] };
        assert!(home.world.server.store.submit(batch).is_ok());
    };
    // The year 2200, and a clock of another number
    let ahead = (7_258_118_400_000_000 << 10) + 1000;
    commit_at(ahead);
    let answer = home.create(NOTE, "a", &note("")).ok();
    assert_eq!(number(&answer.at("commit/rev")), ahead + 1024);
    assert_eq!(home.head().1, answer.at("commit/rev"));
    let answer = home.apply(&[format!(r#"{{"$type":"com.atproto.repo.applyWrites#create","collection":"{NOTE}","value":{{}}}}"#)], "").ok();
    assert_eq!(number(&answer.at("commit/rev")), ahead + 2048);
    // Nothing else goes there with it.
    let now = number(&home.world.server.next_tid().to_text());
    assert!(now < ahead - (1 << 60), "{now}");
    let key = answer.at("results/0/uri").rsplit('/').next().unwrap().to_string();
    assert!(number(&key) < now, "{key}");

    // The last ones have no next. A rev that starts again at 0 would be before all others.
    commit_at((1 << 63) - 1024);
    let answer = home.create(NOTE, "b", &note("")).ok();
    assert_eq!(number(&answer.at("commit/rev")), 1 << 63);
    for rev in [1 << 63, u64::MAX] {
        if rev > 1 << 63 {
            commit_at(rev);
        }
        let head = home.head();
        home.create(NOTE, "c", &note("")).is(500, "InternalServerError", "Internal Server Error");
        assert_eq!(home.head(), head);
        home.get(NOTE, "c").is(400, "RecordNotFound", &format!("Could not locate record: {}", home.uri(&format!("{NOTE}/c"))));
    }
    assert_eq!(home.head().1, "jzzzzzzzzzzzz");
}

#[test]
fn new_keys_are_in_the_order_of_the_writes() {
    let home = Home::new();
    let create = |i: usize| format!(r#"{{"$type":"com.atproto.repo.applyWrites#create","collection":"{NOTE}","value":{{"n":{i}}}}}"#);
    let writes: Vec<String> = (0..200).map(create).collect();
    // As if the clock had been set back by some seconds: then the TIDs go on from the last one.
    let ahead = home.world.server.next_tid().as_u64() + (50_000_000 << 10);
    assert!(home.world.server.tids.lock().unwrap().pass(Tid::from_u64(ahead)));
    let mut keys: Vec<String> = vec![Tid::from_u64(ahead).to_text()];
    for _ in 0..3 {
        let answer = home.apply(&writes, "").ok();
        keys.extend((0..200).map(|i| answer.at(&format!("results/{i}/uri")).rsplit('/').next().unwrap().to_string()));
        // The next one is somebody else's.
        keys.push(home.world.server.next_tid().to_text());
    }
    assert!(keys.windows(2).all(|pair| pair[0] < pair[1]), "{keys:?}");
    assert_eq!(keys.len(), 604);
}

/// The clock was a day ahead for a moment. Those who wrote then have such revs, but nobody else gets revs and keys from tomorrow: relays take no such commits.
#[test]
fn a_clock_that_was_far_ahead_is_forgotten() {
    let home = Home::new();
    let ahead = home.world.server.next_tid().as_u64() + (86_400_000_000 << 10);
    assert!(home.world.server.tids.lock().unwrap().pass(Tid::from_u64(ahead)));
    let before = now_ms();
    let made: Vec<Tid> = (0..100).map(|_| home.world.server.next_tid()).collect();
    assert!(made.is_sorted_by(|one, other| one < other));
    assert!(made.iter().all(|tid| (before..now_ms() + 1000).contains(&(tid.micros() / 1000))));
}

/// A takedown at the same time has to see that the record went, or it would be there for the next one at this key.
#[test]
fn a_delete_changes_the_row_of_the_takedown() {
    let home = Home::new();
    let taken = format!("t/{NOTE}/a").into_bytes();
    let has_changed = |version: store::Version| {
        let expect = vec![(home.number, taken.clone(), version)];
        let batch = Batch { expect, accounts: vec![], commits: vec![], meta: vec![], deletions: vec![], events: vec![] };
        home.world.server.store.submit(batch).is_err()
    };
    for write in ["deleteRecord", "applyWrites"] {
        home.create(NOTE, "a", &note("")).ok();
        let version = home.view().version();
        home.put(NOTE, "a", &note(r#","x":1"#), "").ok();
        assert!(!has_changed(version));
        if write == "deleteRecord" {
            home.delete(NOTE, "a", "").ok();
        } else {
            let delete = format!(r#"{{"$type":"com.atproto.repo.applyWrites#delete","collection":"{NOTE}","rkey":"a"}}"#);
            home.apply(&[delete, create(NOTE, "a", &note(""))], "").ok();
        }
        assert!(has_changed(version), "{write}");
    }
}

#[test]
fn what_changes_in_the_middle_counts() {
    let home = Home::new();
    let (cid, named) = home.upload(b"picture");
    home.create(NOTE, "a", &note("")).ok();
    home.create(NOTE, "b", &note("")).ok();
    let head = home.head();
    let put = |rest: &str| format!(r#""collection":"{NOTE}","rkey":"a","record":{}"#, note(rest));

    let take_down = || {
        let mut row = home.blob(&cid).unwrap();
        row.takedown = Some("x".into());
        home.set(vec![(format!("f/{cid}"), Some(row.write()))]);
    };
    let reply = change_in_between(&home, "putRecord", &put(&format!(r#","x":{named}"#)), take_down);
    reply.is(400, "BlobNotFound", &format!("Could not find blob: {cid}"));

    // A key that can't be read stands for another key here: the run that signed with the old one must not count.
    let key = home.view().meta(b"k/sign").unwrap();
    let reply = change_in_between(&home, "putRecord", &put(r#","x":1"#), || home.set(vec![("k/sign".into(), Some(vec![0]))]));
    assert_eq!((reply.status, home.head()), (500, head.clone()));
    home.set(vec![("k/sign".into(), key)]);

    let taken = format!("t/{NOTE}/b");
    let body = format!(r#""collection":"{NOTE}","rkey":"b""#);
    change_in_between(&home, "deleteRecord", &body, || home.set(vec![(taken.clone(), Some(b"\xa0".to_vec()))])).ok();
    assert!(home.view().meta(taken.as_bytes()).unwrap().is_none());

    let head = home.head();
    let take_down = || home.change(|account| account.takedown = Some("x".into()));
    let reply = change_in_between(&home, "putRecord", &put(r#","x":2"#), take_down);
    reply.is(401, "AccountTakedown", "Account has been taken down");
    assert_eq!(home.head(), head);
}

#[test]
fn records_are_listed_in_pages() {
    let home = Home::new();
    let keys = ["9", "B", "_", "a", "a-b", "a.b", "a:b", "~"];
    let all: Vec<String> = keys.iter().map(|key| create(NOTE, key, &note(&format!(r#","n":"{key}""#)))).collect();
    home.apply(&all, "").ok();
    // Their neighbours in the tree, which aren't in this collection
    home.create("com.example.not", "x", "{}").ok();
    home.create("com.example.note.more", "x", "{}").ok();
    home.create("com.example.notes", "x", "{}").ok();
    let up: Vec<String> = ["9", "B", "_", "a", "a-b", "a.b", "a:b", "~"].map(String::from).to_vec();
    let mut down = up.clone();
    down.reverse();
    let got = home.list(NOTE, "").ok();
    // Each is as getRecord has it.
    let each: Vec<String> = down.iter().map(|key| home.get(NOTE, key).ok().text()).collect();
    assert_eq!(got.text(), format!(r#"{{"records":[{}],"cursor":"9"}}"#, each.join(",")));
    assert!(each[0].starts_with(&format!(r#"{{"uri":"at://{}/{NOTE}/~","cid":"bafyrei"#, home.did)), "{}", each[0]);
    assert_eq!(got.at("records/0/value/n"), "~");
    for (rest, expected) in [("", &down), ("&reverse=true", &up), ("&reverse=false", &down)] {
        assert_eq!(home.page(NOTE, rest), (expected.clone(), expected.last().cloned()));
        let mut seen = Vec::new();
        let mut cursor = String::new();
        loop {
            let (page, next) = home.page(NOTE, &format!("&limit=3{rest}{cursor}"));
            assert!(page.len() <= 3);
            seen.extend(page);
            let Some(next) = next else { break };
            cursor = format!("&cursor={next}");
        }
        assert_eq!(&seen, expected);
    }
    assert_eq!(home.page(NOTE, "&cursor=a.b").0, ["a-b", "a", "_", "B", "9"]);
    // One that isn't there is a place all the same, here right after "a.b".
    assert_eq!(home.page(NOTE, "&cursor=a/b").0, ["a.b", "a-b", "a", "_", "B", "9"]);
    assert_eq!(home.list(NOTE, "&cursor=0").ok().text(), r#"{"records":[]}"#);
    assert_eq!(home.list("com.example.nothing", "").ok().text(), r#"{"records":[]}"#);
    let unknown = Ask::get("com.atproto.repo.listRecords", "repo=bob.pds.test&collection=com.example.note");
    home.world.ask(&unknown).is(400, "InvalidRequest", "Could not find repo: bob.pds.test");
}

#[test]
fn what_is_taken_down_is_not_there() {
    let home = Home::new();
    let all: Vec<String> = (100..200).map(|i| create(NOTE, &i.to_string(), &note(""))).collect();
    home.apply(&all, "").ok();
    let row = |i: u32| (format!("t/{NOTE}/{i}"), Some(b"\xa0".to_vec()));
    home.set((110..195).map(row).collect());
    let missing = |rkey: &str| {
        let message = format!("Could not locate record: {}", home.uri(&format!("{NOTE}/{rkey}")));
        home.get(NOTE, rkey).is(400, "RecordNotFound", &message);
    };
    missing("110");
    let left: Vec<String> = (195..200).rev().chain((100..110).rev()).map(|i| i.to_string()).collect();
    assert_eq!(home.page(NOTE, ""), (left.clone(), Some("100".into())));
    assert_eq!(home.page(NOTE, "&limit=6"), (left[..6].to_vec(), Some("109".into())));
    // It can be written, but stays taken down until it is deleted.
    home.put(NOTE, "110", &note(r#","x":1"#), "").ok();
    missing("110");
    home.delete(NOTE, "110", "").ok();
    home.create(NOTE, "110", &note("")).ok();
    home.get(NOTE, "110").ok();
    home.apply(&[delete(NOTE, "111"), create(NOTE, "111", &note(""))], "").ok();
    home.get(NOTE, "111").ok();
    home.apply(&[update(NOTE, "112", &note("")), delete(NOTE, "112"), create(NOTE, "112", &note(""))], "").ok();
    home.get(NOTE, "112").ok();

    let one = home.get(NOTE, "100");
    let ask = |rest: &str| {
        home.world.ask(&Ask::get("com.atproto.repo.getRecord", &format!("collection={NOTE}&rkey=100&{rest}")))
    };
    assert_eq!(ask(&format!("repo=ALICE.pds.test&cid={}", one.at("cid"))).ok().text(), one.text());
    let message = format!("Could not locate record: {}", home.uri("com.example.note/100"));
    ask(&format!("repo={}&cid={UNKNOWN}", home.did)).is(400, "RecordNotFound", &message);
    ask("repo=bob.pds.test").is(400, "InvalidRequest", "Could not locate record");
    home.change(|account| account.deactivated = Some(1));
    ask(&format!("repo={}", home.did)).is(400, "InvalidRequest", "Could not locate record");
    let message = format!("Could not find repo: {}", home.did);
    home.list(NOTE, "").is(400, "InvalidRequest", &message);
}

#[test]
fn a_page_is_read_at_once() {
    let home = Home::new();
    let all: Vec<String> = (100..300).map(|i| create(NOTE, &i.to_string(), &note(&format!(r#","x":"{}""#, "x".repeat(i))))).collect();
    home.apply(&all, "").ok();
    let lists = |rest: &str| {
        let before = home.world.server.store.standin_lists();
        let (page, _) = home.page(NOTE, rest);
        (page.len(), home.world.server.store.standin_lists() - before)
    };
    for (rest, expected) in [("", 50), ("&limit=100", 100), ("&limit=1", 1), ("&cursor=130", 30), ("&cursor=100", 0)] {
        assert_eq!(lists(rest), (expected, 1), "{rest}");
    }
    // What is taken down leaves gaps, and the next call fills them.
    home.set((250..290).map(|i| (format!("t/{NOTE}/{i}"), Some(b"\xa0".to_vec()))).collect());
    assert_eq!(lists(""), (50, 2));
    // The cursor is the last that the client got, though more was looked at.
    home.set((100..110).map(|i| (format!("t/{NOTE}/{i}"), Some(b"\xa0".to_vec()))).collect());
    assert_eq!(home.page(NOTE, "&cursor=112"), (vec!["111".to_string(), "110".to_string()], Some("110".to_string())));
}

/// So many that are taken down that one call doesn't go past them all
#[test]
fn a_listing_gives_up_with_a_cursor() {
    let home = Home::new();
    for start in 0..6 {
        let all: Vec<String> = (0..200).map(|i| create(NOTE, &(1000 + start * 200 + i).to_string(), &note(""))).collect();
        home.apply(&all, "").ok();
    }
    home.set((1001..2200).map(|i| (format!("t/{NOTE}/{i}"), Some(b"\xa0".to_vec()))).collect());
    for (cursor, next) in [("", "1900"), ("&cursor=1900", "1600"), ("&cursor=1600", "1300")] {
        assert_eq!(home.page(NOTE, cursor), (vec![], Some(next.to_string())));
    }
    assert_eq!(home.page(NOTE, "&cursor=1300"), (vec!["1000".to_string()], Some("1000".to_string())));

    // Large ones count for more.
    let large = note(&format!(r#","x":"{}""#, "x".repeat(900_000)));
    for rkey in ["a", "b", "c", "d", "e", "f"] {
        home.create("com.example.large", rkey, &large.replace(NOTE, "com.example.large")).ok();
    }
    home.set(["a", "b", "c", "d", "e"].map(|rkey| (format!("t/com.example.large/{rkey}"), Some(b"\xa0".to_vec()))).to_vec());
    assert_eq!(home.page("com.example.large", "&reverse=true"), (vec![], Some("e".to_string())));
    assert_eq!(home.page("com.example.large", "&reverse=true&cursor=e").0, ["f"]);
}

/// Counts what each thread has allocated, to see what an answer takes while it is made and while somebody reads it.
struct Counting;

thread_local! {
    pub static HELD: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
    static MOST_HELD: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// Nothing but one test has blocks of this size, and there are so many of them now, whatever thread has them.
pub const ODD: usize = 123_457;
pub static ODD_ONES: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

fn count_odd(size: usize, change: isize) {
    if size == ODD {
        ODD_ONES.fetch_add(change, std::sync::atomic::Ordering::SeqCst);
    }
}

fn count(bytes: isize) {
    let held = HELD.get() + bytes;
    HELD.set(held);
    MOST_HELD.set(MOST_HELD.get().max(held));
}

unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        count(layout.size() as isize);
        count_odd(layout.size(), 1);
        unsafe { std::alloc::System.alloc(layout) }
    }

    unsafe fn dealloc(&self, place: *mut u8, layout: std::alloc::Layout) {
        count(-(layout.size() as isize));
        count_odd(layout.size(), -1);
        unsafe { std::alloc::System.dealloc(place, layout) }
    }
}

/// The answer to a request that needs nothing but memory, what it takes up, and the most that making it took.
#[track_caller]
fn weigh(home: &Home, ask: &Ask) -> (Vec<u8>, usize, usize) {
    let mut job = ask.job();
    let before = HELD.get();
    MOST_HELD.set(before);
    let Step::Answer(response) = job.run(&home.world.server, Reads::Wait) else { panic!("it is no answer") };
    let most = MOST_HELD.get() - before;
    let http::Body::Bytes(bytes) = response.body else { panic!("it isn't in memory") };
    let held = bytes.capacity();
    (bytes, held, most as usize)
}

/// The largest record that a client can send: with it, the body of its request has all bytes that it may have.
fn largest(home: &Home, collection: &str, rkey: &str) -> String {
    let record = |size: usize| format!(r#"{{"$type":"{collection}","x":"{}"}}"#, "x".repeat(size));
    let body = |record: &str| format!(r#"{{"repo":"{}","collection":"{collection}","rkey":"{rkey}","record":{record}}}"#, home.did);
    record(1_000_000 - body(&record(0)).len())
}

const MEGABYTE: usize = 1 << 20;

#[test]
fn a_page_has_a_megabyte_at_most() {
    let home = Home::new();
    // 14 of the largest, and others between them, of sizes that fill a page in every way
    let mut all = Vec::new();
    for i in 0..14 {
        let rkey = format!("{i:02}-0");
        let record = largest(&home, NOTE, &rkey);
        home.create(NOTE, &rkey, &record).ok();
        all.push(rkey);
        for (n, size) in [10, 300_000, 500_000, 40_000 * (i % 7)].into_iter().enumerate() {
            let rkey = format!("{i:02}-{}", n + 1);
            home.create(NOTE, &rkey, &note(&format!(r#","x":"{}""#, "x".repeat(size)))).ok();
            all.push(rkey);
        }
    }
    for rest in ["", "&reverse=true"] {
        let mut seen = Vec::new();
        let mut cursor = String::new();
        loop {
            let query = format!("repo={}&collection={NOTE}&limit=100{rest}{cursor}", home.did);
            let (bytes, held, most) = weigh(&home, &Ask::get("com.atproto.repo.listRecords", &query));
            assert!(bytes.len() <= MEGABYTE + 1000 && held <= MEGABYTE + 1000, "{} bytes, {held} held", bytes.len());
            // The page and its copy when it grows, and the records one by one. All of these together have 26 MB.
            assert!(most < 8 * MEGABYTE, "it took {most}");
            let page = json::parse(&bytes, &cbor::Limits::RECORD).unwrap_or_else(|_| panic!("no JSON"));
            let Some(Json::Array(records)) = dig(&page, "records") else { panic!("no records") };
            seen.extend(records.iter().map(|record| dig(record, "uri").unwrap().text().unwrap().rsplit('/').next().unwrap().to_string()));
            let Some(next) = dig(&page, "cursor") else { break };
            assert_eq!(next.text().unwrap(), seen.last().unwrap());
            cursor = format!("&cursor={}", next.text().unwrap());
        }
        if rest.is_empty() {
            seen.reverse();
        }
        assert_eq!(seen, all);
    }
}

/// Numbers can be written shorter than we write them, so a record can have more JSON than its request had.
#[test]
fn a_record_that_is_larger_than_a_page_is_one() {
    let home = Home::new();
    let numbers = note(&format!(r#","x":[{}1]"#, format!("[{}1],", "1e15,".repeat(9_990)).repeat(19)));
    for rkey in ["a", "c"] {
        home.create(NOTE, rkey, &note("")).ok();
    }
    home.create(NOTE, "b", &numbers).ok();
    let ask = |cursor: &str| {
        let query = format!("repo={}&collection={NOTE}&reverse=true{cursor}", home.did);
        weigh(&home, &Ask::get("com.atproto.repo.listRecords", &query))
    };
    let (bytes, held, _) = ask("");
    assert!(String::from_utf8(bytes).unwrap().ends_with(r#""cursor":"a"}"#));
    // It was made and taken away again, and doesn't stay behind the page.
    assert!(held < 1000, "{held}");
    let (bytes, held, most) = ask("&cursor=a");
    assert!(bytes.len() > 3 * MEGABYTE && bytes.ends_with(br#""cursor":"b"}"#));
    println!("a record of {} bytes of JSON: {held} held, {most} at most", bytes.len());
    assert!(String::from_utf8(ask("&cursor=b").0).unwrap().ends_with(r#""cursor":"c"}"#));
}

#[test]
fn describe_repo_names_the_collections() {
    let home = Home::new();
    let describe = |repo: &str| home.world.ask(&Ask::get("com.atproto.repo.describeRepo", &format!("repo={repo}")));
    let empty = describe(&home.did).ok();
    assert_eq!(empty.at("handle"), "alice.pds.test");
    assert_eq!(empty.at("handleIsCorrect"), "true");
    assert_eq!(empty.at("didDoc/id"), home.did);
    assert!(empty.text().contains(r#""collections":[]"#));
    for collection in ["com.example.note.more", NOTE, "com.example.note-s.x", PROFILE] {
        for rkey in ["self", "a", "~"] {
            let body = format!(r#""collection":"{collection}","rkey":"{rkey}","validate":false,"record":{{}}"#);
            home.write("createRecord", &body).ok();
        }
    }
    let text = describe("alice.pds.test").ok().text();
    let names = r#""collections":["app.bsky.actor.profile","com.example.note","com.example.note-s.x","com.example.note.more"]"#;
    assert!(text.contains(names), "{text}");
    home.change(|account| account.handle = "alicia.pds.test".into());
    assert_eq!(describe(&home.did).ok().at("handleIsCorrect"), "false");
    describe("did:plc:aaaaaaaaaaaaaaaaaaaaaaaa").is(400, "RepoNotFound", "Could not find repo for DID: did:plc:aaaaaaaaaaaaaaaaaaaaaaaa");
    home.change(|account| account.deactivated = Some(1));
    describe(&home.did).is(400, "RepoDeactivated", &format!("Repo has been deactivated: {}", home.did));
}

/// More collections than an event loop looks for by itself
#[test]
fn a_repo_with_many_collections() {
    let home = Home::new();
    for start in 0..3 {
        let all: Vec<String> = (0..200).map(|i| create(&format!("com.example.c{}", 1000 + start * 200 + i), "a", "{}")).collect();
        home.apply(&all, "").ok();
    }
    let ask = Ask::get("com.atproto.repo.describeRepo", &format!("repo={}", home.did));
    assert!(matches!(ask.job().run(&home.world.server, Reads::Cached), Step::Cold));
    let reply = home.world.ask(&ask).ok();
    assert_eq!(reply.at("collections/599"), "com.example.c1599");
}

/// Its lexicon has no cursor, so what is beyond the limit is left out.
#[test]
fn describe_repo_has_a_limit() {
    let home = Home::new();
    // The longest names that there can be, with 317 characters
    let part = "a".repeat(63);
    let name = |i: usize| format!("{part}.{part}.{part}.{}.x{i:060}", "b".repeat(63));
    assert_eq!(name(0).len(), 317);
    for start in 0..11 {
        let all: Vec<String> = (0..200).map(|i| create(&name(start * 200 + i), "a", "{}")).collect();
        home.apply(&all, "").ok();
    }
    let (bytes, held, _) = weigh(&home, &Ask::get("com.atproto.repo.describeRepo", &format!("repo={}", home.did)));
    assert!(bytes.len() < MEGABYTE && held < 2 * MEGABYTE, "{} bytes, {held} held", bytes.len());
    let answer = json::parse(&bytes, &cbor::Limits::RECORD).unwrap_or_else(|_| panic!("no JSON"));
    let Some(Json::Array(names)) = dig(&answer, "collections") else { panic!("no collections") };
    let names: Vec<&str> = names.iter().map(|name| name.text().unwrap()).collect();
    assert_eq!(names, (0..2000).map(name).collect::<Vec<_>>());
}
