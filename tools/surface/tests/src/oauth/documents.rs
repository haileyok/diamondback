//! What anybody may read about how to sign in. `vectors/metadata.json` is what the reference's provider says of itself.

use crate::requests::{Sent, Site};
use crate::world::World;
use http::Method;
use json::Json;

const DOCUMENTS: [&str; 3] = ["/.well-known/oauth-protected-resource", "/.well-known/oauth-authorization-server", "/oauth/jwks"];

fn site() -> Site {
    Site::of(World::with(|config| config.has_oauth = true))
}

fn parse(bytes: &[u8]) -> Json {
    json::parse(bytes, &cbor::Limits { depth: 32, items: 1 << 20 }).ok().expect("it isn't JSON")
}

fn written(json: Option<&Json>) -> String {
    let mut out = Vec::new();
    if let Some(json) = json {
        json::write(json, &mut out);
    }
    String::from_utf8(out).unwrap()
}

#[test]
fn metadata_are_the_references_but_for_what_we_do_not_have() {
    let answer = site().answer(&Sent::get(DOCUMENTS[1]));
    assert_eq!((answer.status, answer.headers.get("cache-control")), (200, Some("max-age=300")));
    let (Json::Object(ours), Json::Object(theirs)) = (parse(&answer.body), parse(include_bytes!("../../vectors/metadata.json"))) else { panic!() };
    let algorithms = r#"["RS256","RS384","RS512","PS256","PS384","PS512","ES256","ES256K","ES384","ES512"]"#;
    let mut differences = Vec::new();
    for (name, value) in &theirs {
        let own = written(ours.iter().find(|pair| pair.0 == *name).map(|pair| &pair.1));
        if own != written(Some(value)) {
            differences.push((name.as_str(), written(Some(value)), own));
        }
    }
    let expected = [
        ("request_parameter_supported", "true", "false"),
        ("response_modes_supported", r#"["query","fragment","form_post"]"#, r#"["query","fragment"]"#),
        ("request_object_signing_alg_values_supported", &algorithms.replace(']', r#","none"]"#), ""),
        ("request_object_encryption_alg_values_supported", "[]", ""),
        ("request_object_encryption_enc_values_supported", "[]", ""),
        ("token_endpoint_auth_signing_alg_values_supported", algorithms, r#"["ES256"]"#),
        ("dpop_signing_alg_values_supported", algorithms, r#"["ES256"]"#),
        ("prompt_values_supported", r#"["none","login","consent","select_account","create"]"#, r#"["none","login","consent","select_account"]"#),
    ];
    assert_eq!(differences, expected.map(|(name, theirs, ours)| (name, theirs.to_string(), ours.to_string())));
    for (name, _) in &ours {
        assert!(theirs.iter().any(|pair| pair.0 == *name), "the reference has no {name}");
    }
}

#[test]
fn the_other_documents() {
    let site = site();
    let resource = site.answer(&Sent::get(DOCUMENTS[0]));
    // Bytes that the reference's PDS has too, for its own name
    let expected = r#"{"resource":"https://pds.test","authorization_servers":["https://pds.test"],"scopes_supported":[],"bearer_methods_supported":["header"],"resource_documentation":"https://atproto.com"}"#;
    assert_eq!(String::from_utf8_lossy(&resource.body), expected);
    assert_eq!(resource.headers.get("cache-control"), None);
    let keys = site.answer(&Sent::get(DOCUMENTS[2]));
    assert_eq!((String::from_utf8_lossy(&keys.body).as_ref(), keys.headers.get("cache-control")), (r#"{"keys":[]}"#, Some("max-age=300")));
}

/// An app in a browser reads them from another origin.
#[test]
fn who_may_read_them_and_how() {
    let site = site();
    for path in DOCUMENTS {
        for verb in [Method::Get, Method::Head] {
            let answer = site.answer(&Sent::new(verb, path).header("Origin", "https://app.test"));
            assert_eq!(answer.status, 200, "{path}");
            assert_eq!(answer.headers.get("access-control-allow-origin"), Some("*"), "{path}");
            assert!(answer.headers.get("content-type").unwrap().starts_with("application/json"), "{path}");
        }
        for verb in [Method::Post, Method::Put, Method::Delete] {
            let answer = site.answer(&Sent::new(verb, path));
            answer.is(405, "MethodNotAllowed", "Method Not Allowed");
            assert_eq!(answer.headers.get("allow"), Some("OPTIONS, GET, HEAD"), "{path}");
        }
        assert_eq!(site.answer(&Sent::new(Method::Options, path)).status, 204, "{path}");
        assert_eq!(site.answer(&Sent::get(&format!("{path}?x"))).status, 200, "{path}");
        assert_eq!(site.answer(&Sent::get(&format!("{path}/"))).status, 404, "{path}");
    }
}

/// While the setting is off nothing says that apps could sign in here: this is what the server said before it knew of OAuth.
#[test]
fn without_the_setting_there_is_nothing() {
    let site = Site::of(World::new());
    for path in DOCUMENTS.iter().chain(&["/oauth/par", "/oauth/authorize", "/oauth/token", "/oauth/revoke"]) {
        for verb in [Method::Get, Method::Head, Method::Post, Method::Put] {
            site.answer(&Sent::new(verb, path)).is(404, "NotFound", "Not Found");
        }
    }
}
