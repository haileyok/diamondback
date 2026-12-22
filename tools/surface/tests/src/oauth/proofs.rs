//! Keys, nonces and DPoP proofs. `vectors/proofs.json` has what the reference's DpopManager says to 85 proofs; proofs.mjs makes it.

use curve::SecretKey;
use encoding::{base64url_decode, base64url_encode, hex_decode};
use hash::sha256;
use json::Json;
use oauth::{Bad, Jwk, Nonces, Proof, Wanted, check_proof};

/// Half a minute into a minute, as the vectors' clock.
const NOW: u64 = 1_800_000_030_000;
const MINUTE: u64 = 60_000;
const URL: &str = "https://pds.test/oauth/token";

fn parse(text: &str) -> Json {
    json::parse(text.as_bytes(), &cbor::Limits { depth: 32, items: 1 << 20 }).ok().expect("it isn't JSON")
}

fn text<'a>(json: &'a Json, name: &str) -> &'a str {
    json.get(name).and_then(Json::text).unwrap_or_else(|| panic!("no {name}"))
}

fn vectors() -> Json {
    parse(include_str!("../../vectors/proofs.json"))
}

/// A client's key, and what it puts into a proof.
pub struct Client {
    key: SecretKey,
    pub jwk: String,
    pub thumbprint: String,
}

impl Client {
    /// The vectors have two, 0 and 1, with thumbprints that jose made.
    pub fn new(which: usize) -> Client {
        let vectors = vectors();
        let Some(Json::Array(clients)) = vectors.get("clients") else { panic!("no clients") };
        Client::of(&clients[which])
    }

    /// From its private number, its public key and jose's thumbprint of that.
    pub fn of(vector: &Json) -> Client {
        let secret: [u8; 32] = base64url_decode(text(vector, "d")).unwrap().try_into().unwrap();
        let jwk = vector.get("jwk").unwrap();
        Client {
            key: SecretKey::from_bytes(curve::Curve::P256, &secret).expect("no key"),
            jwk: format!(r#"{{"kty":"EC","crv":"P-256","x":"{}","y":"{}"}}"#, text(jwk, "x"), text(jwk, "y")),
            thumbprint: text(vector, "thumbprint").to_string(),
        }
    }

    fn coordinate(&self, name: &str) -> Vec<u8> {
        base64url_decode(text(&parse(&self.jwk), name)).unwrap()
    }

    pub fn sign(&self, claims: &str) -> String {
        self.sign_under(&format!(r#"{{"typ":"dpop+jwt","alg":"ES256","jwk":{}}}"#, self.jwk), claims)
    }

    pub fn sign_under(&self, header: &str, claims: &str) -> String {
        let signed = format!("{}.{}", base64url_encode(header.as_bytes()), base64url_encode(claims.as_bytes()));
        format!("{signed}.{}", base64url_encode(&self.key.sign(&sha256(signed.as_bytes()))))
    }

    fn proof(&self, id: &str, nonce: &str) -> String {
        self.sign(&format!(r#"{{"jti":"{id}","htm":"POST","htu":"{URL}","iat":{},"nonce":"{nonce}"}}"#, NOW / 1000))
    }
}

fn wanted(now: u64) -> Wanted<'static> {
    Wanted { method: "POST", url: URL, token: None, key: None, now, passed: now }
}

/// What only our own rules refuse: ES256 is the only algorithm (OAUTH.md, "Differences from the reference"), and `crit` is never known (crates/token/NOTES.md).
const STRICTER: [&str; 2] = ["ES384", "crit"];

#[test]
fn proofs_as_the_reference_sees_them() {
    let vectors = vectors();
    let nonces = Nonces::new(&hex_decode(text(&vectors, "secret")).unwrap());
    let now = NOW;
    assert!(matches!(vectors.get("now"), Some(Json::Number(at)) if at.as_str() == now.to_string()));
    assert_eq!(nonces.next(now), text(&vectors, "nonce"));

    let Some(Json::Array(cases)) = vectors.get("cases") else { panic!("no cases") };
    let (mut taken, mut refused, mut stricter) = (0, 0, Vec::new());
    for case in cases {
        let name = text(case, "name");
        let wanted = Wanted {
            method: text(case, "method"),
            url: text(case, "url"),
            token: case.get("token").and_then(Json::text),
            key: None,
            now,
            passed: now,
        };
        let ours = check_proof(text(case, "proof"), &wanted, &nonces);
        let says = case.get("says").unwrap();
        match (says.get("ok").and_then(Json::text), &ours) {
            (Some(thumbprint), Ok(proof)) => {
                assert_eq!(proof.thumbprint, thumbprint, "{name}");
                taken += 1;
            }
            (Some(_), Err(Bad::Invalid(_))) => stricter.push(name),
            (None, Err(bad)) => {
                let kind = match bad {
                    Bad::Invalid(_) => "invalid_dpop_proof",
                    Bad::Nonce(_) => "use_dpop_nonce",
                    Bad::OtherKey => "OtherKey",
                };
                assert_eq!(kind, text(says, "error"), "{name}: {bad:?}");
                refused += 1;
            }
            (theirs, ours) => panic!("{name}: the reference says {theirs:?}, and we {ours:?}"),
        }
    }
    assert_eq!(stricter, STRICTER);
    assert_eq!((taken, refused), (23, 60));
}

/// Where the reason is ours to give, it is the reference's, as that is what a client's author searches for.
#[test]
fn reasons_are_the_references() {
    let vectors = vectors();
    let nonces = Nonces::new(&hex_decode(text(&vectors, "secret")).unwrap());
    let Some(Json::Array(cases)) = vectors.get("cases") else { panic!("no cases") };
    let mut same = 0;
    for case in cases {
        let wanted = Wanted { method: "POST", url: text(case, "url"), token: case.get("token").and_then(Json::text), key: None, now: NOW, passed: NOW };
        let (Err(Bad::Invalid(why) | Bad::Nonce(why)), Some(theirs)) =
            (check_proof(text(case, "proof"), &wanted, &nonces), case.get("says").and_then(|says| says.get("message")).and_then(Json::text))
        else {
            continue;
        };
        if why == theirs {
            same += 1;
            continue;
        }
        if text(case, "name").starts_with("alg ") {
            assert_eq!(why, "Failed to verify DPoP proof: \"alg\" (Algorithm) Header Parameter value not allowed");
            continue;
        }
        // jose says more about a token that can't be read, and theirs parses `htu` with a library that has reasons of its own.
        let name = text(case, "name");
        assert!(
            (why.starts_with("Failed to verify DPoP proof") && theirs.starts_with("Failed to verify DPoP proof"))
                || (why == "DPoP \"htu\" mismatch" && theirs.contains("\"htu\"")),
            "{name}: {why:?}, and the reference {theirs:?}"
        );
    }
    assert!(same >= 35, "only {same} are the same");
}

/// The key of RFC 9449 with the thumbprint that its section 6.1 has for it, and its examples of proofs. They are from before nonces, so
/// that is all that's wrong with them.
#[test]
fn examples_of_the_rfc() {
    const KEY: &str = "0ZcOCORZNYy-DWpqq30jZyJGHTN0d2HglBV3uiguA4I";
    const HEADER: &str = "eyJ0eXAiOiJkcG9wK2p3dCIsImFsZyI6IkVTMjU2IiwiandrIjp7Imt0eSI6IkVDIiwieCI6Imw4dEZyaHgtMzR0VjNoUklDUkRZOXpDa0RscEJoRjQyVVFVZldWQVdCRnMiLCJ5IjoiOVZFNGpmX09rX282NHpiVFRsY3VOSmFqSG10NnY5VERWclUwQ2R2R1JEQSIsImNydiI6IlAtMjU2In19";
    let header = parse(std::str::from_utf8(&base64url_decode(HEADER).unwrap()).unwrap());
    assert_eq!(Jwk::read(header.get("jwk").unwrap()).unwrap().thumbprint, KEY);

    let nonces = Nonces::new(b"any");
    for (proof, method, url, token, at) in [
        (
            "eyJqdGkiOiItQndDM0VTYzZhY2MybFRjIiwiaHRtIjoiUE9TVCIsImh0dSI6Imh0dHBzOi8vc2VydmVyLmV4YW1wbGUuY29tL3Rva2VuIiwiaWF0IjoxNTYyMjYyNjE2fQ.2-GxA6T8lP4vfrg8v-FdWP0A0zdrj8igiMLvqRMUvwnQg4PtFLbdLXiOSsX0x7NVY-FNyJK70nfbV37xRZT3Lg",
            "POST",
            "https://server.example.com/token",
            None,
            1562262616,
        ),
        (
            "eyJqdGkiOiItQndDM0VTYzZhY2MybFRjIiwiaHRtIjoiUE9TVCIsImh0dSI6Imh0dHBzOi8vc2VydmVyLmV4YW1wbGUuY29tL3Rva2VuIiwiaWF0IjoxNTYyMjY1Mjk2fQ.pAqut2IRDm_De6PR93SYmGBPXpwrAk90e8cP2hjiaG5QsGSuKDYW7_X620BxqhvYC8ynrrvZLTk41mSRroapUA",
            "POST",
            "https://server.example.com/token",
            None,
            1562265296,
        ),
        (
            "eyJqdGkiOiJlMWozVl9iS2ljOC1MQUVCIiwiaHRtIjoiR0VUIiwiaHR1IjoiaHR0cHM6Ly9yZXNvdXJjZS5leGFtcGxlLm9yZy9wcm90ZWN0ZWRyZXNvdXJjZSIsImlhdCI6MTU2MjI2MjYxOCwiYXRoIjoiZlVIeU8ycjJaM0RaNTNFc05yV0JiMHhXWG9hTnk1OUlpS0NBcWtzbVFFbyJ9.2oW9RP35yRqzhrtNP86L-Ey71EOptxRimPPToA1plemAgR6pxHF8y6-yqyVnmcw6Fy1dqd-jfxSYoMxhAJpLjA",
            "GET",
            "https://resource.example.org/protectedresource",
            Some("Kz~8mXK1EalYznwH-LC-1fBAo.4Ljp~zsPE_NeO.gxU"),
            1562262618,
        ),
    ] {
        let wanted = Wanted { method, url, token, key: Some(KEY), now: at * 1000, passed: at * 1000 };
        let says = check_proof(&format!("{HEADER}.{proof}"), &wanted, &nonces);
        assert_eq!(says, Err(Bad::Nonce("Authorization server requires nonce in DPoP proof")));
    }
}

/// Somebody has set the clock: the nonce goes by the other time, and `iat` by the clock.
#[test]
fn a_nonce_goes_by_the_time_that_passes() {
    let nonces = Nonces::new(b"key");
    let client = Client::new(0);
    let proof = |now: u64, passed: u64, nonce: &str| check_proof(&client.proof("1", nonce), &Wanted { passed, ..wanted(now) }, &nonces).map(|proof| proof.minute * 60_000);
    let passed = NOW / 60_000 * 60_000 + 3 * 3_600_000;
    let nonce = nonces.next(passed);
    assert_eq!(proof(NOW, passed, &nonce), Ok(passed + 60_000));
    assert_eq!(proof(NOW, passed + 180_000, &nonce), Err(Bad::Nonce("DPoP \"nonce\" mismatch")));
    assert!(matches!(proof(NOW + 86_400_000, passed, &nonce), Err(Bad::Invalid(_))));
}

/// A stolen token is no use without its key: whoever has it signs with another one.
#[test]
fn a_proof_by_another_key() {
    let nonces = Nonces::new(b"key");
    let (ours, thief) = (Client::new(0), Client::new(1));
    let nonce = nonces.next(NOW);
    let wanted = Wanted { key: Some(&ours.thumbprint), ..wanted(NOW) };
    assert!(check_proof(&ours.proof("1", &nonce), &wanted, &nonces).is_ok());
    assert_eq!(check_proof(&thief.proof("1", &nonce), &wanted, &nonces), Err(Bad::OtherKey));

    // With the owner's key in the header and the thief's signature
    let owners = ours.proof("1", &nonce);
    let thiefs = thief.proof("1", &nonce);
    let mixed = format!("{}.{}", owners.rsplit_once('.').unwrap().0, thiefs.rsplit_once('.').unwrap().1);
    assert_eq!(check_proof(&mixed, &wanted, &nonces), Err(Bad::Invalid("Failed to verify DPoP proof: signature verification failed")));
}

/// Whoever takes a proof looks its mark up. So the same proof has to have the same one, also when it was signed once more, and no other
/// client may be able to use up somebody's.
#[test]
fn marks() {
    let nonces = Nonces::new(b"key");
    let (one, two) = (Client::new(0), Client::new(1));
    let (now, next) = (nonces.next(NOW - MINUTE), nonces.next(NOW));
    let mark = |client: &Client, id: &str, nonce: &str| check_proof(&client.proof(id, nonce), &wanted(NOW), &nonces).unwrap().mark;
    let first = mark(&one, "a", &now);
    assert_eq!(first, mark(&one, "a", &now));
    assert_eq!(first, mark(&one, "a", &next));
    assert_ne!(first, mark(&one, "b", &now));
    assert_ne!(first, mark(&two, "a", &now));
}

/// A proof is as old as its nonce, whatever its `iat` says, and nobody else can make a nonce.
#[test]
fn nonces_have_three_minutes() {
    let nonces = Nonces::new(b"key");
    let minute = NOW / MINUTE;
    let nonce = nonces.next(NOW);
    assert_eq!(base64url_decode(&nonce).unwrap().len(), 32);
    for (now, good) in [
        // The clock went back by more than a minute
        (NOW - MINUTE, false),
        (NOW, true),
        ((minute + 1) * MINUTE, true),
        ((minute + 3) * MINUTE - 1, true),
        ((minute + 3) * MINUTE, false),
    ] {
        assert_eq!(nonces.minute_of(&nonce, now), good.then_some(minute + 1), "{now}");
        // Its marks may go only when it can't be taken any more.
        assert_eq!(Nonces::is_past(minute + 1, now), now >= (minute + 3) * MINUTE, "{now}");
    }
    // At least two minutes, whenever it was given out
    assert!(nonces.minute_of(&nonces.next(MINUTE * 7), MINUTE * 9).is_some());
    assert!(nonces.minute_of(&nonces.next(MINUTE * 7 - 1), MINUTE * 9 - 1).is_some());
    assert_eq!(Nonces::new(b"another key").minute_of(&nonce, NOW), None);
    assert_eq!(nonces.minute_of("", NOW), None);
    // Just after 1970
    assert_eq!(nonces.minute_of(&nonces.next(0), 0), Some(1));
}

/// How long an ID may be, at the edge.
#[test]
fn a_long_id() {
    let nonces = Nonces::new(b"key");
    let client = Client::new(0);
    let nonce = nonces.next(NOW);
    assert!(check_proof(&client.proof(&"x".repeat(256), &nonce), &wanted(NOW), &nonces).is_ok());
    assert_eq!(check_proof(&client.proof(&"x".repeat(257), &nonce), &wanted(NOW), &nonces), Err(Bad::Invalid("DPoP \"jti\" missing")));
}

#[test]
fn keys_that_are_not() {
    let good = Client::new(0);
    let read = |jwk: &str| Jwk::read(&parse(jwk));
    assert_eq!(read(&good.jwk).unwrap().thumbprint, good.thumbprint);
    for (name, from, to) in [
        ("another type", "\"EC\"", "\"OKP\""),
        ("another curve", "P-256", "P-384"),
        ("a curve in small letters", "P-256", "p-256"),
        ("no x", "\"x\"", "\"z\""),
        ("no y", "\"y\"", "\"z\""),
        ("a private key", "{", "{\"d\":\"AA\","),
        ("a private key that is null", "{", "{\"d\":null,"),
    ] {
        assert!(good.jwk.contains(from), "{name}");
        assert!(read(&good.jwk.replacen(from, to, 1)).is_none(), "{name}");
    }
    // Zero in front, or a number at or over the prime: another way to write a key, and so another thumbprint.
    let coordinates = |x: &[u8], y: &[u8]| {
        read(&format!(r#"{{"kty":"EC","crv":"P-256","x":"{}","y":"{}"}}"#, base64url_encode(x), base64url_encode(y))).is_some()
    };
    let (x, y) = (good.coordinate("x"), good.coordinate("y"));
    let (x, y) = (x.as_slice(), y.as_slice());
    assert!(coordinates(x, y));
    assert!(!coordinates(y, x));
    assert!(!coordinates(&[&[0], x].concat(), y));
    assert!(!coordinates(&[0; 32], &[0; 32]));
    assert!(!coordinates(&[255; 32], y));
    assert!(!coordinates(x, &[]));
    // The same 64 bytes, cut elsewhere
    let both = [x, y].concat();
    assert!(!coordinates(&both[..33], &both[33..]));
    assert!(!coordinates(&both[..31], &both[31..]));
}

/// It is a stranger's text, so whatever is cut, doubled or exchanged, the answer is no, and nothing panics.
#[test]
fn broken_proofs() {
    let nonces = Nonces::new(b"key");
    let proof = Client::new(0).proof("1", &nonces.next(NOW));
    let check = |proof: &str| check_proof(proof, &wanted(NOW), &nonces);
    assert!(check(&proof).is_ok());
    for at in 0..proof.len() {
        assert!(check(&proof[..at]).is_err(), "cut at {at}");
        let was = proof.as_bytes()[at];
        for new in ['A', '.', '=', '\u{e9}'] {
            if new as u32 != was as u32 {
                let changed = format!("{}{new}{}", &proof[..at], &proof[at + 1..]);
                assert!(check(&changed).is_err(), "{new:?} at {at}");
            }
        }
    }
    assert!(check(&"a.".repeat(100_000)).is_err());
    let same: Proof = check(&proof).unwrap();
    assert_eq!(check(&proof), Ok(same));
}
