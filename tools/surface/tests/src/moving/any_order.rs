//! Requests about uploads in any order: of two accounts, right ones and wrong ones, whole and broken off, one of them half done while another comes, with the store and the disk refusing now and then, and starts, new
//! passwords and time in between. After each the disk has what the rows say and nothing else, what is counted is what is there, and somebody has paid for it.

use super::large::session;
use super::pieces::{PIECE, job, note_key, row_of};
use super::*;
use http::{Incoming, Method};
use server::{Job, Pieces, Step};
use std::collections::BTreeMap;

const MOST: usize = 3_000_000;
const HOUR: u64 = 3_600_000;

struct Any(u64);

impl Any {
    fn next(&mut self, below: u64) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) % below
    }

    fn of<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.next(all.len() as u64) as usize]
    }

    fn one_in(&mut self, n: u64) -> bool {
        self.next(n) == 0
    }
}

/// What a client and its account know.
struct Known {
    mover: Mover,
    token: String,
    /// What it would send: a repository, and zeros behind that
    stream: Vec<u8>,
    whole: usize,
    /// The place of the last upload that it has heard of, and how much it knows to be here
    place: String,
    here: usize,
    /// Bytes that have come since the last start, less those that cost nothing by themselves
    owed: usize,
    /// A new upload took the room of the last one and then came to nothing.
    has_lost: bool,
}

struct All {
    world: World,
    any: Any,
    known: Vec<Known>,
    /// How often which answer came, to see that this tries something
    came: BTreeMap<(&'static str, u16), usize>,
}

fn configure(config: &mut server::Config) {
    (config.account_data, config.has_rate_limits) = (MOST as u64, true);
}

/// A request of which nobody knows the end yet.
struct Going {
    who: usize,
    what: &'static str,
    /// Which upload it is about
    place: String,
    job: Job,
}

impl All {
    fn new(seed: u64) -> All {
        let world = World::with(configure);
        let known = ["alice", "bob"].map(|name| {
            let mover = Mover::new(&world, name);
            let mut stream = Elsewhere::with(&mover.did, &notes(0..150)).file();
            let whole = stream.len();
            stream.resize(MOST + 1_000_000, 0);
            Known { token: mover.token.clone(), mover, stream, whole, place: format!("/imports/{}", "a".repeat(26)), here: 0, owed: 0, has_lost: false }
        });
        All { world, any: Any(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1), known: known.into(), came: BTreeMap::new() }
    }

    fn row(&self, who: usize) -> Option<Pieces> {
        row_of(&self.world, self.known[who].mover.number)
    }

    /// The files of its uploads, and how long they are
    fn files(&self, who: usize) -> Vec<(String, usize)> {
        let folder = self.world.server.config.blobs.join(self.known[who].mover.number.to_string());
        let Ok(files) = std::fs::read_dir(folder) else { return Vec::new() };
        files.map(|file| file.unwrap()).filter_map(|file| Some((file.file_name().to_str()?.strip_prefix("upload-")?.to_string(), file.metadata().unwrap().len() as usize))).collect()
    }

    /// A request that one of them could send, or somebody who means no good.
    fn request(&mut self, who: usize) -> Going {
        let any = &mut self.any;
        let known = &self.known[who];
        let is_whole = !any.one_in(5);
        let is_chunked = any.one_in(3);
        let kind = any.next(12);
        let from = match any.next(8) {
            0 => any.next(MOST as u64) as usize,
            1 => 0,
            _ => known.here,
        };
        let length = match any.next(8) {
            0 => Some(known.whole),
            1 => Some(any.next(2 * MOST as u64) as usize),
            2 => Some(999_999_999_999_999),
            _ => None,
        };
        let is_last = any.one_in(3);
        let rest = known.whole.saturating_sub(from);
        let size = match any.next(8) {
            0 => 0,
            1 => 1,
            2 => any.next(2_500_000) as usize,
            3 | 4 => rest / 2,
            _ => rest,
        };
        let from = if kind < 3 { 0 } else { from };
        let end = (from + size).min(known.stream.len());
        let body = known.stream[from.min(end)..end].to_vec();
        let said = body.len() + if is_whole { 0 } else { 100 };
        let body = Incoming::standin(&body, is_whole);
        let (said, start, length) = (said.to_string(), from.to_string(), length.map(|length| length.to_string()));
        let mut headers = if is_chunked { vec![("Transfer-Encoding", "chunked")] } else { vec![("Content-Length", said.as_str())] };
        headers.extend(length.as_deref().map(|length| ("Upload-Length", length)));
        // Somebody may ask for what isn't theirs.
        let place = if any.one_in(12) { self.known[1 - who].place.clone() } else { known.place.clone() };
        let first = format!("/xrpc/{IMPORT}");
        let nothing = || Incoming::standin(b"", true);
        let (what, job) = match kind {
            0..3 => {
                headers.extend([("Content-Type", CAR), ("Upload-Complete", "?0")]);
                ("begin", job(&known.token, Method::Post, &first, &headers, body))
            }
            3..9 => {
                headers.extend([("Content-Type", PIECE), ("Upload-Offset", start.as_str()), ("Upload-Complete", if is_last { "?1" } else { "?0" })]);
                ("piece", job(&known.token, Method::Patch, &place, &headers, body))
            }
            9..11 => ("look", job(&known.token, Method::Head, &place, &[], nothing())),
            _ => ("end", job(&known.token, Method::Delete, &place, &[], nothing())),
        };
        Going { who, what, place, job }
    }

    /// Goes on with a request until it has brought its body. `Some`: it has ended before.
    fn half(&mut self, going: &mut Going) -> Option<Reply> {
        let mut reads = Reads::Cached;
        for _ in 0..100 {
            match self.world.run(&mut going.job, reads) {
                Step::Cold => reads = Reads::Wait,
                Step::Append => {
                    let before = self.files(going.who);
                    let result = going.job.append(&self.world.server);
                    // What is new on the disk has cost its points by now, but for the first 200 KB of each request.
                    let grown = |file: &(String, usize)| file.1 - before.iter().find(|one| one.0 == file.0).map_or(0, |one| one.1);
                    let more: usize = self.files(going.who).iter().map(grown).sum();
                    self.known[going.who].owed += more.saturating_sub(200_000);
                    return match result {
                        Ok(()) => None,
                        Err(fault) => {
                            let Step::Answer(response) = going.job.give_up(&self.world.server, fault) else { panic!("no answer") };
                            going.job.clean(&self.world.server);
                            Some(crate::world::reply(response))
                        }
                    };
                }
                Step::Answer(response) | Step::Commit(_, response) => {
                    going.job.clean(&self.world.server);
                    return Some(crate::world::reply(response));
                }
                _ => return None,
            }
        }
        panic!("it goes on for ever");
    }

    fn end(&mut self, mut going: Going, answer: Option<Reply>) {
        let reply = answer.unwrap_or_else(|| self.world.finish(&mut going.job, Reads::Wait));
        *self.came.entry((going.what, reply.status)).or_default() += 1;
        assert!([200, 201, 204, 400, 404, 409, 413, 429, 503].contains(&reply.status), "{} {}", reply.status, reply.text());
        assert!(reply.status != 503 || reply.at("error") == "NotEnoughResources", "{}", reply.text());
        let known = &mut self.known[going.who];
        match (going.what, reply.status) {
            ("begin", 201) => {
                known.place = reply.headers.get("location").unwrap().to_string();
                (known.here, known.has_lost) = (0, false);
                going.place = known.place.clone();
            }
            ("begin", _) => known.has_lost = true,
            _ => {}
        }
        if let Some(offset) = reply.headers.get("upload-offset")
            && going.place == known.place
        {
            known.here = offset.parse().unwrap();
        }
    }

    fn step(&mut self) {
        let who = self.any.next(2) as usize;
        match self.any.next(40) {
            0 => self.restart(),
            // As after a crash: the job's files are as it left them, and nobody hears an answer.
            1 | 2 => {
                let mut going = self.request(who);
                let has_ended = self.half(&mut going).is_some();
                if going.what == "begin" && !has_ended {
                    self.known[who].has_lost = true;
                }
                drop(going);
                self.restart();
            }
            3 => {
                // A new password ends what the one before has begun.
                crate::accounts::steps::change(&self.world, &self.known[who].mover.did, |account| account.epoch += 1);
                self.known[who].token = session(&self.world, &self.known[who].mover.did, 3600);
            }
            4 | 5 => {
                let ahead = self.any.of(&[0, HOUR, 5 * HOUR, 7 * HOUR, 30 * HOUR]);
                server::sweep_uploads(&self.world.server, now_ms() + ahead, &|_| ());
                for who in 0..2 {
                    // Nothing goes in the first six hours of a server.
                    assert!(ahead < 6 * HOUR || self.row(who).is_none_or(|row| row.ends > now_ms() + ahead - 1000));
                }
            }
            6 | 7 => {
                let known = &self.known[who];
                let size = self.any.of(&[10, 300_000, 900_000]);
                let body = format!(r#"{{"repo":"{}","collection":"{NOTE}","rkey":"n{}","record":{{"$type":"{NOTE}","text":"{} {}"}}}}"#, known.mover.did, self.any.next(4), self.any.next(1 << 30), "y".repeat(size));
                let waits = self.files(who).iter().map(|file| file.1).sum::<usize>();
                let has = self.world.server.store.view(known.mover.number, Reads::Wait).unwrap().size().unwrap() as usize;
                // Only an account that is on may write.
                let turn = |deactivated: Option<u64>| crate::accounts::steps::change(&self.world, &known.mover.did, |account| account.deactivated = deactivated);
                turn(None);
                let reply = self.world.ask(&Ask::post("com.atproto.repo.putRecord", &body).bearer(&known.token));
                turn(Some(now_ms()));
                // The store's word of what it takes isn't the length of the text, so near the edge both are right.
                if waits + has + size > MOST + 10_000 {
                    assert_eq!((reply.status, reply.at("error").as_str()), (400, "AccountDataFull"), "{}", reply.text());
                } else if waits + has + size < MOST - 100_000 {
                    assert_eq!(reply.status, 200, "{}", reply.text());
                }
            }
            8 | 9 => {
                let known = &self.known[who];
                let file = &known.stream[..if self.any.one_in(3) { 10 } else { known.whole }];
                let reply = self.world.ask(&Ask::upload(IMPORT, CAR, file).bearer(&known.token));
                // An hour has twenty of these.
                if reply.status != 429 {
                    assert_eq!(reply.status, if file.len() == 10 { 400 } else { 200 }, "{}", reply.text());
                    assert!(self.row(who).is_none_or(|row| row.status.is_some()));
                }
            }
            10..14 => {
                // Another request comes when this one has brought its body.
                let mut first = self.request(who);
                let answer = self.half(&mut first);
                for _ in 0..=self.any.next(2) {
                    let other = if self.any.one_in(4) { 1 - who } else { who };
                    let mut second = self.request(other);
                    let answer = self.half(&mut second);
                    self.end(second, answer);
                }
                self.end(first, answer);
            }
            way => {
                match way {
                    14 => self.world.server.store.standin_full(true),
                    15 => self.world.server.store.standin_conflicts(self.any.next(3) as u32),
                    16 => store::standin_free(self.any.of(&[1, 1_000_000, 6_000_000])),
                    _ => {}
                }
                let mut going = self.request(who);
                let answer = self.half(&mut going);
                self.end(going, answer);
                self.world.server.store.standin_full(false);
                self.world.server.store.standin_conflicts(0);
                store::standin_free(10_000_000_000);
            }
        }
        self.check();
    }

    fn restart(&mut self) {
        self.world.restart(configure);
        while self.world.server.files.is_sweeping() {
            std::thread::yield_now();
        }
        self.known.iter_mut().for_each(|known| known.owed = 0);
    }

    fn check(&mut self) {
        let mut notes = Vec::new();
        let mut waiting = 0;
        for who in 0..2 {
            let (row, files) = (self.row(who), self.files(who));
            let known = &self.known[who];
            let number = known.mover.number;
            notes.extend(row.iter().map(|row| String::from_utf8(note_key(row.ends, number)).unwrap()));
            let here: usize = files.iter().map(|file| file.1).sum();
            assert_eq!(self.world.server.files.uploaded(number), here as u64);
            waiting += here as u64;
            match &row {
                Some(row) if row.status.is_none() => {
                    assert!(row.ends <= now_ms() + 6 * HOUR && row.ends - row.began <= 72 * HOUR);
                    if !(files.is_empty() && known.has_lost) {
                        assert_eq!(files.iter().map(|file| file.0.as_str()).collect::<Vec<_>>(), [row.id.as_str()]);
                        assert!(row.length.is_none_or(|length| here as u64 <= length));
                        // What is here is what was sent, each byte at its place.
                        let bytes = std::fs::read(self.world.server.config.blobs.join(number.to_string()).join(format!("upload-{}", row.id))).unwrap();
                        assert!(bytes == known.stream[..bytes.len()]);
                        // And nobody was ever told of more.
                        assert!(known.place != format!("/imports/{}", row.id) || bytes.len() >= known.here, "{} of {}", bytes.len(), known.here);
                    }
                }
                _ => assert!(files.is_empty(), "{files:?} of {row:?}"),
            }
            let has = self.world.server.store.view(number, Reads::Wait).unwrap().size().unwrap() as usize;
            assert!(here == 0 || here + has <= MOST + 100_000, "{here} beside {has}");
            let paid = self.world.server.limits.used(&self.world.server, number, false) as usize;
            assert!(paid * 200_000 >= known.owed, "{paid} points for {}", known.owed);
        }
        notes.sort();
        assert_eq!(rows(&self.world, 0, "c/u/").into_iter().map(|row| row.0).collect::<Vec<_>>(), notes);
        assert_eq!(self.world.server.files.uploaded_by_all(), waiting);
        large::nothing_is_left(&self.world);
    }
}

/// How much of it: more for whoever looks for something, as with `ANY_ORDER_SEEDS=2000`
fn number(name: &str, usual: u64) -> u64 {
    std::env::var(name).map_or(usual, |text| text.parse().unwrap())
}

#[test]
fn requests_in_any_order() {
    let (first, count, steps) = (number("ANY_ORDER_FROM", 1), number("ANY_ORDER_SEEDS", 12), number("ANY_ORDER_STEPS", 150));
    let mut came = BTreeMap::new();
    for seed in first..first + count {
        let mut all = All::new(seed);
        for step in 0..steps {
            // For whoever looks for the reason
            let place = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| all.step()));
            if let Err(error) = place {
                eprintln!("seed {seed}, step {step}");
                std::panic::resume_unwind(error);
            }
        }
        all.came.iter().for_each(|(what, count)| *came.entry(*what).or_insert(0) += count);
    }
    println!("{came:?}");
    // It has tried what it is for.
    for what in [("begin", 201), ("begin", 413), ("piece", 200), ("piece", 204), ("piece", 409), ("piece", 413), ("piece", 404), ("piece", 503), ("look", 204), ("end", 204)] {
        assert!(came.contains_key(&what), "never a {what:?}");
    }
}

/// The same from eight threads at once, for two accounts, so that requests of one upload meet at any point. Nobody knows what each of them hears, but when all is quiet the disk, the rows and what is counted say the same.
#[test]
fn requests_at_the_same_time() {
    for seed in 1..=number("ANY_ORDER_SEEDS", 6) {
        let mut all = All::new(seed);
        let place = [std::sync::Mutex::new(String::new()), std::sync::Mutex::new(String::new())];
        for _ in 0..10 {
            let (world, known, place) = (&all.world, &all.known, &place);
            let counts: Vec<BTreeMap<u16, usize>> = std::thread::scope(|scope| {
                let threads: Vec<_> = (0..8u64).map(|number| scope.spawn(move || {
                    let mut any = Any((seed * 100 + number).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
                    let mut counts = BTreeMap::new();
                    for _ in 0..12 {
                        let who = any.next(2) as usize;
                        let there = place[who].lock().unwrap().clone();
                        let kind = any.next(10);
                        let from = if kind < 3 { 0 } else { any.of(&[0, 0, 500, 1000, known[who].whole]) };
                        let size = any.of(&[0, 500, 1000, 400_000]);
                        let body = Incoming::standin(&known[who].stream[from..from + size], !any.one_in(4));
                        let (size, from) = (size.to_string(), from.to_string());
                        let token = &known[who].token;
                        let mut job = match kind {
                            0..3 => job(token, Method::Post, &format!("/xrpc/{IMPORT}"), &[("Content-Type", CAR), ("Content-Length", size.as_str()), ("Upload-Complete", "?0")], body),
                            3..8 => job(token, Method::Patch, &there, &[("Content-Type", PIECE), ("Content-Length", size.as_str()), ("Upload-Offset", from.as_str()), ("Upload-Complete", any.of(&["?0", "?0", "?1"]))], body),
                            8 => job(token, Method::Head, &there, &[], Incoming::standin(b"", true)),
                            _ => job(token, Method::Delete, &there, &[], Incoming::standin(b"", true)),
                        };
                        let reply = drive(world, &mut job);
                        if let Some(next) = reply.headers.get("location") {
                            *place[who].lock().unwrap() = next.to_string();
                        }
                        *counts.entry(reply.status).or_insert(0) += 1;
                        if any.one_in(6) {
                            server::sweep_uploads(&world.server, now_ms() + 8 * HOUR, &|_| ());
                        }
                    }
                    counts
                })).collect();
                threads.into_iter().map(|thread| thread.join().unwrap()).collect()
            });
            assert!(counts.iter().flat_map(|counts| counts.keys()).all(|status| [200, 201, 204, 400, 404, 409, 429, 503].contains(status)), "{counts:?}");
            // A new upload may have taken the room of the last one and then come to nothing. And nobody has heard how much is here.
            for (known, place) in all.known.iter_mut().zip(place) {
                (known.has_lost, known.here, known.owed) = (true, 0, 0);
                known.place = place.lock().unwrap().clone();
            }
            all.check();
        }
    }
}

/// As `World::finish`, without a look at what a batch expects: that is for one thread.
fn drive(world: &World, job: &mut Job) -> Reply {
    let mut reads = Reads::Cached;
    for _ in 0..10_000 {
        match job.run(&world.server, reads) {
            Step::Cold | Step::Again => reads = Reads::Wait,
            Step::Later(pause) => std::thread::sleep(pause),
            Step::Append => {
                if let Err(fault) = job.append(&world.server) {
                    let Step::Answer(response) = job.give_up(&world.server, fault) else { panic!("no answer") };
                    job.clean(&world.server);
                    return crate::world::reply(response);
                }
            }
            Step::Answer(response) | Step::Commit(_, response) => {
                job.clean(&world.server);
                return crate::world::reply(response);
            }
            _ => panic!("something else"),
        }
    }
    panic!("it goes on for ever");
}
