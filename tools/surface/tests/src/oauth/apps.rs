//! Scopes, apps and what they ask for, as pure functions. `vectors/apps.json` is what the reference's provider says to the same; apps.mjs makes it.
//! Each test names the differences.

use encoding::{base64url_decode, base64url_encode};
use hash::HmacKey;
use json::Json;
use oauth::{Action, Client, Html, Known, LIVES, LONGEST, LONGEST_SCOPE, MOST_NAMES, Mode, Names, Need, Params, Part, Permissions, Request, Scope, Signs, is_same_redirect, powers, read_form};

fn vectors(name: &str) -> Vec<Vec<Json>> {
    let vectors = json::parse(include_bytes!("../../vectors/apps.json"), &cbor::Limits { depth: 32, items: 1 << 20 }).ok().unwrap();
    let Some(Json::Array(rows)) = vectors.get(name).cloned() else { panic!("no {name}") };
    rows.into_iter().map(|row| if let Json::Array(row) = row { row } else { panic!("{name}: a row isn't a list") }).collect()
}

fn written(json: &Json) -> String {
    let mut out = Vec::new();
    json::write(json, &mut out);
    String::from_utf8(out).unwrap()
}

fn list(texts: &[String]) -> String {
    written(&sorted(&Json::Array(texts.iter().cloned().map(Json::Text).collect())))
}

/// A list of names, or of types, each once and in small letters.
fn sorted(json: &Json) -> Json {
    let Json::Array(texts) = json else { return json.clone() };
    let mut texts: Vec<String> = texts.iter().map(|text| text.text().unwrap().to_ascii_lowercase()).collect();
    texts.sort();
    texts.dedup();
    if texts.iter().any(|text| text == "*") {
        texts = vec!["*".into()];
    }
    Json::Array(texts.into_iter().map(Json::Text).collect())
}

/// In the form of the vectors.
fn meaning(text: &str) -> String {
    let Some(scope) = Scope::read(text) else { return "null".into() };
    match scope {
        Scope::Atproto | Scope::Email | Scope::Generic | Scope::Chat => format!("[\"{text}\"]"),
        Scope::Repo { collections, creates, updates, deletes } => {
            let actions = [(creates, "create"), (updates, "update"), (deletes, "delete")];
            let actions: Vec<String> = actions.iter().filter(|one| one.0).map(|one| one.1.to_string()).collect();
            format!("[\"repo\",{},{}]", list(&collections), list(&actions))
        }
        Scope::Blob { types } => format!("[\"blob\",{}]", list(&types)),
        Scope::Rpc { methods, service } => format!("[\"rpc\",{},\"{service}\"]", list(&methods)),
        Scope::Account { part, manages } => {
            let part = match part {
                Part::Email => "email",
                Part::Repo => "repo",
                Part::Status => "status",
            };
            format!("[\"account\",\"{part}\",{manages}]")
        }
        Scope::Identity { is_all } => format!("[\"identity\",\"{}\"]", if is_all { "*" } else { "handle" }),
        Scope::Include { set, service } => {
            format!("[\"include\",\"{set}\",{}]", service.map_or("null".into(), |service| format!("\"{service}\"")))
        }
        // spaces.rs has these.
        Scope::Space(spaces) => format!("[\"space\",\"{}\"]", spaces.text()),
    }
}

#[test]
fn scopes_as_the_reference_reads_them() {
    let mut differences = Vec::new();
    let mut known = 0;
    for row in vectors("scopes") {
        let text = row[0].text().unwrap();
        // A text says what went wrong. Lists are sorted, as we compare what they mean.
        let theirs = match &row[1] {
            Json::Array(parts) => written(&Json::Array(parts.iter().map(sorted).collect())),
            _ => "null".to_string(),
        };
        let ours = meaning(text);
        known += (ours != "null") as u32;
        if ours != theirs {
            differences.push((text.to_string(), theirs, ours));
        }
    }
    assert_eq!(differences, []);
    assert_eq!(known, 60);
}

/// `vectors/needs.json`: what the reference lets an app do with a scope, and which scope it says is missing.
#[test]
fn needs_as_the_reference_sees_them() {
    let vectors = parse(include_str!("../../vectors/needs.json"));
    let rows = |name: &str| {
        let Some(Json::Array(rows)) = vectors.get(name) else { panic!("no {name}") };
        rows.iter().map(|row| if let Json::Array(row) = row { row.clone() } else { panic!("a row isn't a list") }).collect::<Vec<_>>()
    };
    let needs = rows("needs");
    let text = |options: &Json, name: &str| options.get(name).and_then(Json::text).unwrap_or_default().to_string();
    let texts: Vec<(String, String, String)> = needs
        .iter()
        .map(|row| match row[0].text().unwrap() {
            "Repo" => (text(&row[1], "collection"), text(&row[1], "action"), "repo".into()),
            "Blob" => (text(&row[1], "mime"), String::new(), "blob".into()),
            "Rpc" => (text(&row[1], "lxm"), text(&row[1], "aud"), "rpc".into()),
            "Account" => (text(&row[1], "attr"), text(&row[1], "action"), "account".into()),
            _ => (text(&row[1], "attr"), String::new(), "identity".into()),
        })
        .collect();
    let ours: Vec<Need> = texts
        .iter()
        .map(|(one, two, kind)| match kind.as_str() {
            "repo" => {
                let action = match two.as_str() {
                    "create" => Action::Create,
                    "update" => Action::Update,
                    _ => Action::Delete,
                };
                Need::Write { action, collection: one }
            }
            "blob" => Need::Blob { mime: one },
            "rpc" => Need::Rpc { method: one, service: two },
            "account" => {
                let part = match one.as_str() {
                    "email" => Part::Email,
                    "repo" => Part::Repo,
                    _ => Part::Status,
                };
                Need::Account { part, manages: two == "manage" }
            }
            _ => Need::Identity { is_all: one == "*" },
        })
        .collect();
    for (row, need) in needs.iter().zip(&ours) {
        let Json::Array(refusal) = &row[2] else { panic!("nothing is missing for {need:?}") };
        assert_eq!(refusal[2].text().unwrap(), format!("Missing required scope \"{}\"", need.scope()));
    }
    let mut differences = Vec::new();
    let mut count = 0;
    for row in rows("allowed") {
        let Json::Array(numbers) = &row[1] else { panic!("no list") };
        let theirs: Vec<String> = numbers.iter().map(written).collect();
        let permissions = Permissions::read(row[0].text().unwrap());
        for (number, need) in ours.iter().enumerate() {
            let is_theirs = theirs.contains(&number.to_string());
            count += is_theirs as u32;
            if permissions.allow(need) != is_theirs {
                differences.push((row[0].text().unwrap().to_string(), number));
            }
        }
    }
    // The case of letters in a type counts nowhere, so `blob:image/png` is enough for this one.
    assert_eq!(ours[11], Need::Blob { mime: "IMAGE/PNG" });
    let same = ["blob:image/*", "blob:image/png", "blob?accept=image/png&accept=video/*"];
    assert_eq!(differences, same.map(|scope| (scope.to_string(), 11)));
    assert_eq!(count, 187);
    // A chat is one in any letters.
    let log = Need::Rpc { method: "CHAT.Bsky.convo.getLog", service: "did:web:a.zz#x" };
    assert!(!Permissions::read("transition:generic").allow(&log) && Permissions::read("transition:chat.bsky").allow(&log));
}

const PAPERS: &str = r#"{"client_id":"ID","scope":"atproto","redirect_uris":["https://app.zz/cb"],"token_endpoint_auth_method":"none","dpop_bound_access_tokens":true}"#;

fn parse(text: &str) -> Json {
    json::parse(text.as_bytes(), &cbor::Limits { depth: 32, items: 1 << 20 }).ok().expect("it isn't JSON")
}

#[test]
fn names_of_apps() {
    let mut stricter = Vec::new();
    for row in vectors("names") {
        let id = row[0].text().unwrap();
        let ours = match Known::read(id) {
            Ok(Known::Local(client)) => Ok(client),
            Ok(Known::At(url)) => {
                assert_eq!(url, id);
                Client::read(id, &parse(&PAPERS.replace("ID", id)))
            }
            Err(why) => Err(why.to_string()),
        };
        match (&row[1], ours) {
            (Json::Bool(true), Ok(client)) => {
                assert_eq!(client.id, id);
                // The reference uses the only one that there is, if nothing is asked for.
                if row[2] == Json::Null {
                    assert_eq!(client.redirects, [row[3].text().unwrap()], "{id}");
                } else {
                    assert_eq!(client.redirects.len(), 2, "{id}");
                }
            }
            (Json::Bool(false), Err(_)) => {}
            (Json::Bool(true), Err(_)) => stricter.push(id.to_string()),
            (_, ours) => panic!("{id}: the reference refuses it, and we say {ours:?}"),
        }
    }
    let expected = [
        // The profile has no ports here, and these hosts are names that nobody can have, or that others may read otherwise.
        "https://app.zz:8443/client.json",
        "https://app.internal/client.json",
        "https://app.zz./client.json",
        "https://-app.zz/client.json",
        "https://app..zz/client.json",
        "https://app_x.zz/client.json",
        // An answer can't be put after a fragment.
        "http://localhost?redirect_uri=http://127.0.0.1/cb%23x",
    ];
    assert_eq!(stricter, expected);
    let long = |length: usize| format!("https://app.zz/{}", "x".repeat(length - 15));
    assert!(Known::read(&long(1024)).is_ok() && Known::read(&long(1025)).is_err());
}

#[test]
fn papers_of_apps() {
    const ID: &str = "https://app.zz/client.json";
    let (mut good, mut bad) = (0, 0);
    // The last eight are answers, not documents: `what_an_app_answers` has them.
    let rows = vectors("documents");
    for row in &rows[..rows.len() - 8] {
        let name = row[0].text().unwrap();
        let ours = Client::read(ID, &row[1]);
        assert_eq!(ours.is_ok(), row[2] == Json::Bool(true), "{name}: {ours:?}");
        match ours {
            Ok(client) => {
                good += 1;
                assert_eq!((client.refreshes, &client.signs), (!["no grant_types", "a code alone"].contains(&name), &Signs::Never), "{name}");
                assert!(client.declares("atproto") && !client.declares("transition:email"), "{name}");
                assert_eq!(client.declares("transition:generic"), name != "a scope that nobody knows", "{name}");
            }
            Err(_) => bad += 1,
        }
    }
    assert_eq!((good, bad), (11, 27));

    // Ours alone: one of too many
    let with = |change: &str| Client::read(ID, &parse(&PAPERS.replace("ID", ID).replacen('{', &format!("{{{change},"), 1)));
    let places = |count: usize| format!(r#""redirect_uris":[{}]"#, vec!["\"https://app.zz/cb\""; count].join(","));
    let papers = |count: usize| Client::read(ID, &parse(&PAPERS.replace("ID", ID).replace(r#""redirect_uris":["https://app.zz/cb"]"#, &places(count))));
    assert!(papers(100).is_ok());
    assert_eq!(papers(101), Err("redirect_uris has more than 100".to_string()));
    assert!(with(r#""client_name":"x""#).is_ok());
}

/// Where an app may have its answer: what it may declare, and what it may then ask for. The table has what liars try.
#[test]
fn redirect_uris() {
    const ID: &str = "https://app.zz/client.json";
    let mut stricter = Vec::new();
    let mut good = 0;
    for row in vectors("places") {
        let (kind, place) = (row[0].text().unwrap(), row[1].text().unwrap());
        let papers = PAPERS.replace("ID", ID).replacen('{', &format!("{{\"application_type\":\"{kind}\","), 1);
        let papers = papers.replace(r#"["https://app.zz/cb"]"#, &written(&Json::Array(vec![Json::Text(place.into())])));
        let ours = Client::read(ID, &parse(&papers));
        match (&row[2], ours.is_ok()) {
            (Json::Bool(true), true) => {
                good += 1;
                assert!(is_same_redirect(place, place), "{place}");
            }
            (Json::Bool(false), false) => {}
            (Json::Bool(true), false) => stricter.push(format!("{kind} {place}")),
            _ => panic!("{kind} {place}: the reference refuses it"),
        }
    }
    assert_eq!(
        stricter,
        [
            // Another text for a browser than for us, or with a fragment
            "web https://APP.zz/cb",
            "web https://app.zz:443/cb",
            "web https://app.zz/cb#x",
            "web https://app.zz/a/../cb",
            "native https://APP.zz/cb",
            "native https://app.zz:443/cb",
            // Not where the app itself is, as the profile wants it
            "native https://app.zz:8443/cb",
            "native https://app.zz/cb#x",
            "native https://app.zz/a/../cb",
            "native https://other.zz/cb",
            "native https://sub.app.zz/cb",
            "native https://app.zz.evil.zz/cb",
            // Another way to write 127.0.0.1 or ::1, or none
            "native http://127.1/cb",
            "native http://2130706433/cb",
            "native http://[0:0:0:0:0:0:0:1]/cb",
            "native http://127.0.0.1:/cb",
            "native http://127.0.0.1\\@evil.zz/cb",
            // Without the slash, or with a fragment
            "native zz.app:cb",
            "native zz.app:/cb#x",
        ]
    );
    assert_eq!(good, 30);

    let mut stricter = Vec::new();
    for row in vectors("asked") {
        let declared = row[0].text().unwrap();
        let Json::Array(taken) = &row[1] else { panic!() };
        for place in vectors("places").iter().map(|row| row[1].text().unwrap().to_string()) {
            let theirs = taken.contains(&Json::Text(place.clone()));
            let ours = is_same_redirect(declared, &place);
            assert!(theirs || !ours, "{declared} and {place}: only we take it");
            if theirs != ours {
                stricter.push(format!("{declared} and {place}"));
            }
        }
    }
    // Other ways to write these addresses
    assert_eq!(stricter.len(), 14);
    let is_odd = |pair: &String| ["//127.1/", "//2130706433/", "//127.0.0.1:/", "//[0:0:"].iter().any(|odd| pair.contains(odd));
    assert!(stricter.iter().all(is_odd), "{stricter:#?}");
}

fn request(sent: &Json, key: &str) -> Result<Request, (String, String)> {
    let refused = |refusal: oauth::Refusal| (refusal.name.to_string(), refusal.why);
    let params = Params::read(sent).map_err(refused)?;
    let Ok(Known::Local(client)) = Known::read(&params.client) else { panic!("{}", params.client) };
    params.check(&client, key, None, [7; 16]).map_err(refused)
}

#[test]
fn requests_as_the_reference_sees_them() {
    let mut differences = Vec::new();
    for row in vectors("requests") {
        let (name, Json::Number(status)) = (row[0].text().unwrap(), &row[2]) else { panic!() };
        match (status.as_str(), request(&row[1], "the key")) {
            ("201", Ok(ours)) => {
                let kept = |name: &str| row[4].get(name).and_then(Json::text).map(|text| text.to_string());
                assert_eq!((Some(ours.redirect), Some(ours.scope), ours.hint), (kept("redirect_uri"), kept("scope"), kept("login_hint")), "{name}");
                let sent = |name: &str| row[1].get(name).and_then(Json::text).map(|text| text.to_string());
                assert_eq!((ours.state, Some(ours.challenge)), (sent("state"), sent("code_challenge")), "{name}");
                assert_eq!(ours.mode == Mode::Fragment, name == "fragment", "{name}");
                assert_eq!((ours.key.as_str(), ours.refreshes, ours.id), ("the key", true, [7; 16]));
            }
            ("201", Err((error, why))) => differences.push(format!("{name}: {error}, {why}")),
            (_, Ok(_)) => differences.push(format!("{name}: only we take it")),
            (_, Err((error, why))) => {
                // The same names; what is said for each is often longer in the reference, which tells how its schema failed.
                if row[3].text() != Some(error.as_str()) {
                    differences.push(format!("{name}: {error}, {why}; the reference {}", written(&row[3])));
                }
            }
        }
    }
    let expected = [
        "form_post: invalid_request, Invalid authorization request: response_mode is neither query nor fragment",
        "prompt create: invalid_request, Unsupported prompt \"create\"",
        "another key: invalid_request, The \"dpop_jkt\" isn't of the key that made the DPoP proof; the reference \"invalid_token\"",
        // Nothing here goes by these two.
        "another display: only we take it",
        "another locale: only we take it",
    ];
    assert_eq!(differences, expected);
}

fn sealed() -> (Request, HmacKey) {
    let sent = read_form(b"client_id=http://localhost&response_type=code&scope=atproto&code_challenge=c&code_challenge_method=S256&state=%C3%A9+%26&login_hint=a.zz&redirect_uri=http://127.0.0.1:4/&response_mode=fragment").unwrap();
    let mut request = request(&sent, "thumbprint").unwrap();
    request.id = [0, 0, 1, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
    (request, HmacKey::new(b"a key"))
}

/// The request stands in a URL that everybody can change.
#[test]
fn a_changed_request() {
    const NOW: u64 = 1 << 24;
    let (request, key) = sealed();
    assert_eq!(request.made(), NOW);
    let uri = request.seal(&key).unwrap();
    let start = "urn:ietf:params:oauth:request_uri:req-";
    let open = |uri: &str, now: u64| Request::open(uri, "http://localhost", &key, LIVES, now);
    assert_eq!(open(&uri, NOW), Some(request.clone()));

    // For five minutes
    assert_eq!(open(&uri, NOW + LIVES - 1), Some(request.clone()));
    assert_eq!(open(&uri, NOW + LIVES), None);
    // For the app that it is of
    assert_eq!(Request::open(&uri, "http://localhost/", &key, LIVES, NOW), None);
    // By our key, and by no other that we have
    assert_eq!(Request::open(&uri, "http://localhost", &HmacKey::new(b"another"), LIVES, NOW), None);

    let bytes = base64url_decode(uri.strip_prefix(start).unwrap()).unwrap();
    for at in 0..bytes.len() {
        for bit in 0..8 {
            let mut changed = bytes.clone();
            changed[at] ^= 1 << bit;
            assert_eq!(open(&format!("{start}{}", base64url_encode(&changed)), NOW), None, "bit {bit} of {at}");
        }
        assert_eq!(open(&format!("{start}{}", base64url_encode(&bytes[..at])), NOW), None, "cut at {at}");
    }
    for at in 0..uri.len() {
        assert_eq!(open(&uri[..at], NOW), None, "cut at {at}");
    }
    for changed in [format!("{uri}="), format!("{uri}A"), uri.replace("req-", "REQ-"), format!(" {uri}"), uri.replace(start, ""), String::new()] {
        assert_eq!(open(&changed, NOW), None);
    }
    // What we didn't write is refused also if it has our MAC, and nothing panics.
    for length in 0..120 {
        let mut other = vec![0xff; length];
        other.extend_from_slice(&key.mac(&other));
        assert_eq!(open(&format!("{start}{}", base64url_encode(&other)), NOW), None);
    }
}

/// Each part of a request counts, and none runs into the next one.
#[test]
fn no_two_requests_are_the_same_text() {
    let (request, key) = sealed();
    let with = |change: fn(&mut Request)| {
        let mut other = request.clone();
        change(&mut other);
        assert_eq!(Request::open(&other.seal(&key).unwrap(), "http://localhost", &key, LIVES, other.made()), Some(other.clone()));
        other.seal(&key).unwrap()
    };
    let mut all = vec![
        with(|_| ()),
        with(|it| it.id[15] = 0),
        with(|it| it.redirect.push('x')),
        with(|it| it.scope.push('x')),
        with(|it| it.challenge.push('x')),
        with(|it| it.key.push('x')),
        with(|it| it.state = None),
        with(|it| it.state = Some(String::new())),
        with(|it| it.hint = None),
        with(|it| (it.state, it.hint) = (it.hint.clone(), it.state.clone())),
        with(|it| (it.state, it.hint) = (None, it.state.clone())),
        with(|it| it.mode = Mode::Query),
        with(|it| it.refreshes = false),
        with(|it| it.is_silent = true),
        with(|it| (it.redirect, it.scope) = ("a".into(), "bc".into())),
        with(|it| (it.redirect, it.scope) = ("ab".into(), "c".into())),
    ];
    let count = all.len();
    all.sort();
    all.dedup();
    assert_eq!(all.len(), count);
}

/// It goes into a URL.
#[test]
fn a_long_request() {
    let (mut request, key) = sealed();
    let most = (0..LONGEST).take_while(|length| {
        request.state = Some("x".repeat(*length));
        request.seal(&key).is_some()
    });
    let most = most.count() - 1;
    assert!((2500..3000).contains(&most), "{most}");
    request.state = Some("x".repeat(most));
    let uri = request.seal(&key).unwrap();
    assert!(uri.len() <= LONGEST && uri.len() > LONGEST - 3);
    assert_eq!(Request::open(&uri, "http://localhost", &key, LIVES, request.made()), Some(request.clone()));
    // A real app has 88 scopes that name a method each, in 5,600 bytes. They have to fit beside a state of the usual length.
    let list = |count: usize| -> String { (0..count).map(|number| format!("rpc:org.example.part{}.doSomething{number}?aud=did:web:service{}.example.com%23example_service", number % 9, number % 5)).collect::<Vec<_>>().join(" ") };
    let whole = Request { scope: list(88), state: Some("s".repeat(64)), ..request.clone() };
    let uri = whole.seal(&key).unwrap();
    assert!(whole.scope.len() > 6000 && uri.len() < 2500, "{} in {}", whole.scope.len(), uri.len());
    assert_eq!(Request::open(&uri, "http://localhost", &key, LIVES, request.made()), Some(whole.clone()));
    // Packed or not, up to the longest.
    for length in [1023, 1024, 1025, LONGEST_SCOPE] {
        let whole = Request { scope: "x".repeat(length), ..whole.clone() };
        assert_eq!(Request::open(&whole.seal(&key).unwrap(), "http://localhost", &key, LIVES, request.made()), Some(whole));
    }
    let longer = Request { scope: "x".repeat(LONGEST_SCOPE + 1), ..whole };
    assert_eq!(Request::open(&longer.seal(&key).unwrap(), "http://localhost", &key, LIVES, request.made()), None);
    // A length that 16 bits can't say
    request.state = Some("x".repeat(65_536 + 10));
    assert_eq!(request.seal(&key), None);
}

#[test]
fn forms() {
    let read = |text: &[u8]| read_form(text).map(|json| written(&json));
    for (text, object) in [
        ("", "{}"),
        ("&&", "{}"),
        ("a=b", r#"{"a":"b"}"#),
        ("a=b&c=d&", r#"{"a":"b","c":"d"}"#),
        ("a", r#"{"a":""}"#),
        ("a=", r#"{"a":""}"#),
        ("=b", r#"{"":"b"}"#),
        ("a=b=c", r#"{"a":"b=c"}"#),
        ("a+b=c+d%2B", r#"{"a b":"c d+"}"#),
        ("a=%C3%A9%f0%9f%98%80", "{\"a\":\"\u{e9}\u{1f600}\"}"),
        ("a=100%&b=%zz&c=%4", r#"{"a":"100%","b":"%zz","c":"%4"}"#),
        ("a=%26%3D", r#"{"a":"&="}"#),
    ] {
        assert_eq!(read(text.as_bytes()).as_deref(), Ok(object), "{text}");
    }
    for (text, why) in [
        (&b"a=b&a=b"[..], "A parameter is there more than once"),
        (b"a=b&c=d&%61=e", "A parameter is there more than once"),
        (b"a=%ff", "Invalid URL-encoded data"),
        (b"a=\xc3", "Invalid URL-encoded data"),
        (b"%ed%a0%80=a", "Invalid URL-encoded data"),
    ] {
        assert_eq!(read(text), Err(why), "{text:?}");
    }
}

/// Where the answer is put, and that nothing in it can run into what stands beside it.
#[test]
fn the_way_back() {
    let (mut request, _) = sealed();
    let back = |request: &Request| request.back("https://pds.test", &[("code", "a&b=c#d\r\n")]);
    let answer = "iss=https%3A%2F%2Fpds.test&state=%C3%A9%20%26&code=a%26b%3Dc%23d%0D%0A";
    assert_eq!(back(&request), format!("http://127.0.0.1:4/#{answer}"));
    request.mode = Mode::Query;
    assert_eq!(back(&request), format!("http://127.0.0.1:4/?{answer}"));
    request.redirect = "https://a.zz/?b".into();
    assert_eq!(back(&request), format!("https://a.zz/?b&{answer}"));
    request.state = None;
    assert_eq!(back(&request), "https://a.zz/?b&iss=https%3A%2F%2Fpds.test&code=a%26b%3Dc%23d%0D%0A");
    request.state = Some("Aa0-._~".into());
    assert!(back(&request).contains("&state=Aa0-._~&"));
}

#[test]
fn text_in_a_page() {
    let page = Html::new().raw("<b title=\"").text("\"'<>&\u{e9}").raw("\">").part(Html::new().raw("<i>").text("&lt;")).raw("</b>");
    assert_eq!(page.done(), "<b title=\"&quot;&#39;&lt;&gt;&amp;\u{e9}\"><i>&amp;lt;</b>");
}

/// What a person is told for each kind of permission. Whoever adds a kind has to say it here, and whether it can lose somebody their account.
#[test]
fn powers_in_words() {
    let said = |scope: &str| -> Vec<String> { powers(scope, &Names { own: None, here: &[] }).into_iter().map(|power| format!("{}{}", ["! ", "* ", "- ", ""][power.reach as usize], power.text)).collect() };
    for (scope, words) in [
        ("atproto", "See which account this is: its handle and its DID"),
        ("transition:email", "See your email address"),
        ("transition:chat.bsky", "* Read your Bluesky chats, and write in them as you"),
        ("repo:*", "! Create, change and delete records of every kind"),
        ("repo:*?action=delete", "! Delete records of every kind"),
        ("repo:*?action=create&action=update", "! Create and change records of every kind"),
        ("repo:*?action=create", "* Create records of every kind"),
        ("repo?collection=app.zz.a&collection=app.zz.b&action=delete&action=create", "- Create and delete records of these kinds: app.zz.a, app.zz.b"),
        ("repo:app.zz.a?action=update", "- Change records of these kinds: app.zz.a"),
        ("repo:app.zz.a?action=delete", "- Delete records of these kinds: app.zz.a"),
        ("repo:app.zz.a?action=delete&action=update", "- Change and delete records of these kinds: app.zz.a"),
        ("repo:app.zz.a?action=create", "Create records of these kinds: app.zz.a"),
        // One line for what is allowed for several things alike, and another one for what isn't.
        ("repo:app.zz.a repo:app.zz.b?action=create repo:app.zz.c repo:app.zz.d?action=create repo:app.zz.a", "- Create, change and delete records of these kinds: app.zz.a, app.zz.c\nCreate records of these kinds: app.zz.b, app.zz.d"),
        ("repo:app.zz.a repo:* repo:app.zz.b", "! Create, change and delete records of every kind\n- Create, change and delete records of these kinds: app.zz.a, app.zz.b"),
        ("rpc:app.zz.a?aud=* rpc:app.zz.b?aud=did:web:a.zz%23b rpc:app.zz.c?aud=* rpc:*?aud=did:web:a.zz%23b", "* Ask any service as you for: app.zz.a, app.zz.c\n* Do anything as you that the service did:web:a.zz#b offers\nAsk the service did:web:a.zz#b as you for: app.zz.b"),
        ("blob:image/* blob:text/plain", "Upload files of these types: image/*, text/plain"),
        ("blob:image/* blob:*/*", "* Upload files of any type"),
        ("blob:*/*", "* Upload files of any type"),
        ("blob?accept=image/*&accept=text/plain", "Upload files of these types: image/*, text/plain"),
        ("blob?accept=a/b.%C2%A0This%E2%80%AEc%0A", "Upload files of these types: a/b.%C2%A0this%E2%80%AEc%0A"),
        ("rpc:*?aud=did:web:a.zz%23b", "* Do anything as you that the service did:web:a.zz#b offers"),
        ("rpc:app.zz.a?aud=*", "* Ask any service as you for: app.zz.a"),
        ("rpc:at.hailey.cocoon.createAgent?aud=did:web:a.zz", "* Make accounts on your server for programs, each of which says that it acts for you, and sign in to them"),
        ("rpc:com.atproto.server.createAccount?aud=*", "! Open an account with your identity on any other server. That is how an account moves away"),
        ("rpc:com.atproto.server.createAccount?aud=did:web:a.zz%23b", "! Open an account with your identity on the server did:web:a.zz#b. That is how an account moves away"),
        ("rpc?lxm=app.zz.a&lxm=app.zz.b&aud=did:web:a.zz%23b", "Ask the service did:web:a.zz#b as you for: app.zz.a, app.zz.b"),
        ("account:email", "See your email address"),
        ("account:email?action=manage", "! See your email address, and change it"),
        ("account:repo", "See the state of your repository"),
        ("account:repo?action=manage", "! Replace everything that you have published, by an import"),
        ("account:status", "See whether your account is on"),
        ("account:status?action=manage", "! Turn your account off and on"),
        ("identity:handle", "! Change your handle"),
        ("identity:*", "! Change your identity. With that it can take your account away from you for good"),
        ("nonsense", ""),
    ] {
        assert_eq!(said(scope), words.split('\n').filter(|line| !line.is_empty()).collect::<Vec<_>>(), "{scope}");
    }
    // Moving away stands at the top and alone, wherever it is among ten others, and however they are written.
    let ten: Vec<String> = (0..10).map(|number| format!("app.zz.m{number}")).collect();
    let apart: Vec<String> = ten.iter().map(|name| format!("rpc:{name}?aud=*")).collect();
    let (before, after) = apart.split_at(5);
    let leaves = "rpc:com.atproto.server.createAccount?aud=*";
    let together = format!("rpc?lxm={}&lxm=com.atproto.server.createAccount&lxm={}&aud=*", ten[..5].join("&lxm="), ten[5..].join("&lxm="));
    for scope in [format!("atproto {} {leaves} {}", before.join(" "), after.join(" ")), format!("atproto {together}")] {
        let all = said(&scope);
        assert!(all[0] == "! Open an account with your identity on any other server. That is how an account moves away", "{all:?}");
        assert_eq!(all[1..], [format!("* Ask any service as you for: {}", ten.join(", ")), "See which account this is: its handle and its DID".into()]);
    }
    let all = said("transition:generic");
    assert!(all.len() == 3 && all[0].starts_with("! Create, change and delete anything") && all[1].starts_with("* ") && all[2].ends_with("but not your Bluesky chats"), "{all:?}");
    // The worst first, wherever an app has put it, and nothing twice.
    let long: Vec<String> = (0..50).map(|number| format!("rpc:app.zz.a?aud=did:web:a{number}.zz%23b")).collect();
    let all = said(&format!("atproto transition:email {} rpc:*?aud=did:web:a.zz%23b identity:* account:email repo:*", long.join(" ")));
    let first = ["! Change your identity. With that it can take your account away from you for good", "! Create, change and delete records of every kind", "* Do anything as you that the service did:web:a.zz#b offers", "See which account this is: its handle and its DID"];
    assert_eq!((all.len(), &all[..4]), (55, &first.map(String::from)[..]));
}
