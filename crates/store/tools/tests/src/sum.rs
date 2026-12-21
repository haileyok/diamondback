use store::sum::{PRIME, Secret, Sum, checksum};

/// As the spec has it: one word after the other, with a division.
fn plainly(secret: u64, bytes: &[u8]) -> u64 {
    bytes.chunks_exact(4).fold(0u128, |state, word| {
        (state * secret as u128 + u32::from_le_bytes(word.try_into().unwrap()) as u128) % PRIME as u128
    }) as u64
}

#[test]
fn is_what_the_spec_says() {
    let mut random = crate::random(1);
    for length in (0..400).step_by(4).chain([4088, 65536]) {
        let secret = Secret::new(random());
        let bytes: Vec<u8> = (0..length).map(|i| if length % 8 == 0 && i % 3 != 0 { 255 } else { random() as u8 }).collect();
        assert_eq!(checksum(&secret, &bytes), plainly(secret.number(), &bytes));
        let mut sum = Sum::new(&secret);
        let cut = random() as usize % (length / 4 + 1) * 4;
        sum.add(&bytes[..cut]);
        sum.add(&bytes[cut..]);
        assert_eq!(sum.finish(), checksum(&secret, &bytes));
    }
}

#[test]
fn no_secret_is_0() {
    for random in [0, 1, PRIME - 3, PRIME - 2, PRIME, u64::MAX] {
        let secret = Secret::new(random).number();
        assert!((2..PRIME).contains(&secret));
        assert_eq!(Secret::again(secret).unwrap().number(), secret);
    }
    assert!([0, 1, PRIME, u64::MAX].iter().all(|n| Secret::again(*n).is_none()));
    let highest = Secret::again(PRIME - 1).unwrap();
    assert_eq!(checksum(&highest, &[255; 4096]), plainly(PRIME - 1, &[255; 4096]));
}

/// The change that the first checksum missed under every secret.
#[test]
fn a_chosen_change() {
    let mut random = crate::random(2);
    let text = |words: [u64; 4]| words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<u8>>();
    let (a, b) = (text([5, 1 << 63, 1 << 63 | 1 << 31, 9]), text([5, 0, 0, 9]));
    for _ in 0..10_000 {
        let secret = Secret::new(random());
        assert_ne!(checksum(&secret, &a), checksum(&secret, &b));
    }
}
