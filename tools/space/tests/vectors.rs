//! What the reference's own code says (vectors/space), against ours.

#[path = "common/mod.rs"]
mod common;

use cbor::Cid;
use curve::{Curve, PublicKey, SecretKey};
use common::*;
use space::*;
use syntax::{Did, Tid};

fn cid(field: &str) -> Option<Cid> {
    if field == "-" { None } else { Some(Cid::from_text(field).unwrap()) }
}

// ---- The set hash

#[test]
fn output() {
    for line in lines("set", "output") {
        let input: Vec<u8> = (0..line[0].parse().unwrap()).map(|i: usize| (i % 251) as u8).collect();
        let mut set = SetHash::empty();
        set.add(&input);
        assert!(hex(&set.state()) == line[1], "{} bytes", line[0]);
    }
}

#[test]
fn sets() {
    for line in lines("set", "set") {
        let mut set = SetHash::empty();
        for step in &line[2..] {
            let element = bytes(&step[1..]);
            if step.starts_with('+') { set.add(&element) } else { set.remove(&element) }
        }
        assert_eq!(hex(&set.digest()), line[0], "{line:?}");
        assert_eq!(set.is_empty(), line[1] == "1", "{line:?}");
        assert_eq!(set == SetHash::empty(), line[1] == "1");
    }
}

#[test]
fn states() {
    for line in lines("set", "state") {
        let state: Vec<u8> = Random(7).bytes(line[0].parse().unwrap());
        let read = SetHash::from_state(&state);
        assert_eq!(read.is_some(), line[1] == "ok", "{line:?}");
        assert!(read.is_none_or(|set| set.state()[..] == state));
    }
}

#[test]
fn elements() {
    for line in lines("set", "element") {
        assert_eq!(hex(&element(&bytes(&line[0]), &cid(&line[1]).unwrap())), line[2]);
    }
}

#[test]
fn changes() {
    for line in lines("set", "ops") {
        let mut set = SetHash::empty();
        for op in line[1..].chunks(3) {
            set.change(&bytes(&op[0]), cid(&op[1]).as_ref(), cid(&op[2]).as_ref());
        }
        assert_eq!(hex(&set.digest()), line[0]);
    }
}

#[test]
fn commits() {
    for line in lines("set", "commit") {
        let mut set = SetHash::empty();
        for record in line[5..].chunks(2) {
            set.change(&bytes(&record[0]), None, cid(&record[1]).as_ref());
        }
        assert_eq!(hex(&set.digest()), line[3]);
        let commit = Commit {
            repo: Did::parse(&line[0]).unwrap(),
            space: SpaceRef::parse(&line[1]).unwrap(),
            rev: Tid::parse(&line[2]).unwrap(),
            data: set.digest(),
        };
        assert_eq!(written(&commit.to_json()), text(&line[4]));
    }
}

// ---- The secret of a request, and MACs

fn profile(field: &str) -> Profile {
    if field == "commit" { Profile::Commit } else { Profile::Record }
}

fn p256(field: &str) -> SecretKey {
    SecretKey::from_bytes(Curve::P256, bytes(field).as_slice().try_into().unwrap()).unwrap()
}

/// What the reference said: `ok`, a message, or `other` for any other exception.
fn agrees<T>(ours: Result<T, Refused>, verdict: &str, line: &dyn std::fmt::Debug) -> Option<T> {
    match (ours, verdict) {
        (Ok(it), "ok") => Some(it),
        (Err(_), "other") => None,
        (Err(refused), _) => {
            assert_eq!(if verdict == "ok" { verdict.to_string() } else { text(verdict) }, refused.message, "{line:?}");
            None
        }
        (Ok(_), _) => panic!("we take it, and the reference says {verdict}: {line:?}"),
    }
}

#[test]
fn requests_for_a_mac() {
    for line in lines("mac", "ask") {
        assert_eq!(write_mac_request(profile(&line[0]), &line[1]), text(&line[2]));
    }
    for line in lines("mac", "request") {
        let header = String::from_utf8_lossy(&bytes(&line[1])).into_owned();
        let ours = parse_mac_request(Some(&header), profile(&line[0]));
        if line[2] == "none" {
            assert!(matches!(ours, Ok(None)), "{header}");
        } else if let Some(request) = agrees(ours, &line[2], &header) {
            assert_eq!(request.unwrap().share(), line[4], "{header}");
        }
    }
    assert!(matches!(parse_mac_request(None, Profile::Commit), Ok(None)));
}

#[test]
fn shares() {
    for line in lines("mac", "share") {
        let share = PublicKey::from_did_key(&line[1]);
        if share.is_some_and(|key| key.to_compressed()[1..] == [0; 32]) {
            // Two points of P-256 have x = 0. SEC 1 allows them and so does curve, and noble doesn't.
            assert!(decapsulate(&p256(&line[0]), &line[1]).is_ok() && line[2] != "ok");
            continue;
        }
        agrees(decapsulate(&p256(&line[0]), &line[1]), &line[2], &line);
    }
}

fn commit(fields: &[String]) -> Commit {
    Commit {
        repo: Did::parse(&fields[0]).unwrap(),
        space: SpaceRef::parse(&fields[1]).unwrap(),
        rev: Tid::parse(&fields[2]).unwrap(),
        data: bytes(&fields[3]).try_into().unwrap(),
    }
}

/// The three headers, of which `none` stands for one that isn't there.
fn answer(fields: &[String]) -> [Option<String>; 3] {
    [0, 1, 2].map(|i| if fields[i] == "none" { None } else { Some(String::from_utf8_lossy(&bytes(&fields[i])).into_owned()) })
}

fn borrowed(it: &[Option<String>; 3]) -> MacAnswer<'_> {
    MacAnswer { covered: it[0].as_deref(), input: it[1].as_deref(), signature: it[2].as_deref() }
}

#[test]
fn answers_with_a_mac() {
    for (kind, what) in [("commit", 4), ("record", 2)] {
        for line in lines("mac", kind) {
            let (host, once, share) = (p256(&line[0]), p256(&line[1]), &line[2]);
            let request = parse_mac_request(Some(&text(&line[3])), profile(kind)).unwrap().unwrap();
            assert_eq!(request.share(), share);
            let secret = decapsulate(&host, request.share()).unwrap();
            let (it, theirs) = line[4..].split_at(what);
            let headers = match kind {
                "commit" => commit_headers(&commit(it), &request, &secret),
                _ => record_headers(&text(&it[0]), &cid(&it[1]).unwrap(), &request, &secret),
            };
            let names = [profile(kind).name(), "signature-input", "signature"];
            for i in 0..3 {
                assert_eq!((headers[i].0, headers[i].1.as_str()), (names[i], text(&theirs[i]).as_str()));
            }
            // The syncer comes to the same secret.
            let (sent, secret) = encapsulate(&host.public().to_did_key(), &once).unwrap();
            assert_eq!(&sent, share);
            let answer = answer(theirs);
            match kind {
                "commit" => check_commit_mac(&commit(it), &borrowed(&answer), share, &secret).unwrap(),
                _ => check_record_mac(&text(&it[0]), &cid(&it[1]).unwrap(), &borrowed(&answer), share, &secret).unwrap(),
            }
        }
    }
}

#[test]
fn checks_of_a_mac() {
    for (kind, what) in [("check-commit", 4), ("check-record", 2)] {
        for line in lines("mac", kind) {
            let (it, rest) = line[2..].split_at(what);
            let (share, secret) = encapsulate(&line[0], &p256(&line[1])).unwrap();
            let answer = answer(rest);
            let ours = match kind {
                "check-commit" => check_commit_mac(&commit(it), &borrowed(&answer), &share, &secret),
                _ => check_record_mac(&text(&it[0]), &cid(&it[1]).unwrap(), &borrowed(&answer), &share, &secret),
            };
            agrees(ours, &rest[3], &answer);
        }
    }
}

// ---- Tokens

fn kind(field: &str) -> TokenKind {
    [TokenKind::Delegation, TokenKind::Credential, TokenKind::Attestation].into_iter().find(|kind| kind.name() == field).unwrap()
}

fn token(field: &str) -> String {
    field.strip_prefix('~').map(String::from).unwrap_or_else(|| String::from_utf8_lossy(&bytes(field)).into_owned())
}

/// `none` stands for nothing.
fn given(field: &str) -> Option<&str> {
    if field == "none" { None } else if field == "-" { Some("") } else { Some(field) }
}

fn is_stricter(ours: &Result<(), Refused>, code: &str, rule: &str, what: &dyn std::fmt::Debug) -> bool {
    if rule == "-" || code != "ok" {
        return false;
    }
    assert!(ours.is_err(), "by our rule {rule} this shouldn't pass: {what:?}");
    true
}

fn same_error(ours: &Result<(), Refused>, code: &str, message: &str, rule: &str, what: &dyn std::fmt::Debug) {
    match ours {
        Ok(()) => assert_eq!(code, "ok", "{what:?}"),
        // Which of several faults is named first isn't compared if one is only a fault for us.
        Err(_) if code == "other" || rule != "-" => assert_ne!(code, "ok"),
        Err(refused) => {
            assert_eq!(refused.code, code, "{refused:?} {what:?}");
            assert_eq!(refused.message, text(message), "{what:?}");
        }
    }
}

#[test]
fn makes_tokens() {
    for line in lines("tokens", "write") {
        let curve = if line[1] == "k256" { Curve::K256 } else { Curve::P256 };
        let key = SecretKey::from_bytes(curve, bytes(&line[2]).as_slice().try_into().unwrap()).unwrap();
        let (now, token, rest) = (line[3].parse().unwrap(), &token(&line[4]), &line[5..]);
        let parsed = parse_token(kind(&line[0]), token).unwrap();
        let id: [u8; 16] = bytes(parsed.id()).try_into().unwrap();
        let ours = match kind(&line[0]) {
            TokenKind::Delegation => write_delegation(&key, &Did::parse(&rest[0]).unwrap(), &SpaceRef::parse(&rest[1]).unwrap(), now, &id),
            TokenKind::Credential => write_credential(&key, &SpaceRef::parse(&rest[0]).unwrap(), &rest[1], now, &id),
            TokenKind::Attestation => write_attestation(&key, &text(&rest[0]), &rest[1], given(&rest[2]).map(text).as_deref(), now, &id),
        };
        assert_eq!(&ours, token);
        parsed.check(now, None, None).unwrap();
        parsed.verify(&key.public()).unwrap();
        assert!(parsed.expires() > now);
    }
}

#[test]
fn reads_tokens() {
    let mut rules = std::collections::BTreeMap::new();
    for line in lines("tokens", "parse") {
        let ours = parse_token(kind(&line[0]), &token(&line[1]));
        let is_ok = ours.as_ref().map(|_| ()).map_err(Refused::clone);
        if is_stricter(&is_ok, "ok", &line[2], &line) {
            *rules.entry(line[2].clone()).or_insert(0) += 1;
            continue;
        }
        let it = ours.unwrap();
        let theirs = line[3..].iter().map(|field| given(field).map(text)).collect::<Vec<_>>();
        assert_eq!(theirs[..3], [it.issuer(), it.subject(), it.id()].map(|it| Some(it.to_string())), "{line:?}");
        if kind(&line[0]) == TokenKind::Credential {
            assert_eq!(theirs[3].as_deref(), Some(it.holder()));
        }
        assert_eq!(theirs[4].as_deref(), it.key_name(), "{line:?}");
    }
    println!("only our rules refuse: {rules:?}");
}

#[test]
fn checks_tokens() {
    for line in lines("tokens", "verify") {
        let token = token(&line[1]);
        let now: u64 = line[2].parse().unwrap();
        // The reference looks for the key only after the other checks, and a text that is no key is an error of its own.
        let key = given(&line[3]).and_then(PublicKey::from_did_key);
        let ours = parse_token(kind(&line[0]), &token).and_then(|it| {
            it.check(now, given(&line[4]), given(&line[5]))?;
            if kind(&line[0]) == TokenKind::Attestation && it.key_name().is_some_and(|name| name != "key-1") {
                return Err(Refused { code: "", message: "the client has no such key".into() });
            }
            match key {
                Some(key) => it.verify(&key),
                None => Err(Refused { code: "BadJwtSignature", message: String::new() }),
            }
        });
        if key.is_none() {
            assert!(line[6] == "BadJwtSignature" && ours.is_err_and(|refused| refused.code == line[6]));
        } else if !is_stricter(&ours, &line[6], &line[8], &line) {
            same_error(&ours, &line[6], &line[7], &line[8], &line);
        }
    }
}

// ---- Requests with a space credential

#[test]
fn signs_requests() {
    for line in lines("requests", "sign") {
        let ours = sign_use(&p256(&line[0]), &text(&line[1]), &text(&line[2])).unwrap();
        let names = ["authorization", "atproto-space-audience", "signature-input", "signature"];
        for i in 0..4 {
            assert_eq!((ours[i].0, ours[i].1.as_str()), (names[i], text(&line[1 + i]).as_str()));
        }
    }
    let key = SecretKey::from_bytes(Curve::K256, &[1; 32]).unwrap();
    assert!(sign_use(&key, "a", "b").is_none());
}

#[test]
fn checks_requests() {
    for line in lines("requests", "use") {
        let [authorization, audience, input, signature] =
            [1, 2, 3, 4].map(|i| if line[i] == "none" { None } else { Some(String::from_utf8_lossy(&bytes(&line[i])).into_owned()) });
        let headers = UseHeaders {
            authorization: authorization.as_deref(),
            audience: audience.as_deref(),
            input: input.as_deref(),
            signature: signature.as_deref(),
        };
        let ours = check_use(&headers, given(&line[0]).unwrap());
        same_error(&ours, &line[5], &line[6], "-", &headers.input);
    }
}

#[test]
fn keys_of_holders() {
    for line in lines("requests", "key") {
        assert_eq!(is_p256_key(&text(&line[0])), line[1] == "1", "{line:?}");
    }
}

// ---- Archives

/// An archive cut into pieces: whole, byte by byte, and in some other ways.
fn cuts(archive: &[u8]) -> Vec<Vec<&[u8]>> {
    let mut random = Random(archive.len() as u64);
    let mut all = vec![vec![archive], archive.chunks(1).collect()];
    for most in [3, 40] {
        let (mut pieces, mut rest) = (vec![], archive);
        while !rest.is_empty() {
            let (piece, others) = rest.split_at((random.below(most) + 1).min(rest.len()));
            pieces.push(piece);
            rest = others;
        }
        all.push(pieces);
    }
    all
}

/// Goes through an archive with one of the readers. `see` gets each step but `More`, and says whether it was the last.
macro_rules! go_through {
    ($reader:expr, $Step:ident, $pieces:expr, $see:expr) => {{
        let mut reader = $reader;
        let pieces: Vec<&[u8]> = $pieces.to_vec();
        let mut pieces = pieces.iter();
        loop {
            match reader.next() {
                Ok($Step::More) => match pieces.next() {
                    Some(piece) => reader.push(piece),
                    None => reader.end(),
                },
                Ok(step) => {
                    if $see(step) {
                        assert!(matches!(reader.next(), Ok($Step::End { .. })));
                        break Ok(());
                    }
                }
                Err(refused) => {
                    // It stays with that.
                    reader.push(b"more");
                    reader.end();
                    assert!(matches!(reader.next(), Err(again) if again == refused));
                    break Err(refused);
                }
            }
        }
    }};
}

fn star_limits(field: &str) -> StarLimits {
    if field == "none" {
        return StarLimits { meta: usize::MAX, key: usize::MAX, value: usize::MAX };
    }
    let numbers: Vec<usize> = field.split(',').map(|it| it.parse().unwrap()).collect();
    StarLimits { meta: numbers[0], key: numbers[1], value: numbers[2] }
}

#[test]
fn writes_stars() {
    for line in lines("archives", "write") {
        let mut out = b"in front".to_vec();
        write_star(&bytes(&line[1]), &mut out);
        for pair in line[2..].chunks(2) {
            write_pair(&bytes(&pair[0]), &bytes(&pair[1]), &mut out);
        }
        write_star_end(&mut out);
        assert_eq!(hex(&out[8..]), line[0]);
        // And they are read again.
        let (mut metas, mut pairs) = (vec![], vec![]);
        let archive = bytes(&line[0]);
        go_through!(StarReader::new(star_limits("none")), StarStep, [&archive[..]], |step| match step {
            StarStep::Meta(meta) => {
                let mut again = vec![];
                cbor::encode(&meta, &mut again);
                metas.push(hex(&again));
                false
            }
            StarStep::Pair { key, value } => {
                pairs.extend([hex(&key), hex(&value)]);
                false
            }
            _ => true,
        })
        .unwrap();
        assert!(metas == line[1..2] && pairs == line[2..], "{line:?}");
    }
}

#[test]
fn reads_stars() {
    for line in lines("archives", "star") {
        let archive = bytes(&line[1]);
        for pieces in cuts(&archive) {
            let mut pairs = 0;
            let ours = go_through!(StarReader::new(star_limits(&line[0])), StarStep, pieces, |step| match step {
                StarStep::Pair { .. } => {
                    pairs += 1;
                    false
                }
                step => matches!(step, StarStep::End),
            });
            match ours {
                Ok(()) => assert_eq!(line[3], "ok", "{line:?}"),
                Err(refused) => {
                    assert_eq!(refused.code, "InvalidStar");
                    same_words(&refused.message, &text(&line[3]), "none");
                }
            }
            assert_eq!(pairs.to_string(), line[2], "{line:?}");
        }
    }
}

#[test]
fn writes_repos() {
    for line in lines("archives", "write-repo") {
        let mut out = Vec::new();
        let mut writer = RepoWriter::new(&commit(&line[1..5]), &mut out);
        for record in line[5..].chunks(2) {
            assert!(writer.record(&bytes(&record[0]), &bytes(&record[1]), &mut out));
            let size = out.len();
            assert!(!writer.record(&bytes(&record[0]), b"again", &mut out) && !writer.record(b"!", b"too late", &mut out) && size == out.len());
        }
        writer.finish(&mut out);
        assert_eq!(hex(&out), line[0]);
    }
}

fn sum(text: &str) -> String {
    hex(&hash::sha256(text.as_bytes()))
}

#[test]
fn reads_repos() {
    let mut stricter = 0;
    for line in lines("archives", "repo") {
        for pieces in cuts(&bytes(&line[0])) {
            let (mut commits, mut records, mut seen, mut last) = (0, 0, String::new(), None);
            let mut own = SetHash::empty();
            let ours = go_through!(RepoReader::new(), RepoStep, pieces, |step| match step {
                RepoStep::Commit(commit) => {
                    commits += 1;
                    last = Some(commit.data);
                    false
                }
                RepoStep::Record { path, cid, record } => {
                    assert!(cid == Cid::of(cbor::Codec::DagCbor, &record) && commits == 1);
                    own.change(&path, None, Some(&cid));
                    seen += &format!("{} {}\n", String::from_utf8(path).unwrap(), cid.to_text());
                    records += 1;
                    false
                }
                RepoStep::End(set) => {
                    assert!(set == own && Some(set.digest()) == last);
                    true
                }
                RepoStep::More => unreachable!(),
            });
            let Err(refused) = ours else {
                assert!(line[3] == "ok" && line[4] == "-", "{line:?}");
                assert_eq!((records.to_string(), sum(&seen)), (line[1].clone(), line[2].clone()));
                continue;
            };
            if line[4] != "-" {
                // One of the records isn't canonical, and we may stop at that one.
                stricter += usize::from(line[3] == "ok");
                continue;
            }
            // A digest that isn't 32 bytes is no digest, and we don't read on.
            if commits == 1 || line[1] == "0" {
                assert_eq!((records.to_string(), sum(&seen)), (line[1].clone(), line[2].clone()), "{refused:?} {line:?}");
            }
            same_words(&refused.message, &text(&line[3]), "invalid repo metadata: ");
        }
    }
    println!("only we refuse {} for their CBOR", stricter / 4);
}

/// What exactly is wrong with a field, the reference's schemas say in their own words.
fn same_words(ours: &str, theirs: &str, start: &str) {
    if let (Some((_, ours)), Some((size, limit))) = (ours.split_once(" exceeds"), theirs.split_once(" exceeds")) {
        // From 2^53 on JavaScript doesn't know the number exactly.
        assert!(ours == limit && size.len() >= 8);
        return;
    }
    let is_metadata = |it: &str| ["invalid metadata", "metadata is not canonical DRISL", "metadata must be a map with a $type"].contains(&it);
    if is_metadata(theirs) {
        // Our decoder takes nothing else, so it can't always say which of these it is.
        assert!(is_metadata(ours));
    } else if theirs.starts_with(start) {
        assert!(ours.starts_with(start), "{ours} | {theirs}");
    } else {
        assert_eq!(ours, theirs);
    }
}

fn value(field: &str) -> cbor::Value {
    cbor::decode(&bytes(field), &cbor::Limits::RECORD).unwrap_or(cbor::Value::Null)
}

#[test]
fn writes_spaces() {
    for line in lines("archives", "write-meta") {
        let mut out = Vec::new();
        let mut writer = MetaWriter::new(&SpaceRef::parse(&line[1]).unwrap(), &value(&line[2]), &mut out);
        let (state, writers) = line[4..].split_at(2 * line[3].parse::<usize>().unwrap());
        for pair in state.chunks(2) {
            assert!(writer.state(&text(&pair[0]), &value(&pair[1]), &mut out));
        }
        for it in writers.chunks(4) {
            let it = SpaceWriter { did: Did::parse(&it[0]).unwrap(), rev: Tid::parse(&it[1]).unwrap(), data: bytes(&it[2]), space_rev: Tid::parse(&it[3]).unwrap() };
            assert!(writer.writer(&it, &mut out));
            let size = out.len();
            assert!(!writer.writer(&it, &mut out) && !writer.state("zzz", &value("a0"), &mut out) && out.len() == size);
        }
        assert!(!writer.state("policy", &value("a0"), &mut out) && !writer.state("writer/did:web:zzz.test", &value("a0"), &mut out));
        writer.finish(&mut out);
        assert_eq!(hex(&out), line[0]);
    }
}

#[test]
fn reads_spaces() {
    let written = |value: &cbor::Value| {
        let mut out = Vec::new();
        cbor::encode(value, &mut out);
        hex(&out)
    };
    for line in lines("archives", "meta") {
        for pieces in cuts(&bytes(&line[0])) {
            let mut seen = String::new();
            let ours = go_through!(MetaReader::new(), MetaStep, pieces, |step| {
                match step {
                    MetaStep::Space(space) => seen += &format!("space {}\n", space.as_str()),
                    MetaStep::Policy(policy) => seen += &format!("policy {}\n", written(&policy)),
                    MetaStep::State { key, value } => seen += &format!("state {key} {}\n", written(&value)),
                    MetaStep::Writer(it) => {
                        seen += &format!("writer {} {} {} {}\n", it.did.as_str(), it.rev.to_text(), hex(&it.data), it.space_rev.to_text())
                    }
                    MetaStep::End => seen += "end",
                    MetaStep::More => unreachable!(),
                }
                seen.ends_with("\nend")
            });
            let Err(refused) = ours else {
                assert!(line[2] == "ok" && line[3] == "-", "{line:?}");
                assert_eq!(sum(seen.strip_suffix("end").unwrap()), line[1]);
                continue;
            };
            if line[3] != "-" {
                continue;
            }
            assert_ne!(line[2], "ok", "{refused:?} {line:?}");
            let theirs = text(&line[2]);
            if refused.message == "missing policy" {
                // We say so at the first key, and the reference at the end, or when it finds something else before that.
                assert!(!seen.contains("policy") && !seen.contains("state"));
                continue;
            }
            same_words(&refused.message, &theirs, if theirs.starts_with("invalid writer: ") { "invalid writer: " } else { "invalid space meta archive metadata: " });
        }
    }
}
