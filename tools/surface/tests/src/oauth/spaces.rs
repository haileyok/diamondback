//! What apps may do in spaces: the permission itself, what an app gets for it, and what a person is told. `vectors/spaces.json` has what the reference makes of the same; spaces.mjs makes it.

use super::list;
use super::methods;
use super::pages::{account, allow_as, page, session, sign_in};
use super::pushes::form;
use super::sets::{APP, COLLECTION, DAY, age, at, publish_app, publish_lexicon, push_for, questions, take_away};
use super::tokens::{did_of, exchange, grants, login_with, new_verifier, number_of, refresh_as, request_uri};
use crate::accounts::sessions::app_password;
use crate::accounts::steps::{change, put};
use crate::world::{Ask, Reply, World};
use json::Json;
use oauth::{Manage, Names, Need, Permissions, Reach, Scope, Set, SpaceAction, SpaceTarget, Spaces, belong_to, declare, declare_again, expand, powers, renew, sets_in, types_in};
use std::sync::Arc;

const ME: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
const YOU: &str = "did:web:you.example.com";
const FORUM: &str = "com.example.forum";
const THREAD: &str = "com.example.thread";
const POST: &str = "app.bsky.feed.post";
const NOBODY: Names = Names { own: None, here: &[] };

fn vectors() -> Json {
    json::parse(include_bytes!("../../vectors/spaces.json"), &cbor::Limits { depth: 32, items: 1 << 20 }).ok().unwrap()
}

fn list(json: Option<&Json>) -> Vec<Json> {
    if let Some(Json::Array(items)) = json { items.clone() } else { panic!("no list") }
}

fn rows(name: &str) -> Vec<Vec<Json>> {
    list(vectors().get(name)).iter().map(|row| list(Some(row))).collect()
}

fn texts(json: Option<&Json>) -> Vec<String> {
    list(json).iter().map(|one| one.text().unwrap().to_string()).collect()
}

fn text(json: &Json, name: &str) -> String {
    json.get(name).and_then(Json::text).unwrap_or_default().to_string()
}

fn spaces_of(scope: &str) -> Option<Spaces> {
    if let Some(Scope::Space(spaces)) = Scope::read(scope) { Some(spaces) } else { None }
}

// ---- The permission

#[test]
fn texts_as_the_reference_reads_them() {
    let mut known = 0;
    for row in rows("texts") {
        let name = row[0].text().unwrap();
        let ours = spaces_of(name);
        assert_eq!(ours.as_ref().map(|spaces| spaces.text()).as_deref(), row[1].text(), "{name}");
        let Some(ours) = ours else { continue };
        known += 1;
        let theirs = &row[2];
        assert_eq!([&ours.kind, &ours.authority, &ours.key].map(String::as_str), ["kind", "authority", "key"].map(|name| theirs.get(name).unwrap().text().unwrap()), "{name}");
        // What it writes are the sorted lists, and we keep them so from the start.
        let sorted = |name: &str, order: &[&str]| {
            let mut all = texts(theirs.get(name));
            all.sort_by_key(|one| (order.iter().position(|other| other == one), one.clone()));
            all.dedup();
            if all.iter().any(|one| one == "*") { vec!["*".to_string()] } else { all }
        };
        assert_eq!(ours.collections, sorted("collections", &[]), "{name}");
        assert_eq!(ours.actions, sorted("actions", &["read_self", "read", "create", "update", "delete"]), "{name}");
        assert_eq!(ours.manages, sorted("manages", &["create", "update", "delete"]), "{name}");
        // And it reads its own text as the same, but for a DID with a port, where neither does.
        if !name.contains("localhost") {
            assert_eq!(spaces_of(&ours.text()), Some(ours), "{name}");
        }
    }
    assert_eq!(known, 48);
}

/// The needs of the vectors, each with what the reference says is missing.
struct Asked {
    space: [String; 3],
    action: String,
    collection: String,
    manage: String,
    refusal: String,
}

fn needs() -> Vec<Asked> {
    let read = |row: &Vec<Json>| Asked {
        space: ["spaceType", "authority", "skey"].map(|name| text(&row[0], name)),
        action: text(&row[1], "action"),
        collection: text(&row[1], "collection"),
        manage: text(&row[1], "manage"),
        refusal: list(Some(&row[2])).iter().map(|one| one.text().map_or("403".to_string(), |text| text.to_string())).collect::<Vec<_>>().join(" "),
    };
    rows("needs").iter().map(read).collect()
}

impl Asked {
    fn need(&self) -> Need<'_> {
        let [kind, authority, key] = &self.space;
        let action = match (self.action.as_str(), self.manage.as_str()) {
            ("read_self", _) => SpaceAction::ReadSelf,
            ("read", _) => SpaceAction::Read,
            ("create", _) => SpaceAction::Create(&self.collection),
            ("update", _) => SpaceAction::Update(&self.collection),
            ("delete", _) => SpaceAction::Delete(&self.collection),
            (_, "create") => SpaceAction::Manage(Manage::Create),
            (_, "update") => SpaceAction::Manage(Manage::Update),
            (_, "delete") => SpaceAction::Manage(Manage::Delete),
            other => panic!("{other:?}"),
        };
        Need::Space { space: SpaceTarget { kind, authority, key }, action }
    }

    /// Nobody asks for the spaces of `self`, but the reference would say yes.
    fn is_about_self(&self) -> bool {
        self.space[1] == "self"
    }
}

#[test]
fn needs_in_spaces_as_the_reference_sees_them() {
    let needs = needs();
    for asked in &needs {
        let scope = asked.need().scope();
        assert_eq!(asked.refusal, format!("ScopeMissingError 403 Missing required scope \"{scope}\""));
        // An app that asks for what it was told is missing has it then, and so it isn't sent round in circles. But for the DID with a port.
        let helps = Permissions::read(&scope).allow(&asked.need());
        assert_eq!(helps, !asked.is_about_self() && !asked.space[1].contains("localhost"), "{scope}");
    }
    let (mut count, mut kept) = (0, 0);
    for row in rows("allowed") {
        let scope = row[0].text().unwrap();
        let theirs: Vec<usize> = list(Some(&row[1])).iter().map(|number| if let Json::Number(number) = number { number.parse().unwrap() } else { panic!("no number") }).collect();
        let permissions = Permissions::read(scope);
        for (number, asked) in needs.iter().enumerate() {
            let is_theirs = theirs.contains(&number);
            if asked.is_about_self() && spaces_of(scope).is_none_or(|spaces| spaces.authority == "self") {
                assert!(!permissions.allow(&asked.need()), "{scope}: {}", asked.need().scope());
                kept += is_theirs as u32;
                continue;
            }
            count += is_theirs as u32;
            assert_eq!(permissions.allow(&asked.need()), is_theirs, "{scope}: {}", asked.need().scope());
        }
    }
    assert_eq!((count, kept), (1348, 41));
}

/// Everything that can be asked of these spaces, by name and by `*`.
fn everything(mut look: impl FnMut(&Need)) {
    for kind in [FORUM, "*"] {
        for authority in [ME, YOU, "self", "*"] {
            for key in ["main", "*"] {
                let space = SpaceTarget { kind, authority, key };
                for action in [SpaceAction::ReadSelf, SpaceAction::Read, SpaceAction::Manage(Manage::Create), SpaceAction::Manage(Manage::Update), SpaceAction::Manage(Manage::Delete)] {
                    look(&Need::Space { space, action });
                }
                for collection in [THREAD, POST, "*"] {
                    for action in [SpaceAction::Create(collection), SpaceAction::Update(collection), SpaceAction::Delete(collection)] {
                        look(&Need::Space { space, action });
                    }
                }
            }
        }
    }
}

/// A grant whose `self` nobody has replaced is for nobody's spaces: neither for those of the account, nor for a request about all, nor for one that says `self` itself.
#[test]
fn self_lets_nobody_in() {
    let all = "collection=*&action=read_self&action=read&action=create&action=update&action=delete&manage=create&manage=update&manage=delete";
    for scope in [format!("space:*?{all}"), format!("space:{FORUM}?{all}"), format!("space:*?authority=self&{all}"), format!("space:{FORUM}?authority=self&skey=main&{all}")] {
        let permissions = Permissions::read(&scope);
        everything(|need| assert!(!permissions.allow(need), "{scope}: {}", need.scope()));
        // The same with a DID is worth something, so it isn't for another reason. It is for that account and no other.
        let theirs = belong_to(&scope, ME);
        let permissions = Permissions::read(&theirs);
        let mut count = 0;
        everything(|need| {
            let Need::Space { space, .. } = need else { return };
            let may = permissions.allow(need);
            assert!(!may || space.authority == ME, "{theirs}: {}", need.scope());
            count += may as u32;
        });
        assert_eq!(count, if theirs.contains("skey") { 14 } else if theirs.starts_with("space:*") { 56 } else { 28 }, "{theirs}");
    }
}

/// `transition:generic` is from before there were spaces, and whoever allowed it was told nothing of them.
#[test]
fn nothing_from_before_spaces_reaches_one() {
    let old = [
        "atproto", "transition:generic", "transition:email", "transition:chat.bsky", "repo:*", "repo:com.example.thread", "repo?collection=com.example.forum&collection=com.example.thread", "blob:*/*", "rpc:*?aud=did:web:you.example.com%23x", "rpc:com.atproto.space.getRecord?aud=*",
        "rpc?lxm=com.atproto.space.createRecord&lxm=com.atproto.memberspace.putMembers&aud=*", "account:email?action=manage", "account:repo?action=manage", "account:status?action=manage", "identity:*", "include:com.example.authFull", "include:com.example.forum", "spaces:*", "space",
    ];
    for scope in old.iter().map(|scope| scope.to_string()).chain([old.join(" ")]) {
        let permissions = Permissions::read(&scope);
        everything(|need| assert!(!permissions.allow(need), "{scope}: {}", need.scope()));
        assert!(!permissions.allow_changes_of_spaces(), "{scope}");
    }
    // Nor the other way round: whoever may do everything in all spaces may do nothing with what is public.
    let all = Permissions::read("space:*?authority=*&collection=*&manage=create&manage=update&manage=delete");
    assert!(all.allow_changes_of_spaces() && !all.allow_writes());
    for need in [Need::Write { action: oauth::Action::Create, collection: THREAD }, Need::Blob { mime: "image/png" }, Need::Rpc { method: POST, service: "did:web:a.zz#x" }, Need::Account { part: oauth::Part::Repo, manages: false }, Need::Identity { is_all: false }] {
        assert!(!all.allow(&need), "{need:?}");
    }
}

// ---- What stands in the token

fn lexicons() -> Vec<(String, Json)> {
    rows("lexicons").into_iter().map(|row| (row[0].text().unwrap().to_string(), row[1].clone())).collect()
}

/// What we go by of those lexicons that are of this kind. `None`: one can't be had.
fn known(ids: &[String], is_type: bool) -> Option<Vec<(String, Arc<Set>)>> {
    let all = lexicons();
    let find = |id: &String| {
        let record = &all.iter().find(|(name, _)| name == id)?.1;
        Some((id.clone(), Arc::new(Set::read(id, &json::to_value(record).ok().unwrap()).filter(|set| set.is_type() == is_type)?)))
    };
    ids.iter().map(find).collect()
}

fn issued(scope: &str, did: &str) -> Option<String> {
    let whole = expand(scope, &known(&sets_in(scope), false)?)?;
    Some(belong_to(&declare(&whole, &known(&types_in(&whole), true)?)?, did))
}

#[test]
fn an_app_gets_what_the_reference_gives() {
    let (mut good, mut bad, mut milder) = (0, 0, Vec::new());
    for row in rows("issued") {
        let scope = row[0].text().unwrap();
        match (issued(scope, row[1].text().unwrap()), row[2].text()) {
            (Some(ours), Some(theirs)) => {
                assert_eq!(ours, theirs, "{scope}");
                good += 1;
            }
            (None, None) => bad += 1,
            (Some(_), None) => milder.push(scope.strip_prefix("atproto ").unwrap().to_string()),
            (None, Some(_)) => panic!("{scope}: the reference gives something"),
        }
    }
    // We don't look at a type's key or title. A list with a number in it isn't one that we go by, but the rest of that set counts here.
    assert_eq!(milder, ["space:com.example.keyless", "space:com.example.titled", "include:com.example.odd10"]);
    assert_eq!((good, bad), (51, 59));
}

fn types(all: &[(&str, &[&str])]) -> Vec<(String, Arc<Set>)> {
    all.iter().map(|(name, collections)| (name.to_string(), Arc::new(Set::Type(collections.iter().map(|one| one.to_string()).collect())))).collect()
}

/// What an app has after a refresh that doesn't find out what a type lists: what it had, and never more.
#[test]
fn what_a_refresh_keeps_of_a_type() {
    let asked = belong_to(&format!("atproto space:{FORUM} space:org.other.album?authority=*&action=read&action=create"), ME);
    let first = declare(&asked, &types(&[(FORUM, &[THREAD, "com.example.reply"]), ("org.other.album", &[POST])])).unwrap();
    let whole = format!("atproto space:{FORUM}?authority={ME}&collection=com.example.reply&collection=com.example.thread space:org.other.album?authority=*&collection={POST}&action=read&action=create");
    assert_eq!(first, whole.replace("com.example.reply&collection=com.example.thread", "com.example.thread&collection=com.example.reply"));
    // None can be had, or one of the two, or one has changed.
    assert_eq!(declare_again(&asked, &[], &whole), whole);
    assert_eq!(declare_again(&asked, &types(&[("org.other.album", &[])]), &whole), whole.replace(&format!("&collection={POST}"), ""));
    assert_eq!(declare_again(&asked, &types(&[(FORUM, &["com.example.vote"])]), &whole), whole.replace("com.example.reply&collection=com.example.thread", "com.example.vote"));
    // What it had by another permission is no reason to have it by this one: for another authority, for less, or for a type that is new.
    for before in [format!("atproto space:{FORUM}?authority={YOU}&collection={THREAD}"), format!("atproto space:{FORUM}?authority={ME}&collection={THREAD}&action=read&action=create"), format!("atproto space:{FORUM}?authority={ME}&skey=main&collection={THREAD}"), format!("atproto space:com.example.room?authority={ME}&collection={THREAD}"), "atproto repo:com.example.thread".to_string()] {
        assert_eq!(declare_again(&format!("atproto space:{FORUM}?authority={ME}"), &[], &before), format!("atproto space:{FORUM}?authority={ME}"), "{before}");
    }
    // One whose lexicon says too much for the 32 KB doesn't take the place of what was there.
    let many: Vec<String> = (0..900).map(|number| format!("com.example.a.very.long.name.of.a.collection.n{number}")).collect();
    let many = Arc::new(Set::Type(many));
    assert_eq!(declare(&asked, &[(FORUM.to_string(), many.clone()), types(&[("org.other.album", &[POST])]).remove(0)]), None);
    assert_eq!(declare_again(&asked, &[(FORUM.to_string(), many)], &whole), whole);
}

/// The same for a set that lists spaces.
#[test]
fn what_a_refresh_keeps_of_a_set_with_spaces() {
    let before = format!("space:{FORUM}?authority={ME}&collection={THREAD} space:com.example.deep.room?authority=*&collection={POST} atproto space:org.other.album?authority={ME}&collection={POST}");
    let renewed = belong_to(&renew("atproto include:com.example.authFull space:org.other.album", &[], &before), ME);
    let again = declare_again(&renewed, &[], &before);
    // Of the set's own group it keeps what there was, and nothing of others' twice.
    assert_eq!(again, before);
    assert_eq!(declare_again(&belong_to(&renew(&format!("atproto include:com.example.authFull space:{FORUM}"), &[], &before), ME), &[], &before), format!("space:{FORUM}?authority={ME}&collection={THREAD} space:com.example.deep.room?authority=*&collection={POST} atproto"));
    // A set of another owner can't keep it.
    assert_eq!(belong_to(&renew("atproto include:com.examples.authFull", &[], &before), ME), "atproto");
    // A lexicon that is a type now is no set.
    assert_eq!(renew("atproto include:com.example.forum", &types(&[(FORUM, &[THREAD])]), &format!("space:{FORUM}?authority={ME}&collection={THREAD} atproto")), format!("space:{FORUM}?authority={ME}&collection={THREAD} atproto"));
    assert_eq!(expand("atproto include:com.example.forum", &types(&[(FORUM, &[THREAD])])), None);
}

// ---- What a person is told

/// The page of the reference warns by whose spaces it is about, and ours warns no less. Every kind of thing that an app may do there has a line.
#[test]
fn the_page_warns_as_much_as_the_references() {
    let mut count = 0;
    for row in rows("shown") {
        let scope = row[0].text().unwrap();
        let ours = powers(scope, &Names { own: Some(ME), here: &[] });
        let lines: Vec<&oauth::Power> = ours.iter().filter(|power| power.text.contains("spaces")).collect();
        for theirs in list(Some(&row[1])) {
            let [kind, authority, key, level, reads] = ["kind", "authority", "key", "level", "reads"].map(|name| text(&theirs, name));
            let about = |line: &&&oauth::Power| {
                let whose = match authority.as_str() {
                    "self" => line.text.contains("your own spaces") || line.text.contains("in your name"),
                    "*" => line.text.contains("whoever they belong to") || line.text.contains("your own spaces") || line.text.contains("in your name"),
                    did => line.text.contains(did),
                };
                whose && (kind == "*") != line.text.contains(" of the type ") && (kind == "*" || line.text.contains(&format!(" of the type {kind}"))) && (key == "*") != line.text.contains(" with the key ")
            };
            let lines: Vec<&&oauth::Power> = lines.iter().filter(about).collect();
            let has = |start: &str| lines.iter().any(|line| line.text.starts_with(start));
            let least = match level.as_str() {
                "universal" => Reach::Grave,
                "broad" => Reach::Wide,
                _ => Reach::Narrow,
            };
            assert!(lines.iter().all(|line| line.reach <= least), "{scope}: {lines:?}");
            assert_eq!(has("Read everything"), reads == "all", "{scope}: {lines:?}");
            // One permission may allow both of these, and another only the less.
            assert!(has("Read what you have written") == (reads == "own") || reads == "all", "{scope}: {lines:?}");
            let manages = texts(theirs.get("manages"));
            for (name, start) in [("create", "Make new spaces"), ("update", "Change the settings and the members"), ("delete", "Delete your own spaces")] {
                assert!(manages.iter().any(|one| one == name) == has(start) || !["*", "self"].contains(&authority.as_str()), "{scope}: {lines:?}");
            }
            for write in list(theirs.get("writes")) {
                let write = list(Some(&write));
                let name = write[0].text().unwrap();
                let named = if name == "*" { "of every kind".to_string() } else { name.to_string() };
                for (at, verb) in [(1, "create"), (2, "change"), (3, "delete")] {
                    let is_said = lines.iter().any(|line| line.text.contains(" records in ") && line.text.contains(&named) && line.text.to_lowercase().split(" records in ").next().unwrap().contains(verb));
                    assert_eq!(is_said, matches!(write[at], Json::Bool(true)), "{scope}: {name} {verb} {lines:?}");
                }
            }
            count += 1;
        }
    }
    assert_eq!(count, 93);
}

#[test]
fn powers_in_spaces_in_words() {
    let here = [(ME.to_string(), "alice.pds.test".to_string())];
    let said = |scope: &str, names: &Names| -> Vec<String> { powers(scope, names).into_iter().map(|power| format!("{}{}", ["! ", "* ", "- ", ""][power.reach as usize], power.text)).collect() };
    let cases: Vec<(String, &str)> = vec![
        (format!("space:{FORUM}?action=read_self"), "* Read what you have written in your own spaces of the type com.example.forum"),
        (format!("space:{FORUM}?action=read&skey=main"), "* Read everything in your own spaces of the type com.example.forum with the key main"),
        // Two permissions that write alike are one line, and the reading isn't said twice.
        (format!("space:{FORUM}?collection={THREAD} space:{FORUM}?collection={POST}&action=read_self&action=create&action=update&action=delete&manage=update"), "* Read everything in your own spaces of the type com.example.forum\n* Create, change and delete records in your own spaces of the type com.example.forum, of these kinds: app.bsky.feed.post, com.example.thread\n* Change the settings and the members of your own spaces of the type com.example.forum, and so let in anybody"),
        (format!("space:{FORUM}?collection={THREAD}&action=create space:{FORUM}?collection={POST}&action=delete"), "* Create records in your own spaces of the type com.example.forum, of these kinds: com.example.thread\n* Delete records in your own spaces of the type com.example.forum, of these kinds: app.bsky.feed.post"),
        ("space:*?collection=*&action=create".into(), "* Create records in your own spaces, of every kind"),
        ("space:*?collection=*&action=delete".into(), "! Delete records in your own spaces, of every kind"),
        ("space:*?manage=create&manage=delete&action=read_self".into(), "! Delete your own spaces, with all that anybody has written there\n* Read what you have written in your own spaces\n* Make new spaces in your name"),
        // Every space there is: nothing of that is small.
        ("space:*?authority=*&action=read_self".into(), "! Read what you have written in all spaces that you can use, whoever they belong to"),
        (format!("space:*?authority=*&action=read&action=create&collection={THREAD}&manage=create"), "! Read everything in all spaces that you can use, whoever they belong to\n! Create records in all spaces that you can use, whoever they belong to, of these kinds: com.example.thread\n! Make new spaces in your name"),
        (format!("space:{FORUM}?authority=*&action=read"), "* Read everything in all spaces of the type com.example.forum that you can use, whoever they belong to"),
        // Nobody knows whether this is the one who reads it, but they live here. So it says who that is, and isn't small.
        (format!("space:{FORUM}?authority={ME}&action=read&action=create&collection={THREAD}"), "* Read everything in the spaces of alice.pds.test (did:plc:aaaaaaaaaaaaaaaaaaaaaaaa) of the type com.example.forum\n* Create records in the spaces of alice.pds.test (did:plc:aaaaaaaaaaaaaaaaaaaaaaaa) of the type com.example.forum, of these kinds: com.example.thread"),
        (format!("space:{FORUM}?authority={YOU}&action=read&action=create&action=delete&collection={THREAD}"), "- Create and delete records in the spaces of did:web:you.example.com of the type com.example.forum, of these kinds: com.example.thread\nRead everything in the spaces of did:web:you.example.com of the type com.example.forum"),
        // It gives nothing, so nothing is said.
        (format!("space:{FORUM}?action=create"), ""),
        (format!("space:{FORUM}?action=read_self&collection={THREAD}&authority={YOU}"), "Read what you have written in the spaces of did:web:you.example.com of the type com.example.forum"),
    ];
    for (scope, words) in cases {
        assert_eq!(said(&scope, &Names { own: None, here: &here }), words.split('\n').filter(|line| !line.is_empty()).collect::<Vec<_>>(), "{scope}");
    }
    // Whoever reads the list of their own apps is told that it's theirs, whichever way the app wrote it.
    let own = Names { own: Some(ME), here: &[] };
    for scope in [format!("space:{FORUM}?action=read"), format!("space:{FORUM}?action=read&authority={ME}")] {
        assert_eq!(said(&scope, &own), ["* Read everything in your own spaces of the type com.example.forum"]);
    }
    // And the worst stands first, whatever else there is.
    let long: Vec<String> = (0..40).map(|number| format!("space:{FORUM}?authority=did:web:a{number}.zz&action=read")).collect();
    assert_eq!(said(&format!("atproto {} space:*?authority=*&action=read", long.join(" ")), &NOBODY)[0], "! Read everything in all spaces that you can use, whoever they belong to");
}

// ---- The whole way, from the name of a type to the token

const ALBUM: &str = "com.example.album";
const SET: &str = "com.example.authFull";

fn lexicon(id: &str, main: &str) -> Json {
    let text = format!(r#"{{"$type":"{COLLECTION}","lexicon":1,"id":"{id}","defs":{{"main":{main}}}}}"#);
    json::parse(text.as_bytes(), &cbor::Limits { depth: 16, items: 1 << 14 }).ok().unwrap()
}

/// Whoever has `example.com` says that this is a type of spaces.
pub fn publish_type(world: &World, id: &str, collections: &[&str]) {
    let collections: Vec<String> = collections.iter().map(|name| format!("\"{name}\"")).collect();
    publish_lexicon(world, id, &lexicon(id, &format!(r#"{{"type":"space","key":"any","collections":[{}]}}"#, collections.join(","))));
}

fn publish_set(world: &World, id: &str, permissions: &str) {
    publish_lexicon(world, id, &lexicon(id, &format!(r#"{{"type":"permission-set","permissions":[{permissions}]}}"#)));
}

/// With an app that may name these, and Alice.
fn world(scopes: &str) -> World {
    let world = super::pushes::world();
    publish_app(&world, scopes);
    publish_type(&world, FORUM, &[THREAD, POST]);
    account(&world, "alice");
    questions(&world);
    world
}

fn begin(world: &World, scope: &str) -> Reply {
    exchange(world, &login_with(world, APP, "alice", scope, &new_verifier())).ok()
}

fn unknown(what: &str, id: &str) -> String {
    format!("Unable to resolve the {what} \"{id}\"")
}

#[test]
fn an_app_gets_into_spaces() {
    let asked = format!("space:{FORUM}");
    let world = world(&asked);
    let scope = format!("atproto {asked}");
    let uri = request_uri(&world, APP, &scope, "x");
    assert_eq!(questions(&world), [APP.to_string(), at("dns"), at("did"), at(FORUM)]);

    let shown = page(&world, APP, &uri).ok().text();
    for words in [
        "<li>Read everything in your own spaces of the type com.example.forum</li>",
        "<li>Create, change and delete records in your own spaces of the type com.example.forum, of these kinds: app.bsky.feed.post, com.example.thread</li>",
        "<p>A space is a place that only its members can see, such as a group chat, a forum or a shared album.</p>",
        "<p>What it may write in spaces of the type <code>com.example.forum</code> is what that type lists today. Whoever has <strong>example.com</strong> may change that to records of any kind.</p>",
    ] {
        assert!(shown.contains(words), "{shown}");
    }

    let tokens = begin(&world, &scope);
    let did = did_of(&world, "alice");
    let whole = format!("atproto space:{FORUM}?authority={did}&collection={POST}&collection={THREAD}");
    assert_eq!(tokens.at("scope"), whole);
    let held = grants(&world).remove(0).1;
    assert_eq!((held.scope.as_str(), held.asked.as_deref()), (whole.as_str(), Some(scope.as_str())));
    let listed = list::seen_from(&world, "192.0.2.1", "alice.pds.test", "alice-pass", "").ok().text();
    assert!(listed.contains("<li>Read everything in your own spaces of the type com.example.forum</li>"), "{listed}");

    // An app that asks for nothing in spaces is told nothing of them, and one that names its collections has nobody asked.
    let plain = page(&world, APP, &request_uri(&world, APP, "atproto", "x")).ok().text();
    assert!(!plain.contains("space"), "{plain}");
    let named = format!("space:{ALBUM}?authority=*&collection={THREAD}");
    let world = self::world(&named);
    let tokens = begin(&world, &format!("atproto {named}"));
    assert_eq!((tokens.at("scope"), questions(&world)), (format!("atproto {named}"), vec![APP.to_string()]));
    assert_eq!(grants(&world).remove(0).1.asked, None);
}

/// An app can write the DID of whoever it sends here where others write `self`. Then the page says whose it is, and that it's no small thing. Of anybody else it knows the DID and no more.
#[test]
fn whose_spaces_the_page_says_they_are() {
    let world = super::pushes::world();
    account(&world, "alice");
    account(&world, "bob");
    let (alice, bob) = (did_of(&world, "alice"), did_of(&world, "bob"));
    let scope = [&alice, &bob, YOU].map(|did| format!("space:*?authority={did}&action=read")).join(" ");
    publish_app(&world, &scope);
    let shown = page(&world, APP, &request_uri(&world, APP, &format!("atproto {scope}"), "x")).ok().text();
    for (name, did) in [("alice", &alice), ("bob", &bob)] {
        assert!(shown.contains(&format!("<li>Read everything in the spaces of {name}.pds.test ({did})</li>")), "{shown}");
    }
    let place = |words: &str| shown.find(words).unwrap_or_else(|| panic!("{words}: {shown}"));
    // What is wide comes before what every app gets, and what is somebody else's stands with that.
    assert!(place("alice.pds.test (") < place("See which account this is") && place("See which account this is") < place("<li>Read everything in the spaces of did:web:you.example.com</li>"));
    // The same after a wrong password, and with the field for a code from the mail.
    let uri = request_uri(&world, APP, &format!("atproto {scope}"), "x");
    let again = allow_as(&world, APP, &uri, "alice.pds.test", "another-pass").text();
    assert!(again.contains(&format!("<li>Read everything in the spaces of bob.pds.test ({bob})</li>")), "{again}");
    change(&world, &alice, |account| account.wants_code = true);
    let asks = allow_as(&world, APP, &uri, "alice.pds.test", "alice-pass").text();
    assert!(asks.contains("name=\"code\"") && asks.contains(&format!("<li>Read everything in the spaces of bob.pds.test ({bob})</li>")), "{asks}");
    change(&world, &alice, |account| account.wants_code = false);
    // Once somebody has let it in, theirs are their own.
    begin(&world, &format!("atproto {scope}"));
    let listed = list::seen_from(&world, "192.0.2.1", "alice.pds.test", "alice-pass", "").ok().text();
    assert!(listed.contains("<li>Read everything in your own spaces</li>") && listed.contains(&format!("<li>Read everything in the spaces of {bob}</li>")), "{listed}");
}

/// Whoever has the type may say something else tomorrow, or nothing any more. That counts from the refresh on that finds it, and what can't be had changes nothing.
#[test]
fn a_type_that_changes() {
    let asked = format!("space:{FORUM}");
    let scope = format!("atproto {asked}");
    let with = |did: &str, names: &[&str]| format!("atproto space:{FORUM}?authority={did}{}", names.iter().map(|name| format!("&collection={name}")).collect::<String>());
    for (change, names) in [("gone", vec![POST, THREAD]), ("more", vec![POST, "com.example.reply", THREAD]), ("none", vec![]), ("a set", vec![POST, THREAD])] {
        let world = self::world(&asked);
        age(&world, 91 * DAY);
        let first = begin(&world, &scope);
        age(&world, 0);
        let did = did_of(&world, "alice");
        assert_eq!(first.at("scope"), with(&did, &[POST, THREAD]));
        match change {
            "gone" => take_away(&world, FORUM),
            "more" => publish_type(&world, FORUM, &[THREAD, "com.example.reply", POST]),
            "none" => publish_type(&world, FORUM, &[]),
            _ => publish_set(&world, FORUM, ""),
        }
        let second = refresh_as(&world, APP, &first.at("refresh_token")).ok();
        assert_eq!(second.at("scope"), with(&did, &names), "{change}");
        let third = refresh_as(&world, APP, &second.at("refresh_token")).ok();
        let held = grants(&world).remove(0).1;
        assert_eq!((third.at("scope"), held.scope, held.asked), (second.at("scope"), second.at("scope"), Some(scope.clone())), "{change}");
    }
    // One that lists nothing when somebody lets the app in is looked at again all the same.
    let asked = format!("space:{FORUM}?authority=*");
    let world = self::world(&asked);
    publish_type(&world, FORUM, &[]);
    age(&world, 91 * DAY);
    let first = begin(&world, &format!("atproto {asked}"));
    assert_eq!(first.at("scope"), format!("atproto {asked}"));
    publish_type(&world, FORUM, &[THREAD]);
    assert_eq!(refresh_as(&world, APP, &first.at("refresh_token")).ok().at("scope"), format!("atproto {asked}&collection={THREAD}"));
}

/// The app hears it at once, in one text for all reasons, and nobody is asked again.
#[test]
fn a_type_that_nobody_has() {
    let world = self::world(&format!("space:{ALBUM} space:{SET} include:{SET} include:{FORUM} space:{FORUM}"));
    publish_set(&world, SET, "");
    push_for(&world, "atproto").ok_as(201);
    questions(&world);
    for (name, count) in [(ALBUM, 2), (ALBUM, 0), (SET, 2), (SET, 0)] {
        push_for(&world, &format!("atproto space:{name}")).is_refused(400, "invalid_scope", &unknown("type of spaces", name));
        assert_eq!(questions(&world).iter().filter(|url| **url != at("did")).count(), count, "{name}");
    }
    // Neither of the two counts for the other, whoever was first.
    push_for(&world, &format!("atproto include:{SET}")).ok_as(201);
    push_for(&world, &format!("atproto include:{FORUM}")).is_refused(400, "invalid_scope", &unknown("permission set", FORUM));
    push_for(&world, &format!("atproto space:{FORUM}")).ok_as(201);
}

/// A set may name spaces, also of a type whose lexicon has to be asked for.
#[test]
fn a_set_with_spaces() {
    let world = self::world(&format!("include:{SET}"));
    publish_set(&world, SET, &format!(r#"{{"type":"permission","resource":"space","spaceType":"{FORUM}","authority":"*"}},{{"type":"permission","resource":"space","spaceType":"org.other.album"}}"#));
    let scope = format!("atproto include:{SET}");
    let shown = page(&world, APP, &request_uri(&world, APP, &scope, "x")).ok().text();
    assert_eq!(questions(&world), [APP.to_string(), at("dns"), at("did"), at(SET), at(FORUM)]);
    for words in [
        "<li>Read everything in all spaces of the type com.example.forum that you can use, whoever they belong to</li>",
        "may change that, but only for things whose names start with <code>com.example</code>, and for all that is in spaces of a type whose name does.</p>",
        "<p>What it may write in spaces of the type <code>com.example.forum</code> is",
    ] {
        assert!(shown.contains(words), "{shown}");
    }
    assert_eq!(begin(&world, &scope).at("scope"), format!("space:{FORUM}?authority=*&collection={POST}&collection={THREAD} atproto"));
}

/// We ask up to three servers for each, so sets and types count together, also those types that a set names.
#[test]
fn how_many_types_an_app_may_name() {
    const TOO_MANY: &str = "An app may name 16 permission sets and types of spaces at most that have to be looked up";
    let names: Vec<String> = (0..17).map(|number| format!("com.example.type{number}")).collect();
    let direct = |count: usize| names[..count].iter().map(|name| format!("space:{name} space:{name}?authority=*")).collect::<Vec<_>>().join(" ");
    let world = self::world(&format!("include:{SET} {}", direct(17)));
    names.iter().for_each(|name| publish_type(&world, name, &[THREAD]));
    push_for(&world, &format!("atproto {}", direct(17))).is_refused(400, "invalid_scope", TOO_MANY);
    push_for(&world, &format!("atproto include:{SET} {}", direct(16))).is_refused(400, "invalid_scope", TOO_MANY);
    assert_eq!(questions(&world), [APP]);
    push_for(&world, &format!("atproto {}", direct(16))).ok_as(201);
    let listed = |count: usize| names[..count].iter().map(|name| format!(r#"{{"type":"permission","resource":"space","spaceType":"{name}"}}"#)).collect::<Vec<_>>().join(",");
    for (count, is_fine) in [(15, true), (16, false)] {
        let world = self::world(&format!("include:{SET}"));
        names.iter().for_each(|name| publish_type(&world, name, &[THREAD]));
        publish_set(&world, SET, &listed(count));
        let answer = push_for(&world, &format!("atproto include:{SET}"));
        if is_fine { answer.ok_as(201) } else { answer.is_refused(400, "invalid_scope", TOO_MANY) }
    }
    // The DID isn't known yet when the app asks, but there has to be room for it.
    let many = |count: usize| vec![format!(r#"{{"type":"permission","resource":"space","spaceType":"{FORUM}","collection":["{THREAD}"]}}"#); count].join(",");
    for (count, is_fine) in [(95, true), (110, false)] {
        let world = self::world(&format!("include:{SET}"));
        publish_set(&world, SET, &many(count));
        let answer = push_for(&world, &format!("atproto include:{SET}"));
        if is_fine { answer.ok_as(201) } else { answer.is_refused(400, "invalid_scope", "The permission sets list too much") }
    }
}

// ---- At the methods

/// A grant whose row still says `self`, as nothing here writes it, and one from before there were spaces, whatever that allows: neither gets into any method of spaces.
#[test]
fn who_gets_into_no_space() {
    const OLD: &str = "atproto transition:generic transition:email transition:chat.bsky account:email?action=manage account:repo?action=manage account:status?action=manage identity:* repo:* blob:*/* rpc:com.atproto.space.getRecord?aud=*";
    let everything = "collection=*&action=read_self&action=read&action=create&action=update&action=delete&manage=create&manage=update&manage=delete";
    for (is_self, planted) in [(false, OLD.to_string()), (true, format!("{OLD} space:*?{everything} space:{FORUM}?authority=self&{everything}"))] {
        let world = methods::chat_world();
        let token = methods::allowed(&world, OLD);
        let (key, grant) = grants(&world).remove(0);
        put(&world, number_of(&world, "alice"), vec![(key.into_bytes(), Some(server::Grant { scope: planted.clone(), ..grant }.write()))]);
        let did = did_of(&world, "alice");
        let mut count = 0;
        for (ask, needs) in methods::all(&did) {
            let is_ours = ["com.atproto.space.", "com.atproto.memberspace."].iter().any(|start| ask.nsid.starts_with(start));
            let methods::Needs::These(scopes) = needs else { continue };
            if is_ours {
                let scope = match ask.nsid.rsplit('.').next().unwrap() {
                    // The file isn't read, and that says which space it is about.
                    "importRepo" => "space:*?authority=*&action=read".to_string(),
                    "importSpaceMeta" => "space:*?authority=*&action=read_self&manage=create".to_string(),
                    _ => scopes[0].to_string(),
                };
                methods::go(&world, &ask, &token).is(403, "ScopeMissingError", &format!("Missing required scope \"{}\"", scope.replace("DID", &did)));
                count += 1;
            }
        }
        assert_eq!(count, 25, "{is_self}");
        // The token itself is good for something.
        methods::go(&world, &Ask::get("com.atproto.server.getSession", ""), &token).ok();
        // With the DID in the place of `self` it's another matter.
        if is_self {
            let (key, grant) = grants(&world).remove(0);
            put(&world, number_of(&world, "alice"), vec![(key.into_bytes(), Some(server::Grant { scope: belong_to(&planted, &did), ..grant }.write()))]);
            methods::go(&world, &Ask::get("com.atproto.space.getSpace", &format!("space=at:space/{did}/{FORUM}/main")), &token).ok();
        }
    }
}

/// An app that may do something in the spaces of one account gets nothing in those of another, though that one has let it in too, for theirs.
#[test]
fn an_app_acts_in_the_spaces_that_it_was_allowed() {
    let world = methods::chat_world();
    account(&world, "bob");
    let (alice, bob) = (did_of(&world, "alice"), did_of(&world, "bob"));
    let scope = format!("atproto space:{FORUM}?collection={THREAD}&manage=create");
    let token = |name: &str| {
        let app = format!("http://localhost?{}", form(&[("scope", &scope)]));
        exchange(&world, &login_with(&world, &app, name, &scope, &new_verifier())).ok().at("access_token")
    };
    let (hers, his) = (token("alice"), token("bob"));
    let write = |space: &str, repo: &str, collection: &str| Ask::post("com.atproto.space.createRecord", &format!(r#"{{"space":"at:space/{space}","repo":"{repo}","collection":"{collection}","record":{{}}}}"#));
    methods::go(&world, &write(&format!("{alice}/{FORUM}/main"), &alice, THREAD), &hers).ok();
    let missing = |space: &str, collection: &str| {
        let [did, kind, key] = [0, 1, 2].map(|at| space.split('/').nth(at).unwrap());
        format!("Missing required scope \"space:{kind}?authority={did}&skey={key}&collection={collection}&action=create\"")
    };
    for (space, repo, collection, token) in [
        // Another kind of record, another type of spaces, Alice's space for Bob, who has allowed Bob's alone, and the other way round.
        (format!("{alice}/{FORUM}/main"), &alice, POST, &hers),
        (format!("{alice}/com.example.room/main"), &alice, THREAD, &hers),
        (format!("{alice}/{FORUM}/main"), &bob, THREAD, &his),
        (format!("{bob}/{FORUM}/main"), &alice, THREAD, &hers),
    ] {
        methods::go(&world, &write(&space, repo, collection), token).is(403, "ScopeMissingError", &missing(&space, collection));
    }
    // To make one is another permission than to end it.
    let made = methods::go(&world, &Ask::post("com.atproto.space.createSpace", &format!(r#"{{"spaceType":"{FORUM}","skey":"his","policy":{{"$type":"com.atproto.memberspace.policy"}}}}"#)), &his).ok();
    assert_eq!(made.at("space"), format!("at:space/{bob}/{FORUM}/his"));
    methods::go(&world, &Ask::post("com.atproto.space.deleteSpace", &format!(r#"{{"space":"at:space/{bob}/{FORUM}/his"}}"#)), &his).is(403, "ScopeMissingError", &format!("Missing required scope \"space:{FORUM}?authority={bob}&skey=his&action=read_self&manage=delete\""));
}

/// Servers tell each other about spaces with a token of the account, and one of getServiceAuth would be as good. So that isn't a way into a space for an app from before there were any, or for an
/// app password, which gets into none by itself.
#[test]
fn nobody_speaks_of_spaces_in_the_accounts_name() {
    let world = methods::world();
    let did = did_of(&world, "alice");
    let old = methods::allowed(&world, "atproto transition:generic");
    let named = methods::allowed(&world, "atproto rpc:*?aud=did:web:host.zz%23x rpc:com.atproto.space.notifyRepoUpdate?aud=*");
    let mut sessions = Vec::new();
    for (name, password, is_privileged) in [("plain", "aaaa-bbbb-cccc-dddd", false), ("more", "eeee-ffff-gggg-hhhh", true)] {
        app_password(&world, &did, name, password, is_privileged);
        sessions.push(session(&world, &sign_in("alice.pds.test", password, "")).ok().at("accessJwt"));
    }
    let ask = |method: &str| Ask::get("com.atproto.server.getServiceAuth", &format!("aud=did:web:host.zz#x&lxm={method}"));
    for method in ["com.atproto.space.notifyRepoUpdate", "com.atproto.space.notifyCredentialsRevoked", "com.atproto.memberspace.x", "com.atproto.managedspace.checkAccess", "com.Atproto.Space.notifyRepoUpdate"] {
        let refusal = format!("insufficient access to request a service auth token for the following method: {method}");
        for token in [&old, &named] {
            methods::go(&world, &ask(method), token).is(400, "InvalidRequest", &refusal);
        }
        for token in &sessions {
            world.ask(&ask(method).bearer(token)).is(400, "InvalidRequest", &refusal);
        }
        // Its owner may, as before.
        world.ask(&ask(method).bearer(&methods::own(&world))).ok();
    }
    // Others only sound like these.
    for method in ["com.atproto.spaces.x", "com.example.space.x"] {
        methods::go(&world, &ask(method), &old).ok();
        sessions.iter().for_each(|token| world.ask(&ask(method).bearer(token)).ok_as(200));
    }
}

/// An import may take many runs, and an app can have less than it had when the last of them begins. Then nothing of the old repository goes.
#[test]
fn an_import_by_an_app_that_has_less_by_now() {
    const WHOLE: &str = "atproto space:*?authority=*&collection=*";
    for (scope, status) in [(WHOLE, 200), ("atproto space:*?authority=*&collection=*&action=read&action=create&action=update", 403), ("atproto", 403)] {
        let world = methods::chat_world();
        let (did, number) = (did_of(&world, "alice"), number_of(&world, "alice"));
        let ask = methods::by(&world, &Ask::upload("com.atproto.space.importRepo", methods::ARCHIVE, &methods::repo_file(&did)), &methods::allowed(&world, WHOLE));
        let (key, grant) = grants(&world).remove(0);
        // As a refresh would write it, right before the import's own batch.
        let meta = vec![(number, key.into_bytes(), Some(server::Grant { scope: scope.to_string(), part: [7; 8], count: 1, ..grant }.write()))];
        let store = world.server.clone();
        world.server.store.standin_meanwhile(Box::new(move || {
            let batch = store::Batch { expect: Vec::new(), accounts: Vec::new(), commits: Vec::new(), meta, deletions: Vec::new(), events: Vec::new() };
            assert!(store.store.submit(batch).is_ok());
        }));
        let reply = world.ask(&ask);
        assert_eq!(reply.status, status, "{scope}: {}", reply.text());
        let listed = world.ask(&Ask::get("com.atproto.space.listRecords", &format!("space=at:space/{did}/{FORUM}/main&repo={did}")).bearer(&methods::own(&world))).ok().text();
        assert_eq!((listed.contains(r#""rkey":"a""#), listed.contains(r#""rkey":"b""#)), (status != 200, status == 200), "{scope}: {listed}");
    }
}

/// While the setting is off there are no spaces here. So nobody is asked to allow anything there, no lexicon is looked up for it, and the app sees that it didn't get it.
#[test]
fn a_server_without_spaces() {
    let mut world = World::with(|config| (config.has_oauth, config.has_spaces) = (true, false));
    let direct = format!("space:{ALBUM} space:*?authority=*&collection=*&manage=delete");
    publish_app(&world, &format!("{direct} include:{SET}"));
    publish_set(&world, SET, &format!(r#"{{"type":"permission","resource":"space","spaceType":"{FORUM}","authority":"*"}},{{"type":"permission","resource":"repo","collection":["{THREAD}"]}}"#));
    publish_type(&world, FORUM, &[THREAD]);
    account(&world, "alice");
    questions(&world);
    let scope = format!("atproto {direct} include:{SET}");
    let uri = request_uri(&world, APP, &scope, "x");
    // The set is looked up, and no type.
    assert_eq!(questions(&world), [APP.to_string(), at("dns"), at("did"), at(SET)]);
    let shown = page(&world, APP, &uri).ok().text();
    assert!(!shown.contains("space") && shown.contains("com.example.thread"), "{shown}");
    let first = begin(&world, &scope);
    let public = format!("repo:{THREAD} atproto");
    assert_eq!(first.at("scope"), public);
    let second = refresh_as(&world, APP, &first.at("refresh_token")).ok();
    assert_eq!(second.at("scope"), public);

    // Any number of them is no reason to refuse the rest.
    let many: Vec<String> = (0..11).map(|number| format!("space:com.example.type{number}")).collect();
    let other = World::with(|config| (config.has_oauth, config.has_spaces) = (true, false));
    publish_app(&other, &many.join(" "));
    push_for(&other, &format!("atproto {}", many.join(" "))).ok_as(201);

    // Once there are spaces here the set may bring some, as whoever has it may at any time. What the app had asked for itself nobody has allowed.
    let net = std::mem::take(&mut *world.net.lock().unwrap());
    world.restart(|config| (config.has_oauth, config.has_spaces) = (true, true));
    *world.net.lock().unwrap() = net;
    let third = refresh_as(&world, APP, &second.at("refresh_token")).ok();
    assert_eq!(third.at("scope"), format!("space:{FORUM}?authority=*&collection={THREAD} {public}"));
}
