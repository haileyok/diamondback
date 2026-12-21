//! What the housekeeper decides, over years of a store that exists only as numbers.

use store::policy::{self, Kept, Need, Plan, Rules};

const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;
/// Some day in 2026.
const START: u64 = 1_780_000_000_000;

fn rules() -> Rules {
    let options = store::Options::new();
    Rules {
        segment_age_ms: options.segment_age_ms,
        tail_bytes: options.tail_bytes,
        keep_events_ms: options.keep_events_ms,
        forget_after_ms: options.forget_after_ms,
        base_bytes: options.base_bytes,
        checkpoint_bytes: options.checkpoint_bytes,
        checkpoint_age_ms: options.checkpoint_age_ms,
        patience_ms: options.patience_ms,
    }
}

fn need(account: u32, from: u64, size: usize, forget: u64) -> Need {
    Need { account, from, size, forget }
}

fn accounts(due: Vec<Need>) -> Vec<u32> {
    due.iter().map(|need| need.account).collect()
}

#[test]
fn which_accounts_are_due() {
    let rules = rules();
    let needs = [need(1, 50, 10, 0), need(2, 150, 1000, 0), need(3, u64::MAX, 0, START), need(4, 250, 500, START - 1)];
    assert_eq!(accounts(policy::due(&needs, 0, 1510, START, &rules)), []);
    assert_eq!(accounts(policy::due(&needs, 100, 1510, START, &rules)), [1]);
    assert_eq!(accounts(policy::due(&needs, 0, 1510, START + 7 * DAY - 1, &rules)), [4]);
    assert_eq!(accounts(policy::due(&needs, 0, 1510, START + 7 * DAY, &rules)), [3, 4]);
    // The clock was ahead when that was noted.
    assert_eq!(accounts(policy::due(&needs, 0, 1510, START - 1, &rules)), [3]);
    // If the memory is at its limit, the largest go until half of it is free.
    let tight = |tail_bytes| Rules { tail_bytes, ..rules };
    assert_eq!(accounts(policy::due(&needs, 0, 1510, START, &tight(1511))), []);
    assert_eq!(accounts(policy::due(&needs, 0, 1510, START, &tight(1510))), [2]);
    assert_eq!(accounts(policy::due(&needs, 0, 1510, START, &tight(1000))), [2, 4]);
    assert_eq!(accounts(policy::due(&needs, 0, 1510, START, &tight(1))), [2, 4, 1]);
    assert_eq!(accounts(policy::due(&needs, 100, 1510, START, &tight(1000))), [1, 2]);
}

#[test]
fn when_segments_go() {
    let rules = rules();
    let day = rules.keep_events_ms;
    // Each was closed when the next one was begun.
    let segments = [(100, START), (200, START + 10), (300, START + 20)];
    let horizon = |event, now| policy::horizon(&segments, event, now, &rules);
    assert_eq!(horizon(None, START + 9 + day), 0);
    assert_eq!(horizon(None, START + 10 + day), 200);
    assert_eq!(horizon(None, START + 20 + day), 300);
    assert_eq!(horizon(None, u64::MAX), 300);
    // An event that is still kept holds its segment.
    assert_eq!(horizon(Some(199), START + 20 + day), 0);
    assert_eq!(horizon(Some(200), START + 20 + day), 200);
    assert_eq!(horizon(Some(300), START + 20 + day), 300);
    assert_eq!(policy::horizon(&segments[..1], None, u64::MAX, &rules), 0);
    // The clock was a year ahead when the second one was begun. The third one knows better.
    let jumped = [(100, START), (200, START + 365 * DAY), (300, START + 20)];
    assert_eq!(policy::horizon(&jumped, None, START + 19 + day, &rules), 0);
    assert_eq!(policy::horizon(&jumped, None, START + 20 + day, &rules), 300);
    assert_eq!(policy::horizon(&jumped, Some(250), START + 20 + day, &rules), 200);
    // And a segment that was begun in the future is replaced at once.
    assert!(policy::wants_segment(&jumped[..2], START + 1, &rules));
    assert!(!policy::wants_segment(&jumped, START + 6 * HOUR + 19, &rules));
    assert!(policy::wants_segment(&jumped, START + 6 * HOUR + 20, &rules));

    let overdue = |from, now| policy::overdue_ms(from, &segments, now, &rules);
    assert_eq!([overdue(100, START + 10 + day), overdue(199, START + 13 + day), overdue(200, START + 13 + day)], [0, 3, 0]);
    assert_eq!([overdue(200, START + 23 + day), overdue(300, u64::MAX - 1), overdue(u64::MAX, u64::MAX - 1)], [3, 0, 0]);
}

#[test]
fn what_an_account_gets() {
    let rules = rules();
    let plan = |base, forget, can_renew| policy::plan(base, forget, can_renew, START + 7 * DAY, &rules);
    assert_eq!(plan(None, 0, true), Plan::Whole(65536));
    assert_eq!(plan(None, START, false), Plan::Whole(65536));
    assert_eq!(plan(Some(80_000), 0, true), Plan::Top(10_000));
    assert_eq!(plan(Some(80_000), START + 1, true), Plan::Top(10_000));
    assert_eq!(plan(Some(80_000), START, true), Plan::Base);
    assert_eq!(plan(Some(80_000), START, false), Plan::Top(u64::MAX));
    assert!(policy::is_large(65537, &rules) && !policy::is_large(65536, &rules));

    let segments = [(100, START), (200, START + 10), (300, START + 20)];
    let forget = |before, is_stale, from, now| policy::forget_ms(before, is_stale, from, &segments, now, &rules);
    let now = START + HOUR;
    assert_eq!([forget(5, false, 250, now), forget(5, true, 250, now), forget(0, false, 250, now)], [0, 5, 0]);
    assert_eq!([forget(0, true, 100, now), forget(0, true, 199, now), forget(0, true, 200, now)], [START, START, START + 10]);
    assert_eq!([forget(0, true, 300, now), forget(0, true, u64::MAX, now)], [START + 20, START + 20]);
    // Never in the future.
    assert_eq!([forget(0, true, 300, START + 15), forget(0, true, 200, START + 5)], [START + 15, START + 5]);
    // A segment in which nothing happened for days, and one that is still open.
    let idle = [(100, START), (200, START + 3 * DAY)];
    let forget = |from, now| policy::forget_ms(0, true, from, &idle, now, &rules);
    assert_eq!([forget(150, START + 5 * DAY), forget(250, START + 5 * DAY)], [START + 3 * DAY - 6 * HOUR, START + 5 * DAY - 6 * HOUR]);

    let over = |tries, overdue, is_tight| policy::is_patience_over(tries, overdue, is_tight, &rules);
    assert!(over(3, DAY, false) && over(3, 0, true));
    assert!(!over(2, 9 * DAY, false) && !over(2, 0, true) && !over(9, DAY - 1, false));
}

#[test]
fn when_a_checkpoint_is_due() {
    let rules = rules();
    let kept = |from, length, age| Kept { from, length, time_ms: START - age };
    let is_due = |kept: &[Kept], end, changed| policy::wants_checkpoint(kept, (100, START - 6 * HOUR), end, changed, START, &rules);
    // A store in which nothing ever happened has none.
    assert!(!is_due(&[], 100, 100) && is_due(&[], 101, 101));
    let much = 128 << 20;
    let (young, old) = (kept(500, 1000, 6 * HOUR - 1), kept(500, 1000, 6 * HOUR));
    assert!(!is_due(&[young], 500 + much - 1, 500 + much - 1) && is_due(&[young], 500 + much, 500 + much));
    // A large one is written less often.
    let large = kept(500, much, HOUR);
    assert!(!is_due(&[large], 500 + 4 * much - 1, 500) && is_due(&[large], 500 + 4 * much, 500));
    // After some hours, until both have seen the last change.
    assert!(is_due(&[old], 500, 500) && is_due(&[old, kept(400, 1000, DAY)], 500, 500));
    assert!(!is_due(&[old, kept(400, 1000, DAY)], 500, 400) && is_due(&[old, kept(400, 1000, DAY)], 500, 401));
    assert!(!is_due(&[young, kept(400, 1000, DAY)], 500, 401));
    // One that doesn't say when it was made is replaced.
    assert!(is_due(&[Kept { from: 500, length: 1000, time_ms: 0 }], 500, 500));
}

// ---- 100,000 accounts for 70 days, as in tools/probes/amplify.rs

struct Dice(u64);

impl Dice {
    fn unit(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 11) as f64 / (1u64 << 53) as f64
    }

    fn normal(&mut self) -> f64 {
        (-2.0 * (1.0 - self.unit()).ln()).sqrt() * (std::f64::consts::TAU * self.unit()).cos()
    }

    /// By weights that were added up.
    fn pick(&mut self, sums: &[f64]) -> usize {
        let x = self.unit() * sums[sums.len() - 1];
        sums.partition_point(|sum| *sum <= x).min(sums.len() - 1)
    }
}

/// The bytes of a record with its share of the nodes and tables, and of a path through a tree for each of its layers.
const RECORD: f64 = 420.0;
const PATH: f64 = 450.0;

/// What a commit takes in the log, with its share of the group's page, and in the memory.
const IN_LOG: u64 = 8192;
const IN_TAIL: usize = 800;

#[derive(Clone, Copy, Default)]
struct Account {
    records: f64,
    base: f64,
    /// The repo's part of the top.
    top: f64,
    /// Commits that are only in the log, and the position of the first.
    tail: f64,
    from: u64,
    is_stale: bool,
    /// Whether one of them removed or replaced a record that the base has.
    removes: bool,
    forget: u64,
    /// When the first record was removed that is still in the base. The policy doesn't get to know.
    removed: u64,
}

struct Sums {
    tops: f64,
    bases: f64,
    files: usize,
    commits: usize,
    log: usize,
    tail: usize,
    /// The longest that a removed record stayed in a base.
    stayed: u64,
}

fn simulate(commits_a_day: usize, days: usize, rules: &Rules) -> Sums {
    let mut dice = Dice(88_172_645_463_325_252);
    let mut accounts = vec![Account::default(); 100_000];
    for account in &mut accounts {
        account.records = (2.2 + 2.6 * dice.normal()).exp().min(250_000.0).floor();
    }
    let scale = 27e6 / accounts.iter().map(|account| account.records).sum::<f64>();
    let (mut roots, mut sizes) = (vec![0.0; 100_000], vec![0.0; 100_000]);
    let (mut root, mut size) = (0.0, 0.0);
    for (i, account) in accounts.iter_mut().enumerate() {
        account.records = (account.records * if account.records > 9.0 { scale } else { 1.0 }).min(250_000.0);
        root += (account.records + 1.0).sqrt();
        size += account.records + 1.0;
        (roots[i], sizes[i]) = (root, size);
        account.base = account.records * RECORD;
        account.from = u64::MAX;
        if account.base < rules.base_bytes as f64 {
            (account.top, account.base) = (account.base, 0.0);
        }
    }

    let mut dice = Dice(99);
    let mut now = START;
    let mut end = 1 << 32;
    let mut segments = vec![(end, now)];
    let mut sums = Sums { tops: 0.0, bases: 0.0, files: 0, commits: 0, log: 0, tail: 0, stayed: 0 };
    let mut tail = 0;
    // The events are as old as their segment, so they never hold it for longer.
    for step in 0..days * 288 {
        let counts = step >= days * 288 * 3 / 7;
        now += 300_000;
        // A third of the accounts write on a day, and most of the others' commits are by a few.
        for number in 0..commits_a_day / 288 {
            let i = dice.pick(if number * 288 < 30_000 { &roots } else { &sizes });
            let account = &mut accounts[i];
            account.from = account.from.min(end);
            account.tail += 1.0;
            if account.base > 0.0 && dice.unit() < 0.05 {
                account.removes = true;
                if account.removed == 0 {
                    account.removed = now;
                }
            }
            tail += IN_TAIL;
            end += IN_LOG;
            if counts {
                sums.commits += 1;
            }
            if end - segments[segments.len() - 1].0 >= 64 << 20 {
                segments.push((end, now));
            }
        }
        if policy::wants_segment(&segments, now, rules) {
            segments.push((end, now));
        }
        let horizon = policy::horizon(&segments, None, now, rules);
        if horizon == 0 && tail < rules.tail_bytes && step % 12 != 0 {
            continue;
        }
        let needs = accounts.iter().enumerate().filter(|(_, account)| account.tail > 0.0 || account.forget != 0);
        let needs: Vec<Need> =
            needs.map(|(i, account)| need(i as u32, account.from, account.tail as usize * IN_TAIL, account.forget)).collect();
        for due in policy::due(&needs, horizon, tail, now, rules) {
            let account = &mut accounts[due.account as usize];
            let commits = std::mem::take(&mut account.tail);
            tail -= commits as usize * IN_TAIL;
            account.records += commits;
            account.is_stale |= std::mem::take(&mut account.removes);
            // One path of nodes that live on, and about a third of a node for each record.
            let path = if account.base > 0.0 && account.top < 4096.0 && commits > 0.0 {
                PATH * (account.records.ln() / 4f64.ln()).max(1.0)
            } else {
                0.0
            };
            account.top += commits * RECORD + path;
            let has_base = account.base > 0.0;
            let plan = policy::plan(has_base.then_some(account.base as u64), account.forget, true, now, rules);
            let is_new = match plan {
                Plan::Whole(limit) | Plan::Top(limit) => account.top > limit as f64,
                Plan::Base => true,
            };
            let mut written = (account.top + 4096.0, 0.0);
            if is_new {
                account.base = account.records * RECORD;
                written = (4096.0, account.base);
                if account.removed != 0 {
                    sums.stayed = sums.stayed.max(now - account.removed);
                }
                (account.top, account.is_stale, account.removed) = (0.0, false, 0);
            }
            account.forget = policy::forget_ms(account.forget, account.is_stale, due.from, &segments, now, rules);
            account.from = u64::MAX;
            if counts {
                sums.tops += written.0;
                sums.bases += written.1;
                sums.files += 1 + is_new as usize;
            }
        }
        while segments.len() > 1 && segments[1].0 <= horizon {
            segments.remove(0);
        }
        sums.log = sums.log.max(segments.len());
        sums.tail = sums.tail.max(tail);
    }
    sums
}

/// `expected`: the KB for each commit that DESIGN.md's table has.
fn compare(commits: usize, expected: f64, rules: &Rules) {
    let sums = simulate(commits, 70, rules);
    let (each, days) = ((sums.tops + sums.bases) / sums.commits as f64 / 1e3, 40.0);
    println!(
        "{commits} commits a day: {:.2} GB a day in tops, {:.2} in bases, {:.0} files a day, {each:.1} KB a commit (DESIGN.md: {expected}); \
         at most {} segments, {} MB of tail, a removed record {:.2} days in a base",
        sums.tops / days / 1e9,
        sums.bases / days / 1e9,
        sums.files as f64 / days,
        sums.log,
        sums.tail >> 20,
        sums.stayed as f64 / DAY as f64,
    );
    assert!(each < expected * 1.1 && each > expected * 0.9);
    assert!(sums.tail <= rules.tail_bytes.saturating_add(1 << 20));
    assert!(sums.stayed <= rules.forget_after_ms + HOUR);
}

// The table in DESIGN.md, "Why two files, and not one", but with the policy as it is, and with segments.

#[test]
fn rewritten_on_a_quiet_server() {
    compare(79_000, 25.0, &rules());
}

#[test]
fn rewritten_on_a_busy_one() {
    compare(300_000, 10.0, &rules());
}

#[test]
#[ignore = "takes a minute"]
fn rewritten_with_a_million_commits() {
    // The table doesn't know about the memory's limit. It comes first at this load, and costs half as much again.
    compare(1_000_000, 6.2 * 1.5, &rules());
}

#[test]
#[ignore = "takes a minute"]
fn rewritten_with_a_million_commits_and_enough_memory() {
    compare(1_000_000, 6.2, &Rules { tail_bytes: usize::MAX, ..rules() });
}
