//! What json, lexicon and cbor take for the paths of a server. See run.sh.
//!
//!   ours INPUTS
//!
//! A line for each step: "ours", the path, the input, the step, nanoseconds of CPU time (median, first and third quartile),
//! allocations, bytes allocated, bytes read or written. A step's time has the freeing of what it makes in it, so that the steps
//! add up to the path.

use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use cbor::Limits;
use json::Json;
use lexicon::{Lexicons, Validity};

struct Counting;
static COUNT: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        COUNT.store(COUNT.load(Relaxed) + 1, Relaxed);
        BYTES.store(BYTES.load(Relaxed) + layout.size() as u64, Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        unsafe { System.dealloc(at, layout) }
    }
    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        COUNT.store(COUNT.load(Relaxed) + 1, Relaxed);
        BYTES.store(BYTES.load(Relaxed) + size as u64, Relaxed);
        unsafe { System.realloc(at, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[repr(C)]
struct Time {
    seconds: i64,
    nanoseconds: i64,
}
unsafe extern "C" {
    fn clock_gettime(clock: i32, time: *mut Time) -> i32;
}

/// This thread's CPU time. What others do on the same CPU isn't in it, though the caches that they empty are.
fn now() -> u64 {
    let mut time = Time { seconds: 0, nanoseconds: 0 };
    unsafe { clock_gettime(3, &mut time) };
    time.seconds as u64 * 1_000_000_000 + time.nanoseconds as u64
}

const ROUNDS: usize = 41;
const ROUND: u64 = 2_000_000;

fn time(path: &str, input: &str, step: &str, size: usize, mut work: impl FnMut()) {
    work();
    let (count, bytes) = (COUNT.load(Relaxed), BYTES.load(Relaxed));
    work();
    let (count, bytes) = (COUNT.load(Relaxed) - count, BYTES.load(Relaxed) - bytes);
    let mut times = 1;
    loop {
        let start = now();
        for _ in 0..times {
            work();
        }
        if now() - start >= ROUND {
            break;
        }
        times *= 2;
    }
    let mut taken: Vec<f64> = Vec::new();
    for _ in 0..ROUNDS {
        let start = now();
        for _ in 0..times {
            work();
        }
        taken.push((now() - start) as f64 / times as f64);
    }
    taken.sort_by(f64::total_cmp);
    let at = |part: usize| taken[(ROUNDS - 1) * part / 4];
    println!("ours\t{path}\t{input}\t{step}\t{:.0}\t{:.0}\t{:.0}\t{count}\t{bytes}\t{size}", at(2), at(1), at(3));
}

/// As the server has it, crates/server/src/input.rt
const BODY: Limits = Limits { depth: 131, items: 1 << 18 };
const METHOD: &str = "com.atproto.repo.createRecord";

/// A whole createRecord as far as these crates go, or the message of its refusal.
fn create(lexicons: &Lexicons, body: &[u8], out: &mut Vec<u8>) -> Result<(), String> {
    let json = json::parse_body(body, &BODY)?;
    json::check(&json, 129).map_err(|error| error.message(body))?;
    let json = lexicons.check_input(METHOD, json)?;
    let (record, collection) = (json.get("record").unwrap(), json.get("collection").unwrap().text().unwrap());
    let rkey = json.get("rkey").and_then(Json::text).unwrap_or("3l6oveex3ii2l");
    if let Validity::Invalid(message) = lexicons.validate_record(collection, rkey, record, "$.record") {
        return Err(message);
    }
    json::to_cbor(record, out).map_err(|error| error.message(body))
}

fn write_record(uri: &str, cid: &str, record: &[u8], out: &mut Vec<u8>) {
    out.extend_from_slice(b"{\"uri\":");
    json::write_text(uri.as_bytes(), out);
    out.extend_from_slice(b",\"cid\":\"");
    out.extend_from_slice(cid.as_bytes());
    out.extend_from_slice(b"\",\"value\":");
    json::cbor_to_json(record, out).unwrap();
    out.push(b'}');
}

fn main() {
    let inputs = std::env::args().nth(1).unwrap();
    let inputs = Path::new(&inputs);
    let lexicons = Lexicons::builtin();
    let names = ["short", "rich", "like", "follow", "profile", "longest", "refused"];
    for name in names {
        let body = std::fs::read(inputs.join(format!("{name}.json"))).unwrap();
        let body = body.as_slice();
        let step = |step: &str, work: &mut dyn FnMut()| time("createRecord", name, step, body.len(), work);
        let mut out = Vec::new();
        let is_refused = create(&lexicons, body, &mut out).is_err();
        assert_eq!(is_refused, name == "refused");
        step("whole", &mut || {
            let mut out = Vec::with_capacity(body.len());
            let _ = black_box(create(&lexicons, black_box(body), &mut out));
            black_box(out);
        });
        step("parse", &mut || drop(black_box(json::parse_body(black_box(body), &BODY))));
        let json = json::parse_body(body, &BODY).ok().unwrap();
        step("check", &mut || drop(black_box(json::check(black_box(&json), 129))));
        let mut slot = Some(json::parse_body(body, &BODY).ok().unwrap());
        step("input", &mut || slot = Some(lexicons.check_input(METHOD, black_box(slot.take().unwrap())).unwrap()));
        let (record, collection) = (json.get("record").unwrap(), json.get("collection").unwrap().text().unwrap());
        let rkey = json.get("rkey").and_then(Json::text).unwrap_or("3l6oveex3ii2l");
        step("record", &mut || {
            drop(black_box(lexicons.validate_record(collection, black_box(rkey), black_box(record), "$.record")))
        });
        if is_refused {
            continue;
        }
        let stored = std::fs::read(inputs.join(format!("{name}.cbor"))).unwrap();
        assert!(out == stored, "{name}: other bytes than the reference's");
        step("encode", &mut || {
            let mut out = Vec::with_capacity(body.len());
            drop(black_box(json::to_cbor(black_box(record), &mut out)));
            black_box(out);
        });
    }

    let uri = "at://did:plc:ewvi7nxzyoun6zhxrhs64oiz/app.bsky.feed.post/3l6oveex3ii2l";
    let cid = "bafyreidfayvfuwqa7qlnopdjiqrxzs6blmoeu4rujcjtnci5beludirz2a";
    for name in names {
        let record = std::fs::read(inputs.join(format!("{name}.cbor"))).unwrap();
        time("getRecord", name, "whole", record.len(), || {
            let mut out = Vec::with_capacity(record.len() * 2 + 256);
            write_record(uri, cid, black_box(&record), &mut out);
            black_box(out);
        });
        time("listRecords", name, "whole", record.len() * 100, || {
            let mut out = b"{\"records\":[".to_vec();
            for _ in 0..100 {
                write_record(uri, cid, black_box(&record), &mut out);
                out.push(b',');
            }
            black_box(out);
        });
    }

    for line in std::fs::read_to_string(inputs.join("queries.tsv")).unwrap().lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        let query: Vec<(String, String)> =
            parts[2..].chunks(2).map(|pair| (pair[0].to_string(), pair[1].to_string())).collect();
        assert!(lexicons.check_params(parts[1], &query).is_ok());
        let size = parts[2..].iter().map(|it| it.len() + 1).sum();
        time("params", parts[0], "check", size, || drop(black_box(lexicons.check_params(parts[1], black_box(&query)))));
    }
}
