//! Blobs that come and go.

use crate::accounts::status::{DOWN, UP, take};
use crate::hose::batch;
use crate::sync::{Owner, raw};
use crate::world::{Ask, Reply, World, encoded, now_ms, reply};
use cbor::{Cid, Codec, Value};
use curve::{Curve, SecretKey};
use http::{Body, Head, Headers, Method};
use json::Json;
use server::{Asked, Job, Sent, Step, find_route};
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::mpsc::channel;
use std::time::Duration;
use store::Reads;
use syntax::Tid;

pub const UPLOAD: &str = "com.atproto.repo.uploadBlob";

pub fn cid_of(bytes: &[u8]) -> Cid {
    Cid::of(Codec::Raw, bytes)
}

pub fn row_key(cid: &Cid) -> Vec<u8> {
    format!("f/{}", cid.to_text()).into_bytes()
}

impl Owner {
    #[track_caller]
    pub fn upload(&self, world: &World, mime: &str, bytes: &[u8]) -> Reply {
        world.ask(&Ask::upload(UPLOAD, mime, bytes).bearer(&self.token))
    }

    /// As a commit with this record does it.
    pub fn use_blob(&self, world: &World, cid: &Cid, record: &str, rev: Tid) {
        self.meta(world, format!("x/{}\0{record}", cid.to_text()).as_bytes(), Some(rev.to_text().into_bytes()));
    }

    pub fn row(&self, world: &World, cid: &Cid) -> Option<Value> {
        let row = self.view(world).meta(&row_key(cid)).unwrap()?;
        Some(cbor::decode(&row, &cbor::Limits::RECORD).unwrap_or_else(|_| panic!("a broken row")))
    }

    fn write_row(&self, world: &World, cid: &Cid, mime: &str, size: u64, takedown: Option<&str>) {
        let mut members = vec![
            ("mime".to_string(), Value::Text(mime.into())),
            ("size".to_string(), Value::Int(size as i64)),
            ("created".to_string(), Value::Int(1_700_000_000_000)),
        ];
        members.extend(takedown.map(|why| ("takedown".to_string(), Value::Text(why.into()))));
        let mut row = Vec::new();
        cbor::encode(&cbor::map(members).unwrap(), &mut row);
        self.meta(world, &row_key(cid), Some(row));
    }

    pub fn file(&self, world: &World, cid: &Cid) -> PathBuf {
        world.server.config.blobs.join(self.number.to_string()).join(cid.to_text())
    }

    fn get_blob(&self, cid: &str) -> Ask {
        let mut ask = self.asks("getBlob");
        ask.query.push(("cid".into(), cid.into()));
        ask
    }
}

#[track_caller]
fn has(row: &Value, name: &str, value: Value) {
    assert!(row.get(name).map(encoded) == Some(encoded(&value)), "{name}");
}

fn answer(cid: &Cid, mime: &str, size: usize) -> String {
    let cid = cid.to_text();
    format!(r#"{{"blob":{{"$type":"blob","ref":{{"$link":"{cid}"}},"mimeType":"{mime}","size":{size}}}}}"#)
}

#[test]
fn an_upload_leaves_a_file_and_a_temporary_row() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let long = vec![b'x'; 99_999];
    for bytes in [b"hello".as_slice(), b"", &long] {
        let cid = cid_of(bytes);
        let before = now_ms();
        let mut ask = Ask::upload(UPLOAD, "text/plain; charset=utf-8", bytes).bearer(&alice.token);
        if bytes.is_empty() {
            ask = ask.header("Content-Length", "0");
        }
        assert_eq!(world.ask(&ask).ok().text(), answer(&cid, "text/plain", bytes.len()));
        assert_eq!(std::fs::read(alice.file(&world, &cid)).unwrap(), bytes);
        let row = alice.row(&world, &cid).unwrap();
        has(&row, "mime", Value::Text("text/plain".into()));
        has(&row, "size", Value::Int(bytes.len() as i64));
        has(&row, "temporary", Value::Bool(true));
        let Some(Value::Int(created)) = row.get("created") else { panic!("no time") };
        assert!((before..=now_ms()).contains(&(*created as u64)));
    }
    // Nothing unfinished is left, and nobody else has any of it.
    assert_eq!(std::fs::read_dir(world.server.config.blobs.join(alice.number.to_string())).unwrap().count(), 3);
    let bob = Owner::new(&world, "bob");
    assert!(bob.row(&world, &cid_of(b"hello")).is_none());
}

#[test]
fn only_an_account_uploads() {
    let world = World::new();
    let ask = Ask::upload(UPLOAD, "text/plain", b"hello");
    assert_eq!(world.ask(&ask).status, 401);
    let alice = Owner::new(&world, "alice");
    let cid = cid_of(b"hello");
    // By a token that its own key signed, as another server's request for it has
    let row = alice.view(&world).meta(b"k/sign").unwrap().unwrap();
    let curve = if row[0] == 1 { Curve::K256 } else { Curve::P256 };
    let key = SecretKey::from_bytes(curve, row[1..].try_into().unwrap()).unwrap();
    let service = |method: &str| {
        let text = |key: &str, value: &str| (key.to_string(), Json::Text(value.into()));
        let claims = Json::Object(vec![
            text("iss", &alice.did),
            text("aud", "did:web:pds.test"),
            text("lxm", method),
            ("exp".into(), Json::Number((now_ms() / 1000 + 60).to_string())),
        ]);
        ask.clone().bearer(&token::sign_service(&key, &claims))
    };
    assert_eq!(world.ask(&service("com.atproto.repo.createRecord")).status, 401);
    assert!(alice.row(&world, &cid).is_none());
    assert_eq!(world.ask(&service(UPLOAD)).ok().text(), answer(&cid, "text/plain", 5));
    assert!(alice.row(&world, &cid).is_some());

    // To move here, an account that isn't active yet brings its blobs.
    alice.deactivate(&world);
    alice.upload(&world, "text/plain", b"moved").ok();
    assert!(alice.row(&world, &cid_of(b"moved")).is_some());
    alice.take_down(&world);
    alice.upload(&world, "text/plain", b"late").is(401, "AccountTakedown", "Account has been taken down");
    assert_eq!(world.ask(&service(UPLOAD)).status, 401);
    assert!(alice.row(&world, &cid_of(b"late")).is_none());
    assert!(!alice.file(&world, &cid_of(b"late")).exists());
}

/// Each line of samples.txt is a type that file-type 22.0.1 gave, and a made-up file, about as short as it can be. A `-` is no
/// type. They are cocoon's.
#[test]
fn the_type_is_that_of_the_content() {
    let world = World::with(|config| config.has_rate_limits = false);
    let alice = Owner::new(&world, "alice");
    for line in include_str!("samples.txt").lines() {
        let (mime, file) = line.split_once(' ').unwrap();
        let file = encoding::base64_decode(file).unwrap_or_else(|| panic!("{mime}"));
        let mime = mime.replace(';', "; ");
        let mut ask = Ask::upload(UPLOAD, "x-any/thing", &file).bearer(&alice.token);
        if file.is_empty() {
            ask = ask.header("Content-Length", "0");
        }
        let found = world.ask(&ask).ok().at("blob/mimeType");
        assert_eq!(found, if mime == "-" { "x-any/thing" } else { &mime });
    }
    // Any byte will do as the fourth here.
    for byte in [0, 7, 0xff] {
        let found = alice.upload(&world, "a/b", &[b'~', 16, 4, byte, b'0', b'M', b'I', b'E']).ok();
        assert_eq!(found.at("blob/mimeType"), "application/x-mie");
    }
}

/// Where file-type 22.0.1 stops looking. It gave these answers for the same files.
#[test]
fn it_looks_as_far_as_the_reference() {
    let world = World::with(|config| {
        config.has_rate_limits = false;
        config.blob_limit = 20 << 20;
    });
    let alice = Owner::new(&world, "alice");
    let type_of = |parts: &[&[u8]]| alice.upload(&world, "x-any/thing", &parts.concat()).ok().at("blob/mimeType");
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89\0\0\0\0IDAT";
    let (order, tag) = (b"\xef\xbb\xbf", b"ID3\x04\0\0\0\0\0\0");
    for prefix in [&order[..], tag] {
        assert_eq!(type_of(&[&prefix.repeat(256), png]), "image/png");
        assert_eq!(type_of(&[&prefix.repeat(257), png]), "x-any/thing");
    }
    // An MPEG frame is a guess, and there is none after a byte order mark, but there is after a tag.
    let frame = b"\xff\xfb\x90\0";
    assert_eq!(type_of(&[tag, frame]), "audio/mpeg");
    assert_eq!(type_of(&[order, tag, frame]), "audio/mpeg");
    assert_eq!(type_of(&[order, frame]), "x-any/thing");
    assert_eq!(type_of(&[tag, order, frame]), "x-any/thing");
    // Of these it reads seven bits of each byte.
    for (kind, mime) in [(b"mjp2", "image/mj2"), (b"mj\xf02", "image/mj2"), (b"mjp3", "x-any/thing")] {
        assert_eq!(type_of(&[b"\0\0\0\x0cjP  \r\n\x87\n\0\0\0\x14ftyp", kind]), mime);
    }
    for (kind, mime) in [(b"debian-binary", "application/x-deb"), (b"debian-binar\xf9", "application/x-deb"), (b"debian-binar ", "application/x-unix-archive")] {
        assert_eq!(type_of(&[b"!<arch>\n", kind]), mime);
    }
    // A tar file's mark is enough, even if its sum is wrong.
    for (after, mime) in [(0, "application/x-tar"), (b' ', "application/x-tar"), (b'A', "x-any/thing")] {
        assert_eq!(type_of(&[b"name", &[0; 253], b"ustar", &[after], &[0; 249]]), mime);
    }

    let entry = |name: &[u8], size: usize| {
        let mut entry = b"PK\x03\x04".to_vec();
        entry.resize(18, 0);
        entry.extend_from_slice(&(size as u32).to_le_bytes());
        entry.extend_from_slice(&(size as u32).to_le_bytes());
        entry.extend_from_slice(&[name.len() as u8, 0, 0, 0]);
        entry.extend_from_slice(name);
        entry.resize(entry.len() + size, b'A');
        entry
    };
    let jar = entry(b"META-INF/MANIFEST.MF", 0);
    for (size, most) in [(0, 1023), (1 << 20, 15)] {
        let one = entry(b"a", size);
        assert_eq!(type_of(&[&one.repeat(most), &jar]), "application/java-archive");
        assert_eq!(type_of(&[&one.repeat(most + 1), &jar]), "application/zip");
    }
    assert_eq!(type_of(&[&entry(b"a", (1 << 20) + 1), &jar]), "application/zip");
    // A type that nobody knows, in an entry whose size is said after it. If the file ends there, its names decide.
    let mut unknown = entry(b"mimetype", 0);
    unknown[6] = 8;
    unknown.extend_from_slice(b"a/b");
    let sheet = entry(b"xl/a.xml", 0);
    assert_eq!(type_of(&[&sheet, &unknown]), "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet");
    assert_eq!(type_of(&[&sheet, &unknown, b"PK\x07\x08\0\0\0\0\x03\0\0\0\x03\0\0\0"]), "application/zip");
}

/// An Office file's list of types, with spaces after it up to this length, and with these bytes behind the end of what is compressed.
fn type_list(length: usize, tail: &[u8]) -> Vec<u8> {
    let mut list = br#"<Override ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>"#.to_vec();
    list.resize(length.max(list.len()), b' ');
    let mut packed = Vec::new();
    gzip::Compressor::new().gzip(&list, &mut packed);
    let content = [&packed[10..packed.len() - 8], tail].concat();
    let mut file = b"PK\x03\x04\x14\0\0\0\x08\0".to_vec();
    file.extend_from_slice(&[0; 8]);
    file.extend_from_slice(&(content.len() as u32).to_le_bytes());
    file.extend_from_slice(&[0, 0, 0, 0, 19, 0, 0, 0]);
    file.extend_from_slice(b"[Content_Types].xml");
    file.extend_from_slice(&content);
    file
}

/// file-type says the same of each of these.
#[test]
fn a_compressed_list_of_types_has_an_end() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let document = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
    // Of a stream that ends before its last byte does it takes nothing, not even that this is a ZIP file.
    for (length, tail, mime) in [
        (0, &b""[..], document), (0, b"x", "x-any/thing"), (0, b"xy", "x-any/thing"),
        (1 << 20, b"", document), ((1 << 20) + 1, b"", "application/zip"),
    ] {
        let blob = alice.upload(&world, "x-any/thing", &type_list(length, tail)).ok();
        assert_eq!(blob.at("blob/mimeType"), mime, "{length} {tail:?}");
    }
}

/// Files that ask for as much work as they can.
#[test]
fn finding_the_type_takes_no_long_time() {
    let world = World::with(|config| config.blob_limit = 100 << 20);
    let alice = Owner::new(&world, "alice");
    let entry = |flags: u8, rest: &[u8]| {
        let mut entry = b"PK\x03\x04\x14\0".to_vec();
        entry.extend_from_slice(&[flags, 0]);
        entry.extend_from_slice(&[0; 18]);
        entry.extend_from_slice(&[1, 0, 0, 0, b'a']);
        entry.extend_from_slice(rest);
        entry
    };
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    png.extend_from_slice(&[0; 17]);
    png.extend_from_slice(&b"\0\0\0\0tEXt\0\0\0\0".repeat(1 << 20));
    // A megabyte in a few bytes, and a little more than what is taken
    let types = |size: usize| {
        let mut packed = Vec::new();
        gzip::Compressor::new().gzip(&vec![b' '; size], &mut packed);
        let content = &packed[10..packed.len() - 8];
        let mut file = b"PK\x03\x04\x14\0\0\0\x08\0".to_vec();
        file.extend_from_slice(&[0; 8]);
        file.extend_from_slice(&(content.len() as u32).to_le_bytes());
        file.extend_from_slice(&[0, 0, 0, 0, 19, 0, 0, 0]);
        file.extend_from_slice(b"[Content_Types].xml");
        file.extend_from_slice(content);
        file.repeat(200)
    };
    let files = [
        types(1 << 20),
        types((1 << 20) + 1),
        entry(8, &b"PK\x07\x08".repeat(4000)).repeat(600),
        entry(8, &vec![b'P'; 1 << 20]).repeat(16),
        entry(0, b"").repeat(100_000),
        b"\xef\xbb\xbf".repeat(1 << 20),
        b"ID3\x04\0\0\0\0\0\0".repeat(1 << 20),
        png,
    ];
    for file in files {
        let start = cpu_ms();
        alice.upload(&world, "a/b", &file).ok();
        let took = cpu_ms() - start;
        assert!(took < 1000, "{took} ms for {:?}", &file[..8]);
    }
}

/// For how long this thread has been at work, however busy the machine is.
fn cpu_ms() -> u64 {
    let stat = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap();
    stat.split(' ').next().unwrap().parse::<u64>().unwrap() / 1_000_000
}

#[test]
fn the_same_again_changes_nothing() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let cid = cid_of(b"hello");
    alice.upload(&world, "text/first", b"hello").ok();
    let before = alice.row(&world, &cid).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    // This one's own type is in the answer, but a record has to have the first.
    assert_eq!(alice.upload(&world, "text/second", b"hello").ok().text(), answer(&cid, "text/second", 5));
    let row = alice.row(&world, &cid).unwrap();
    for name in ["mime", "size", "temporary"] {
        assert!(row.get(name).map(encoded) == before.get(name).map(encoded), "{name}");
    }
    // But its time begins again.
    let time = |row: &Value| if let Some(Value::Int(at)) = row.get("created") { *at } else { panic!("no time") };
    assert!(time(&row) > time(&before));
    let first = alice.view(&world).meta(&row_key(&cid)).unwrap();

    // A row that is permanent stays that, and so does one whose blob has a use by now.
    alice.use_blob(&world, &cid, "test.a.record/a", alice.head(&world).rev);
    for is_permanent in [true, false] {
        if is_permanent {
            alice.write_row(&world, &cid, "text/first", 5, None);
        } else {
            alice.meta(&world, &row_key(&cid), first.clone());
        }
        alice.upload(&world, "text/third", b"hello").ok();
        let row = alice.row(&world, &cid).unwrap();
        has(&row, "mime", Value::Text("text/first".into()));
        assert!(row.get("temporary").is_none());
    }
    // The records of an imported repository are there before its blobs.
    let cid = cid_of(b"imported");
    alice.use_blob(&world, &cid, "test.a.record/a", alice.head(&world).rev);
    alice.upload(&world, "text/plain", b"imported").ok();
    assert!(alice.row(&world, &cid).unwrap().get("temporary").is_none());
}

/// What the store has of uploads that no record names: the account's count and bytes, and how many notes there are.
pub fn staged(world: &World, owner: &Owner) -> (u64, u64, usize) {
    let waiting = waiting(world, owner);
    let notes = world.server.store.view(0, Reads::Wait).unwrap().scan_meta(b"b/", None, 10_000).unwrap();
    (waiting.iter().map(|one| one.1).sum(), waiting.iter().map(|one| one.2).sum(), notes.len())
}

/// For each password by which some came: how many, and their bytes.
pub fn waiting(world: &World, owner: &Owner) -> Vec<(String, u64, u64)> {
    let Some(row) = owner.view(world).meta(b"b/").unwrap() else { return Vec::new() };
    let Some(staged) = server::Staged::read(&row) else {
        // An older program's
        let Ok(row) = cbor::decode(&row, &cbor::Limits::RECORD) else { panic!("a broken row") };
        let [Some(Value::Int(count)), Some(Value::Int(bytes))] = [row.get("count"), row.get("bytes")] else { panic!("a broken row") };
        return vec![("somebody".into(), *count as u64, *bytes as u64)];
    };
    staged.waiting.into_iter().map(|one| (one.by.unwrap_or_else(|| "nobody".into()), one.count, one.bytes)).collect()
}

/// A createRecord with these blobs in it.
#[track_caller]
pub fn write(world: &World, owner: &Owner, rkey: &str, blobs: &[(Cid, usize)]) -> Reply {
    let blob = |blob: &(Cid, usize)| {
        format!(r#"{{"$type":"blob","ref":{{"$link":"{}"}},"mimeType":"text/plain","size":{}}}"#, blob.0.to_text(), blob.1)
    };
    let blobs: Vec<String> = blobs.iter().map(blob).collect();
    let record = format!(r#"{{"$type":"test.a.record","files":[{}]}}"#, blobs.join(","));
    let body = format!(r#"{{"repo":"{}","collection":"test.a.record","rkey":"{rkey}","record":{record}}}"#, owner.did);
    world.ask(&Ask::post("com.atproto.repo.createRecord", &body).bearer(&owner.token))
}

pub const TOO_MANY: &str = "Too many blobs were uploaded that no record refers to yet. They are deleted after 6 hours.";

#[test]
fn an_account_has_only_so_many_uploads_without_a_record() {
    let world = World::new();
    let (alice, bob) = (Owner::new(&world, "alice"), Owner::new(&world, "bob"));
    // As many as have the size of 20 of the largest
    let bytes: Vec<Vec<u8>> = (0..21u8).map(|i| vec![b'a' + i; 100_000]).collect();
    for bytes in &bytes[..20] {
        alice.upload(&world, "text/plain", bytes).ok();
    }
    assert_eq!(staged(&world, &alice), (20, 2_000_000, 20));
    let late = cid_of(&bytes[20]);
    alice.upload(&world, "text/plain", &bytes[20]).is(400, "TooManyBlobs", TOO_MANY);
    alice.upload(&world, "text/plain", b"!").is(400, "TooManyBlobs", TOO_MANY);
    assert!(alice.row(&world, &late).is_none() && !alice.file(&world, &late).exists());
    // Others have their own, and one that is there already may come again.
    bob.upload(&world, "text/plain", &bytes[20]).ok();
    alice.upload(&world, "text/plain", &bytes[3]).ok();
    assert_eq!(staged(&world, &alice), (20, 2_000_000, 21));
    // One that a record names isn't among them, whether the record came later or was there before.
    write(&world, &alice, "a", &[(cid_of(&bytes[0]), 100_000), (cid_of(&bytes[1]), 100_000)]).ok();
    assert_eq!(staged(&world, &alice), (18, 1_800_000, 19));
    write(&world, &alice, "b", &[(cid_of(&bytes[0]), 100_000)]).ok();
    alice.upload(&world, "text/plain", &bytes[0]).ok();
    assert_eq!(staged(&world, &alice), (18, 1_800_000, 19));
    let imported = cid_of(b"imported");
    alice.use_blob(&world, &imported, "test.a.record/c", alice.head(&world).rev);
    alice.upload(&world, "text/plain", b"imported").ok();
    assert_eq!(staged(&world, &alice), (18, 1_800_000, 19));
    // This one is uploaded again after its record came with an import.
    alice.use_blob(&world, &cid_of(&bytes[2]), "test.a.record/d", alice.head(&world).rev);
    alice.upload(&world, "text/plain", &bytes[2]).ok();
    assert!(alice.row(&world, &cid_of(&bytes[2])).unwrap().get("temporary").is_none());
    assert_eq!(staged(&world, &alice), (17, 1_700_000, 18));
    alice.upload(&world, "text/plain", &bytes[20]).ok();
}

#[test]
fn small_uploads_without_a_record_are_counted() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    for i in 0..1000 {
        alice.upload(&world, "text/plain", format!("{i}").as_bytes()).ok();
    }
    alice.upload(&world, "text/plain", b"!").is(400, "TooManyBlobs", TOO_MANY);
}

/// Two uploads see room for one, and only one gets it. The other's file goes.
#[test]
fn uploads_at_the_same_time_share_the_room() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    for i in 0..19 {
        alice.upload(&world, "text/plain", &vec![b'a' + i; 100_000]).ok();
    }
    let (one, other) = (vec![b'x'; 100_000], vec![b'y'; 100_000]);
    let mut job = Ask::upload(UPLOAD, "text/plain", &one).bearer(&alice.token).job();
    assert!(matches!(job.run(&world.server, Reads::Cached), Step::Keep));
    assert!(job.keep(&world.server));
    assert!(alice.file(&world, &cid_of(&one)).exists());
    alice.upload(&world, "text/plain", &other).ok();
    world.finish(&mut job, Reads::Cached).is(400, "TooManyBlobs", TOO_MANY);
    assert!(!alice.file(&world, &cid_of(&one)).exists() && alice.file(&world, &cid_of(&other)).exists());
    assert_eq!(staged(&world, &alice), (20, 2_000_000, 20));
}

/// The same with the other one's batch between the last look and the submit.
#[test]
fn an_upload_that_comes_first_takes_the_room() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    for i in 0..19 {
        alice.upload(&world, "text/plain", &vec![b'a' + i; 100_000]).ok();
    }
    let (one, other) = (vec![b'x'; 100_000], vec![b'y'; 100_000]);
    let mut second = Ask::upload(UPLOAD, "text/plain", &other).bearer(&alice.token).job();
    assert!(matches!(second.run(&world.server, Reads::Cached), Step::Keep));
    assert!(second.keep(&world.server));
    let server = world.server.clone();
    world.server.store.standin_meanwhile(Box::new(move || {
        assert!(matches!(second.run(&server, Reads::Cached), Step::Commit(..)));
    }));
    alice.upload(&world, "text/plain", &one).is(400, "TooManyBlobs", TOO_MANY);
    assert!(!alice.file(&world, &cid_of(&one)).exists() && alice.file(&world, &cid_of(&other)).exists());
    assert_eq!(staged(&world, &alice), (20, 2_000_000, 20));
}

/// What all blobs of the account take, as its row says.
pub fn all(world: &World, owner: &Owner) -> i64 {
    let Some(row) = owner.view(world).meta(b"b/").unwrap() else { return 0 };
    match cbor::decode(&row, &cbor::Limits::RECORD).unwrap_or_else(|_| panic!("a broken row")).get("all") {
        Some(Value::Int(all)) => *all,
        _ => panic!("they aren't added up"),
    }
}

/// A server where the blobs of an account may take so many bytes.
pub fn world_of(most: u64) -> World {
    World::with(|config| config.account_blobs = Some(most))
}

#[track_caller]
fn is_full(reply: Reply, room: &str) {
    let message = format!(
        "This account's images, videos and other files may take {room} here, and this one doesn't fit. Delete posts that have some to make room."
    );
    reply.is(400, "AccountBlobsFull", &message);
}

#[test]
fn whoever_has_no_room_hears_how_much_there_is() {
    for (most, room) in [(3, "3 bytes"), (999_999, "999999 bytes"), (1_000_000, "1 MB"), (2_999_999, "2 MB")] {
        let world = world_of(most);
        let alice = Owner::new(&world, "alice");
        is_full(alice.upload(&world, "text/plain", &some(1, most as usize + 1)), room);
    }
}

/// Bytes of this length that no other number has.
fn some(number: u8, length: usize) -> Vec<u8> {
    let mut bytes = vec![b'a'; length];
    bytes[0] = b'A' + number;
    bytes
}

#[test]
fn an_accounts_blobs_have_only_so_much_room() {
    let world = world_of(250_000);
    let (alice, bob) = (Owner::new(&world, "alice"), Owner::new(&world, "bob"));
    // One that records name and one that waits for its record
    let named = some(0, 100_000);
    alice.upload(&world, "text/plain", &named).ok();
    write(&world, &alice, "a", &[(cid_of(&named), 100_000)]).ok();
    alice.upload(&world, "text/plain", &some(1, 100_000)).ok();
    assert_eq!((all(&world, &alice), staged(&world, &alice).1), (200_000, 100_000));
    is_full(alice.upload(&world, "text/plain", &some(2, 50_001)), "250000 bytes");
    let refused = cid_of(&some(2, 50_001));
    assert!(alice.row(&world, &refused).is_none() && !alice.file(&world, &refused).exists());
    // To the last byte
    alice.upload(&world, "text/plain", &some(2, 50_000)).ok();
    is_full(alice.upload(&world, "text/plain", b"!"), "250000 bytes");
    // What is there may come again, and other records may name it. It takes its room once.
    alice.upload(&world, "text/plain", &named).ok();
    alice.upload(&world, "text/plain", &some(1, 100_000)).ok();
    write(&world, &alice, "b", &[(cid_of(&named), 100_000), (cid_of(&some(1, 100_000)), 100_000)]).ok();
    assert_eq!((all(&world, &alice), staged(&world, &alice).1), (250_000, 50_000));
    // Others have their own room, and an import doesn't go around it.
    bob.upload(&world, "text/plain", &named).ok();
    alice.use_blob(&world, &cid_of(b"imported"), "test.a.record/c", alice.head(&world).rev);
    is_full(alice.upload(&world, "text/plain", b"imported"), "250000 bytes");
    bob.use_blob(&world, &cid_of(b"imported"), "test.a.record/c", bob.head(&world).rev);
    bob.upload(&world, "text/plain", b"imported").ok();
    assert_eq!((all(&world, &bob), staged(&world, &bob).1), (100_008, 100_000));

    let world = World::with(|config| (config.account_blobs, config.blob_limit) = (Some(2_000_000), 3_000_000));
    let alice = Owner::new(&world, "alice");
    is_full(alice.upload(&world, "text/plain", &some(0, 2_000_001)), "2 MB");
    // Without a limit there is none, but it is counted, so that one can be set later.
    let world = World::with(|config| config.blob_limit = 3_000_000);
    let alice = Owner::new(&world, "alice");
    alice.upload(&world, "text/plain", &some(0, 2_000_001)).ok();
    assert_eq!(all(&world, &alice), 2_000_001);
}

/// Twenty uploads, each of which would fit alone, have their files before one of them has its row. Then each second one commits between
/// the last look of the one before it and its submit.
#[test]
fn twenty_uploads_at_once_share_what_an_account_may_have() {
    let world = world_of(550_000);
    let alice = Owner::new(&world, "alice");
    let mut jobs: Vec<_> = (0..20).map(|i| Ask::upload(UPLOAD, "text/plain", &some(i, 100_000)).bearer(&alice.token).job()).collect();
    for job in &mut jobs {
        assert!(matches!(job.run(&world.server, Reads::Cached), Step::Keep));
        assert!(job.keep(&world.server));
    }
    let mut fitted = 0;
    while let Some(mut first) = jobs.pop() {
        let mut second = jobs.pop().unwrap();
        let server = world.server.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        world.server.store.standin_meanwhile(Box::new(move || {
            let fits = matches!(second.run(&server, Reads::Cached), Step::Commit(..));
            second.clean(&server);
            sender.send(fits).unwrap();
        }));
        let reply = world.finish(&mut first, Reads::Cached);
        if reply.status == 200 {
            fitted += 1;
        } else {
            is_full(reply, "550000 bytes");
        }
        // It never came to a submit if there was no room.
        fitted += receiver.try_recv().unwrap_or(false) as i32;
        if fitted >= 5 {
            for mut job in jobs.drain(..) {
                is_full(world.finish(&mut job, Reads::Cached), "550000 bytes");
            }
        }
    }
    assert_eq!((fitted, all(&world, &alice)), (5, 500_000));
    let files = std::fs::read_dir(world.server.config.blobs.join(alice.number.to_string())).unwrap().count();
    assert_eq!(files, 5);
}

/// All ways in which a blob goes make room again, each for the blob that it was, and once.
#[test]
fn blobs_that_go_make_room() {
    let world = world_of(300_000);
    let alice = Owner::new(&world, "alice");
    let ask = |method: &str, body: String| world.ask(&Ask::post(&format!("com.atproto.repo.{method}"), &body).bearer(&alice.token)).ok();
    let delete = |rkey: &str| ask("deleteRecord", format!(r#"{{"repo":"{}","collection":"test.a.record","rkey":"{rkey}"}}"#, alice.did));
    let blob = |number: u8| (cid_of(&some(number, 100_000)), 100_000);
    for i in 0..3 {
        alice.upload(&world, "text/plain", &some(i, 100_000)).ok();
    }
    write(&world, &alice, "a", &[blob(0)]).ok();
    write(&world, &alice, "b", &[blob(0), blob(1)]).ok();
    // Another record still has it.
    delete("a");
    assert_eq!(all(&world, &alice), 300_000);
    is_full(alice.upload(&world, "text/plain", b"!"), "300000 bytes");
    delete("b");
    assert_eq!((all(&world, &alice), staged(&world, &alice)), (100_000, (1, 100_000, 1)));
    // Deleting it once more, or a record without a blob, changes nothing.
    delete("b");
    write(&world, &alice, "c", &[]).ok();
    delete("c");
    assert_eq!(all(&world, &alice), 100_000);

    // A record in the place of another, and in the same commit one that is new
    alice.upload(&world, "text/plain", &some(3, 100_000)).ok();
    write(&world, &alice, "d", &[blob(3)]).ok();
    alice.upload(&world, "text/plain", &some(4, 60_000)).ok();
    let link = cid_of(&some(4, 60_000)).to_text();
    let file = format!(r#"{{"$type":"blob","ref":{{"$link":"{link}"}},"mimeType":"text/plain","size":60000}}"#);
    let record = format!(r#"{{"$type":"test.a.record","files":[{file}]}}"#);
    ask("putRecord", format!(r#"{{"repo":"{}","collection":"test.a.record","rkey":"d","record":{record}}}"#, alice.did));
    assert_eq!((all(&world, &alice), staged(&world, &alice)), (160_000, (1, 100_000, 1)));

    // Several in one commit, one of them twice
    write(&world, &alice, "e", &[blob(2), (cid_of(&some(4, 60_000)), 60_000)]).ok();
    let writes = ["d", "e"].map(|rkey| format!(r#"{{"$type":"com.atproto.repo.applyWrites#delete","collection":"test.a.record","rkey":"{rkey}"}}"#));
    ask("applyWrites", format!(r#"{{"repo":"{}","writes":[{}]}}"#, alice.did, writes.join(",")));
    assert_eq!(all(&world, &alice), 0);
    // The row goes with the last one.
    assert!(alice.view(&world).meta(b"b/").unwrap().is_none());

    // Those that no record named in time, also one that is taken down
    alice.upload(&world, "text/plain", &some(5, 100_000)).ok();
    alice.upload(&world, "text/plain", &some(6, 70_000)).ok();
    world.ask(&take(&alice.did, &cid_of(&some(6, 70_000)).to_text(), DOWN)).ok();
    assert_eq!((all(&world, &alice), staged(&world, &alice)), (170_000, (2, 170_000, 2)));
    server::sweep_staged(&world.server, now_ms() + 7 * HOUR, &|_| {});
    assert_eq!((all(&world, &alice), staged(&world, &alice)), (0, (0, 0, 0)));
}

/// The last record of a blob goes while an import's upload of it brings the row. Whoever comes second counts it.
#[test]
fn a_blob_that_comes_while_its_record_goes_is_counted_right() {
    let world = world_of(300_000);
    let alice = Owner::new(&world, "alice");
    let bytes = some(0, 100_000);
    alice.upload(&world, "text/plain", &bytes).ok();
    write(&world, &alice, "a", &[(cid_of(&bytes), 100_000)]).ok();
    // As after an import: the record is there and its blob isn't.
    alice.meta(&world, &row_key(&cid_of(&bytes)), None);
    alice.meta(&world, b"b/", None);
    let mut upload = Ask::upload(UPLOAD, "text/plain", &bytes).bearer(&alice.token).job();
    assert!(matches!(upload.run(&world.server, Reads::Cached), Step::Keep));
    assert!(upload.keep(&world.server));
    let server = world.server.clone();
    world.server.store.standin_meanwhile(Box::new(move || {
        assert!(matches!(upload.run(&server, Reads::Cached), Step::Commit(..)));
    }));
    let body = format!(r#"{{"repo":"{}","collection":"test.a.record","rkey":"a"}}"#, alice.did);
    world.ask(&Ask::post("com.atproto.repo.deleteRecord", &body).bearer(&alice.token)).ok();
    assert!(alice.row(&world, &cid_of(&bytes)).is_none() && !alice.file(&world, &cid_of(&bytes)).exists());
    assert_eq!(all(&world, &alice), 0);
}

/// The same with the deletion between the upload's last look and its submit. If nothing names the blob any more, it waits for a record like any other, and goes after six
/// hours. If something does, it is that record's.
#[test]
fn a_blob_whose_record_goes_first_waits_for_another() {
    for others in [0, 1] {
        let world = world_of(300_000);
        let alice = Owner::new(&world, "alice");
        let bytes = some(0, 100_000);
        alice.upload(&world, "text/plain", &bytes).ok();
        for rkey in &["a", "b"][..1 + others] {
            write(&world, &alice, rkey, &[(cid_of(&bytes), 100_000)]).ok();
        }
        // As after an import: the records are there and their blob isn't.
        alice.meta(&world, &row_key(&cid_of(&bytes)), None);
        alice.meta(&world, b"b/", None);
        let body = format!(r#"{{"repo":"{}","collection":"test.a.record","rkey":"a"}}"#, alice.did);
        let mut delete = Ask::post("com.atproto.repo.deleteRecord", &body).bearer(&alice.token).job();
        let server = world.server.clone();
        world.server.store.standin_meanwhile(Box::new(move || {
            assert!(matches!(delete.run(&server, Reads::Wait), Step::Commit(..)));
        }));
        alice.upload(&world, "text/plain", &bytes).ok();
        assert_eq!(alice.row(&world, &cid_of(&bytes)).unwrap().get("temporary").is_some(), others == 0);
        assert_eq!(staged(&world, &alice), if others == 0 { (1, 100_000, 1) } else { (0, 0, 0) });
        assert_eq!(all(&world, &alice), 100_000);
    }
}

/// Data from before the bytes were counted: they are added up once, on a thread that may wait if there are many, and never again.
#[test]
fn blobs_from_before_are_added_up_once() {
    let world = world_of(1_000_000);
    let (alice, bob) = (Owner::new(&world, "alice"), Owner::new(&world, "bob"));
    let used = |owner: &Owner, name: &str, size: u64| {
        owner.write_row(&world, &cid_of(name.as_bytes()), "text/plain", size, None);
        owner.use_blob(&world, &cid_of(name.as_bytes()), "test.a.record/a", owner.head(&world).rev);
    };
    for i in 0..250 {
        used(&alice, &i.to_string(), 3_000);
    }
    // What is left of one that is taken down takes nothing.
    let left = server::Blob { mime: "text/plain".into(), size: 7_000, is_temporary: false, by: None, created: 1, takedown: Some("bad".into()), is_gone: true };
    alice.meta(&world, &row_key(&cid_of(b"left")), Some(left.write()));
    // Nor does one whose takedown an older program has ended.
    let ended = server::Blob { created: 0, takedown: None, is_gone: false, ..left };
    alice.meta(&world, &row_key(&cid_of(b"ended")), Some(ended.write()));
    let upload = |owner: &Owner, bytes: &[u8]| Ask::upload(UPLOAD, "text/plain", bytes).bearer(&owner.token);
    let mut job = upload(&alice, b"one").job();
    assert!(matches!(job.run(&world.server, Reads::Cached), Step::Cold));
    world.finish(&mut job, Reads::Wait).ok();
    assert_eq!(all(&world, &alice), 750_003);
    // Rows that nobody counted show whether an upload looks at all of them.
    for i in 250..500 {
        used(&alice, &i.to_string(), 3_000);
    }
    let mut job = upload(&alice, b"another").job();
    assert!(matches!(job.run(&world.server, Reads::Cached), Step::Keep));
    world.finish(&mut job, Reads::Cached).ok();
    assert_eq!(all(&world, &alice), 750_010);
    // The row that counted only the uploads without a record is from then too.
    world.ask(&upload(&bob, b"wait")).ok();
    used(&bob, "old", 5_000);
    let mut row = Vec::new();
    cbor::encode(&cbor::map(vec![("count".to_string(), Value::Int(1)), ("bytes".to_string(), Value::Int(4))]).unwrap(), &mut row);
    bob.meta(&world, b"b/", Some(row));
    world.ask(&upload(&bob, b"new")).ok();
    assert_eq!((all(&world, &bob), staged(&world, &bob).0), (5_007, 2));
}

#[test]
fn an_upload_that_fails_leaves_no_file() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let cid = cid_of(b"hello");
    world.server.store.standin_conflicts(1000);
    assert_eq!(alice.upload(&world, "text/plain", b"hello").status, 503);
    world.server.store.standin_conflicts(0);
    assert!(alice.row(&world, &cid).is_none() && !alice.file(&world, &cid).exists());
    // Unless it is an earlier one's. And so many others may come first, as whoever moves an account sends many at once.
    world.server.store.standin_conflicts(40);
    alice.upload(&world, "text/plain", b"hello").ok();
    next_ms();
    world.server.store.standin_conflicts(1000);
    assert_eq!(alice.upload(&world, "text/plain", b"hello").status, 503);
    world.server.store.standin_conflicts(0);
    assert!(alice.row(&world, &cid).is_some() && alice.file(&world, &cid).exists());
}

#[test]
fn an_upload_leaves_room_on_the_disk() {
    let world = World::with(|config| config.keep_free = u64::MAX);
    let alice = Owner::new(&world, "alice");
    alice.upload(&world, "text/plain", b"hello").is(503, "NotEnoughResources", "Not Enough Resources");
    assert!(!alice.file(&world, &cid_of(b"hello")).exists() && alice.row(&world, &cid_of(b"hello")).is_none());
    // One byte less than all that there may be on any disk
    let world = World::with(|config| config.keep_free = 1);
    Owner::new(&world, "alice").upload(&world, "text/plain", b"hello").ok();
    // A folder that isn't there says nothing about the disk: it may have gone with its account a moment ago, and whoever writes there finds that out. A name that leads
    // nowhere is such a folder, as nobody can make one there either.
    let blobs = &world.server.config.blobs;
    std::fs::remove_dir_all(blobs).unwrap();
    std::os::unix::fs::symlink("nowhere", blobs).unwrap();
    assert!(world.server.files.has_room(1) && !blobs.is_dir());
}

const HOUR: u64 = 60 * 60 * 1000;

#[test]
fn an_upload_without_a_record_goes_after_six_hours() {
    let world = World::new();
    let (alice, bob, carol) = (Owner::new(&world, "alice"), Owner::new(&world, "bob"), Owner::new(&world, "carol"));
    let began = now_ms();
    for bytes in [b"left".as_slice(), b"named", b"again", b"imported", b"bad"] {
        alice.upload(&world, "text/plain", bytes).ok();
    }
    bob.upload(&world, "text/plain", b"left").ok();
    carol.upload(&world, "text/plain", b"left").ok();
    let ended = now_ms();
    write(&world, &alice, "a", &[(cid_of(b"named"), 5)]).ok();
    alice.use_blob(&world, &cid_of(b"imported"), "test.a.record/b", alice.head(&world).rev);
    let mut row = alice.row(&world, &cid_of(b"bad")).unwrap();
    let Value::Map(members) = &mut row else { panic!("no map") };
    members.push(("takedown".to_string(), Value::Text("why".into())));
    let mut bytes = Vec::new();
    cbor::encode(&cbor::map(members.clone()).unwrap(), &mut bytes);
    alice.meta(&world, &row_key(&cid_of(b"bad")), Some(bytes));
    let sweep = |now: u64| {
        let synced = std::cell::Cell::new(0);
        server::sweep_staged(&world.server, now, &|_| synced.set(synced.get() + 1));
        synced.get()
    };
    assert_eq!(staged(&world, &alice), (4, 4 + 5 + 8 + 3, 6));
    assert_eq!(sweep(began + 6 * HOUR - 1), 0);
    assert_eq!(staged(&world, &alice).2, 6);
    // This one starts anew.
    while now_ms() <= ended + 1 {
        std::thread::sleep(Duration::from_millis(1));
    }
    alice.upload(&world, "text/plain", b"again").ok();
    let mut batch = batch();
    batch.deletions.push(carol.number);
    world.server.store.submit(batch).unwrap();
    // Two of alice's and bob's one, each once it is on disk that their rows are gone, or say that their files are.
    assert_eq!(sweep(ended + 6 * HOUR), 3);
    for owner in [&alice, &bob] {
        assert!(owner.row(&world, &cid_of(b"left")).is_none() && !owner.file(&world, &cid_of(b"left")).exists());
    }
    for bytes in [b"named".as_slice(), b"again", b"imported"] {
        assert!(alice.row(&world, &cid_of(bytes)).is_some() && alice.file(&world, &cid_of(bytes)).exists());
    }
    let bad = alice.row(&world, &cid_of(b"bad")).unwrap();
    assert!(bad.get("takedown").is_some() && bad.get("gone").is_some() && !alice.file(&world, &cid_of(b"bad")).exists());
    assert!(bad.get("temporary").is_none(), "an import that names it would count it as one that waited");
    assert_eq!((staged(&world, &alice), staged(&world, &bob)), ((1, 5, 1), (0, 0, 1)));
    assert_eq!(sweep(now_ms() + 6 * HOUR), 1);
    assert_eq!(staged(&world, &alice), (0, 0, 0));
    alice.upload(&world, "text/plain", b"left").ok();
}

/// A record that names the blob while the sweep looks at it
#[test]
fn a_record_that_comes_first_keeps_its_upload() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    alice.upload(&world, "text/plain", b"hello").ok();
    let (server, cid) = (world.server.clone(), cid_of(b"hello"));
    let body = format!(
        r#"{{"repo":"{}","collection":"test.a.record","rkey":"a","record":{{"$type":"test.a.record","file":{{"$type":"blob","ref":{{"$link":"{}"}},"mimeType":"text/plain","size":5}}}}}}"#,
        alice.did,
        cid.to_text()
    );
    let mut job = Ask::post("com.atproto.repo.createRecord", &body).bearer(&alice.token).job();
    world.server.store.standin_meanwhile(Box::new(move || {
        assert!(matches!(job.run(&server, Reads::Wait), Step::Commit(..)));
    }));
    server::sweep_staged(&world.server, now_ms() + 7 * HOUR, &|_| panic!("nothing is deleted"));
    world.ask(&alice.get_blob(&cid.to_text())).ok();
    assert_eq!(staged(&world, &alice), (0, 0, 0));
}

/// It is taken down while the sweep looks at it, and then nobody may bring it back.
#[test]
fn a_takedown_that_comes_first_counts() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let cid = cid_of(b"hello");
    alice.upload(&world, "text/plain", b"hello").ok();
    let server = world.server.clone();
    let body = format!(
        r#"{{"subject":{{"$type":"com.atproto.admin.defs#repoBlobRef","did":"{}","cid":"{}"}},"takedown":{{"applied":true}}}}"#,
        alice.did,
        cid.to_text()
    );
    let mut job = Ask::post("com.atproto.admin.updateSubjectStatus", &body).admin().job();
    world.server.store.standin_meanwhile(Box::new(move || {
        assert!(matches!(job.run(&server, Reads::Wait), Step::Commit(..)));
    }));
    server::sweep_staged(&world.server, now_ms() + 7 * HOUR, &|_| {});
    alice.upload(&world, "text/plain", b"hello").is(400, "InvalidRequest", TAKEN_DOWN);
    assert_eq!(staged(&world, &alice), (0, 0, 0));
}

const TAKEN_DOWN: &str = "Blob has been takendown, cannot re-upload";

/// Somebody whose blob is taken down, and who then deletes the record that named it.
struct Bad {
    world: World,
    alice: Owner,
    cid: Cid,
}

impl Bad {
    const BYTES: &'static [u8] = b"a bad picture";

    fn new() -> Bad {
        // There is no room for a second one.
        let world = world_of(Bad::BYTES.len() as u64);
        let alice = Owner::new(&world, "alice");
        let bad = Bad { world, alice, cid: cid_of(Bad::BYTES) };
        bad.upload().ok();
        bad.post("a").ok();
        bad.order(DOWN);
        bad.upload().is(400, "InvalidRequest", TAKEN_DOWN);
        bad
    }

    #[track_caller]
    fn upload(&self) -> Reply {
        self.alice.upload(&self.world, "text/plain", Bad::BYTES)
    }

    #[track_caller]
    fn post(&self, rkey: &str) -> Reply {
        write(&self.world, &self.alice, rkey, &[(self.cid, Bad::BYTES.len())])
    }

    #[track_caller]
    fn order(&self, what: &str) {
        self.world.ask(&take(&self.alice.did, &self.cid.to_text(), what)).ok();
    }

    fn status(&self) -> Reply {
        self.world.ask(&Ask::get("com.atproto.admin.getSubjectStatus", &format!("did={}&blob={}", self.alice.did, self.cid.to_text())).admin())
    }

    fn read(&self) -> Reply {
        self.world.ask(&self.alice.get_blob(&self.cid.to_text()))
    }

    fn delete(&self) -> Job {
        let body = format!(r#"{{"repo":"{}","collection":"test.a.record","rkey":"a"}}"#, self.alice.did);
        Ask::post("com.atproto.repo.deleteRecord", &body).bearer(&self.alice.token).job()
    }

    /// There is the takedown and nothing else.
    #[track_caller]
    fn is_left(&self) {
        assert!(!self.alice.file(&self.world, &self.cid).exists());
        assert_eq!((all(&self.world, &self.alice), staged(&self.world, &self.alice)), (0, (0, 0, 0)));
        self.upload().is(400, "InvalidRequest", TAKEN_DOWN);
        self.post("b").is(400, "BlobNotFound", &format!("Could not find blob: {}", self.cid.to_text()));
        self.read().is(400, "BlobNotFound", "Blob not found");
        assert_eq!(self.status().ok().at("takedown/applied"), "true");
        assert!(!self.alice.file(&self.world, &self.cid).exists());
    }
}

/// Whoever deletes the post and uploads the same picture again doesn't make it public again.
#[test]
fn a_takedown_outlives_the_post() {
    let bad = Bad::new();
    bad.world.finish(&mut bad.delete(), Reads::Cached).ok();
    bad.is_left();
    // It takes none of the room that the account has.
    bad.alice.upload(&bad.world, "text/plain", b"a new picture").ok();
    server::sweep_staged(&bad.world.server, now_ms() + 7 * HOUR, &|_| {});
    // A moderator can still say why.
    bad.order(&DOWN.replace("case 7", "case 8"));
    assert_eq!(bad.status().ok().at("takedown/ref"), "case 8");
    bad.is_left();
    // Nobody else is concerned.
    let bob = Owner::new(&bad.world, "bob");
    bob.upload(&bad.world, "text/plain", Bad::BYTES).ok();
}

#[test]
fn a_takedown_that_ends_after_the_post_is_gone() {
    let bad = Bad::new();
    bad.world.finish(&mut bad.delete(), Reads::Cached).ok();
    bad.order(UP);
    // As if the blob had never been here
    bad.status().is(400, "NotFound", "Subject not found");
    assert!(bad.alice.row(&bad.world, &bad.cid).is_none());
    bad.post("b").is(400, "BlobNotFound", &format!("Could not find blob: {}", bad.cid.to_text()));
    bad.upload().ok();
    assert_eq!((all(&bad.world, &bad.alice), staged(&bad.world, &bad.alice)), (13, (1, 13, 1)));
    bad.post("b").ok();
    assert_eq!(bad.read().ok().text().as_bytes(), Bad::BYTES);
    assert_eq!((all(&bad.world, &bad.alice), staged(&bad.world, &bad.alice)), (13, (0, 0, 0)));
}

/// The file goes after the batch, and meanwhile the takedown may end and the same blob may come again.
#[test]
fn a_file_that_is_needed_again_before_it_goes() {
    let bad = Bad::new();
    let mut job = bad.delete();
    assert!(matches!(job.run(&bad.world.server, Reads::Cached), Step::Commit(..)));
    bad.order(UP);
    bad.upload().ok();
    job.clean(&bad.world.server);
    bad.post("b").ok();
    assert_eq!(bad.read().ok().text().as_bytes(), Bad::BYTES);
}

/// The upload of a second one has written its file when the first is taken down and goes.
#[test]
fn an_upload_that_began_before_the_takedown() {
    let bad = Bad::new();
    bad.order(UP);
    let mut upload = Ask::upload(UPLOAD, "text/plain", Bad::BYTES).bearer(&bad.alice.token).job();
    assert!(matches!(upload.run(&bad.world.server, Reads::Cached), Step::Keep));
    bad.order(DOWN);
    bad.world.finish(&mut bad.delete(), Reads::Cached).ok();
    assert!(upload.keep(&bad.world.server));
    assert!(bad.alice.file(&bad.world, &bad.cid).exists());
    bad.world.finish(&mut upload, Reads::Cached).is(400, "InvalidRequest", TAKEN_DOWN);
    drop(upload);
    bad.is_left();
}

/// The row says since when a blob waits for its record, and not a note.
#[test]
fn a_note_that_is_out_of_date_ends_nothing() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let cid = cid_of(b"hello");
    let before = now_ms();
    alice.upload(&world, "text/plain", b"hello").ok();
    let mut batch = batch();
    let old = before - HOUR;
    batch.meta.push((0, format!("b/{old:016x}/{}/{}", alice.number, cid.to_text()).into_bytes(), Some(Vec::new())));
    // Of an account that there isn't, and one that isn't a note
    batch.meta.push((0, format!("b/{old:016x}/999/{}", cid.to_text()).into_bytes(), Some(Vec::new())));
    batch.meta.push((0, b"b/0/x".to_vec(), Some(Vec::new())));
    world.server.store.submit(batch).unwrap();
    // For the notes the time is over, and for the row it nearly is.
    server::sweep_staged(&world.server, before + 6 * HOUR - 1, &|_| panic!("nothing is deleted"));
    assert_eq!(staged(&world, &alice), (1, 5, 2));
    assert!(alice.file(&world, &cid).exists());
}

#[test]
fn a_blob_that_is_taken_down_stays_so() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let cid = cid_of(b"hello");
    alice.upload(&world, "text/plain", b"hello").ok();
    alice.use_blob(&world, &cid, "test.a.record/a", alice.head(&world).rev);
    alice.write_row(&world, &cid, "text/plain", 5, Some("bad"));
    let row = alice.view(&world).meta(&row_key(&cid)).unwrap();
    let refused = alice.upload(&world, "text/plain", b"hello");
    refused.is(400, "InvalidRequest", "Blob has been takendown, cannot re-upload");
    assert_eq!(alice.view(&world).meta(&row_key(&cid)).unwrap(), row);
    world.ask(&alice.get_blob(&cid.to_text())).is(400, "InvalidRequest", "Blob not found");
}

#[test]
fn others_may_come_first() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    world.server.store.standin_conflicts(3);
    world.server.store.standin_cold(alice.number);
    alice.upload(&world, "text/plain", b"hello").ok();
    assert!(alice.row(&world, &cid_of(b"hello")).is_some());
    world.server.store.standin_full(true);
    alice.upload(&world, "text/plain", b"full").is(503, "NotEnoughResources", "Not Enough Resources");
}

/// Another upload of the same in the same millisecond would change nothing.
pub fn next_ms() {
    let now = now_ms();
    while now_ms() == now {}
}

/// What a run has read is still so when its batch comes in, or it runs again.
#[test]
fn what_changes_right_before_the_batch_counts() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let cid = cid_of(b"hello");
    let submit = |fill: Box<dyn FnOnce(&mut store::Batch) + Send>| {
        let server = world.server.clone();
        world.server.store.standin_meanwhile(Box::new(move || {
            let mut batch = batch();
            fill(&mut batch);
            server.store.submit(batch).unwrap();
        }));
    };
    let number = alice.number;
    // It is taken down, and an upload doesn't put it back.
    alice.write_row(&world, &cid, "a/b", 5, Some("bad"));
    let row = alice.view(&world).meta(&row_key(&cid)).unwrap();
    // One that waits for a record is written anew by an upload, as it stays longer then.
    alice.meta(&world, &row_key(&cid), None);
    alice.upload(&world, "a/b", b"hello").ok();
    next_ms();
    let key = row_key(&cid);
    submit(Box::new(move |batch| batch.meta.push((number, key, row))));
    alice.upload(&world, "a/b", b"hello").is(400, "InvalidRequest", "Blob has been takendown, cannot re-upload");
    assert!(alice.row(&world, &cid).unwrap().get("takedown").is_some());
    // The account is: its row changes, and then it may not upload.
    let other = cid_of(b"other");
    let before = alice.view(&world).meta(b"a/").unwrap().unwrap();
    alice.take_down(&world);
    let after = alice.view(&world).meta(b"a/").unwrap();
    alice.meta(&world, b"a/", Some(before));
    submit(Box::new(move |batch| batch.meta.push((number, b"a/".to_vec(), after))));
    assert_ne!(alice.upload(&world, "a/b", b"other").status, 200);
    assert!(alice.row(&world, &other).is_none());
}

#[test]
fn without_a_file_there_is_no_row() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    // Where the folder should be there is a file.
    std::fs::write(&world.server.config.blobs, b"").unwrap();
    alice.upload(&world, "text/plain", b"hello").is(503, "NotEnoughResources", "Not Enough Resources");
    assert!(alice.row(&world, &cid_of(b"hello")).is_none());
    std::fs::remove_file(&world.server.config.blobs).unwrap();
    alice.upload(&world, "text/plain", b"hello").ok();
    assert!(alice.file(&world, &cid_of(b"hello")).exists());
}

/// The folder of an account that is deleted goes while an upload writes there. That is no trouble with the disk, and whoever uploads hears that the account is gone. While the
/// account is there it is trouble.
#[test]
fn an_upload_into_a_folder_that_goes() {
    for is_deleted in [false, true] {
        let world = World::new();
        let alice = Owner::new(&world, "alice");
        // A folder that is there, and nothing can be made in it any more: the kernel's name for one that was removed while somebody has it open.
        let blobs = &world.server.config.blobs;
        let gone = blobs.join("gone");
        std::fs::create_dir_all(&gone).unwrap();
        let open = std::fs::File::open(&gone).unwrap();
        std::fs::remove_dir(&gone).unwrap();
        std::os::unix::fs::symlink(format!("/proc/self/fd/{}", open.as_raw_fd()), blobs.join(alice.number.to_string())).unwrap();
        let mut upload = Ask::upload(UPLOAD, "text/plain", b"hello").bearer(&alice.token).job();
        assert!(matches!(upload.run(&world.server, Reads::Cached), Step::Keep));
        if is_deleted {
            alice.delete(&world);
        }
        assert_eq!(upload.keep(&world.server), is_deleted);
        if is_deleted {
            let Step::Answer(answer) = upload.run(&world.server, Reads::Wait) else { panic!() };
            reply(answer).is(403, "AccountNotFound", "Account not found");
        }
    }
}

/// What a delete of the blob's last record does.
fn remove(world: &World, owner: &Owner, cid: &Cid) {
    owner.meta(world, &row_key(cid), None);
    world.server.files.remove(&world.server, owner.number, cid);
}

#[test]
fn a_blob_that_goes_while_it_comes_is_there_or_gone() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let cid = cid_of(b"hello");
    alice.upload(&world, "text/plain", b"hello").ok();
    let ask = Ask::upload(UPLOAD, "text/plain", b"hello").bearer(&alice.token);
    // The row is there when the upload starts, and goes right before and right after the file is written.
    for is_after in [false, true] {
        let mut job = ask.job();
        assert!(matches!(job.run(&world.server, Reads::Cached), Step::Keep));
        if !is_after {
            remove(&world, &alice, &cid);
        }
        assert!(job.keep(&world.server));
        if is_after {
            remove(&world, &alice, &cid);
        }
        assert!(alice.row(&world, &cid).is_none());
        world.finish(&mut job, Reads::Cached).ok();
        drop(job);
        assert!(alice.row(&world, &cid).is_some());
        assert_eq!(std::fs::read(alice.file(&world, &cid)).unwrap(), b"hello");
    }
    remove(&world, &alice, &cid);
    assert!(!alice.file(&world, &cid).exists());
}

#[test]
fn a_removal_holds_up_only_who_writes_the_same_file() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let (cid, other) = (cid_of(b"hello"), cid_of(b"other"));
    let files = &world.server.files;
    let long = Duration::from_secs(10);
    // Something else than the upload writes, to see when it does.
    drop(files.keep(alice.number, &cid, "x", b"before"));
    let content = || std::fs::read(alice.file(&world, &cid)).unwrap();
    std::thread::scope(|scope| {
        let mut waits = None;
        files.remove_unless(alice.number, &cid, || {
            // While this one is at it, an event loop still takes uploads, of this file too.
            let (sender, begun) = channel();
            scope.spawn(|| {
                let sender = sender;
                let mut job = Ask::upload(UPLOAD, "text/plain", b"hello").bearer(&alice.token).job();
                assert!(matches!(job.run(&world.server, Reads::Cached), Step::Keep));
                drop(files.pin(alice.number, &other));
                sender.send(job).unwrap();
            });
            let mut job = begun.recv_timeout(long).expect("an event loop waits for a removal");
            alice.upload(&world, "text/plain", b"other").ok();
            let (sender, kept) = channel();
            scope.spawn(|| {
                let sender = sender;
                assert!(job.keep(&world.server));
                sender.send(job).unwrap();
            });
            assert!(kept.recv_timeout(Duration::from_millis(100)).is_err() && content() == b"before");
            waits = Some(kept);
            false
        });
        let mut job = waits.unwrap().recv_timeout(long).expect("the upload still waits");
        assert_eq!(content(), b"hello");
        world.finish(&mut job, Reads::Cached).ok();
    });
    assert!(alice.row(&world, &cid).is_some());
    files.remove(&world.server, alice.number, &cid);
    assert_eq!(content(), b"hello");
    // Another removal of the same file waits too: if it were still at it when the first is over, an upload wouldn't know.
    std::thread::scope(|scope| {
        let (sender, second) = channel();
        files.remove_unless(alice.number, &cid, || {
            scope.spawn(|| {
                let sender = sender;
                files.remove_unless(alice.number, &cid, || sender.send(()).is_err());
            });
            assert!(second.recv_timeout(Duration::from_millis(100)).is_err());
            true
        });
        second.recv_timeout(long).expect("the second removal still waits");
    });
    assert!(!alice.file(&world, &cid).exists());
}

/// The disk may be fine again tomorrow.
#[test]
fn a_file_whose_row_cant_be_read_stays() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let cid = cid_of(b"hello");
    alice.upload(&world, "text/plain", b"hello").ok();
    alice.meta(&world, &row_key(&cid), None);
    world.server.store.standin_fail(true);
    world.server.files.remove(&world.server, alice.number, &cid);
    assert!(alice.file(&world, &cid).exists());
    world.server.store.standin_fail(false);
    world.server.files.remove(&world.server, alice.number, &cid);
    assert!(!alice.file(&world, &cid).exists());
}

#[test]
fn a_row_always_has_its_file() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let cid = cid_of(b"hello");
    let left = std::sync::atomic::AtomicU32::new(2);
    let uploads = || {
        for _ in 0..150 {
            let reply = alice.upload(&world, "text/plain", b"hello");
            // Somebody always came first.
            if reply.status != 503 {
                reply.ok();
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(uploads));
                left.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
                assert!(result.is_ok());
            });
        }
        scope.spawn(|| {
            while left.load(std::sync::atomic::Ordering::Relaxed) > 0 {
                remove(&world, &alice, &cid);
                std::thread::yield_now();
            }
        });
        // In a moment in which the store doesn't change, a row that is there has its file.
        let mut seen = 0;
        while left.load(std::sync::atomic::Ordering::Relaxed) > 0 {
            let view = alice.view(&world);
            let has_row = view.meta(&row_key(&cid)).unwrap().is_some();
            let has_file = alice.file(&world, &cid).exists();
            if has_row && alice.view(&world).version() == view.version() {
                seen += 1;
                assert!(has_file);
            }
        }
        assert!(seen > 100, "{seen}");
    });
    alice.upload(&world, "text/plain", b"hello").ok();
    assert_eq!(std::fs::read(alice.file(&world, &cid)).unwrap(), b"hello");
    // Whatever order that was in: a row without a file would have stayed without one.
    remove(&world, &alice, &cid);
    assert!(!alice.file(&world, &cid).exists());
}

fn names(folder: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> =
        std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

/// What a crash can leave behind: a file whose row wasn't written, one whose row went, and one that isn't finished.
#[test]
fn a_sweep_removes_files_without_a_row() {
    let world = World::new();
    let (alice, bob) = (Owner::new(&world, "alice"), Owner::new(&world, "bob"));
    let (kept, orphan) = (cid_of(b"kept"), cid_of(b"orphan"));
    for owner in [&alice, &bob] {
        owner.upload(&world, "text/plain", b"kept").ok();
        let files = &world.server.files;
        drop(files.keep(owner.number, &orphan, "x", b"orphan"));
    }
    // What is an orphan with one is fine with the other.
    bob.write_row(&world, &orphan, "text/plain", 6, None);
    let file = |name: &str| alice.file(&world, &kept).with_file_name(name);
    for unfinished in [&kept, &orphan, &cid_of(b"other")] {
        std::fs::write(file(&format!("{}.abc", unfinished.to_text())), b"or").unwrap();
    }
    // These aren't ours.
    let foreign = ["notes.txt", "x", "x.abc"].map(|name| name.to_string());
    for name in &foreign {
        std::fs::write(file(name), b"x").unwrap();
    }
    // One that is taken down has a row that stays, and a file only as long as a record names it.
    for (bytes, is_gone) in [(b"seen", false), (b"left", true)] {
        let row = server::Blob { mime: "a/b".into(), size: 4, is_temporary: false, by: None, created: 1, takedown: Some("bad".into()), is_gone };
        alice.meta(&world, &row_key(&cid_of(bytes)), Some(row.write()));
        drop(world.server.files.keep(alice.number, &cid_of(bytes), "x", bytes));
    }
    // It waits for rows that are only on disk.
    world.server.store.standin_cold(alice.number);
    world.server.files.sweep(&world.server.store).run();
    let mut left = foreign.to_vec();
    left.extend([kept.to_text(), cid_of(b"seen").to_text()]);
    left.sort();
    assert_eq!(names(alice.file(&world, &kept).parent().unwrap()), left);
    let mut both = [kept.to_text(), orphan.to_text()];
    both.sort();
    assert_eq!(names(bob.file(&world, &kept).parent().unwrap()), both);
}

#[test]
fn a_sweep_leaves_uploads_alone() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let (early, late, gone, orphan) = (cid_of(b"early"), cid_of(b"late"), cid_of(b"gone"), cid_of(b"orphan"));
    let files = &world.server.files;
    alice.upload(&world, "text/plain", b"gone").ok();
    drop(files.keep(alice.number, &orphan, "x", b"orphan"));
    drop(files.keep(alice.number, &late, "x", b"an old one"));
    let sweep = files.sweep(&world.server.store);
    // One is over before it comes there, one has its file but no row yet, and one is still writing.
    alice.upload(&world, "text/plain", b"early").ok();
    let mut job = Ask::upload(UPLOAD, "text/plain", b"late").bearer(&alice.token).job();
    assert!(matches!(job.run(&world.server, Reads::Cached), Step::Keep));
    assert!(job.keep(&world.server));
    let _pin = files.pin(alice.number, &cid_of(b"unfinished"));
    let unfinished = alice.file(&world, &early).with_file_name(format!("{}.abc", cid_of(b"unfinished").to_text()));
    std::fs::write(&unfinished, b"unf").unwrap();
    // A removal of its own takes an upload's file along as ever.
    alice.upload(&world, "text/plain", b"brief").ok();
    remove(&world, &alice, &cid_of(b"brief"));
    assert!(!alice.file(&world, &cid_of(b"brief")).exists());
    // This row's removal could still be lost in a crash, as far as a sweep knows. Whoever made it removes the file.
    alice.meta(&world, &row_key(&gone), None);
    sweep.run();
    assert!(!alice.file(&world, &orphan).exists());
    assert!(unfinished.exists() && alice.file(&world, &gone).exists());
    assert_eq!(std::fs::read(alice.file(&world, &early)).unwrap(), b"early");
    assert_eq!(std::fs::read(alice.file(&world, &late)).unwrap(), b"late");
    world.finish(&mut job, Reads::Cached).ok();
    assert!(alice.row(&world, &late).is_some());
    // The next one knows that row.
    files.sweep(&world.server.store).run();
    assert!(alice.file(&world, &late).exists() && !alice.file(&world, &gone).exists());
}

#[test]
fn a_server_sweeps_when_it_starts() {
    let (kept, orphan) = (cid_of(b"kept"), cid_of(b"orphan"));
    let store = store::Store::standin();
    let number = store.reserve_account();
    let mut batch = batch();
    batch.accounts.push((number, "did:web:alice.example".into()));
    batch.meta.push((number, row_key(&kept), Some(b"a row".to_vec())));
    store.submit(batch).unwrap();
    let world = World::over(store, |config| {
        let folder = config.blobs.join(number.to_string());
        std::fs::create_dir_all(&folder).unwrap();
        for cid in [&kept, &orphan] {
            std::fs::write(folder.join(cid.to_text()), b"x").unwrap();
        }
    });
    let folder = world.server.config.blobs.join(number.to_string());
    let start = std::time::Instant::now();
    while names(&folder) != [kept.to_text()] {
        assert!(start.elapsed() < Duration::from_secs(10), "{:?}", names(&folder));
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_large_upload_is_hashed_on_another_thread() {
    let world = World::with(|config| config.blob_limit = 10 << 20);
    let alice = Owner::new(&world, "alice");
    let bytes = vec![5; 5 << 20];
    let mut job = Ask::upload(UPLOAD, "a/b", &bytes).bearer(&alice.token).job();
    assert!(matches!(job.run(&world.server, Reads::Cached), Step::Cold));
    assert!(matches!(job.run(&world.server, Reads::Wait), Step::Keep));
    assert!(job.keep(&world.server));
    let cid = cid_of(&bytes);
    assert_eq!(world.finish(&mut job, Reads::Cached).ok().text(), answer(&cid, "a/b", 5 << 20));
    assert!(std::fs::read(alice.file(&world, &cid)).unwrap() == bytes);
}

// ---- Downloads

/// The same request as a HEAD
fn head(ask: &Ask) -> Job {
    let mut headers = Headers::new();
    for (name, value) in &ask.headers {
        headers.add(name, value);
    }
    let path = format!("/xrpc/{}", ask.nsid);
    let head = Head {
        method: Method::Head,
        target: path.clone(),
        path,
        query: ask.query.clone(),
        headers,
        peer: "127.0.0.1:1234".parse().unwrap(),
        client: Some(ask.client()),
        upgrades: false,
        note: OnceLock::new(),
    };
    Job::new(Asked { route: find_route(&ask.nsid).unwrap(), head, body: Sent::Whole(Vec::new()), client: ask.client() })
}

#[track_caller]
fn is_safe(reply: &Reply, mime: &str, cid: &Cid, size: usize) {
    assert_eq!(reply.status, 200, "{}", reply.text());
    let headers = [
        ("content-type", mime.to_string()),
        ("content-length", size.to_string()),
        ("x-content-type-options", "nosniff".to_string()),
        ("content-disposition", format!("attachment; filename=\"{}\"", cid.to_text())),
        ("content-security-policy", "default-src 'none'; sandbox".to_string()),
        ("cache-control", "private, no-transform".to_string()),
    ];
    for (name, value) in headers {
        assert_eq!(reply.headers.get(name), Some(value.as_str()), "{name}");
    }
}

#[test]
fn a_blob_that_a_record_names_can_be_read() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let bob = Owner::new(&world, "bob");
    let bytes = b"<html><script>alert(1)</script>";
    let cid = cid_of(bytes);
    let ask = alice.get_blob(&cid.to_text());
    world.ask(&ask).is(400, "BlobNotFound", "Blob not found");
    alice.upload(&world, "text/html", bytes).ok();
    // Not even its owner reads one that no record names, nor by a name that only starts like it.
    alice.use_blob(&world, &cid_of(b"other"), "test.a.record/a", alice.head(&world).rev);
    for ask in [ask.clone(), ask.clone().bearer(&alice.token), ask.clone().admin()] {
        world.ask(&ask).is(400, "BlobNotFound", "Blob not found");
    }
    alice.use_blob(&world, &cid, "test.a.record/a", alice.head(&world).rev);
    for is_cold in [false, true] {
        if is_cold {
            world.server.store.standin_cold(alice.number);
        }
        // Only a run that may wait opens the file.
        let (response, reads) = raw(&world, &ask);
        assert!(reads == Reads::Wait && matches!(response.body, Body::File { .. }));
        let read = reply(response);
        is_safe(&read, "text/html; charset=utf-8", &cid, bytes.len());
        assert_eq!(read.body, bytes);
    }
    // It is alice's.
    world.ask(&bob.get_blob(&cid.to_text())).is(400, "BlobNotFound", "Blob not found");
}

#[test]
fn head_reads_no_file() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let cid = cid_of(b"hello");
    alice.use_blob(&world, &cid, "test.a.record/a", alice.head(&world).rev);
    let ask = alice.get_blob(&cid.to_text());
    world.finish(&mut head(&ask), Reads::Cached).is(400, "InvalidRequest", "Blob not found");
    // There is only a row.
    alice.write_row(&world, &cid, "image/png", 5, None);
    let mut job = head(&ask);
    let Step::Answer(response) = job.run(&world.server, Reads::Cached) else { panic!("it needs something") };
    assert!(matches!(response.body, Body::Empty));
    is_safe(&reply(response), "image/png", &cid, 5);
}

#[test]
fn what_is_missing_isnt_found() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let cid = cid_of(b"hello");
    let ask = alice.get_blob(&cid.to_text());
    alice.use_blob(&world, &cid, "test.a.record/a", alice.head(&world).rev);
    // No row, as after an import, and then no file
    world.ask(&ask).is(400, "InvalidRequest", "Blob not found");
    alice.write_row(&world, &cid, "text/plain", 5, None);
    world.ask(&ask).is(400, "InvalidRequest", "Blob not found");
    // A file of another size would leave the client waiting.
    let file = alice.file(&world, &cid);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, b"hell").unwrap();
    world.ask(&ask).is(500, "InternalServerError", "Internal Server Error");
    std::fs::write(&file, b"hello").unwrap();
    assert_eq!(world.ask(&ask).ok().body, b"hello");
    // A CID that is none of a blob
    let foreign = "QmdfTbBqBPQ7VNxZEYEj14VmRuZBkqFbiwReogJgS1zR1n";
    world.ask(&alice.get_blob(foreign)).is(400, "BlobNotFound", "Blob not found");
    assert_eq!(world.ask(&alice.get_blob("../../etc/passwd")).status, 400);
    assert_eq!(world.ask(&alice.get_blob("")).status, 400);
}

/// Vectors: `res.header("Content-Type", ..)` of express 4.18.2, which asks mime 1.6.0
#[test]
fn texts_are_said_to_be_utf_8() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let cid = cid_of(b"hello");
    alice.upload(&world, "text/plain", b"hello").ok();
    alice.use_blob(&world, &cid, "test.a.record/a", alice.head(&world).rev);
    for (mime, is_text) in [
        ("text/plain", true),
        ("text/x", true),
        ("application/json", true),
        ("application/javascript", true),
        ("application/jsonl", true),
        ("application/ld+json", false),
        ("image/svg+xml", false),
        ("x-text/plain", false),
    ] {
        alice.write_row(&world, &cid, mime, 5, None);
        let expected = if is_text { format!("{mime}; charset=utf-8") } else { mime.to_string() };
        is_safe(&world.ask(&alice.get_blob(&cid.to_text())), &expected, &cid, 5);
    }
}

#[test]
fn a_strange_type_breaks_no_header() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let cid = cid_of(b"hello");
    alice.upload(&world, "text/plain", b"hello").ok();
    alice.use_blob(&world, &cid, "test.a.record/a", alice.head(&world).rev);
    for mime in ["", "text/plain\r\nSet-Cookie: a=b", "a\0b"] {
        alice.write_row(&world, &cid, mime, 5, None);
        let read = world.ask(&alice.get_blob(&cid.to_text()));
        is_safe(&read, "application/octet-stream", &cid, 5);
        assert_eq!(read.headers.get("set-cookie"), None);
    }
}

#[test]
fn whose_blobs_may_be_read() {
    let world = World::new();
    let alice = Owner::new(&world, "alice");
    let cid = cid_of(b"hello");
    alice.upload(&world, "text/plain", b"hello").ok();
    alice.use_blob(&world, &cid, "test.a.record/a", alice.head(&world).rev);
    let ask = alice.get_blob(&cid.to_text());
    alice.deactivate(&world);
    world.ask(&ask).is(400, "RepoDeactivated", &format!("Repo has been deactivated: {}", alice.did));
    assert_eq!(world.ask(&ask.clone().bearer(&alice.token)).ok().body, b"hello");
    alice.take_down(&world);
    world.ask(&ask).is(400, "RepoTakendown", &format!("Repo has been takendown: {}", alice.did));
    assert_eq!(world.ask(&ask.clone().admin()).ok().body, b"hello");
    alice.delete(&world);
    world.ask(&ask).is(400, "RepoNotFound", &format!("Could not find repo for DID: {}", alice.did));
}

