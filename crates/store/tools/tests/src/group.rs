//! `group` against specs/Log.antt, transcribed line by line, and the theorems of specs/Crash.antt as properties.

use crate::checkpoint::synced;
use crate::sim::{Random, SECTOR, Sim};
use store::disk::{Disk, DiskFile};
use store::group::{self, PAGE, Recovery};
use store::segment::Header;
use store::sum::{Secret, checksum};
use store::walk::Walk;

/// specs/Log.antt. The sum is that of specs/Sum.antt, which `sum.rs` compares with the code's.
mod spec {
    use super::*;

    pub type Group = Vec<Vec<u8>>;

    pub fn little(width: usize, number: u64) -> Vec<u8> {
        number.to_le_bytes()[..width].to_vec()
    }

    fn value(bytes: &[u8]) -> u64 {
        bytes.iter().rev().fold(0, |value, byte| value << 8 | *byte as u64)
    }

    fn take(n: usize, bytes: &[u8]) -> &[u8] {
        &bytes[..n.min(bytes.len())]
    }

    fn drop(n: usize, bytes: &[u8]) -> &[u8] {
        &bytes[n.min(bytes.len())..]
    }

    pub fn join(group: &Group) -> Vec<u8> {
        group.iter().flat_map(|batch| [little(4, batch.len() as u64), batch.clone()].concat()).collect()
    }

    fn split(count: u64, mut bytes: &[u8]) -> Group {
        let mut group = Vec::new();
        for _ in 0..count {
            let size = value(take(4, bytes)) as usize;
            group.push(take(size, drop(4, bytes)).to_vec());
            bytes = drop(4 + size, bytes);
        }
        group
    }

    pub fn before_sum(position: u64, group: &Group) -> Vec<u8> {
        [little(4, 0x3147_4244), little(4, group.len() as u64), little(8, position), little(8, join(group).len() as u64)].concat()
    }

    pub fn after_sum(group: &Group) -> Vec<u8> {
        let mut out = join(group);
        let size = 32 + out.len();
        out.resize(size.div_ceil(4096) * 4096 - 32, 0);
        out
    }

    pub fn encode(secret: &Secret, position: u64, group: &Group) -> Vec<u8> {
        let (before, after) = (before_sum(position, group), after_sum(group));
        let sum = checksum(secret, &[before.clone(), after.clone()].concat());
        [before, little(8, sum), after].concat()
    }

    pub fn log(secret: &Secret, position: u64, groups: &[Group]) -> Vec<u8> {
        let mut out = Vec::new();
        for group in groups {
            let encoded = encode(secret, position + out.len() as u64, group);
            out.extend(encoded);
        }
        out
    }

    /// The group, and how many bytes its encoding has.
    pub fn read(secret: &Secret, position: u64, bytes: &[u8]) -> Option<(Group, usize)> {
        let count = value(take(4, drop(4, bytes)));
        // Not in the spec: each batch takes 4 bytes at least, so the encoding of more than this is longer than the bytes.
        if count as usize > bytes.len() / 4 {
            return None;
        }
        let group = split(count, drop(32, bytes));
        // Nor this. Only the time that it takes is different.
        if !bytes.starts_with(&before_sum(position, &group)) {
            return None;
        }
        let encoded = encode(secret, position, &group);
        bytes.starts_with(&encoded).then_some((group, encoded.len()))
    }

    #[derive(Clone, PartialEq, Debug)]
    pub enum Recovery {
        Fine(Vec<Group>, u64),
        Damaged(u64),
    }

    pub fn recover(secret: &Secret, floor: u64, position: u64, bytes: &[u8]) -> Recovery {
        let (mut groups, mut end, mut rest) = (Vec::new(), position, bytes);
        while let Some((group, size)) = read(secret, end, rest) {
            groups.push(group);
            end += size as u64;
            rest = drop(size, rest);
        }
        let mut at = end + PAGE as u64;
        let mut behind = drop(PAGE, rest);
        let mut any = false;
        while !behind.is_empty() && !any {
            any = read(secret, at, behind).is_some();
            at += PAGE as u64;
            behind = drop(PAGE, behind);
        }
        if end < floor || any { Recovery::Damaged(end) } else { Recovery::Fine(groups, end) }
    }

    pub fn recover_all(secret: &Secret, floor: u64, position: u64, bytes: &[u8], others: &[(u64, Vec<u8>)]) -> Recovery {
        let Some(((next, more), rest)) = others.split_first() else { return recover(secret, floor, position, bytes) };
        match recover(secret, *next, position, bytes) {
            Recovery::Fine(_, end) if end != *next => Recovery::Damaged(end),
            Recovery::Fine(groups, _) => match recover_all(secret, floor, *next, more, rest) {
                Recovery::Fine(later, end) => Recovery::Fine([groups, later].concat(), end),
                damaged => damaged,
            },
            damaged => damaged,
        }
    }
}

use spec::Group;

fn own(recovery: Recovery) -> spec::Recovery {
    match recovery {
        Recovery::Fine { groups, end } => {
            spec::Recovery::Fine(groups.iter().map(|group| group.iter().map(|batch| batch.to_vec()).collect()).collect(), end)
        }
        Recovery::Damaged { at } => spec::Recovery::Damaged(at),
    }
}

fn recover(secret: &Secret, floor: u64, position: u64, bytes: &[u8]) -> spec::Recovery {
    own(group::recover(secret, synced(floor), position, bytes))
}

/// As a start does it: with a walk over the files, one at a time.
fn recover_all(secret: &Secret, floor: u64, position: u64, bytes: &[u8], others: &[(u64, Vec<u8>)]) -> spec::Recovery {
    let own = |groups: Vec<Vec<&[u8]>>| -> Vec<Group> { groups.iter().map(|group| group.iter().map(|batch| batch.to_vec()).collect()).collect() };
    let header = |first| Header::new(*secret, first, 0, START, 0).unwrap();
    let (first, nexts) = (header(position), others.iter().map(|other| header(other.0)).collect::<Vec<_>>());
    assert!(Walk::new(position - 1, &first).is_none());
    let mut walk = Walk::new(position, &first).unwrap();
    let (mut all, mut now) = (Vec::new(), bytes);
    for (next, (_, more)) in nexts.iter().zip(others) {
        match walk.finished(next, now) {
            Ok(groups) => all.extend(own(groups)),
            Err(at) => return spec::Recovery::Damaged(at),
        }
        now = more;
    }
    match walk.last(synced(floor), now) {
        Ok((groups, ended)) => {
            let last = own(groups);
            assert!(ended.groups() == spec::log(secret, ended.file().first, &last) && ended.end() == ended.file().first + ended.groups().len() as u64);
            spec::Recovery::Fine([all, last].concat(), ended.end())
        }
        Err(at) => spec::Recovery::Damaged(at),
    }
}

const START: u64 = 1 << 32;

/// A group of about this many bytes. Some batches are empty, some look like groups, and some fill a page to its end.
fn any_group(random: &mut Random, position: u64, size: usize) -> Group {
    let mut group = Group::new();
    for _ in 0..random.below(4) {
        let length = random.below(size + 1);
        group.push(random.bytes(length));
    }
    match random.below(8) {
        0 => group.push(Vec::new()),
        1 => group.push(vec![0; random.below(size + 1)]),
        2 => {
            // The last batch ends with the page, or with a few bytes left, or a few bytes too many.
            let used = 32 + spec::join(&group).len() + 4;
            let last = (used.next_multiple_of(PAGE) + random.below(7)).saturating_sub(used + 3);
            group.push(random.bytes(last));
        }
        3 => {
            // A record that a user made: a group at a page's start, with the right position, and with a sum that can't be right.
            let used = 32 + spec::join(&group).len() + 4;
            let mut batch = vec![1; used.next_multiple_of(PAGE) - used];
            let mut forged = spec::encode(&Secret::new(1), position + PAGE as u64 * used.div_ceil(PAGE) as u64, &vec![vec![7; 5]]);
            forged.extend(spec::encode(&Secret::new(2), position + PAGE as u64 * (used.div_ceil(PAGE) + 1) as u64, &vec![]));
            batch.extend(forged);
            group.push(batch);
        }
        _ => {}
    }
    group
}

fn any_log(random: &mut Random, position: u64, groups: usize, size: usize) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    let mut at = position;
    for _ in 0..groups {
        let group = any_group(random, at, size);
        at += spec::after_sum(&group).len() as u64 + 32;
        out.push(group);
    }
    out
}

#[test]
fn encodes_what_the_spec_says() {
    let mut random = Random::new(1);
    for round in 0..3000 {
        let secret = Secret::new(random.next());
        let position = START + PAGE as u64 * random.below(1 << 30) as u64;
        let group = any_group(&mut random, position, [10, 100, 5000, 20_000][round % 4]);
        let batches: Vec<&[u8]> = group.iter().map(Vec::as_slice).collect();
        let bytes = group::encode(&secret, position, &batches);
        assert_eq!(bytes, spec::encode(&secret, position, &group));
        assert_eq!(bytes.len(), group::size_of(spec::join(&group).len()));
        let (read, size) = group::read(&secret, position, &bytes).expect("a whole group");
        assert!(read == batches && size == bytes.len());
        // Under another secret, or at another place, it isn't one.
        assert!(group::read(&Secret::new(random.next()), position, &bytes).is_none());
        assert!(group::read(&secret, position + PAGE as u64, &bytes).is_none());
        assert!(group::read(&secret, position, &bytes[..bytes.len() - 1]).is_none());
    }
}

/// `Recovers`, `FindsDamage` and `Honest` for one disk, and that the code says what the spec says. `synced` are on the disk, and `disk` is anything
/// behind them. Gives whether the group that was being written is there.
fn check(secret: &Secret, position: u64, synced: &[Group], writing: Option<&Group>, disk: &[u8], floor: u64, with_spec: bool) -> bool {
    let before = spec::log(secret, position, synced);
    assert!(disk.starts_with(&before));
    let end = position + before.len() as u64;
    let tail = &disk[before.len()..];
    let found = recover(secret, floor, position, disk);
    if with_spec {
        assert_eq!(found, spec::recover(secret, floor, position, disk));
    }
    if let spec::Recovery::Fine(groups, end) = &found {
        let whole = spec::log(secret, position, groups);
        assert!(disk.starts_with(&whole) && *end == position + whole.len() as u64 && floor <= *end, "not honest");
    }
    let written = writing.map(|group| spec::encode(secret, end, group));
    let is_there = written.as_ref().is_some_and(|written| tail.starts_with(written));
    // The hypothesis of the theorem, that only the group which was being written passes for one, holds as nobody forged a sum. So with a floor that is
    // true, this is what there has to be.
    if floor <= end {
        let mut expected = synced.to_vec();
        expected.extend(writing.filter(|_| is_there).cloned());
        let end = end + if is_there { written.unwrap().len() as u64 } else { 0 };
        assert_eq!(found, spec::Recovery::Fine(expected, end));
    } else if !is_there {
        assert_eq!(found, spec::Recovery::Damaged(end));
    }
    is_there
}

/// Logs of a few pages, cut at every length.
#[test]
fn every_length() {
    let mut random = Random::new(2);
    for round in 0..4 {
        let secret = Secret::new(random.next());
        let groups = any_log(&mut random, START, 3, 3000);
        let log = spec::log(&secret, START, &groups);
        let ends: Vec<usize> = (0..=groups.len()).map(|n| spec::log(&secret, START, &groups[..n]).len()).collect();
        for length in 0..=log.len() {
            let there = ends.iter().rposition(|end| *end <= length).unwrap();
            let end = START + ends[there] as u64;
            let floor = [START, end][length % 2];
            let writing = groups.get(there);
            assert!(!check(&secret, START, &groups[..there], writing, &log[..length], floor, length % 16 == round));
            // It is known to have been longer.
            assert_eq!(recover(&secret, end + 1, START, &log[..length]), spec::Recovery::Damaged(end));
        }
    }
}

/// Every byte of small logs, changed to other values. In the last group that looks like a torn one, and before it's damage.
#[test]
fn every_byte() {
    let mut random = Random::new(3);
    for round in 0..3 {
        let secret = Secret::new(random.next());
        let mut groups = any_log(&mut random, START, 2, 1500);
        groups.push(vec![b"the last".to_vec(), Vec::new()]);
        let mut log = spec::log(&secret, START, &groups);
        let ends: Vec<usize> = (0..=groups.len()).map(|n| spec::log(&secret, START, &groups[..n]).len()).collect();
        log.extend([0; PAGE]);
        let whole = log.len() - PAGE;
        for at in 0..log.len() {
            let old = log[at];
            let which = ends.iter().rposition(|end| *end <= at).unwrap();
            for change in [1, 0x80, old, random.next() as u8] {
                if change == 0 {
                    continue;
                }
                log[at] = old ^ change;
                let end = START + ends[which] as u64;
                let found = recover(&secret, START, START, &log);
                let expected = match which {
                    0 | 1 => spec::Recovery::Damaged(end),
                    // Without a floor the loss of the last one can't be seen, as DESIGN.md says. Behind it nothing counts.
                    _ => spec::Recovery::Fine(groups[..which].to_vec(), end),
                };
                assert_eq!(found, expected, "byte {at}, xor {change}");
                if change == 1 {
                    let known = recover(&secret, START + whole as u64, START, &log);
                    assert_eq!(known, if which < 3 { spec::Recovery::Damaged(end) } else { expected });
                    if at % 64 == round {
                        assert_eq!(spec::recover(&secret, START, START, &log), found);
                    }
                }
            }
            log[at] = old;
        }
    }
}

/// Bytes with the right sum that still aren't what `encode` gives. Nobody can make them without the secret, but the proof says that they are refused.
#[test]
fn right_sums_of_wrong_groups() {
    let mut random = Random::new(4);
    let mut refused = 0;
    for _ in 0..20_000 {
        let secret = Secret::new(random.next());
        let mut group = any_group(&mut random, START, 300);
        if group.is_empty() {
            group.push(vec![1, 2, 3]);
        }
        let used = 32 + spec::join(&group).len();
        let mut bytes = spec::encode(&secret, START, &group);
        let small = *random.pick(&[1u64, 2, 3, 4, 8, 1 << 8, 1 << 31]);
        let field = |bytes: &[u8], at: usize, width: usize| bytes[at..at + width].iter().rev().fold(0, |sum, byte| sum << 8 | *byte as u64);
        let width_and_place = *random.pick(&[(4, 0), (4, 4), (8, 8), (8, 16), (4, 32), (1, used)]);
        match width_and_place {
            // Behind the batches, where only zeros may be.
            (1, used) if used < bytes.len() => {
                let at = used + random.below(bytes.len() - used);
                bytes[at] = 1 + random.below(255) as u8;
            }
            (1, _) => continue,
            // Magic number, count, position, length, and the first batch's length: a little more or less.
            (width, at) => {
                let value = field(&bytes, at, width);
                let value = if random.one_in(2) { value.wrapping_add(small) } else { value.wrapping_sub(small) };
                bytes[at..at + width].copy_from_slice(&value.to_le_bytes()[..width]);
            }
        }
        let sum = checksum(&secret, &[&bytes[..24], &bytes[32..]].concat());
        bytes[24..32].copy_from_slice(&sum.to_le_bytes());
        bytes.extend(vec![0; random.below(3) * PAGE]);
        let found = group::read(&secret, START, &bytes).map(|(batches, size)| (batches.iter().map(|it| it.to_vec()).collect(), size));
        assert_eq!(found, spec::read(&secret, START, &bytes));
        // Moving bytes from one batch to the next can give another good group. The spec says which.
        refused += found.is_none() as usize;
    }
    assert!(refused > 15_000, "{refused}");
}

/// Some groups are synced, one is being written, and the power goes. Or something that was synced is changed.
#[test]
fn torn_groups_and_damage() {
    let (mut whole, mut torn) = (0, 0);
    for seed in crate::seeds(0, 3000) {
        let mut random = Random::new(seed);
        let secret = Secret::new(random.next());
        let count = random.below(4);
        let size = *random.pick(&[20, 3000, 12_000]);
        let mut synced = any_log(&mut random, START, count + 1, size);
        let writing = synced.pop().unwrap();
        let before = spec::log(&secret, START, &synced);
        let end = START + before.len() as u64;

        // A segment full of zeros, or a file that grows with each write.
        let sim = Sim::new(seed);
        let file = sim.create("f").unwrap();
        if random.one_in(2) {
            file.write(0, &vec![0; before.len() + 6 * PAGE]).unwrap();
        }
        file.write(0, &before).unwrap();
        file.sync().unwrap();
        sim.sync_folder("").unwrap();
        file.write(before.len() as u64, &spec::encode(&secret, end, &writing)).unwrap();
        for round in 0..4 {
            let disk = sim.crash(seed * 100 + round).bytes("f");
            let floor = *random.pick(&[START, end, START + before.len() as u64 / 2, end + 1, end + 40 * PAGE as u64]);
            let is_there = check(&secret, START, &synced, Some(&writing), &disk, floor, true);
            *if is_there { &mut whole } else { &mut torn } += 1;
        }

        // Any bytes behind the synced ones.
        let mut disk = before.clone();
        let length = random.below(3 * PAGE);
        disk.extend(random.bytes(length));
        check(&secret, START, &synced, None, &disk, START, true);

        // Something synced was changed, and a later group is whole.
        if synced.len() >= 2 {
            let mut disk = before.clone();
            let last = before.len() - spec::encode(&secret, 0, &synced[synced.len() - 1]).len();
            let at = random.below(last / SECTOR) * SECTOR;
            let length = SECTOR.min(last - at);
            let change = random.bytes(length);
            disk[at..at + length].copy_from_slice(&change);
            let found = recover(&secret, START, START, &disk);
            let n = (1..=synced.len()).rev().map(|n| spec::log(&secret, START, &synced[..n - 1]).len()).find(|end| *end <= at).unwrap();
            assert_eq!(found, spec::Recovery::Damaged(START + n as u64), "seed {seed}");
        }
    }
    println!("{whole} times the group was whole, and {torn} times not");
    crate::enough!(whole > 3000 && torn > 3000, "{whole} {torn}");
}

/// A log in several files: each but the last has to end where the next one begins.
#[test]
fn several_files() {
    let (mut tried, mut fine, mut damaged) = (0, 0, 0);
    for seed in crate::seeds(0, 4000) {
        tried += 1;
        let mut random = Random::new(seed);
        let secret = Secret::new(random.next());
        let mut files: Vec<(u64, Vec<Group>, Vec<u8>)> = Vec::new();
        let mut at = START;
        for _ in 0..1 + random.below(4) {
            let count = random.below(4);
            let groups = any_log(&mut random, at, count, 2000);
            let mut bytes = spec::log(&secret, at, &groups);
            let next = at + bytes.len() as u64;
            bytes.resize(bytes.len() + random.below(3) * PAGE, 0);
            files.push((at, groups, bytes));
            at = next;
        }
        let whole = spec::Recovery::Fine(files.iter().flat_map(|file| file.1.clone()).collect(), at);
        let recover = |files: &[(u64, Vec<Group>, Vec<u8>)], floor| {
            let others: Vec<(u64, Vec<u8>)> = files[1..].iter().map(|file| (file.0, file.2.clone())).collect();
            let found = recover_all(&secret, floor, files[0].0, &files[0].2, &others);
            assert_eq!(found, spec::recover_all(&secret, floor, files[0].0, &files[0].2, &others), "seed {seed}");
            found
        };
        assert_eq!(recover(&files, *random.pick(&[START, at])), whole);
        assert!(matches!(recover(&files, at + 1), spec::Recovery::Damaged(_)));
        fine += 1;
        if files.len() == 1 {
            continue;
        }
        let which = random.below(files.len() - 1);
        match random.below(4) {
            // The last group of a file that isn't the last one is torn, or lost.
            0 | 1 if !files[which].1.is_empty() => {
                let start = files[which].0;
                let last = spec::log(&secret, start, &files[which].1[..files[which].1.len() - 1]).len();
                let end = (files[which + 1].0 - start) as usize;
                if random.one_in(2) {
                    files[which].2[last..end].fill(0);
                } else {
                    files[which].2[last + random.below(end - last)] ^= 1;
                }
                assert_eq!(recover(&files, START), spec::Recovery::Damaged(start + last as u64));
            }
            // A file is missing. If it was empty, nothing is.
            2 if which > 0 && !files[which].1.is_empty() => {
                files.remove(which);
                assert!(matches!(recover(&files, START), spec::Recovery::Damaged(_)));
            }
            // A group behind the place where the next file begins.
            3 => {
                let end = (files[which + 1].0 - files[which].0) as usize;
                files[which].2.truncate(end);
                let more = spec::encode(&secret, files[which + 1].0, &vec![b"more".to_vec()]);
                let length = more.len() as u64;
                files[which].2.extend(more);
                assert_eq!(recover(&files, START), spec::Recovery::Damaged(files[which + 1].0 + length));
            }
            _ => continue,
        }
        damaged += 1;
    }
    assert_eq!(fine, tried);
    crate::enough!(damaged > 1000, "{damaged}");
}

/// Positions in the middle of the numbers that there are, and files longer than a small one.
#[test]
fn a_large_group() {
    let mut random = Random::new(5);
    let secret = Secret::new(random.next());
    let position = (1 << 53) - (1 << 26);
    let group: Group = vec![random.bytes(3 << 20), random.bytes(1)];
    let mut bytes = spec::log(&secret, position, &[group.clone(), vec![vec![1]]]);
    let end = position + bytes.len() as u64;
    bytes.extend(vec![0; 1 << 20]);
    assert_eq!(recover(&secret, end, position, &bytes), spec::Recovery::Fine(vec![group, vec![vec![1]]], end));
    // One page of it never arrived.
    bytes[300 * PAGE..301 * PAGE].fill(0);
    assert_eq!(recover(&secret, position, position, &bytes), spec::Recovery::Damaged(position));
}
