// How dear is a synced write, by the way the file was prepared? CPU from getrusage(RUSAGE_THREAD), time from the clock.
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::time::Instant;
extern "C" { fn fallocate(fd: i32, mode: i32, off: i64, len: i64) -> i32; fn getrusage(who: i32, out: *mut [i64; 18]) -> i32; }
fn cpu() -> f64 { let mut r = [0i64; 18]; unsafe { getrusage(1, &mut r) }; (r[0] * 1_000_000 + r[1] + r[2] * 1_000_000 + r[3]) as f64 }
fn run(name: &str, prepare: &dyn Fn(&File), size: usize, count: usize) {
    let path = format!("{}/probe.bin", std::env::args().nth(1).unwrap());
    let file = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&path).unwrap();
    prepare(&file); file.sync_all().unwrap();
    let data = vec![7u8; size];
    let (c, t) = (cpu(), Instant::now());
    let mut each = Vec::new();
    for i in 0..count { let s = Instant::now(); file.write_all_at(&data, (i * size) as u64).unwrap(); file.sync_data().unwrap(); each.push(s.elapsed().as_secs_f64() * 1e6); }
    let (c, _t) = (cpu() - c, t.elapsed());
    each.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!("{name:<28} {size:>7} B: {:7.1} us CPU, {:7.0} us median, {:6.0} longest", c / count as f64, each[count / 2], each[count - 1]);
    drop(file); std::fs::remove_file(path).unwrap();
}
fn main() {
    for size in [8192usize, 131072] {
        let count = 400; let total = size * count;
        for _ in 0..2 {
            run("append", &|_| {}, size, count);
            run("fallocate", &|f| unsafe { assert_eq!(fallocate(f.as_raw_fd(), 0, 0, total as i64), 0) }, size, count);
            run("written with zeros before", &|f| { let z = vec![0u8; 1 << 20]; let mut at = 0; while at < total { f.write_all_at(&z, at as u64).unwrap(); at += z.len(); } }, size, count);
        }
    }
}
