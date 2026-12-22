//! Tests of what curve keeps to itself. check.sh compiles this as a module of the crate.

use crate::group::{Affine, Group, multiply_base, multiply_both, multiply_prepared, rows_of};
use crate::inverse::{Wide, carry, combine_modulo, settle, widen};
use crate::limbs::{Limbs, from_bytes, to_bytes};
use crate::modulus::Modulus;
use crate::{k256, p256};

fn lines(name: &str) -> Vec<String> {
    let path = std::path::Path::new(&std::env::var("VECTORS").unwrap()).join(name);
    std::fs::read_to_string(path).unwrap().lines().filter(|line| !line.starts_with('#')).map(String::from).collect()
}

fn number(text: &str) -> Limbs {
    let mut bytes = [0; 32];
    for i in 0..32 {
        bytes[i] = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap();
    }
    from_bytes(&bytes)
}

fn check_order(order: &Modulus, words: &[&str], line: &str) {
    let [a, b, sum, _, product, inverse] = [1, 2, 3, 4, 5, 6].map(|i| number(words[i]));
    let (ma, mb) = (order.to_montgomery(a), order.to_montgomery(b));
    assert_eq!(order.add(a, b), sum, "{line}");
    assert_eq!(order.add(number(words[4]), b), a, "{line}");
    assert_eq!(order.add(order.negate(b), a), number(words[4]), "{line}");
    assert_eq!(order.mul(a, mb), product, "{line}");
    assert_eq!(order.mul(ma, b), product, "{line}");
    assert_eq!(order.mul(ma, mb), order.to_montgomery(product), "{line}");
    assert_eq!(order.mul(order.mul(ma, mb), [1, 0, 0, 0]), product, "{line}");
    assert_eq!(order.invert(ma), order.to_montgomery(inverse), "{line}");
    assert_eq!(order.invert_by_power(ma), order.to_montgomery(inverse), "{line}");
    // If the guess were ever wrong, only the time would show it.
    assert_eq!(crate::inverse::guess(a, order.limbs, 0u64.wrapping_sub(order.minus_inverse)), inverse, "{line}");
}

macro_rules! check_field {
    ($field:ty, $p:expr, $p_inverse:expr, $words:expr, $line:expr) => {{
        let words = $words;
        let [a, b, sum, difference, product, inverse] =
            [1, 2, 3, 4, 5, 6].map(|i| <$field>::from_limbs(number(words[i])).unwrap());
        assert_eq!(a.to_limbs(), number(words[1]));
        // Equal numbers have equal limbs, so comparing those also checks that each result is below p.
        assert_eq!(a.add(b).raw(), sum.raw(), "{}", $line);
        assert_eq!(a.sub(b).raw(), difference.raw(), "{}", $line);
        assert_eq!(a.mul(b).raw(), product.raw(), "{}", $line);
        assert_eq!(a.square().raw(), a.mul(a).raw(), "{}", $line);
        assert_eq!(a.invert().raw(), inverse.raw(), "{}", $line);
        assert_eq!(a.invert_by_power().raw(), inverse.raw(), "{}", $line);
        assert_eq!(crate::inverse::guess(number(words[1]), $p, $p_inverse), number(words[6]), "{}", $line);
        assert_eq!(a.root().map(|root| root.to_limbs()), (words[7] != "-").then(|| number(words[7])), "{}", $line);
        assert_eq!(a.is_odd(), number(words[1])[0] & 1 == 1);
        assert_eq!(a.is_zero(), number(words[1]) == [0; 4]);
        assert_eq!(a.equals(b), words[1] == words[2]);
    }};
}

#[test]
fn numbers() {
    let mut counts = std::collections::BTreeMap::new();
    for line in lines("numbers.txt") {
        let words: Vec<&str> = line.split(' ').collect();
        match words[0] {
            "k256.p" => {
                check_field!(k256::field::Fe, k256::field::P, k256::field::INVERSE, &words, &line);
                let a = k256::field::Fe::from_limbs(number(words[1])).unwrap();
                for small in [0, 1, 7, 21, 0xffff_ffff] {
                    let other = k256::field::Fe::from_limbs([small, 0, 0, 0]).unwrap();
                    assert_eq!(a.times(small).raw(), a.mul(other).raw(), "{line}");
                }
            }
            "p256.p" => check_field!(p256::field::Fe, p256::field::P, !0, &words, &line),
            "k256.n" => check_order(&<k256::Point as Group>::order(), &words, &line),
            "p256.n" => check_order(&<p256::Point as Group>::order(), &words, &line),
            "any.k256.n" | "any.p256.n" => {
                let order =
                    if words[0] == "any.k256.n" { &<k256::Point as Group>::order() } else { &<p256::Point as Group>::order() };
                let [a, b, product, rest] = [1, 2, 3, 4].map(|i| number(words[i]));
                assert_eq!(order.mul(a, order.to_montgomery(b)), product, "{line}");
                assert_eq!(order.mul(order.to_montgomery(a), b), product, "{line}");
                assert_eq!(order.below(a), rest, "{line}");
            }
            other => panic!("unknown kind {other}"),
        }
        *counts.entry(words[0].to_string()).or_insert(0) += 1;
    }
    println!("{counts:?}");
    assert_eq!(counts.len(), 6);
}

/// `a` and `times` the modulus, which may be negative.
fn plus(a: Wide, modulus: &Wide, times: i64) -> Wide {
    (0..times.abs()).fold(a, |a, _| carry(std::array::from_fn(|i| a[i] + times.signum() * modulus[i])))
}

/// The parts of `guess` keep numbers between the modulus and twice its opposite. Hardly any inverse goes wrong without that, so the
/// test above doesn't show it.
#[test]
fn ranges_of_inverses() {
    let mut count = 0;
    for line in lines("numbers.txt") {
        let words: Vec<&str> = line.split(' ').collect();
        let (modulus, inverse) = match words[0] {
            "k256.p" => (k256::field::P, k256::field::INVERSE),
            "p256.p" => (p256::field::P, !0),
            "k256.n" => (<k256::Point as Group>::order().limbs, 0u64.wrapping_sub(<k256::Point as Group>::order().minus_inverse)),
            "p256.n" => (<p256::Point as Group>::order().limbs, 0u64.wrapping_sub(<p256::Point as Group>::order().minus_inverse)),
            _ => continue,
        };
        let m = widen(modulus);
        let [a, b] = [1, 2].map(|i| number(words[i]));
        let below = |a: Limbs| (0..3).filter(move |times| *times < 2 || a != [0; 4]).map(move |times| plus(widen(a), &m, -times));
        let opposite = if a == [0; 4] { a } else { crate::limbs::sub(modulus, a).0 };
        for x in below(a) {
            assert_eq!(settle(x, 0, &m), a, "{line}");
            assert_eq!(settle(x, -1, &m), opposite, "{line}");
            for y in below(b) {
                // The absolute values of the factors add up to 2 ^ 62.
                let u = (a[0] >> 2 | 1) as i64;
                let v = (1 << 62) - u;
                for (u, v) in [(u, v), (-u, v), (u, -v), (-u, -v)] {
                    let sum = combine_modulo(u, &x, v, &y, &m, inverse);
                    let above = plus(sum, &m, 2);
                    assert!(above[4] >= 0 && above != [0; 5] && plus(sum, &m, -1)[4] < 0, "{u} {v} {line}");
                    count += 1;
                }
            }
        }
    }
    println!("{count} sums in range");
}

/// The candidates that follow a refused one, up to the fourth.
#[test]
fn nonces() {
    let lines = lines("nonces.txt");
    assert_eq!(lines.len(), 20);
    for line in &lines {
        let words: Vec<[u8; 32]> = line.split(' ').map(|word| to_bytes(number(word))).collect();
        let mut nonces = crate::nonce::Nonces::new(&words[0], &words[1]);
        for candidate in &words[2..] {
            assert_eq!(nonces.next(), *candidate, "{line}");
        }
    }
}

fn same(a: Option<Affine>, b: Option<Affine>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.x == b.x && a.y == b.y,
        (None, None) => true,
        _ => false,
    }
}

/// a G + b (c G) against (a + b c) G, for numbers that make the two points equal, opposite or infinite on the way.
fn check_sums<G: Group>() -> usize {
    let order = &G::order();
    let mut numbers: Vec<Limbs> = (0..20).map(|i| [i, 0, 0, 0]).collect();
    numbers.extend((1..20).map(|i| order.negate([i, 0, 0, 0])));
    numbers.extend((1..8).map(|i| [0, 0, 0, i << 60]));
    numbers.extend([[0, 1, 0, 0], [!0, 0, 0, 0], [!0, !0, 0, 0], [0x8888_8888_8888_8888; 4], order.half]);
    numbers.extend([[0x7777_7777_7777_7777; 4], order.add(order.half, [1, 0, 0, 0])]);
    let mut done = 0;
    for &c in &numbers {
        let Some(key) = multiply_base::<G>(c) else {
            assert_eq!(c, [0; 4]);
            continue;
        };
        for &a in &numbers {
            for &b in &numbers {
                let sum = order.add(a, order.mul(b, order.to_montgomery(c)));
                let left = multiply_both::<G>(a, b, &key).to_affine();
                assert!(same(left, multiply_base::<G>(sum)), "{:?}", [a, b, c].map(|x| to_bytes(x)));
                done += 1;
            }
        }
    }
    done
}

#[test]
fn sums_of_points() {
    println!("k256 {}, p256 {}", check_sums::<k256::Point>(), check_sums::<p256::Point>());
}

/// The base table was made by Go. Here each entry is made again by adding.
fn check_table<G: Group>() -> usize {
    let mut base = G::from_affine(&G::row(0)[0]);
    let mut done = 0;
    for index in 0..32 {
        let mut multiple = base;
        for entry in G::row(index) {
            assert!(same(multiple.to_affine(), Some(*entry)), "row {index}");
            multiple = multiple.add(&base);
            done += 1;
        }
        for _ in 0..8 {
            base = base.double();
        }
    }
    done
}

#[test]
fn tables() {
    println!("k256 {}, p256 {}", check_table::<k256::Point>(), check_table::<p256::Point>());
}

/// The base point's rows are those that Go has made, and with the rows of any point the sums are the same as without.
fn check_rows<G: Group>() {
    let base = &G::row(0)[0];
    for (index, row) in rows_of::<G>(base).unwrap().iter().enumerate() {
        for (ours, theirs) in row.iter().zip(G::row(index)) {
            assert!(ours.x == theirs.x && ours.y == theirs.y, "row {index}");
        }
    }
    let order = G::order();
    let edges = [[0; 4], [1, 0, 0, 0], [8, 0, 0, 0], order.half, order.negate([1, 0, 0, 0]), order.negate([8, 0, 0, 0])];
    let mut number: Limbs = [3, 5, 7, 9];
    let mut next = || {
        number = order.mul(number, order.square_of_r);
        number
    };
    let numbers: Vec<Limbs> = edges.into_iter().chain((0..10).map(|_| next())).collect();
    for secret in [[1, 0, 0, 0], numbers[7], order.negate([1, 0, 0, 0])] {
        let point = multiply_base::<G>(secret).unwrap();
        let rows = rows_of::<G>(&point).unwrap();
        for a in &numbers {
            for b in &numbers {
                let (one, other) = (multiply_both::<G>(*a, *b, &point).to_affine(), multiply_prepared::<G>(*a, *b, &rows).to_affine());
                assert!(one.map(|it| (it.x, it.y)) == other.map(|it| (it.x, it.y)), "{a:x?} {b:x?}");
            }
        }
    }
}

#[test]
fn rows_of_any_point() {
    check_rows::<k256::Point>();
    check_rows::<p256::Point>();
}
