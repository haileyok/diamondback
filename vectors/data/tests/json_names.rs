//! No name takes much longer to put in order than another one. An empty `String` points to address 1, and to compare no bytes there takes glibc's memcmp 20 times
//! as long as at a real address, if the machine has AVX-512. On another machine this can't fail.
use cbor::Limits;
use std::time::{Duration, Instant};

fn time(names: [&str; 2]) -> Duration {
    let members: Vec<String> = (0..180_000).map(|i| format!("\"{}\":0", names[i % 2])).collect();
    let text = format!("{{{}}}", members.join(","));
    let begun = Instant::now();
    let json = json::parse(text.as_bytes(), &Limits { depth: 64, items: 1 << 20 });
    let took = begun.elapsed();
    assert!(json.is_ok());
    took
}

/// Both take turns, and the least of each counts, so a busy machine makes both slower. With the empty names as `as_str` gives them it was 3.7 to 5.3 times as long
/// as with "a" and "b", and now it is 0.6 to 0.9 times.
#[test]
fn empty_names_are_as_quick_as_others() {
    let mut least = [Duration::MAX; 2];
    for _ in 0..9 {
        for (least, names) in least.iter_mut().zip([["", "a"], ["a", "b"]]) {
            *least = time(names).min(*least);
        }
    }
    let [empty, others] = least;
    println!("with empty names {empty:?}, with others {others:?}");
    assert!(empty < 2 * others, "with empty names {empty:?}, with others {others:?}");
}
