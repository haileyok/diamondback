//! A repository whose file comes in several requests (draft-ietf-httpbis-resumable-upload-16): what each of them says, what stays when one breaks off, and what nobody else gets at.

use super::large::{nothing_is_left, session};
use super::*;
use http::{Head as Asked, Headers, Incoming, Method};
use server::{Job, Pieces, Sent, Step};
use std::sync::OnceLock;

pub const PIECE: &str = "application/partial-upload";
const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;

/// A request with a body that is still to come. `method`: POST goes to importRepo, and the others to an upload.
pub fn job(token: &str, method: Method, path: &str, headers: &[(&str, &str)], body: Incoming) -> Job {
    job_by(&format!("Bearer {token}"), method, path, headers, body)
}

fn job_by(authorization: &str, method: Method, path: &str, headers: &[(&str, &str)], body: Incoming) -> Job {
    let route = if method == Method::Post { server::route_for(IMPORT) } else { server::piece_for(method).unwrap() };
    let mut all = Headers::new();
    for (name, value) in [("Authorization", authorization)].iter().chain(headers) {
        assert!(all.add(name, value));
    }
    let client = crate::world::client("192.0.2.1");
    let head = Asked { method, target: path.into(), path: path.into(), query: Vec::new(), headers: all, peer: "127.0.0.1:1234".parse().unwrap(), client: Some(client), upgrades: false, note: OnceLock::new() };
    Job::new(server::Asked { route, head, body: Sent::Coming(body), client })
}

/// An upload as its client sees it.
struct Upload<'a> {
    token: &'a str,
    place: String,
}

fn first(world: &World, token: &str, length: Option<usize>, piece: &[u8]) -> Reply {
    let path = format!("/xrpc/{IMPORT}");
    let size = piece.len().to_string();
    let whole = length.map(|length| length.to_string());
    let mut headers = vec![("Content-Type", CAR), ("Content-Length", size.as_str()), ("Upload-Complete", "?0"), ("Upload-Draft-Interop-Version", "11")];
    headers.extend(whole.as_deref().map(|whole| ("Upload-Length", whole)));
    world.finish(&mut job(token, Method::Post, &path, &headers, Incoming::standin(piece, true)), Reads::Cached)
}

impl<'a> Upload<'a> {
    fn begin(world: &World, token: &'a str, length: Option<usize>, piece: &[u8]) -> Upload<'a> {
        let reply = first(world, token, length, piece);
        assert_eq!((reply.status, reply.headers.get("upload-complete"), reply.body.len()), (201, Some("?0"), 0), "{}", reply.text());
        assert_eq!(reply.headers.get("upload-offset"), Some(piece.len().to_string().as_str()));
        assert_eq!(reply.headers.get("upload-length"), length.map(|length| length.to_string()).as_deref());
        Upload { token, place: reply.headers.get("location").unwrap().to_string() }
    }

    fn id(&self) -> &str {
        self.place.strip_prefix("/imports/").unwrap()
    }

    fn ask(&self, world: &World, method: Method, headers: &[(&str, &str)], body: Incoming) -> Reply {
        world.finish(&mut job(self.token, method, &self.place, headers, body), Reads::Cached)
    }

    /// How much is here, and whether that is all.
    fn look(&self, world: &World) -> (usize, bool) {
        let reply = self.ask(world, Method::Head, &[], Incoming::standin(b"", true));
        assert_eq!((reply.status, reply.headers.get("cache-control")), (204, Some("private, no-store")), "{}", reply.text());
        assert!(reply.headers.get("upload-limit").unwrap().starts_with(&format!("max-size={}, max-append-size=90000000, max-age=", world.server.config.account_data)));
        (reply.headers.get("upload-offset").unwrap().parse().unwrap(), reply.headers.get("upload-complete") == Some("?1"))
    }

    fn piece(&self, world: &World, from: usize, is_last: bool, piece: &[u8]) -> Reply {
        self.piece_with(world, from, is_last, piece.len(), Incoming::standin(piece, true))
    }

    fn piece_with(&self, world: &World, from: usize, is_last: bool, length: usize, body: Incoming) -> Reply {
        world.finish(&mut self.piece_job(from, is_last, length, body), Reads::Cached)
    }

    fn piece_job(&self, from: usize, is_last: bool, length: usize, body: Incoming) -> Job {
        let (from, length) = (from.to_string(), length.to_string());
        let headers = [("Content-Type", PIECE), ("Content-Length", length.as_str()), ("Upload-Offset", from.as_str()), ("Upload-Complete", if is_last { "?1" } else { "?0" })];
        job(self.token, Method::Patch, &self.place, &headers, body)
    }
}

fn is(reply: &Reply, status: u16, complete: &str) {
    assert_eq!((reply.status, reply.headers.get("upload-complete")), (status, Some(complete)), "{}", reply.text());
}

fn files(world: &World, account: u32) -> usize {
    let folder = world.server.config.blobs.join(account.to_string());
    std::fs::read_dir(folder).map_or(0, |files| files.filter(|file| file.as_ref().unwrap().file_name().to_string_lossy().starts_with("upload-")).count())
}

pub fn row_of(world: &World, account: u32) -> Option<Pieces> {
    row(world, account, b"i/u").map(|row| Pieces::read(&row).unwrap())
}

pub fn note_key(ends: u64, account: u32) -> Vec<u8> {
    format!("c/u/{ends:016x}/{account:08x}").into_bytes()
}

/// Records of which each takes about 1.7 MB
fn large(count: usize) -> Records {
    (0..count).map(|i| (format!("{NOTE}/{i:03}"), note(&format!("{i:03}{}", "x".repeat(1_700_000))))).collect()
}

/// A file that no batch has room for, and one that is small, with the process ending after each piece.
#[test]
fn a_file_in_pieces() {
    for (records, size) in [(large(24), 15_000_000), (notes(0..300), 20_000)] {
        for restarts in [false, true] {
            let mut world = World::new();
            let alice = Mover::new(&world, "alice");
            let theirs = Elsewhere::with(&alice.did, &records);
            let file = theirs.file();
            let pieces: Vec<&[u8]> = file.chunks(size).collect();
            assert!(pieces.len() >= 3);
            let events = world.events().len();
            let upload = Upload::begin(&world, &alice.token, Some(file.len()), pieces[0]);
            let mut offset = size;
            for (i, piece) in pieces.iter().enumerate().skip(1) {
                if restarts {
                    world.restart(|_| ());
                }
                assert_eq!(upload.look(&world), (offset, false));
                assert_eq!((alice.get(&world, STATUS, "").ok().at("indexedRecords"), files(&world, alice.number)), ("0".into(), 1));
                let is_last = i == pieces.len() - 1;
                let reply = upload.piece(&world, offset, is_last, piece);
                offset += piece.len();
                if is_last {
                    is(&reply, 200, "?1");
                    assert!(reply.body.is_empty());
                } else {
                    is(&reply, 204, "?0");
                    assert_eq!(reply.headers.get("upload-offset"), Some(offset.to_string().as_str()));
                }
            }
            assert!(alice.records(&world) == records && alice.head(&world).data == theirs.head.unwrap().data);
            alice.signed(&world);
            assert_eq!((world.events().len(), files(&world, alice.number)), (events, 0));
            // Whoever didn't hear the answer asks again, and nothing happens.
            let state = alice.state(&world);
            assert_eq!(upload.look(&world), (file.len(), true));
            is(&upload.piece(&world, file.len(), true, b""), 200, "?1");
            for (from, is_last, piece) in [(file.len(), true, b"x" as &[u8]), (file.len(), false, b""), (0, true, b"")] {
                let reply = upload.piece(&world, from, is_last, piece);
                is(&reply, 409, "?0");
            }
            assert!(alice.state(&world) == state);
            nothing_is_left(&world);
        }
    }
}

/// Whoever says that the first request has all of it, or says it in a way that nobody knows, sends it as ever.
#[test]
fn a_file_that_comes_at_once() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    for (number, value) in ["?1", "true", "?2", ""].into_iter().enumerate() {
        let records = notes(0..10 + number);
        let ask = Ask::upload(IMPORT, CAR, &Elsewhere::with(&alice.did, &records).file()).bearer(&alice.token).header("Upload-Complete", value);
        let reply = world.ask(&ask);
        assert!(reply.headers.get("location").is_none() && reply.headers.get("upload-complete").is_none());
        done(reply);
        assert!(alice.records(&world) == records && row_of(&world, alice.number).is_none());
    }
}

/// By this a client knows that it may send its file in pieces before it has sent anything. And a place of an upload takes nothing but what is about it.
#[test]
fn what_a_client_can_know_before() {
    use crate::requests::{Sent, Site};
    let world = World::new();
    let place = format!("/imports/{}", "a".repeat(26));
    let most = format!("max-size={}, max-append-size=90000000", world.server.config.account_data);
    let site = Site::of(world);
    let ask = |method: Method, path: &str| site.answer(&Sent::new(method, path).header("Access-Control-Request-Headers", "upload-offset"));
    for path in [format!("/xrpc/{IMPORT}"), place.clone()] {
        let reply = ask(Method::Options, &path);
        assert_eq!((reply.status, reply.headers.get("upload-limit"), reply.headers.get("access-control-allow-headers")), (204, Some(most.as_str()), Some("upload-offset")), "{path}");
        assert!(reply.headers.get("access-control-allow-methods").unwrap().contains("PATCH") && reply.headers.get("access-control-expose-headers").unwrap().contains("Upload-Limit"));
    }
    assert!(ask(Method::Options, "/xrpc/com.atproto.repo.uploadBlob").headers.get("upload-limit").is_none());
    let reply = ask(Method::Put, &place);
    assert_eq!((reply.status, reply.headers.get("allow")), (405, Some("OPTIONS, GET, HEAD, PATCH, DELETE")), "{}", reply.text());
    for path in ["/imports/", "/imports/x", "/imports/AAAAAAAAAAAAAAAAAAAAAAAAAA"] {
        assert_eq!(ask(Method::Get, path).status, 404, "{path}");
    }
}

/// The line breaks off in the middle of a piece. What came stays, and nothing is sent twice.
#[test]
fn a_piece_that_breaks_off() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let records = large(22);
    let file = Elsewhere::with(&alice.did, &records).file();
    let upload = Upload::begin(&world, &alice.token, None, b"");
    let before = row_of(&world, alice.number).unwrap();
    assert_eq!(before.ends - before.began, 6 * HOUR);
    assert_eq!(rows(&world, 0, "c/u/").len(), 1);
    // A disk that is full takes nothing of a piece, and the next one may find room again.
    store::standin_free(1);
    let reply = upload.piece(&world, 0, false, &file[..3_000_000]);
    is(&reply, 503, "?0");
    assert!(reply.at("message").starts_with("This server's disk has no room"), "{}", reply.text());
    store::standin_free(10_000_000_000);
    assert_eq!(upload.look(&world), (0, false));
    let mut offset = 0;
    for came in [3_000_000, 0, 1, 20_000_000] {
        let piece = &file[offset..offset + came];
        let reply = upload.piece_with(&world, offset, false, came + 1000, Incoming::standin(piece, false));
        is(&reply, 400, "?0");
        offset += came;
        assert_eq!(upload.look(&world), (offset, false));
    }
    // The last one breaks off too, and the file isn't whole by that.
    let reply = upload.piece_with(&world, offset, true, file.len() - offset, Incoming::standin(&file[offset..file.len() - 10], false));
    is(&reply, 400, "?0");
    assert_eq!(upload.look(&world), (file.len() - 10, false));
    is(&upload.piece(&world, file.len() - 10, true, &file[file.len() - 10..]), 200, "?1");
    assert!(alice.records(&world) == records);
    // One whose first piece breaks off has no place that its client could know, so nothing of it stays.
    let path = format!("/xrpc/{IMPORT}");
    let headers = [("Content-Type", CAR), ("Content-Length", "5000"), ("Upload-Complete", "?0")];
    let reply = world.finish(&mut job(&alice.token, Method::Post, &path, &headers, Incoming::standin(&file[..4000], false)), Reads::Cached);
    is(&reply, 400, "?0");
    assert_eq!(files(&world, alice.number), 0);
    nothing_is_left(&world);
}

/// What a request has to say, and what it hears if it doesn't.
#[test]
fn pieces_that_do_not_fit() {
    let world = World::with(|config| config.account_data = 50_000_000);
    let alice = Mover::new(&world, "alice");
    let file = Elsewhere::with(&alice.did, &notes(0..100)).file();
    let half = file.len() / 2;
    let upload = Upload::begin(&world, &alice.token, Some(file.len()), &file[..half]);
    let reply = upload.piece(&world, half + 1, true, &file[half..]);
    is(&reply, 409, "?0");
    assert_eq!((reply.headers.get("upload-offset"), reply.headers.get("content-type")), (Some(half.to_string().as_str()), Some("application/problem+json")));
    assert_eq!((reply.at("type").as_str(), reply.at("expected-offset"), reply.at("provided-offset")), ("https://iana.org/assignments/http-problem-types#mismatching-upload-offset", half.to_string(), (half + 1).to_string()));
    let from = half.to_string();
    let all = [("Content-Type", PIECE), ("Content-Length", "3"), ("Upload-Offset", from.as_str()), ("Upload-Complete", "?0")];
    let but = |name: &str, value: Option<&'static str>| -> Vec<(&str, &str)> { all.iter().filter_map(|header| if header.0 == name { value.map(|value| (header.0, value)) } else { Some(*header) }).collect() };
    for (name, value, status) in [
        ("Upload-Offset", None, 400),
        ("Upload-Offset", Some("-1"), 400),
        ("Upload-Offset", Some("1.5"), 400),
        ("Upload-Offset", Some("+1"), 400),
        ("Upload-Offset", Some("0000000000000001"), 400),
        ("Upload-Complete", None, 400),
        ("Upload-Complete", Some("true"), 400),
        ("Upload-Complete", Some("?2"), 400),
        ("Content-Type", Some(CAR), 400),
        ("Content-Type", None, 400),
    ] {
        let reply = upload.ask(&world, Method::Patch, &but(name, value), Incoming::standin(b"abc", true));
        is(&reply, status, "?0");
    }
    for more in [("Content-Encoding", "gzip"), ("Content-Encoding", "identity")] {
        let headers = all.iter().copied().chain([more]).collect::<Vec<_>>();
        is(&upload.ask(&world, Method::Patch, &headers, Incoming::standin(b"abc", true)), 415, "?0");
    }
    for length in ["7", "99999999"] {
        let headers = all.iter().copied().chain([("Upload-Length", length)]).collect::<Vec<_>>();
        is(&upload.ask(&world, Method::Patch, &headers, Incoming::standin(b"abc", true)), 400, "?0");
    }
    // Parameters mean nothing.
    let last = (file.len() - half).to_string();
    let headers = [("Content-Type", PIECE), ("Content-Length", last.as_str()), ("Upload-Offset", &format!("{half};a=b")), ("Upload-Complete", "?1;x")];
    assert_eq!(upload.look(&world), (half, false));
    is(&upload.ask(&world, Method::Patch, &headers, Incoming::standin(&file[half..], true)), 200, "?1");

    // One that says it is at its end and isn't may go on. One that goes beyond it ends.
    let upload = Upload::begin(&world, &alice.token, Some(file.len()), &file[..half]);
    is(&upload.piece(&world, half, true, &file[half..file.len() - 1]), 400, "?0");
    assert_eq!(upload.look(&world), (file.len() - 1, false));
    is(&upload.piece(&world, file.len() - 1, false, b"ab"), 400, "?0");
    assert!(row_of(&world, alice.number).is_none() && files(&world, alice.number) == 0 && rows(&world, 0, "c/u/").is_empty());
    upload.ask(&world, Method::Head, &[], Incoming::standin(b"", true)).is(404, "UploadNotFound", "There is no such upload. It may have ended, or the account got a new password");

    // No more than a file may have, said or not.
    let most = "This repository is too large to be imported here: its file may have 50 MB at the most";
    let reply = first(&world, &alice.token, Some(50_000_001), b"");
    is(&reply, 413, "?0");
    assert_eq!(reply.at("message"), most);
    is(&first(&world, &alice.token, Some(10), &[0; 11]), 400, "?0");
    let zeros = vec![0; 30_000_000];
    let upload = Upload::begin(&world, &alice.token, None, &zeros);
    let reply = upload.piece(&world, zeros.len(), false, &zeros);
    is(&reply, 413, "?0");
    assert!(row_of(&world, alice.number).is_none() && files(&world, alice.number) == 0);
    nothing_is_left(&world);
}

/// The place of an upload is worth nothing to anybody else, nor with an older password.
#[test]
fn whose_upload_it_is() {
    let world = World::new();
    let (alice, bob) = (Mover::new(&world, "alice"), Mover::new(&world, "bob"));
    let file = Elsewhere::with(&alice.did, &notes(0..10)).file();
    let upload = Upload::begin(&world, &alice.token, Some(file.len()), &file[..100]);
    let nobodys = |token: &str, place: &str| {
        for method in [Method::Head, Method::Patch, Method::Delete] {
            let other = Upload { token, place: place.into() };
            let reply = if method == Method::Patch { other.piece(&world, 100, true, &file[100..]) } else { other.ask(&world, method, &[], Incoming::standin(b"", true)) };
            is(&reply, 404, "?0");
        }
    };
    nobodys(&bob.token, &upload.place);
    nobodys(&alice.token, &format!("/imports/{}", "a".repeat(26)));
    let stranger = Upload { token: "x.y.z", place: upload.place.clone() };
    assert_eq!(stranger.ask(&world, Method::Head, &[], Incoming::standin(b"", true)).status, 400);
    assert_eq!(upload.look(&world), (100, false));
    // A second one ends the first.
    let next = Upload::begin(&world, &alice.token, None, &file[..50]);
    assert!(next.id() != upload.id() && files(&world, alice.number) == 1);
    nobodys(&alice.token, &upload.place);
    assert_eq!((next.look(&world), rows(&world, 0, "c/u/").len()), ((50, false), 1));
    let reply = next.ask(&world, Method::Delete, &[], Incoming::standin(b"", true));
    is(&reply, 204, "?0");
    assert!(row_of(&world, alice.number).is_none() && files(&world, alice.number) == 0 && rows(&world, 0, "c/u/").is_empty());
    // Whoever has an older password has lost it, and so has a session with the next one.
    let last = Upload::begin(&world, &alice.token, None, &file[..50]);
    crate::accounts::steps::change(&world, &alice.did, |account| account.epoch += 1);
    let session = session(&world, &alice.did, 3600);
    nobodys(&session, &last.place);
    let reply = last.ask(&world, Method::Head, &[], Incoming::standin(b"", true));
    assert_eq!((reply.status, reply.at("error").as_str()), (400, "ExpiredToken"));
    // It goes with its time, as does one that is over.
    let bobs = Elsewhere::with(&bob.did, &notes(0..10)).file();
    let over = Upload::begin(&world, &bob.token, None, &bobs);
    is(&over.piece(&world, bobs.len(), true, b""), 200, "?1");
    // Before anybody has swept it up, too.
    let its = row_of(&world, bob.number).unwrap();
    let ends = |ends: u64| put(&world, bob.number, vec![(b"i/u".to_vec(), Some(Pieces { ends, ..its.clone() }.write()))]);
    ends(now_ms());
    nobodys(&bob.token, &over.place);
    ends(its.ends);
    // What came of one is known for a day, and one that isn't at its end waits for six hours.
    server::sweep_uploads(&world.server, now_ms() + 6 * HOUR - 60_000, &|_| ());
    assert_eq!((files(&world, alice.number), row_of(&world, bob.number).is_some()), (1, true));
    // The clock may be wrong at a start, so nothing goes before the server has seen six hours go by.
    let alices = row_of(&world, alice.number).unwrap();
    put(&world, 0, vec![(note_key(alices.ends, alice.number), None), (note_key(now_ms(), alice.number), Some(Vec::new()))]);
    put(&world, alice.number, vec![(b"i/u".to_vec(), Some(Pieces { ends: now_ms(), ..alices.clone() }.write()))]);
    server::sweep_uploads(&world.server, now_ms() + HOUR, &|_| ());
    assert_eq!((files(&world, alice.number), row_of(&world, bob.number).is_some()), (1, true));
    server::sweep_uploads(&world.server, now_ms() + 6 * HOUR, &|_| ());
    assert_eq!((files(&world, alice.number), row_of(&world, bob.number).is_some()), (0, true));
    server::sweep_uploads(&world.server, now_ms() + DAY, &|_| ());
    assert!(files(&world, alice.number) == 0 && [alice.number, bob.number].iter().all(|number| row_of(&world, *number).is_none()) && rows(&world, 0, "c/u/").is_empty());
    nothing_is_left(&world);
}

/// An app that may import can do it in pieces as well, with a proof of its own for each request, which is good for that place and that method alone. One that may not hears it at the first.
#[test]
fn an_app_that_sends_pieces() {
    use crate::oauth::{methods, pushes};
    let world = World::with(|config| config.has_oauth = true);
    let alice = Mover::new(&world, "alice");
    let password = crate::accounts::steps::quick_hash("alice-pass", &[7; 16]).into_bytes();
    put(&world, alice.number, vec![(b"p/".to_vec(), Some(password))]);
    let records = notes(0..50);
    let file = Elsewhere::with(&alice.did, &records).file();
    let first = format!("/xrpc/{IMPORT}");
    let send = |token: &str, method: Method, path: &str, proved: (&str, &str), headers: &[(&str, &str)], body: &[u8]| {
        let proof = methods::proof(&methods::app_key(), proved.0, &format!("https://pds.test{}", proved.1), &pushes::nonce(&world), token);
        let length = body.len().to_string();
        let headers: Vec<(&str, &str)> = headers.iter().copied().chain([("DPoP", proof.as_str()), ("Content-Length", length.as_str())]).collect();
        world.finish(&mut job_by(&format!("DPoP {token}"), method, path, &headers, Incoming::standin(body, true)), Reads::Cached)
    };
    let begin = |token: &str| send(token, Method::Post, &first, ("POST", &first), &[("Content-Type", CAR), ("Upload-Complete", "?0")], b"");
    let refused = begin(&methods::allowed_by(&world, "alice", "atproto account:repo"));
    assert_eq!((refused.status, refused.at("error").as_str()), (403, "ScopeMissingError"), "{}", refused.text());
    let token = methods::allowed_by(&world, "alice", "atproto account:repo?action=manage");
    let begun = begin(&token);
    is(&begun, 201, "?0");
    let place = begun.headers.get("location").unwrap().to_string();
    let last = [("Content-Type", PIECE), ("Upload-Offset", "0"), ("Upload-Complete", "?1")];
    for proved in [("POST", place.as_str()), ("PATCH", first.as_str()), ("PATCH", "/imports/")] {
        assert_eq!(send(&token, Method::Patch, &place, proved, &last, &file).status, 401, "{proved:?}");
    }
    let looked = send(&token, Method::Head, &place, ("HEAD", &place), &[], b"");
    assert_eq!((looked.status, looked.headers.get("upload-offset")), (204, Some("0")), "{}", looked.text());
    is(&send(&token, Method::Patch, &place, ("PATCH", &place), &last, &file), 200, "?1");
    assert!(alice.records(&world) == records);
    let next = begin(&token).headers.get("location").unwrap().to_string();
    assert_eq!(send(&token, Method::Delete, &next, ("POST", &next), &[], b"").status, 401);
    is(&send(&token, Method::Delete, &next, ("DELETE", &next), &[], b""), 204, "?0");
    nothing_is_left(&world);
}

/// The client has given a request up that is still under way here. The next one ends it, and hears how much of it came.
#[test]
fn a_request_that_is_given_up() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let records = notes(0..200);
    let file = Elsewhere::with(&alice.did, &records).file();
    let upload = Upload::begin(&world, &alice.token, Some(file.len()), &file[..1000]);
    let half = file.len() / 2;
    let stuck = |from: usize, to: usize| {
        let mut job = upload.piece_job(from, false, to - from + 1000, Incoming::standin_stalls(&file[from..to]));
        let mut reads = Reads::Cached;
        loop {
            match job.run(&world.server, reads) {
                Step::Cold => reads = Reads::Wait,
                Step::Append => return job,
                _ => panic!("something else"),
            }
        }
    };
    let goes_on = |mut job: Job, then: &dyn Fn() -> Reply| {
        std::thread::scope(|scope| {
            let world = &world;
            let first = scope.spawn(move || {
                assert!(job.append(&world.server).is_ok());
                let Step::Commit(_, response) = job.run(&world.server, Reads::Wait) else { panic!("what came isn't written down") };
                is(&crate::world::reply(response), 400, "?0");
            });
            // Until it has taken what came
            while files(world, alice.number) == 0 || std::fs::metadata(world.server.config.blobs.join(alice.number.to_string()).join(format!("upload-{}", upload.id()))).unwrap().len() == 1000 {
                std::thread::yield_now();
            }
            let reply = then();
            first.join().unwrap();
            reply
        })
    };
    let job = stuck(1000, half);
    let reply = goes_on(job, &|| upload.ask(&world, Method::Head, &[], Incoming::standin(b"", true)));
    assert_eq!((reply.status, reply.headers.get("upload-offset")), (204, Some(half.to_string().as_str())));
    is(&upload.piece(&world, half, true, &file[half..]), 200, "?1");
    assert!(alice.records(&world) == records);
    // Whoever ends the upload ends the piece too, and nothing more of it is written anywhere. The next upload does the same.
    for ends in [true, false] {
        let upload = Upload::begin(&world, &alice.token, Some(file.len()), &file[..1000]);
        let mut job = upload.piece_job(1000, false, file.len(), Incoming::standin_stalls(&file[1000..half]));
        let mut reads = Reads::Cached;
        loop {
            match job.run(&world.server, reads) {
                Step::Cold => reads = Reads::Wait,
                Step::Append => break,
                _ => panic!("something else"),
            }
        }
        std::thread::scope(|scope| {
            let world = &world;
            let first = scope.spawn(move || {
                assert!(job.append(&world.server).is_ok());
                // Which of them comes first at the account's row is chance.
                let reply = world.finish(&mut job, Reads::Wait);
                assert!([400, 404].contains(&reply.status), "{}", reply.text());
            });
            while world.server.files.uploaded(alice.number) == 1000 {
                std::thread::yield_now();
            }
            if ends {
                is(&upload.ask(world, Method::Delete, &[], Incoming::standin(b"", true)), 204, "?0");
            } else {
                Upload::begin(world, &alice.token, None, b"");
            }
            first.join().unwrap();
        });
        assert_eq!((files(&world, alice.number), world.server.files.uploaded(alice.number)), (!ends as usize, 0));
    }
    nothing_is_left(&world);
}

/// What is wrong with the file, or with the server, once all of it is here. The first is its end, and the second passes.
#[test]
fn an_import_that_fails_at_its_end() {
    let mut world = World::new();
    let alice = Mover::new(&world, "alice");
    for file in [b"no repository at all".to_vec(), Elsewhere::with("did:plc:aaaaaaaaaaaaaaaaaaaaaaaa", &large(20)).file()] {
        let upload = Upload::begin(&world, &alice.token, None, &file[..10]);
        let reply = upload.piece(&world, 10, true, &file[10..]);
        is(&reply, 400, "?1");
        // It is the same for whoever asks again, and the file isn't kept for that.
        let again = upload.piece(&world, file.len(), true, b"");
        is(&again, 400, "?1");
        assert!(again.text() == reply.text() && reply.at("error") == "InvalidRequest" && files(&world, alice.number) == 0);
        assert_eq!(upload.look(&world), (file.len(), true));
    }
    // Its file goes only after the answer, and that takes a while with a long one. Whoever hears the answer can begin again at once.
    for (file, status) in [(b"no repository at all".to_vec(), 400), (Elsewhere::with(&alice.did, &large(21)).file(), 200)] {
        let upload = Upload::begin(&world, &alice.token, None, &file[..10]);
        let mut last = upload.piece_job(10, true, file.len() - 10, Incoming::standin(&file[10..], true));
        let mut reads = Reads::Cached;
        let response = loop {
            match last.run(&world.server, reads) {
                Step::Cold | Step::Again => reads = Reads::Wait,
                Step::Append => assert!(last.append(&world.server).is_ok()),
                Step::Commit(_, response) => break response,
                _ => panic!("something else"),
            }
        };
        assert_eq!((response.status, files(&world, alice.number), last.needs_cleaning()), (status, 1, true));
        let next = Upload::begin(&world, &alice.token, None, b"abc");
        last.clean(&world.server);
        drop(last);
        assert_eq!((next.look(&world), files(&world, alice.number)), ((3, false), 1));
    }
    let records = large(20);
    let file = Elsewhere::with(&alice.did, &records).file();
    let upload = Upload::begin(&world, &alice.token, None, &file);
    store::standin_free(10_000_000_000);
    world.restart(|config| config.keep_free = 10_000_000_000 - 1_000_000);
    is(&upload.piece(&world, file.len(), true, b""), 503, "?0");
    assert_eq!((upload.look(&world), files(&world, alice.number)), ((file.len(), false), 1));
    // The same if the disk was full only once the import had begun, or if there were no points left for that.
    world.restart(|config| config.keep_free = 0);
    let mut last = upload.piece_job(file.len(), true, 0, Incoming::standin(b"", true));
    let mut reads = Reads::Cached;
    loop {
        match last.run(&world.server, reads) {
            Step::Cold => reads = Reads::Wait,
            Step::Append => assert!(last.append(&world.server).is_ok()),
            Step::Again => break,
            _ => panic!("something else"),
        }
    }
    store::standin_free(1);
    is(&world.finish(&mut last, Reads::Wait), 503, "?0");
    drop(last);
    store::standin_free(10_000_000_000);
    assert_eq!((upload.look(&world), files(&world, alice.number)), ((file.len(), false), 1));
    world.restart(|config| config.has_rate_limits = true);
    use_up_with(&world, &alice, 30, &|size| is(&upload.piece_with(&world, file.len(), false, size, Incoming::standin(b"", false)), 400, "?0"));
    is(&upload.piece(&world, file.len(), true, b""), 429, "?0");
    assert_eq!((upload.look(&world), files(&world, alice.number)), ((file.len(), false), 1));
    world.restart(|config| config.has_rate_limits = false);
    is(&upload.piece(&world, file.len(), true, b""), 200, "?1");
    assert!(alice.records(&world) == records);
    nothing_is_left(&world);
}

/// While the file is imported nobody else gets it, and whoever asks hears that all of it is here.
#[test]
fn while_it_is_imported() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let file = Elsewhere::with(&alice.did, &large(24)).file();
    let upload = Upload::begin(&world, &alice.token, Some(file.len()), &file[..100]);
    let mut last = upload.piece_job(100, true, file.len() - 100, Incoming::standin(&file[100..], true));
    let mut reads = Reads::Cached;
    loop {
        match last.run(&world.server, reads) {
            Step::Cold => reads = Reads::Wait,
            Step::Append => assert!(last.append(&world.server).is_ok()),
            Step::Again => break,
            _ => panic!("something else"),
        }
    }
    assert_eq!(upload.look(&world), (file.len(), true));
    let reply = upload.piece(&world, file.len(), true, b"");
    is(&reply, 503, "?0");
    assert!(reply.at("message").starts_with("The file is being imported") && reply.headers.get("retry-after") == Some("1"));
    is(&world.finish(&mut last, Reads::Wait), 200, "?1");
    drop(last);
    is(&upload.piece(&world, file.len(), true, b""), 200, "?1");
    // One that is ended meanwhile leaves the repository as it was.
    let before = alice.state(&world);
    let other = Elsewhere::with(&alice.did, &large(21)).file();
    let upload = Upload::begin(&world, &alice.token, None, &other[..100]);
    let mut last = upload.piece_job(100, true, other.len() - 100, Incoming::standin(&other[100..], true));
    let mut reads = Reads::Cached;
    loop {
        match last.run(&world.server, reads) {
            Step::Cold => reads = Reads::Wait,
            Step::Append => assert!(last.append(&world.server).is_ok()),
            Step::Again => break,
            _ => panic!("something else"),
        }
    }
    is(&upload.ask(&world, Method::Delete, &[], Incoming::standin(b"", true)), 204, "?0");
    is(&world.finish(&mut last, Reads::Wait), 404, "?0");
    drop(last);
    let after = alice.state(&world);
    assert!((before.0, before.1, before.3) == (after.0, after.1, after.3));
    nothing_is_left(&world);
}

/// It costs what the same file costs at once, and each piece a point at the least.
#[test]
fn what_pieces_cost() {
    let mut world = World::with(|config| config.has_rate_limits = true);
    let alice = Mover::new(&world, "alice");
    let file = Elsewhere::with(&alice.did, &large(24)).file();
    let used = |world: &World| world.server.limits.used(&world.server, alice.number, false);
    done(world.finish(&mut large::job_for(&Ask::upload(IMPORT, CAR, b"").bearer(&alice.token).header("Content-Length", &file.len().to_string()), Incoming::standin(&file, true)), Reads::Cached));
    let whole = used(&world);
    done(alice.import(&world, &Elsewhere::with(&alice.did, &Records::new()).file()));
    world.restart(|config| config.has_rate_limits = true);
    let upload = Upload::begin(&world, &alice.token, None, b"");
    for (i, piece) in file.chunks(10_000_000).enumerate() {
        is(&upload.piece(&world, i * 10_000_000, false, piece), 204, "?0");
    }
    is(&upload.piece(&world, file.len(), true, b""), 200, "?1");
    let pieces = used(&world);
    assert!(pieces >= whole && pieces <= whole + 12, "{pieces} and {whole}");
    // Whoever has no points left can't fill the disk with files that never come to their end.
    world.restart(|config| config.has_rate_limits = true);
    use_up(&world, &alice, false, 100);
    let upload = Upload::begin(&world, &alice.token, None, b"");
    let reply = upload.piece(&world, 0, false, &vec![0; 30_000_000]);
    is(&reply, 429, "?0");
    assert_eq!(upload.look(&world), (0, false));
}

/// Each byte is paid for before it is on the disk, also if nobody has said how many come. What stays has cost its points, whatever the answer was, and nobody pays for it again.
#[test]
fn what_is_here_is_paid_for() {
    let mut world = World::with(|config| config.has_rate_limits = true);
    let alice = Mover::new(&world, "alice");
    let used = |world: &World| world.server.limits.used(&world.server, alice.number, false);
    let endless = |upload: &Upload, from: usize, times: usize| {
        let from = from.to_string();
        let headers = [("Content-Type", PIECE), ("Transfer-Encoding", "chunked"), ("Upload-Offset", from.as_str()), ("Upload-Complete", "?0")];
        job(upload.token, Method::Patch, &upload.place, &headers, Incoming::standin_often(vec![0; 1_000_000], times))
    };
    // It has 40 points left, and a point is for 200 KB.
    let upload = Upload::begin(&world, &alice.token, None, b"");
    use_up_with(&world, &alice, 40, &|size| is(&upload.piece_with(&world, 0, false, size, Incoming::standin(b"", false)), 400, "?0"));
    let least = purse(false) - used(&world);
    assert!((10..40).contains(&least));
    is(&world.finish(&mut endless(&upload, 0, 300), Reads::Cached), 429, "?0");
    let (here, _) = upload.look(&world);
    assert!(here > 1_000_000 && here <= 200_000 * (least as usize + 1), "{here} bytes for {least} points");
    // And now it has none.
    is(&world.finish(&mut endless(&upload, here, 300), Reads::Cached), 429, "?0");
    is(&upload.piece(&world, here, false, &[0; 1_000_000]), 429, "?0");
    assert_eq!(upload.look(&world), (here, false));
    // Nor does a new one take its place that can't be paid.
    is(&first(&world, &alice.token, None, &[0; 1_000_000]), 429, "?0");
    assert_eq!(upload.look(&world), (here, false));

    // With its points the import goes on from there. What comes last stays too if the import has to wait, and has cost its points. The import itself hasn't.
    let file = Elsewhere::with(&alice.did, &large(24)).file();
    let end = file.len() - 20_000_000;
    let restart = |world: &mut World, keep_free: u64| world.restart(|config| (config.has_rate_limits, config.keep_free) = (true, keep_free));
    restart(&mut world, 0);
    let upload = Upload::begin(&world, &alice.token, None, b"");
    is(&upload.piece(&world, 0, false, &file[..end]), 204, "?0");
    let before = used(&world);
    // The disk has room for the piece, and not for what the import writes.
    store::standin_free(10_000_000_000);
    let mut last = upload.piece_job(end, true, file.len() - end, Incoming::standin(&file[end..], true));
    let mut reads = Reads::Cached;
    loop {
        match last.run(&world.server, reads) {
            Step::Cold => reads = Reads::Wait,
            Step::Append => {
                assert!(last.append(&world.server).is_ok());
                store::standin_free(1);
                break;
            }
            _ => panic!("something else"),
        }
    }
    is(&world.finish(&mut last, Reads::Wait), 503, "?0");
    let paid = used(&world) - before;
    assert!((99..=101).contains(&paid), "{paid} points for 20 MB");
    store::standin_free(10_000_000_000);
    // The file is free again before the job of that answer is gone.
    assert_eq!(upload.look(&world), (file.len(), false));
    is(&upload.piece(&world, file.len(), true, b""), 200, "?1");
    drop(last);
    nothing_is_left(&world);
}

/// What waits here counts in what the account may have, as its records do, whoever comes first and whatever a client says of the length.
#[test]
fn a_file_that_waits_takes_room() {
    let mut world = World::with(|config| config.account_data = 50_000_000);
    let alice = Mover::new(&world, "alice");
    let beside = "An account may have 50 MB here, and a file that comes in pieces counts in that until it is imported, together with what the account has already. Send it in one request, or delete some of that first";
    let too_long = "This repository is too large to be imported here: its file may have 50 MB at the most";
    let ask = |world: &World, upload: &Upload, from: usize, length: Option<&str>, body: Incoming| {
        let from = from.to_string();
        let mut headers = vec![("Content-Type", PIECE), ("Transfer-Encoding", "chunked"), ("Upload-Offset", from.as_str()), ("Upload-Complete", "?0")];
        headers.extend(length.map(|length| ("Upload-Length", length)));
        world.finish(&mut job(upload.token, Method::Patch, &upload.place, &headers, body), Reads::Cached)
    };
    // Nobody makes it longer by a word that it will be. The upload is as it was then.
    let upload = Upload::begin(&world, &alice.token, None, &[0; 1000]);
    for length in ["50000001", "599000000", "999999999999999"] {
        let reply = ask(&world, &upload, 1000, Some(length), Incoming::standin_often(vec![0; 1_000_000], 600));
        is(&reply, 413, "?0");
        assert_eq!(reply.at("message"), too_long);
        assert_eq!((upload.look(&world), row_of(&world, alice.number).unwrap().length), ((1000, false), None));
    }
    // Nor is a file ever as long as less than what is here.
    is(&ask(&world, &upload, 1000, Some("999"), Incoming::standin(b"", true)), 400, "?0");
    assert_eq!(row_of(&world, alice.number).unwrap().length, None);
    is(&ask(&world, &upload, 1000, Some("1000"), Incoming::standin(b"", true)), 204, "?0");
    assert_eq!(row_of(&world, alice.number).unwrap().length, Some(1000));
    // One that nobody has said a length of ends where it has more than fits, and is gone.
    let upload = Upload::begin(&world, &alice.token, None, &[0; 1000]);
    let reply = ask(&world, &upload, 1000, None, Incoming::standin_often(vec![0; 1_000_000], 600));
    is(&reply, 413, "?0");
    assert_eq!((reply.at("message").as_str(), files(&world, alice.number)), (too_long, 0));

    // With 30 MB in the account 20 more fit, and it is the same with the file first and the records then.
    let records = large(18);
    done(alice.import(&world, &Elsewhere::with(&alice.did, &records).file()));
    let size = world.server.store.view(alice.number, Reads::Wait).unwrap().size().unwrap();
    assert!((30_000_000..32_000_000).contains(&size), "{size}");
    let room = 50_000_000 - size as usize;
    for (length, piece) in [(Some(room + 1), 0), (None, room + 1)] {
        let reply = first(&world, &alice.token, length, &vec![0; piece]);
        is(&reply, 413, "?0");
        assert_eq!((reply.at("message").as_str(), files(&world, alice.number)), (beside, 0));
    }
    let upload = Upload::begin(&world, &alice.token, None, &vec![0; room]);
    let reply = upload.piece(&world, room, false, b"x");
    is(&reply, 413, "?0");
    assert_eq!((reply.at("message").as_str(), files(&world, alice.number)), (beside, 0));
    let write = |world: &World, id: &str| world.ask(&Ask::post("com.atproto.repo.putRecord", &format!(r#"{{"repo": "{}", "collection": "{NOTE}", "rkey": "{id}", "record": {{"$type": "{NOTE}", "text": "{}"}}}}"#, alice.did, "y".repeat(100_000))).bearer(&alice.token));
    crate::accounts::steps::change(&world, &alice.did, |account| account.deactivated = None);
    write(&world, "one").ok();
    let upload = Upload::begin(&world, &alice.token, None, &vec![0; room - 200_000]);
    for restarts in [false, true] {
        if restarts {
            world.restart(|config| config.account_data = 50_000_000);
        }
        write(&world, "two").is(400, "AccountDataFull", "This account may have 50 MB here, and the repository that it sends in pieces counts in that until it is imported. End that upload, or wait for it");
    }
    is(&upload.ask(&world, Method::Delete, &[], Incoming::standin(b"", true)), 204, "?0");
    write(&world, "two").ok();
    // A new one takes the place of the last one, also if there isn't room for both.
    for _ in 0..3 {
        Upload::begin(&world, &alice.token, None, &vec![0; room * 2 / 3]);
        assert_eq!((files(&world, alice.number), world.server.files.uploaded(alice.number)), (1, room as u64 * 2 / 3));
    }
    // So does a file that comes at once, whose sender has given up the one in pieces.
    crate::accounts::steps::change(&world, &alice.did, |account| account.deactivated = Some(now_ms()));
    let last = large(19);
    done(alice.import(&world, &Elsewhere::with(&alice.did, &last).file()));
    assert!(alice.records(&world) == last && files(&world, alice.number) == 0 && row_of(&world, alice.number).is_none() && rows(&world, 0, "c/u/").is_empty() && world.server.files.uploaded_by_all() == 0);
    // What is imported takes the place of its file, so both together may be more.
    let half = large(16);
    let file = Elsewhere::with(&alice.did, &half).file();
    assert!((26_000_000..32_000_000).contains(&file.len()));
    done(alice.import(&world, &Elsewhere::with(&alice.did, &Records::new()).file()));
    let upload = Upload::begin(&world, &alice.token, None, &file[..1_000_000]);
    is(&upload.piece(&world, 1_000_000, true, &file[1_000_000..]), 200, "?1");
    assert!(alice.records(&world) == half);
    nothing_is_left(&world);
}

/// The files of all uploads leave as much of the disk to others as they take, however many accounts there are.
#[test]
fn uploads_leave_room_for_others() {
    let mut world = World::with(|config| config.keep_free = 10_000_000);
    let movers: Vec<Mover> = (0..7).map(|i| Mover::new(&world, &format!("mover{i}"))).collect();
    let mut uploads = Vec::new();
    let piece = vec![0; 10_000_000];
    // 120 MB are free, of which 110 are to share. What is written isn't free any more, and the stand-in for the disk has to hear of that.
    let free = |waiting: u64| store::standin_free(120_000_000 - waiting);
    free(0);
    for (i, mover) in movers.iter().enumerate() {
        let length = Some(piece.len());
        let reply = first(&world, &mover.token, length, &piece);
        if i < 5 {
            is(&reply, 201, "?0");
            uploads.push(Upload { token: &mover.token, place: reply.headers.get("location").unwrap().to_string() });
        } else {
            is(&reply, 503, "?0");
            // 50 are here and 60 are left, and with 10 more it would be the other way round. It lacks 10, of which it says "11" to be sure. Each alone would have room for its import.
            assert_eq!((reply.at("message"), files(&world, mover.number)), ("This server's disk has no room for a repository of this size: it lacks 11 MB for this one".to_string(), 0));
        }
        free(world.server.files.uploaded_by_all());
        assert_eq!(world.server.files.uploaded_by_all(), 10_000_000 * (i as u64 + 1).min(5));
        // The next start knows what waits.
        world.restart(|config| config.keep_free = 10_000_000);
        assert_eq!(world.server.files.uploaded_by_all(), 10_000_000 * (i as u64 + 1).min(5));
    }
    // Who says how long the file will be hears at the first byte that there is no room, and not after half of it.
    let long = |length: usize| first(&world, &movers[6].token, Some(length), b"x");
    is(&long(6_000_000), 503, "?0");
    is(&long(4_990_000), 201, "?0");
    // And there has to be room for what comes of it too, which is two and a half times as much.
    store::standin_free(170_000_000);
    is(&long(45_000_000), 201, "?0");
    is(&long(50_000_000), 503, "?0");
    assert_eq!(world.server.files.uploaded_by_all(), 50_000_000);
    // It goes by all of the 40 MB, and not by the first 32, which would fit.
    is(&first(&world, &movers[5].token, None, &vec![0; 30_000_000]), 201, "?0");
    store::standin_free(165_000_000);
    is(&long(40_000_000), 503, "?0");
    is(&long(37_000_000), 201, "?0");
    free(80_000_000);
    // A blob, or a file that comes at once, still has room.
    done(movers[5].import(&world, &Elsewhere::with(&movers[5].did, &notes(0..10)).file()));
    is(&uploads[0].ask(&world, Method::Delete, &[], Incoming::standin(b"", true)), 204, "?0");
    free(40_000_000);
    is(&first(&world, &movers[5].token, None, &piece), 201, "?0");
}

/// Two requests at the same time, of which one says how long the file will be, and the other brings more than that. No upload stays that can't come to its end.
#[test]
fn two_words_about_the_length() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let upload = Upload::begin(&world, &alice.token, None, &[0; 1000]);
    let with_length = |from: usize, piece: &[u8]| {
        let (from, size) = (from.to_string(), piece.len().to_string());
        let headers = [("Content-Type", PIECE), ("Content-Length", size.as_str()), ("Upload-Offset", from.as_str()), ("Upload-Complete", "?0"), ("Upload-Length", "1010")];
        job(upload.token, Method::Patch, &upload.place, &headers, Incoming::standin(piece, true))
    };
    let brings = |mut job: Job| {
        let mut reads = Reads::Cached;
        loop {
            match job.run(&world.server, reads) {
                Step::Cold => reads = Reads::Wait,
                Step::Append => {
                    assert!(job.append(&world.server).is_ok());
                    return job;
                }
                _ => panic!("something else"),
            }
        }
    };
    // The first has brought its piece and not written its row yet.
    let mut first = brings(with_length(1000, &[0; 5]));
    let mut second = brings(upload.piece_job(1005, false, 50, Incoming::standin(&[0; 50], true)));
    assert_eq!([&mut first, &mut second].map(|job| world.finish(job, Reads::Wait).status), [400, 404]);
    assert!(row_of(&world, alice.number).is_none() && files(&world, alice.number) == 0 && world.server.files.uploaded_by_all() == 0);
}

/// It waits for six hours after something has come, and for three days in all. A request that brings nothing changes nothing, and one that is under way isn't too late.
#[test]
fn how_long_it_waits() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    let records = notes(0..100);
    let file = Elsewhere::with(&alice.did, &records).file();
    let upload = Upload::begin(&world, &alice.token, None, b"");
    let left = |world: &World| row_of(world, alice.number).unwrap().ends.saturating_sub(now_ms());
    // As if it had begun so long ago, and had so much time left
    let passes = |began: u64, ends: u64| {
        let row = row_of(&world, alice.number).unwrap();
        let next = Pieces { began: now_ms() - began, ends: now_ms() + ends, ..row.clone() };
        put(&world, 0, vec![(note_key(row.ends, alice.number), None), (note_key(next.ends, alice.number), Some(Vec::new()))]);
        put(&world, alice.number, vec![(b"i/u".to_vec(), Some(next.write()))]);
    };
    passes(HOUR, HOUR);
    let (submits, before) = (world.server.store.standin_submits(), row_of(&world, alice.number));
    for _ in 0..3 {
        is(&upload.piece(&world, 0, false, b""), 204, "?0");
        assert_eq!(upload.look(&world), (0, false));
        is(&upload.piece_with(&world, 0, false, 100, Incoming::standin(b"", false)), 400, "?0");
    }
    assert!(row_of(&world, alice.number) == before && world.server.store.standin_submits() == submits);
    // Something came, all of it or a part.
    for (from, is_whole) in [(0, true), (10, false)] {
        passes(HOUR, HOUR);
        let reply = upload.piece_with(&world, from, false, if is_whole { 10 } else { 11 }, Incoming::standin(&file[from..from + 10], is_whole));
        is(&reply, if is_whole { 204 } else { 400 }, "?0");
        assert!((6 * HOUR - 10_000..=6 * HOUR).contains(&left(&world)), "{}", left(&world));
        assert_eq!(rows(&world, 0, "c/u/").len(), 1);
    }
    passes(3 * DAY - HOUR, 1000);
    is(&upload.piece(&world, 20, false, &file[20..30]), 204, "?0");
    assert!((HOUR - 10_000..=HOUR).contains(&left(&world)), "{}", left(&world));
    // A piece takes longer than the upload has left. The sweep leaves it alone, and it isn't too late at its end.
    let mut last = upload.piece_job(30, true, file.len() - 30, Incoming::standin(&file[30..], true));
    let mut reads = Reads::Cached;
    loop {
        match last.run(&world.server, reads) {
            Step::Cold => reads = Reads::Wait,
            Step::Append => break,
            _ => panic!("something else"),
        }
    }
    passes(HOUR, 0);
    server::sweep_uploads(&world.server, now_ms() + DAY, &|_| ());
    assert_eq!(files(&world, alice.number), 1);
    assert!(last.append(&world.server).is_ok());
    // Before the import begins its time is longer again, as that may have to wait.
    let mut steps = 0;
    while left(&world) < HOUR {
        assert!(matches!(world.run(&mut last, Reads::Wait), Step::Again) && steps == 0);
        steps += 1;
    }
    is(&world.finish(&mut last, Reads::Wait), 200, "?1");
    assert!(alice.records(&world) == records);
    drop(last);
    nothing_is_left(&world);
}

/// The store may refuse what the sweep brings. Then it comes back later, however many uploads are due.
#[test]
fn a_sweep_that_the_store_refuses() {
    let world = World::new();
    let alice = Mover::new(&world, "alice");
    Upload::begin(&world, &alice.token, None, b"abc");
    put(&world, 0, (0..450).map(|i| (note_key(i, 1_000_000), Some(Vec::new()))).collect());
    world.server.store.standin_full(true);
    server::sweep_uploads(&world.server, now_ms() + DAY, &|_| ());
    assert_eq!((rows(&world, 0, "c/u/").len(), files(&world, alice.number)), (451, 1));
    world.server.store.standin_full(false);
    server::sweep_uploads(&world.server, now_ms() + DAY, &|_| ());
    assert_eq!((rows(&world, 0, "c/u/").len(), files(&world, alice.number)), (0, 0));
}

/// A new upload has its file before its row. What a start removes is what nobody knows, and somebody may begin while that is still looked for.
#[test]
fn an_upload_that_begins_during_a_start() {
    let mut world = World::new();
    let alice = Mover::new(&world, "alice");
    // The account has a folder, or nobody looks for anything there.
    Upload::begin(&world, &alice.token, None, b"the one before");
    for is_later in [false, true] {
        world.restart(|_| ());
        while world.server.files.is_sweeping() {
            std::thread::yield_now();
        }
        let sweep = world.server.files.sweep(&world.server.store);
        let path = format!("/xrpc/{IMPORT}");
        let headers = [("Content-Type", CAR), ("Content-Length", "8"), ("Upload-Complete", "?0")];
        let mut job = job(&alice.token, Method::Post, &path, &headers, Incoming::standin(b"the next", true));
        let mut reads = Reads::Cached;
        loop {
            match job.run(&world.server, reads) {
                Step::Cold => reads = Reads::Wait,
                Step::Append => break,
                _ => panic!("something else"),
            }
        }
        assert!(job.append(&world.server).is_ok());
        let mut sweep = Some(sweep);
        if !is_later {
            sweep.take().unwrap().run();
            assert_eq!(files(&world, alice.number), 1, "its file is gone before its row is there");
        }
        let reply = world.finish(&mut job, Reads::Wait);
        is(&reply, 201, "?0");
        // This one has seen the rows of its start, and not this upload's.
        sweep.into_iter().for_each(|sweep| sweep.run());
        let upload = Upload { token: &alice.token, place: reply.headers.get("location").unwrap().to_string() };
        assert_eq!((upload.look(&world), files(&world, alice.number)), ((8, false), 1));
    }
}

/// A file without its row, as after a crash between the two, goes at the next start, and one with it stays.
#[test]
fn a_file_that_nobody_knows() {
    let mut world = World::new();
    let alice = Mover::new(&world, "alice");
    let _upload = Upload::begin(&world, &alice.token, None, b"what is here");
    let folder = world.server.config.blobs.join(alice.number.to_string());
    std::fs::write(folder.join(format!("upload-{}", "b".repeat(26))), b"nobody's").unwrap();
    assert_eq!(files(&world, alice.number), 2);
    world.restart(|_| ());
    while world.server.files.is_sweeping() {
        std::thread::yield_now();
    }
    assert_eq!(files(&world, alice.number), 1);
}
