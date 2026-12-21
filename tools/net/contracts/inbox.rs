use super::*;

/// Every value that small ones can make, also those with more used than there is
fn inboxes(check: impl Fn(Inbox, Vec<u8>, String)) {
    for length in 0..5 {
        for used in [0, 1, 2, 3, 4, 5, usize::MAX] {
            let bytes: Vec<u8> = (1..=length).collect();
            let left = bytes.get(used..).unwrap_or(&[]).to_vec();
            check(Inbox { bytes: bytes.clone(), used }, left, format!("self.bytes = {bytes:?}, self.used = {used}"));
        }
    }
}

const NEW: [&[u8]; 4] = [&[], &[11], &[11, 12], &[11, 12, 13]];

/// The value: `drop used bytes`
fn value(it: &Inbox) -> Vec<u8> {
    it.bytes.get(it.used..).unwrap_or(&[]).to_vec()
}

/// `shown` in specs/Inbox.antt
fn shown(inbox: &[u8], new: &[u8]) -> Vec<u8> {
    if inbox.is_empty() { new.to_vec() } else { inbox.to_vec() }
}

#[test]
fn new() {
    assert!(value(&Inbox::new()).is_empty(), "nothing = {:?}", value(&Inbox::new()));
}

#[test]
fn is_empty() {
    inboxes(|it, left, case| assert!(it.is_empty() == left.is_empty(), "{case}"));
}

#[test]
fn held() {
    inboxes(|it, left, case| assert!(left.len() <= it.held(), "{case}"));
}

#[test]
fn show() {
    for new in NEW {
        inboxes(|mut it, left, case| {
            let given = it.show(new).to_vec();
            assert!(given == [&left, new].concat(), "value: {case}, new = {new:?}, result = {given:?}");
            assert!(shown(&value(&it), new) == given, "stays: {case}, new = {new:?}, result = {given:?}, self.new = {:?}", value(&it));
        });
    }
}

#[test]
fn keep() {
    for new in NEW {
        for used in [0, 1, 2, 3, 4, 5, usize::MAX - 1, usize::MAX] {
            inboxes(|mut it, left, case| {
                it.keep(new, used);
                let there = shown(&left, new);
                assert!(value(&it) == there.get(used..).unwrap_or(&[]), "{case}, new = {new:?}, used = {used}, self.new = {:?}", value(&it));
            });
        }
    }
}
