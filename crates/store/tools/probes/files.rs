// One file per account: what do 20,000 small files cost to write durably, to open warm, and to read cold?
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::time::Instant;
extern "C" { fn getrusage(who: i32, out: *mut [i64; 18]) -> i32; fn syncfs(fd: i32) -> i32; fn posix_fadvise(fd: i32, a: i64, b: i64, how: i32) -> i32; fn sync_file_range(fd: i32, a: i64, b: i64, f: u32) -> i32; }
fn cpu() -> f64 { let mut r = [0i64; 18]; unsafe { getrusage(1, &mut r) }; (r[0] * 1_000_000 + r[1] + r[2] * 1_000_000 + r[3]) as f64 }
fn main() {
    let root = std::env::args().nth(1).unwrap(); let count = 20_000usize; let size = 12_000;
    for i in 0..256 { std::fs::create_dir_all(format!("{root}/files/{i:02x}")).unwrap(); }
    let name = |i: usize, g: usize| format!("{root}/files/{:02x}/{:08x}-{:016x}", i & 255, i, g);
    let data = vec![9u8; size];
    // 2,000 files with an fsync each, then the rest in rounds of 1,000 with one syncfs
    let (c, t) = (cpu(), Instant::now());
    for i in 0..2000 { let f = File::create(name(i, 1)).unwrap(); f.write_all_at(&data, 0).unwrap(); f.sync_all().unwrap(); }
    println!("write + fsync, one by one: {:.0} us each, {:.1} us CPU", t.elapsed().as_secs_f64() * 1e6 / 2000.0, (cpu() - c) / 2000.0);
    let (c, t) = (cpu(), Instant::now());
    for round in 0..4 { let open: Vec<File> = (2000 + round * 500..2500 + round * 500).map(|i| { let f = File::create(name(i, 1)).unwrap(); f.write_all_at(&data, 0).unwrap(); unsafe { sync_file_range(f.as_raw_fd(), 0, 0, 2) }; f }).collect(); for f in &open { f.sync_all().unwrap(); } }
    println!("500 at once, writeback started first, then an fsync each: {:.0} us each, {:.1} us CPU", t.elapsed().as_secs_f64() * 1e6 / 2000.0, (cpu() - c) / 2000.0);
    let (c, t) = (cpu(), Instant::now()); let mut longest = 0.0f64;
    let dir = File::open(&root).unwrap();
    for round in 0..16 { for i in 4000 + round * 1000..5000 + round * 1000 { File::create(name(i, 1)).unwrap().write_all_at(&data, 0).unwrap(); } let s = Instant::now(); assert_eq!(unsafe { syncfs(dir.as_raw_fd()) }, 0); longest = longest.max(s.elapsed().as_secs_f64() * 1e3); }
    println!("1,000 at once, one syncfs: {:.0} us each, {:.1} us CPU, longest syncfs {longest:.0} ms", t.elapsed().as_secs_f64() * 1e6 / 16000.0, (cpu() - c) / 16000.0);
    let mut buffer = vec![0u8; 16384];
    let (c, t) = (cpu(), Instant::now());
    for i in 0..count { let f = File::open(name(i * 7919 % count, 1)).unwrap(); f.read_at(&mut buffer, 0).unwrap(); }
    println!("warm open + read 12 KB + close: {:.2} us each, {:.2} us CPU", t.elapsed().as_secs_f64() * 1e6 / count as f64, (cpu() - c) / count as f64);
    let f = File::open(name(5, 1)).unwrap(); let mut small = [0u8; 400]; let c = cpu(); let t = Instant::now();
    for i in 0..200_000u64 { f.read_at(&mut small, i % 11_000).unwrap(); }
    println!("warm pread of 400 bytes: {:.3} us each, {:.3} us CPU", t.elapsed().as_secs_f64() * 5.0, (cpu() - c) / 200_000.0);
    // Cold data (inodes and names stay cached: dropping those needs root)
    for i in 0..count { let f = File::open(name(i, 1)).unwrap(); unsafe { posix_fadvise(f.as_raw_fd(), 0, 0, 4) }; }
    let mut each = Vec::new(); let c = cpu();
    for i in 0..3000 { let s = Instant::now(); let f = File::open(name(i * 7919 % count, 1)).unwrap(); f.read_at(&mut buffer, 0).unwrap(); each.push(s.elapsed().as_secs_f64() * 1e6); }
    each.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!("cold read of 12 KB: {:.0} us median, {:.0} p99, {:.1} us CPU", each[1500], each[2970], (cpu() - c) / 3000.0);
    let (c, t) = (cpu(), Instant::now());
    let mut found = 0; for i in 0..256 { found += std::fs::read_dir(format!("{root}/files/{i:02x}")).unwrap().count(); }
    println!("list all {found} names: {:.1} ms", t.elapsed().as_secs_f64() * 1e3); let _ = c;
    let (c, t) = (cpu(), Instant::now());
    for i in 0..count { std::fs::remove_file(name(i, 1)).unwrap(); }
    println!("unlink: {:.1} us each, {:.1} us CPU", t.elapsed().as_secs_f64() * 1e6 / count as f64, (cpu() - c) / count as f64);
    std::fs::remove_dir_all(format!("{root}/files")).unwrap();
}
