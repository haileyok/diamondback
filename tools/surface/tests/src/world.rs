//! A server without sockets: jobs are driven by hand, and other servers are functions.

use crate::yubikeys::cloud::Cloud;
use curve::{Curve, SecretKey};
use http::{Body, ClientLimits, ClientRequest, Head, Headers, Method, Next, Response, Waker};
use json::Json;
use lexicon::Lexicons;
use server::{Asked, Called, Config, Failure, Fetched, Hashed, Hashing, Job, Passage, Question, Queued, Route, Sent, Server, Service, Step, Verb, route_for};
use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use store::{Reads, Store};

pub struct World {
    pub server: Arc<Server>,
    pub net: Mutex<Net>,
    folder: PathBuf,
    /// The blobs of all accounts are in its folder, and not only their rows in the store.
    pub has_files: bool,
}

/// What is out there.
#[derive(Default)]
pub struct Net {
    /// Each question that was asked, as `POST https://plc.test/did%3Aplc%3A...`.
    pub asked: Vec<String>,
    /// The operations that the PLC directory took, by DID, as JSON.
    pub plc: BTreeMap<String, Vec<Json>>,
    /// Answers by URL. What isn't here is a name that doesn't exist.
    pub pages: HashMap<String, Result<(u16, String), Failure>>,
    /// Those that aren't texts, all with 200.
    pub files: HashMap<String, Vec<u8>>,
    /// The types of those that aren't JSON, or say so in another way.
    pub mimes: HashMap<String, String>,
    /// Every question from this one on (counted from 0) fails.
    pub fails_from: Option<usize>,
    /// Hashes are refused, as when their lane is full.
    pub no_hashes: bool,
    /// How long ago the answers came, in milliseconds.
    pub age: u64,
    /// What was given to the egress proxy to send: `{from, to, subject, text}`.
    pub mails: Vec<Json>,
    /// Those who want to hear of writes in spaces, by where they are: `https://syncer.zz`. They confirm whatever they are asked.
    pub syncers: Vec<String>,
    /// Who says what the codes of YubiKeys are worth.
    pub yubico: Cloud,
    /// What they heard, by URL, and who said it if there was a token.
    pub told: Vec<(String, Json, Option<String>)>,
}

/// A request that a test sends.
#[derive(Clone)]
pub struct Ask {
    pub nsid: String,
    pub query: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    /// An address of the client.
    pub ip: String,
}

pub struct Reply {
    pub status: u16,
    pub headers: Headers,
    pub body: Vec<u8>,
}

/// What http makes of an address.
pub fn client(ip: &str) -> IpAddr {
    http::standin_client(ip.parse().unwrap())
}

impl Ask {
    /// `query` is as in a URL, without any escapes.
    pub fn get(nsid: &str, query: &str) -> Ask {
        let pairs = query.split('&').filter(|pair| !pair.is_empty());
        let query = pairs.map(|pair| pair.split_once('=').unwrap_or((pair, ""))).map(|(k, v)| (k.into(), v.into())).collect();
        Ask { nsid: nsid.into(), query, headers: Vec::new(), body: None, ip: "192.0.2.1".into() }
    }

    pub fn post(nsid: &str, body: &str) -> Ask {
        let mut ask = Ask::get(nsid, "").header("Content-Type", "application/json");
        ask.body = Some(body.as_bytes().to_vec());
        ask
    }

    /// Without a body.
    pub fn poke(nsid: &str) -> Ask {
        let mut ask = Ask::get(nsid, "");
        ask.body = Some(Vec::new());
        ask
    }

    pub fn upload(nsid: &str, mime: &str, bytes: &[u8]) -> Ask {
        let mut ask = Ask::get(nsid, "").header("Content-Type", mime);
        ask.body = Some(bytes.to_vec());
        ask
    }

    pub fn header(mut self, name: &str, value: &str) -> Ask {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub fn bearer(self, token: &str) -> Ask {
        self.header("Authorization", &format!("Bearer {token}"))
    }

    pub fn admin(self) -> Ask {
        // admin:admin-pass
        self.header("Authorization", "Basic YWRtaW46YWRtaW4tcGFzcw==")
    }

    pub fn job(&self) -> Job {
        self.job_of(route_for(&self.nsid))
    }

    /// The same if the method had this route.
    pub fn job_of(&self, route: &'static Route) -> Job {
        self.job_as(route, if route.verb == Verb::Post || self.body.is_some() { Method::Post } else { Method::Get })
    }

    pub fn job_as(&self, route: &'static Route, method: Method) -> Job {
        let body = self.body.clone().unwrap_or_default();
        self.job_with(route, method, Some(body.len()).filter(|length| *length > 0), Sent::Whole(body))
    }

    /// One whose body is still to come. `length`: what its head says of that.
    pub fn coming(&self, length: Option<usize>, body: http::Incoming) -> Job {
        self.job_with(route_for(&self.nsid), Method::Post, length, Sent::Coming(body))
    }

    fn job_with(&self, route: &'static Route, method: Method, length: Option<usize>, body: Sent) -> Job {
        let mut headers = Headers::new();
        for (name, value) in &self.headers {
            assert!(headers.add(name, value));
        }
        match length {
            Some(length) => assert!(headers.add("Content-Length", &length.to_string())),
            None if matches!(body, Sent::Coming(_)) => assert!(headers.add("Transfer-Encoding", "chunked")),
            None => {}
        }
        let query: Vec<String> = self.query.iter().map(|(key, value)| format!("{key}={value}")).collect();
        // One of OAuth's has its path for a name.
        let path = if self.nsid.starts_with('/') { self.nsid.clone() } else { format!("/xrpc/{}", self.nsid) };
        let client = self.client();
        let head = Head {
            method,
            target: if query.is_empty() { path.clone() } else { format!("{path}?{}", query.join("&")) },
            path,
            query: self.query.clone(),
            headers,
            peer: "127.0.0.1:1234".parse().unwrap(),
            client: Some(client),
            upgrades: false,
            note: OnceLock::new(),
        };
        Job::new(Asked { route, head, body, client })
    }

    pub fn client(&self) -> IpAddr {
        client(&self.ip)
    }
}

impl Reply {
    #[track_caller]
    pub fn json(&self) -> Json {
        match json::parse(&self.body, &cbor::Limits { depth: 200, items: 1 << 20 }) {
            Ok(json) => json,
            Err(_) => panic!("{} isn't JSON: {}", self.status, String::from_utf8_lossy(&self.body)),
        }
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// A text in the answer, by names divided by `/`. A number is an index.
    #[track_caller]
    pub fn at(&self, path: &str) -> String {
        match dig(&self.json(), path) {
            Some(Json::Text(text)) => text,
            Some(Json::Bool(flag)) => flag.to_string(),
            Some(Json::Number(number)) => number,
            Some(Json::Null) => "null".into(),
            Some(_) => panic!("{path} isn't a text in {}", self.text()),
            None => panic!("no {path} in {}: {}", self.status, self.text()),
        }
    }

    pub fn has(&self, path: &str) -> bool {
        dig(&self.json(), path).is_some()
    }

    /// An answer of 200, or the test fails with what came.
    #[track_caller]
    pub fn ok(self) -> Reply {
        assert_eq!(self.status, 200, "{}", self.text());
        self
    }

    /// The status, name and message of an error.
    #[track_caller]
    pub fn is(&self, status: u16, name: &str, message: &str) {
        assert_eq!((self.status, self.at("error").as_str(), self.at("message").as_str()), (status, name, message));
    }
}

pub fn dig(json: &Json, path: &str) -> Option<Json> {
    let mut here = json.clone();
    for name in path.split('/').filter(|name| !name.is_empty()) {
        here = match &here {
            Json::Array(items) => items.get(name.parse::<usize>().ok()?)?.clone(),
            Json::Object(_) => here.get(name)?.clone(),
            _ => return None,
        };
    }
    Some(here)
}

static WORLDS: AtomicU32 = AtomicU32::new(0);

impl World {
    pub fn new() -> World {
        World::with(|_| ())
    }

    pub fn with(change: impl FnOnce(&mut Config)) -> World {
        let mut world = World::over(Store::standin(), change);
        world.has_files = true;
        world
    }

    /// A server that starts with what is in this store.
    pub fn over(store: Store, change: impl FnOnce(&mut Config)) -> World {
        let number = WORLDS.fetch_add(1, Ordering::Relaxed);
        let folder = std::env::temp_dir().join(format!("diamondback-{}-{number}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut config = Config {
            hostname: "pds.test".into(),
            hostnames_before: Vec::new(),
            did: "did:web:pds.test".into(),
            url: "https://pds.test".into(),
            handle_domains: vec![".pds.test".into()],
            admin_password: "admin-pass".into(),
            session_secret: b"a secret of the tests".to_vec(),
            rotation_key: SecretKey::from_bytes(Curve::K256, &[7; 32]).unwrap(),
            rotation_keys_before: Vec::new(),
            recovery_key: None,
            plc_url: "https://plc.test".into(),
            plc_writes: true,
            plc_operations_an_hour: None,
            end_dids: Vec::new(),
            invite_required: false,
            agent_principals: Vec::new(),
            agents_an_hour: 120,
            account_data: 3_000_000_000,
            blob_limit: 100_000,
            pass_limit: 1 << 20,
            account_blobs: None,
            blobs: folder.join("blobs"),
            keep_free: 0,
            mail_from: Some("pds@pds.test".into()),
            appview: None,
            appview_images: None,
            moderation: None,
            reports: None,
            lookups_accounts_only: false,
            any_service: false,
            crawlers: Vec::new(),
            announce: 15_000,
            contact_email: None,
            privacy_url: None,
            terms_url: None,
            has_rate_limits: false,
            has_oauth: false,
            yubico: None,
            has_spaces: true,
            has_pulls: true,
            oauth_apps: None,
            oauth_refused: Vec::new(),
            documents_in_sessions: true,
            backfill_ms: 24 * 60 * 60 * 1000,
            tail_bytes: 192 << 20,
            egress: "127.0.0.1:9".parse().unwrap(),
        };
        change(&mut config);
        World {
            server: Arc::new(Server::new(config, store, Lexicons::builtin())),
            net: Mutex::new(Net::default()),
            folder,
            has_files: false,
        }
    }

    /// These may make accounts for agents from now on, and nobody else.
    pub fn trust(&mut self, dids: &[&str]) {
        Arc::get_mut(&mut self.server).unwrap().config.agent_principals = dids.iter().map(|did| did.to_string()).collect();
    }

    /// The process dies, and another one starts with what the store and the disk have.
    pub fn restart(&mut self, change: impl FnOnce(&mut Config)) {
        // A thread of the one that dies goes on here, and would remove what the next one is just writing.
        while self.server.files.is_sweeping() {
            std::thread::yield_now();
        }
        let store = std::mem::replace(&mut Arc::get_mut(&mut self.server).unwrap().store, Store::standin());
        let mut next = World::over(store, |config| {
            config.blobs = self.server.config.blobs.clone();
            change(config);
        });
        next.has_files = self.has_files;
        // The folder stays until the last of them has ended.
        std::mem::swap(&mut next.folder, &mut self.folder);
        std::mem::swap(&mut next, self);
    }

    pub fn ask(&self, ask: &Ask) -> Reply {
        self.finish(&mut ask.job(), Reads::Cached)
    }

    /// Runs a job to its end, as drive.rt does.
    pub fn finish(&self, job: &mut Job, first: Reads) -> Reply {
        match self.go(job, first) {
            Ok(reply) => reply,
            Err(_) => panic!("it is passed on to another server"),
        }
    }

    /// What another server gets for this request, or the answer if none does.
    pub fn pass(&self, ask: &Ask) -> Result<(ClientRequest, ClientLimits), Reply> {
        self.pass_job(&mut ask.job())
    }

    pub fn pass_job(&self, job: &mut Job) -> Result<(ClientRequest, ClientLimits), Reply> {
        match self.go(job, Reads::Cached) {
            Ok(reply) => Err(reply),
            Err(passage) => Ok(passage.request(job.take_body())),
        }
    }

    /// Runs a job as far as it goes, and fails if it writes something that rests on what may have changed since it looked.
    pub fn run(&self, job: &mut Job, reads: Reads) -> Step {
        let (step, batches) = store::standin_watch(|| job.run(&self.server, reads));
        crate::expected::check(job.asked().route.nsid, &batches);
        step
    }

    fn go(&self, job: &mut Job, first: Reads) -> Result<Reply, Box<Passage>> {
        let mut reads = first;
        for _ in 0..1000 {
            match self.run(job, reads) {
                Step::Answer(response) => {
                    job.clean(&self.server);
                    return Ok(reply(response));
                }
                Step::Commit(_, response) => {
                    job.clean(&self.server);
                    return Ok(reply(response));
                }
                Step::Cold => {
                    assert!(reads == Reads::Cached, "a run that may wait was cold");
                    reads = Reads::Wait;
                    continue;
                }
                Step::Again => {
                    reads = Reads::Wait;
                    continue;
                }
                Step::Later(pause) => {
                    std::thread::sleep(pause);
                    reads = Reads::Wait;
                    continue;
                }
                Step::Hash(question) => {
                    if self.net.lock().unwrap().no_hashes {
                        return Ok(self.refused(job));
                    }
                    let answer = match &question {
                        Hashing::Make { password, salt } => Hashed::Made(password::hash_password(password.as_bytes(), salt)),
                        Hashing::Check { password, stored } => {
                            Hashed::Checked(password::verify_password(password.as_bytes(), stored))
                        }
                    };
                    job.hashed(question, answer);
                    // The thread that did it goes on with the job.
                    reads = Reads::Wait;
                    continue;
                }
                Step::Fetch(question) | Step::Publish(_, question) => {
                    let answer = self.net.lock().unwrap().answer(&question);
                    job.fetched(question, answer);
                }
                Step::Keep => {
                    if !job.keep(&self.server) {
                        return Ok(self.refused(job));
                    }
                    reads = Reads::Wait;
                    continue;
                }
                Step::Receive => {
                    if let Err(fault) = job.receive(&self.server) {
                        let Step::Answer(response) = job.give_up(&self.server, fault) else { panic!("it wants something else") };
                        return Ok(reply(response));
                    }
                }
                Step::Queue(wanted) => {
                    // As the driver has it, but this thread waits.
                    let ((ticket, due), line) = (job.queues(&self.server.uploads), job.line());
                    let (sender, called) = std::sync::mpsc::channel();
                    let place = match self.server.uploads.join(wanted, Some(ticket), server::steady_ms(), || Box::new(move |called| drop(sender.send(called)))) {
                        Queued::Place(place) => Called::Place(place),
                        Queued::Full => Called::Over,
                        Queued::Waits => {
                            let uploads = self.server.uploads.clone();
                            line.into_iter().for_each(|line| line.when_broken(Box::new({ let uploads = uploads.clone(); move || uploads.leave(ticket) })));
                            called.recv_timeout(due.saturating_duration_since(std::time::Instant::now())).unwrap_or_else(|_| {
                                uploads.give_up(ticket);
                                called.recv().unwrap()
                            })
                        }
                    };
                    match place {
                        Called::Place(place) => job.has_got(place),
                        Called::Look => {}
                        Called::Over => return Ok(self.refused(job)),
                        Called::Gone => {
                            let Step::Answer(response) = job.is_cut(&self.server) else { panic!("it wants something else") };
                            return Ok(reply(response));
                        }
                    }
                    reads = Reads::Wait;
                    continue;
                }
                Step::File => {
                    if let Err(fault) = job.file(&self.server) {
                        let Step::Answer(response) = job.give_up(&self.server, fault) else { panic!("it wants something else") };
                        return Ok(reply(response));
                    }
                }
                Step::Append => {
                    if let Err(fault) = job.append(&self.server) {
                        let Step::Answer(response) = job.give_up(&self.server, fault) else { panic!("it wants something else") };
                        job.clean(&self.server);
                        return Ok(reply(response));
                    }
                }
                Step::Bring(question, _) => {
                    let answer = self.net.lock().unwrap().answer(&question);
                    let (answer, body, headers) = brought(answer);
                    job.brought(answer, body, &headers);
                }
                Step::Pass(passage) => return Err(passage),
                Step::Join(name) => panic!("somebody else is at {name}"),
                Step::Exit => panic!("the store is closed"),
            }
            reads = Reads::Cached;
        }
        panic!("a job never ended");
    }

    /// What the courier does until nothing is due any more: it sweeps, tells syncers of writes, and sends what has a row. Gives how many messages that were.
    pub fn deliver(&self) -> usize {
        self.deliver_at(now_ms())
    }

    /// The same at another time, for what is due only then. What is written goes by the clock, so of each row there is one try.
    pub fn deliver_at(&self, now: u64) -> usize {
        let (mut count, mut tried) = (0, Vec::new());
        for _ in 0..1000 {
            for (news, flight) in self.server.courier.next_news() {
                if let Some(question) = server::courier::question_of(&news) {
                    let _ = self.net.lock().unwrap().answer(&question);
                }
                self.server.courier.land(flight, true);
                count += 1;
            }
            let (mut messages, is_more) = server::courier::due(&self.server, now);
            messages.retain(|message| !tried.contains(message));
            if messages.is_empty() && !is_more {
                return count;
            }
            for message in messages {
                self.finish(&mut server::courier::job_of(&message), Reads::Wait);
                tried.push(message);
                count += 1;
            }
        }
        panic!("the courier never comes to an end")
    }

    /// Refuses what the job needs, and answers, which may take a tombstone first.
    pub fn refused(&self, job: &mut Job) -> Reply {
        match job.refuse(&self.server) {
            Step::Answer(response) => {
                job.clean(&self.server);
                reply(response)
            }
            Step::Fetch(question) => {
                let answer = self.net.lock().unwrap().answer(&question);
                job.fetched(question, answer);
                self.finish(job, Reads::Cached)
            }
            _ => panic!("a refusal needs something else"),
        }
    }

    /// The account's createAccount answer.
    #[track_caller]
    pub fn account(&self, name: &str) -> Reply {
        let body = format!(r#"{{"handle":"{name}.pds.test","email":"{name}@example.com","password":"{name}-pass"}}"#);
        self.ask(&Ask::post("com.atproto.server.createAccount", &body)).ok()
    }

    /// All events so far, as (kind, body).
    pub fn events(&self) -> Vec<(String, cbor::Value)> {
        self.events_after(store::Position(0))
    }

    pub fn events_after(&self, position: store::Position) -> Vec<(String, cbor::Value)> {
        let mut found = Vec::new();
        for (_, bytes) in self.server.store.events_after(position, usize::MAX, Reads::Wait).unwrap().events {
            // The header is a map of `t` and `op`, and its length is that of the kind and 8 bytes more.
            let length = (1..bytes.len()).find(|end| cbor::decode(&bytes[..*end], &cbor::Limits::RECORD).is_ok()).unwrap();
            let Some(cbor::Value::Text(kind)) = decode(&bytes[..length]).get("t").cloned() else { panic!("no kind") };
            found.push((kind, decode(&bytes[length..])));
        }
        found
    }
}

/// Two values are the same if these are.
pub fn encoded(value: &cbor::Value) -> Vec<u8> {
    let mut bytes = Vec::new();
    cbor::encode(value, &mut bytes);
    bytes
}

fn decode(bytes: &[u8]) -> cbor::Value {
    cbor::decode(bytes, &cbor::Limits::RECORD).unwrap_or_else(|_| panic!("not canonical: {bytes:02x?}"))
}

impl Drop for World {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            crate::spaces::whole::check(self);
        }
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

impl Net {
    pub fn answer(&mut self, question: &Question) -> Result<Fetched, Failure> {
        let number = self.asked.len();
        self.asked.push(format!("{} {}", if question.is_post { "POST" } else { "GET" }, question.url));
        if self.fails_from.is_some_and(|from| number >= from) {
            return Err(Failure::Other);
        }
        let at = now_ms() - self.age;
        let mime = self.mimes.get(&question.url).cloned().unwrap_or_else(|| "application/json".to_string());
        let answer = |status: u16, body: String| Ok(Fetched { status, mime: mime.clone(), etag: String::new(), body: body.into_bytes(), at });
        if let Some(file) = self.files.get(&question.url) {
            if file.len() > question.most {
                return Err(Failure::NoRoom);
            }
            return Ok(Fetched { status: 200, mime: mime.clone(), etag: String::new(), body: file.clone(), at });
        }
        if let Some(page) = self.pages.get(&question.url) {
            let (status, body) = page.clone()?;
            return answer(status, body);
        }
        if let Some(answered) = self.yubico.answer(&question.url) {
            let (status, body) = answered?;
            return answer(status, body);
        }
        if let Some((status, body)) = self.aside(question) {
            return answer(status, body);
        }
        let Some(did) = question.url.strip_prefix("https://plc.test/") else { return Err(Failure::NoSuchName) };
        let did = did.replace("%3A", ":");
        if question.is_post {
            let operation = json::parse(&question.body, &cbor::Limits::RECORD).unwrap_or_else(|_| panic!("not JSON"));
            self.plc.entry(did).or_default().push(operation);
            return answer(200, String::new());
        }
        match self.plc.get(&did).and_then(|operations| operations.last()) {
            Some(operation) if operation.get("type") == Some(&Json::Text("plc_operation".into())) => {
                answer(200, document(&did, operation))
            }
            Some(_) => answer(410, r#"{"message":"DID not available"}"#.into()),
            None => answer(404, r#"{"message":"DID not registered"}"#.into()),
        }
    }

    /// What isn't about a document: mail, and what the directory says of a DID's last operation, as `<plc>/<did>/log/last` and `<plc>/<did>/data`.
    pub fn aside(&mut self, question: &Question) -> Option<(u16, String)> {
        if question.url == "http://egress/mail" {
            assert!(question.is_post && question.headers.contains(&("Content-Type".into(), "application/json".into())));
            self.mails.push(json::parse(&question.body, &cbor::Limits::RECORD).unwrap_or_else(|_| panic!("not JSON")));
            return Some((204, String::new()));
        }
        if self.syncers.iter().any(|syncer| question.url.starts_with(&format!("{syncer}/xrpc/"))) {
            let said = json::parse(&question.body, &cbor::Limits::RECORD).unwrap_or(Json::Null);
            let challenge = said.get("challenge").and_then(Json::text).unwrap_or_default().to_string();
            let token = question.headers.iter().find(|header| header.0 == "Authorization").map(|header| header.1.clone());
            self.told.push((question.url.clone(), said, token));
            return Some((200, if question.url.ends_with("confirmRegistration") { format!(r#"{{"challenge":"{challenge}"}}"#) } else { String::new() }));
        }
        let (place, wants) = question.url.strip_prefix("https://plc.test/")?.split_once('/')?;
        let did = place.replace("%3A", ":");
        assert!(!question.is_post);
        let Some(last) = self.plc.get(&did).and_then(|operations| operations.last()) else {
            return Some((404, r#"{"message":"DID not registered"}"#.into()));
        };
        if wants == "log/last" {
            return Some((200, written(last)));
        }
        assert_eq!(wants, "data");
        if last.get("type") != Some(&Json::Text("plc_operation".into())) {
            return Some((410, r#"{"message":"DID not available"}"#.into()));
        }
        let mut members = vec![("did".to_string(), Json::Text(did))];
        for name in ["verificationMethods", "rotationKeys", "alsoKnownAs", "services"] {
            members.push((name.into(), last.get(name).unwrap().clone()));
        }
        Some((200, written(&Json::Object(members))))
    }

    /// What each DID's operations are, as `plc_operation plc_tombstone`.
    pub fn operations(&self, did: &str) -> String {
        let all = self.plc.get(did).into_iter().flatten();
        all.map(|operation| dig(operation, "type").and_then(|it| it.text().map(str::to_string)).unwrap()).collect::<Vec<_>>().join(" ")
    }
}

pub fn written(json: &Json) -> String {
    let mut text = Vec::new();
    json::write(json, &mut text);
    String::from_utf8(text).unwrap()
}

/// The server of a DID, as an operator sets it.
pub fn service(did: &str) -> Service {
    Service { did: did.into(), url: format!("https://{}", did.strip_prefix("did:web:").unwrap_or("service.zz")) }
}

/// As the PLC directory makes it from an operation.
pub fn document(did: &str, operation: &Json) -> String {
    let text = |path: &str| dig(operation, path).and_then(|it| it.text().map(str::to_string)).unwrap();
    let methods: Vec<String> = ["atproto", "atproto_kem"]
        .iter()
        .filter_map(|name| Some((name, dig(operation, &format!("verificationMethods/{name}"))?.text()?.to_string())))
        .map(|(name, key)| {
            let key = key.strip_prefix("did:key:").unwrap();
            format!(r#"{{"id":"{did}#{name}","type":"Multikey","controller":"{did}","publicKeyMultibase":"{key}"}}"#)
        })
        .collect();
    format!(
        r##"{{"@context":["https://www.w3.org/ns/did/v1"],"id":"{did}","alsoKnownAs":["{}"],"verificationMethod":[{}],"service":[{{"id":"#atproto_pds","type":"{}","serviceEndpoint":"{}"}}]}}"##,
        text("alsoKnownAs/0"),
        methods.join(","),
        text("services/atproto_pds/type"),
        text("services/atproto_pds/endpoint"),
    )
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64
}

/// The same as the driver has it for a job whose body another server has.
pub fn brought(answer: Result<server::Fetched, Failure>) -> (server::Brought, Body, Headers) {
    let mut headers = Headers::new();
    let answer = match answer {
        Ok(answer) => answer,
        // The stand-in for a net has no other word for one that is too long.
        Err(failure) => return (server::Brought { status: 0, failure: Some(if failure == Failure::NoRoom { "too-large" } else { "connect-failure" }.into()), error: None }, Body::Empty, headers),
    };
    headers.set("Content-Type", &answer.mime);
    headers.set("Content-Length", &answer.body.len().to_string());
    let error = if answer.status == 200 { None } else { server::error_in(&answer.body) };
    (server::Brought { status: answer.status, failure: None, error }, Body::Bytes(answer.body), headers)
}

pub fn reply(response: Response) -> Reply {
    let body = match response.body {
        Body::Empty => Vec::new(),
        Body::Bytes(bytes) => bytes,
        Body::Shared(bytes) => bytes.to_vec(),
        Body::File { file, offset, length } => {
            use std::io::{Read, Seek, SeekFrom};
            let mut file = std::fs::File::from(file);
            file.seek(SeekFrom::Start(offset)).unwrap();
            let mut bytes = Vec::new();
            file.take(length).read_to_end(&mut bytes).unwrap();
            assert_eq!(bytes.len() as u64, length);
            bytes
        }
        Body::Stream(mut source) => {
            let waker = Waker::standin();
            source.start(waker.clone());
            let mut bytes = Vec::new();
            loop {
                match source.next(64 * 1024) {
                    Next::Data(more) => bytes.extend_from_slice(&more),
                    Next::Wait => assert!(waker.standin_wait(10_000), "a stream never went on"),
                    Next::End => break bytes,
                    Next::Fail => panic!("a stream failed"),
                }
            }
        }
    };
    Reply { status: response.status, headers: response.headers, body }
}
