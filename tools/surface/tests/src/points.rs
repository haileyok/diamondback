//! What a request really writes costs points: the nodes of the tree, the rows, a whole repository, the preferences. What records cost by their
//! size is in `records`.

use crate::accounts::proxy::services;
use crate::accounts::sessions::{app_password, go, sign_in};
use crate::accounts::status::meanwhile;
use crate::accounts::steps::rows;
use crate::moving::{CAR, Elsewhere, IMPORT, Records, note, notes};
use crate::records::{Home, NOTE, create, delete, update};
use crate::world::{Ask, Reply, World};
use mst::Blocks;
use std::cell::Cell;
use syntax::Tid;

const PUT: &str = "app.bsky.actor.putPreferences";
/// Of a create, an update and a delete at the reference
const CREATE: u32 = 3;
const UPDATE: u32 = 2;
const DELETE: u32 = 1;

/// An account, and how many points it has left in this hour.
pub struct Meter {
    pub home: Home,
    left: Cell<u32>,
}

impl Meter {
    pub fn new() -> Meter {
        let home = Home::of(World::with(|config| {
            services(config);
            config.has_rate_limits = true;
        }));
        // Up to here a client's own limit is the nearer one.
        let refused = home.apply(&vec![create(NOTE, "a", "{}"); 800], "");
        refused.is(400, "InvalidRequest", "Too many writes. Max: 200");
        let left = Cell::new(left(&refused));
        assert_eq!(left.get(), 2600);
        Meter { home, left }
    }

    #[track_caller]
    fn costs(&self, reply: Reply, points: u32) -> Reply {
        let now = left(&reply);
        assert_eq!(self.left.replace(now) - now, points, "{} {}", reply.status, reply.text());
        reply
    }

    fn import(&self, records: &Records) -> Reply {
        let file = Elsewhere::with(&self.home.did, records).file();
        self.home.world.ask(&Ask::upload(IMPORT, CAR, &file).bearer(&self.home.token))
    }

    /// How many points for writing were spent since the last look.
    pub fn spent(&self) -> u32 {
        let now = left(&self.home.delete("com.example.none", "a", "").ok());
        self.left.replace(now) - now - DELETE
    }

    /// How long the root of the tree is.
    fn root(&self) -> usize {
        let view = self.home.view();
        view.blocks().get(&view.head().unwrap().data).ok().unwrap().len()
    }

    /// Leaves fewer points than so many.
    pub fn spend(&self, points: u32) {
        while self.left.get() >= points {
            self.costs(self.home.delete("com.example.none", "a", ""), DELETE).ok();
        }
    }

    /// All that a write could change.
    pub fn state(&self) -> (String, String, Vec<(String, Vec<u8>)>, usize) {
        let (commit, rev) = self.home.head();
        (commit, rev, rows(&self.home.world, self.home.number, ""), self.home.world.events().len())
    }
}

#[track_caller]
pub fn left(reply: &Reply) -> u32 {
    assert_eq!(reply.headers.get("ratelimit-policy"), Some("5000;w=3600"), "{}", reply.text());
    reply.headers.get("ratelimit-remaining").unwrap().parse().unwrap()
}

#[track_caller]
fn is_over(reply: &Reply) {
    reply.is(429, "RateLimitExceeded", "Rate Limit Exceeded");
    assert_eq!(left(reply), 0);
    assert!(reply.headers.get("retry-after").is_some());
}

/// The record keys that somebody picks who wants a large tree: so long that a node has some 560 bytes for each, and all with their place in the lowest
/// layer. So the whole tree is one node, which every write writes again.
fn picked() -> impl Iterator<Item = String> {
    let keys = (0..).map(|number| format!("{number:05}{}", "x".repeat(495)));
    keys.filter(|rkey| hash::sha256(format!("{NOTE}/{rkey}").as_bytes())[0] >= 64)
}

fn tree_of(count: usize) -> Records {
    picked().take(count).map(|rkey| (format!("{NOTE}/{rkey}"), note(&rkey[..5]))).collect()
}

#[test]
fn a_tree_that_takes_much_costs_more_points() {
    // (records, the least that the node has, the points beside the reference's)
    for (count, least, more) in [(60, 33_000, 0), (80, 44_000, 0), (110, 60_000, 1), (140, 76_000, 2), (200, 110_000, 4), (1010, 556_000, 26)] {
        let meter = Meter::new();
        let home = &meter.home;
        assert_eq!(meter.import(&tree_of(count)).status, 200);
        meter.left.set(left(&home.delete(NOTE, "none", "")));
        assert!((least..least + 3000).contains(&meter.root()), "{count}: {}", meter.root());
        let rkeys: Vec<String> = picked().skip(count).take(4).collect();
        let rkey = rkeys[0].as_str();
        meter.costs(home.create(NOTE, rkey, r#"{"x":1}"#), CREATE + more).ok();
        meter.costs(home.put(NOTE, rkey, r#"{"x":2}"#, ""), UPDATE + more).ok();
        // Nothing changes, so no tree is made.
        let state = meter.state();
        meter.costs(home.put(NOTE, rkey, r#"{"x":2}"#, ""), UPDATE).ok();
        meter.costs(home.delete(NOTE, "none", ""), DELETE).ok();
        assert_eq!(meter.costs(home.create(NOTE, rkey, "{}"), CREATE).status, 400);
        assert!(meter.state() == state);
        meter.costs(home.delete(NOTE, rkey, ""), DELETE + more).ok();
        // For one that names a blob which isn't there the tree is made too.
        let blob = r#"{"$type":"blob","ref":{"$link":"bafkreihdwdcefgh4dqkjv67uzcmw7ojee6xedzdetojuzjevtenxquvyku"},"mimeType":"image/png","size":5}"#;
        let state = meter.state();
        let refused = meter.costs(home.create(NOTE, rkey, &format!(r#"{{"x":{blob}}}"#)), CREATE + more);
        refused.is(400, "BlobNotFound", "Could not find blob: bafkreihdwdcefgh4dqkjv67uzcmw7ojee6xedzdetojuzjevtenxquvyku");
        assert!(meter.state() == state);
        // The large record costs by its size too.
        let large = format!(r#"{{"x":"{}"}}"#, "x".repeat(50_000));
        meter.costs(home.create(NOTE, rkey, &large), CREATE + 2 + more).ok();
        meter.costs(home.delete(NOTE, rkey, ""), DELETE + more).ok();
        // Each write of an applyWrites may take as much as one that comes alone, and all of them write the node once.
        meter.costs(home.apply(&[create(NOTE, rkey, "{}")], ""), CREATE + more).ok();
        let four = [create(NOTE, &rkeys[1], "{}"), create(NOTE, &rkeys[2], "{}"), update(NOTE, rkey, r#"{"x":3}"#), delete(NOTE, rkey)];
        meter.costs(home.apply(&four, ""), 2 * CREATE + UPDATE + DELETE + more.saturating_sub(7)).ok();
    }
}

#[test]
fn ordinary_writes_cost_what_they_cost_at_the_reference() {
    let meter = Meter::new();
    let home = &meter.home;
    let micros = 1_700_000_000_000_000u64;
    let tid = |number: u64| Tid::from_parts(micros + number * 7_000_001, 3).unwrap().to_text();
    let records: Records = (0..10_000).map(|number| (format!("{NOTE}/{}", tid(number)), note("a"))).collect();
    let file = Elsewhere::with(&home.did, &records).file();
    home.world.ask(&Ask::upload(IMPORT, CAR, &file).bearer(&home.token)).ok();
    meter.left.set(left(&home.delete(NOTE, "none", "")));
    // At the end, as new records come, and all over the tree
    for number in 0..100 {
        meter.costs(home.create(NOTE, &tid(20_000 + number), "{}"), CREATE).ok();
        meter.costs(home.put(NOTE, &tid(number * 97), r#"{"x":1}"#, ""), UPDATE).ok();
        meter.costs(home.delete(NOTE, &tid(number * 89 + 1), ""), DELETE).ok();
    }
    let writes: Vec<String> = (0..200).map(|number| delete(NOTE, &tid(9_700 + number))).collect();
    meter.costs(home.apply(&writes, ""), 200).ok();
}

#[test]
fn a_commit_without_a_write_costs_a_point() {
    // It takes some room as well.
    let meter = Meter::new();
    let before = meter.home.head();
    meter.costs(meter.home.apply(&[], ""), 1).ok();
    assert_ne!(meter.home.head(), before);
    meter.spend(1);
    let state = meter.state();
    is_over(&meter.home.apply(&[], ""));
    assert!(meter.state() == state);
}

#[test]
fn what_is_too_much_is_not_written() {
    let meter = Meter::new();
    let home = &meter.home;
    meter.import(&tree_of(1000)).ok();
    meter.left.set(left(&home.delete(NOTE, "none", "")));
    meter.spend(DELETE + 26);
    let state = meter.state();
    let submits = home.world.server.store.standin_submits();
    let rkey = picked().next().unwrap();
    // It has points left, but not as many as this delete costs. They are gone with it.
    is_over(&home.delete(NOTE, &rkey, ""));
    assert!(meter.state() == state);
    // From now on nobody looks at what it asks for. These would be other errors.
    let old = r#","swapCommit":"bafyreidfayvfuwqa7qlnopdjiqrxzs6blmoeu4rujcjtnci5beludirz2a""#;
    is_over(&home.delete(NOTE, &rkey, old));
    is_over(&home.put(NOTE, "a", "{}", old));
    is_over(&home.apply(&[update(NOTE, "none", "{}")], ""));
    is_over(&home.world.ask(&Ask::post(PUT, r#"{"preferences":[{"$type":"com.example.a"}]}"#).bearer(&home.token)));
    is_over(&home.world.ask(&Ask::upload(IMPORT, CAR, b"no file").bearer(&home.token)));
    assert!(meter.state() == state);
    assert_eq!(home.world.server.store.standin_submits(), submits);
}

#[test]
fn an_event_that_is_too_large_costs_as_much_as_the_largest() {
    let meter = Meter::new();
    let home = &meter.home;
    meter.import(&tree_of(3400)).ok();
    meter.left.set(left(&home.delete(NOTE, "none", "")));
    assert!((1_870_000..1_880_000).contains(&meter.root()), "{}", meter.root());
    let state = meter.state();
    let rkeys: Vec<String> = picked().skip(3400).take(1).collect();
    // 60 KB of record and 1.87 MB of tree are one event, and 180 KB of record are too much for it.
    let sized = |length: usize| format!(r#"{{"x":"{}"}}"#, "x".repeat(length));
    let refused = meter.costs(home.create(NOTE, &rkeys[0], &sized(179_000)), CREATE + 8 + 98);
    refused.is(400, "InvalidRequest", "Too many writes. Max event size: 2MB");
    assert!(meter.state() == state);
    meter.costs(home.create(NOTE, &rkeys[0], &sized(59_000)), CREATE + 2 + 92).ok();
    // Whoever writes so many at once may take that much.
    let refused = meter.costs(home.apply(&(0..100).map(|_| update(NOTE, &rkeys[0], &sized(5000))).collect::<Vec<_>>(), ""), 200);
    assert_eq!(refused.status, 200, "{}", refused.text());
}

#[test]
fn a_run_that_comes_again_costs_only_what_is_more() {
    let meter = Meter::new();
    let home = &meter.home;
    meter.import(&tree_of(140)).ok();
    let rkey = picked().next().unwrap();
    meter.left.set(left(&home.put(NOTE, &rkey, r#"{"x":1}"#, "")));
    // Others come first, and nothing else is different.
    home.world.server.store.standin_conflicts(3);
    meter.costs(home.put(NOTE, &rkey, r#"{"x":2}"#, ""), UPDATE + 2).ok();
    // One that comes first makes the tree much larger. That one pays what it writes, and this one what it writes then.
    let writes: Vec<String> = picked().skip(140).take(120).map(|rkey| create(NOTE, &rkey, "{}")).collect();
    let body = format!(r#"{{"repo":"{}","writes":[{}]}}"#, home.did, writes.join(","));
    meanwhile(&home.world, &Ask::post("com.atproto.repo.applyWrites", &body).bearer(&home.token));
    meter.costs(home.put(NOTE, &rkey, r#"{"x":3}"#, ""), UPDATE + 5 + 120 * CREATE).ok();
    assert!((142_000..146_000).contains(&meter.root()), "{}", meter.root());
    // And one that makes it smaller changes nothing about what this one has cost.
    let writes: Vec<String> = picked().skip(140).take(120).map(|rkey| delete(NOTE, &rkey)).collect();
    let body = format!(r#"{{"repo":"{}","writes":[{}]}}"#, home.did, writes.join(","));
    meanwhile(&home.world, &Ask::post("com.atproto.repo.applyWrites", &body).bearer(&home.token));
    // Its answer says how many were left when it was counted.
    meter.costs(home.put(NOTE, &rkey, r#"{"x":4}"#, ""), UPDATE + 5).ok();
    assert!((76_000..79_000).contains(&meter.root()), "{}", meter.root());
    meter.costs(home.put(NOTE, &rkey, r#"{"x":5}"#, ""), UPDATE + 2 + 120 * DELETE).ok();
}

// ---- Preferences

/// Preferences whose row has so many bytes.
fn prefs(kind: &str, length: usize) -> String {
    let empty = format!(r#"[{{"$type":"{kind}","x":""}}]"#).len();
    format!(r#"[{{"$type":"{kind}","x":"{}"}}]"#, "x".repeat(length - empty))
}

#[test]
fn preferences_cost_points_by_their_size() {
    let meter = Meter::new();
    let world = &meter.home.world;
    let set_by = |token: &str, prefs: &str| world.ask(&Ask::post(PUT, &format!(r#"{{"preferences":{prefs}}}"#)).bearer(token));
    let set = |prefs: &str| set_by(&meter.home.token, prefs);
    let row = || rows(world, meter.home.number, "n/").into_iter().map(|row| row.1.len()).next();
    // The row takes 22 bytes more, for its key and its place.
    for (length, points) in [(100, 2), (19_978, 2), (19_979, 3), (39_978, 3), (39_979, 4), (299_000, 16)] {
        let some = prefs("app.bsky.a", length);
        meter.costs(set(&some), points).ok();
        assert_eq!(row(), Some(length));
        // The same once more isn't written again.
        let submits = world.server.store.standin_submits();
        let left = meter.left.get();
        meter.left.set(self::left(&set(&some).ok()));
        assert!(left - meter.left.get() <= points);
        assert_eq!(world.server.store.standin_submits(), submits);
    }
    // What nobody may set costs the same, however it is written.
    assert_eq!(meter.costs(set(&prefs("com.example.a", 119_000)), 7).status, 400);
    let blanks = format!("[{}]", " ".repeat(100_000));
    meter.costs(set(&blanks), 2).ok();

    // An app password writes again what it can't see.
    app_password(world, &meter.home.did, "plain", "aaaa-bbbb-cccc-dddd", false);
    let app = go(world, &sign_in("alice.pds.test", "aaaa-bbbb-cccc-dddd")).ok().at("accessJwt");
    meter.costs(set(&prefs("app.bsky.actor.defs#personalDetailsPref", 249_000)), 14).ok();
    meter.costs(set_by(&app, r#"[{"$type":"app.bsky.a"}]"#), 14).ok();
    assert!(row().unwrap() > 249_000);

    // And if there are too few points left, all stays as it is.
    meter.spend(14);
    let state = meter.state();
    is_over(&set_by(&app, r#"[{"$type":"app.bsky.b"}]"#));
    assert!(meter.state() == state);
    is_over(&set("[]"));
    assert!(meter.state() == state);
}

// ---- Imports

#[test]
fn an_import_costs_points_by_its_size() {
    let meter = Meter::new();
    let home = &meter.home;
    let points = || meter.spent();
    points();
    let status = |records: &Records| -> u32 {
        let reply = meter.import(records);
        reply.status as u32
    };
    // A small one costs one point.
    assert_eq!((status(&notes(0..20)), points()), (200, 1));
    // One of 2 MB, whose records have 100 KB each. The tree is nearly nothing.
    let large: Records = (0..20).map(|number| (format!("{NOTE}/{number}"), note(&format!("{number:02}{}", "x".repeat(99_000))))).collect();
    let size = Elsewhere::with(&home.did, &large).file().len();
    assert!((1_980_000..1_990_000).contains(&size), "{size}");
    assert_eq!((status(&large), points()), (200, 100));
    // The same once more writes only a commit, but it has to be looked at.
    assert_eq!((status(&large), points()), (200, 100));
    // One that says little and removes much: 3,000 records, whose keys have 517 bytes and are in the log twice.
    assert_eq!(status(&tree_of(3000)), 200);
    points();
    assert_eq!((status(&Records::new()), points()), (200, 3000 * (26 + 517 + 20 + 519) / 20_000 + 1));

    // One that would cost more than there is left changes nothing, whether its size says so or what it removes.
    assert_eq!(status(&tree_of(1000)), 200);
    points();
    meter.spend(20);
    let state = meter.state();
    let reply = meter.import(&Records::new());
    is_over(&reply);
    assert!(meter.state() == state);
    is_over(&meter.import(&notes(0..1)));
    assert!(meter.state() == state);
}

#[test]
fn twenty_imports_an_hour() {
    let meter = Meter::new();
    for number in 1..=21 {
        let reply = meter.import(&notes(0..number));
        assert_eq!(reply.headers.get("ratelimit-policy"), Some("20;w=3600"));
        assert_eq!(reply.headers.get("ratelimit-remaining"), Some((20 - number.min(20)).to_string().as_str()));
        if number <= 20 {
            reply.ok();
        } else {
            reply.is(429, "RateLimitExceeded", "Rate Limit Exceeded");
        }
    }
    // Its other writes have nothing to do with that.
    meter.costs(meter.home.create(NOTE, "a", "{}"), CREATE + 20 + 1).ok();
}

#[test]
fn nothing_of_that_counts_without_limits() {
    let home = Home::of(World::with(services));
    let files = [3400, 3399].map(|count| Elsewhere::with(&home.did, &tree_of(count)).file());
    let rkey = picked().next().unwrap();
    for round in 0..60 {
        // The hour has no room for so many imports, and with the updates they would cost some 11,000 points.
        home.world.ask(&Ask::upload(IMPORT, CAR, &files[round % 2]).bearer(&home.token)).ok();
        let reply = home.put(NOTE, &rkey, &format!(r#"{{"x":{round}}}"#), "").ok();
        assert_eq!(reply.headers.get("ratelimit-remaining"), None);
    }
    let many = prefs("app.bsky.a", 299_000);
    let reply = home.world.ask(&Ask::post(PUT, &format!(r#"{{"preferences":{many}}}"#)).bearer(&home.token)).ok();
    assert_eq!(reply.headers.get("ratelimit-remaining"), None);
}
