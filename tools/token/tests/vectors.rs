//! crates/token against what the reference's code and PyJWT made. vectors/token/gen says what the lines are.

mod common;

use common::*;
use curve::{Curve, PublicKey, SecretKey};
use hash::HmacKey;
use std::collections::BTreeMap;
use token::*;

fn name(error: TokenError) -> &'static str {
    match error {
        TokenError::Malformed => "Malformed",
        TokenError::WrongAlgorithm => "WrongAlgorithm",
        TokenError::BadSignature => "BadSignature",
    }
}

/// How often each pair of verdicts, the reference's and ours, came up.
#[derive(Default)]
struct Tally(BTreeMap<String, usize>);

impl Tally {
    fn add(&mut self, what: String) {
        *self.0.entry(what).or_default() += 1;
    }

    fn print(&self, title: &str) {
        println!("{title}");
        for (what, count) in &self.0 {
            println!("  {count:5} {what}");
        }
    }
}

#[test]
fn signs_as_the_reference_does() {
    let mut counts = (0, 0);
    for line in lines("reference") {
        match line[0].as_str() {
            "sign-hs" => {
                let (header, claims) = (parsed(&text(&line[2])), parsed(&text(&line[3])));
                assert_eq!(sign_hs256(&HmacKey::new(&bytes(&line[1])), &header, &claims), text(&line[4]));
                let kind = header.get("typ").and_then(|kind| kind.text()).unwrap();
                assert_eq!(written(&hs256_header(kind)), text(&line[2]));
                counts.0 += 1;
            }
            "sign-service" => {
                let curve = if line[1] == "k256" { Curve::K256 } else { Curve::P256 };
                let key = SecretKey::from_bytes(curve, &bytes(&line[2]).try_into().unwrap()).unwrap();
                assert_eq!(sign_service(&key, &parsed(&text(&line[3]))), text(&line[4]));
                counts.1 += 1;
            }
            _ => {}
        }
    }
    println!("signed as the reference: {} session and {} service tokens", counts.0, counts.1);
    assert!(counts.0 > 50 && counts.1 > 20);
}

/// What we have to say of a token, given the reference's verdict and which of our own rules it breaks.
fn agrees(verdict: &str, why: &str, ours: Result<(), TokenError>) -> bool {
    match (verdict, why) {
        ("ok", "-") => ours == Ok(()),
        // A session token with another MAC is refused before its header is read.
        ("ok", "alg") => matches!(ours, Err(TokenError::WrongAlgorithm | TokenError::BadSignature)),
        ("ok", "base64url" | "long" | "deep" | "byte-order-mark" | "crit" | "typ") => ours == Err(TokenError::Malformed),
        ("ok", _) => panic!("nobody said why {why} is refused"),
        ("SyntaxError" | "BadJwt", _) => ours == Err(TokenError::Malformed),
        _ => ours.is_err(),
    }
}

#[test]
fn verifies_session_tokens_as_the_reference_does() {
    let mut tally = Tally::default();
    let mut other_key = 0;
    for line in lines("reference").iter().filter(|line| line[0] == "verify-hs") {
        let [_, key, token, verdict, why, header, claims, label] = line.as_slice() else { panic!("{line:?}") };
        let (key, token) = (bytes(key), text(token));
        let ours = verify_hs256(&HmacKey::new(&key), &token);
        let said = match &ours {
            Ok(_) => Ok(()),
            Err(error) => Err(*error),
        };
        assert!(agrees(verdict, why, said), "{label}: reference {verdict} ({why}), ours {:?}: {token}", said.map_err(name));
        if let Ok((ours_header, ours_claims)) = &ours {
            // Json has no keys with half of a pair (see crates/json): U+FFFD is there instead.
            let claims = text(claims).replace("\\ud83d\":", "\u{fffd}\":");
            assert_eq!((written(ours_header), written(ours_claims)), (text(header), claims), "{label}");
        }
        tally.add(format!("reference {verdict}, ours {}{}", said.map_or_else(name, |_| "ok"), if why == "-" { String::new() } else { format!(" ({why})") }));

        // Without the key, nobody learns more than that.
        match verify_hs256(&HmacKey::new(b"not the key"), &token) {
            Err(TokenError::BadSignature) => other_key += 1,
            Err(TokenError::Malformed) => {}
            Err(TokenError::WrongAlgorithm) => panic!("{label}: read the header before the signature"),
            Ok(_) => panic!("{label}: any key will do"),
        }
    }
    tally.print("session tokens");
    println!("  with another key: {other_key} BadSignature, all others Malformed");
}

fn service(key: &str, token: &str) -> (Option<ServiceToken>, Result<(), TokenError>) {
    let key = PublicKey::from_did_key(key).unwrap();
    match parse_service(token) {
        Ok(parsed) => {
            let verdict = parsed.verify(&key);
            (Some(parsed), verdict)
        }
        Err(error) => (None, Err(error)),
    }
}

fn is_issuer(text: &str) -> bool {
    match text.split_once('#') {
        Some((did, name)) => syntax::Did::parse(did).is_some() && !name.is_empty() && !name.contains('#'),
        None => syntax::Did::parse(text).is_some(),
    }
}

#[test]
fn verifies_service_tokens_as_the_reference_does() {
    let mut tally = Tally::default();
    for line in lines("reference").iter().filter(|line| line[0] == "verify-service") {
        let [_, key, token, verdict, why, header, claims, label] = line.as_slice() else { panic!("{line:?}") };
        let (key, token) = (text(key), text(token));
        let (parsed, ours) = service(&key, &token);
        let said = ours.map_or_else(name, |_| "ok");
        let about = format!("{label}: reference {verdict} ({why}), ours {said}: {token}");
        match (verdict.as_str(), &parsed) {
            // These two are the caller's to say.
            ("BadJwtIss", Some(parsed)) => assert!(!is_issuer(parsed.issuer()), "{about}"),
            ("BadJwtIss", None) => {}
            ("JwtExpired", Some(parsed)) => assert!(parsed.expires() < 1797615505000, "{about}"),
            ("BadJwtType", Some(parsed)) => {
                assert!(parsed.other_type().is_some(), "{about}");
                assert!(ours == Err(TokenError::Malformed), "{about}");
            }
            // Claims that are no object. We never have more than the one answer for those.
            ("BadJwtType", None) => assert!(["a_list_for", "cut_short", "nothing_for"].iter().any(|it| label.contains(it)), "{about}"),
            _ => assert!(agrees(verdict, why, ours), "{about}"),
        }
        // What a caller goes by who wants to say what the reference says
        if let Some(parsed) = &parsed {
            match verdict.as_str() {
                "BadJwt" => assert!(!parsed.has_service_claims() && parsed.other_type().is_none_or(|it| it != it.to_lowercase()), "{about}"),
                "BadJwtType" => {}
                "BadJwtIss" => assert!(parsed.has_service_claims() || label == "iss_with_half_of_a_pair", "{about}"),
                _ => assert!(parsed.has_service_claims(), "{about}"),
            }
        }
        if ours.is_ok() && verdict == "ok" {
            let parsed = parsed.unwrap();
            // Json has no keys with half of a pair (see crates/json): U+FFFD is there instead.
            let claims = text(claims).replace("\\ud83d\":", "\u{fffd}\":");
            assert_eq!((written(parsed.header()), written(parsed.claims())), (text(header), claims), "{about}");
            assert_eq!(parsed.claims().get("iss").and_then(|it| it.text()), Some(parsed.issuer()));
            assert!(is_issuer(parsed.issuer()), "{about}");
        }
        tally.add(format!("reference {verdict}, ours {said}{}", if why == "-" { String::new() } else { format!(" ({why})") }));
    }
    tally.print("service tokens");
}

/// `Signed` takes what jose takes, unless one of our rules in `NOTES.md` refuses it.
#[test]
fn verifies_signed_tokens_as_jose_does() {
    let mut tally = Tally::default();
    for line in lines("reference").iter().filter(|line| line[0] == "verify-signed") {
        let [_, key, token, verdict, why, header, claims, label] = line.as_slice() else { panic!("{line:?}") };
        let (key, token) = (PublicKey::from_sec1(Curve::P256, &bytes(key)).unwrap(), text(token));
        let parsed = parse_signed(&token);
        let ours = parsed.as_ref().map_err(|error| *error).and_then(|parsed| parsed.verify(&key));
        let said = ours.map_or_else(name, |_| "ok");
        assert!(agrees(verdict, why, ours), "{label}: jose {verdict} ({why}), ours {said}: {token}");
        if let (Ok(parsed), Ok(())) = (&parsed, ours) {
            // Json has no keys with half of a pair (see crates/json): U+FFFD is there instead.
            let claims = text(claims).replace("\\ud83d\":", "\u{fffd}\":");
            assert_eq!((written(parsed.header()), written(parsed.claims())), (text(header), claims), "{label}");
        }
        tally.add(format!("jose {verdict}, ours {said}{}", if why == "-" { String::new() } else { format!(" ({why})") }));
    }
    tally.print("signed tokens");
    assert!(tally.0["jose ok, ours ok"] > 100);
}

/// On every token of the service tokens' vectors, with keys of both curves: a service token passes as `Signed` if its signature is 64 bytes, and what
/// passes only as `Signed` has the `typ` or the claims of something else.
#[test]
fn signed_is_a_service_token_without_its_rules() {
    let mut counts = [0; 4];
    for line in lines("reference").iter().filter(|line| line[0] == "verify-service") {
        let (key, token) = (PublicKey::from_did_key(&text(&line[1])).unwrap(), text(&line[2]));
        let (service, signed) = (parse_service(&token), parse_signed(&token));
        assert_eq!(service.is_ok(), signed.is_ok());
        let (Ok(service), Ok(signed)) = (service, signed) else { continue };
        let is_compact = encoding::base64url_decode(token.rsplit_once('.').unwrap().1).unwrap().len() == 64;
        let is_usual = service.other_type().is_none() && service.has_service_claims();
        let place = match (service.verify(&key), signed.verify(&key)) {
            (Ok(()), Ok(())) => 0,
            (Ok(()), Err(error)) => {
                assert!(error == TokenError::BadSignature && !is_compact);
                1
            }
            (Err(error), Ok(())) => {
                assert!(error == TokenError::Malformed && !is_usual);
                2
            }
            (Err(service), Err(signed)) => {
                assert!(service == signed || service == TokenError::Malformed);
                3
            }
        };
        counts[place] += 1;
    }
    println!("both {}, only a service token {}, only signed {}, neither {}", counts[0], counts[1], counts[2], counts[3]);
    assert!(counts.iter().all(|&count| count > 5));
}

#[test]
fn reads_what_pyjwt_signed() {
    let mut counts = (0, 0);
    for line in lines("independent") {
        let [kind, key, header, claims, token] = line.as_slice() else { panic!("{line:?}") };
        let (header, claims, token) = (written(&parsed(&text(header))), written(&parsed(&text(claims))), text(token));
        if kind == "hs" {
            let Ok(ours) = verify_hs256(&HmacKey::new(&bytes(key)), &token) else { panic!("{token}") };
            assert_eq!((written(&ours.0), written(&ours.1)), (header, claims));
            counts.0 += 1;
        } else {
            let (parsed, ours) = service(&text(key), &token);
            assert_eq!(ours.map_err(name), Ok(()), "{token}");
            let parsed = parsed.unwrap();
            assert_eq!((written(parsed.header()), written(parsed.claims())), (header, claims));
            counts.1 += 1;
        }
    }
    println!("read {} session and {} service tokens of PyJWT", counts.0, counts.1);
    assert_eq!(counts, (100, 200));
}

#[test]
fn reads_typ_as_the_reference_does() {
    let mut counts = [0, 0];
    for line in lines("reference").iter().filter(|line| line[0] == "type") {
        let is_type = has_type(&parsed(&text(&line[1])), &text(&line[2]));
        assert_eq!(is_type, line[3] == "ok", "{} as {}", text(&line[1]), text(&line[2]));
        counts[is_type as usize] += 1;
    }
    println!("typ: {} right, {} wrong", counts[1], counts[0]);
    assert!(counts[0] > 40 && counts[1] > 5);
}

/// `milliseconds` against the clock, as a caller compares it.
#[test]
fn expires_when_the_reference_says_so() {
    let mut tally = Tally::default();
    for line in lines("reference").iter().filter(|line| line[0].starts_with("expiry-")) {
        let (json, now) = (text(&line[1]), line[2].parse::<u64>().unwrap());
        let ours = if line[0] == "expiry-hs" {
            match milliseconds(&parsed(&json)) {
                None => "ERR_JWT_CLAIM_VALIDATION_FAILED",
                // The clock of these vectors has whole seconds.
                Some(expiry) if expiry <= now / 1000 * 1000 => "ERR_JWT_EXPIRED",
                Some(_) => "ok",
            }
        } else {
            // Not written by us, since `1e999` would become null.
            let claims = format!("{{\"iss\":\"\",\"aud\":\"\",\"exp\":{json}}}");
            let token = format!("{}.{}.", encoding::base64url_encode(b"{\"alg\":\"\"}"), encoding::base64url_encode(claims.as_bytes()));
            match parse_service(&token) {
                Err(_) => "Malformed",
                Ok(parsed) if !parsed.has_service_claims() => "BadJwt",
                Ok(parsed) if now > parsed.expires() => "JwtExpired",
                Ok(_) => "ok",
            }
        };
        assert_eq!(ours, line[3], "{} {json} at {now}", line[0]);
        tally.add(format!("{} {ours}", line[0]));
    }
    tally.print("expiry");
}

/// A fraction of a millisecond is left out, as `Math.trunc(exp * 1000)` does it, and is never rounded.
#[test]
fn leaves_out_fractions_of_a_millisecond() {
    for (exp, expected) in [
        ("5e-324", 0),
        ("0.0005", 0),
        ("0.5", 500),
        ("0.9999", 999),
        ("1.2345", 1234),
        ("1.9996", 1999),
        ("1797615505.0001", 1797615505000),
        ("1797615505.4996", 1797615505499),
        ("1797615505.9999", 1797615505999),
        ("9007199254740.991", 9007199254740990),
        ("9007199254740.992", u64::MAX),
        ("-0.0005", 0),
        ("-0.0", 0),
    ] {
        assert_eq!(milliseconds(&json::Json::Number(exp.into())), Some(expected), "{exp}");
    }
}
