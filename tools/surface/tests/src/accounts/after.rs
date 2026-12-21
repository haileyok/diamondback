//! What an account has just written, in the answers of an AppView that hasn't heard of it. `tools/surface/appview.py` compares the same with
//! the reference.

use super::proxy::{JSON, Site, WALLS, all, answered, packed, services};
use super::service::claims;
use super::sessions::go;
use super::steps::change;
use crate::oauth::methods::{allowed_by, by};
use crate::oauth::pages::{account, session, sign_in};
use crate::sync::Owner;
use crate::world::{Ask, Reply, now_ms};
use cbor::Value;
use http::{Answered, Method};
use json::Json;
use repo::Write;
use std::collections::BTreeMap;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};
use syntax::Tid;

const TIMELINE: &str = "app.bsky.feed.getTimeline";
const THREAD: &str = "app.bsky.feed.getPostThread";
const SOMEBODY: &str = "did:plc:bbbbbbbbbbbbbbbbbbbbbbbb";
const CID: &str = "bafyreie5737gdxlw5i64vzichcalba3z2v5n6icifvx5xytvske7mr3hpm";
const EARLY: &str = "2020-01-01T00:00:00.000Z";
const LATE: &str = "2098-01-01T00:00:00.000Z";

/// An account with a profile and a post, both of which the AppView knows, and what it writes then.
struct Late {
    site: Site,
    did: String,
    /// As of which the AppView knows it.
    rev: String,
    /// How long it thinks about the first question that we ask.
    patience: Duration,
}

impl Late {
    fn new() -> Late {
        Late::at(Site::new())
    }

    fn at(site: Site) -> Late {
        let did = site.alice.at("did");
        let mut late = Late { site, did, rev: String::new(), patience: Duration::ZERO };
        late.write("app.bsky.actor.profile", "self", r#""displayName":"Old""#);
        late.write("app.bsky.feed.post", "3kaaaaaaaaa2a", r#""text":"old""#);
        late.rev = late.now();
        late
    }

    fn now(&self) -> String {
        self.site.world.ask(&Ask::get("com.atproto.sync.getLatestCommit", &format!("did={}", self.did))).ok().at("rev")
    }

    /// Gives its URI and CID.
    fn write(&self, collection: &str, rkey: &str, members: &str) -> (String, String) {
        let record = format!(r#"{{"$type":"{collection}","createdAt":"{EARLY}",{members}}}"#);
        self.put(collection, rkey, &format!(r#""record":{record}"#))
    }

    fn put(&self, collection: &str, rkey: &str, members: &str) -> (String, String) {
        let body = format!(r#"{{"repo":"{}","collection":"{collection}","rkey":"{rkey}",{members}}}"#, self.did);
        let made = go(&self.site.world, &Ask::post("com.atproto.repo.putRecord", &body).bearer(&self.site.session)).ok();
        (made.at("uri"), made.at("cid"))
    }

    fn post(&self, rkey: &str, members: &str) -> (String, String) {
        self.write("app.bsky.feed.post", rkey, members)
    }

    fn get(&self, what: &str) -> Receiver<Answered> {
        self.site.begin(Method::Get, what, &[], &self.site.session)
    }

    /// The head of the AppView's answer.
    fn head(&self) -> String {
        format!("{JSON}Atproto-Repo-Rev: {}\r\nAtproto-Content-Labelers: did:plc:x\r\n", self.rev)
    }

    /// What the client gets if the AppView answers this.
    #[track_caller]
    fn ask(&self, what: &str, status: u16, body: &str) -> Reply {
        let answer = self.get(what);
        self.site.next().answer(status, &self.head(), body.as_bytes());
        answered(answer)
    }

    /// It goes on as it came.
    #[track_caller]
    fn is_left(&self, what: &str, body: &str) {
        let reply = self.ask(what, 200, body);
        assert_eq!((reply.status, reply.text().as_str()), (200, body));
        assert_eq!((reply.headers.get("atproto-repo-rev"), reply.headers.get("atproto-upstream-lag")), (Some(self.rev.as_str()), None));
        // What goes on has none, whether or not it was read.
        assert_eq!(reply.headers.get("etag"), None);
    }
}

fn view(uri: &str, did: &str, at: &str) -> String {
    format!(r#"{{"uri":"{uri}","cid":"{CID}","author":{{"did":"{did}","handle":"x.test","displayName":"As before","labels":[]}},"record":{{"text":"x"}},"likeCount":7,"indexedAt":"{at}"}}"#)
}

fn item(did: &str, at: &str) -> String {
    format!(r#"{{"post":{}}}"#, view(&format!("at://{did}/app.bsky.feed.post/x"), did, at))
}

fn feed(items: &[String]) -> String {
    format!(r#"{{"cursor":"c","feed":[{}]}}"#, items.join(","))
}

fn thread_view(post: &str, more: &str) -> String {
    format!(r#"{{"$type":"app.bsky.feed.defs#threadViewPost","post":{post}{more}}}"#)
}

/// The texts of the posts in a list, and "x" for each of the AppView's.
#[track_caller]
fn texts(reply: &Reply, path: &str) -> Vec<String> {
    let Some(Json::Array(items)) = crate::world::dig(&reply.json(), path) else { panic!("no {path} in {}", reply.text()) };
    (0..items.len()).map(|at| reply.at(&format!("{path}/{at}/post/record/text"))).collect()
}

/// A time that lies in the test, and nothing that has to be the same.
fn is_now(text: &str) -> bool {
    text.len() == 24 && text > "2026" && text < LATE
}

/// The second run of the request, which has the answer, counts the app's proof no second time.
#[test]
fn by_oauth_an_app_reads_what_its_person_has_just_written() {
    let mut site = Site::with(|config| {
        services(config);
        config.has_oauth = true;
    });
    // The page takes the quick hashes only, and Alice has a real one.
    account(&site.world, "bob");
    site.alice = session(&site.world, &sign_in("bob.pds.test", "bob-pass", ""));
    site.session = site.alice.at("accessJwt");
    let late = Late::at(site);
    let world = &late.site.world;
    let token = allowed_by(world, "bob", "atproto rpc:app.bsky.feed.getTimeline?aud=*");
    late.post("3kaaaaaaaab2a", r#""text":"new""#);
    let headers = by(world, &Ask::get(TIMELINE, ""), &token).headers;
    let headers: Vec<(&str, &str)> = headers.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect();
    let answer = late.site.begin_from("192.0.2.9", Method::Get, TIMELINE, &headers);
    late.site.next().answer(200, &late.head(), feed(&[item(SOMEBODY, LATE), item(SOMEBODY, EARLY)]).as_bytes());
    let reply = answered(answer);
    assert_eq!(texts(&reply, "feed"), ["x", "new", "x"]);
    assert!(reply.headers.get("dpop-nonce").is_some());
}

#[test]
fn a_post_is_in_the_timeline_at_once() {
    let late = Late::new();
    let before = now_ms();
    let (uri, cid) = late.post("3kaaaaaaaab2a", r#""text":"new","langs":["fr"]"#);
    let reply = late.ask(TIMELINE, 200, &feed(&[item(SOMEBODY, LATE), item(SOMEBODY, EARLY)]));
    assert_eq!(texts(&reply, "feed"), ["x", "new", "x"]);
    let at = reply.at("feed/1/post/indexedAt");
    assert!(is_now(&at), "{at}");
    let expected = format!(
        r#"{{"uri":"{uri}","cid":"{cid}","likeCount":0,"replyCount":0,"repostCount":0,"quoteCount":0,"author":{{"did":"{}","handle":"alice.pds.test","displayName":"Old"}},"record":{{"text":"new","$type":"app.bsky.feed.post","langs":["fr"],"createdAt":"{EARLY}"}},"indexedAt":"{at}"}}"#,
        late.did
    );
    let whole = format!(r#"{{"cursor":"c","feed":[{},{{"post":{expected}}},{}]}}"#, item(SOMEBODY, LATE), item(SOMEBODY, EARLY));
    assert_eq!(reply.text(), whole);

    let headers = all(&reply.headers);
    let lag: u64 = headers["atproto-upstream-lag"].parse().unwrap();
    assert!(lag <= now_ms() - before, "{lag}");
    let names: Vec<&str> = headers.keys().map(|name| name.as_str()).collect();
    assert_eq!(names, [
        "access-control-allow-origin", "atproto-upstream-lag", "cache-control", "content-security-policy", "content-type", "etag", "vary",
        "x-content-type-options",
    ]);
    assert_eq!((headers["cache-control"].as_str(), headers["vary"].as_str()), ("private", "Authorization, Accept-Encoding"));
    assert!(WALLS.iter().all(|(name, value)| headers[*name] == *value));
}

#[test]
fn where_new_posts_go() {
    let late = Late::new();
    late.post("3kaaaaaaaac2a", r#""text":"one""#);
    // Its key comes before the other's, but it is newer.
    late.post("3kaaaaaaaab2a", r#""text":"two""#);
    let show = |items: &[String]| texts(&late.ask(TIMELINE, 200, &feed(items)), "feed");
    assert_eq!(show(&[item(SOMEBODY, EARLY)]), ["two", "one", "x"]);
    assert_eq!(show(&[item(SOMEBODY, EARLY), item(SOMEBODY, LATE), item(SOMEBODY, EARLY)]), ["two", "one", "x", "x", "x"]);
    assert_eq!(show(&[]), ["two", "one"]);
    // They come after the last one of this page.
    assert_eq!(show(&[item(SOMEBODY, LATE)]), ["x"]);
    let mixed = [item(SOMEBODY, LATE), item(&late.did, EARLY)];
    assert_eq!(show(&mixed), ["x", "two", "one", "x"]);

    let author = format!("app.bsky.feed.getAuthorFeed?actor={}", late.did);
    let of_author = |items: &[String]| texts(&late.ask(&author, 200, &feed(items)), "feed");
    assert_eq!(of_author(&[item(&late.did, LATE), item(&late.did, EARLY)]), ["x", "two", "one", "x"]);
    assert_eq!(of_author(&[item(SOMEBODY, LATE), item(&late.did, EARLY)]), ["x", "x"]);
    assert_eq!(of_author(&[]), [""; 0]);
    let reason = |kind: &str, did: &str| format!(r#"{{"reason":{{"$type":"app.bsky.feed.defs#{kind}","by":{{"did":"{did}"}}}},{}"#, &item(SOMEBODY, LATE)[1..]);
    assert_eq!(of_author(&[reason("reasonRepost", &late.did), item(SOMEBODY, EARLY)]), ["x", "two", "one", "x"]);
    assert_eq!(of_author(&[reason("reasonRepost", SOMEBODY), item(SOMEBODY, EARLY)]), ["x", "x"]);
    assert_eq!(of_author(&[reason("reasonPin", &late.did), item(SOMEBODY, EARLY)]), ["x", "x"]);
}

#[test]
fn a_new_profile_is_seen_at_once() {
    let late = Late::new();
    let blob = late.site.world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "image/png", b"\x89PNG\r\n\x1a\n").bearer(&late.site.session)).ok();
    let cid = blob.at("blob/ref/$link");
    let picture = format!(r#"{{"$type":"blob","ref":{{"$link":"{cid}"}},"mimeType":"image/png","size":8}}"#);
    late.write("app.bsky.actor.profile", "self", &format!(r#""displayName":"New","description":"d","avatar":{picture},"banner":{picture}"#));
    let url = format!("https://pds.test/xrpc/com.atproto.sync.getBlob?did={}&cid={cid}", late.did);

    let page = |did: &str| format!(r#"{{"did":"{did}","displayName":"As before","description":"x","followersCount":3}}"#);
    let own = format!(r#"{{"did":"{}","displayName":"New","description":"d","followersCount":3,"avatar":"{url}","banner":"{url}"}}"#, late.did);
    let one = "app.bsky.actor.getProfile?actor=x.test";
    assert_eq!(late.ask(one, 200, &page(&late.did)).text(), own);
    assert_eq!(late.ask(one, 200, &page(SOMEBODY)).text(), page(SOMEBODY));
    let several = late.ask("app.bsky.actor.getProfiles?actors=x.test", 200, &format!(r#"{{"profiles":[{},{}]}}"#, page(SOMEBODY), page(&late.did)));
    assert_eq!(several.text(), format!(r#"{{"profiles":[{},{own}]}}"#, page(SOMEBODY)));

    // On posts there is only the name and the picture.
    let author = |path: &str, reply: &Reply| (reply.at(&format!("{path}/displayName")), reply.has(&format!("{path}/avatar")), reply.has(&format!("{path}/description")));
    let items = feed(&[item(&late.did, LATE), item(SOMEBODY, EARLY), item(&late.did, EARLY)]);
    for method in ["getActorLikes", "getAuthorFeed"] {
        let reply = late.ask(&format!("app.bsky.feed.{method}?actor=x.test"), 200, &items);
        assert_eq!(author("feed/0/post/author", &reply), ("New".into(), true, false), "{method}");
        assert_eq!(author("feed/1/post/author", &reply), ("As before".into(), false, false), "{method}");
        assert_eq!(author("feed/2/post/author", &reply), ("New".into(), true, false), "{method}");
        assert_eq!(texts(&reply, "feed").len(), 3);
    }
    assert_eq!(late.ask(TIMELINE, 200, &items).at("feed/0/post/author/displayName"), "As before");

    // What it hasn't any more goes.
    late.put("app.bsky.actor.profile", "self", r#""record":{"$type":"app.bsky.actor.profile"}"#);
    assert_eq!(late.ask(one, 200, &own).text(), format!(r#"{{"did":"{}","followersCount":3}}"#, late.did));
}

/// Some accounts have a profile from before blobs had a type. No client can write one any more, but it comes along with a repository.
#[test]
fn a_profile_with_pictures_in_their_old_form() {
    let late = Late::new();
    let world = &late.site.world;
    let owner = Owner { did: late.did.clone(), number: world.server.store.account(&late.did).unwrap(), token: String::new() };
    let cid = "bafkreie5737gdxlw5i64vzichcalba3z2v5n6icifvx5xytvske7mr3hpm";
    let text = |text: &str| Value::Text(text.into());
    let picture = || cbor::map(vec![("cid".into(), text(cid)), ("mimeType".into(), text("image/jpeg"))]).unwrap();
    let mut members = vec![("$type".into(), text("app.bsky.actor.profile")), ("displayName".into(), text("Old hand"))];
    members.extend(["avatar", "banner"].map(|name| (name.to_string(), picture())));
    let mut record = Vec::new();
    cbor::encode(&cbor::map(members).unwrap(), &mut record);
    owner.commit(world, vec![Write::Update { key: b"app.bsky.actor.profile/self".to_vec(), record }]);
    late.post("3kaaaaaaaab2a", r#""text":"new""#);
    let reply = late.ask(TIMELINE, 200, &feed(&[]));
    let url = format!("https://pds.test/xrpc/com.atproto.sync.getBlob?did={}&cid={cid}", late.did);
    assert_eq!((reply.at("feed/0/post/author/displayName"), reply.at("feed/0/post/author/avatar")), ("Old hand".into(), url.clone()));
    let page = late.ask("app.bsky.actor.getProfile?actor=x.test", 200, &format!(r#"{{"did":"{}"}}"#, late.did));
    assert_eq!((page.at("avatar"), page.at("banner")), (url.clone(), url));
}

/// Pictures may come from where the AppView has them.
#[test]
fn where_pictures_are() {
    let site = Site::with(|config| {
        super::proxy::services(config);
        config.appview_images = Some("https://cdn.zz/%s/plain/%s/%s@jpeg".into());
    });
    let did = site.alice.at("did");
    let late = Late { site, did: did.clone(), rev: String::new(), patience: Duration::ZERO };
    let blob = late.site.world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "image/png", b"\x89PNG\r\n\x1a\n").bearer(&late.site.session)).ok();
    let cid = blob.at("blob/ref/$link");
    let picture = format!(r#"{{"$type":"blob","ref":{{"$link":"{cid}"}},"mimeType":"image/png","size":8}}"#);
    late.write("app.bsky.actor.profile", "self", &format!(r#""avatar":{picture}"#));
    let late = Late { rev: late.now(), ..late };
    late.post("3kaaaaaaaab2a", &format!(r#""text":"a","embed":{{"$type":"app.bsky.embed.images","images":[{{"alt":"b","image":{picture},"aspectRatio":{{"width":3,"height":2}}}}]}}"#));
    late.post("3kaaaaaaaac2a", &format!(r#""text":"a","embed":{{"$type":"app.bsky.embed.external","external":{{"uri":"https://x.test","title":"t","description":"d","thumb":{picture}}}}}"#));
    let reply = late.ask(TIMELINE, 200, &feed(&[]));
    let url = |kind: &str| format!("https://cdn.zz/{kind}/plain/{did}/{cid}@jpeg");
    assert_eq!(reply.at("feed/1/post/author/avatar"), url("avatar"));
    let embed = |at: usize| {
        let mut out = Vec::new();
        json::write(&crate::world::dig(&reply.json(), &format!("feed/{at}/post/embed")).unwrap(), &mut out);
        String::from_utf8(out).unwrap()
    };
    assert_eq!(embed(1), format!(
        r#"{{"$type":"app.bsky.embed.images#view","images":[{{"alt":"b","thumb":"{}","fullsize":"{}","aspectRatio":{{"width":3,"height":2}}}}]}}"#,
        url("feed_thumbnail"), url("feed_fullsize")
    ));
    assert_eq!(embed(0), format!(
        r#"{{"$type":"app.bsky.embed.external#view","external":{{"uri":"https://x.test","title":"t","description":"d","thumb":"{}"}}}}"#,
        url("feed_thumbnail")
    ));
}

// ---- What stays as it is

#[test]
fn an_answer_that_lacks_nothing_goes_on() {
    let mut late = Late::new();
    let some = feed(&[item(SOMEBODY, EARLY)]);
    late.is_left(TIMELINE, &some);
    // Nobody shows a like in a timeline.
    let old = format!(r#""subject":{{"uri":"at://{}/app.bsky.feed.post/3kaaaaaaaaa2a","cid":"{CID}"}}"#, late.did);
    late.write("app.bsky.feed.like", "3kaaaaaaaaa2a", &old);
    late.is_left(TIMELINE, &some);

    late.post("3kaaaaaaaab2a", r#""text":"new""#);
    assert_eq!(texts(&late.ask(TIMELINE, 200, &some), "feed"), ["new", "x"]);
    let rev = std::mem::replace(&mut late.rev, String::new());
    // Nobody says how far they are, or not in a way that says something.
    for wrong in ["", "x", "3kaaaaaaaaa2", "zzzzzzzzzzzzz"] {
        late.rev = wrong.into();
        assert_eq!(late.ask(TIMELINE, 200, &some).text(), some, "{wrong}");
    }
    // They know nothing that we have. So they know another repository.
    late.rev = "2222222222222".into();
    late.is_left(TIMELINE, &some);
    late.rev = late.now();
    late.is_left(TIMELINE, &some);
    late.rev = rev;
    assert_eq!(texts(&late.ask(TIMELINE, 200, &some), "feed"), ["new", "x"]);
    // Not even its own answer to another question
    late.is_left("app.bsky.feed.getLikes?uri=x", &some);
    let answer = late.site.begin(Method::Head, TIMELINE, &[], &late.site.session);
    late.site.next().answer(200, &late.head(), b"");
    assert_eq!(answered(answer).headers.get("atproto-upstream-lag"), None);
    // Only what a 200 has is a timeline.
    let reply = late.ask(TIMELINE, 202, &some);
    assert_eq!((reply.status, reply.text()), (202, some.clone()));
    let error = r#"{"error":"NotFound","message":"x","feed":[]}"#;
    late.ask(TIMELINE, 400, error).is(400, "NotFound", "x");

    // It goes on before all of it is here.
    late.rev = late.now();
    let answer = late.get(TIMELINE);
    let mut sent = late.site.next();
    sent.write(format!("HTTP/1.1 200 X\r\n{}Content-Length: 11\r\n\r\n", late.head()).as_bytes());
    assert!(matches!(answer.recv_timeout(Duration::from_secs(20)), Ok(Answered::Response(_))));
}

/// Whatever is wrong with an answer, the client gets just that.
#[test]
fn an_answer_that_we_do_not_understand_goes_on() {
    let late = Late::new();
    late.post("3kaaaaaaaab2a", r#""text":"new""#);
    let deep = format!(r#"{{"feed":[],"x":{}{}}}"#, "[".repeat(600), "]".repeat(600));
    let long = format!(r#"{{"feed":[],"x":"{}"}}"#, "x".repeat(4 << 20));
    let wide = format!(r#"{{"feed":[],"x":[{}7]}}"#, "7,".repeat(1 << 18));
    let undated = r#"{"feed":[{"post":{"uri":"x"}}]}"#;
    for body in ["", "no JSON", "{}", "[]", "7", r#"{"feed":{}}"#, r#"{"feed":[7]}"#, undated, &deep, &long, &wide] {
        late.is_left(TIMELINE, body);
    }
    late.is_left("app.bsky.actor.getProfiles?actors=x.test", r#"{"profiles":7}"#);
    for method in ["getActorLikes", "getAuthorFeed"] {
        late.is_left(&format!("app.bsky.feed.{method}?actor=x.test"), "{}");
    }
    late.is_left(&format!("{THREAD}?uri=at://x.test/a.b.c/d"), "{}");

    let some = feed(&[]);
    let packed = packed(some.as_bytes());
    let send = |headers: &str, body: &[u8]| {
        let answer = late.get(TIMELINE);
        late.site.next().answer(200, &format!("{headers}Atproto-Repo-Rev: {}\r\n", late.rev), body);
        answered(answer)
    };
    assert_eq!(send("Content-Type: text/html\r\n", some.as_bytes()).text(), some);
    assert_eq!(send(&format!("{JSON}Content-Encoding: br\r\n"), b"\x01\x02").body, b"\x01\x02");
    assert_eq!(send(&format!("{JSON}Content-Encoding: gzip\r\n"), b"\x1f\x8bno").body, b"\x1f\x8bno");
    // As it came, if it is compressed and has nothing to add to
    let left = send(&format!("{JSON}Content-Encoding: gzip\r\n"), &self::packed(b"{}"));
    assert_eq!((left.headers.get("content-encoding"), left.body), (Some("gzip"), self::packed(b"{}")));
    assert_eq!(texts(&send(&format!("{JSON}Content-Encoding: gzip\r\n"), &packed), "feed"), ["new"]);
    assert_eq!(texts(&send("", some.as_bytes()), "feed"), ["new"]);
}

#[test]
fn what_we_can_read_is_asked_for() {
    let late = Late::new();
    for (wanted, asked) in [("br, gzip", "gzip"), ("identity", "identity"), ("br", "identity"), ("gzip;q=0", "identity")] {
        let answer = late.site.begin(Method::Get, TIMELINE, &[("Accept-Encoding", wanted)], &late.site.session);
        let sent = late.site.next();
        assert_eq!(sent.headers["accept-encoding"], asked, "{wanted}");
        sent.answer(200, "", b"");
        answered(answer);
    }
    // Everybody else gets what the client takes, and so does who only wants the head.
    let answer = late.site.begin(Method::Head, TIMELINE, &[("Accept-Encoding", "br")], &late.site.session);
    let sent = late.site.next();
    assert_eq!(sent.headers["accept-encoding"], "br");
    sent.answer(200, "", b"");
    answered(answer);
    let answer = late.site.begin(Method::Get, "app.bsky.feed.getLikes", &[("Accept-Encoding", "br")], &late.site.session);
    let sent = late.site.next();
    assert_eq!(sent.headers["accept-encoding"], "br");
    sent.answer(200, "", b"");
    answered(answer);
}

#[test]
fn an_answer_that_breaks_off_is_an_error() {
    let late = Late::new();
    late.post("3kaaaaaaaab2a", r#""text":"new""#);
    let answer = late.get(TIMELINE);
    let mut sent = late.site.next();
    sent.write(format!("HTTP/1.1 200 X\r\n{}Content-Length: 100\r\n\r\n{{\"feed\":", late.head()).as_bytes());
    drop(sent);
    answered(answer).is(502, "UpstreamFailure", "Upstream service unreachable");
    // So is one that is too long.
    let answer = late.get(TIMELINE);
    late.site.next().answer(200, &late.head(), &vec![b' '; (10 << 20) + 1]);
    answered(answer).is(502, "UpstreamFailure", "Upstream service unreachable");
}

/// What was read and goes on after all is compressed once, by them or by us.
#[test]
fn an_answer_is_compressed_once() {
    let late = Late::new();
    late.post("3kaaaaaaaab2a", r#""text":"new""#);
    let plain = format!(r#"{{"x":"{}"}}"#, (0..1000u32).map(|number| format!("{:x}", number.wrapping_mul(2_654_435_761))).collect::<String>());
    let theirs = packed(plain.as_bytes());
    assert!(theirs.len() > 2048);
    for (coding, body) in [("", plain.as_bytes()), ("Content-Encoding: gzip\r\n", &theirs)] {
        let answer = late.site.begin(Method::Get, TIMELINE, &[("Accept-Encoding", "gzip")], &late.site.session);
        late.site.next().answer(200, &format!("{}{coding}", late.head()), body);
        let reply = answered(answer);
        assert_eq!(reply.headers.get("content-encoding"), Some("gzip"));
        assert_eq!(gzip::gunzip(&reply.body, 1 << 20).unwrap(), plain.as_bytes());
    }
}

/// Somebody may be taken down while the AppView thinks.
#[test]
fn nothing_goes_wrong_because_of_what_is_added() {
    let late = Late::new();
    late.post("3kaaaaaaaab2a", r#""text":"new""#);
    let some = feed(&[]);
    let answer = late.get(TIMELINE);
    let sent = late.site.next();
    change(&late.site.world, &late.did, |account| account.takedown = Some("x".into()));
    sent.answer(200, &late.head(), some.as_bytes());
    let reply = answered(answer);
    assert_eq!((reply.status, reply.text()), (200, some.clone()));
    change(&late.site.world, &late.did, |account| account.takedown = None);
    assert_eq!(texts(&late.ask(TIMELINE, 200, &some), "feed"), ["new"]);
    // What was read long ago is only on the disk.
    let number = late.site.world.server.store.account(&late.did).unwrap();
    late.site.world.server.store.standin_cold(number);
    assert_eq!(texts(&late.ask(TIMELINE, 200, &some), "feed"), ["new"]);
}

/// Four for a client and sixteen for all, and the next one goes on unread. A place is free again when its answer has gone out.
#[test]
fn only_so_many_are_read_at_a_time() {
    one_is_not_read(5, 1);
    one_is_not_read(17, 5);
}

fn one_is_not_read(count: usize, clients: usize) {
    let late = Late::new();
    late.post("3kaaaaaaaab2a", r#""text":"new""#);
    let bearer = format!("Bearer {}", late.site.session);
    let begin = |number: usize| {
        let client = format!("192.0.2.{}", 9 + number % clients);
        let answer = late.site.begin_from(&client, Method::Get, TIMELINE, &[("Authorization", &bearer)]);
        let mut sent = late.site.next();
        sent.write(format!("HTTP/1.1 200 X\r\n{}Content-Length: 11\r\n\r\n", late.head()).as_bytes());
        (answer, sent)
    };
    let mut all: Vec<_> = (0..count).map(begin).collect();
    // Only one is on its way to the client before all of it has come.
    let end = Instant::now() + Duration::from_secs(20);
    let (place, response) = loop {
        let first = all.iter().enumerate().find_map(|(at, (answer, _))| answer.try_recv().ok().map(|answer| (at, answer)));
        match first {
            Some((at, Answered::Response(response))) => break (at, response),
            Some(_) => panic!("a WebSocket"),
            None => assert!(Instant::now() < end, "all are read"),
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(response.headers.get("atproto-repo-rev"), Some(late.rev.as_str()));
    let (_, mut sent) = all.remove(place);
    sent.write(br#"{"feed":[]}"#);
    drop((response, sent));
    for (answer, mut sent) in all {
        assert!(answer.try_recv().is_err());
        sent.write(br#"{"feed":[]}"#);
        assert_eq!(texts(&answered(answer), "feed"), ["new"]);
    }
    assert_eq!(texts(&late.ask(TIMELINE, 200, &feed(&[])), "feed"), ["new"]);
}

/// None of this happens unless the operator names an AppView, whoever is asked.
#[test]
fn without_an_appview_there_is_nothing_to_add_to() {
    let site = Site::with(|config| config.any_service = true);
    let did = site.alice.at("did");
    let late = Late { site, did, rev: "3kaaaaaaaaa2a".into(), patience: Duration::ZERO };
    late.write("app.bsky.feed.like", "3kaaaaaaaaa2a", &format!(r#""subject":{{"uri":"at://{SOMEBODY}/a.b.c/d","cid":"{CID}"}}"#));
    let late = Late { rev: late.now(), ..late };
    late.write("app.bsky.actor.profile", "self", r#""displayName":"New""#);
    late.post("3kaaaaaaaab2a", r#""text":"new""#);
    let own = format!(r#"{{"did":"{}","displayName":"As before","description":"x"}}"#, late.did);
    let uri = format!("at://{}/app.bsky.feed.post/3kaaaaaaaab2a", late.did);
    let methods = [
        ("app.bsky.actor.getProfile", "actor=x.test".to_string(), own.clone()),
        ("app.bsky.actor.getProfiles", "actors=x.test".into(), format!(r#"{{"profiles":[{own}]}}"#)),
        ("app.bsky.feed.getActorLikes", "actor=x.test".into(), feed(&[item(&late.did, EARLY)])),
        ("app.bsky.feed.getAuthorFeed", "actor=x.test".into(), feed(&[item(&late.did, EARLY)])),
        (TIMELINE, "limit=9".into(), feed(&[])),
        (THREAD, format!("uri={uri}"), format!(r#"{{"thread":{}}}"#, thread_view(&view(&uri, SOMEBODY, EARLY), ""))),
    ];
    for (method, query, body) in methods {
        let what = format!("{method}?{query}");
        answered(late.get(&what)).is(400, "InvalidRequest", &format!("No service configured for {method}"));
        let answer = late.site.begin(Method::Get, &what, &[("Atproto-Proxy", "did:web:chat.zz#bsky_chat"), ("Accept-Encoding", "br")], &late.site.session);
        let mut sent = late.site.next();
        if sent.first.contains("did.json") {
            sent.answer(200, "", br##"{"id":"did:web:chat.zz","service":[{"id":"#bsky_chat","type":"X","serviceEndpoint":"https://chat.zz"}]}"##);
            sent = late.site.next();
        }
        assert_eq!((sent.first.as_str(), sent.headers["accept-encoding"].as_str()), (format!("GET https://chat.zz/xrpc/{what} HTTP/1.1").as_str(), "br"));
        sent.answer(200, &late.head(), body.as_bytes());
        let reply = answered(answer);
        assert_eq!((reply.text(), reply.headers.get("atproto-upstream-lag")), (body, None), "{method}");
    }
}

// ---- What there is to add

#[test]
fn what_an_appview_would_not_show_is_not_shown() {
    let late = Late::new();
    let world = &late.site.world;
    late.put("app.bsky.feed.post", "3kaaaaaaaab2a", &format!(r#""validate":false,"record":{{"$type":"app.bsky.feed.post","text":7,"createdAt":"{EARLY}"}}"#));
    let long = "x".repeat(700);
    late.put("app.bsky.actor.profile", "self", &format!(r#""validate":false,"record":{{"$type":"app.bsky.actor.profile","displayName":"{long}"}}"#));
    late.is_left(TIMELINE, &feed(&[]));
    let (uri, cid) = late.post("3kaaaaaaaac2a", r#""text":"bad""#);
    late.post("3kaaaaaaaad2a", r#""text":"good""#);
    let reply = late.ask(TIMELINE, 200, &feed(&[]));
    assert_eq!((texts(&reply, "feed"), reply.has("feed/0/post/author/displayName")), (vec!["good".into(), "bad".into()], false));
    let down = format!(r#"{{"subject":{{"$type":"com.atproto.repo.strongRef","uri":"{uri}","cid":"{cid}"}},"takedown":{{"applied":true,"ref":"1"}}}}"#);
    go(world, &Ask::post("com.atproto.admin.updateSubjectStatus", &down).admin()).ok();
    assert_eq!(texts(&late.ask(TIMELINE, 200, &feed(&[])), "feed"), ["good"]);
    // One that is gone
    let gone = format!(r#"{{"repo":"{}","collection":"app.bsky.feed.post","rkey":"3kaaaaaaaad2a"}}"#, late.did);
    go(world, &Ask::post("com.atproto.repo.deleteRecord", &gone).bearer(&late.site.session)).ok();
    late.is_left(TIMELINE, &feed(&[]));
}

/// Somebody who has just come knows more of themselves than anybody else, but nobody knows whether the rev is one of theirs.
#[test]
fn an_account_that_has_nothing_old() {
    let site = Site::new();
    let did = site.alice.at("did");
    let late = Late { site, did, rev: String::new(), patience: Duration::ZERO };
    let late = Late { rev: late.now(), ..late };
    late.post("3kaaaaaaaab2a", r#""text":"first""#);
    late.is_left(TIMELINE, &feed(&[]));
    let late = Late { rev: late.now(), ..late };
    late.post("3kaaaaaaaac2a", r#""text":"second""#);
    assert_eq!(texts(&late.ask(TIMELINE, 200, &feed(&[])), "feed"), ["second"]);

    // It has written something, but no post.
    let site = Site::new();
    let did = site.alice.at("did");
    let late = Late { site, did, rev: String::new(), patience: Duration::ZERO };
    late.write("app.bsky.graph.follow", "3kaaaaaaaaa2a", &format!(r#""subject":"{SOMEBODY}""#));
    let late = Late { rev: late.now(), ..late };
    late.post("3kaaaaaaaab2a", r#""text":"first""#);
    assert_eq!(texts(&late.ask(TIMELINE, 200, &feed(&[])), "feed"), ["first"]);
}

#[test]
fn how_much_is_added() {
    let late = Late::new();
    for number in 0..25u8 {
        late.post(&format!("3kaaaaaaab{}2a", (b'a' + number) as char), &format!(r#""text":"{number}""#));
    }
    let expected: Vec<String> = (5..25).rev().map(|number| number.to_string()).collect();
    assert_eq!(texts(&late.ask(TIMELINE, 200, &feed(&[])), "feed"), expected);
}

/// How far they are behind is as long as the oldest of what they lack has been here.
#[test]
fn how_late_they_are() {
    let late = Late::new();
    late.post("3kaaaaaaaab2a", r#""text":"one""#);
    std::thread::sleep(Duration::from_millis(60));
    late.post("3kaaaaaaaac2a", r#""text":"two""#);
    let lag = || late.ask(TIMELINE, 200, &feed(&[])).headers.get("atproto-upstream-lag").unwrap().parse::<u64>().unwrap();
    assert!(lag() >= 60);
    late.write("app.bsky.actor.profile", "self", r#""displayName":"New""#);
    assert!(lag() >= 60);
}

/// Not more than 256 KB, but for the one that goes beyond.
#[test]
fn how_large_that_may_be() {
    let late = Late::new();
    let long = "x".repeat(150_000);
    for (key, text) in [("b", "one"), ("c", "two"), ("d", "three")] {
        late.post(&format!("3kaaaaaaaa{key}2a"), &format!(r#""text":"{text}","long":"{long}""#));
    }
    assert_eq!(texts(&late.ask(TIMELINE, 200, &feed(&[])), "feed"), ["three", "two"]);
}

/// The revs of an account that has come from elsewhere may be ahead of the time.
#[test]
fn nothing_was_written_in_the_future() {
    let late = Late::new();
    let ahead = Tid::from_parts((now_ms() + 3_600_000) * 1000, 0).unwrap();
    assert!(late.site.world.server.tids.lock().unwrap().pass(ahead));
    late.post("3kaaaaaaaab2a", r#""text":"new""#);
    assert!(late.now() > ahead.to_text());
    let reply = late.ask(TIMELINE, 200, &feed(&[]));
    let at = reply.at("feed/0/post/indexedAt");
    let next_hour = late.site.world.server.tids.lock().unwrap().next(0).micros() / 1000;
    assert!(at.as_str() < server_time(next_hour).as_str(), "{at}");
    assert!(reply.headers.get("atproto-upstream-lag").unwrap().parse::<u64>().unwrap() < 60_000);
}

/// As the server writes a time that is less than a day ahead.
fn server_time(ms: u64) -> String {
    let seconds = ms / 1000 % 86_400;
    let days = ms / 86_400_000;
    let (mut year, mut left) = (1970, days);
    loop {
        let length = if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) { 366 } else { 365 };
        if left < length {
            break;
        }
        left -= length;
        year += 1;
    }
    let leap = if year % 4 == 0 { 29 } else { 28 };
    let mut month = 1;
    for length in [31, leap, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31] {
        if left < length {
            break;
        }
        left -= length;
        month += 1;
    }
    format!("{year:04}-{month:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z", left + 1, seconds / 3600, seconds / 60 % 60, seconds % 60, ms % 1000)
}

// ---- Quotes

const QUOTED: &str = "at://did:plc:bbbbbbbbbbbbbbbbbbbbbbbb/app.bsky.feed.post/q";

fn quote(uri: &str) -> String {
    format!(r#""text":"a","embed":{{"$type":"app.bsky.embed.record","record":{{"uri":"{uri}","cid":"{CID}"}}}}"#)
}

/// `at://a/b/c` as it is in a query.
fn escaped(uri: &str) -> String {
    uri.replace(':', "%3A").replace('/', "%2F")
}

impl Late {
    /// Answers the timeline, and then what we ask for it, by a part of the URL. Gives what was asked and with what token.
    #[track_caller]
    fn quoting(&self, answers: &[(&str, u16, &str)]) -> (Reply, Vec<(String, BTreeMap<String, String>)>) {
        let answer = self.get(TIMELINE);
        self.site.next().answer(200, &self.head(), feed(&[]).as_bytes());
        let mut asked = Vec::new();
        for number in 0..answers.len() {
            let sent = self.site.next();
            if number == 0 {
                std::thread::sleep(self.patience);
            }
            let (_, status, body) = answers.iter().find(|answer| sent.first.contains(answer.0)).unwrap_or_else(|| panic!("{}", sent.first));
            asked.push((sent.first.clone(), sent.headers.clone()));
            sent.answer(*status, JSON, body.as_bytes());
        }
        (answered(answer), asked)
    }
}

#[test]
fn what_a_new_post_quotes() {
    let late = Late::new();
    late.post("3kaaaaaaaab2a", &quote(QUOTED));
    late.post("3kaaaaaaaac2a", &quote("at://bob.test/app.bsky.feed.post/r"));
    late.post("3kaaaaaaaad2a", &quote("at://did:plc:bbbbbbbbbbbbbbbbbbbbbbbb/app.bsky.feed.post/gone"));
    late.post("3kaaaaaaaae2a", &quote(QUOTED));
    late.post("3kaaaaaaaaf2a", &quote(&format!("at://{SOMEBODY}/app.bsky.graph.starterpack/s")));
    // Another's post with a key that somebody's has too
    let twin = "at://did:plc:cccccccccccccccccccccccc/app.bsky.feed.post/q";
    late.post("3kaaaaaaaag2a", &quote(twin));
    let view = |key: &str, more: &str| format!(r#"{{"uri":"at://{SOMEBODY}/app.bsky.feed.post/{key}","cid":"{CID}","author":{{"did":"{SOMEBODY}"}},"record":{{"text":"{key}"}},"likeCount":7,"labels":[],"indexedAt":"{EARLY}"{more}}}"#);
    let posts = format!(r#"{{"posts":[{},{}]}}"#, view("r", ""), view("q", r#","embed":{"a":1}"#));
    let (reply, asked) = late.quoting(&[("getPosts", 200, &posts)]);
    let record = |at: usize| {
        let mut out = Vec::new();
        json::write(&crate::world::dig(&reply.json(), &format!("feed/{at}/post/embed")).unwrap(), &mut out);
        String::from_utf8(out).unwrap()
    };
    let shown = |key: &str, more: &str| format!(r#"{{"$type":"app.bsky.embed.record#view","record":{{"$type":"app.bsky.embed.record#viewRecord","uri":"at://{SOMEBODY}/app.bsky.feed.post/{key}","cid":"{CID}","author":{{"did":"{SOMEBODY}"}},"labels":[],"indexedAt":"{EARLY}","value":{{"text":"{key}"}}{more}}}}}"#);
    let missing = |uri: &str| format!(r#"{{"$type":"app.bsky.embed.record#view","record":{{"$type":"app.bsky.embed.record#viewNotFound","uri":"{uri}","notFound":true}}}}"#);
    assert_eq!(record(5), shown("q", r#","embeds":[{"a":1}]"#));
    assert_eq!(record(4), shown("r", ""));
    assert_eq!(record(3), missing("at://did:plc:bbbbbbbbbbbbbbbbbbbbbbbb/app.bsky.feed.post/gone"));
    assert_eq!(record(2), record(5));
    assert_eq!(record(0), missing(twin));
    assert_eq!(record(1), missing(&format!("at://{SOMEBODY}/app.bsky.graph.starterpack/s")));

    // One question for all of them, as the account, and for this method alone
    let uris = ["at://bob.test/app.bsky.feed.post/r", &format!("at://{SOMEBODY}/app.bsky.feed.post/gone"), QUOTED, twin].map(|uri| format!("uris={}", escaped(uri)));
    assert_eq!(asked[0].0, format!("GET https://view.zz/xrpc/app.bsky.feed.getPosts?{} HTTP/1.1", uris.join("&")));
    let headers = &asked[0].1;
    let names: Vec<&str> = headers.keys().map(|name| name.as_str()).filter(|name| !["host", "connection", "content-length"].contains(name)).collect();
    assert_eq!(names, ["accept", "authorization", "egress-max-body", "egress-redirects", "egress-timeout-ms"]);
    assert_eq!((headers["egress-max-body"].as_str(), headers["egress-redirects"].as_str()), ("1048576", "0"));
    let claims = claims(&late.site.world, &late.site.alice, headers["authorization"].strip_prefix("Bearer ").unwrap());
    let number = |name: &str| match claims.get(name) {
        Some(Json::Number(number)) => number.parse::<u64>().unwrap(),
        _ => panic!("no {name}"),
    };
    assert_eq!((claims.get("aud").and_then(|aud| aud.text()), claims.get("lxm").and_then(|lxm| lxm.text())), (Some("did:web:view.zz"), Some("app.bsky.feed.getPosts")));
    assert!(number("exp") == number("iat") + 60 && number("iat").abs_diff(now_ms() / 1000) < 20);
}

#[test]
fn feeds_and_lists_in_posts() {
    // Long enough for a token to be another, if the handler made it anew. Then it would ask again.
    let mut late = Late::new();
    late.patience = Duration::from_millis(1100);
    let maker = |key: &str| format!("at://{SOMEBODY}/app.bsky.feed.generator/{key}");
    let people = format!("at://{SOMEBODY}/app.bsky.graph.list/l");
    let media = |uri: &str, kind: &str| format!(r#""text":"a","embed":{{"$type":"app.bsky.embed.recordWithMedia","record":{{"record":{{"uri":"{uri}","cid":"{CID}"}}}},"media":{kind}}}"#);
    let page = r#"{"$type":"app.bsky.embed.external","external":{"uri":"https://x.test","title":"t","description":"d"}}"#;
    late.post("3kaaaaaaaab2a", &quote(&maker("g")));
    late.post("3kaaaaaaaac2a", &media(&people, page));
    // Nobody has a view of this yet, so nobody asks for what it quotes either.
    late.post("3kaaaaaaaad2a", &media(QUOTED, &format!(r#"{{"$type":"app.bsky.embed.video","video":{{"$type":"blob","ref":{{"$link":"{}"}},"mimeType":"video/mp4","size":1}}}}"#, video(&late))));
    let answers = [("getFeedGenerator?feed=", 200, r#"{"view":{"did":"did:web:g"}}"#), ("getList?list=", 200, r#"{"list":{"name":"L"}}"#)];
    let (reply, asked) = late.quoting(&answers);
    assert_eq!(asked[0].0, format!("GET https://view.zz/xrpc/app.bsky.feed.getFeedGenerator?feed={} HTTP/1.1", escaped(&maker("g"))));
    assert_eq!(asked[1].0, format!("GET https://view.zz/xrpc/app.bsky.graph.getList?list={} HTTP/1.1", escaped(&people)));
    late.patience = Duration::ZERO;
    assert!(late.site.is_quiet() && !reply.has("feed/0/post/embed"));
    assert_eq!((reply.at("feed/1/post/embed/$type"), reply.at("feed/1/post/embed/media/external/title")), ("app.bsky.embed.recordWithMedia#view".into(), "t".into()));
    assert_eq!((reply.at("feed/1/post/embed/record/record/$type"), reply.at("feed/1/post/embed/record/record/name")), ("app.bsky.graph.defs#listView".into(), "L".into()));
    assert_eq!((reply.at("feed/2/post/embed/record/$type"), reply.at("feed/2/post/embed/record/did")), ("app.bsky.feed.defs#generatorView".into(), "did:web:g".into()));
    // No two tokens are the same, not even for the same method.
    late.post("3kaaaaaaaae2a", &quote(&maker("h")));
    let (_, asked) = late.quoting(&[answers[0], answers[1], answers[0]]);
    let ids: Vec<String> = asked.iter().map(|(_, headers)| claims(&late.site.world, &late.site.alice, headers["authorization"].strip_prefix("Bearer ").unwrap())).map(|claims| claims.get("jti").and_then(|id| id.text()).unwrap().to_string()).collect();
    assert!(ids[0] != ids[1] && ids[1] != ids[2] && ids[0] != ids[2] && ids.iter().all(|id| id.len() == 32), "{ids:?}");

    // If one of them can't be had, or there are too many, the answer is as it was.
    let as_it_was = feed(&[]);
    let missing = ("generator%2Fh", 400, r#"{"error":"x"}"#);
    let (reply, asked) = late.quoting(&[missing, answers[0]]);
    assert_eq!((reply.text(), asked.len()), (as_it_was.clone(), 2));
    late.post("3kaaaaaaaaf2a", &quote(&maker("i")));
    let (reply, _) = late.quoting(&[answers[0], answers[1], answers[0]]);
    assert_eq!(reply.text(), as_it_was);
    assert!(late.site.is_quiet());
}

fn video(late: &Late) -> String {
    late.site.world.ask(&Ask::upload("com.atproto.repo.uploadBlob", "video/mp4", b"v").bearer(&late.site.session)).ok().at("blob/ref/$link")
}

#[test]
fn a_quote_that_nobody_tells_us() {
    let late = Late::new();
    late.post("3kaaaaaaaab2a", &quote(QUOTED));
    for (status, body) in [(500, "{}"), (404, r#"{"posts":[]}"#), (200, "{}"), (200, "no JSON"), (302, r#"{"posts":[]}"#)] {
        let (reply, _) = late.quoting(&[("getPosts", status, body)]);
        assert_eq!((reply.status, reply.text(), reply.headers.get("atproto-repo-rev")), (200, feed(&[]), Some(late.rev.as_str())), "{status} {body}");
    }
    let (reply, _) = late.quoting(&[("getPosts", 200, r#"{"posts":[]}"#)]);
    assert_eq!(reply.at("feed/0/post/embed/record/$type"), "app.bsky.embed.record#viewNotFound");
}

// ---- Threads

fn reply_to(root: &(String, String), parent: &(String, String), text: &str) -> String {
    let link = |to: &(String, String)| format!(r#"{{"uri":"{}","cid":"{}"}}"#, to.0, to.1);
    format!(r#""text":"{text}","reply":{{"root":{},"parent":{}}}"#, link(root), link(parent))
}

#[test]
fn replies_are_in_their_thread() {
    let late = Late::new();
    let top = (format!("at://{SOMEBODY}/app.bsky.feed.post/t"), CID.to_string());
    let below = (format!("at://{SOMEBODY}/app.bsky.feed.post/b"), CID.to_string());
    let one = late.post("3kaaaaaaaab2a", &reply_to(&top, &top, "one"));
    late.post("3kaaaaaaaac2a", &reply_to(&top, &one, "to one"));
    late.post("3kaaaaaaaad2a", &reply_to(&top, &below, "to below"));
    late.post("3kaaaaaaaae2a", &reply_to(&top, &top, "two"));
    // These are of other threads, or of none.
    late.post("3kaaaaaaaaf2a", &reply_to(&one, &top, "elsewhere"));
    late.post("3kaaaaaaaag2a", r#""text":"alone""#);
    let what = format!("{THREAD}?uri={}", top.0);
    let show = |thread: &str| late.ask(&what, 200, &format!(r#"{{"thread":{thread}}}"#));

    let bare = show(&thread_view(&view(&top.0, SOMEBODY, EARLY), ""));
    assert_eq!(texts(&bare, "thread/replies"), ["two", "one"]);
    assert_eq!(texts(&bare, "thread/replies/1/replies"), ["to one"]);
    assert_eq!(bare.at("thread/replies/1/$type"), "app.bsky.feed.defs#threadViewPost");
    assert!(!bare.text().contains("to below") && !bare.text().contains("elsewhere") && !bare.text().contains("alone"));
    assert!(bare.headers.get("atproto-upstream-lag").is_some());

    // Only a thread has replies, whatever else looks like one.
    let gone = format!(r#"{{"$type":"app.bsky.feed.defs#notFoundPost","uri":"x","post":{{"uri":"{}"}},"replies":[]}}"#, below.0);
    let others = format!(r#","replies":[{gone},{}]"#, thread_view(&view(&below.0, SOMEBODY, EARLY), r#","replies":[]"#));
    let full = show(&thread_view(&view(&top.0, SOMEBODY, EARLY), &others));
    assert_eq!((full.at("thread/replies/0/post/record/text"), full.at("thread/replies/1/post/record/text")), ("two".into(), "one".into()));
    assert_eq!((full.at("thread/replies/2/uri"), full.at("thread/replies/3/post/uri")), ("x".into(), below.0.clone()));
    assert_eq!(texts(&full, "thread/replies/3/replies"), ["to below"]);
    assert!(full.text().contains(&gone));

    // From a reply on: what is below it belongs to the same root.
    let inner = view(&below.0, SOMEBODY, EARLY).replace(r#""text":"x""#, &format!(r#""text":"x",{}"#, reply_to(&top, &top, "").split_once(',').unwrap().1));
    let part = show(&thread_view(&inner, ""));
    assert_eq!(texts(&part, "thread/replies"), ["to below"]);
    // Of another thread nothing is.
    let other = thread_view(&view(&format!("at://{SOMEBODY}/app.bsky.feed.post/o"), SOMEBODY, EARLY), "");
    assert_eq!(show(&other).text(), format!(r#"{{"thread":{other}}}"#));
    let missing = r#"{"$type":"app.bsky.feed.defs#notFoundPost","uri":"x","notFound":true}"#;
    let missing_still = show(missing);
    assert_eq!(missing_still.text(), format!(r#"{{"thread":{missing}}}"#));
    assert!(missing_still.headers.get("atproto-upstream-lag").is_some());
}

#[test]
fn a_post_that_the_appview_does_not_know_yet() {
    let late = Late::new();
    let top = late.post("3kaaaaaaaab2a", r#""text":"top""#);
    late.post("3kaaaaaaaac2a", &reply_to(&top, &top, "reply"));
    let missing = r#"{"error":"NotFound","message":"Post not found"}"#;
    let show = |uri: &str, status: u16, body: &str| late.ask(&format!("{THREAD}?uri={uri}"), status, body);
    for uri in [top.0.clone(), top.0.replace(&late.did, "alice.pds.test"), top.0.replace(&late.did, "Alice.PDS.test")] {
        let reply = show(&uri, 400, missing).ok();
        assert_eq!((reply.at("thread/$type"), reply.at("thread/post/uri")), ("app.bsky.feed.defs#threadViewPost".into(), top.0.clone()));
        assert_eq!((texts(&reply, "thread/replies"), reply.has("thread/parent")), (vec!["reply".to_string()], false));
        assert!(reply.headers.get("atproto-upstream-lag").is_some());
    }
    // Not these
    let not_found = |uri: &str| show(uri, 400, missing).is(400, "NotFound", "Post not found");
    not_found(&top.0.replace(&late.did, SOMEBODY));
    not_found(&top.0.replace(&late.did, "bob.pds.test"));
    not_found(&format!("at://{}/app.bsky.feed.post/3kaaaaaaaaa2a", late.did));
    not_found(&format!("at://{}/app.bsky.feed.like/3kaaaaaaaab2a", late.did));
    not_found(&format!("at://{}", late.did));
    show(&top.0, 400, r#"{"error":"Other","message":"x"}"#).is(400, "Other", "x");
    show(&top.0, 500, r#"{"error":"InternalServerError","message":"x"}"#).is(502, "InternalServerError", "x");
    show(&top.0, 400, "no JSON").is(400, "InvalidRequest", "Invalid Request");
    // One that says that it replies to itself doesn't.
    let own = (format!("at://{}/app.bsky.feed.post/3kaaaaaaaad2a", late.did), CID.to_string());
    late.post("3kaaaaaaaad2a", &reply_to(&own, &own, "itself"));
    let answer = late.get(&format!("{THREAD}?uri={}", own.0));
    for _ in 0..2 {
        late.site.next().answer(400, &late.head(), missing.as_bytes());
    }
    let reply = answered(answer).ok();
    assert_eq!((reply.at("thread/post/record/text"), reply.has("thread/replies")), ("itself".into(), false));
    // No other method has such an answer.
    late.ask(TIMELINE, 400, missing).is(400, "NotFound", "Post not found");
}

#[test]
fn what_is_above_a_new_post() {
    let late = Late::new();
    let top = (format!("at://{SOMEBODY}/app.bsky.feed.post/t"), CID.to_string());
    let (uri, _) = late.post("3kaaaaaaaab2a", &reply_to(&top, &top, "reply"));
    let missing = r#"{"error":"NotFound","message":"Post not found"}"#;
    let above = format!(r#"{{"thread":{}}}"#, thread_view(&view(&top.0, SOMEBODY, EARLY), r#","replies":[]"#));
    let show = |query: &str, status: u16, body: &str| {
        let answer = late.get(&format!("{THREAD}?uri={uri}{query}"));
        late.site.next().answer(400, &late.head(), missing.as_bytes());
        let sent = late.site.next();
        let first = sent.first.clone();
        sent.answer(status, JSON, body.as_bytes());
        (answered(answer).ok(), first)
    };
    let (reply, asked) = show("&parentHeight=3&depth=5", 200, &above);
    assert_eq!(asked, format!("GET https://view.zz/xrpc/{THREAD}?uri={}&parentHeight=3&depth=0 HTTP/1.1", escaped(&top.0)));
    assert_eq!((reply.at("thread/parent/post/uri"), reply.at("thread/post/record/text")), (top.0.clone(), "reply".into()));
    let (_, asked) = show("", 200, &above);
    assert!(asked.contains("&parentHeight=80&depth=0 "), "{asked}");
    // Without it there is still the post.
    for (status, body) in [(400, missing), (500, "x"), (200, "x"), (200, "{}")] {
        let (reply, _) = show("", status, body);
        assert_eq!((reply.at("thread/post/uri"), reply.has("thread/parent")), (uri.clone(), false));
    }
}

/// As old clients write several values.
#[test]
fn parameters_in_brackets() {
    let late = Late::new();
    let is_right = |what: &str| {
        let answer = late.get(what);
        let sent = late.site.next();
        // The other server gets them as they came.
        assert_eq!(sent.first, format!("GET https://view.zz/xrpc/{what} HTTP/1.1"));
        sent.answer(200, "", b"");
        answered(answer);
    };
    for name in ["actors", "actors[]", "actors[0]", "actors[12]"] {
        is_right(&format!("app.bsky.actor.getProfiles?{name}=x.test&{name}=y.test"));
    }
    is_right(&format!("{THREAD}?uri[]=at://x.test/a.b.c/d&depth[0]=3"));
    let is_wrong = |what: &str, message: &str| answered(late.get(what)).is(400, "InvalidRequest", message);
    let none = "Invalid app.bsky.actor.getProfiles params: Missing required key \"actors\"";
    for name in ["actors[x]", "actors[0", "actors]", "a[]", "actors[][]", "actors[-1]"] {
        is_wrong(&format!("app.bsky.actor.getProfiles?{name}=x.test"), none);
    }
    // Behind those that are written as they should be
    let answer = answered(late.get("app.bsky.actor.getProfiles?actors[]=a%20b&actors=c%20d"));
    assert!(answer.at("message").contains("(got \"c%20d\")") && !answer.at("message").contains("a%20b"), "{}", answer.text());
    is_wrong("app.bsky.actor.getProfile?actor[]=x.test", "Invalid app.bsky.actor.getProfile params: Missing required key \"actor\"");
}
