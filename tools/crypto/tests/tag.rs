//! hash.rs runs this: the keyed tag, against vectors/crypto/tag.txt from Python and against what it is for: only the same text has the same tag.

use super::common::{hex, lines, unhex};
use hash::TagKey;
use std::collections::HashSet;

fn key(text: &str) -> TagKey {
    TagKey::new(&unhex(text).try_into().unwrap())
}

#[test]
fn tags() {
    let mut count = 0;
    for line in lines("tag.txt") {
        let words: Vec<&str> = line.split(' ').collect();
        let key = key(words[1]);
        let text = match words[0] {
            "tag" => unhex(words[2]),
            "long" => vec![words[2].parse().unwrap(); words[3].parse().unwrap()],
            other => panic!("{other}"),
        };
        assert_eq!(hex(&key.tag(&text)), *words.last().unwrap(), "{line:.200}");
        // Again, from bytes that lie elsewhere.
        let shifted: Vec<u8> = [&[9; 3], text.as_slice()].concat();
        assert_eq!(hex(&key.tag(&shifted[3..])), *words.last().unwrap(), "{line:.200}");
        count += 1;
    }
    println!("tag: {count}");
    assert_eq!(count, 252);
}

#[test]
fn any_change_shows() {
    let key = key(&"5b".repeat(48));
    let mut seen = 0;
    for size in [1, 6, 7, 8, 13, 14, 55, 56, 57, 63, 112, 119, 300] {
        let text: Vec<u8> = (0..size as u32).map(|i| (i * 167 + 13) as u8).collect();
        let mut tags = HashSet::from([key.tag(&text)]);
        let mut other = |text: &[u8]| {
            assert!(tags.insert(key.tag(text)), "{size}");
            seen += 1;
        };
        // Every single bit, every single byte left out, zeros at both ends, two words the other way round.
        for bit in 0..8 * size {
            let mut text = text.clone();
            text[bit / 8] ^= 1 << (bit % 8);
            other(&text);
        }
        other(&text[1..]);
        if size > 1 {
            other(&text[..size - 1]);
        }
        for zeros in 1..60 {
            other(&[text.as_slice(), &vec![0; zeros]].concat());
            other(&[&vec![0; zeros], text.as_slice()].concat());
        }
        for at in (0..size.saturating_sub(13)).step_by(7) {
            let mut text = text.clone();
            let (front, back) = text[at..at + 14].split_at_mut(7);
            front.swap_with_slice(back);
            other(&text);
        }
    }
    println!("changes: {seen}");
}

#[test]
fn every_part_of_the_key_counts() {
    let random = [77u8; 48];
    let mut tags = HashSet::from([TagKey::new(&random).tag(b"a text")]);
    for at in 0..48 {
        let mut random = random;
        random[at] ^= 1;
        assert!(tags.insert(TagKey::new(&random).tag(b"a text")), "byte {at}");
    }
}
