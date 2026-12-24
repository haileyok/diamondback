//! Drives a job one step at a time, so that a test can get in between, and a PLC directory that checks what it is sent.

use crate::world::{Ask, Reply, World, dig, document, encoded, now_ms, reply};
use cbor::{Cid, Codec, Limits, Value};
use curve::{Curve, PublicKey, SecretKey};
use json::Json;
use server::{Failure, Fetched, Hashed, Hashing, Job, Question, Step};
use store::{Batch, Reads};

/// What a job waits for.
#[derive(Clone, PartialEq, Debug)]
pub enum Stop {
    Cold,
    Make,
    /// Against this stored value.
    Check(String),
    Fetch(Question),
    /// Room in the store.
    Later,
}

/// What it gets.
pub enum Act {
    /// What it asked for.
    Go,
    /// Nothing, as when there is no room for it.
    Refuse,
    /// This answer instead, whatever others would say.
    Answer(Result<Fetched, Failure>),
}

pub struct Walk {
    pub reply: Reply,
    pub stops: Vec<Stop>,
}

impl Stop {
    /// In a word, as `POST plc.test`.
    pub fn name(&self) -> String {
        match self {
            Stop::Cold => "cold".into(),
            Stop::Make => "make".into(),
            Stop::Check(_) => "check".into(),
            Stop::Later => "later".into(),
            Stop::Fetch(question) => {
                let host = question.url.split('/').nth(2).unwrap_or("");
                format!("{} {host}", if question.is_post { "POST" } else { "GET" })
            }
        }
    }

    pub fn is_post(&self) -> bool {
        matches!(self, Stop::Fetch(question) if question.is_post)
    }
}

impl Walk {
    pub fn names(&self) -> Vec<String> {
        self.stops.iter().map(Stop::name).collect()
    }

    pub fn posts(&self) -> Vec<Question> {
        let posts = self.stops.iter().filter(|stop| stop.is_post());
        posts.map(|stop| if let Stop::Fetch(question) = stop { question.clone() } else { unreachable!() }).collect()
    }
}

/// Runs a request to its end. Its passwords are hashed by `quick_hash`, so `World::ask` can't check them. `each` is asked at each
/// stop, with its number, and may do something to the world first.
#[track_caller]
pub fn walk<F: FnMut(usize, &Stop) -> Act>(world: &World, ask: &Ask, each: F) -> Walk {
    walk_job(world, &mut ask.job(), each)
}

#[track_caller]
pub fn walk_job<F: FnMut(usize, &Stop) -> Act>(world: &World, job: &mut Job, mut each: F) -> Walk {
    let mut stops: Vec<Stop> = Vec::new();
    let mut step = world.run(job, Reads::Cached);
    for number in 0..100 {
        let stop = match step {
            Step::Answer(response) => return Walk { reply: reply(response), stops },
            Step::Commit(_, response) => {
                job.clean(&world.server);
                return Walk { reply: reply(response), stops };
            }
            _ => stop_of(&step),
        };
        let act = each(number, &stop);
        stops.push(stop);
        step = match act {
            Act::Refuse => match job.refuse(&world.server) {
                // It can do without.
                Step::Again => world.run(job, Reads::Wait),
                step => step,
            },
            act => {
                let reads = give(world, job, step, act);
                world.run(job, reads)
            }
        };
    }
    panic!("a job never ended: {:?}", stops);
}

/// Runs a job for which nobody has an answer, whatever it asks, to the end of a run that asks nothing.
pub fn alone(server: &server::Server, job: &mut Job) -> Step {
    loop {
        match job.run(server, Reads::Wait) {
            Step::Fetch(question) => job.fetched(question, Err(Failure::Other)),
            step => return step,
        }
    }
}

/// A job that got everything that it asked for, `count` times. What it does with the last is still to come.
#[track_caller]
pub fn ready(world: &World, ask: &Ask, count: usize) -> Job {
    let mut job = ask.job();
    let mut reads = Reads::Cached;
    for _ in 0..count {
        let step = world.run(&mut job, reads);
        reads = give(world, &mut job, step, Act::Go);
    }
    assert!(reads == Reads::Cached);
    job
}

#[track_caller]
fn stop_of(step: &Step) -> Stop {
    match step {
        Step::Cold => Stop::Cold,
        Step::Hash(Hashing::Make { .. }) => Stop::Make,
        Step::Hash(Hashing::Check { stored, .. }) => Stop::Check(stored.clone()),
        Step::Fetch(question) | Step::Publish(_, question) => Stop::Fetch(question.clone()),
        Step::Later(_) => Stop::Later,
        Step::Answer(_) | Step::Commit(..) => panic!("the job is done"),
        Step::Pass(_) => panic!("a job is passed on"),
        Step::Join(name) => panic!("somebody else is at {name}"),
        Step::Keep | Step::Receive | Step::Append | Step::File | Step::Queue(_) | Step::Bring(..) | Step::Again | Step::Exit => panic!("a job wants to keep a blob or a large body, has more than one batch, or the store is closed"),
    }
}

/// Gives a job what it asks for, and says how it may read then.
#[track_caller]
pub fn give(world: &World, job: &mut Job, step: Step, act: Act) -> Reads {
    match (step, act) {
        (Step::Cold | Step::Later(_), Act::Go) => return Reads::Wait,
        (Step::Fetch(question) | Step::Publish(_, question), Act::Answer(answer)) => {
            world.net.lock().unwrap().asked.push(format!("answered {}", question.url));
            job.fetched(question, answer);
        }
        (Step::Fetch(question) | Step::Publish(_, question), Act::Go) => {
            let answer = answer(world, &question);
            job.fetched(question, answer);
        }
        (Step::Hash(question), Act::Go) => {
            let hashed = match &question {
                Hashing::Make { password, salt } => Hashed::Made(quick_hash(password, salt)),
                Hashing::Check { password, stored } => Hashed::Checked(is_password(password, stored)),
            };
            job.hashed(question, hashed);
        }
        _ => panic!("only a question can be answered"),
    }
    Reads::Cached
}

/// What a password's row looks like, without the time that a real one takes.
pub fn quick_hash(password: &str, salt: &[u8; 16]) -> String {
    let digest = hash::sha256(&[salt.as_slice(), password.as_bytes()].concat());
    let hex = |bytes: &[u8]| bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    format!("{}:{}", hex(salt), hex(&digest).repeat(2))
}

fn is_password(password: &str, stored: &str) -> bool {
    let mut salt = [0u8; 16];
    for (at, byte) in salt.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&stored[2 * at..2 * at + 2], 16).unwrap();
    }
    quick_hash(password, &salt) == stored
}

pub fn fetched(status: u16, body: &str) -> Result<Fetched, Failure> {
    Ok(Fetched { status, mime: "application/json".to_string(), etag: String::new(), body: body.as_bytes().to_vec(), at: now_ms() })
}

// ---- Others' servers

/// As `Net` answers, but the directory looks at what it gets: a first or a last operation that the real one would refuse fails the test, and any other
/// is refused as there, since a client may have made it.
pub fn answer(world: &World, question: &Question) -> Result<Fetched, Failure> {
    let mut net = world.net.lock().unwrap();
    net.asked.push(format!("{} {}", if question.is_post { "POST" } else { "GET" }, question.url));
    if let Some(file) = net.files.get(&question.url) {
        return Ok(Fetched { status: 200, mime: String::new(), etag: String::new(), body: file.clone(), at: now_ms() - net.age });
    }
    if let Some(page) = net.pages.get(&question.url) {
        assert!(!question.is_post || question.url == "http://egress/mail", "something was sent to {}", question.url);
        let (status, body) = page.clone()?;
        return fetched(status, &body);
    }
    if let Some(answered) = net.yubico.answer(&question.url) {
        let (status, body) = answered?;
        return fetched(status, &body);
    }
    if let Some((status, body)) = net.aside(question) {
        let mut answer = fetched(status, &body);
        // Like the real one, which names the last operation by its CID.
        if let (Ok(answer), true, Ok(last)) = (&mut answer, status == 200 && question.url.ends_with("/log/last"), json::parse(body.as_bytes(), &Limits::RECORD)) {
            answer.etag = format!("\"{}\"", cid_of(&last));
        }
        return answer;
    }
    let Some(did) = question.url.strip_prefix("https://plc.test/") else { return Err(Failure::NoSuchName) };
    assert!(!did.contains(':'));
    let did = did.replace("%3A", ":");
    let known = net.plc.entry(did.clone()).or_default();
    if question.is_post {
        assert!(question.headers.contains(&("Content-Type".into(), "application/json".into())));
        let operation = json::parse(&question.body, &Limits::RECORD).unwrap_or_else(|_| panic!("not JSON"));
        if !known.is_empty() && kind_of(&operation) == "plc_operation" {
            if let Err(message) = check_update(known, &operation) {
                return fetched(400, &format!(r#"{{"message":"{message}"}}"#));
            }
        } else {
            check_operation(&did, known, &operation);
        }
        if let Some(last) = known.last() {
            assert!(question.headers.contains(&("If-Match".into(), format!("\"{}\"", cid_of(last)))));
        }
        known.push(operation);
        return fetched(200, "");
    }
    match known.last() {
        Some(last) if kind_of(last) == "plc_operation" => fetched(200, &document(&did, last)),
        Some(_) => fetched(410, r#"{"message":"DID not available"}"#),
        None => fetched(404, r#"{"message":"DID not registered"}"#),
    }
}

fn kind_of(operation: &Json) -> String {
    text(operation, "type")
}

#[track_caller]
pub fn text(json: &Json, path: &str) -> String {
    match dig(json, path) {
        Some(Json::Text(text)) => text,
        _ => panic!("no text at {path}"),
    }
}

fn value_of(operation: &Json) -> Value {
    json::to_value(operation).unwrap_or_else(|_| panic!("not in the data model"))
}

pub fn cid_of(operation: &Json) -> String {
    Cid::of(Codec::DagCbor, &encoded(&value_of(operation))).to_text()
}

/// What the directory asks of an operation that changes a DID which it has: the right one before it, and the signature of a key that this one names.
pub fn check_update(known: &[Json], operation: &Json) -> Result<(), String> {
    let Json::Object(members) = operation else { panic!("not an object") };
    let mut names: Vec<&str> = members.iter().map(|member| member.0.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["alsoKnownAs", "prev", "rotationKeys", "services", "sig", "type", "verificationMethods"]);
    let last = known.last().unwrap();
    if operation.get("prev") != Some(&Json::Text(cid_of(last))) || kind_of(last) != "plc_operation" {
        return Err("Operations not correctly ordered".into());
    }
    if is_signed(operation, last) { Ok(()) } else { Err("Invalid signature on op".into()) }
}

/// Whether one of the rotation keys of `last` signed it.
fn is_signed(operation: &Json, last: &Json) -> bool {
    let Value::Map(mut members) = value_of(operation) else { unreachable!() };
    members.retain(|member| member.0 != "sig");
    let digest = hash::sha256(&encoded(&Value::Map(members)));
    let signature: [u8; 64] = base64url_bytes(&text(operation, "sig")).try_into().unwrap();
    let Some(Json::Array(keys)) = last.get("rotationKeys") else { panic!("no rotation keys") };
    assert!(!keys.is_empty() && keys.len() <= 5);
    keys.iter().any(|key: &Json| PublicKey::from_did_key(key.text().unwrap()).unwrap().verify(&digest, &signature))
}

/// `operation` with other members, signed by this key.
pub fn signed_anew(operation: &Json, changes: &[(&str, Json)], key: &SecretKey) -> Json {
    let Json::Object(members) = operation else { panic!("not an object") };
    let mut members: Vec<(String, Json)> = members.iter().filter(|member| member.0 != "sig").cloned().collect();
    for (name, value) in changes {
        members.retain(|member| member.0 != *name);
        members.push((name.to_string(), value.clone()));
    }
    let digest = hash::sha256(&encoded(&value_of(&Json::Object(members.clone()))));
    members.push(("sig".into(), Json::Text(base64url(&key.sign(&digest)))));
    Json::Object(members)
}

/// What `known`, the DID's operations so far, and the DID itself ask of a first or a last one.
pub fn check_operation(did: &str, known: &[Json], operation: &Json) {
    let Json::Object(members) = operation else { panic!("not an object") };
    let mut names: Vec<&str> = members.iter().map(|member| member.0.as_str()).collect();
    names.sort_unstable();
    let last = match known.last() {
        Some(last) => {
            assert_eq!(kind_of(operation), "plc_tombstone", "a DID that is there is changed");
            assert_eq!(kind_of(last), "plc_operation", "a DID that ended is changed");
            assert_eq!(names, ["prev", "sig", "type"]);
            assert_eq!(text(operation, "prev"), cid_of(last));
            last
        }
        None => {
            assert_eq!(kind_of(operation), "plc_operation");
            assert_eq!(names, ["alsoKnownAs", "prev", "rotationKeys", "services", "sig", "type", "verificationMethods"]);
            assert!(operation.get("prev") == Some(&Json::Null));
            let digest = hash::sha256(&encoded(&value_of(operation)));
            assert_eq!(did, format!("did:plc:{}", &base32(&digest)[..24]));
            operation
        }
    };
    assert!(is_signed(operation, last), "no rotation key signed the operation");
}

/// Bits in groups of `width`, as letters.
fn grouped(bytes: &[u8], width: usize, letters: &[u8]) -> String {
    let bits: Vec<u8> = bytes.iter().flat_map(|byte| (0..8).rev().map(move |at| byte >> at & 1)).collect();
    let value = |group: &[u8]| (0..width).fold(0, |sum, at| sum * 2 + *group.get(at).unwrap_or(&0) as usize);
    bits.chunks(width).map(|group| letters[value(group)] as char).collect()
}

pub fn base32(bytes: &[u8]) -> String {
    grouped(bytes, 5, b"abcdefghijklmnopqrstuvwxyz234567")
}

const BASE64URL: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub fn base64url(bytes: &[u8]) -> String {
    grouped(bytes, 6, BASE64URL)
}

#[track_caller]
pub fn base64url_bytes(text: &str) -> Vec<u8> {
    let bits: Vec<u8> = text
        .bytes()
        .map(|letter| BASE64URL.iter().position(|known| *known == letter).expect("a letter of base64url"))
        .flat_map(|value| (0..6).rev().map(move |at| (value >> at & 1) as u8))
        .collect();
    bits.chunks_exact(8).map(|bits| bits.iter().fold(0, |sum, bit| sum * 2 + bit)).collect()
}

// ---- Somebody who lives elsewhere

/// A DID that its owner brings, with the key in its document.
pub struct Stranger {
    pub did: String,
    pub key: SecretKey,
}

impl Stranger {
    /// Puts the document where it is looked for.
    pub fn new(world: &World, name: &str) -> Stranger {
        let digest = hash::sha256(name.as_bytes());
        let stranger = Stranger { did: format!("did:plc:{}", &base32(&digest)[..24]), key: SecretKey::from_bytes(Curve::K256, &digest).unwrap() };
        let key = stranger.key.public().to_did_key();
        let body = format!(
            r##"{{"id":"{0}","alsoKnownAs":["at://{name}.example.zz"],"verificationMethod":[{{"id":"{0}#atproto","type":"Multikey","controller":"{0}","publicKeyMultibase":"{1}"}}]}}"##,
            stranger.did,
            key.strip_prefix("did:key:").unwrap(),
        );
        world.net.lock().unwrap().pages.insert(stranger.url(), Ok((200, body)));
        stranger
    }

    /// One whose account is here.
    pub fn resident(world: &World, name: &str) -> Stranger {
        let stranger = Stranger::new(world, name);
        settle_in(world, &stranger.did);
        stranger
    }

    pub fn url(&self) -> String {
        format!("https://plc.test/{}", self.did.replace(':', "%3A"))
    }

    /// A token for one method of ours.
    pub fn token(&self, method: &str) -> String {
        self.token_for("did:web:pds.test", method)
    }

    /// The same for somebody else.
    pub fn token_for(&self, audience: &str, method: &str) -> String {
        let claims = format!(
            r#"{{"iss":"{}","aud":"{audience}","exp":{},"iat":{},"lxm":"{method}","jti":"x"}}"#,
            self.did,
            now_ms() / 1000 + 60,
            now_ms() / 1000,
        );
        let Ok(claims) = json::parse(claims.as_bytes(), &Limits::RECORD) else { unreachable!() };
        token::sign_service(&self.key, &claims)
    }
}

/// Gives a DID an account without a repository, unless it has one.
pub fn settle_in(world: &World, did: &str) {
    if world.server.store.account(did).is_some() {
        return;
    }
    let number = world.server.store.reserve_account();
    let account = server::Account {
        handle: format!("resident{number}.pds.test"),
        email: None,
        created: 1,
        confirmed: None,
        deactivated: None,
        delete_after: None,
        takedown: None,
        no_invites: false,
        invite: None,
        epoch: 0,
        wants_code: false,
        readdressed: None,
        looked: None,
    };
    let batch = store::Batch {
        expect: Vec::new(),
        accounts: vec![(number, did.to_string())],
        commits: Vec::new(),
        meta: vec![(number, b"a/".to_vec(), Some(account.write()))],
        deletions: Vec::new(),
        events: Vec::new(),
    };
    assert!(world.server.store.submit(batch).is_ok());
}

/// What the row of a handle or an address says that somebody else has.
pub fn somebodys(world: &World) -> Vec<u8> {
    let did = "did:plc:somebody";
    settle_in(world, did);
    [&world.server.store.account(did).unwrap().to_be_bytes()[..], did.as_bytes()].concat()
}

// ---- Rows

/// Changes rows of one owner behind the server's back.
pub fn put(world: &World, owner: u32, rows: Vec<(Vec<u8>, Option<Vec<u8>>)>) {
    let meta = rows.into_iter().map(|(key, value)| (owner, key, value)).collect();
    let batch = Batch { expect: Vec::new(), accounts: Vec::new(), commits: Vec::new(), meta, deletions: Vec::new(), events: Vec::new() };
    assert!(world.server.store.submit(batch).is_ok());
}

pub fn row(world: &World, owner: u32, key: &[u8]) -> Option<Vec<u8>> {
    world.server.store.view(owner, Reads::Wait)?.meta(key).unwrap()
}

/// All rows of an owner whose keys start like this.
pub fn rows(world: &World, owner: u32, start: &str) -> Vec<(String, Vec<u8>)> {
    let all = world.server.store.view(owner, Reads::Wait).unwrap().scan_meta(start.as_bytes(), None, 100_000).unwrap();
    all.into_iter().map(|(key, value)| (String::from_utf8(key).unwrap(), value)).collect()
}

/// Changes the account row of a DID.
#[track_caller]
pub fn change<F: FnOnce(&mut server::Account)>(world: &World, did: &str, change: F) {
    let number = world.server.store.account(did).unwrap();
    let mut account = server::Account::read(&row(world, number, b"a/").unwrap()).unwrap();
    change(&mut account);
    put(world, number, vec![(b"a/".to_vec(), Some(account.write()))]);
}
