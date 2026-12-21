// CPU time of crates/gzip per answer, and of zlib at the reference's level beside it. See speed.sh.
//
//     speed FOLDER ROUNDS warm|cold

use gzip::Compressor;
use std::hint::black_box;

#[repr(C)]
struct Time {
    seconds: i64,
    nanos: i64,
}

unsafe extern "C" {
    fn clock_gettime(clock: i32, time: *mut Time) -> i32;
    fn compress2(out: *mut u8, room: *mut u64, bytes: *const u8, len: u64, level: i32) -> i32;
}

/// This thread's CPU time in ns.
fn now() -> i64 {
    let mut time = Time { seconds: 0, nanos: 0 };
    unsafe { clock_gettime(3, &mut time) };
    time.seconds * 1_000_000_000 + time.nanos
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let rounds: usize = args[2].parse().unwrap();
    let mut other = vec![1u8; if args[3] == "cold" { 8 << 20 } else { 0 }];
    let mut compressor = Compressor::new();
    let mut out = Vec::new();
    let mut ours = move |bytes: &[u8]| {
        out.clear();
        compressor.gzip(bytes, &mut out);
        black_box(&out).len()
    };
    let mut room = vec![0; 1 << 20];
    let mut zlib = move |bytes: &[u8]| {
        let mut len = room.len() as u64;
        unsafe { compress2(room.as_mut_ptr(), &mut len, bytes.as_ptr(), bytes.len() as u64, 6) };
        len as usize + 12
    };
    let clock = (0..10000).map(|_| -now() + now()).min().unwrap();

    let mut kinds: Vec<_> = std::fs::read_dir(&args[1]).unwrap().map(|entry| entry.unwrap().path()).collect();
    kinds.sort();
    for kind in kinds {
        let files: Vec<Vec<u8>> = std::fs::read_dir(&kind).unwrap().map(|entry| std::fs::read(entry.unwrap().path()).unwrap()).collect();
        let len: usize = files.iter().map(Vec::len).sum();
        for (name, compress) in [("ours", &mut ours as &mut dyn FnMut(&[u8]) -> usize), ("zlib6", &mut zlib)] {
            let mut least = vec![i64::MAX; files.len()];
            let mut size = 0;
            for round in 0..rounds {
                for (i, bytes) in files.iter().enumerate() {
                    // What a server does between two answers puts its own things into the caches.
                    other.iter_mut().step_by(64).for_each(|byte| *byte ^= 1);
                    let start = now();
                    let written = compress(black_box(bytes));
                    least[i] = least[i].min(now() - start - clock);
                    size += if round == 0 { written } else { 0 };
                }
            }
            let nanos: i64 = least.iter().sum();
            println!("{} {name} {} {} {size}", kind.file_name().unwrap().display(), len / files.len(), nanos / files.len() as i64);
        }
    }
}
