// How much is rewritten a day at 100,000 accounts? A simulation of the policy only, with no IO.
// Accounts: log-normal, half with 9 records or fewer, 27 million in all, at most 250,000 (cocoon's set: half <= 9, 26.9 million).
// Sizes: 378 bytes a record (cocoon's largest: 192,500 records, 243,800 blocks, 67 MB = 348 a record), +70 for the tables, nodes in it.
struct Rng(u64);
impl Rng { fn next(&mut self) -> u64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; self.0.wrapping_mul(0x2545F4914F6CDD1D) }
  fn unit(&mut self) -> f64 { (self.next() >> 11) as f64 / (1u64 << 53) as f64 }
  fn normal(&mut self) -> f64 { (-2.0 * (1.0 - self.unit()).ln()).sqrt() * (6.283185307 * self.unit()).cos() } }
#[derive(Clone, Default)] struct A { records: f64, base: f64, top: f64, tail: f64, dirty: i32 }
const RECORD: f64 = 420.0; const PATH: f64 = 450.0;
fn main() {
    let commits_a_day: usize = std::env::args().nth(1).unwrap().parse().unwrap();
    let mut rng = Rng(88172645463325252);
    let mut accounts: Vec<A> = (0..100_000).map(|_| A { records: (2.2 + 2.6 * rng.normal()).exp().min(250_000.0).floor(), ..A::default() }).collect();
    let total: f64 = accounts.iter().map(|a| a.records).sum();
    let scale = 27e6 / total; for a in &mut accounts { a.records = (a.records * if a.records > 9.0 { scale } else { 1.0 }).min(250_000.0); }
    let total: f64 = accounts.iter().map(|a| a.records).sum();
    // 30% of the accounts write on a day. Who: drawn by the square root of the size, 1 commit each, the rest again by the size.
    let weight: Vec<f64> = accounts.iter().scan(0.0, |s, a| { *s += (a.records + 1.0).sqrt(); Some(*s) }).collect();
    let heavy: Vec<f64> = accounts.iter().scan(0.0, |s, a| { *s += a.records + 1.0; Some(*s) }).collect();
    let pick = |w: &Vec<f64>, r: &mut Rng| { let x = r.unit() * w[w.len() - 1]; w.partition_point(|v| *v <= x).min(w.len() - 1) };
    println!("{:.1} million records, {:.1} GB, {commits_a_day} commits a day", total / 1e6, total * RECORD / 1e9);
    for (name, fraction, forget) in [("whole file each time", 0.0, 0), ("base + top, base when top > 1/8", 0.125, 0), ("the same, and removed records gone in 7 days", 0.125, 7), ("top > 1/4, 7 days", 0.25, 7), ("top > 1/16, 7 days", 0.0625, 7)] {
        let mut accounts = accounts.clone(); for a in &mut accounts { a.base = a.records * RECORD; if a.base < 65536.0 { a.top = a.base; a.base = 0.0 } }
        let (mut tops, mut bases, mut files, mut days) = (0.0, 0.0, 0usize, 0);
        let mut rng = Rng(99);
        for day in 0..70 {
            let mut today = std::collections::HashSet::new();
            while today.len() < 30_000 { let i = pick(&weight, &mut rng); if today.insert(i) { accounts[i].tail += 1.0; } }
            for _ in 0..commits_a_day.saturating_sub(30_000) { let i = pick(&heavy, &mut rng); accounts[i].tail += 1.0; today.insert(i); }
            let count = day >= 30; if count { days += 1 }
            for i in 0..accounts.len() { let a = &mut accounts[i];
                let due = forget > 0 && a.dirty > 0 && day - a.dirty >= forget;
                if a.tail == 0.0 && !due { continue }
                let n = a.tail; a.tail = 0.0; a.records += n;
                if n > 0.0 && a.base > 0.0 && a.dirty == 0 && rng.unit() < 1.0 - 0.95f64.powf(n) { a.dirty = day.max(1) } // 1 commit in 20 deletes or replaces a record
                // new nodes that live on: one path once, then about a third of a node for each record
                a.top += n * RECORD + if a.base > 0.0 && a.top < 4096.0 { PATH * (a.records.ln() / 4f64.ln()).max(1.0) } else { 0.0 };
                if a.base == 0.0 && a.top < 65536.0 { if count { tops += a.top + 4096.0; files += 1 } continue }
                if a.top > a.base * fraction || due { a.base = a.records * RECORD; a.top = 0.0; a.dirty = 0; if count { bases += a.base; tops += 4096.0; files += 2 } }
                else if count { tops += a.top + 4096.0; files += 1 }
            }
        }
        let d = days as f64; println!("{name:<46}: {:6.2} GB a day in tops, {:6.2} in bases, {:5.0} files a day, {:6.1} KB a commit", tops / d / 1e9, bases / d / 1e9, files as f64 / d, (tops + bases) / d / commits_a_day as f64 / 1e3);
    }
}
