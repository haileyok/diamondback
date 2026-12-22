//! Rough times on one processor, as the fastest of many short batches, since other programs may run beside it. `check.sh bench` compiles it with rustc, and
//! with Rattle's compiler if it is there. bench.mjs does the same with the reference's library.

use cbor::{Cid, Codec};
use curve::{Curve, SecretKey};
use space::*;
use std::hint::black_box;
use std::time::Instant;
use syntax::{Did, Tid};

fn time<T>(name: &str, unit: &str, scale: f64, rounds: u32, batch: u32, mut run: impl FnMut() -> T) {
    let mut best = f64::MAX;
    for _ in 0..rounds {
        let start = Instant::now();
        for _ in 0..batch {
            black_box(run());
        }
        best = best.min(start.elapsed().as_nanos() as f64 / f64::from(batch));
    }
    println!("{:62} {:9.2} {}", name, best / scale, unit);
}

fn main() {
    let path = b"app.bsky.group.message/3jui7kd54zh2y";
    let cids: Vec<Cid> = (0..1000u32).map(|i| Cid::of(Codec::DagCbor, &i.to_le_bytes())).collect();
    let mut set = SetHash::empty();
    time("1,000 set-hash updates, each an addition", "ms", 1e6, 50, 1, || {
        for cid in &cids {
            set.change(black_box(path), None, Some(cid));
        }
    });
    time("the digest of a set hash", "us", 1e3, 200, 20, || black_box(&set).digest());

    let account = SecretKey::from_bytes(Curve::P256, &[1; 32]).unwrap();
    let authority = SecretKey::from_bytes(Curve::K256, &[2; 32]).unwrap();
    let holder = SecretKey::from_bytes(Curve::P256, &[3; 32]).unwrap();
    let space = SpaceRef::parse("at:space/did:plc:44ybard66vv44zksje25o7dz/app.bsky.group/default").unwrap();
    let repo = Did::parse("did:plc:ewvi7nxzyoun6zhxrhs64oiz").unwrap();
    let commit = Commit { repo: repo.clone(), space: space.clone(), rev: Tid::parse("3jui7kd54zh2y").unwrap(), data: [7; 32] };

    let (share, _) = encapsulate(&account.public().to_did_key(), &holder).unwrap();
    let asked = write_mac_request(Profile::Commit, &share);
    let request = parse_mac_request(Some(&asked), Profile::Commit).unwrap().unwrap();
    let secret = decapsulate(&account, &share).unwrap();
    time("an answer's MAC, once its secret is known", "us", 1e3, 200, 50, || commit_headers(black_box(&commit), &request, &secret));
    time("one MAC: the request read, the secret found, three headers", "us", 1e3, 200, 5, || {
        let request = parse_mac_request(Some(black_box(&asked)), Profile::Commit).unwrap().unwrap();
        let secret = decapsulate(&account, request.share()).unwrap();
        commit_headers(&commit, &request, &secret)
    });

    let now = 1797900005000;
    let key = holder.public().to_did_key();
    let credential = write_credential(&authority, &space, &key, now, &[7; 16]);
    let authorization = format!("Atproto-Space-Credential {}", credential);
    let [_, _, input, signature] = sign_use(&holder, &authorization, repo.as_str()).unwrap();
    let headers = UseHeaders { authorization: Some(&authorization), audience: Some(repo.as_str()), input: Some(&input.1), signature: Some(&signature.1) };
    let public = authority.public();
    time("one credential's check: its token and the request's signature", "us", 1e3, 200, 5, || {
        let token = parse_token(TokenKind::Credential, black_box(&credential)).unwrap();
        token.check(now, None, Some(space.as_str())).unwrap();
        token.verify(&public).unwrap();
        check_use(&headers, token.holder()).unwrap()
    });
    time("a credential made", "us", 1e3, 200, 5, || write_credential(&authority, &space, &key, now, &[7; 16]));

    let mut record = Vec::new();
    cbor::write_map(3, &mut record);
    cbor::write_text("text", &mut record);
    cbor::write_text(&"x".repeat(150), &mut record);
    cbor::write_text("$type", &mut record);
    cbor::write_text("app.bsky.group.message", &mut record);
    cbor::write_text("createdAt", &mut record);
    cbor::write_text("2026-12-22T00:00:00.000Z", &mut record);
    let paths: Vec<Vec<u8>> = (0..10_000u64)
        .map(|i| format!("app.bsky.group.message/{}", Tid::from_parts(1_700_000_000_000_000 + i, 0).unwrap().to_text()).into_bytes())
        .collect();
    let mut set = SetHash::empty();
    let cid = Cid::of(Codec::DagCbor, &record);
    for path in &paths {
        set.change(path, None, Some(&cid));
    }
    let commit = Commit { data: set.digest(), ..commit };
    let write = || {
        let mut out = Vec::new();
        let mut writer = RepoWriter::new(&commit, &mut out);
        for path in &paths {
            assert!(writer.record(path, &record, &mut out));
        }
        writer.finish(&mut out);
        out
    };
    let archive = write();
    time("an archive of 10,000 records written", "ms", 1e6, 20, 1, write);
    time("and read, in pieces of 64 KiB", "ms", 1e6, 20, 1, || {
        let (mut reader, mut pieces, mut count) = (RepoReader::new(), archive.chunks(65536), 0);
        loop {
            match reader.next().unwrap() {
                RepoStep::More => match pieces.next() {
                    Some(piece) => reader.push(piece),
                    None => reader.end(),
                },
                RepoStep::End(_) => break assert!(count == 10_000),
                RepoStep::Commit(_) => {}
                RepoStep::Record { .. } => count += 1,
            }
        }
    });
}
