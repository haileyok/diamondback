//! The parts of crates/backup, each by itself. Where the store is a model, there is only a stand-in for that crate.
#![cfg(real_store)]

use backup::bucket::{Place, ToSign, authorization};

/// What botocore makes of the same requests (tools/backup/signatures.py).
#[test]
fn signs_as_amazons_client_does() {
    let lines: Vec<_> = include_str!("../../../../vectors/cipher/signatures.txt").lines().collect();
    assert_eq!(lines.len(), 5);
    for line in lines {
        let parts: Vec<&str> = line.split(' ').collect();
        let [method, url, region, access_key, secret_key, time, digest, signature] = parts[..] else { panic!("{line}") };
        let place = Place { url: String::new(), prefix: String::new(), region: region.into(), access_key: access_key.into(), secret_key: secret_key.into() };
        let (_, rest) = url.split_once("://").unwrap();
        let (target, query) = rest.split_once('?').unwrap_or((rest, ""));
        let (host, path) = target.split_at(target.find('/').unwrap());
        let made = authorization(&place, &ToSign { method, host, path, query, digest, time });
        let expected = format!("AWS4-HMAC-SHA256 Credential={access_key}/{}/{region}/s3/aws4_request, SignedHeaders=host;x-amz-content-sha256;x-amz-date, Signature={signature}", &time[..8]);
        assert_eq!(made, expected, "{url}");
    }
}

/// Needs crates/store itself: build.py --real store.
mod whole {
    use backup::common::{Common, begin};
    use backup::first::{self, Begun, Origin};
    use backup::restore::{Source, Wish, restore};
    use backup::names::{self, List, Part};
    use backup::refetch::refetch;
    use backup::seal::Keys;
    use backup::texts::{Alive, Base, Claim};
    use backup::{Backup, Held, Jump, Kind, Rows, Settings, Target, checking};
    use cbor::{Cid, Codec};
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};
    use store::{Batch, Options, Position, ReadError, Reads, Store, View};

    const KEY: [u8; 32] = [9; 32];

    /// `+` in front of the length says that it has just been uploaded.
    fn blob_of(key: &[u8], value: &[u8]) -> Option<(Cid, bool)> {
        if key.starts_with(b"f/") && value != b"gone" { Some((Cid::from_text(std::str::from_utf8(&key[2..]).ok()?)?, value.starts_with(b"+"))) } else { None }
    }

    fn blobs_of(view: &View, after: Option<&[u8]>) -> Result<(Vec<(Cid, u64)>, Option<Vec<u8>>), ReadError> {
        let rows = view.scan_meta(b"f/", after, 10)?;
        let next = if rows.len() == 10 { rows.last().map(|row| row.0.clone()) } else { None };
        Ok((rows.iter().filter_map(|(key, value)| Some((blob_of(key, value)?.0, std::str::from_utf8(value).unwrap().parse().unwrap()))).collect(), next))
    }

    fn has_blob(view: &View, cid: &Cid) -> Result<bool, ReadError> {
        Ok(view.meta(format!("f/{}", cid.to_text()).as_bytes())?.is_some_and(|value| value != b"gone"))
    }

    fn jumps_of(view: &View) -> Result<Vec<Jump>, ReadError> {
        let row = view.meta(b"jump")?.unwrap_or_default();
        Ok(std::str::from_utf8(&row).unwrap().lines().map(|line| {
            let numbers: Vec<u64> = line.split(' ').map(|number| number.parse().unwrap()).collect();
            Jump { life: numbers[0] as u32, from: numbers[1], to: numbers[2] }
        }).collect())
    }

    fn rows(folder: &Path) -> Rows {
        Rows { blobs: folder.join("blobs"), blob_of, blobs_of, has_blob, jumps_of }
    }

    pub struct Server {
        pub folder: PathBuf,
        pub target: PathBuf,
        pub store: Store,
        pub backup: Backup,
        /// What was written and called durable, by account and key.
        pub rows: BTreeMap<(u32, Vec<u8>), Option<Vec<u8>>>,
    }

    fn small() -> Options {
        Options { segment_bytes: 1 << 20, tail_bytes: 200 << 10, checkpoint_bytes: 1 << 20, base_bytes: 1 << 10, mark_ms: 50, report: std::sync::Arc::new(|text| println!("store: {text}")), ..Options::new() }
    }

    pub fn settings(target: &Path) -> Settings {
        Settings { targets: vec![Target::Folder(target.into())], key: KEY, every_ms: 50, keep_ms: 14 * 86_400_000, deletes: true, rate: 0, let_go: Default::default() }
    }

    pub fn empty() -> Batch {
        Batch { expect: vec![], accounts: vec![], commits: vec![], meta: vec![], deletions: vec![], events: vec![] }
    }

    impl Server {
        pub fn start(folder: &Path, target: &Path) -> Result<Server, String> {
            Server::start_with(folder, target, small(), 0)
        }

        pub fn start_with(folder: &Path, target: &Path, options: Options, rate: u64) -> Result<Server, String> {
            // As crates/diamondback does it.
            if let Some(begun) = with(target, folder, |source| first::begin(folder, &[source]))? {
                mark(&begun)?;
            }
            let backup = Backup::new(Some(Settings { rate, ..settings(target) }));
            let store = backup.open_store(&folder.join("store"), options).unwrap();
            backup.start(&store, &folder.join("store"), "pds.test", &[("session", b"secret")], &rows(folder))?;
            Ok(Server { folder: folder.into(), target: target.into(), store, backup, rows: BTreeMap::new() })
        }

        pub fn write(&mut self, batch: Batch) {
            let batch_rows = batch.meta.clone();
            let until = Instant::now() + Duration::from_secs(60);
            let ticket = loop {
                assert!(Instant::now() < until, "the store takes nothing any more");
                match self.store.submit(batch.clone()) {
                    Ok(ticket) => break ticket,
                    Err(store::SubmitError::NotYet | store::SubmitError::Full) => std::thread::sleep(Duration::from_millis(5)),
                    Err(error) => panic!("{error:?}"),
                }
            };
            let (sender, receiver) = std::sync::mpsc::channel();
            self.store.when_durable(ticket, Box::new(move |done| sender.send(done.is_ok()).unwrap()));
            assert!(receiver.recv().unwrap());
            for (owner, key, value) in batch_rows {
                self.rows.insert((owner, key), value);
            }
        }

        pub fn blob(&mut self, account: u32, bytes: &[u8]) -> Cid {
            let cid = Cid::of(Codec::Raw, bytes);
            let folder = self.folder.join("blobs").join(account.to_string());
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join(cid.to_text()), bytes).unwrap();
            self.write(Batch { meta: vec![(account, format!("f/{}", cid.to_text()).into_bytes(), Some(bytes.len().to_string().into_bytes()))], ..empty() });
            cid
        }

        /// Waits until all that was written is there.
        pub fn settle(&self) {
            let until = Instant::now() + Duration::from_secs(60);
            loop {
                let report = self.backup.status().remove(0);
                let (durable, status) = (report.durable, report.status);
                if status.whole >= durable && status.listed.is_some() && status.is_compared && status.is_rooted {
                    return;
                }
                assert!(Instant::now() < until, "{:?} {:?} {} {}", status.standing, status.trouble, status.whole, durable);
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        pub fn stop(self) -> BTreeMap<(u32, Vec<u8>), Option<Vec<u8>>> {
            self.store.close().unwrap();
            self.backup.close(Duration::from_secs(60));
            // Of a program that ends there is nothing left then. Here a thread may still be at its last object.
            let mut before = (objects(&self.target), 1);
            loop {
                std::thread::sleep(Duration::from_millis(200));
                let now = (objects(&self.target), unfinished(&self.target));
                if now == before && now.1 == 0 {
                    return self.rows;
                }
                before = now;
            }
        }
    }

    pub fn holds(store: &Store, rows: &BTreeMap<(u32, Vec<u8>), Option<Vec<u8>>>) {
        for ((owner, key), value) in rows {
            let there = store.view(*owner, Reads::Wait).and_then(|view| view.meta(key).unwrap());
            assert!(there == *value, "account {owner}, {}", String::from_utf8_lossy(key));
        }
    }

    pub fn bring_back(target: &Path, folder: &Path, time_ms: Option<u64>) -> Result<backup::restore::Restored, String> {
        with(target, folder, |source| {
            let (seen, _) = first::traces(std::slice::from_ref(&source), None)?;
            let restored = restore(&source, &Wish { folder: folder.into(), time_ms })?;
            let origin = Origin {
                host: restored.host.clone(),
                life: restored.point.life,
                first: restored.first,
                from: restored.from,
                of_ms: restored.point.time_ms,
                made_ms: 1,
                there: seen.there,
                spoken: seen.spoken,
                seen_ms: seen.seen_ms,
                seq: 0,
                ends_sessions: false,
                ends_apps: false,
                raises: true,
                broken: vec![],
                to: 0,
            };
            restored.finish(&origin)?;
            Ok(restored)
        })
    }

    fn with<T>(target: &Path, folder: &Path, work: impl FnOnce(Source) -> T) -> T {
        let (keys, rows) = (Keys::new(&KEY), rows(folder));
        work(Source { target: &Target::Folder(target.into()), keys: &keys, rows: &rows, say: &|text: &str| println!("restore: {text}") })
    }

    /// What the server's own rows say of it.
    fn mark(begun: &Begun) -> Result<(), String> {
        let jump = begun.jump;
        // Each of them stays, as in the program, but for one that was cut off.
        let before = begun.store.view(0, Reads::Wait).map_or(vec![], |view| jumps_of(&view).unwrap());
        let row = before.iter().filter(|its| its.from != jump.from).chain([&jump]).map(|jump| format!("{} {} {}\n", jump.life, jump.from, jump.to)).collect::<String>().into_bytes();
        begun.store.submit(Batch { meta: vec![(0, b"jump".to_vec(), Some(row))], ..empty() }).unwrap();
        while begun.store.sync() {}
        begun.finish()
    }

    fn renumber(target: &Path, folder: &Path, looks: bool) -> Result<Jump, String> {
        let begun = with(target, folder, |source| first::renumber(folder, if looks { std::slice::from_ref(&source) } else { &[] }, 0, 0, false, looks, false))?;
        mark(&begun)?;
        Ok(begun.jump)
    }

    fn place(name: &str) -> PathBuf {
        let path = PathBuf::from(std::env::var("TMPDIR").unwrap_or("/tmp".into())).join(format!("backup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn fill(server: &mut Server, accounts: std::ops::Range<u32>, round: u32) {
        for number in accounts {
            let mut batch = empty();
            if round == 0 {
                let account = server.store.reserve_account();
                assert_eq!(account, number);
                batch.accounts.push((number, format!("did:plc:{number:024}")));
            }
            for row in 0..5 {
                batch.meta.push((number, format!("r/{row}/{round}").into_bytes(), Some(vec![(number + row + round) as u8; 2000])));
            }
            if round > 0 {
                batch.meta.push((number, format!("r/1/{}", round - 1).into_bytes(), None));
            }
            server.write(batch);
        }
    }

    /// How many are only being written, and have no name yet.
    fn unfinished(folder: &Path) -> usize {
        let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
        entries.map(|entry| if entry.path().is_dir() { unfinished(&entry.path()) } else { entry.file_name().to_str().is_some_and(|name| name.starts_with(".unfinished-")) as usize }).sum()
    }

    fn objects(folder: &Path) -> std::collections::BTreeSet<PathBuf> {
        let mut found = std::collections::BTreeSet::new();
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            // One that is only being written has no name yet.
            if entry.file_name().to_str().is_some_and(|name| name.starts_with(".unfinished-")) {
                continue;
            }
            if entry.file_type().unwrap().is_dir() { found.extend(objects(&entry.path())) } else { drop(found.insert(entry.path())) }
        }
        found
    }

    /// Somebody takes a picture away, and weeks later puts up the same one. Meanwhile old objects were removed from elsewhere, as nothing needed it (BACKUP_DELETES=false, `clean-backup`).
    #[test]
    fn a_blob_that_comes_again() {
        let place = place("again");
        let (target, first) = (place.join("target"), place.join("first"));
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&first).unwrap();
        let mut server = Server::start(&first, &target).unwrap();
        fill(&mut server, 1..3, 0);
        server.settle();
        let before = objects(&target.join("things"));
        let cid = server.blob(1, &[7; 5000]);
        server.settle();
        let its: Vec<PathBuf> = objects(&target.join("things")).difference(&before).cloned().collect();
        assert_eq!(its.len(), 1);
        server.write(Batch { meta: vec![(1, format!("f/{}", cid.to_text()).into_bytes(), None)], ..empty() });
        server.settle();
        std::fs::remove_file(&its[0]).unwrap();
        // The row of an upload says that it is one.
        server.write(Batch { meta: vec![(1, format!("f/{}", cid.to_text()).into_bytes(), Some(b"+5000".to_vec()))], ..empty() });
        server.settle();
        server.stop();
        let checked = checking::check(&Target::Folder(target.clone()), &Keys::new(&KEY), &rows(&first), 0, false).unwrap();
        assert!(checked.is_all && checked.missing_blobs.is_empty(), "the backup says that all is there, and lacks {:?}", checked.missing_blobs);
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// Pictures that the log names since the last list. One that has gone is missing, one that nobody says was there yet is on its way, and one whose row has been deleted since is neither.
    #[test]
    fn a_blob_that_has_gone_and_one_on_its_way() {
        let (place, target, first, mut server) = place_with_server("pictures", 3);
        let before = objects(&target.join("things"));
        let cid = server.blob(1, &[7; 5000]);
        server.settle();
        let its: Vec<PathBuf> = objects(&target.join("things")).difference(&before).cloned().collect();
        assert_eq!(its.len(), 1);
        let row = format!("f/{}", cid.to_text()).into_bytes();
        let keys = Keys::new(&KEY);
        let check = || checking::check(&Target::Folder(target.clone()), &keys, &rows_of(&first), 0, false).unwrap();
        // Its last sign says that all was there. A server that runs says so once in a minute, and until then it could still be on its way.
        server.stop();
        assert!(check().is_all);
        std::fs::remove_file(&its[0]).unwrap();
        let checked = check();
        assert!(!checked.is_all && checked.missing_blobs == [format!("the blob {}", cid.to_text())] && checked.coming.is_empty() && checked.missing_files.is_empty(), "{:?} {:?}", checked.missing_blobs, checked.coming);
        let restored = bring_back(&target, &place.join("second"), None).unwrap();
        assert!(!restored.is_all && restored.is_newest && restored.short.is_none() && restored.broken.is_empty() && restored.lacking.len() == 1, "{:?} {:?}", restored.short, restored.lacking);
        // The next start sends it again. Then its row goes, and so nobody needs it.
        let mut server = Server::start(&first, &target).unwrap();
        server.settle();
        assert!(its[0].exists());
        server.write(Batch { meta: vec![(1, row, None)], ..empty() });
        server.settle();
        server.stop();
        std::fs::remove_file(&its[0]).unwrap();
        let checked = check();
        assert!(checked.is_all && checked.missing_blobs.is_empty() && checked.coming.is_empty(), "{:?} {:?}", checked.missing_blobs, checked.coming);
        assert!(bring_back(&target, &place.join("third"), None).unwrap().is_all);
        // Another one, of a server that never said that it was there.
        let mut server = Server::start(&first, &target).unwrap();
        let before = objects(&target.join("things"));
        server.blob(2, &[8; 5000]);
        server.settle();
        let its: Vec<PathBuf> = objects(&target.join("things")).difference(&before).cloned().collect();
        server.stop();
        std::fs::remove_file(&its[0]).unwrap();
        let log = log_of(&target);
        let begin = log[0].0.start;
        for (name, path) in &log {
            let mut piece = backup::texts::Piece::read(&keys.open(&name.name(), std::fs::read(path).unwrap()).unwrap()).unwrap();
            piece.whole = begin;
            std::fs::write(path, keys.seal(&name.name(), &piece.write()).unwrap()).unwrap();
        }
        let path = there(&target, "alive/00000001");
        let sign = Alive::read(&keys.open("alive/00000001", std::fs::read(&path).unwrap()).unwrap()).unwrap();
        std::fs::write(&path, keys.seal("alive/00000001", &Alive { whole: begin, ..sign }.write()).unwrap()).unwrap();
        let checked = check();
        assert!(checked.is_all && checked.missing_blobs.is_empty() && checked.coming.len() == 1 && checked.coming[0].0 > 0, "{:?} {:?}", checked.missing_blobs, checked.coming);
        // A restore lacks it all the same.
        assert!(!bring_back(&target, &place.join("fourth"), None).unwrap().is_all);
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// Whoever may write there and hasn't our key adds objects: pieces, checkpoints, lists, claims and parts of things with names that would change everything if we went by them. Nothing changes, but that everybody hears of it.
    #[test]
    fn what_somebody_else_puts_there() {
        let place = place("others");
        let (target, first) = (place.join("target"), place.join("first"));
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&first).unwrap();
        let mut server = Server::start(&first, &target).unwrap();
        for round in 0..12 {
            fill(&mut server, 1..41, round);
            server.settle();
        }
        server.blob(3, &vec![7; 9_000_000]);
        server.settle();
        let rows = server.stop();
        // All of it is a week old.
        let week = std::time::SystemTime::now() - Duration::from_secs(7 * 86_400);
        for path in objects(&target) {
            std::fs::File::open(&path).unwrap().set_modified(week).unwrap();
        }
        let keys = Keys::new(&KEY);
        let its = Target::Folder(target.clone());
        let clean = |deletes: bool| {
            let mut hand = its.hand(&keys);
            let history = backup::history::History::read(&mut hand, &keys).unwrap();
            let freed = backup::cleaning::each(&mut hand, &keys, &history, 0, |hand, name| if deletes { hand.delete(name) } else { Ok(()) }, || true).unwrap();
            (freed, history.lives[&1].pieces.clone(), history.newest(1))
        };
        let before = clean(false);
        let mut names: Vec<String> = objects(&target).iter().map(|path| path.strip_prefix(&target).unwrap().to_str().unwrap().to_string()).collect();
        let piece = names.iter().filter(|name| name.starts_with("log/")).min().unwrap().clone();
        let large = names.iter().find(|name| name.starts_with("things/") && name.contains("-00000000-00000003-")).unwrap().clone();
        let start = &piece["log/00000001/".len()..][..16];
        let most = "f".repeat(16);
        names.clear();
        for tag in ["", "-0123456789abcdef", &piece[piece.len() - 17..]] {
            names.push(format!("log/00000001/0000000000000000-{most}-000000000000-000000000000{tag}"));
            names.push(format!("log/00000001/{start}-{most}-000000000000-000000000000{tag}"));
            names.push(format!("log/00000001/0000000000000000-0000000000000001-{0}-000000000000{tag}", "f".repeat(12)));
            names.push(format!("log/00000002/{start}-{most}-000000000000-000000000000{tag}"));
            for end in ["1", "2"] {
                names.push(format!("index/00000001/000000000000000{end}-000000000000000{end}-000000000000000{end}-00000000-00000001{tag}"));
                names.push(format!("index/00000001/{start}-{most}-{start}-0000000{end}-00000003{tag}"));
            }
            names.push(format!("lists/00000001/{start}-{most}-000000000001-00000000-00000000-00000001{tag}"));
            names.push(format!("claims/00000000-0000000000000000{tag}"));
            names.push(format!("claims/00000009-0000000000000000{tag}"));
            names.push(format!("alive/00000009{tag}"));
            names.push(format!("{}-00000000-00000001{tag}", large.split_once('-').unwrap().0));
            names.push(format!("things/00/\u{e9}{tag}"));
        }
        for name in &names {
            let path = target.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            assert!(!path.exists());
            std::fs::write(&path, b"x").unwrap();
            std::fs::File::open(&path).unwrap().set_modified(week).unwrap();
        }
        assert!(clean(false) == before);
        let checked = checking::check(&its, &keys, &rows_of(&first), 0, true).unwrap();
        assert!(checked.strangers.len() == names.len() && checked.short.is_none() && checked.missing_files.is_empty() && checked.missing_blobs.is_empty() && checked.read.as_ref().unwrap().1.is_empty(), "{:?} {:?}", checked.short, checked.strangers);
        let restored = bring_back(&target, &place.join("second"), None).unwrap();
        assert!(restored.is_newest && restored.short.is_none() && restored.broken.is_empty() && restored.lacking.is_empty());
        holds(&Store::open(&place.join("second/store"), &small()).unwrap(), &rows);
        let earlier = bring_back(&target, &place.join("third"), Some(before.2.unwrap().time_ms - 1)).unwrap();
        assert!(!earlier.is_newest && earlier.point.at < restored.point.at && earlier.short.is_none());
        let mut server = Server::start(&first, &target).unwrap();
        server.rows = rows;
        fill(&mut server, 1..41, 12);
        server.settle();
        // The first list of a day looks at all of them, and that is due as the last one is a week old.
        let until = Instant::now() + Duration::from_secs(20);
        while server.backup.status().remove(0).strangers.len() < names.len() {
            assert!(Instant::now() < until, "nobody hears of them");
            std::thread::sleep(Duration::from_millis(50));
        }
        let rows = server.stop();
        assert!(names.iter().all(|name| target.join(name).exists()), "they are somebody else's");
        let restored = bring_back(&target, &place.join("fourth"), None).unwrap();
        assert!(restored.is_newest && restored.short.is_none());
        holds(&Store::open(&place.join("fourth/store"), &small()).unwrap(), &rows);
        std::fs::remove_dir_all(&place).unwrap();
    }

    fn place_with_server(name: &str, rounds: u32) -> (PathBuf, PathBuf, PathBuf, Server) {
        let place = place(name);
        let (target, first) = (place.join("target"), place.join("first"));
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&first).unwrap();
        let mut server = Server::start(&first, &target).unwrap();
        for round in 0..rounds {
            fill(&mut server, 1..11, round);
            server.settle();
        }
        (place, target, first, server)
    }

    /// The pieces of the log, by their ends.
    fn log_of(target: &Path) -> Vec<(names::Piece, PathBuf)> {
        let mut all: Vec<_> = objects(&target.join("log")).into_iter().map(|path| (names::Piece::read(&name_of(target, &path)).unwrap(), path)).collect();
        all.sort_by_key(|(piece, _)| (piece.end, piece.start));
        all
    }

    /// Somebody removes the end of the log, or spoils it. Whoever asks hears of it, a restore says that it isn't the newest, and a server that still has that part sends it again.
    #[test]
    fn the_end_of_the_log_is_gone() {
        for is_spoilt in [false, true] {
            let (place, target, first, server) = place_with_server(&format!("end-{is_spoilt}"), 6);
            let rows = server.stop();
            let all = log_of(&target);
            let kept = all[all.len() - 3].0;
            for (_, path) in &all[all.len() - 2..] {
                if is_spoilt { std::fs::write(path, b"spoilt").unwrap() } else { std::fs::remove_file(path).unwrap() }
            }
            let its = Target::Folder(target.clone());
            let checked = checking::check(&its, &Keys::new(&KEY), &rows_of(&first), 0, false);
            match checked {
                Ok(checked) => assert!(checked.short.is_some() && checked.point.at == kept.end, "{:?}", checked.short),
                // One that is there and doesn't open is said to be damaged.
                Err(why) => assert!(is_spoilt && why.contains("is damaged"), "{why}"),
            }
            let restored = bring_back(&target, &place.join("second"), None).unwrap();
            assert!(!restored.is_newest && restored.short.is_some() && restored.point.at == kept.end, "{:?} {:?}", restored.short, restored.point);
            let mut server = Server::start(&first, &target).unwrap();
            server.rows = rows;
            server.settle();
            let rows = server.stop();
            assert!(checking::check(&its, &Keys::new(&KEY), &rows_of(&first), 0, false).unwrap().short.is_none());
            let restored = bring_back(&target, &place.join("third"), None).unwrap();
            assert!(restored.is_newest && restored.short.is_none(), "{:?}", restored.short);
            holds(&Store::open(&place.join("third/store"), &small()).unwrap(), &rows);
            std::fs::remove_dir_all(&place).unwrap();
        }
    }

    /// Somebody asks for a moment, and what was written just before it is gone. The answer has to say so, and nothing if it is there.
    #[test]
    fn a_moment_whose_log_is_gone() {
        let (place, target, _, server) = place_with_server("moment", 6);
        server.stop();
        let all = log_of(&target);
        let (times, ends): (Vec<u64>, Vec<u64>) = all.iter().map(|(piece, _)| (piece.time_ms, piece.end)).unzip();
        let n = all.len();
        assert!(n >= 6 && times.windows(2).all(|two| two[0] < two[1]), "{times:?}");
        let mut number = 0;
        let mut back = |time_ms: u64| {
            number += 1;
            bring_back(&target, &place.join(format!("back-{number}")), Some(time_ms)).unwrap()
        };
        let tomorrow = times[n - 1] + 86_400_000;
        let newest = back(tomorrow);
        assert!(newest.is_newest && newest.short.is_none(), "{:?}", newest.short);
        let kept: Vec<Vec<u8>> = all.iter().map(|(_, path)| std::fs::read(path).unwrap()).collect();
        // Two in the middle are gone, or can't be read. Somebody asks for the end of the second one, and for the time just behind the last that is there.
        for is_spoilt in [false, true] {
            for (_, path) in &all[n - 4..n - 2] {
                if is_spoilt { std::fs::write(path, b"spoilt").unwrap() } else { std::fs::remove_file(path).unwrap() }
            }
            for time_ms in [times[n - 3], times[n - 5]] {
                let it = back(time_ms);
                assert!(it.point.at == ends[n - 5] && it.short.as_ref().is_some_and(|short| short.contains("was wanted")), "{:?}", it.short);
            }
            // In front of that nothing is missing: the next piece is there, and says when it was.
            let it = back(times[n - 6]);
            assert!(it.point.at == ends[n - 6] && it.short.is_none(), "{:?}", it.short);
            for (at, bytes) in kept.iter().enumerate() {
                std::fs::write(&all[at].1, bytes).unwrap();
            }
        }
        // The end is gone, and only the last sign says how far it was.
        for (_, path) in &all[n - 3..] {
            std::fs::remove_file(path).unwrap();
        }
        let it = back(tomorrow);
        assert!(it.point.at == ends[n - 4] && it.short.as_ref().is_some_and(|short| short.contains(&ends[n - 1].to_string())), "{:?}", it.short);
        // If one piece has all that these had, it takes their place, and nothing is missing.
        let keys = Keys::new(&KEY);
        let text = |at: usize| backup::texts::Piece::read(&keys.open(&all[at].0.name(), kept[at].clone()).unwrap()).unwrap();
        let first = (n - 3..n).rev().take_while(|at| text(*at).first == text(n - 1).first).last().unwrap();
        assert!(first < n - 1, "each piece is from a file of its own");
        let mut whole = text(first);
        whole.marks = (first..n).map(|at| (ends[at], times[at], all[at].0.sure_ms)).collect();
        for at in first + 1..n {
            let more = text(at);
            whole.bytes.extend_from_slice(&more.bytes);
            whole.groups.extend_from_slice(&more.groups);
            (whole.end, whole.whole, whole.length) = (more.end, more.whole, more.length);
        }
        for at in n - 3..first {
            std::fs::write(&all[at].1, &kept[at]).unwrap();
        }
        let large = names::Piece { start: all[first].0.start, ..all[n - 1].0 };
        std::fs::write(there(&target, &large.name()), keys.seal(&large.name(), &whole.write()).unwrap()).unwrap();
        for at in first - 1..n {
            let it = back(times[at]);
            assert!(it.point.at == ends[at] && it.short.is_none(), "{at}: {:?}", it.short);
        }
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// The pieces that follow on each other in the file of the log that has the most of them.
    fn together(target: &Path) -> Vec<(names::Piece, PathBuf, backup::texts::Piece)> {
        let keys = Keys::new(&KEY);
        let mut best = Vec::new();
        let mut now: Vec<(names::Piece, PathBuf, backup::texts::Piece)> = Vec::new();
        for (piece, path) in log_of(target) {
            let text = backup::texts::Piece::read(&keys.open(&piece.name(), std::fs::read(&path).unwrap()).unwrap()).unwrap();
            if now.last().is_some_and(|(before, _, its)| before.end != piece.start || its.first != text.first) {
                now.clear();
            }
            now.push((piece, path, text));
            if now.len() > best.len() {
                best = log_of(target).into_iter().filter(|(piece, _)| now.iter().any(|(its, _, _)| its == piece)).map(|(piece, path)| {
                    let text = backup::texts::Piece::read(&keys.open(&piece.name(), std::fs::read(&path).unwrap()).unwrap()).unwrap();
                    (piece, path, text)
                }).collect();
            }
        }
        best
    }

    /// A larger piece was made of small ones that are still there, as with a key that can't remove them, and then a disk spoils the larger one. The small ones have the same.
    #[test]
    fn a_larger_piece_is_spoilt() {
        let (place, target, _, mut server) = place_with_server("larger", 6);
        let mut round = 6;
        while together(&target).len() < 6 {
            fill(&mut server, 1..11, round);
            server.settle();
            round += 1;
        }
        let rows = server.stop();
        let keys = Keys::new(&KEY);
        let all = together(&target);
        // All but the first and the last of them.
        let its = &all[1..all.len() - 1];
        let (first, last) = (&its[0], &its[its.len() - 1]);
        let large = names::Piece { start: first.0.start, ..last.0 };
        let path = there(&target, &large.name());
        assert!(!path.exists() && its.len() > 3);
        std::fs::write(&path, b"spoilt").unwrap();
        let restored = bring_back(&target, &place.join("second"), None).unwrap();
        assert!(restored.is_newest && restored.short.is_none(), "{:?}", restored.short);
        holds(&Store::open(&place.join("second/store"), &small()).unwrap(), &rows);
        // And what it has as well doesn't go for it.
        let aged = |hours: u64| {
            for path in objects(&target) {
                std::fs::File::open(&path).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(hours * 3600)).unwrap();
            }
        };
        aged(216);
        let to = Target::Folder(target.clone());
        let clean = || {
            let mut hand = to.hand(&keys);
            let history = backup::history::History::read(&mut hand, &keys).unwrap();
            backup::cleaning::each(&mut hand, &keys, &history, 0, |hand, name| hand.delete(name), || true).unwrap().objects
        };
        clean();
        assert!(its.iter().all(|(_, path, _)| path.exists()));
        // One that is right takes their place.
        let mut whole = backup::texts::Piece::read(&keys.open(&first.0.name(), std::fs::read(&first.1).unwrap()).unwrap()).unwrap();
        for (_, _, more) in &its[1..] {
            whole.bytes.extend_from_slice(&more.bytes);
            whole.groups.extend_from_slice(&more.groups);
            (whole.end, whole.whole, whole.length) = (more.end, more.whole, more.length);
        }
        std::fs::write(&path, keys.seal(&large.name(), &whole.write()).unwrap()).unwrap();
        // Not at once, as a disk may still spoil that one before anybody has looked at it.
        aged(47);
        clean();
        assert!(its.iter().all(|(_, path, _)| path.exists()));
        aged(49);
        assert!(clean() >= its.len() as u64 && its.iter().all(|(_, path, _)| !path.exists()));
        let restored = bring_back(&target, &place.join("third"), None).unwrap();
        assert!(restored.is_newest && restored.short.is_none(), "{:?}", restored.short);
        holds(&Store::open(&place.join("third/store"), &small()).unwrap(), &rows);
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// A larger piece is spoilt, and one of the small ones that it was made of opens, but holds a log that can't be read. The names of the small ones count only without the larger one, and that one of them is from before the
    /// time that somebody asks for.
    #[test]
    fn a_moment_inside_of_a_spoilt_piece() {
        let (place, target, _, mut server) = place_with_server("inside", 6);
        let mut round = 6;
        while together(&target).len() < 6 {
            fill(&mut server, 1..11, round);
            server.settle();
            round += 1;
        }
        server.stop();
        let keys = Keys::new(&KEY);
        let all = together(&target);
        let its = &all[1..all.len() - 1];
        assert!(its.len() > 3 && its.windows(2).all(|two| two[0].0.time_ms < two[1].0.time_ms));
        let large = names::Piece { start: its[0].0.start, ..its[its.len() - 1].0 };
        std::fs::write(there(&target, &large.name()), b"spoilt").unwrap();
        let time_ms = its[2].0.time_ms;
        let it = bring_back(&target, &place.join("whole"), Some(time_ms)).unwrap();
        assert!(it.point.at == its[2].0.end && it.short.is_none(), "{:?}", it.short);
        let mut text = backup::texts::Piece::read(&keys.open(&its[2].0.name(), std::fs::read(&its[2].1).unwrap()).unwrap()).unwrap();
        text.bytes.iter_mut().for_each(|byte| *byte ^= 0xff);
        std::fs::write(&its[2].1, keys.seal(&its[2].0.name(), &text.write()).unwrap()).unwrap();
        let it = bring_back(&target, &place.join("less"), Some(time_ms)).unwrap();
        assert!(it.point.at == its[1].0.end && it.short.as_ref().is_some_and(|short| short.contains("was wanted, and that can't be made")), "{} {:?}", it.point.at, it.short);
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// A disk or somebody spoils one object, or it is gone. Whichever it is, `check-backup` names it, a restore comes to its end without it, and it costs what it had and nothing else.
    #[test]
    fn one_object_is_spoilt() {
        let (place, target, first, mut server) = place_with_server("one", 10);
        let blobs: Vec<Cid> = (1..6).map(|number| server.blob(number, &vec![number as u8; 2000])).collect();
        let mut round = 10;
        while (1..11).filter(|number| !server.store.view(*number, Reads::Wait).unwrap().file_names().is_empty()).count() < 5 {
            fill(&mut server, 1..11, round);
            round += 1;
        }
        server.settle();
        let rows = server.stop();
        let keys = Keys::new(&KEY);
        let its = Target::Folder(target.clone());
        let mut counts: BTreeMap<String, [usize; 5]> = BTreeMap::new();
        // Of whichever account a file or a blob is.
        let store = Store::open(&first.join("store"), &small()).unwrap();
        let owners: BTreeMap<names::Name, u32> = (1..11).flat_map(|number| store.view(number, Reads::Wait).unwrap().file_names().into_iter().map(move |path| (number, path))).map(|(number, path)| (keys.of_file(&path), number)).collect();
        store.close().unwrap();
        for (number, path) in objects(&target).into_iter().enumerate() {
            let name = name_of(&target, &path);
            let kind = name.split('/').next().unwrap().to_string();
            let good = std::fs::read(&path).unwrap();
            match number % 3 {
                0 => std::fs::remove_file(&path).unwrap(),
                1 => std::fs::write(&path, b"spoilt").unwrap(),
                _ => {
                    let mut bytes = good.clone();
                    let at = bytes.len() / 2;
                    bytes[at] ^= 1;
                    std::fs::write(&path, bytes).unwrap();
                }
            }
            let count = counts.entry(kind.clone()).or_default();
            count[0] += 1;
            let what = format!("{name}, {}", number % 3);
            // The log it reads in any case.
            let checked = checking::check(&its, &keys, &rows_of(&first), 0, kind != "log");
            let is_named = checked.as_ref().map_or(true, |checked| checked.short.is_some() || !checked.damaged_there.is_empty() || !checked.missing_files.is_empty() || !checked.missing_blobs.is_empty() || checked.read.as_ref().is_some_and(|read| !read.1.is_empty()));
            let folder = place.join(format!("made-{number}"));
            let restored = match bring_back(&target, &folder, None) {
                Ok(restored) => restored,
                // A piece of the log that each checkpoint needs. There are few on the first day.
                Err(why) if kind == "log" && why.contains("none of the points") && !checked.as_ref().is_ok_and(|checked| checked.short.is_none()) => {
                    count[4] += 1;
                    std::fs::write(&path, good).unwrap();
                    let _ = std::fs::remove_dir_all(place.join(format!("made-{number}.unfinished")));
                    continue;
                }
                Err(why) => panic!("{what}: {why}"),
            };
            count[1] += (restored.short.is_some() || !restored.broken.is_empty() || !restored.lacking.is_empty()) as usize;
            count[2] += is_named as usize;
            assert_eq!(restored.is_all, restored.short.is_none() && restored.broken.is_empty() && restored.lacking.is_empty() && restored.faults.is_empty(), "{what}");
            // All that isn't about the account of that object is as it was, unless a part of the log is gone for all, and then it is said.
            let owner = names::read_thing(&name).and_then(|(thing, _)| owners.get(&thing).copied());
            assert!(restored.short.is_none() || kind == "log", "{what}: {:?}", restored.short);
            assert!(restored.broken.iter().all(|its| Some(its.account) == owner), "{what}: {:?}", restored.broken);
            assert!(restored.lacking.len() <= blobs.len() && (kind == "things" || restored.lacking.is_empty()), "{what}: {:?}", restored.lacking);
            if restored.short.is_none() {
                let others = rows.iter().filter(|((number, _), _)| Some(*number) != owner).map(|(key, value)| (key.clone(), value.clone())).collect();
                holds(&Store::open(&folder.join("store"), &small()).unwrap(), &others);
            } else {
                count[3] += 1;
            }
            // What a restore says something of is named by a check too. A small piece of the log that a larger one has as well costs nothing.
            let has_all = kind == "log" && restored.short.is_none() && restored.broken.is_empty() && restored.lacking.is_empty();
            assert!(is_named || number % 3 != 0 && kind == "lists" || kind == "index" || has_all, "{what}: nobody hears of it");
            std::fs::write(&path, good).unwrap();
            std::fs::remove_dir_all(&folder).unwrap();
        }
        println!("of each kind: how many were spoilt, how often a restore lacked something, how often a check named it, how often the end of the log was lost, or all of it: {counts:?}");
        assert!(["log", "index", "lists", "claims", "alive", "things"].iter().all(|kind| counts[*kind][0] > 0));
        // The server sees that once a day, and has a day of its log itself.
        let log = log_of(&target);
        for (number, (_, path)) in log.iter().enumerate().skip(1).step_by(2) {
            if number % 4 == 1 { std::fs::write(path, b"spoilt").unwrap() } else { std::fs::remove_file(path).unwrap() }
        }
        for path in objects(&target.join("lists")) {
            std::fs::File::open(&path).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(25 * 3600)).unwrap();
        }
        let mut server = Server::start(&first, &target).unwrap();
        server.rows = rows;
        server.settle();
        let until = Instant::now() + Duration::from_secs(60);
        while !checking::check(&its, &keys, &rows_of(&first), 0, true).is_ok_and(|checked| checked.short.is_none() && checked.damaged_there.is_empty() && checked.read.unwrap().1.is_empty()) {
            assert!(Instant::now() < until, "it isn't sent once more");
            std::thread::sleep(Duration::from_millis(500));
        }
        let rows = server.stop();
        let restored = bring_back(&target, &place.join("healed"), None).unwrap();
        assert!(restored.is_newest && restored.short.is_none() && restored.broken.is_empty());
        holds(&Store::open(&place.join("healed/store"), &small()).unwrap(), &rows);
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// The claim is one small object that everything hangs on. Whoever removes it while the server runs or is off, or spoils it, takes nothing with it.
    #[test]
    fn the_claim_is_gone() {
        let (place, target, first, server) = place_with_server("claim", 3);
        let claim = || objects(&target.join("claims")).into_iter().next();
        let rows = server.stop();
        let keys = Keys::new(&KEY);
        for is_spoilt in [false, true] {
            let path = claim().unwrap();
            let good = std::fs::read(&path).unwrap();
            if is_spoilt { std::fs::write(&path, b"spoilt").unwrap() } else { std::fs::remove_file(&path).unwrap() }
            // The last sign of life has it too.
            let restored = bring_back(&target, &place.join(format!("second-{is_spoilt}")), None).unwrap();
            assert!(restored.is_newest && restored.short.is_none());
            holds(&Store::open(&place.join(format!("second-{is_spoilt}/store")), &small()).unwrap(), &rows);
            // Without that one a restore says that there is something.
            let sign = there(&target, "alive/00000001");
            std::fs::rename(&sign, place.join("sign")).unwrap();
            assert!(bring_back(&target, &place.join("nothing"), None).is_err());
            // The server knows which life is its own, whatever is there.
            let server = Server::start(&first, &target).unwrap();
            server.settle();
            assert!(matches!(server.backup.status().remove(0).status.standing, backup::Standing::Life(1)));
            assert!(claim().unwrap() == path && keys.open(&name_of(&target, &path), std::fs::read(&path).unwrap()) == keys.open(&name_of(&target, &path), good));
            server.stop();
        }
        // Life 2 begins, and then its claim and its sign are gone. Nobody may take life 1 for the newest.
        let second = place.join("second-true");
        let mut server = Server::start(&second, &target).unwrap();
        fill(&mut server, 1..11, 3);
        server.settle();
        server.stop();
        for path in objects(&target.join("claims")).into_iter().chain([there(&target, "alive/00000002")]) {
            if path.to_str().unwrap().contains("00000002") {
                std::fs::remove_file(path).unwrap();
            }
        }
        let checked = checking::check(&Target::Folder(target.clone()), &keys, &rows_of(&first), 0, false).unwrap();
        assert!(checked.short.as_ref().is_some_and(|short| short.contains("life 2")), "{:?}", checked.short);
        let restored = bring_back(&target, &place.join("third"), None).unwrap();
        assert!(!restored.is_newest && restored.short.is_some());
        assert!(Server::start(&first, &target).is_err_and(|why| why.contains("LIFE 2")), "the old server starts beside the new one");
        // But the one whose life it is goes on.
        let server = Server::start(&second, &target).unwrap();
        server.settle();
        server.stop();
        assert!(checking::check(&Target::Folder(target.clone()), &keys, &rows_of(&first), 0, false).unwrap().short.is_none());
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// Of a life hardly anything is left: the claim, the sign and all of its log are gone. A name that only it can have given still says that it was there.
    #[test]
    fn a_life_of_which_only_a_name_is_left() {
        let (place, target, first, server) = place_with_server("name-left", 3);
        let rows = server.stop();
        let second = place.join("second");
        drop(bring_back(&target, &second, None).unwrap());
        let mut server = Server::start(&second, &target).unwrap();
        server.rows = rows;
        fill(&mut server, 1..11, 3);
        server.settle();
        let rows = server.stop();
        std::thread::sleep(Duration::from_millis(300));
        let in_life_2 = backup::when::now_ms();
        std::thread::sleep(Duration::from_millis(300));
        let of_2 = |parts: &[&str]| -> Vec<PathBuf> {
            let its = |part: &&str| objects(&target.join(part)).into_iter().filter(|path| name_of(&target, path).split('/').nth(1).unwrap().contains("00000002")).collect::<Vec<_>>();
            parts.iter().flat_map(its).collect()
        };
        assert!(!of_2(&["index"]).is_empty() && !of_2(&["lists"]).is_empty());
        let away = |paths: Vec<PathBuf>| -> Vec<(PathBuf, Vec<u8>)> {
            paths.into_iter().map(|path| {
                let bytes = std::fs::read(&path).unwrap();
                std::fs::remove_file(&path).unwrap();
                (path, bytes)
            }).collect()
        };
        let keys = Keys::new(&KEY);
        for left in ["log", "index", "lists"] {
            let gone = away(of_2(&["claims", "alive", "log", "index", "lists"].into_iter().filter(|part| *part != left).collect::<Vec<_>>()));
            let restored = bring_back(&target, &place.join(format!("third-{left}")), None).unwrap();
            assert!(restored.point.life == 1 && !restored.is_all && restored.short.as_ref().is_some_and(|short| short.contains("life 2")), "{left}: {:?}", restored.short);
            let checked = checking::check(&Target::Folder(target.clone()), &keys, &rows_of(&first), 0, false).unwrap();
            assert!(!checked.is_all && checked.short.as_ref().is_some_and(|short| short.contains("life 2")), "{left}: {:?}", checked.short);
            assert!(Server::start(&first, &target).is_err_and(|why| why.contains("LIFE 2")), "{left}: the old server starts beside the new one");
            for (path, bytes) in gone {
                std::fs::write(path, bytes).unwrap();
            }
        }
        // Another one goes on from that, and says so in its claim. Then the one before is gone, and somebody asks for a moment from its time.
        let third = place.join("third");
        drop(bring_back(&target, &third, None).unwrap());
        let mut server = Server::start(&third, &target).unwrap();
        server.rows = rows;
        fill(&mut server, 1..11, 4);
        server.settle();
        server.stop();
        assert!(bring_back(&target, &place.join("then"), Some(in_life_2)).unwrap().is_all);
        away(of_2(&["claims", "alive", "log", "index", "lists"]));
        let restored = bring_back(&target, &place.join("then-without"), Some(in_life_2)).unwrap();
        assert!(restored.point.life == 1 && !restored.is_all && restored.short.as_ref().is_some_and(|short| short.contains("life 2")), "{:?}", restored.short);
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// Two claims of one life, and its sign is gone, which would say whose it is. The wrong one says that the log begins further ahead, and so that this life had written nothing yet.
    #[test]
    fn two_claims_and_nobody_knows_whose() {
        let (place, target, first, server) = place_with_server("whose", 3);
        let rows = server.stop();
        let second = place.join("second");
        drop(bring_back(&target, &second, None).unwrap());
        let mut server = Server::start(&second, &target).unwrap();
        server.rows = rows;
        fill(&mut server, 1..11, 3);
        server.settle();
        server.stop();
        let keys = Keys::new(&KEY);
        let its = |part: &str| objects(&target.join(part)).into_iter().filter(|path| name_of(&target, path).split('/').nth(1).unwrap().contains("00000002")).collect::<Vec<_>>();
        let path = its("claims").remove(0);
        let ours = Claim::read(&keys.open(&name_of(&target, &path), std::fs::read(&path).unwrap()).unwrap()).unwrap();
        let theirs = Claim { host: "another.test".to_string(), store: vec![7; ours.store.len()], first: ours.first + (1 << 40), ..ours.clone() };
        for path in its("alive") {
            std::fs::remove_file(path).unwrap();
        }
        for (number, id) in [0, u64::MAX].into_iter().enumerate() {
            let name = names::claim(2, id);
            std::fs::write(there(&target, &name), keys.seal(&name, &theirs.write()).unwrap()).unwrap();
            // With a checkpoint this life comes back whichever claim counts. Without one it can't, and that has to be said.
            let restored = bring_back(&target, &place.join(format!("third-{number}")), None).unwrap();
            assert!(restored.point.life == 2 && restored.is_all, "{id}: {:?} {:?}", restored.point, restored.short);
            let kept: Vec<(PathBuf, Vec<u8>)> = its("index").into_iter().map(|path| (path.clone(), std::fs::read(&path).unwrap())).collect();
            for (path, _) in &kept {
                std::fs::remove_file(path).unwrap();
            }
            let restored = bring_back(&target, &place.join(format!("fourth-{number}")), None).unwrap();
            assert!(restored.point.life == 1 && !restored.is_all && restored.short.is_some(), "{id}: {:?} {:?}", restored.point, restored.short);
            let checked = checking::check(&Target::Folder(target.clone()), &keys, &rows_of(&first), 0, false).unwrap();
            assert!(!checked.is_all && checked.short.is_some(), "{id}: {:?}", checked.short);
            for (path, bytes) in kept {
                std::fs::write(path, bytes).unwrap();
            }
            std::fs::remove_file(there(&target, &name)).unwrap();
        }
        // Of a life in which nobody has written anything yet it doesn't matter.
        let end = log_of(&target).last().unwrap().0.end;
        for (id, host) in [(0, "one.test"), (1, "another.test")] {
            let name = names::claim(3, id);
            let begun = Claim { life: 3, host: host.to_string(), base: Some(Base { life: 2, at: end }), first: end, jumps: vec![], ..ours.clone() };
            std::fs::write(there(&target, &name), keys.seal(&name, &begun.write()).unwrap()).unwrap();
        }
        let restored = bring_back(&target, &place.join("begun"), None).unwrap();
        assert!(restored.point.at == end && restored.is_all, "{:?} {:?}", restored.point, restored.short);
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// A server has two backups. One was away for a while, and the other one has a hole and nothing behind that can be used. So the first brings the newer moment, and lacks what the second speaks of.
    #[test]
    fn the_other_backup_speaks_of_more() {
        let (place, target, _, mut server) = place_with_server("other", 3);
        std::thread::sleep(Duration::from_millis(300));
        let early = backup::when::now_ms();
        std::thread::sleep(Duration::from_millis(300));
        fill(&mut server, 1..11, 3);
        server.settle();
        let behind = place.join("behind");
        copy_all(&target, &behind);
        std::thread::sleep(Duration::from_millis(300));
        let late = backup::when::now_ms();
        std::thread::sleep(Duration::from_millis(300));
        for round in 4..7 {
            fill(&mut server, 1..11, round);
            server.settle();
        }
        server.stop();
        let end = log_of(&behind).last().unwrap().0.end;
        let from_both = |name: &str, time_ms: Option<u64>| {
            let folder = place.join(name);
            let (keys, rows) = (Keys::new(&KEY), rows(&folder));
            let targets = [Target::Folder(behind.clone()), Target::Folder(target.clone())];
            let sources: Vec<Source> = targets.iter().map(|target| Source { target, keys: &keys, rows: &rows, say: &|text: &str| println!("restore: {text}") }).collect();
            let wish = Wish { folder, time_ms };
            let (source, others) = backup::restore::newest_of(&sources, &wish).unwrap();
            let mut restored = restore(source, &wish).unwrap();
            restored.compare(&others);
            restored
        };
        // As long as the second one is whole it is the one, and nobody misses anything in the first.
        let whole = from_both("whole", None);
        assert!(whole.is_all && whole.is_newest && whole.point.at > end, "{:?}", whole.short);
        assert!(from_both("whole-early", Some(early)).is_all);
        for (piece, path) in log_of(&target) {
            if piece.end > end && piece.start < log_of(&target).last().unwrap().0.start || piece.end == end {
                std::fs::remove_file(path).unwrap();
            }
        }
        for path in objects(&target.join("index")) {
            if names::Checkpoint::read(&name_of(&target, &path)).unwrap().0.end >= end {
                std::fs::remove_file(path).unwrap();
            }
        }
        let restored = from_both("holed", None);
        assert!(restored.point.at == end && !restored.is_all && !restored.is_newest && restored.short.as_ref().is_some_and(|short| short.contains("the other backup")), "{:?} {:?}", restored.point, restored.short);
        // Nobody can say how it was then, but how it was before that.
        let restored = from_both("holed-late", Some(late));
        assert!(restored.point.at == end && !restored.is_all && restored.short.as_ref().is_some_and(|short| short.contains("the other backup")), "{:?} {:?}", restored.point, restored.short);
        assert!(from_both("holed-early", Some(early)).is_all);
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// Two servers begin with one place at the same moment, and whoever keeps the objects takes its time with their claims. Only one has gone on, and the other's claim may come after that, or both are there and nobody has gone on.
    #[test]
    fn two_claims_of_one_life() {
        let (place, target, first, server) = place_with_server("two", 3);
        let mut rows = server.stop();
        let keys = Keys::new(&KEY);
        let path = objects(&target.join("claims")).into_iter().next().unwrap();
        let ours = Claim::read(&keys.open(&name_of(&target, &path), std::fs::read(&path).unwrap()).unwrap()).unwrap();
        let put = |id: u64, claim: &Claim| {
            let name = names::claim(1, id);
            std::fs::write(there(&target, &name), keys.seal(&name, &claim.write()).unwrap()).unwrap();
            there(&target, &name)
        };
        let theirs = Claim { host: "another.test".to_string(), store: vec![7; ours.store.len()], first: ours.first + 65536, ..ours.clone() };
        // Whichever is the first by its name.
        for id in [0, u64::MAX] {
            let late = put(id, &theirs);
            let restored = bring_back(&target, &place.join(format!("second-{id}")), None).unwrap();
            assert!(restored.is_newest && restored.short.is_none(), "{:?}", restored.short);
            holds(&Store::open(&place.join(format!("second-{id}/store")), &small()).unwrap(), &rows);
            // Also if the one of whoever has gone on isn't there any more.
            let kept = place.join("kept");
            std::fs::rename(&path, &kept).unwrap();
            let restored = bring_back(&target, &place.join(format!("third-{id}")), None).unwrap();
            assert!(restored.is_newest && restored.first == ours.first, "{:?}", restored.short);
            std::fs::rename(&kept, &path).unwrap();
            let mut server = Server::start(&first, &target).unwrap();
            server.rows = rows;
            fill(&mut server, 1..11, if id == 0 { 3 } else { 4 });
            server.settle();
            rows = server.stop();
            std::fs::remove_file(late).unwrap();
        }
        // Nobody has given a sign yet, and nothing of the log is there. This server takes its own back, whether it still knows its number or not, and begins once the other one has done the same.
        for knows in [true, false] {
            for part in ["alive", "log", "index", "lists", "things"] {
                let _ = std::fs::remove_dir_all(target.join(part));
            }
            let mine = objects(&target.join("claims")).into_iter().next().unwrap();
            if !knows {
                for entry in std::fs::read_dir(first.join("store")).unwrap().flatten().filter(|entry| entry.file_name().to_str().unwrap().starts_with("CLAIM-")) {
                    std::fs::remove_file(entry.path()).unwrap();
                }
            }
            let other = put(5, &theirs);
            let waits = std::thread::spawn(move || {
                let until = Instant::now() + Duration::from_secs(60);
                while mine.exists() && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(5));
                }
                let is_gone = !mine.exists();
                std::fs::remove_file(other).unwrap();
                is_gone
            });
            let mut server = Server::start(&first, &target).unwrap();
            assert!(waits.join().unwrap(), "it takes nothing back");
            server.rows = rows;
            server.settle();
            rows = server.stop();
            let to = place.join(format!("fourth-{knows}"));
            assert!(bring_back(&target, &to, None).unwrap().is_newest);
            holds(&Store::open(&to.join("store"), &small()).unwrap(), &rows);
        }
        // Both are ours. The program was once one that gave each attempt a number of its own, and then it waited for itself.
        for part in ["alive", "log", "index", "lists", "things"] {
            let _ = std::fs::remove_dir_all(target.join(part));
        }
        put(5, &ours);
        let server = Server::start(&first, &target).unwrap();
        server.settle();
        assert_eq!(objects(&target.join("claims")).len(), 1);
        server.stop();
        assert!(bring_back(&target, &place.join("fifth"), None).unwrap().is_newest);
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// A thread of the backup that ends while the server runs would leave its work undone, and nobody would hear of it. So the state says it at once, and nothing is called safe any more.
    #[test]
    fn a_thread_that_ends_says_so() {
        let place = place("ends");
        let target = place.join("target");
        std::fs::create_dir_all(&target).unwrap();
        let store = Store::open(&place.join("store"), &small()).unwrap();
        for stops in [false, true] {
            let common = std::sync::Arc::new(Common::new(Target::Folder(target.clone()), Keys::new(&KEY), "pds.test".to_string(), vec![], rows(&place), store.shipping(), 50, 0, true, 0, Default::default()));
            if stops {
                common.close();
            }
            begin(&common, "backup-test", || {}).unwrap();
            // The thread has the only other one.
            while std::sync::Arc::strong_count(&common) > 1 {
                std::thread::sleep(Duration::from_millis(1));
            }
            match common.status().standing {
                backup::Standing::Refused(why) => assert!(!stops && why.contains("backup-test"), "{why}"),
                _ => assert!(stops, "it says nothing"),
            }
        }
        store.close().unwrap();
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// Lets the housekeeper begin when it is told to.
    struct Word(std::sync::atomic::AtomicBool);

    impl store::ship::Copier for Word {
        fn may_begin(&self) -> bool {
            self.0.load(std::sync::atomic::Ordering::Acquire)
        }
        fn begin(&self, _paths: &[String]) {}
        fn is_there(&self, _paths: &[String]) -> bool {
            true
        }
        fn deleted(&self, _end: Position) {}
    }

    /// Each file with what it has. Of the log's mark and of the lock nobody says that they stay.
    fn bytes_of(store: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        let names = objects(store).into_iter().map(|path| path.strip_prefix(store).unwrap().to_path_buf());
        names.filter(|name| !name.ends_with("log/mark") && !name.ends_with("LOCK")).map(|name| (name.clone(), std::fs::read(store.join(&name)).unwrap())).collect()
    }

    /// Writes until the store says `NotYet` or `Full`, and gives which, with what it has taken.
    fn until_it_stops(store: &Store, rows: &mut BTreeMap<(u32, Vec<u8>), Option<Vec<u8>>>, round: &mut u32) -> store::SubmitError {
        loop {
            *round += 1;
            let its = [(1 + *round % 5, format!("w/{round}").into_bytes(), Some((0..3000u32).map(|n| (n.wrapping_mul(2654435761).wrapping_add(*round * 7919) >> 13) as u8).collect::<Vec<u8>>()))];
            match store.submit(Batch { meta: its.to_vec(), ..empty() }) {
                Ok(_) => rows.extend(its.map(|(owner, key, value)| ((owner, key), value))),
                Err(error) => return error,
            }
            assert!(*round < 100_000, "it takes everything and lets go of nothing");
        }
    }

    /// A store whose housekeeper may not begin yet takes writes until it is full, does nothing by itself, and closes at once. Once it is told, it goes on.
    #[test]
    fn a_store_that_waits_for_the_word() {
        for (name, options) in [("next", Options { tail_bytes: 64 << 20, ..small() }), ("tail", Options { segment_bytes: 8 << 20, ..small() })] {
            for ends in ["told", "closed", "by-hand"] {
                let place = place(&format!("word-{name}-{ends}"));
                let folder = place.join("store");
                let mut rows = BTreeMap::new();
                let mut round = 0;
                {
                    let store = Store::open(&folder, &options).unwrap();
                    for number in 1..6 {
                        assert_eq!(store.reserve_account(), number);
                        let account = vec![(number, format!("did:plc:{number:024}"))];
                        while store.submit(Batch { accounts: account.clone(), ..empty() }).is_err() {
                            std::thread::sleep(Duration::from_millis(1));
                        }
                    }
                    store.close().unwrap();
                }
                let word = std::sync::Arc::new(Word(false.into()));
                let store = Store::open(&folder, &Options { copier: Some(word.clone()), by_hand: ends == "by-hand", ..options.clone() }).unwrap();
                let is_quiet = || {
                    let there: Vec<PathBuf> = bytes_of(&folder).into_keys().collect();
                    there.iter().all(|name| name.starts_with("log") && !name.ends_with("next"))
                };
                let begun = Instant::now();
                let error = until_it_stops(&store, &mut rows, &mut round);
                println!("{name} {ends}: {error:?} after {round} batches, {:?}", begun.elapsed());
                if ends == "by-hand" {
                    // Whoever has no threads says himself when.
                    let until = Instant::now() + Duration::from_secs(20);
                    while !matches!(store.submit(Batch { meta: vec![(1, b"after".to_vec(), Some(b"it".to_vec()))], ..empty() }), Ok(_)) {
                        assert!(Instant::now() < until);
                        while store.sync() {}
                        store.keep();
                    }
                    rows.insert((1, b"after".to_vec()), Some(b"it".to_vec()));
                } else {
                    // However often somebody calls the housekeeper.
                    for _ in 0..300 {
                        until_it_stops(&store, &mut rows, &mut round);
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    assert!(is_quiet(), "it has begun");
                    if ends == "told" {
                        word.0.store(true, std::sync::atomic::Ordering::Release);
                        let begun = Instant::now();
                        for number in 0..500 {
                            let row = [(2, format!("after/{number}").into_bytes(), Some(vec![7; 3000]))];
                            while store.submit(Batch { meta: row.to_vec(), ..empty() }).is_err() {
                                assert!(begun.elapsed() < Duration::from_secs(20), "it takes nothing any more");
                                std::thread::sleep(Duration::from_millis(1));
                            }
                            rows.extend(row.map(|(owner, key, value)| ((owner, key), value)));
                            if number == 0 {
                                println!("   it takes writes again {:?} after the word", begun.elapsed());
                            }
                        }
                    }
                }
                let begun = Instant::now();
                store.close().unwrap();
                assert!(begun.elapsed() < Duration::from_secs(2), "{:?}", begun.elapsed());
                assert!(ends != "closed" || is_quiet());
                drop(store);
                let store = Store::open(&folder, &options).unwrap();
                holds(&store, &rows);
                store.close().unwrap();
                std::fs::remove_dir_all(&place).unwrap();
            }
        }
    }

    /// As `an_older_copy_that_is_refused_stays_as_it_was`, but byte by byte, with a copy that was made while the server wrote, and with one that was closed.
    #[test]
    fn a_refused_copy_byte_by_byte() {
        for is_closed in [true, false] {
            let (place, target, first, mut server) = place_with_server(if is_closed { "bytes" } else { "bytes-torn" }, 3);
            let older = place.join("older");
            if is_closed {
                let rows = server.stop();
                copy_all(&first, &older);
                server = Server::start(&first, &target).unwrap();
                server.rows = rows;
            } else {
                // Somebody copies the files of a server that runs, and gets a half of the group that is on its way.
                copy_all(&first, &older);
                let log = objects(&older.join("store/log")).into_iter().filter(|path| path.file_name().unwrap().len() > 10).next_back().unwrap();
                let bytes = std::fs::read(&log).unwrap();
                let end = bytes.iter().rposition(|byte| *byte != 0).unwrap();
                let mut torn = bytes.clone();
                // A part of a group that was on its way, behind the last one.
                let at = (end + 1).next_multiple_of(4096);
                torn[at + 100..at + 3000].fill(77);
                std::fs::write(&log, torn).unwrap();
            }
            fill(&mut server, 1..11, 3);
            server.settle();
            server.stop();
            let look = |folder: &Path| {
                let store = Store::open(folder, &Options { by_hand: true, ..small() }).unwrap();
                let end = store.shipping().durable();
                store.close().unwrap();
                end
            };
            // Where it ends for whoever renumbers it without a start before.
            copy_all(&older, &place.join("look"));
            let end = look(&place.join("look/store"));
            let before = bytes_of(&older.join("store"));
            let start = |millis: u64| {
                let backup = Backup::new(Some(settings(&target)));
                let store = backup.open_store(&older.join("store"), Options { segment_age_ms: 0, tail_bytes: 4 << 10, checkpoint_age_ms: 0, keep_events_ms: 0, mark_ms: 10, ..small() }).unwrap();
                std::thread::sleep(Duration::from_millis(millis));
                let why = backup.start(&store, &older.join("store"), "pds.test", &[("session", b"secret")], &rows_of(&older)).unwrap_err();
                assert!(why.contains("OLDER THAN ITS BACKUP"), "{why}");
            };
            // More than once, and the store closes as it is dropped.
            for millis in [300, 0, 50] {
                start(millis);
            }
            let after = bytes_of(&older.join("store"));
            let changed: Vec<String> = before.keys().chain(after.keys()).collect::<std::collections::BTreeSet<_>>().into_iter().filter(|name| before.get(*name) != after.get(*name))
                .map(|name| format!("{}: {:?} and {:?} bytes", name.display(), before.get(name).map(Vec::len), after.get(name).map(Vec::len))).collect();
            println!("closed {is_closed}: changed {changed:?}");
            assert_eq!(look(&older.join("store")), end);
            assert_eq!(renumber(&target, &older, true).unwrap().from, end);
            if is_closed {
                assert!(changed.iter().all(|what| what.contains("CLAIM-") || what.contains("log/next")), "{changed:?}");
            }
            std::fs::remove_dir_all(&place).unwrap();
        }
    }

    /// An older copy that ran for a while without its backup, as when the bucket was away, and wrote things of its own. Meanwhile the old server had gone on behind the copy for `old` rounds, and the copy for `own`. Then somebody
    /// said `renumber`. Gives the target, the copy and what it has.
    fn a_copy_of_its_own(place: &Path, first: &Path, target: &Path, server: Server, old: u32, own: u32, touches: bool) -> (PathBuf, BTreeMap<(u32, Vec<u8>), Option<Vec<u8>>>, Jump) {
        let rows = server.stop();
        let copy = place.join("copy");
        copy_all(first, &copy);
        let mut server = Server::start_with(first, target, if touches { Options { tail_bytes: 4 << 10, ..small() } } else { small() }, 0).unwrap();
        if touches {
            std::thread::sleep(Duration::from_millis(500));
        }
        server.rows = rows.clone();
        for round in 0..old {
            fill(&mut server, 1..11, 3 + round);
        }
        server.settle();
        server.stop();
        // The copy, with nobody that it asks. Without a round it is as it was, but for a new file of the log.
        let options = Options { segment_age_ms: if own == 0 { 0 } else { 6 * 3_600_000 }, ..small() };
        let mut alone = Server { folder: copy.clone(), target: place.join("nowhere"), store: Store::open(&copy.join("store"), &options).unwrap(), backup: Backup::new(None), rows };
        for round in 0..own {
            for number in 1..11 {
                alone.write(Batch { meta: vec![(number, format!("own/{round}").into_bytes(), Some(format!("of the copy, {number} {round}").into_bytes()))], ..empty() });
            }
        }
        std::thread::sleep(Duration::from_millis(300));
        alone.store.close().unwrap();
        let rows = std::mem::take(&mut alone.rows);
        drop(alone);
        assert!(Server::start(&copy, target).is_err_and(|why| why.contains("OLDER THAN ITS BACKUP")), "{old} {own}: an older copy goes on");
        let jump = renumber(target, &copy, true).unwrap();
        (copy, rows, jump)
    }

    /// What a restore of the newest point has that isn't as this server had it. A row of the old server is as wrong as one that is missing.
    fn wrong_in_a_restore(target: &Path, to: &Path, rows: &BTreeMap<(u32, Vec<u8>), Option<Vec<u8>>>) -> Result<(), String> {
        let restored = bring_back(target, to, None)?;
        if !restored.is_newest {
            return Err(format!("not the newest: {:?}", restored.short));
        }
        drop(restored);
        let store = Store::open(&to.join("store"), &small()).map_err(|error| error.to_string())?;
        let mut there = BTreeMap::new();
        for number in 1..11 {
            let view = store.view(number, Reads::Wait).ok_or(format!("account {number} is gone"))?;
            for prefix in [&b"r/"[..], b"own/"] {
                for (key, _) in view.scan_meta(prefix, None, 100_000).map_err(|error| format!("account {number}: {error:?}"))? {
                    there.insert((number, key.clone()), view.meta(&key).map_err(|error| format!("account {number}: {error:?}"))?);
                }
            }
        }
        store.close().unwrap();
        let wanted: BTreeMap<_, _> = rows.iter().filter(|(_, value)| value.is_some()).map(|(key, value)| (key.clone(), value.clone())).collect();
        let name = |key: Option<&(u32, Vec<u8>)>| key.map(|(owner, key)| format!("{} of {owner}", String::from_utf8_lossy(key)));
        let lacks = name(wanted.iter().find(|(key, value)| there.get(*key) != Some(*value)).map(|(key, _)| key));
        let foreign = name(there.keys().find(|key| !wanted.contains_key(*key)));
        if lacks.is_none() && foreign.is_none() { Ok(()) } else { Err(format!("it lacks {lacks:?}, and has {foreign:?} of the other server")) }
    }

    /// From then on a restore has to bring what that server has, and nothing of what the old one wrote behind the copy, though the logs of both have the same positions.
    #[test]
    fn a_copy_that_went_on_by_itself() {
        let mut wrong = Vec::new();
        // `touches`: the old server's store has written an empty batch first, as the copy's store does at the beginning of its new file. So both logs have the same bytes there, in different files.
        for (old, own, touches) in [(3, 0, false), (3, 1, false), (1, 3, false), (12, 2, false), (3, 0, true)] {
            let (place, target, first, server) = place_with_server(&format!("own-{old}-{own}-{touches}"), 3);
            let (copy, rows, _) = a_copy_of_its_own(&place, &first, &target, server, old, own, touches);
            let mut server = Server::start(&copy, &target).unwrap();
            server.rows = rows;
            fill(&mut server, 1..11, 40);
            server.settle();
            let rows = server.stop();
            if let Err(what) = wrong_in_a_restore(&target, &place.join("again"), &rows) {
                wrong.push(format!("{old} {own} {touches}: {what}"));
            }
            std::fs::remove_dir_all(&place).unwrap();
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// A server that was restored has only just begun, and hasn't written anything yet. What it began with is the newest state, and anything from before that is an older one: then all sessions end, and somebody has to hear it.
    #[test]
    fn a_life_that_has_only_begun() {
        let (place, target, _, mut server) = place_with_server("only-begun", 2);
        std::thread::sleep(Duration::from_millis(300));
        let early = backup::when::now_ms();
        std::thread::sleep(Duration::from_millis(300));
        fill(&mut server, 1..11, 2);
        server.settle();
        std::thread::sleep(Duration::from_millis(300));
        let before = backup::when::now_ms();
        std::thread::sleep(Duration::from_millis(300));
        fill(&mut server, 1..11, 3);
        server.settle();
        server.stop();
        // Somebody goes back on purpose. What was written after that must not come back by itself.
        let second = place.join("second");
        let chosen = bring_back(&target, &second, Some(before)).unwrap().point;
        assert!(chosen.at < log_of(&target).last().unwrap().0.end);
        let server = Server::start(&second, &target).unwrap();
        assert_eq!(server.backup.status().remove(0).status.standing, backup::Standing::Life(2));
        // As if it had ended with its claim.
        server.stop();
        for (piece, path) in log_of(&target) {
            if piece.life == 2 {
                std::fs::remove_file(path).unwrap();
            }
        }
        for sign in objects(&target.join("alive")).into_iter().filter(|path| path.to_str().unwrap().contains("00000002")) {
            std::fs::remove_file(sign).unwrap();
        }
        let newest = bring_back(&target, &place.join("newest"), None).unwrap();
        assert!(newest.is_newest && newest.short.is_none() && (newest.point.life, newest.point.at) == (1, chosen.at), "{:?}", newest.short);
        let checked = checking::check(&Target::Folder(target.clone()), &Keys::new(&KEY), &rows_of(&second), 0, false).unwrap();
        assert!((checked.point.life, checked.point.at) == (1, chosen.at) && checked.short.is_none(), "{:?}", checked.short);
        let older = bring_back(&target, &place.join("older"), Some(early)).unwrap();
        assert!(older.point.at < newest.point.at && !older.is_newest);
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// Somebody goes back to a moment before an earlier restore, and that server ends when it has only begun. Then all that the one in between wrote was given up too, and doesn't come back by itself.
    #[test]
    fn a_life_that_was_given_up_as_a_whole() {
        let (place, target, _, mut server) = place_with_server("given-up", 2);
        std::thread::sleep(Duration::from_millis(300));
        let before = backup::when::now_ms();
        std::thread::sleep(Duration::from_millis(300));
        fill(&mut server, 1..11, 2);
        server.settle();
        let rows = server.stop();
        let second = place.join("second");
        drop(bring_back(&target, &second, None).unwrap());
        let mut server = Server::start(&second, &target).unwrap();
        server.rows = rows;
        fill(&mut server, 1..11, 3);
        server.settle();
        std::thread::sleep(Duration::from_millis(300));
        let in_between = backup::when::now_ms();
        server.stop();
        let third = place.join("third");
        let chosen = bring_back(&target, &third, Some(before)).unwrap().point;
        assert_eq!(chosen.life, 1);
        let server = Server::start(&third, &target).unwrap();
        assert_eq!(server.backup.status().remove(0).status.standing, backup::Standing::Life(3));
        server.stop();
        for path in log_of(&target).into_iter().filter(|(piece, _)| piece.life == 3).map(|(_, path)| path).chain(objects(&target.join("alive")).into_iter().filter(|path| path.to_str().unwrap().contains("00000003"))) {
            std::fs::remove_file(path).unwrap();
        }
        let newest = bring_back(&target, &place.join("newest"), None).unwrap();
        assert!(newest.is_newest && newest.short.is_none() && (newest.point.life, newest.point.at) == (1, chosen.at), "{:?} {:?}", newest.point, newest.short);
        let checked = checking::check(&Target::Folder(target.clone()), &Keys::new(&KEY), &rows_of(&third), 0, false).unwrap();
        assert_eq!((checked.point.life, checked.point.at), (1, chosen.at));
        assert!((1..=before).contains(&checked.oldest_ms), "{}", checked.oldest_ms);
        // Whoever names a moment from there gets it, and it isn't the newest state.
        let named = bring_back(&target, &place.join("named"), Some(in_between)).unwrap();
        assert!(named.point.life == 2 && !named.is_newest && named.short.is_none(), "{:?} {:?}", named.point, named.short);
        // If nothing else is there any more that comes back by itself too, and the last line says what it is.
        for path in log_of(&target).into_iter().filter(|(piece, _)| piece.life == 1 && piece.end <= chosen.at).map(|(_, path)| path).take(1) {
            std::fs::remove_file(path).unwrap();
        }
        for path in objects(&target.join("index")).into_iter().filter(|path| path.to_str().unwrap().contains("00000001")) {
            std::fs::remove_file(path).unwrap();
        }
        match bring_back(&target, &place.join("left"), None) {
            Ok(left) => assert!(left.point.life == 2 && !left.is_newest && left.short.is_some_and(|short| short.contains("given up"))),
            Err(why) => assert!(why.contains("none of the points"), "{why}"),
        }
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// If a life goes on from none, the whole log of its server is there from the beginning on, and yet nobody could make a store of that alone, as no replay goes over a jump. So nothing is safe before a checkpoint is there.
    #[test]
    fn a_life_that_goes_on_from_none_needs_a_checkpoint() {
        let (place, target, first, server) = place_with_server("needs", 3);
        let (copy, rows, jump) = a_copy_of_its_own(&place, &first, &target, server, 12, 1, false);
        let index = target.join("index/00000002");
        std::fs::create_dir_all(&index).unwrap();
        std::fs::set_permissions(&index, std::os::unix::fs::PermissionsExt::from_mode(0o500)).unwrap();
        let mut server = Server::start(&copy, &target).unwrap();
        server.rows = rows;
        let begun = Instant::now();
        let mut is_shut = true;
        while server.backup.status().remove(0).safe_for.is_none() {
            assert!(begun.elapsed() < Duration::from_secs(90), "nothing is ever safe");
            if is_shut && begun.elapsed() > Duration::from_secs(3) {
                // Whoever restores it now gets what the old server had, and hears that.
                let restored = bring_back(&target, &place.join("before"), None).unwrap();
                assert!(restored.point.life == 1 && !restored.is_newest && restored.short.as_ref().is_some_and(|short| short.contains("FROM THE SERVER BEFORE")), "{:?}", restored.short);
                std::fs::set_permissions(&index, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
                is_shut = false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!is_shut, "it calls something safe that nobody can restore");
        assert_eq!(wrong_in_a_restore(&target, &place.join("again"), &server.rows), Ok(()));
        server.stop();
        // If it ended before its log was there up to the jump, that has come less far than the old server's, by the positions.
        for path in log_of(&target).into_iter().filter(|(piece, _)| piece.life == 2 && piece.end > jump.from).map(|(_, path)| path).chain(objects(&index)).chain(objects(&target.join("alive")).into_iter().filter(|path| path.to_str().unwrap().contains("00000002"))) {
            std::fs::remove_file(path).unwrap();
        }
        let restored = bring_back(&target, &place.join("early"), None).unwrap();
        assert!(restored.point.life == 1 && restored.point.at > jump.from && !restored.is_newest && restored.short.as_ref().is_some_and(|short| short.contains("FROM THE SERVER BEFORE")), "{:?}", restored.short);
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// The same with a program from before that was mended, which took the old server's log for the front of this one's by the positions alone. The next start notices it, and the backup begins anew.
    #[test]
    fn a_life_on_what_another_server_wrote() {
        // `again`: nobody has started that server with this program. Instead an older copy of it was put back, and somebody has said `renumber` once more. So the life in front of the new one is as it should be, and the one before that isn't.
        for again in [false, true] {
            let (place, target, first, server) = place_with_server(&format!("mixed-{again}"), 3);
            let keys = Keys::new(&KEY);
            let (mut copy, rows, jump) = a_copy_of_its_own(&place, &first, &target, server, 12, 2, false);
            let mut server = Server::start(&copy, &target).unwrap();
            server.rows = rows;
            fill(&mut server, 1..11, 40);
            server.settle();
            let mut rows = server.stop();
            let older = place.join("older");
            if again {
                copy_all(&copy, &older);
                let mut server = Server::start(&copy, &target).unwrap();
                server.rows = rows.clone();
                fill(&mut server, 1..11, 41);
                server.settle();
                let newer = server.stop();
                assert!(newer != rows);
            }
            // The claim of that program said that it goes on from life 1, and what our own log has from before that wasn't sent.
            let path = objects(&target.join("claims")).into_iter().find(|path| path.to_str().unwrap().contains("00000002")).unwrap();
            let name = name_of(&target, &path);
            let claim = Claim::read(&keys.open(&name, std::fs::read(&path).unwrap()).unwrap()).unwrap();
            assert_eq!(claim.base, Some(Base { life: 0, at: jump.from }));
            std::fs::write(&path, keys.seal(&name, &Claim { base: Some(Base { life: 1, at: jump.from }), jumps: vec![], ..claim }.write()).unwrap()).unwrap();
            for (piece, path) in log_of(&target) {
                if piece.life == 2 && piece.end <= jump.from {
                    std::fs::remove_file(path).unwrap();
                }
            }
            if again {
                assert!(Server::start(&older, &target).is_err_and(|why| why.contains("OLDER THAN ITS BACKUP")));
                renumber(&target, &older, true).unwrap();
                copy = older;
            } else {
                assert!(wrong_in_a_restore(&target, &place.join("mixed"), &rows).is_err(), "nothing is wrong with it");
            }
            // It begins anew once.
            for round in [42, 43] {
                let mut server = Server::start(&copy, &target).unwrap();
                assert_eq!(server.backup.status().remove(0).status.standing, backup::Standing::Life(3));
                server.rows = rows;
                fill(&mut server, 1..11, round);
                server.settle();
                rows = server.stop();
            }
            assert_eq!(wrong_in_a_restore(&target, &place.join("again"), &rows), Ok(()));
            std::fs::remove_dir_all(&place).unwrap();
        }
    }

    /// An older copy that ran for so long without its backup that its log doesn't have the place any more at which the two servers parted. Then nobody can tell that it is one, and it is taken for a server whose bucket was away.
    /// What the backup has from then on is right all the same: it begins with a gap, and with a checkpoint of this server.
    #[test]
    fn a_copy_that_ran_by_itself_for_days() {
        let (place, target, first, server) = place_with_server("days", 3);
        let rows = server.stop();
        let copy = place.join("copy");
        copy_all(&first, &copy);
        let mut server = Server::start(&first, &target).unwrap();
        server.rows = rows.clone();
        fill(&mut server, 1..11, 3);
        server.settle();
        server.stop();
        let end = log_of(&target).last().unwrap().0.end;
        let options = Options { tail_bytes: 4 << 10, keep_events_ms: 1000, ..small() };
        let mut alone = Server { folder: copy.clone(), target: place.join("nowhere"), store: Store::open(&copy.join("store"), &options).unwrap(), backup: Backup::new(None), rows };
        let mut round = 0;
        while alone.store.shipping().segments()[0] < end {
            assert!(round < 5000, "the log never lets go of anything");
            for number in 1..11 {
                alone.write(Batch { meta: vec![(number, format!("own/{}", round % 50).into_bytes(), Some(vec![round as u8; 2000]))], ..empty() });
            }
            round += 1;
        }
        alone.store.close().unwrap();
        let rows = std::mem::take(&mut alone.rows);
        drop(alone);
        let mut server = Server::start(&copy, &target).unwrap();
        server.rows = rows;
        fill(&mut server, 1..11, 40);
        server.settle();
        assert_eq!(server.backup.status().remove(0).status.standing, backup::Standing::Life(1));
        let rows = server.stop();
        assert_eq!(wrong_in_a_restore(&target, &place.join("again"), &rows), Ok(()));
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// Two servers that have parted may each have written a file of an account at the same place of its log. Then both have one name, and what the bucket has may be the other one's, as long as ours is.
    #[test]
    fn a_file_of_the_other_server_with_the_same_name() {
        let (place, target, first, server) = place_with_server("same-name", 3);
        let rows = server.stop();
        // Until our own log doesn't name the accounts' files any more, so that only the comparison finds them.
        let due = || Options { tail_bytes: 4 << 10, keep_events_ms: 1000, ..small() };
        let mut server = Server::start_with(&first, &target, due(), 0).unwrap();
        server.rows = rows;
        let begins = |server: &Server| server.store.shipping().segments()[0];
        let mut round = 3;
        fill(&mut server, 1..11, round);
        while begins(&server) == server.store.shipping().origin() {
            assert!(round < 400, "the log never lets go of anything");
            round += 1;
            fill(&mut server, 1..2, round);
        }
        server.settle();
        let (copy, rows, _) = a_copy_of_its_own(&place, &first, &target, server, 1, 1, false);
        let keys = Keys::new(&KEY);
        let store = Store::open(&copy.join("store"), &Options { by_hand: true, ..small() }).unwrap();
        let named: Vec<String> = (2..11).flat_map(|number| store.view(number, Reads::Wait).unwrap().file_names()).collect();
        store.close().unwrap();
        drop(store);
        let theirs = |path: &str| there(&target, &names::thing(&keys.of_file(path), Part { number: 0, count: 1 }));
        let mut changed = Vec::new();
        for path in named.iter().filter(|path| theirs(path).exists()) {
            let name = names::thing(&keys.of_file(path), Part { number: 0, count: 1 });
            let mut text = keys.open(&name, std::fs::read(theirs(path)).unwrap()).unwrap();
            let middle = text.len() / 2;
            text[middle] ^= 1;
            std::fs::write(theirs(path), keys.seal(&name, &text).unwrap()).unwrap();
            changed.push(path.clone());
        }
        assert!(!changed.is_empty(), "no account has a file there");
        let mut server = Server::start(&copy, &target).unwrap();
        server.rows = rows;
        server.settle();
        let rows = server.stop();
        for path in &changed {
            let name = names::thing(&keys.of_file(path), Part { number: 0, count: 1 });
            assert!(keys.open(&name, std::fs::read(theirs(path)).unwrap()).unwrap() == std::fs::read(copy.join("store").join(path)).unwrap(), "{path} is the other server's");
        }
        assert_eq!(wrong_in_a_restore(&target, &place.join("again"), &rows), Ok(()));
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// Somebody puts an older copy back and starts the server. It refuses that, and until then its store must not have done anything by itself: a new file of the log, or another batch, would stand where the old server's log has
    /// something else. Then `renumber` would take these numbers for ones that both have, and whoever has an event from there wouldn't hear that it is lost.
    #[test]
    fn an_older_copy_that_is_refused_stays_as_it_was() {
        let (place, target, first, server) = place_with_server("older", 3);
        let rows = server.stop();
        let older = place.join("older");
        copy_all(&first, &older);
        // Where its log ends, and its files, but for an empty one that a start removes. Whoever looks takes a copy, as another server may have it open.
        let as_it_is = |folder: &Path| {
            let look = place.join("look");
            let _ = std::fs::remove_dir_all(&look);
            copy_all(folder, &look);
            let names: Vec<PathBuf> = objects(&look.join("store")).iter().map(|path| path.strip_prefix(&look).unwrap().to_path_buf()).filter(|name| !name.ends_with("log/next")).collect();
            let store = Store::open(&look.join("store"), &Options { by_hand: true, ..small() }).unwrap();
            let end = store.shipping().durable();
            store.close().unwrap();
            (end, names)
        };
        let before = as_it_is(&older);
        let mut server = Server::start(&first, &target).unwrap();
        server.rows = rows;
        fill(&mut server, 1..11, 3);
        server.settle();
        server.stop();
        // A new file of the log is due, and so are files of all accounts. With a bucket it takes a while until the server knows whose data these are.
        let backup = Backup::new(Some(settings(&target)));
        let store = backup.open_store(&older.join("store"), Options { segment_age_ms: 0, tail_bytes: 4 << 10, ..small() }).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        let why = backup.start(&store, &older.join("store"), "pds.test", &[("session", b"secret")], &rows_of(&older)).unwrap_err();
        assert!(why.contains("OLDER THAN ITS BACKUP"), "{why}");
        assert_eq!(as_it_is(&older), before);
        store.close().unwrap();
        // So the numbers that are lost begin where the copy ends.
        let again = place.join("again");
        copy_all(&older, &again);
        assert_eq!(renumber(&target, &again, true).unwrap().from, before.0);
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// More is written than the line takes. Then what is safe is behind, and goes on all the same.
    #[test]
    fn what_is_safe_while_it_is_behind() {
        let (place, target, first, server) = place_with_server("behind", 2);
        let rows = server.stop();
        let mut server = Server::start_with(&first, &target, small(), 600_000).unwrap();
        server.rows = rows;
        server.settle();
        let begun = Instant::now();
        // The moments that it calls safe since it was behind. All of the time there are some pieces that wait, however fast the disk is.
        let (mut moments, mut round) = (std::collections::BTreeSet::new(), 2);
        while moments.len() < 3 {
            assert!(begun.elapsed() < Duration::from_secs(90), "what is safe stands still: {moments:?}");
            let (now, report) = (begun.elapsed().as_millis() as u64, server.backup.status().remove(0));
            let waits = report.durable - report.status.shipped;
            if waits < 1 << 20 {
                // It may have been through a moment ago.
                moments.clear();
            } else {
                moments.extend(report.safe_for.map(|ago| now.saturating_sub(ago) / 100));
            }
            if waits < 3 << 20 {
                fill(&mut server, 1..11, round);
                round += 1;
            } else {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        server.settle();
        server.stop();
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// A piece in the middle of the log is spoilt. The server finds that a day after its last list, and until it has sent all of the log from there on once more a restore ends in front of it. So that is what it calls safe.
    #[test]
    fn what_is_safe_while_the_log_is_mended() {
        let (place, target, first, server) = place_with_server("mended", 25);
        let rows = server.stop();
        let all = log_of(&target);
        let piece = all[all.len() / 4].0;
        for (_, path) in all.iter().filter(|(its, _)| its.start < piece.end && its.end > piece.start) {
            std::fs::write(path, b"spoilt").unwrap();
        }
        for path in objects(&target.join("lists")) {
            std::fs::File::options().write(true).open(path).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(25 * 3600)).unwrap();
        }
        // What comes behind it is more than one piece, and the second has to wait for the rate.
        let mut server = Server::start_with(&first, &target, small(), 300_000).unwrap();
        server.rows = rows;
        let (begun, mut was_safe, mut was_mended) = (Instant::now(), false, false);
        loop {
            assert!(begun.elapsed() < Duration::from_secs(90), "it is never mended: {was_safe} {was_mended}");
            let report = server.backup.status().remove(0);
            if report.status.is_mending {
                was_mended = true;
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
                assert!(report.safe_for.is_none_or(|ago| now - ago <= piece.time_ms), "it calls something safe that nobody can restore");
            } else if was_mended {
                break;
            }
            was_safe |= report.safe_for.is_some();
            std::thread::sleep(Duration::from_millis(5));
        }
        server.settle();
        assert!(server.backup.status().remove(0).safe_for.is_some());
        let restored = bring_back(&target, &place.join("second"), None).unwrap();
        assert!(restored.is_newest && restored.short.is_none(), "{:?}", restored.short);
        holds(&Store::open(&place.join("second/store"), &small()).unwrap(), &server.rows);
        server.stop();
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// The log had to let go of something before it was sent. The last checkpoint was there before that, and needs what is gone, so it is of no use for any point behind the gap, and has to be sent again as one that needs less.
    #[test]
    fn a_checkpoint_from_before_a_gap() {
        let (place, target, first, server) = place_with_server("lost", 1);
        let keys = Keys::new(&KEY);
        let rows = server.stop();
        let mut server = Server::start_with(&first, &target, Options { keep_events_ms: 1000, ..small() }, 0).unwrap();
        server.rows = rows;
        let mut round = 1;
        // Until our own log doesn't have all of it any more.
        let begins = |server: &Server| server.store.shipping().segments()[0];
        while begins(&server) == server.store.shipping().origin() {
            assert!(round < 200, "the log never lets go of anything");
            fill(&mut server, 1..11, round);
            server.settle();
            round += 1;
        }
        let ours = begins(&server);
        let rows = server.stop();
        // As it would have been: the last one was sent when the log still had more, and some of that didn't get there.
        let gone: Vec<_> = log_of(&target).into_iter().filter(|(piece, _)| piece.end <= ours).collect();
        let (before, path) = gone.last().unwrap();
        for (piece, path) in &gone {
            if piece.end > before.start {
                std::fs::remove_file(path).unwrap();
            }
        }
        assert!(!path.exists());
        let sent = objects(&target.join("index"));
        let newest = sent.iter().map(|path| names::Checkpoint::read(&name_of(&target, path)).unwrap().0).max_by_key(|checkpoint| checkpoint.from).unwrap();
        for path in sent {
            let (checkpoint, part) = names::Checkpoint::read(&name_of(&target, &path)).unwrap();
            if checkpoint == newest {
                let text = keys.open(&checkpoint.name(part), std::fs::read(&path).unwrap()).unwrap();
                let name = names::Checkpoint { oldest: before.start, ..checkpoint }.name(part);
                std::fs::write(there(&target, &name), keys.seal(&name, &text).unwrap()).unwrap();
            }
            std::fs::remove_file(path).unwrap();
        }
        assert!(bring_back(&target, &place.join("second"), None).map_or(true, |restored| !restored.is_newest), "there is no gap");
        // For a while no checkpoint can be written there.
        let index = there(&target, &newest.name(Part { number: 0, count: 1 })).parent().unwrap().to_path_buf();
        std::fs::set_permissions(&index, std::os::unix::fs::PermissionsExt::from_mode(0o500)).unwrap();
        // It keeps what it has.
        let mut server = Server::start(&first, &target).unwrap();
        server.rows = rows;
        let begun = Instant::now();
        let mut is_shut = true;
        while server.backup.status().remove(0).safe_for.is_none() {
            assert!(begun.elapsed() < Duration::from_secs(90), "nothing is ever safe");
            if is_shut && begun.elapsed() > Duration::from_secs(3) {
                std::fs::set_permissions(&index, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
                is_shut = false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!is_shut, "it calls something safe that nobody can restore");
        let restored = bring_back(&target, &place.join("third"), None).unwrap();
        assert!(restored.is_newest && restored.short.is_none(), "{:?}", restored.short);
        holds(&Store::open(&place.join("third/store"), &small()).unwrap(), &server.rows);
        server.stop();
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// A restore brings each file of the log from its beginning, also what the checkpoint has already. So a check looks at all of that too, without being asked to read everything.
    #[test]
    fn a_piece_in_front_of_the_checkpoint_is_spoilt() {
        let (place, target, first, mut server) = place_with_server("front", 6);
        let keys = Keys::new(&KEY);
        let front = || -> Vec<(names::Piece, PathBuf)> {
            let checkpoint = objects(&target.join("index")).into_iter().map(|path| names::Checkpoint::read(&name_of(&target, &path)).unwrap().0).max_by_key(|checkpoint| checkpoint.end);
            // Small ones that a larger one has are of no use, and stay for two days.
            let log = log_of(&target);
            let is_covered = |piece: &names::Piece| log.iter().any(|(other, _)| other != piece && other.life == piece.life && other.start <= piece.start && other.end >= piece.end);
            log.iter().filter(|(piece, _)| !is_covered(piece)).cloned().filter(|(piece, _)| checkpoint.is_some_and(|checkpoint| piece.end <= checkpoint.from && piece.start >= checkpoint.oldest)).collect()
        };
        let begun = Instant::now();
        let mut round = 6;
        loop {
            // Until the last checkpoint is in the middle of a file of the log.
            while front().is_empty() {
                assert!(begun.elapsed() < Duration::from_secs(300), "{round} rounds");
                fill(&mut server, 1..11, round);
                server.settle();
                round += 1;
            }
            // It may send another one when it ends.
            server.stop();
            if !front().is_empty() {
                break;
            }
            server = Server::start(&first, &target).unwrap();
        }
        let front = front();
        // As if a list had been made at the end. All that it needs is there, whatever has come since the one that it is made of.
        let end = log_of(&target).last().unwrap().0.end;
        for path in objects(&target.join("lists")) {
            let (list, part) = List::read(&name_of(&target, &path)).unwrap();
            let text = keys.open(&list.name(part), std::fs::read(&path).unwrap()).unwrap();
            let name = List { start: end, end, time_ms: list.time_ms + 1, ..list }.name(part);
            std::fs::write(there(&target, &name), keys.seal(&name, &text).unwrap()).unwrap();
        }
        let check = || checking::check(&Target::Folder(target.clone()), &keys, &rows_of(&first), 0, false);
        assert!(check().is_ok_and(|checked| checked.short.is_none() && checked.damaged_there.is_empty()));
        for (piece, path) in front {
            let good = std::fs::read(&path).unwrap();
            std::fs::write(&path, b"spoilt").unwrap();
            assert!(check().map_or(true, |checked| checked.damaged_there.contains(&piece.name())), "{piece:?}");
            std::fs::write(&path, good).unwrap();
        }
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// Each piece of the log says up to where all was there that the log names. If files came after the last one, only the last sign says so. What was there and has gone since isn't on its way.
    #[test]
    fn a_file_that_has_gone_isnt_on_its_way() {
        let (place, target, first, mut server) = place_with_server("gone", 10);
        for round in 10.. {
            fill(&mut server, 1..11, round);
            if (1..11).any(|number| !server.store.view(number, Reads::Wait).unwrap().file_names().is_empty()) {
                break;
            }
        }
        server.settle();
        server.stop();
        let keys = Keys::new(&KEY);
        let log = log_of(&target);
        let begin = log[0].0.start;
        for (name, path) in &log {
            let mut piece = backup::texts::Piece::read(&keys.open(&name.name(), std::fs::read(path).unwrap()).unwrap()).unwrap();
            piece.whole = begin;
            std::fs::write(path, keys.seal(&name.name(), &piece.write()).unwrap()).unwrap();
        }
        let store = Store::open(&first.join("store"), &small()).unwrap();
        let position = |path: &str| store::names::parse_file(path.rsplit_once('/').unwrap().1).unwrap().1;
        let (number, file) = (1..11).flat_map(|number| store.view(number, Reads::Wait).unwrap().file_names().into_iter().map(move |path| (number, path))).max_by_key(|(_, path)| position(path)).unwrap();
        store.close().unwrap();
        std::fs::remove_file(there(&target, &names::thing(&keys.of_file(&file), Part { number: 0, count: 1 }))).unwrap();
        let check = || checking::check(&Target::Folder(target.clone()), &keys, &rows_of(&first), 0, false).unwrap();
        let checked = check();
        assert!(!checked.is_all && checked.missing_files == [file.clone()] && checked.coming.is_empty(), "{:?} {:?}", checked.missing_files, checked.coming);
        let restored = bring_back(&target, &place.join("second"), None).unwrap();
        assert!(restored.broken.len() == 1 && restored.broken[0].account == number && restored.broken[0].whole_ms.is_some(), "{:?}", restored.broken);
        // The same without that word: nobody knows better than that it was still to come.
        let path = there(&target, "alive/00000001");
        let sign = Alive::read(&keys.open("alive/00000001", std::fs::read(&path).unwrap()).unwrap()).unwrap();
        std::fs::write(&path, keys.seal("alive/00000001", &Alive { whole: begin, ..sign }.write()).unwrap()).unwrap();
        let checked = check();
        assert!(checked.is_all && checked.missing_files.is_empty() && checked.coming.len() == 1 && checked.coming[0].1 == file && checked.coming[0].0 > 0, "{:?} {:?}", checked.missing_files, checked.coming);
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// Somebody has kept a sign of another server, or of this one from before it was moved, and puts it there again and again. No server is kept from starting by that, and none stops its backup.
    #[test]
    fn an_old_sign_that_comes_again() {
        let (place, target, first, server) = place_with_server("signs", 3);
        let rows = server.stop();
        let path = there(&target, "alive/00000001");
        let keys = Keys::new(&KEY);
        // As of a server that hasn't ended, in another folder.
        let sign = Alive::read(&keys.open("alive/00000001", std::fs::read(&path).unwrap()).unwrap()).unwrap();
        let old = |back: u64| keys.seal("alive/00000001", &Alive { process: "another".into(), folder: "elsewhere".into(), is_over: false, time_ms: sign.time_ms - back, ..sign.clone() }.write()).unwrap();
        std::fs::write(&path, old(60_000)).unwrap();
        let begun = Instant::now();
        let mut server = Server::start(&first, &target).unwrap();
        server.rows = rows;
        assert!(begun.elapsed() < Duration::from_secs(12), "{:?}", begun.elapsed());
        // It is there, and its backup waits to see whether that server goes on.
        let status = server.backup.status().remove(0).status;
        assert!(status.standing == backup::Standing::Unknown && status.waits.is_some_and(|why| why.contains("isn't from this folder")));
        fill(&mut server, 1..11, 3);
        // One that does goes on by itself.
        std::fs::write(&path, old(0)).unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        while !server.backup.status().remove(0).status.waits.is_some_and(|why| why.contains("ANOTHER SERVER")) {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(100));
        }
        // It ends.
        std::fs::File::open(&path).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(181)).unwrap();
        server.settle();
        // While it runs, all that somebody has kept is older than its start.
        let stop = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for back in (0..1000).rev() {
                    std::fs::write(&path, old(back * 1000)).unwrap();
                    std::thread::sleep(Duration::from_millis(100));
                    if stop.load(std::sync::atomic::Ordering::Relaxed) {
                        return;
                    }
                }
            });
            for round in 4..70 {
                fill(&mut server, 1..11, round);
                std::thread::sleep(Duration::from_secs(1));
                assert!(matches!(server.backup.status().remove(0).status.standing, backup::Standing::Life(1)), "it has stopped its backup for an old sign");
            }
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        server.settle();
        server.stop();
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// The first start of restored data is the one that an old server keeps from beginning. It takes a sign that nobody can have had before, and that one only once.
    #[test]
    fn a_first_start_and_signs_that_come_again() {
        let (place, target, _, server) = place_with_server("first-signs", 3);
        let keys = Keys::new(&KEY);
        let path = there(&target, "alive/00000001");
        // It isn't stopped in good order.
        let killed = std::fs::read(&path).unwrap();
        let rows = server.stop();
        std::fs::write(&path, &killed).unwrap();
        let second = place.join("second");
        bring_back(&target, &second, None).unwrap();
        let sign = Alive::read(&keys.open("alive/00000001", killed).unwrap()).unwrap();
        assert!(!sign.is_over);
        let at = |later: u64| keys.seal("alive/00000001", &Alive { time_ms: sign.time_ms + later, ..sign.clone() }.write()).unwrap();
        let begin = || with(&target, &second, |source| first::begin(&second, &[source]).map(|begun| begun.map(|begun| begun.store.close().unwrap()).is_some()));
        // The old server goes on.
        let begun = Instant::now();
        let first_try = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_secs(5));
                std::fs::write(&path, at(5000)).unwrap();
            });
            begin()
        });
        assert!(first_try.as_ref().is_err_and(|why| why.contains("is still running")) && begun.elapsed() < Duration::from_secs(30), "{first_try:?} after {:?}", begun.elapsed());
        // It ends, and somebody who has kept both plays them again and again.
        let is_over = std::sync::atomic::AtomicBool::new(false);
        let begun = Instant::now();
        let second_try = std::thread::scope(|scope| {
            scope.spawn(|| {
                while !is_over.load(std::sync::atomic::Ordering::Relaxed) {
                    for later in [0, 1000, 5000] {
                        std::fs::write(&path, at(later)).unwrap();
                        std::thread::sleep(Duration::from_millis(700));
                    }
                }
            });
            let done = begin();
            is_over.store(true, std::sync::atomic::Ordering::Relaxed);
            done
        });
        assert!(second_try == Ok(true) && begun.elapsed() < Duration::from_secs(200), "{second_try:?} after {:?}", begun.elapsed());
        holds(&Store::open(&second.join("store"), &small()).unwrap(), &rows);
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// Somebody tries a restore, and the old server goes on. A week later that is lost, and the folder from the trial is still there. It lacks a week that the backup has.
    #[test]
    fn a_folder_from_an_old_trial() {
        let place = place("trial");
        let (target, first, second) = (place.join("target"), place.join("first"), place.join("second"));
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&first).unwrap();
        let mut server = Server::start(&first, &target).unwrap();
        fill(&mut server, 1..11, 0);
        server.settle();
        drop(bring_back(&target, &second, None).unwrap());
        fill(&mut server, 1..11, 1);
        fill(&mut server, 11..21, 0);
        server.settle();
        server.stop();
        let highest = first_free(&target);
        match Server::start(&second, &target) {
            Err(why) => assert!(why.contains("THE BACKUP HAS MORE"), "{why}"),
            Ok(server) => {
                server.settle();
                let left = server.store.accounts_after(None, 100).len();
                panic!("it goes on with {left} of 20 accounts, and says nothing");
            }
        }
        // Nor when nobody can look, or when it is another backup.
        let away = place.join("away");
        std::fs::rename(&target, &away).unwrap();
        let Err(why) = Server::start(&second, &target) else { panic!("it goes on, and nobody has looked") };
        assert!(why.contains("can't be found out") && why.contains("--without-looking"), "{why}");
        std::fs::create_dir_all(&target).unwrap();
        let Err(why) = Server::start(&second, &target) else { panic!("it goes on with another backup") };
        assert!(why.contains("not from the backup that the settings name"), "{why}");
        let Err(why) = first::begin(&second, &[]).map(|_| ()) else { panic!("it goes on without a backup") };
        assert!(why.contains("the settings name no backup"), "{why}");
        std::fs::remove_dir(&target).unwrap();
        std::fs::rename(&away, &target).unwrap();

        // Whoever means it says so, and then the numbers go on behind all of the old server's. Without a look nobody knows those, and the way is as long.
        let copy = place.join("copy");
        copy_all(&second, &copy);
        assert!(renumber(&target, &copy, false).unwrap().to > highest);
        let jump = renumber(&target, &second, true).unwrap();
        assert!(jump.to >= highest + (1 << 40), "{jump:?} {highest}");
        let server = Server::start(&second, &target).unwrap();
        server.settle();
        assert_eq!(server.store.accounts_after(None, 100).len(), 10);
        assert_eq!(server.backup.status().remove(0).status.standing, backup::Standing::Life(2));
        server.stop();
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// Behind the last position that this backup has.
    fn first_free(target: &Path) -> u64 {
        with(target, Path::new("/nowhere"), |source| first::traces(&[source], None)).unwrap().0.there
    }

    fn copy_all(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap().flatten() {
            let to = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() { copy_all(&entry.path(), &to) } else { drop(std::fs::copy(entry.path(), to).unwrap()) }
        }
    }

    /// The first start of restored data may be cut off, and the next one goes on with it. It has to be the same server, and no number may come a second time.
    #[test]
    fn a_first_start_that_is_cut_off() {
        let place = place("cut");
        let (target, first) = (place.join("target"), place.join("first"));
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&first).unwrap();
        let mut server = Server::start(&first, &target).unwrap();
        fill(&mut server, 1..11, 0);
        server.settle();
        let rows = server.stop();
        for (number, how) in ["before the jump", "in the jump", "behind the jump", "behind the rows"].into_iter().enumerate() {
            let second = place.join(format!("second{number}"));
            drop(bring_back(&target, &second, None).unwrap());
            let whole = place.join(format!("whole{number}"));
            copy_all(&second, &whole);
            let begun = with(&target, &second, |source| first::begin(&second, &[source])).unwrap().unwrap();
            let to = begun.jump.to;
            if how == "behind the rows" {
                begun.store.submit(Batch { meta: vec![(0, b"jump".to_vec(), Some(format!("1 {} {to}", begun.jump.from).into_bytes()))], ..empty() }).unwrap();
                while begun.store.sync() {}
            }
            begun.store.close().unwrap();
            drop(begun);
            let checkpoint = second.join("store").join(store::names::checkpoint(to));
            let segment = second.join("store").join(store::names::segment(to));
            assert!(checkpoint.is_file() && segment.is_file());
            if how == "before the jump" || how == "in the jump" {
                // As it was, but for what it wants to do, and the first half of that.
                let origin = std::fs::read(second.join(first::FILE)).unwrap();
                let file = std::fs::read(&segment).unwrap();
                std::fs::remove_dir_all(&second).unwrap();
                copy_all(&whole, &second);
                std::fs::write(second.join(first::FILE), origin).unwrap();
                if how == "in the jump" {
                    std::fs::write(&segment, file).unwrap();
                    assert!(Store::open(&second.join("store"), &small()).is_err());
                }
            }
            let target_now = place.join(format!("target{number}"));
            copy_all(&target, &target_now);
            let mut server = Server::start(&second, &target_now).unwrap_or_else(|why| panic!("{how}: {why}"));
            holds(&server.store, &rows);
            assert_eq!(server.store.view(0, Reads::Wait).unwrap().meta(b"jump").unwrap().unwrap().split(|byte| *byte == b' ').count(), 3);
            assert!(server.store.shipping().durable() >= to, "{how}");
            assert!(!second.join(first::FILE).exists());
            fill(&mut server, 11..13, 0);
            server.settle();
            let more = server.stop();
            let third = place.join(format!("third{number}"));
            drop(bring_back(&target_now, &third, None).unwrap());
            let store = Store::open(&third.join("store"), &small()).unwrap();
            holds(&store, &rows);
            holds(&store, &more);
        }
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// The old server's clock was a quarter of an hour ahead of ours. What comes after the restore has to look later than all that it wrote.
    #[test]
    fn a_clock_that_was_ahead() {
        let place = place("ahead");
        let (target, first, second) = (place.join("target"), place.join("first"), place.join("second"));
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&first).unwrap();
        let mut server = Server::start(&first, &target).unwrap();
        for round in 0..3 {
            fill(&mut server, 1..3, round);
            server.settle();
        }
        server.stop();
        let quarter = 15 * 60_000;
        let write = |ahead: u64| {
            let keys = Keys::new(&KEY);
            let path = there(&target, "alive/00000001");
            let object = std::fs::read(&path).unwrap();
            let sign = Alive::read(&keys.open("alive/00000001", object).unwrap()).unwrap();
            let ours = std::fs::metadata(&path).unwrap().modified().unwrap();
            let time_ms = ours.duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64 + ahead;
            std::fs::write(&path, keys.seal("alive/00000001", &Alive { time_ms, ..sign }.write()).unwrap()).unwrap();
        };
        write(quarter);
        drop(bring_back(&target, &second, None).unwrap());
        let begun = with(&target, &second, |source| first::begin(&second, &[source])).unwrap().unwrap();
        let now = backup::when::now_ms();
        assert!((quarter - 60_000..=quarter + 1000).contains(&(begun.now_ms - now)), "{}", begun.now_ms - now);
        begun.store.close().unwrap();
        drop(begun);
        // A piece from when the clock was days ahead for a while, long before the end, says nothing of what it is now.
        let (piece, path) = log_of(&target).remove(0);
        assert!(log_of(&target).len() > 1);
        let keys = Keys::new(&KEY);
        let its = keys.open(&piece.name(), std::fs::read(&path).unwrap()).unwrap();
        let ahead = names::Piece { time_ms: piece.time_ms + 3 * 86_400_000, ..piece };
        std::fs::remove_file(&path).unwrap();
        std::fs::write(there(&target, &ahead.name()), keys.seal(&ahead.name(), &its).unwrap()).unwrap();
        // The last sign says it too, so here there is none.
        let (sign, aside) = (there(&target, "alive/00000001"), place.join("sign"));
        std::fs::rename(&sign, &aside).unwrap();
        let again = place.join("again");
        drop(bring_back(&target, &again, None).unwrap());
        let begun = with(&target, &again, |source| first::begin(&again, &[source])).unwrap().unwrap();
        assert!(begun.now_ms < backup::when::now_ms() + quarter + 1000);
        begun.store.close().unwrap();
        drop(begun);
        std::fs::rename(&aside, &sign).unwrap();
        // A date far ahead is nothing that a server takes on by itself.
        write(3 * 86_400_000);
        let third = place.join("third");
        drop(bring_back(&target, &third, None).unwrap());
        let Err(why) = with(&target, &third, |source| first::begin(&third, &[source])).map(|_| ()) else { panic!("it goes on three days ahead") };
        assert!(why.contains("Set the clock that is wrong"), "{why}");
        assert!(renumber(&target, &third, false).is_ok());
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// Where an object is that has this name.
    fn there(target: &Path, name: &str) -> PathBuf {
        target.join(names::tagged(&Keys::new(&KEY).tags(), name))
    }

    /// And the other way round.
    fn name_of(target: &Path, object: &Path) -> String {
        names::untagged(&Keys::new(&KEY).tags(), object.strip_prefix(target).unwrap().to_str().unwrap()).unwrap().to_string()
    }

    /// The object of this thing's first parts, put together.
    fn text_of(target: &Path, path: &str) -> Vec<u8> {
        let keys = Keys::new(&KEY);
        let mut all: Vec<PathBuf> = objects(&target.join(backup::names::parts(&keys.of_file(path)).rsplit_once('/').unwrap().0)).into_iter().collect();
        all.retain(|one| one.to_str().unwrap().contains(&backup::names::parts(&keys.of_file(path))));
        all.sort();
        all.iter().flat_map(|one| keys.open(&name_of(target, one), std::fs::read(one).unwrap()).unwrap()).collect()
    }

    /// The housekeeper throws a file away, as the log didn't take it, or a crash undoes what it had. Then there may be another one with its name. What the log names is always the last one, so that has to be there.
    #[test]
    fn a_name_that_comes_again() {
        let place = place("name");
        let (target, first, second) = (place.join("target"), place.join("first"), place.join("second"));
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&first).unwrap();
        let mut server = Server::start(&first, &target).unwrap();
        for round in 0..14 {
            fill(&mut server, 1..41, round);
        }
        server.settle();
        let path = store::names::top(7, 0xfff);
        let file = first.join("store").join(&path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let copier = server.backup.copier();
        // The second time with as many bytes, and in two parts, so that no length tells it.
        for (round, length) in [5000, 5000, 7000, 5_000_000, 5_000_000].into_iter().enumerate() {
            std::fs::write(&file, vec![round as u8; length]).unwrap();
            copier.begin(&[path.clone()]);
            if round % 2 == 0 {
                // Right behind it comes another one.
                std::fs::remove_file(&file).unwrap();
                std::fs::write(&file, vec![round as u8 + 100; length]).unwrap();
                copier.begin(&[path.clone()]);
            }
            let until = Instant::now() + Duration::from_secs(20);
            while !copier.is_there(&[path.clone()]) {
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(5));
            }
            let last = if round % 2 == 0 { round as u8 + 100 } else { round as u8 };
            let there = text_of(&target, &path);
            assert!(there.ends_with(&vec![last; length.min(4 << 20)]), "round {round}: {:?} and not {last}", there.last());
        }
        std::fs::remove_file(&file).unwrap();
        server.settle();
        let rows = server.stop();

        // A process before this one has sent others with these names, as long as those that the log names now, and ended before the log was there.
        let keys = Keys::new(&KEY);
        for object in objects(&target.join("things")) {
            let name = name_of(&target, &object);
            let length = std::fs::metadata(&object).unwrap().len() as usize - backup::seal::MORE;
            std::fs::write(&object, keys.seal(&name, &vec![0xab; length]).unwrap()).unwrap();
        }
        std::fs::remove_dir_all(target.join("log")).unwrap();
        let mut server = Server::start(&first, &target).unwrap();
        server.rows = rows;
        fill(&mut server, 1..41, 14);
        server.settle();
        let rows = server.stop();
        let restored = bring_back(&target, &second, None).unwrap();
        assert!(restored.files > 0 && restored.faults.is_empty(), "{} files, {:?}", restored.files, restored.faults);
        holds(&Store::open(&second.join("store"), &small()).unwrap(), &rows);
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// What the process before thought to be there may not be: it couldn't send something for a day, and the log that named it is gone, or somebody has removed it. So nothing is called safe before the bucket's own list was looked at.
    #[test]
    fn what_is_safe_after_a_start() {
        let place = place("safe");
        let (target, first) = (place.join("target"), place.join("first"));
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&first).unwrap();
        let mut server = Server::start(&first, &target).unwrap();
        fill(&mut server, 1..11, 0);
        let blobs: Vec<Cid> = (0..60).map(|number| server.blob(1 + number % 10, &vec![number as u8; 100_000 + number as usize])).collect();
        server.settle();
        let keys = Keys::new(&KEY);
        let objects: Vec<PathBuf> = blobs.iter().map(|cid| there(&target, &names::thing(&keys.of_blob(cid), Part { number: 0, count: 1 }))).collect();
        for _ in 0..3 {
            server.stop();
            for path in objects.iter().step_by(2) {
                std::fs::remove_file(path).unwrap();
            }
            server = Server::start(&first, &target).unwrap();
            let until = Instant::now() + Duration::from_secs(30);
            loop {
                let is_safe = server.backup.status().remove(0).safe_for.is_some();
                if is_safe {
                    assert_eq!(objects.iter().filter(|path| !path.exists()).count(), 0, "it calls something safe that isn't there");
                    break;
                }
                assert!(Instant::now() < until, "nothing is ever safe");
            }
            server.settle();
        }
        server.stop();
        std::fs::remove_dir_all(&place).unwrap();
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Bad {
        Blob,
        Top,
        Checkpoint,
    }

    /// (An account has a second file, its base, only with a repository. tools/backup/unread.py has that one.)
    ///
    /// The disk has a bad spot, or somebody has taken a right away. That one thing isn't in the backup, everybody is told which it is, and all else goes on. Once it can be read it is there too.
    fn cant_be_read(bad: Bad, is_first: bool) {
        use std::os::unix::fs::PermissionsExt;
        let place = place(&format!("bad-{bad:?}-{is_first}"));
        let (target, first) = (place.join("target"), place.join("first"));
        for folder in [&target, &first, &place.join("other")] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let mut server = Server::start(&first, &place.join("other")).unwrap();
        let (mut rounds, whose) = (14, 7);
        for round in 0..rounds {
            fill(&mut server, 1..41, round);
        }
        let blobs: Vec<Cid> = (0..6).map(|number| server.blob(whose + number % 2, &vec![number as u8; 1000 + number as usize])).collect();
        server.settle();
        // Which one: a blob of six, a file of that account, or the store's newest checkpoint.
        let files = server.store.view(whose, Reads::Wait).unwrap().file_names();
        let (what, path) = match bad {
            Bad::Blob => (blobs[2].to_text(), first.join("blobs").join(whose.to_string()).join(blobs[2].to_text())),
            Bad::Top => files.iter().find(|path| path.ends_with(".top")).map(|path| (path.clone(), first.join("store").join(path))).unwrap(),
            Bad::Checkpoint => {
                let path = store::names::checkpoint(server.store.shipping().checkpoints().unwrap()[0]);
                (path.clone(), first.join("store").join(path))
            }
        };
        let rows = server.stop();
        let keys = Keys::new(&KEY);
        let rights = |path: &Path, mode: u32| std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        let newest = |server: &Server| store::names::checkpoint(server.store.shipping().checkpoints().unwrap()[0]);
        let current = |server: &Server| match bad {
            Bad::Checkpoint => Some(newest(server)),
            Bad::Top => server.store.view(whose, Reads::Wait).unwrap().file_names().into_iter().find(|path| path.ends_with(".top")),
            Bad::Blob => None,
        };
        let (mut what, mut path) = (what, path);
        // From the start, or from a moment on at which the server runs and the backup is away.
        let mut server = if is_first {
            rights(&path, 0);
            Server::start(&first, &target).unwrap()
        } else {
            std::fs::rename(&target, place.join("away")).unwrap();
            let server = Server::start(&first, &target).unwrap();
            // The store may write another one in its place, until it can't read this one.
            loop {
                rights(&path, 0);
                std::thread::sleep(Duration::from_millis(300));
                match current(&server).filter(|now| *now != what) {
                    Some(now) => (path, what) = (first.join("store").join(&now), now),
                    None => break,
                }
            }
            std::fs::rename(place.join("away"), &target).unwrap();
            server
        };
        server.rows = rows;
        let begun = Instant::now();
        server.settle();
        // Everybody else writes on, and all of that gets there.
        fill(&mut server, 22..41, rounds);
        server.settle();
        // Not for ever, that is: it is tried again each minute.
        assert!(begun.elapsed() < Duration::from_secs(50), "{bad:?}: all others waited for {:?}", begun.elapsed());
        let lacks = |server: &Server| -> Vec<String> { server.backup.status().remove(0).lacks.iter().filter(|lack| lack.it.kind != Kind::Rows).map(|lack| lack.it.what.clone()).collect() };
        if bad == Bad::Checkpoint && is_first {
            // At its start the store throws away one that it can't read, and goes on from the one before.
            assert!(lacks(&server).is_empty());
            let restored = bring_back(&target, &place.join("lost"), None).unwrap();
            assert!(restored.is_newest && restored.lacking.is_empty() && restored.faults.is_empty());
            holds(&Store::open(&place.join("lost/store"), &small()).unwrap(), &server.stop());
            return std::fs::remove_dir_all(&place).unwrap();
        }
        // A checkpoint is looked for beside all of that, now and then, and with a busy machine all of it takes its time.
        let until = Instant::now() + Duration::from_secs(60);
        let mut looks = 0;
        while lacks(&server).is_empty() && Instant::now() < until {
            // As long as the store writes others, this one is of no use to anybody. And one that was sent before nobody could read it isn't lacking.
            if let Some(now) = current(&server).filter(|now| *now != what) {
                (path, what) = (first.join("store").join(&now), now);
                rights(&path, 0);
            }
            looks += 1;
            if bad == Bad::Checkpoint && looks % 100 == 0 {
                rounds += 1;
                fill(&mut server, 22..41, rounds);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if bad == Bad::Checkpoint {
            // It may be the one before that, which nobody could read either.
            what = lacks(&server).first().cloned().unwrap_or_default();
            path = first.join("store").join(&what);
        }
        assert_eq!(lacks(&server), std::slice::from_ref(&what), "{bad:?}");
        // The next sign says it, and that comes within some seconds.
        let until = Instant::now() + Duration::from_secs(60);
        let check = || checking::check(&Target::Folder(target.clone()), &keys, &rows_of(&first), 0, false).unwrap();
        // Without that file nobody knows which blobs the account has either, and that is seen a moment later.
        let count = 1 + (bad == Bad::Top) as usize;
        while check().unread.len() < count {
            assert!(Instant::now() < until, "{bad:?}");
            std::thread::sleep(Duration::from_millis(100));
        }
        let checked = check();
        assert!(checked.unread.len() == count && checked.unread[0].contains(&what), "{:?}", checked.unread);
        assert!(checked.missing_blobs.is_empty() && checked.missing_files.is_empty(), "{bad:?}: {:?} {:?}", checked.missing_blobs, checked.missing_files);

        let others = |rows: &BTreeMap<(u32, Vec<u8>), Option<Vec<u8>>>| -> BTreeMap<(u32, Vec<u8>), Option<Vec<u8>>> {
            rows.iter().filter(|((owner, _), _)| *owner != whose || matches!(bad, Bad::Blob | Bad::Checkpoint)).map(|(key, value)| (key.clone(), value.clone())).collect()
        };
        let lost = place.join("lost");
        let restored = bring_back(&target, &lost, None).unwrap();
        assert!(restored.is_newest && restored.faults.is_empty(), "{bad:?}: {:?}", restored.faults);
        assert_eq!(restored.is_all, bad == Bad::Checkpoint, "{bad:?}");
        match bad {
            Bad::Blob => assert!(restored.lacking.len() == 1 && restored.lacking[0].contains(&what) && restored.broken.is_empty()),
            Bad::Checkpoint => assert!(restored.lacking.is_empty() && restored.broken.is_empty()),
            // This backup began after that, so it never had more.
            _ => assert!(restored.broken.len() == 1 && restored.broken[0].path.as_deref() == Some(what.as_str()) && restored.broken[0].whole_ms.is_none(), "{:?}", restored.broken),
        }
        holds(&Store::open(&lost.join("store"), &small()).unwrap(), &others(&server.rows));

        if path.exists() {
            rights(&path, 0o600);
        }
        // More than one may have been made meanwhile.
        for path in std::fs::read_dir(first.join("store/index")).unwrap().flatten().map(|entry| entry.path()) {
            rights(&path, 0o600);
        }
        let until = Instant::now() + Duration::from_secs(90);
        // Its rows too, which are looked at after it.
        while !server.backup.status().remove(0).lacks.is_empty() {
            assert!(Instant::now() < until, "{bad:?} isn't tried again: {:?}", lacks(&server));
            std::thread::sleep(Duration::from_millis(100));
        }
        server.settle();
        let rows = server.stop();
        let back = place.join("back");
        let restored = bring_back(&target, &back, None).unwrap();
        assert!(restored.is_all && restored.lacking.is_empty() && restored.broken.is_empty() && restored.faults.is_empty(), "{bad:?}: {:?} {:?} {:?}", restored.lacking, restored.broken, restored.faults);
        holds(&Store::open(&back.join("store"), &small()).unwrap(), &rows);
        assert_eq!(check().lacking, 0);
        std::fs::remove_dir_all(&place).unwrap();
    }

    fn rows_of(folder: &Path) -> Rows {
        rows(folder)
    }

    #[test]
    fn a_blob_that_cant_be_read() {
        cant_be_read(Bad::Blob, true);
        cant_be_read(Bad::Blob, false);
    }

    #[test]
    fn a_top_that_cant_be_read() {
        cant_be_read(Bad::Top, true);
        cant_be_read(Bad::Top, false);
    }

    #[test]
    fn a_checkpoint_that_cant_be_read() {
        cant_be_read(Bad::Checkpoint, true);
        cant_be_read(Bad::Checkpoint, false);
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Harm {
        /// Nobody may open it any more.
        Rights,
        /// Its end is gone, as after a repair of the disk's own tables.
        Short,
        /// It is as long as it was, with other bytes.
        Other,
        Gone,
    }

    /// Something that was sent long ago isn't here any more as it was. The good one in the backup stays, whatever is sent again. Everybody hears that it is there, a restore has it, and `refetch` brings it back.
    fn what_only_the_backup_has(bad: Bad, harm: Harm) {
        use std::os::unix::fs::PermissionsExt;
        let place = place(&format!("held-{bad:?}-{harm:?}"));
        let (target, first) = (place.join("target"), place.join("first"));
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&first).unwrap();
        let mut server = Server::start(&first, &target).unwrap();
        for round in 0..14 {
            fill(&mut server, 1..41, round);
        }
        let blobs: Vec<Cid> = (0..6).map(|number| server.blob(7 + number % 2, &vec![number as u8; 1000 + number as usize])).collect();
        server.settle();
        let keys = Keys::new(&KEY);
        let top = server.store.view(7, Reads::Wait).unwrap().file_names().into_iter().find(|path| path.ends_with(".top")).unwrap();
        let (name, path) = match bad {
            Bad::Blob => (keys.of_blob(&blobs[2]), first.join("blobs/7").join(blobs[2].to_text())),
            _ => (keys.of_file(&top), first.join("store").join(&top)),
        };
        let rows = server.stop();
        let object = there(&target, &names::thing(&name, Part { number: 0, count: 1 }));
        let good = std::fs::read(&object).unwrap();
        let ours = std::fs::read(&path).unwrap();
        match harm {
            Harm::Rights => std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0)).unwrap(),
            Harm::Short => std::fs::write(&path, &ours[..ours.len() / 2]).unwrap(),
            Harm::Other => std::fs::write(&path, vec![3; ours.len()]).unwrap(),
            Harm::Gone => std::fs::remove_file(&path).unwrap(),
        }
        // A day later it makes another list.
        let lists = || -> Vec<(List, PathBuf)> {
            let mut all: Vec<_> = std::fs::read_dir(target.join("lists/00000001")).unwrap().map(|entry| entry.unwrap().path()).map(|path| (List::read(&name_of(&target, &path)).unwrap().0, path)).collect();
            all.sort_by_key(|(list, _)| list.time_ms);
            all
        };
        let a_day_later = || {
            for (_, path) in lists() {
                std::fs::File::open(&path).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(25 * 3600)).unwrap();
            }
        };
        a_day_later();
        assert_eq!(lists().iter().map(|(list, _)| list.broken).collect::<Vec<_>>(), [0]);

        let mut server = Server::start(&first, &target).unwrap();
        server.rows = rows;
        server.settle();
        fill(&mut server, 22..41, 14);
        server.settle();
        // One that is as long as it was looks like it as long as nobody reads it, and nobody reads all blobs each day.
        let seen = match (bad, harm) {
            (Bad::Blob, Harm::Other) => 0,
            // Without that file nobody can read the account's rows. One that is as long as it was isn't said to be the reason.
            (Bad::Top, Harm::Rights | Harm::Short | Harm::Gone) => 2,
            _ => 1,
        };
        let lacks = server.backup.status().remove(0).lacks;
        assert!(lacks.len() == seen && lacks.iter().all(|lack| lack.it.account == 7 && lack.held == Held::All), "{bad:?} {harm:?}: {:?}", lacks.iter().map(|lack| (&lack.it, lack.held, &lack.why)).collect::<Vec<_>>());
        assert!(std::fs::read(&object).unwrap() == good, "{bad:?} {harm:?}: the good one was written over");
        // A blob is known by its row, so nothing that is needed can be missing in the list.
        assert_eq!(lists().iter().map(|(list, _)| list.broken).collect::<Vec<_>>(), [0, (bad == Bad::Top) as u32], "{bad:?} {harm:?}");
        let until = Instant::now() + Duration::from_secs(20);
        let check = || checking::check(&Target::Folder(target.clone()), &keys, &rows_of(&first), 0, false).unwrap();
        while check().damaged != seen as u64 {
            assert!(Instant::now() < until, "{bad:?} {harm:?}: no sign says it");
            std::thread::sleep(Duration::from_millis(100));
        }
        let checked = check();
        assert!(checked.lacking == 0 && checked.missing_held == 0 && checked.missing_blobs.is_empty() && checked.missing_files.is_empty(), "{bad:?} {harm:?}: {:?} {:?}", checked.missing_blobs, checked.missing_files);

        let rows = server.stop();
        let back = place.join("back");
        let restored = bring_back(&target, &back, None).unwrap();
        assert!(restored.is_newest && restored.lacking.is_empty() && restored.broken.is_empty() && restored.faults.is_empty(), "{bad:?} {harm:?}: {:?} {:?} {:?}", restored.lacking, restored.broken, restored.faults);
        holds(&Store::open(&back.join("store"), &small()).unwrap(), &rows);

        for expected in [1, 0] {
            let done = with(&target, &first, |source| refetch(&source, &first, &Default::default())).unwrap();
            assert!(done.back.len() == expected && done.lacking.is_empty() && done.lost.is_empty() && done.looked > 40, "{bad:?} {harm:?}: {:?} {:?} {}", done.back, done.lacking, done.looked);
        }
        assert!(std::fs::read(&path).unwrap() == ours);
        a_day_later();
        let mut server = Server::start(&first, &target).unwrap();
        server.rows = rows;
        server.settle();
        assert!(server.backup.status().remove(0).lacks.is_empty());
        assert_eq!(lists().last().unwrap().0.broken, 0);
        holds(&server.store, &server.rows);
        server.stop();
        std::fs::remove_dir_all(&place).unwrap();
    }

    #[test]
    fn a_blob_that_only_the_backup_has() {
        for harm in [Harm::Rights, Harm::Short, Harm::Other, Harm::Gone] {
            what_only_the_backup_has(Bad::Blob, harm);
        }
    }

    #[test]
    fn a_top_that_only_the_backup_has() {
        for harm in [Harm::Rights, Harm::Short, Harm::Other, Harm::Gone] {
            what_only_the_backup_has(Bad::Top, harm);
        }
    }

    /// Whoever begins again with another time finds what the attempt before has left, and must not get it.
    #[test]
    fn an_attempt_for_another_point() {
        let place = place("attempt");
        let (target, first, second) = (place.join("target"), place.join("first"), place.join("second"));
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&first).unwrap();
        let mut server = Server::start(&first, &target).unwrap();
        fill(&mut server, 1..11, 0);
        let cid = server.blob(3, &[1; 100]);
        server.settle();
        server.stop();
        let unfinished = place.join("second.unfinished");
        let left = [format!("store/{}", store::names::top(3, 77)), format!("store/{}", store::names::base(9, 12)), "blobs/3/another".to_string(), "blobs/12/whose".to_string(), "blobs/3/half.unfinished".to_string()];
        for path in &left {
            std::fs::create_dir_all(unfinished.join(path).parent().unwrap()).unwrap();
            std::fs::write(unfinished.join(path), b"left").unwrap();
        }
        drop(bring_back(&target, &second, None).unwrap());
        for path in &left {
            assert!(!second.join(path).exists(), "{path} is still there");
        }
        assert!(second.join("blobs/3").join(cid.to_text()).is_file());
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// Nothing is wrong with the backup if this machine is in the way. Whoever took an older point for that would lose what came after it.
    #[test]
    fn a_disk_that_takes_nothing() {
        let place = place("full");
        let (target, first, second) = (place.join("target"), place.join("first"), place.join("second"));
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&first).unwrap();
        let mut server = Server::start(&first, &target).unwrap();
        fill(&mut server, 1..11, 0);
        server.settle();
        let rows = server.stop();
        let its = place.join("second.unfinished/store");
        std::fs::create_dir_all(&its).unwrap();
        // Somebody else has it, for one. A full disk is the same.
        let lock = std::fs::File::create(its.join("LOCK")).unwrap();
        lock.lock().unwrap();
        let Err(why) = bring_back(&target, &second, None) else { panic!("it has made a folder that somebody else has open") };
        assert!(why.contains("Nothing is decided"), "{why}");
        drop(lock);
        drop(bring_back(&target, &second, None).unwrap());
        holds(&Store::open(&second.join("store"), &small()).unwrap(), &rows);
        std::fs::remove_dir_all(&place).unwrap();
    }

    /// How many threads of a backup have ended by a mistake. Here only the thread ends, and in the program all of it.
    static ENDED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    fn count_ends() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let before = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                if std::thread::current().name().is_some_and(|name| name.starts_with("backup")) {
                    ENDED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                before(info);
            }));
        });
    }


    struct Random(u64);

    impl Random {
        fn below(&mut self, end: usize) -> usize {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mixed = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            ((mixed ^ (mixed >> 31)) % end as u64) as usize
        }

        fn pick<T: Clone>(&mut self, from: &[T]) -> T {
            from[self.below(from.len())].clone()
        }
    }

    /// Puts an object there that nobody of us would write: a name with numbers that can't be, or one of ours with something else in it, from any time.
    fn put_a_strange_one(random: &mut Random, target: &Path, ours: &[(String, Vec<u8>)]) -> String {
        use backup::names::{Checkpoint, Piece, claim, thing};
        let mut numbers = vec![0, 1, 2, 4096, u64::MAX, u64::MAX - 1, u64::MAX - 4095, 1 << 63, 1 << 53];
        for (name, _) in ours {
            if let Some(piece) = Piece::read(name) {
                numbers.extend([piece.start, piece.end, piece.end + 1, piece.end + 4096]);
            }
        }
        let times = [0, 1, backup::when::now_ms(), backup::when::now_ms() + 400 * 86_400_000, (1 << 48) - 1];
        let life = random.pick(&[1u32, 1, 2, 2, 3, 4, 0, u32::MAX, u32::MAX - 1]);
        let count = random.pick(&[1u32, 1, 1, 2, 3, u32::MAX]);
        let its = Part { number: random.pick(&[0, 0, 1, count - 1]).min(count - 1), count };
        let (mut a, b, c) = (random.pick(&numbers), random.pick(&numbers), random.pick(&numbers));
        let (time_ms, sure_ms) = (random.pick(&times), random.pick(&times));
        let (name, its_own) = random.pick(ours);
        let name = match random.below(8) {
            0 | 1 => {
                a = a.min(b.max(1) - 1);
                Piece { life, start: a, end: b.max(1), time_ms, sure_ms }.name()
            }
            2 => Checkpoint { life, from: a, end: b, oldest: c }.name(its),
            3 => List { life, start: a, end: b, time_ms, broken: 0 }.name(its),
            4 => thing(&[random.below(256) as u8; 16], its),
            // A second claim is a contest that never ends, so there are few.
            5 if random.below(20) == 0 => claim(life, a),
            6 => format!("{name}{}", random.pick(&["", "x", "-", "/", "/é"])),
            _ => name,
        };
        let object = match random.below(6) {
            0 => Vec::new(),
            1 => its_own[..random.below(its_own.len() + 1)].to_vec(),
            2 => {
                let mut its = its_own;
                let at = random.below(its.len());
                its[at] ^= 1 << random.below(8);
                its
            }
            3 => vec![random.below(256) as u8; random.pick(&[1, 51, 52, 53, 4 << 20, 9 << 20])],
            _ => random.pick(ours).1,
        };
        // Mostly as if we had named it ourselves, since nothing goes by the others.
        let path = if random.below(4) == 0 { target.join(&name) } else { there(target, &name) };
        let _ = std::fs::create_dir_all(path.parent().unwrap());
        if std::fs::write(&path, object).is_ok() {
            let time = std::time::UNIX_EPOCH + Duration::from_millis(random.pick(&[0, 1, backup::when::now_ms(), backup::when::now_ms(), 200_000_000_000_000]));
            std::fs::File::open(&path).unwrap().set_modified(time).unwrap();
        }
        name
    }

    const SEEDS: usize = 60;

    /// The bucket is somebody else's: whatever is in it, and whatever it is called, a server that runs goes on, and whoever restores gets data or a reason.
    #[test]
    fn a_bucket_of_a_stranger() {
        count_ends();
        let place = place("stranger");
        let (target, first) = (place.join("target"), place.join("first"));
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&first).unwrap();
        let mut server = Server::start(&first, &target).unwrap();
        for round in 0..4 {
            fill(&mut server, 1..11, round);
        }
        let large = server.blob(2, &[5; 6_000_000]);
        server.settle();
        server.stop();
        let second = place.join("second");
        drop(bring_back(&target, &second, None).unwrap());
        let mut server = Server::start(&second, &target).unwrap();
        fill(&mut server, 1..11, 4);
        server.settle();
        server.stop();
        let ours: Vec<(String, Vec<u8>)> = objects(&target).into_iter().map(|path| (name_of(&target, &path), std::fs::read(path).unwrap())).collect();
        let keys = Keys::new(&KEY);
        let (seeds, sums) = (std::sync::atomic::AtomicUsize::new(0), std::sync::Mutex::new([0; 4]));
        let work = || loop {
            let seed = seeds.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if seed >= SEEDS {
                return;
            }
            let mut random = Random(seed as u64);
            let place = place.join(seed.to_string());
            let (its, now, made) = (place.join("its"), place.join("now"), place.join("made"));
            copy_all(&target, &its);
            copy_all(&second, &now);
            let few = random.pick(&[1, 3, 10, 60]);
            let names: Vec<String> = (0..few).map(|_| put_a_strange_one(&mut random, &its, &ours)).collect();
            let what = format!("seed {seed}: {names:?}");
            let mut counts = [0; 4];
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let keep_ms = random.pick(&[0, 1, 14 * 86_400_000, u64::MAX]);
                counts[0] += checking::check(&Target::Folder(its.clone()), &keys, &rows(&now), keep_ms, true).is_ok() as usize;
                let time_ms = random.pick(&[None, None, Some(backup::when::now_ms()), Some(u64::MAX), Some(1)]);
                if bring_back(&its, &made, time_ms).is_ok() {
                    counts[1] += 1;
                    let _ = with(&its, &made, |source| first::begin(&made, &[source]).map(|_| ()));
                }
                if let Ok(mut server) = Server::start(&now, &its) {
                    counts[2] += 1;
                    // More of them come while it runs.
                    for round in 5..8 {
                        put_a_strange_one(&mut random, &its, &ours);
                        // And something that the log names once more has another length by now.
                        let part = backup::names::thing(&keys.of_blob(&large), Part { number: random.below(2) as u32, count: 2 });
                        let _ = std::fs::write(there(&its, &part), vec![0; random.pick(&[0, 1, 51, 100])]);
                        server.blob(2, &[5; 6_000_000]);
                        fill(&mut server, 1..11, round);
                    }
                    std::thread::sleep(Duration::from_millis(random.pick(&[10, 300, 1000])));
                    counts[3] += matches!(server.backup.status().remove(0).status.standing, backup::Standing::Life(_)) as usize;
                    server.store.close().unwrap();
                    server.backup.close(Duration::from_millis(500));
                }
            }));
            assert!(done.is_ok(), "{what}");
            assert_eq!(ENDED.load(std::sync::atomic::Ordering::SeqCst), 0, "{what}");
            for (sum, count) in sums.lock().unwrap().iter_mut().zip(counts) {
                *sum += count;
            }
            std::fs::remove_dir_all(&place).unwrap();
        };
        std::thread::scope(|scope| {
            for _ in 0..6 {
                scope.spawn(work);
            }
        });
        let [checked, restored, started, living] = *sums.lock().unwrap();
        println!("of {SEEDS} buckets {checked} were checked, {restored} gave data, {started} let a server start, and with {living} it went on");
        assert!([checked, restored, started, living].iter().all(|count| *count > SEEDS / 10));
        std::fs::remove_dir_all(&place).unwrap();
    }

    #[test]
    fn a_server_comes_back() {
        let place = place("back");
        let (target, first, second) = (place.join("target"), place.join("first"), place.join("second"));
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&first).unwrap();
        let mut server = Server::start(&first, &target).unwrap();
        for round in 0..12 {
            fill(&mut server, 1..41, round);
        }
        for number in 1..20 {
            server.blob(number, &vec![number as u8; number as usize * 1000]);
        }
        // It takes three parts.
        let large: Vec<u8> = (0..9_000_000u32).map(|n| (n * 7 / 3) as u8).collect();
        server.blob(3, &large);
        server.settle();
        let status = server.backup.status().remove(0).status;
        println!("{} objects, {} bytes for {} of log", status.objects, status.bytes, status.logged);
        // A second look finds nothing to do, and a start goes on where the last one ended.
        let rows = server.stop();
        // Also from another folder, as when somebody moves it, and at once.
        std::fs::rename(&first, place.join("before")).unwrap();
        copy_all(&place.join("before"), &first);
        let mut server = Server::start(&first, &target).unwrap();
        server.rows = rows;
        fill(&mut server, 1..41, 12);
        server.settle();
        let rows = server.stop();

        let keys = Keys::new(&KEY);
        let checked = checking::check(&Target::Folder(target.clone()), &keys, &super::whole::rows(&first), 0, false).unwrap();
        assert!(checked.missing_files.is_empty() && checked.missing_blobs.is_empty(), "{:?} {:?}", checked.missing_files, checked.missing_blobs);
        assert!(checked.sign.unwrap().0.is_over);

        let restored = bring_back(&target, &second, None).unwrap();
        assert!(restored.lacking.is_empty() && restored.faults.is_empty() && restored.is_newest, "{:?}", restored.faults);
        assert_eq!((restored.accounts, restored.blobs), (40, 20));
        let from = restored.from;
        drop(restored);
        assert!(Store::open(&second.join("store"), &small()).is_ok(), "it is a store like any other, for whoever wants to look");
        let mut server = Server::start(&second, &target).unwrap();
        assert!(server.store.shipping().durable() >= from + (1 << 40));
        holds(&server.store, &rows);
        assert!(std::fs::read(second.join("blobs/3").join(Cid::of(Codec::Raw, &large).to_text())).unwrap() == large);
        let before = server.store.shipping().durable();
        fill(&mut server, 41..45, 0);
        server.settle();
        assert!(server.store.shipping().durable() > before && server.store.last_event().is_none());
        assert_eq!(server.backup.status().remove(0).status.standing, backup::Standing::Life(2));

        // The old one must not go on now.
        let Err(why) = Server::start(&first, &target) else { panic!("the old server goes on") };
        assert!(why.contains("restored elsewhere"), "{why}");
        let new = server.stop();

        // And from the second life once more.
        let third = place.join("third");
        let restored = bring_back(&target, &third, None).unwrap();
        assert_eq!((restored.point.life, restored.accounts), (2, 44));
        drop(restored);
        let store = Store::open(&third.join("store"), &small()).unwrap();
        holds(&store, &rows);
        holds(&store, &new);
        let _ = Position(0);
        // Or it writes there while the folder goes.
        store.close().unwrap();
        std::fs::remove_dir_all(&place).unwrap();
    }
}
