//! Checkpoints as bytes and back, and in a folder.

use crate::keeper::Memory;
use cbor::{Cid, Codec};
use std::io;
use store::Head;
use store::checkpoint::{self, HEAD, Image, Outline, Writer};
use store::events::Unsynced;
use store::checkpoints::{self, Kept};
use store::events::Note;
use store::fields::Fields;
use store::names;
use store::pen::Synced;
use store::sum::{Secret, checksum};
use store::tail::{Copy, Entry};
use syntax::Tid;

const SECRET: u64 = 0x1234_5678_9abc_def0;

/// What a text says that was written after a sync.
pub fn synced(position: u64) -> Synced {
    Synced::read(&mut Fields::new(&position.to_le_bytes())).unwrap()
}

/// The bytes, taken in pieces of any size, and the largest of them.
pub fn write(outline: &Outline, images: &[Image], time_ms: u64, least: usize) -> (Vec<u8>, usize) {
    let mut writer = Writer::new(&Secret::new(SECRET), outline.from, time_ms);
    let (mut bytes, mut most) = (vec![], 0);
    let mut take = |writer: &mut Writer| {
        most = most.max(writer.len());
        if writer.len() >= least {
            let taken = writer.take();
            assert_eq!(taken.len() % 4, 0);
            bytes.extend(taken);
        }
    };
    for image in images {
        let mut step = 0;
        while writer.image(image, step) {
            take(&mut writer);
            step += 1;
        }
        take(&mut writer);
    }
    let mut step = 0;
    while writer.outline(outline, step) {
        take(&mut writer);
        step += 1;
    }
    take(&mut writer);
    bytes.extend(writer.finish());
    (bytes, most)
}

fn read(bytes: &[u8]) -> Option<(Outline, Vec<Image>)> {
    checkpoint::read(&Secret::new(SECRET), bytes)
}

pub fn image(random: &mut impl FnMut() -> u64, account: u32, entries: usize) -> Image {
    let head = (random() % 3 > 0).then(|| Head {
        commit: Cid::of(Codec::DagCbor, &random().to_le_bytes()),
        rev: Tid::from_u64(random() >> 1),
        data: Cid::of(Codec::DagCbor, &random().to_le_bytes()),
    });
    let mut some = |most: usize| random() as usize % (most + 1);
    let (key_count, copy_count) = (some(entries), some(entries));
    let did = "did:plc:é".chars().chain((0..some(9)).map(|_| 'x')).collect();
    let keys = (0..key_count).map(|_| {
        let key: Vec<u8> = (0..random() % 40).map(|_| random() as u8).collect();
        (key, random(), Entry { at: random(), length: random() as u32, rev: random(), sum: random() })
    });
    let keys = keys.collect();
    let copies = (0..copy_count).map(|_| {
        let copy = Copy { at: random(), key_at: random(), key_length: random() as u16, length: random() as u32, rev: random(), sum: random() };
        (random(), copy)
    });
    let copies = copies.collect();
    Image { account, seen: random(), did, head, top: random(), base: random(), forget: random(), from: random(), keys, copies }
}

pub fn outline(random: &mut impl FnMut() -> u64, entries: u64) -> Outline {
    let notes = (0..random() % (entries + 1)).map(|_| Note {
        position: random(),
        time_ms: random(),
        account: random() as u32,
        length: random() as u32,
    });
    let notes = notes.collect();
    let deletions = (0..random() % (entries + 1)).map(|_| (random() as u32, random())).collect();
    let last_event = (random() % 2 == 0).then(&mut *random);
    Outline { from: random(), end: synced(random()), next_account: random() as u32, last_event, forgotten: random(), notes, deletions }
}

#[test]
fn round_trips() {
    let mut random = crate::random(3);
    for run in 0..400 {
        let entries = [0, 3, 30, 600, 3000][run % 5];
        let accounts = random() % 5;
        let images: Vec<_> = (0..accounts as u32).map(|account| image(&mut random, account, entries)).collect();
        let outline = outline(&mut random, entries as u64);
        let time_ms = random();
        let (bytes, _) = write(&outline, &images, time_ms, 0);
        let (again, _) = write(&outline, &images, time_ms, random() as usize % 5000);
        assert!(bytes == again, "it doesn't matter how the bytes are taken");
        assert_eq!(checkpoint::read_head(&Secret::new(SECRET), &bytes[..HEAD]), Some((outline.from, time_ms)));
        assert!(read(&bytes) == Some((outline, images)));
        assert!(checkpoint::read(&Secret::new(SECRET + 1), &bytes).is_none());
    }
}

/// The most that waits to be taken, with keys of 1,025 bytes.
#[test]
fn it_is_written_in_small_pieces() {
    let entry = Entry { at: 1, length: 2, rev: 3, sum: 9 };
    let copy = Copy { at: 4, key_at: 5, key_length: 6, length: 7, rev: 8, sum: 9 };
    let mut random = crate::random(4);
    let mut large = image(&mut random, 1, 0);
    large.keys = (0..20_000).map(|i| (vec![1; 1025], i, entry)).collect();
    large.copies = (0..100_000).map(|i| (i, copy)).collect();
    let mut outline = outline(&mut random, 0);
    outline.notes = vec![Note { position: 1, time_ms: 2, account: 3, length: 4 }; 100_000];
    let (bytes, most) = write(&outline, &[large.clone()], 0, 64 << 10);
    assert!(bytes.len() > 26 << 20 && most < 700 << 10, "{} bytes, at most {most} at once", bytes.len());
    assert!(read(&bytes) == Some((outline, vec![large])));
}

#[test]
fn damage() {
    let mut random = crate::random(5);
    let (mut cuts, mut changes) = (0, 0);
    for entries in [0, 2, 12] {
        let images: Vec<_> = (0..3).map(|account| image(&mut random, account, entries)).collect();
        let outline = outline(&mut random, entries as u64);
        let (bytes, _) = write(&outline, &images, 6, 0);
        assert!(read(&bytes).is_some());
        for length in 0..bytes.len() {
            assert!(read(&bytes[..length]).is_none(), "cut to {length}");
            assert!(read(&bytes[bytes.len() - length..]).is_none());
            cuts += 1;
        }
        for at in 0..bytes.len() {
            for change in [1, 0x80, random() as u8 | 1] {
                let mut other = bytes.clone();
                other[at] ^= change;
                assert!(read(&other).is_none(), "byte {at}");
                changes += 1;
            }
        }
        // More behind it, two words exchanged, zeros for a page.
        assert!(read(&[&bytes[..], &[0; 4]].concat()).is_none());
        assert!(read(&[&bytes[..], &bytes[..]].concat()).is_none());
        for at in (4..bytes.len()).step_by(4) {
            let mut other = bytes.clone();
            other.copy_within(at - 4..at, at);
            other[at - 4..at].copy_from_slice(&bytes[at..at + 4]);
            assert!(other == bytes || read(&other).is_none());
        }
    }
    println!("{cuts} lengths, {changes} changed bytes: all refused");
}

/// Puts the right sums to a text, whatever it says.
fn seal(mut text: Vec<u8>) -> Vec<u8> {
    let secret = Secret::new(SECRET);
    let sum = checksum(&secret, &text[..24]);
    text[24..32].copy_from_slice(&sum.to_le_bytes());
    let sum = checksum(&secret, &text);
    text.extend(sum.to_le_bytes());
    text
}

/// Notices a `read` that takes more behind the outline than the up to 3 zeros which `finish` puts there, or other bytes than zeros. `damage` can't, as the sum is wrong there.
#[test]
fn only_a_few_zeros_fill_up() {
    let mut random = crate::random(12);
    let mut lengths = [0; 4];
    for _ in 0..60 {
        let images: Vec<_> = (0..random() % 3).map(|account| image(&mut random, account as u32, 3)).collect();
        let outline = outline(&mut random, 3);
        let mut writer = Writer::new(&Secret::new(SECRET), outline.from, 6);
        for image in &images {
            assert!(!writer.image(image, 0));
        }
        assert!(!writer.outline(&outline, 0));
        let (bytes, _) = write(&outline, &images, 6, 0);
        let text = &bytes[..bytes.len() - 8];
        let zeros = text.len() - writer.len();
        lengths[zeros] += 1;
        assert!(seal(text.to_vec()) == bytes);
        for at in writer.len()..text.len() {
            for byte in [1, 0x80] {
                let mut other = text.to_vec();
                other[at] = byte;
                assert!(read(&seal(other)).is_none(), "byte {at} of {}", text.len());
            }
        }
        for more in [4, 8, 400] {
            assert!(read(&seal([text, &vec![0; more]].concat())).is_none(), "{zeros} zeros and {more} more");
        }
    }
    assert!(lengths.iter().all(|count| *count > 0), "{lengths:?}");
}

/// Parts of 512 entries that end just at the last one, or one before it. Notices a writer that leaves the last entry out, which otherwise only a random size may tell.
#[test]
fn the_last_part_has_one_entry_or_all() {
    let mut random = crate::random(14);
    for count in [511, 512, 513, 1024, 1025] {
        let mut image = image(&mut random, 1, 0);
        let mut outline = outline(&mut random, 0);
        for keys in [0, 1, count - 1, count] {
            image.keys = (0..keys).map(|i| (vec![7; i % 5], i as u64, Entry { at: 1, length: 2, rev: 3, sum: 4 })).collect();
            image.copies = (keys..count).map(|i| (i as u64, Copy { at: 1, key_at: 2, key_length: 3, length: 4, rev: 5, sum: 6 })).collect();
            outline.notes = (0..keys).map(|i| Note { position: i as u64, time_ms: 1, account: 2, length: 3 }).collect();
            outline.deletions = (keys..count).map(|i| (i as u32, 1)).collect();
            let (bytes, _) = write(&outline, std::slice::from_ref(&image), 6, 0);
            assert!(read(&bytes) == Some((outline.clone(), vec![image.clone()])), "{keys} of {count}");
        }
    }
}

/// Notices a `len` that isn't exact. `it_is_written_in_small_pieces` only asks for its size.
#[test]
fn what_waits_is_counted_by_the_byte() {
    let mut random = crate::random(13);
    let mut image = image(&mut random, 1, 0);
    image.did = String::new();
    let after = |image: &Image| {
        let mut writer = Writer::new(&Secret::new(SECRET), 1, 2);
        assert_eq!(writer.len(), HEAD);
        writer.image(image, 0);
        writer
    };
    let least = after(&image).len();
    for more in 0..9 {
        image.did = "x".repeat(more);
        let mut writer = after(&image);
        assert_eq!(writer.len(), least + more);
        let taken = writer.take();
        assert_eq!((writer.len(), taken.len()), ((least + more) % 4, (least + more) / 4 * 4));
    }
}

/// What a correct sum stands on, but nobody wrote. It only mustn't stop the store, or ask for more memory than the file has reason to.
#[test]
fn any_text() {
    let mut random = crate::random(6);
    let (mut taken, mut refused) = (0, 0);
    for _ in 0..300 {
        let images: Vec<_> = (0..random() % 3).map(|account| image(&mut random, account as u32, 5)).collect();
        let outline = outline(&mut random, 5);
        let (bytes, _) = write(&outline, &images, 6, 0);
        let text = &bytes[..bytes.len() - 8];
        for _ in 0..200 {
            let mut text = text.to_vec();
            for _ in 0..random() % 3 + 1 {
                let at = random() as usize % text.len();
                text[at] = [0xff, 0, 1, random() as u8][random() as usize % 4];
            }
            if random() % 4 == 0 {
                text.truncate((random() as usize % (text.len() / 4 - 8) + 8) * 4);
            }
            if read(&seal(text)).is_some() { taken += 1 } else { refused += 1 }
        }
    }
    for length in 8..400 {
        assert!(read(&seal((0..length * 4).map(|_| random() as u8).collect())).is_none());
    }
    println!("{taken} other checkpoints, {refused} refused");
    assert!(taken > 1000 && refused > 1000);
}

#[test]
fn names_and_back() {
    assert_eq!(names::segment(1 << 32), "log/0000000100000000.log");
    assert_eq!(names::checkpoint(0x1a2b4e000), "index/00000001a2b4e000.index");
    assert_eq!(names::base(42, 0x1a2b4d1c8), "accounts/2a/0000002a-00000001a2b4d1c8.base");
    assert_eq!(names::top(0x12342a, 0x1a2f00c10), "accounts/2a/0012342a-00000001a2f00c10.top");
    let mut random = crate::random(7);
    let last = |path: &str| path.rsplit('/').next().unwrap().to_string();
    for _ in 0..1000 {
        let (account, position) = (random() as u32, random());
        assert_eq!(names::parse_segment(&last(&names::segment(position))), Some(position));
        assert_eq!(names::parse_checkpoint(&last(&names::checkpoint(position))), Some((position, true)));
        assert_eq!(names::parse_checkpoint(&last(&names::new_checkpoint(position))), Some((position, false)));
        let (top, base) = (names::top(account, position), names::base(account, position));
        assert!(top.starts_with(&names::folder(account)) && base.starts_with(&names::folder_at(account)));
        assert_eq!(names::parse_file(&last(&top)), Some((account, position, false)));
        assert_eq!(names::parse_file(&last(&base)), Some((account, position, true)));
    }
    let long = "0000002a".repeat(3);
    for name in [
        "", ".top", "-.top", "0000002a.top", "0000002a-00000001a2f00c1.top", "0000002a-00000001A2f00c10.top", "002a-00000001a2f00c10.top",
        "0000002a-00000001a2f00c10.tip", "0000002a-00000001a2f00c10", "0000002a-00000001a2f00c10.top.base", "é-00000001a2f00c10.top",
        &format!("{long}-00000001a2f00c10.top"), "+000002a-00000001a2f00c10.top",
    ] {
        assert_eq!(names::parse_file(name), None, "{name}");
    }
    for name in ["", "next", "mark", "1.log", ".log", "0000000100000000", "00000001000000000000.log", "0000000100000000.LOG", "00000001-0000000.log"] {
        assert_eq!(names::parse_segment(name), None, "{name}");
    }
}

// ---- In a folder

/// Writes one, and gives what was asked of the log.
fn write_to(disk: &Memory, outline: &Outline, images: &[Image], before: &[Kept]) -> (io::Result<Vec<Kept>>, Vec<u64>) {
    let mut asked = vec![];
    disk.done();
    let next = |last: Option<u32>| images.iter().find(|image| last.is_none_or(|last| image.account > last)).cloned();
    let durable = |end| {
        assert!(!disk.done().iter().any(|done| done.starts_with("sync index/")), "the log is asked before the file is done");
        asked.push(end);
        Ok(synced(end))
    };
    // What the outline itself says of its place and its end isn't what counts.
    let other = Unsynced { outline: Outline { from: 7, end: synced(9), ..outline.clone() }, end: outline.end.position() };
    (checkpoints::write(disk, SECRET, outline.from, outline.from / 2, next, || other, durable, before), asked)
}

fn some(random: &mut impl FnMut() -> u64, from: u64) -> (Outline, Vec<Image>) {
    let images = (0..random() % 4).map(|account| image(random, account as u32 * 2, 20)).collect();
    (Outline { from, end: synced(from + 5), ..outline(random, 20) }, images)
}

#[test]
fn two_are_kept() {
    let mut random = crate::random(8);
    let disk = Memory::default();
    assert!(checkpoints::load(&disk, SECRET).unwrap().found.is_none());
    let mut kept = vec![];
    for from in [100, 200, 200, 300, 450] {
        let (outline, images) = some(&mut random, from);
        let (now, asked) = write_to(&disk, &outline, &images, &kept);
        assert_eq!(asked, [from + 5]);
        let new = format!("index/{from:016x}.new");
        assert_eq!(disk.done()[..4], [format!("write {new}"), format!("sync {new}"), format!("rename {new} index/{from:016x}.index"), "sync index".into()]);
        kept = now.unwrap();
        assert_eq!(kept[0].from, from);
        assert_eq!(kept.len(), if from == 100 || from == 200 && kept.len() == 1 { 1 } else { 2 });
        assert_eq!(checkpoints::kept(&disk, SECRET).unwrap(), kept);
        assert_eq!(disk.names().len(), kept.len());
        let loaded = checkpoints::load(&disk, SECRET).unwrap();
        assert!(loaded.found == Some((outline, images)) && loaded.unreadable == 0);
    }
    assert!(checkpoints::load(&disk, SECRET + 1).unwrap().found.is_none(), "another store's");
}

/// Each step can fail. Then the last one is still there, and the next attempt works.
#[test]
fn a_full_disk() {
    let mut random = crate::random(9);
    let disk = Memory::default();
    let before = some(&mut random, 100);
    let kept = write_to(&disk, &before.0, &before.1, &[]).0.unwrap();
    let next = some(&mut random, 200);
    for room in 0.. {
        disk.allow(Some(room));
        let result = write_to(&disk, &next.0, &next.1, &kept).0;
        disk.allow(None);
        if result.is_ok() {
            assert!(room > 5);
            break;
        }
        assert!(checkpoints::load(&disk.copy(), SECRET).unwrap().found.is_some_and(|found| found == before || found == next));
        assert!(write_to(&disk.copy(), &next.0, &next.1, &kept).0.is_ok());
    }
    assert!(checkpoints::load(&disk, SECRET).unwrap().found == Some(next));
}

/// The log can't be synced, or the store is closed: nothing is left of the new one.
#[test]
fn a_wait_in_vain() {
    let mut random = crate::random(11);
    let disk = Memory::default();
    let before = some(&mut random, 100);
    let kept = write_to(&disk, &before.0, &before.1, &[]).0.unwrap();
    let names = disk.names();
    let outline = || Unsynced { outline: outline(&mut random, 20), end: 205 };
    let result = checkpoints::write(&disk, SECRET, 200, 1, |_| None, outline, |_| Err(io::Error::other("closed")), &kept);
    assert!(result.is_err());
    assert_eq!(disk.names(), names);
    assert!(checkpoints::load(&disk, SECRET).unwrap().found == Some(before));
}

#[test]
fn a_damaged_one() {
    let mut random = crate::random(10);
    let disk = Memory::default();
    let (old, new) = (some(&mut random, 100), some(&mut random, 200));
    let kept = write_to(&disk, &old.0, &old.1, &[]).0.unwrap();
    write_to(&disk, &new.0, &new.1, &kept).0.unwrap();
    disk.put("index/0000000000000300.new", vec![1; 5000]);
    disk.put("index/notes.txt", vec![2; 10]);
    let (first, second) = ("index/0000000000000064.index", "index/00000000000000c8.index");
    let damaged = |path| {
        let mut bytes = disk.bytes(path);
        bytes[50] ^= 1;
        bytes
    };

    let one = disk.copy();
    one.put(second, damaged(second));
    let loaded = checkpoints::load(&one, SECRET).unwrap();
    assert!(loaded.found.as_ref() == Some(&old) && loaded.unreadable == 1);
    assert_eq!(one.names(), [first, "index/notes.txt"], "the damaged one doesn't count as one of two");
    assert_eq!(checkpoints::kept(&one, SECRET).unwrap(), kept);

    // A whole one under a wrong name isn't taken for another.
    let moved = disk.copy();
    moved.put("index/0000000000000300.index", moved.bytes(second));
    assert!(checkpoints::load(&moved, SECRET).unwrap().found.as_ref() == Some(&new));

    let both = disk.copy();
    both.put(second, damaged(second));
    both.put(first, vec![]);
    let loaded = checkpoints::load(&both, SECRET).unwrap();
    assert!(loaded.found.is_none() && loaded.unreadable == 2);
    assert_eq!(both.names(), [first, second, "index/notes.txt"], "nothing goes that somebody may still want to look at");
}
