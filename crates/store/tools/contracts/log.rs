//! The contracts of log.rt's three small functions, asked for many numbers: where a batch stands of a group. antt proves them for all values.

use super::{behind, place, room_of};

#[test]
fn places_of_batches() {
    for before in (0..20_000).chain((1..64).map(|pages| pages * 4096 - 33)) {
        for group in [0, 4096, 1 << 32, 77 * 4096] {
            assert_eq!(place(group, before), group + 32 + before as u64 + 4, "group = {group}, before = {before}");
        }
        for length in [0, 1, 300, 4096] {
            assert_eq!(behind(before, length), before + 4 + length, "before = {before}, length = {length}");
        }
        let mut pages = 0;
        while pages * 4096 < 32 + before as u64 {
            pages += 1;
        }
        assert_eq!(room_of(before), pages * 4096, "batches = {before}");
    }
}
