"""The bugs that json's proofs were tried on: tools/rattle/plant.py json tools/data/planted/json_text.py

With tools/data/mutants.py --planted json, two of them aren't noticed as wrong: `is_simple`'s 0x81 differs only for bytes that have 0x80 and nothing above, which is
no UTF-8, and `is_marked`'s `<=` makes the tests go on for ever."""
ROUNDS = [
    {
        # json.rs
        'json-impl-Clone-for-Json-clone': ('json.rt', 'Json::Number(text) => Json::Number(text.clone())', 'Json::Number(text) => Json::Text(text.clone())'),
        'json-impl-PartialEq-for-Json-eq': ('json.rt', '!(members[i].1 == others[i].1)', '!(members[i].1 == members[i].1)'),
        'json-impl-Json-get': ('json.rt', 'return Some(&members[i].1);', 'return Some(&members[0].1);'),
        'json-impl-Json-text': ('json.rt', 'Json::Text(text) => Some(text.as_str())', 'Json::Number(text) => Some(text.as_str())'),
        # members.rs
        'members-array_index': ('members.rt', 'value * 10 + (key[at] - b\'0\') as u64', 'value * 10 + (key[at] - b\'0\') as u64 / 2'),
        'members-has_index': ('members.rt', 'if array_index(members[i].0.as_bytes()).is_some()', 'if array_index(members[0].0.as_bytes()).is_some()'),
        # scan.rs
        'scan-load': ('scan.rt', 'bytes.split_at(at).1.split_at(LANES).0', 'bytes.split_at(at).0.split_at(0).1'),
        'scan-is_marked': ('scan.rt', "c < b' ' ||", "c <= b' ' ||"),
        'scan-skip_plain': ('scan.rt', "| part.simd_eq(u8x16::splat(b'\\\\'))\n            | part.simd_eq(u8x16::splat(other))", "| part.simd_eq(u8x16::splat(b'/'))\n            | part.simd_eq(u8x16::splat(other))"),
        'scan-is_simple': ('scan.rt', 'part.simd_ge(u8x16::splat(0x80))', 'part.simd_ge(u8x16::splat(0x81))'),
        # text.rs
        'text-lossy': ('text.rt', "text.push('\\u{fffd}');", "text.push('?');"),
        'text-utf16_len': ('text.rt', 'part.simd_ge(u8x16::splat(0xf0))', 'part.simd_ge(u8x16::splat(0xe0))'),
        'text-write_text': ('text.rt', '0xd000 | (text[at + 1] & 0x3f)', '0xd000 | (text[at + 1] & 0x1f)'),
        'text-write_escape': ('text.rt', "12 => b'f'", "12 => b'v'"),
        'text-write_unit': ('text.rt', 'hex_digit(unit / 256 % 16)', 'hex_digit(unit / 128 % 16)'),
        'text-hex_digit': ('text.rt', "b'a' + (value - 10) as u8", "b'A' + (value - 10) as u8"),
        'text-without_surrogates': ('text.rt', 'at += 3;\n            plain = at;\n        } else {\n            at += 1;', 'plain = at;\n            at += 3;\n        } else {\n            at += 1;'),
        'text-push_high_half': ('text.rt', '0xd7c0 + code / 0x400', '0xd800 + code / 0x400'),
        # error.rs and parse.rs
        'error-units_of': ('error.rt', '        2\n    } else if byte >= 0x80', '        3\n    } else if byte >= 0x80'),
        'parse-impl-Parser-a-error': ('parse.rt', 'JsonError::Syntax(kind, self.at)', 'JsonError::Syntax(kind, 0)'),
        'parse-is_space': ('parse.rt', "c == b' ' || c == b'\\n'", "c == b' ' || c == 11"),
        'parse-push_unit': ('parse.rt', 'text.push(0x80 | (unit / 64 % 64) as u8);', 'text.push(0xc0 | (unit / 64 % 64) as u8);'),
    },
    {
        # Leaving out the second `units += 1` said nothing: the fact that the answer names was gone with it.
        'text-first_units': ('text.rt', 'units += 1;\n            }\n        }\n        start.push(c);', 'units += 2;\n            }\n        }\n        start.push(c);'),
    },
]
