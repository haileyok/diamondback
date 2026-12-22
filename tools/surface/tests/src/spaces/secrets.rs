//! What is in a space is told to nobody who may not read it.
//!
//! Some words that occur nowhere else stand in a space's name, in a record there, in its key, in the DID of a member and in a blob. Then everybody who isn't let in asks every method and
//! every address that the server has, with parameters and bodies that aim at them, and none of the words may be in an answer, in a request that goes on to another server, in an event or in
//! the log. What is asked comes from the table of the routes and from the lexicons, so a method that somebody adds is in it by itself.

use super::{Person, Syncer, members, person};
use crate::accounts::steps::Stranger as Elsewhere;
use crate::oauth::methods::{allowed, by, own, world as world_with_apps};
use crate::world::{Ask, World, encoded, service};
use cbor::Limits;
use json::Json;
use server::{ELSEWHERE, OAUTH, OPERATOR, ROUTES, Verb};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

/// In what a request has to name to aim at a record: the space's key and the record's
const KEY: &str = "xyzzyplugh";
/// In what nobody can name who doesn't know it: the record, a member's DID and the blob
const INSIDE: &str = "frobozzqueen";

struct Scene {
    world: World,
    owner: Person,
    writer: Person,
    space: String,
    /// What no answer may have: the second word, and the CIDs of the record and of the blob, with which somebody could check a guess.
    inside: Vec<String>,
    record: String,
    blob: String,
}

fn scene() -> Scene {
    let world = world_with_apps();
    // It has an AppView, a moderation service and a place for reports, so that much goes on to others.
    let owner = Person { did: did_of(&world), token: own(&world) };
    let writer = person(&world, "bob");
    let space = owner.space(&world, KEY, &members(r#""publishPolicy":true,"publishMembers":true"#));
    owner.invite(&world, &space, &writer.did, true, true);
    owner.invite(&world, &space, &format!("did:web:{INSIDE}.example.com"), true, false);
    let bytes = format!("a text about the {INSIDE}");
    let blob = world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "text/plain", bytes.as_bytes()).bearer(&writer.token)).ok().at("blob/ref/$link");
    let body = format!(
        r#"{{"space":"{space}","repo":"{}","collection":"com.example.note","rkey":"{KEY}","record":{{"text":"the {INSIDE}",
            "file":{{"$type":"blob","ref":{{"$link":"{blob}"}},"mimeType":"text/plain","size":{}}}}}}}"#,
        writer.did,
        bytes.len()
    );
    let record = writer.post(&world, super::CREATE, &body).ok().at("cid");
    let inside = vec![INSIDE.to_string(), record.clone(), blob.clone()];
    Scene { world, owner, writer, space, inside, record, blob }
}

fn did_of(world: &World) -> String {
    world.ask(&Ask::get("com.atproto.identity.resolveHandle", "handle=alice.pds.test")).ok().at("did")
}

// ---- Requests from the lexicons

fn lexicons() -> BTreeMap<String, Json> {
    let mut all = BTreeMap::new();
    for text in [
        include_str!("../../../../../crates/lexicon/src/documents/1.json"),
        include_str!("../../../../../crates/lexicon/src/documents/2.json"),
        include_str!("../../../../../crates/lexicon/src/documents/3.json"),
        include_str!("../../../../../crates/lexicon/src/documents/4.json"),
    ] {
        let Ok(Json::Array(documents)) = json::parse(text.as_bytes(), &Limits { depth: 64, items: 1 << 22 }) else { panic!("no list of lexicons") };
        for document in documents {
            all.insert(document.get("id").and_then(Json::text).unwrap().to_string(), document);
        }
    }
    all
}

/// What a request aims at.
#[derive(Clone)]
struct Aim<'a> {
    repo: &'a str,
    space: &'a str,
    rkey: &'a str,
    cid: &'a str,
}

impl Aim<'_> {
    /// A value for a member of this name, as its lexicon wants it.
    fn value(&self, lexicons: &BTreeMap<String, Json>, home: &str, name: &str, schema: &Json) -> Json {
        let text = |text: &str| Json::Text(text.to_string());
        let uri = format!("{}/{}/com.example.note/{}", self.space, self.repo, self.rkey);
        let kind = schema.get("type").and_then(Json::text).unwrap_or("");
        match (kind, schema.get("format").and_then(Json::text).unwrap_or(""), name) {
            ("integer", ..) => Json::Number(schema.get("maximum").and_then(|most| if let Json::Number(most) = most { Some(most.clone()) } else { None }).unwrap_or("1".into())),
            ("boolean", ..) => Json::Bool(false),
            ("array", ..) => Json::Array(vec![self.value(lexicons, home, name, schema.get("items").unwrap_or(&Json::Null))]),
            ("bytes", ..) => json::parse(br#"{"$bytes":"AAAA"}"#, &Limits { depth: 4, items: 9 }).ok().unwrap(),
            ("cid-link", ..) => Json::Object(vec![("$link".into(), text(self.cid))]),
            ("ref" | "union", ..) => self.referred(lexicons, home, schema),
            ("object", ..) => self.object(lexicons, home, schema),
            ("unknown", ..) => Json::Object(Vec::new()),
            (_, _, "space") | (_, "space-ref", _) => text(self.space),
            (_, "at-uri", _) | (_, _, "uri") => text(&uri),
            (_, "cid", _) => text(self.cid),
            (_, "nsid", "lxm") => text("com.example.thing"),
            (_, "nsid", "spaceType") => text(super::FORUM),
            (_, "nsid", _) => text("com.example.note"),
            (_, "record-key", _) => text(self.rkey),
            (_, "tid", _) => text("3kaaaaaaaaa2a"),
            (_, "handle", _) => text("bob.pds.test"),
            (_, "datetime", _) => text("2026-01-01T00:00:00Z"),
            (_, "uri", _) => text("https://example.com"),
            (_, "did" | "at-identifier", _) => text(self.repo),
            _ => match schema.get("knownValues").or(schema.get("enum")) {
                Some(Json::Array(known)) if !known.is_empty() => known[0].clone(),
                _ => text("a word"),
            },
        }
    }

    fn object(&self, lexicons: &BTreeMap<String, Json>, home: &str, schema: &Json) -> Json {
        let Some(Json::Object(members)) = schema.get("properties") else { return Json::Object(Vec::new()) };
        // A cursor is somebody's own, and what `since` leaves out would only make the answer shorter.
        let wanted = members.iter().filter(|member| !["cursor", "since", "reverse", "swapCommit", "swapRecord", "validate"].contains(&member.0.as_str()));
        Json::Object(wanted.map(|(name, schema)| (name.clone(), self.value(lexicons, home, name, schema))).collect())
    }

    /// The first of a union's
    fn referred(&self, lexicons: &BTreeMap<String, Json>, home: &str, schema: &Json) -> Json {
        let is_union = schema.get("refs").is_some();
        let name = match schema.get("refs") {
            Some(Json::Array(all)) => all.first().and_then(Json::text).unwrap_or(""),
            _ => schema.get("ref").and_then(Json::text).unwrap_or(""),
        };
        let (place, def) = name.split_once('#').unwrap_or((name, "main"));
        let place = if place.is_empty() { home } else { place };
        let Some(found) = lexicons.get(place).and_then(|document| document.get("defs")).and_then(|defs| defs.get(def)) else { return Json::Object(Vec::new()) };
        let Json::Object(mut members) = self.value(lexicons, place, def, found) else { return self.value(lexicons, place, def, found) };
        if is_union {
            members.push(("$type".into(), Json::Text(if def == "main" { place.to_string() } else { format!("{place}#{def}") })));
        }
        Json::Object(members)
    }

    fn ask(&self, lexicons: &BTreeMap<String, Json>, nsid: &str, verb: Verb) -> Ask {
        let main = lexicons.get(nsid).and_then(|document| document.get("defs")).and_then(|defs| defs.get("main"));
        let mut query = Vec::new();
        if let Some(Json::Object(params)) = main.and_then(|main| main.get("parameters")).map(|params| self.object(lexicons, nsid, params)) {
            for (name, value) in params {
                let all = if let Json::Array(all) = value { all } else { vec![value] };
                for one in all {
                    let shown = match one {
                        Json::Text(text) => text,
                        Json::Number(number) => number,
                        Json::Bool(flag) => flag.to_string(),
                        _ => continue,
                    };
                    query.push((name.clone(), shown));
                }
            }
        }
        if main.is_none() {
            // One of OAuth's, or one that isn't ours.
            query = [("repo", self.repo), ("did", self.repo), ("space", self.space), ("cid", self.cid), ("rkey", self.rkey)].map(|(name, value)| (name.to_string(), value.to_string())).to_vec();
        }
        let mut ask = if verb == Verb::Post {
            let input = main.and_then(|main| main.get("input"));
            match input.and_then(|input| input.get("schema")) {
                Some(schema) => {
                    let mut body = Vec::new();
                    json::write(&self.value(lexicons, nsid, "", schema), &mut body);
                    Ask::post(nsid, &String::from_utf8(body).unwrap())
                }
                None if input.is_some() => Ask::upload(nsid, "application/octet-stream", b"x"),
                None => Ask::poke(nsid),
            }
        } else {
            Ask::get(nsid, "")
        };
        ask.query = query;
        ask
    }
}

// ---- Who asks

/// Whose requests they are, and who makes them ready to be sent. Somebody who has lost their session on the way gets a new one.
struct Stranger {
    name: &'static str,
    dress: Box<dyn Fn(&World, Ask) -> Ask>,
}

fn strangers(scene: &Scene, moderator: Elsewhere) -> Vec<Stranger> {
    let bearer = |token: String| move |_: &World, ask: Ask| ask.bearer(&token);
    let password = scene.owner.post(&scene.world, "com.atproto.server.createAppPassword", r#"{"name":"an app","privileged":true}"#).ok().at("password");
    let session = format!(r#"{{"identifier":"{}","password":"{password}"}}"#, scene.owner.did);
    let by_password = scene.world.ask(&Ask::post("com.atproto.server.createSession", &session)).ok().at("accessJwt");
    let app = allowed(&scene.world, "atproto transition:generic transition:email transition:chat.bsky repo:* blob:*/* rpc:*?aud=did:web:view.zz%23bsky_appview account:repo space:com.example.other?authority=*&action=read&action=create&collection=*");
    // Somebody may read another space, and has a credential for that.
    let other = scene.owner.space(&scene.world, "other", &members(r#""publicRead":true"#));
    let syncer = Syncer::new(&scene.world, &other, &scene.writer);
    let audience = scene.writer.did.clone();
    let (carol, count) = (RefCell::new(person(&scene.world, "carol")), Cell::new(0));
    vec![
        Stranger { name: "nobody", dress: Box::new(|_, ask| ask) },
        // admin:admin
        Stranger { name: "somebody who guesses the operator's password", dress: Box::new(|_, ask| ask.header("Authorization", "Basic YWRtaW46YWRtaW4=")) },
        Stranger {
            name: "another account",
            dress: Box::new(move |world, ask| {
                // One of the requests before may have ended the session, or the account.
                let mut carol = carol.borrow_mut();
                if !carol.get(world, "com.atproto.server.getSession", "").text().contains(r#""active":true"#) {
                    count.set(count.get() + 1);
                    *carol = person(world, &format!("carol-{}", count.get()));
                }
                ask.bearer(&carol.token)
            }),
        },
        Stranger { name: "an app password of the owner", dress: Box::new(bearer(by_password)) },
        Stranger {
            name: "the moderation service",
            dress: Box::new(move |_, ask| {
                let token = moderator.token(&ask.nsid);
                ask.bearer(&token)
            }),
        },
        Stranger { name: "an app without the scope", dress: Box::new(move |world, ask| by(world, &ask, &app)) },
        Stranger { name: "a syncer of another space", dress: Box::new(move |_, ask| syncer.signed(ask, &audience)) },
    ]
}

/// All bytes that somebody gets to see of this request: the answer, or what goes on to another server.
fn seen(world: &World, ask: &Ask) -> Vec<u8> {
    match world.pass_job(&mut ask.job()) {
        Err(reply) => {
            let mut all = reply.body;
            for index in 0..reply.headers.len() {
                all.extend_from_slice(&[b" ", reply.headers.at(index).1].concat());
            }
            all
        }
        Ok((request, _)) => {
            let mut all = request.url.into_bytes();
            for index in 0..request.headers.len() {
                all.extend_from_slice(&[b" ", request.headers.at(index).1].concat());
            }
            if let http::Body::Bytes(bytes) = request.body {
                all.extend_from_slice(&bytes);
            }
            all
        }
    }
}

fn has(bytes: &[u8], word: &str) -> bool {
    bytes.windows(word.len()).any(|window| window == word.as_bytes())
}

#[test]
fn nobody_hears_what_is_in_a_space() {
    let mut scene = scene();
    let moderator = Elsewhere::new(&scene.world, "mods");
    std::sync::Arc::get_mut(&mut scene.world.server).unwrap().config.moderation = Some(service(&moderator.did));
    // The words are there, for whoever may read them. Or all that follows would prove nothing.
    let syncer = Syncer::new(&scene.world, &scene.space, &scene.writer);
    let read = |nsid: &str, writer: &str, more: &str| syncer.read(&scene.world, nsid, &scene.space, writer, more).ok().body;
    assert!(has(&read("com.atproto.space.listRecords", &scene.writer.did, ""), INSIDE) && has(&read("com.atproto.space.getRepo", &scene.writer.did, ""), INSIDE));
    assert!(has(&read("com.atproto.space.listRecords", &scene.owner.did, ""), INSIDE), "the member's record");
    assert!(has(&read("com.atproto.space.getBlob", &scene.writer.did, &format!("&cid={}", scene.blob)), INSIDE));
    let lexicons = lexicons();
    let (mut asked, mut leaks) = (0, Vec::new());
    let mut routes: Vec<(String, Verb)> = ROUTES.iter().chain(&OAUTH).chain(&OPERATOR).map(|route| (route.nsid.to_string(), route.verb)).collect();
    routes.extend(["app.bsky.feed.getPosts", "com.atproto.space.somethingNew", "com.atproto.label.queryLabels"].map(|name| (name.to_string(), ELSEWHERE.verb)));
    for stranger in strangers(&scene, moderator) {
        for (nsid, verb) in &routes {
            // First somebody who has heard the names of the space and of the record, and then somebody who hasn't.
            for (space, rkey) in [(scene.space.as_str(), KEY), ("at:space/did:web:a.zz/com.example.forum/else", "else")] {
                for (repo, cid) in [(&scene.writer.did, &scene.blob), (&scene.owner.did, &scene.record), (&scene.writer.did, &scene.record)] {
                    // The owner's programs may write in public, and then it's they who say the word.
                    let rkey = if nsid.starts_with("com.atproto.repo.") && *verb == Verb::Post { "else" } else { rkey };
                    let aim = Aim { repo, space, rkey, cid };
                    let ask = (stranger.dress)(&scene.world, aim.ask(&lexicons, nsid, *verb));
                    let bytes = seen(&scene.world, &ask);
                    asked += 1;
                    if stranger.name == "the moderation service" && *verb == Verb::Post {
                        // It may have taken one of them down, and then nobody would hear anything of them.
                        for did in [repo, &scene.owner.did] {
                            let subject = format!(r#"{{"subject":{{"$type":"com.atproto.admin.defs#repoRef","did":"{did}"}},"takedown":{{"applied":false}}}}"#);
                            scene.world.ask(&Ask::post("com.atproto.admin.updateSubjectStatus", &subject).admin()).ok();
                        }
                    }
                    // What the request says itself isn't told. A CID that somebody names comes back in many an error.
                    let known = [cid.as_str()];
                    let words = scene.inside.iter().map(String::as_str).chain(if space.contains(KEY) { None } else { Some(KEY) });
                    for word in words.filter(|word| !known.contains(word)) {
                        if has(&bytes, word) {
                            leaks.push(format!("{} hears {word} by {nsid}: {}", stranger.name, String::from_utf8_lossy(&bytes[..bytes.len().min(300)])));
                        }
                    }
                }
            }
        }
    }
    // Everybody who listens to the firehose
    for (kind, event) in scene.world.events() {
        let bytes = encoded(&event);
        leaks.extend([KEY, INSIDE, &scene.record, &scene.blob].iter().filter(|word| has(&bytes, word)).map(|word| format!("the firehose has {word} in a {kind}")));
        let raw = cbor::Cid::from_text(&scene.record).unwrap().to_bytes();
        assert!(!bytes.windows(36).any(|window| window == raw), "the firehose names the record");
    }
    // And those whom we asked something
    leaks.extend(scene.world.net.lock().unwrap().asked.iter().filter(|url| [KEY, INSIDE].iter().any(|word| url.contains(word))).map(|url| format!("we asked {url}")));
    assert!(leaks.is_empty(), "{} leaks:\n{}", leaks.len(), leaks.join("\n"));
    assert!(asked > 3000, "{asked}");
}

/// The same in a process of its own, whose log is looked at.
#[test]
fn the_log_does_not_have_it_either() {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "spaces::secrets::nobody_hears_what_is_in_a_space", "--nocapture", "--test-threads=1"])
        .output()
        .unwrap();
    let log = [output.stdout, output.stderr].concat();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&log));
    for word in [KEY, INSIDE] {
        let lines: Vec<String> = String::from_utf8_lossy(&log).lines().filter(|line| line.contains(word)).map(str::to_string).collect();
        assert!(lines.is_empty(), "the log has {word}:\n{}", lines.join("\n"));
    }
}
