use super::*;
use crate::spec;

const OPCODES: [(Opcode, u8, bool); 6] = [
    (Opcode::Continuation, 0, false),
    (Opcode::Text, 1, false),
    (Opcode::Binary, 2, false),
    (Opcode::Close, 8, true),
    (Opcode::Ping, 9, true),
    (Opcode::Pong, 10, true),
];

#[test]
fn read_opcode() {
    for bits in 0..=255 {
        let expected = OPCODES.iter().find(|it| it.1 == bits).map(|it| it.0);
        assert!(super::read_opcode(bits) == expected, "bits = {bits}");
    }
}

#[test]
fn is_control() {
    for (opcode, bits, is) in OPCODES {
        assert!(super::is_control(opcode) == is, "opcode = the one with the bits {bits}");
    }
}

#[test]
fn opcode_bits() {
    for (opcode, bits, _) in OPCODES {
        assert!(super::opcode_bits(opcode) == bits, "opcode = the one with the bits {bits}");
    }
}

/// `client_frame`, if it is one by `IsClientFrame`
fn client_frame(it: &FrameHead) -> Option<Vec<u8>> {
    let (_, bits, is_control) = *OPCODES.iter().find(|other| other.0 == it.opcode)?;
    if is_control && !(it.is_last && it.length <= 125) || it.length >= 1 << 63 {
        return None;
    }
    Some([vec![if it.is_last { 128 } else { 0 } + bits], spec::write_length(128, it.length), it.mask.to_vec()].concat())
}

/// Whether the bytes start with some client's frame. Only the length that stands there can be its own.
fn has_frame(bytes: &[u8]) -> bool {
    let number = |digits: &[u8]| digits.iter().fold(0u64, |sum, byte| sum << 8 | *byte as u64);
    [2, 4, 10].into_iter().filter(|start| bytes.len() >= start + 4).any(|start| {
        let length = if start == 2 { (bytes[1] & 127) as u64 } else { number(&bytes[2..start]) };
        let mask = [bytes[start], bytes[start + 1], bytes[start + 2], bytes[start + 3]];
        OPCODES.iter().any(|it| {
            [false, true].into_iter().any(|is_last| {
                client_frame(&FrameHead { size: 0, is_last, opcode: it.0, length, mask }).is_some_and(|it| bytes.starts_with(&it))
            })
        })
    })
}

#[test]
fn parse_frame() {
    let lengths: [&[u8]; 9] = [
        &[0, 125], &[0, 126], &[1, 0], &[0, 0, 0, 0, 0, 0, 0xff, 0xff], &[0, 0, 0, 0, 0, 1, 0, 0], &[0, 0, 0, 0, 0, 0, 0, 126], &[0x80, 0, 0, 0, 0, 0, 0, 0],
        &[0x7f, 0xff, 0, 0, 0, 0, 0, 9], &[],
    ];
    // Each first byte with the second ones that matter, and each second one with a few first ones
    let seconds = [0, 5, 125, 126, 127, 128, 129, 253, 254, 255];
    for first in 0..=255 {
        for second in 0..=255 {
            if !(seconds.contains(&second) || [0x02, 0x81, 0x88, 0x91].contains(&first)) {
                continue;
            }
            for length in lengths {
                let whole = [&[first, second], length, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14]].concat();
                for count in [0, 1, 2, 5, 6, 7, 8, 9, 13, 14, 15] {
                    let bytes = &whole[..count];
                    let result = super::parse_frame(bytes);
                    let holds = match result {
                        FrameStart::More => count < 14 && !has_frame(bytes),
                        FrameStart::Refused => {
                            [&[0u8; 14][..], &[1, 0, 0, 0, 0, 1, 0, 0, 1, 2, 3, 4, 5, 6], &[255; 14]].iter().all(|more| !has_frame(&[bytes, *more].concat()))
                        }
                        FrameStart::Whole(it) => {
                            6 <= it.size && it.size <= 14 && it.size <= count && client_frame(&it).as_deref() == Some(&bytes[..it.size])
                        }
                    };
                    let answer = match result {
                        FrameStart::More => "more",
                        FrameStart::Refused => "refused",
                        FrameStart::Whole(_) => "whole",
                    };
                    assert!(holds, "{answer}: bytes = {bytes:?}");
                }
            }
        }
    }
}

#[test]
fn unmask() {
    let mask = [1, 2, 4, 8];
    for offset in [0, 1, 2, 3, 4, 7, usize::MAX - 9] {
        let mut bytes = [255, 0, 1, 2, 3, 128, 7, 9, 200];
        super::unmask(&mut bytes, &mask, offset);
        let expected: Vec<u8> = [255, 0, 1, 2, 3, 128, 7, 9, 200].iter().enumerate().map(|(at, byte)| byte ^ mask[(offset + at) % 4]).collect();
        assert!(bytes == *expected, "mask = {mask:?}, offset = {offset}");
    }
}

#[test]
fn server_frame() {
    for (opcode, bits, _) in OPCODES {
        for length in [0, 1, 125, 126, 127, 128, 255, 256, 0x1234, 65535, 65536, 0x1_0203_0405, usize::MAX] {
            let (head, size) = super::server_frame(opcode, length);
            let expected = [vec![128 + bits], spec::write_length(0, length as u64)].concat();
            assert!(size <= 10 && head[..size] == *expected, "opcode = the one with the bits {bits}, length = {length}");
        }
    }
}
