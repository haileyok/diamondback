//! What has to hold for any token, tried on many.

mod common;

use common::*;
use curve::{Curve, SecretKey};
use hash::HmacKey;
use json::Json;
use std::io::Write;
use token::*;

fn any_text(random: &mut Random) -> String {
    let some = ["did:plc:ewvi7nxzyoun6zhxrhs64oiz", "", "a", "é", "🦋", "\"", "\\", "\n", "\0", ".", "com.atproto.access", "\u{2028}"];
    (0..random.below(4)).map(|_| some[random.below(some.len())]).collect()
}

fn any_json(random: &mut Random, depth: usize) -> Json {
    match random.below(if depth == 0 { 4 } else { 6 }) {
        0 => Json::Null,
        1 => Json::Bool(random.below(2) == 1),
        2 => Json::Number((random.next() as i64 >> (11 + random.below(50))).to_string()),
        3 => Json::Text(any_text(random)),
        4 => Json::Array((0..random.below(4)).map(|_| any_json(random, depth - 1)).collect()),
        _ => Json::Object((0..random.below(4)).map(|i| (format!("k{i}{}", any_text(random)), any_json(random, depth - 1))).collect()),
    }
}

/// Claims with these members first, and then any.
fn claims(random: &mut Random, first: &[(&str, Json)]) -> Json {
    let mut members: Vec<_> = first.iter().map(|(key, value)| (key.to_string(), value.clone())).collect();
    for i in 0..random.below(5) {
        members.push((format!("x{i}{}", any_text(random)), any_json(random, 3)));
    }
    Json::Object(members)
}

fn service_claims(random: &mut Random) -> Json {
    claims(random, &[
        ("iss", Json::Text("did:plc:ewvi7nxzyoun6zhxrhs64oiz".into())),
        ("aud", Json::Text("did:web:api.bsky.app#bsky_appview".into())),
        ("exp", Json::Number("9999999999".into())),
        ("lxm", Json::Text("app.bsky.feed.getTimeline".into())),
    ])
}

fn secret(random: &mut Random, curve: Curve) -> SecretKey {
    loop {
        if let Some(key) = SecretKey::from_bytes(curve, &random.bytes(32).try_into().unwrap()) {
            return key;
        }
    }
}

/// What we sign, we read, and tools/token/check.sh then asks the reference and PyJWT too.
#[test]
fn reads_what_it_signed() {
    let random = &mut Random(1);
    let mut out = std::fs::File::create(std::env::var("SIGNED_BY_US").unwrap()).unwrap();
    for i in 0..500 {
        let key = any_text(random) + &"k".repeat(random.below(100) + 1);
        let header = hs256_header(if i % 2 == 0 { "at+jwt" } else { "refresh+jwt" });
        let subject = any_text(random);
        let claims = claims(random, &[("sub", Json::Text(subject))]);
        let token = sign_hs256(&HmacKey::new(key.as_bytes()), &header, &claims);
        let Ok(read) = verify_hs256(&HmacKey::new(key.as_bytes()), &token) else { panic!("{token}") };
        assert!(read == (header.clone(), claims.clone()), "{token}");
        writeln!(out, "hs {} {} {} {}", hex(key.as_bytes()), hex(token.as_bytes()), hex(written(&header).as_bytes()), hex(written(&claims).as_bytes())).unwrap();
    }
    for i in 0..300 {
        let curve = [Curve::K256, Curve::P256][i % 2];
        let key = secret(random, curve);
        let claims = service_claims(random);
        let token = sign_service(&key, &claims);
        let Ok(parsed) = parse_service(&token) else { panic!("{token}") };
        assert!(parsed.verify(&key.public()) == Ok(()));
        assert!(*parsed.claims() == claims);
        let did = key.public().to_did_key();
        writeln!(out, "service {} {} {} {}", hex(did.as_bytes()), hex(token.as_bytes()), hex(written(parsed.header()).as_bytes()), hex(written(&claims).as_bytes())).unwrap();
    }
}

/// What any header comes to once its signature holds, read from the start and with none known by heart.
fn read(part: &str) -> Result<Json, TokenError> {
    let bytes = encoding::base64url_decode(part).ok_or(TokenError::Malformed)?;
    let header = json::parse(&bytes, &cbor::Limits { depth: 32, items: LONGEST }).map_err(|_| TokenError::Malformed)?;
    match &header {
        Json::Object(_) if header.get("crit").is_some() => Err(TokenError::Malformed),
        Json::Object(_) if header.get("alg") != Some(&Json::Text("HS256".into())) => Err(TokenError::WrongAlgorithm),
        Json::Object(_) => Ok(header),
        _ => Err(TokenError::Malformed),
    }
}

/// `verify_hs256` knows the two headers that we write, and has to say the same of them and of all that look like them as if it didn't. Each of
/// these has a right signature, so that its header is looked at. One key serves for all of them, and says what one made for that token alone does.
#[test]
fn knows_our_headers_and_no_others() {
    let secret = b"a secret";
    let (key, other_key) = (HmacKey::new(secret), HmacKey::new(b"another secret"));
    let claims = encoding::base64url_encode(b"{}");
    let source = include_str!("../../../crates/token/src/session.rt");
    let mut said = [0; 3];
    let mut look = |part: &str| {
        let signed = format!("{part}.{claims}");
        let token = format!("{signed}.{}", encoding::base64url_encode(&hash::hmac_sha256(secret, signed.as_bytes())));
        let ours = verify_hs256(&key, &token);
        assert!(ours == verify_hs256(&HmacKey::new(secret), &token), "{part}: a key that was used says something else");
        assert!(verify_hs256(&other_key, &token) == Err(TokenError::BadSignature), "{part}");
        let ours = ours.map(|it| it.0);
        said[match &ours {
            Ok(_) => 0,
            Err(TokenError::Malformed) => 1,
            Err(_) => 2,
        }] += 1;
        assert!(ours == read(part), "{part}");
    };
    for kind in ["at+jwt", "refresh+jwt"] {
        let written = written(&hs256_header(kind));
        let part = encoding::base64url_encode(written.as_bytes());
        assert!(source.contains(&format!("\"{part}\" => Some(\"{kind}\")")), "it doesn't know what we write");
        look(&part);
        // Its letters, one changed, one more or one less
        for at in 0..=part.len() {
            for c in (0..128u8).filter(|c| *c != b'.') {
                look(&format!("{}{}{}", &part[..at], c as char, &part[at..]));
                if at < part.len() {
                    look(&format!("{}{}{}", &part[..at], c as char, &part[at + 1..]));
                }
            }
            look(&part[..at]);
            look(&part[at..]);
        }
        // The same for what they say, so that most are headers, of other algorithms, other types and none
        for at in 0..=written.len() {
            for c in 0..128u8 {
                look(&encoding::base64url_encode(format!("{}{}{}", &written[..at], c as char, &written[at..]).as_bytes()));
                if at < written.len() {
                    look(&encoding::base64url_encode(format!("{}{}{}", &written[..at], c as char, &written[at + 1..]).as_bytes()));
                }
            }
        }
        for more in [",\"crit\":[]", ",\"crit\":[\"b64\"]", ",\"alg\":\"none\"", ",\"alg\":\"HS256\"", ",\"typ\":\"JWT\"", ",\"a\":1", ","] {
            look(&encoding::base64url_encode(written.replace('}', &format!("{more}}}")).as_bytes()));
        }
        look(&format!("{part}{part}"));
        look(&part.to_lowercase());
    }
    println!("{} of these headers pass, {} are malformed, {} name another algorithm", said[0], said[1], said[2]);
    assert_eq!(said, [6567, 28480, 4399]);
}

/// A prepared key takes what was signed with its secret, however long that is, and nothing of the others.
#[test]
fn a_key_is_as_good_as_its_secret() {
    let random = &mut Random(4);
    let secrets: Vec<_> = (1..200).map(|length| random.bytes(length)).collect();
    let keys: Vec<_> = secrets.iter().map(|secret| HmacKey::new(secret)).collect();
    for (i, secret) in secrets.iter().enumerate() {
        let token = sign_hs256(&HmacKey::new(secret), &hs256_header("at+jwt"), &parsed("{\"sub\":\"did:plc:x\"}"));
        for (j, key) in keys.iter().enumerate() {
            let ours = verify_hs256(key, &token).map(|_| ());
            assert_eq!(ours.is_ok(), i == j, "signed with {} bytes, checked with {}", i + 1, j + 1);
            assert!(i == j || ours == Err(TokenError::BadSignature));
        }
    }
}

struct Has<T>(std::marker::PhantomData<T>);

/// What `Has<T>` answers if none of the methods below, which come first, is there for this `T`.
trait HasNot {
    fn debug(&self) -> bool {
        false
    }
    fn clone(&self) -> bool {
        false
    }
}

impl<T> HasNot for Has<T> {}

impl<T: std::fmt::Debug> Has<T> {
    fn debug(&self) -> bool {
        true
    }
}

impl<T: Clone> Has<T> {
    fn clone(&self) -> bool {
        true
    }
}

/// Whoever has a prepared key can sign. So it gets into no log and no second place by itself.
#[test]
fn a_key_is_neither_printed_nor_copied() {
    let (it, plain) = (Has::<HmacKey>(std::marker::PhantomData), Has::<[u32; 8]>(std::marker::PhantomData));
    assert!(plain.debug() && plain.clone(), "this can't tell");
    assert!(!it.debug() && !it.clone());
}

/// With one character changed to any other, taken out or said twice, a session token is refused. So there is one text for each.
#[test]
fn no_other_text_passes() {
    let secret = b"a secret";
    let key = &HmacKey::new(secret);
    let token = sign_hs256(&HmacKey::new(secret), &hs256_header("at+jwt"), &parsed("{\"sub\":\"did:plc:x\",\"exp\":1}"));
    assert!(verify_hs256(key, &token).is_ok());
    let mut tried = 0;
    for at in 0..token.len() {
        for c in 0..128u8 {
            let mut other = token.clone().into_bytes();
            other[at] = c;
            let other = String::from_utf8(other).unwrap();
            assert_eq!(verify_hs256(key, &other).is_ok(), other == token, "{other:?}");
            tried += 1;
            let mut longer = token.clone();
            longer.insert(at, c as char);
            assert!(verify_hs256(key, &longer).is_err(), "{longer:?}");
            tried += 1;
        }
        let mut shorter = token.clone();
        shorter.remove(at);
        assert!(verify_hs256(key, &shorter).is_err() && verify_hs256(key, &token[..at]).is_err());
    }
    println!("{tried} other texts refused");

    // Every bit of the 32 bytes counts.
    let (signed, signature) = token.rsplit_once('.').unwrap();
    let right = encoding::base64url_decode(signature).unwrap();
    for bit in 0..256 {
        let mut wrong = right.clone();
        wrong[bit / 8] ^= 1 << (bit % 8);
        let other = format!("{signed}.{}", encoding::base64url_encode(&wrong));
        assert!(verify_hs256(key, &other) == Err(TokenError::BadSignature), "bit {bit}");
    }
}

#[test]
fn a_changed_service_token_is_refused() {
    let random = &mut Random(2);
    let mut tried = 0;
    for curve in [Curve::K256, Curve::P256] {
        let key = secret(random, curve);
        let token = sign_service(&key, &service_claims(random));
        let public = key.public();
        for at in 0..token.len() {
            for _ in 0..3 {
                let mut other = token.clone().into_bytes();
                other[at] = b"ABCxyz019-_.="[random.below(13)];
                let other = String::from_utf8(other).unwrap();
                if other != token {
                    let passes = parse_service(&other).is_ok_and(|parsed| parsed.verify(&public).is_ok());
                    assert!(!passes, "{other}");
                    tried += 1;
                }
            }
        }
    }
    println!("{tried} other texts refused");
}

/// Nothing panics, however long or odd it is.
#[test]
fn survives_anything() {
    let random = &mut Random(3);
    let good = sign_hs256(&HmacKey::new(b"k"), &hs256_header("at+jwt"), &parsed("{\"iss\":\"a\",\"aud\":\"b\",\"exp\":1}"));
    let mut texts: Vec<String> = vec![".".repeat(3_000_000), "A".repeat(3_000_000), format!("{good}{}", "A".repeat(3_000_000)), "é.é.é".into(), "🦋".into()];
    for _ in 0..20_000 {
        let length = random.below(40);
        texts.push(random.bytes(length).iter().map(|&byte| if byte < 100 { '.' } else { byte as char }).collect());
        let mut mixed: Vec<char> = good.chars().collect();
        for _ in 0..random.below(6) + 1 {
            let at = random.below(mixed.len());
            mixed[at] = random.next() as u8 as char;
        }
        texts.push(mixed.into_iter().collect());
    }
    let (key, other_key) = (HmacKey::new(b"k"), HmacKey::new(b"another"));
    for text in &texts {
        assert!(verify_hs256(&other_key, text).is_err());
        let _ = verify_hs256(&key, text);
        if let Ok(parsed) = parse_service(text) {
            let _ = (parsed.issuer().len(), parsed.expires(), parsed.other_type().is_some());
        }
    }
    println!("{} texts", texts.len());
}
