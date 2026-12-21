//! Tests of what password keeps to itself. check.sh compiles this as a module of the crate.

use crate::is_same;
use crate::salsa::{Block, read, salsa, write, xor};
use crate::scalar;
use crate::scrypt::{block_mix, ro_mix, scrypt};
use std::simd::u32x4;

fn words(block: Block) -> [[u32; 4]; 4] {
    block.map(|row| row.to_array())
}

fn unhex(text: &str) -> Vec<u8> {
    let digits: Vec<char> = text.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    digits.chunks(2).map(|pair| u8::from_str_radix(&String::from_iter(pair), 16).unwrap()).collect()
}

fn blocks(octets: &[u8]) -> Vec<Block> {
    octets.as_chunks::<64>().0.iter().map(read).collect()
}

// RFC 7914, section 8. The output is also the first half of section 9's.
const SALSA: [&str; 2] = [
    "7e879a214f3ec9867ca940e641718f26baee555b8c61c1b50df846116dcd3b1dee24f319df9b3d8514121e4b5ac5aa3276021d2909c74829edebc68db8b8c25e",
    "a41f859c6608cc993b81cacb020cef05044b2181a2fd337dfd7b1c6396682f29b4393168e3c9e6bcfe6bc5b7a06d96bae424cc102c91745c24ad673dc7618f81",
];

// The input of sections 9 and 10, and what comes out of each
const B: &str = "
    f7ce0b653d2d72a4108cf5abe912ffdd777616dbbb27a70e8204f3ae2d0f6fad89f68f4811d1e87bcc3bd7400a9ffd29094f0184639574f39ae5a1315217bcd7
    894991447213bb226c25b54da86370fbcd984380374666bb8ffcb5bf40c254b067d27c51ce4ad5fed829c90b505a571b7f4d1cad6a523cda770e67bceaaf7e89";
const BLOCK_MIX: &str = "
    a41f859c6608cc993b81cacb020cef05044b2181a2fd337dfd7b1c6396682f29b4393168e3c9e6bcfe6bc5b7a06d96bae424cc102c91745c24ad673dc7618f81
    20edc975323881a80540f64c162dcd3c21077cfe5f8d5fe2b1a4168f953678b77d3b3d803b60e4ab920996e59b4d53b65d2a225877d5edf5842cb9f14eefe425";
const RO_MIX: &str = "
    79ccc193629debca047f0b70604bf6b62ce3dd4a9626e355fafc6198e6ea2b46d58413673b99b029d665c357601fb426a0b2f4bba200ee9f0a43d19b571a9c71
    ef1142e65d5a266fddca832ce59faa7cac0b9cf1be2bffca300d01ee387619c4ae12fd4438f203a0e4e1c47ec314861f4e9087cb33396a6873e8f9d2539a4b8e";

#[test]
fn steps_of_rfc_7914() {
    let (before, after) = (unhex(SALSA[0]), unhex(SALSA[1]));
    assert_eq!(write(&blocks(&before)[0]).to_vec(), before);
    assert_eq!(write(&salsa(blocks(&before)[0])).to_vec(), after);
    let each: Vec<u8> = before.iter().zip(&after).map(|(x, y)| x ^ y).collect();
    assert_eq!(write(&xor(&blocks(&before)[0], &blocks(&after)[0])).to_vec(), each);

    let mut mixed = vec![[u32x4::splat(0); 4]; 2];
    block_mix(&blocks(&unhex(B)), &mut mixed);
    assert_eq!(mixed.iter().flat_map(write).collect::<Vec<u8>>(), unhex(BLOCK_MIX));

    let mut b = unhex(B);
    ro_mix(16, &mut b, &mut Vec::new());
    assert_eq!(b, unhex(RO_MIX));
}

/// The same as without vectors, for words at the edges and for whatever comes out of one block as the next one.
#[test]
fn vectors_and_words_agree() {
    let (mut block, mut last) = ([[0u32; 4]; 4], [[0u32; 4]; 4]);
    let mut done = 0;
    let mut check = |block: [[u32; 4]; 4]| {
        let vectors = block.map(u32x4::from_array);
        let out = scalar::salsa(block);
        assert_eq!(words(salsa(vectors)), out, "{block:x?}");
        done += 1;
        out
    };
    for row in 0..4 {
        for column in 0..4 {
            for bit in 0..32 {
                let mut one = [[0; 4]; 4];
                one[row][column] = 1 << bit;
                check(one);
                check(one.map(|row| row.map(|word| !word)));
            }
        }
    }
    check([[u32::MAX; 4]; 4]);
    for round in 1..=200_000u32 {
        // An all-zero block stays zero, so the round's number goes in.
        block[round as usize / 4 % 4][round as usize % 4] ^= round;
        let out = check(block);
        for (row, before) in out.iter().zip(&mut last) {
            assert!(row != before);
            *before = *row;
        }
        block = out;
    }
    println!("{done} blocks");
}

/// Four are section 12's, the others Go's. The fourth takes 1 GB.
#[test]
fn scrypt_with_all_parameters() {
    let path = std::path::Path::new(&std::env::var("VECTORS").unwrap()).join("scrypt.txt");
    let mut done = 0;
    for line in std::fs::read_to_string(path).unwrap().lines().filter(|line| !line.starts_with('#')) {
        let words: Vec<&str> = line.split(' ').collect();
        let [n, r, p] = [2, 3, 4].map(|i| words[i].parse().unwrap());
        let expected = unhex(words[5]);
        let mut out = vec![0; expected.len()];
        scrypt(&unhex(words[0]), &unhex(words[1]), n, r, p, &mut out);
        assert_eq!(out, expected, "{line:.200}");
        done += 1;
    }
    println!("{done} of scrypt");
    assert_eq!(done, 44);
}

#[test]
fn compares_every_byte() {
    let a: Vec<u8> = (0..128).collect();
    assert!(is_same(&a, &a.clone()) && is_same(&[], &[]));
    for at in 0..128 {
        for bit in 0..8 {
            let mut b = a.clone();
            b[at] ^= 1 << bit;
            assert!(!is_same(&a, &b) && !is_same(&b, &a), "{at} {bit}");
        }
        assert!(!is_same(&a, &a[..at]) && !is_same(&a[..at], &a));
    }
}
