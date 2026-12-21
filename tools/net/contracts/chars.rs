use crate::spec;

fn for_all_bytes(holds: impl Fn(u8) -> bool) {
    for byte in 0..=255 {
        assert!(holds(byte), "byte = {byte}");
    }
}

#[test]
fn is_token() {
    for_all_bytes(|byte| super::is_token(byte) == spec::is_token(byte));
}

#[test]
fn is_value() {
    for_all_bytes(|byte| super::is_value(byte) == spec::is_value(byte));
}

#[test]
fn is_target() {
    for_all_bytes(|byte| super::is_target(byte) == spec::is_target(byte));
}

#[test]
fn is_host() {
    for_all_bytes(|byte| super::is_host(byte) == spec::is_host(byte));
}

#[test]
fn is_blank() {
    for_all_bytes(|byte| super::is_blank(byte) == spec::is_blank(byte));
}

#[test]
fn lower() {
    for_all_bytes(|byte| super::lower(byte) == spec::lower(byte));
}

#[test]
fn hex_digit() {
    for_all_bytes(|byte| super::hex_digit(byte) == spec::hex_digit(byte));
}

fn for_all_texts(holds: impl Fn(&[u8], usize) -> bool) {
    for text in spec::texts(b"a \t#\r\xff", 4) {
        for from in 0..=text.len() {
            assert!(holds(&text, from), "bytes = {text:?}, from = {from}");
        }
    }
}

#[test]
fn token_end() {
    for_all_texts(|text, from| spec::is_run(spec::is_token, text, from, super::token_end(text, from)));
}

#[test]
fn value_end() {
    for_all_texts(|text, from| spec::is_run(spec::is_value, text, from, super::value_end(text, from)));
}

#[test]
fn target_end() {
    for_all_texts(|text, from| spec::is_run(spec::is_target, text, from, super::target_end(text, from)));
}

#[test]
fn blank_end() {
    for_all_texts(|text, from| spec::is_run(spec::is_blank, text, from, super::blank_end(text, from)));
}

#[test]
fn trimmed_end() {
    for_all_texts(|text, from| {
        (from..=text.len()).all(|to| {
            let end = super::trimmed_end(text, from, to);
            from <= end && end <= to && spec::is_trimmed(text, from, to, end)
        })
    });
}

#[test]
fn same_name() {
    let all = spec::texts(b"aA@`Z", 3);
    for one in &all {
        for other in &all {
            assert!(super::same_name(one, other) == spec::same_name(one, other), "one = {one:?}, other = {other:?}");
        }
    }
}
