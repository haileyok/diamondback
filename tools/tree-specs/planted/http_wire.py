"""The bugs that http_wire's proofs were tried on, but for those of head.rt, which http_wire_head.py has. For run.py here and for tools/rattle/plant.py.

A refusal by itself says only that the proof no longer goes through, and four of the changes under HARMLESS are refused too. So noticed.py holds each bug against the contracts on values
(tools/net/contracts): every one makes the contract of its own function false, and no harmless change does so to any."""
# The rounds from this one on change the text of a condition, and with it the names of goals and facts.
CONDITIONS = 6
ROUNDS = [
    {
        'chars-is_token': ('chars.rt', "b'!' | b'#'..=b'\\'' | b'*' | b'+' | b'-' | b'.' => true,", "b'!' | b'#'..=b'\\'' | b'*' | b'+' | b'-' | b'.' => false,"),
        'chars-is_value': ('chars.rt', "b'\\t' | b' '..=b'~' | 0x80..=0xff => true,", "b'\\t' | b' '..=b'~' | 0x80..=0xff => false,"),
        'chars-is_target': ('chars.rt', "b'!' | b'\"' | b'$'..=b'~' | 0x80..=0xff => true,\n        _ => false,", "b'!' | b'\"' | b'$'..=b'~' | 0x80..=0xff => true,\n        _ => true,"),
        'chars-is_host': ('chars.rt', "b'A'..=b'[' | b']' | b'_' | b'a'..=b'z' | b'~' => true,\n        _ => false,", "b'A'..=b'[' | b']' | b'_' | b'a'..=b'z' | b'~' => true,\n        _ => true,"),
        'chars-is_blank': ('chars.rt', "byte == b' ' || byte == b'\\t'", "byte == b' ' || byte == b'\\n'"),
        'chars-lower': ('chars.rt', "b'A'..=b'Z' => byte + 32,", "b'A'..=b'Z' => byte + 31,"),
        'chars-hex_digit': ('chars.rt', "Some(byte - b'a' + 10)", "Some(byte - b'a' + 9)"),
        'chars-token_end': ('chars.rt', '!is_token(bytes[at]) {\n            return at;', '!is_token(bytes[at]) {\n            return from;'),
        'chars-value_end': ('chars.rt', '!is_value(bytes[at]) {\n            return at;', '!is_value(bytes[at]) {\n            return at + 1;'),
        'chars-target_end': ('chars.rt', '!is_target(bytes[at]) {\n            return at;', '!is_target(bytes[at]) {\n            return bytes.len();'),
        'chars-blank_end': ('chars.rt', '!is_blank(bytes[at]) {\n            return at;', '!is_blank(bytes[at]) {\n            return from;'),
        'chars-trimmed_end': ('chars.rt', '            return end;', '            return to;'),
        'chars-same_name': ('chars.rt', '            return false;\n        }\n        at += 1;', '            return true;\n        }\n        at += 1;'),
        'chunks-impl-Chunks-new': ('chunks.rt', 'limit, spare: limit }', 'limit, spare: 0 }'),
        'chunks-impl-Chunks-step': ('chunks.rt', 'ChunkStep::Data(at, at + left as usize)', 'ChunkStep::Data(at, bytes.len())'),
        'chunks-after': ('chunks.rt', 'State::Size(size * 16 + digit as u64, digits + 1)', 'State::Size(size * 10 + digit as u64, digits + 1)'),
        'chunks-write_size': ('chunks.rt', "b'a' + (digit - 10)", "b'a' + (digit - 9)"),
        'frames-read_opcode': ('frames.rt', '8 => Some(Opcode::Close)', '8 => Some(Opcode::Ping)'),
        'frames-is_control': ('frames.rt', 'Opcode::Close | Opcode::Ping | Opcode::Pong => true,\n        _ => false,', 'Opcode::Close | Opcode::Ping | Opcode::Pong => true,\n        _ => true,'),
        'frames-parse_frame': ('frames.rt', 'bytes[size - 2], bytes[size - 1]]', 'bytes[size - 1], bytes[size - 2]]'),
        'frames-unmask': ('frames.rt', '(offset % 4 + at % 4) % 4', 'at % 4'),
        'frames-opcode_bits': ('frames.rt', 'Opcode::Ping => 9,', 'Opcode::Ping => 10,'),
        'frames-server_frame': ('frames.rt', 'head[1] = 126;', 'head[1] = 127;'),
        'target-find': ('target.rt', '        if bytes[at] == byte {\n            return at;', '        if bytes[at] == byte {\n            return from;'),
        'target-split_target': ('target.rt', 'Span { start: mark + 1, end: target.len() }', 'Span { start: mark, end: target.len() }'),
        'target-decode_percent': ('target.rt', '(Some(high), Some(low)) => out.push(high * 16 + low),', '(Some(high), Some(low)) => out.push(low * 16 + high),'),
        'target-decode_query': ('target.rt', '                out.push(high * 16 + low);\n                at += 3;', '                out.push(high * 16 + low);\n                at += 1;'),
        'target-next_pair': ('target.rt', 'Span { start: mark + 1, end }', 'Span { start: mark, end }'),
    },
    {
        'chars-is_token': ('chars.rt', "b'|' | b'~' => true,\n        _ => false,", "b'|' | b'~' => true,\n        _ => true,"),
        'chars-is_value': ('chars.rt', "b'\\t' | b' '..=b'~' | 0x80..=0xff => true,\n        _ => false,", "b'\\t' | b' '..=b'~' | 0x80..=0xff => true,\n        _ => true,"),
        'chars-is_host': ('chars.rt', "b'0'..=b';' | b'=' => true,", "b'0'..=b';' | b'=' => false,"),
        'chars-is_blank': ('chars.rt', "byte == b' ' || byte == b'\\t'", "byte == b' ' && byte == b'\\t'"),
        'chars-lower': ('chars.rt', '        _ => byte,', '        _ => byte | 32,'),
        'chars-hex_digit': ('chars.rt', "Some(byte - b'A' + 10)", "Some(byte - b'A')"),
        'chars-token_end': ('chars.rt', '!is_token(bytes[at]) {\n            return at;\n        }\n        at += 1;\n    }\n    at\n', '!is_token(bytes[at]) {\n            return at;\n        }\n        at += 1;\n    }\n    from\n'),
        'chars-value_end': ('chars.rt', '!is_value(bytes[at]) {\n            return at;\n        }\n        at += 1;\n    }\n    at\n', '!is_value(bytes[at]) {\n            return at;\n        }\n        at += 1;\n    }\n    from\n'),
        'chars-target_end': ('chars.rt', '!is_target(bytes[at]) {\n            return at;\n        }\n        at += 1;\n    }\n    at\n', '!is_target(bytes[at]) {\n            return at;\n        }\n        at += 1;\n    }\n    from\n'),
        'chars-blank_end': ('chars.rt', '!is_blank(bytes[at]) {\n            return at;\n        }\n        at += 1;\n    }\n    at\n', '!is_blank(bytes[at]) {\n            return at;\n        }\n        at += 1;\n    }\n    from\n'),
        'chars-trimmed_end': ('chars.rt', '        end -= 1;\n    }\n    end\n', '        end -= 1;\n    }\n    to\n'),
        'chars-same_name': ('chars.rt', 'one.len() != other.len() {\n        return false;', 'one.len() != other.len() {\n        return true;'),
        'chunks-impl-Chunks-new': ('chunks.rt', 'state: State::Size(0, 0), limit', 'state: State::Size(0, 1), limit'),
        # The body's last byte would be taken for the next request's first.
        'chunks-impl-Chunks-step': ('chunks.rt', 'return ChunkStep::Done(at);', 'return ChunkStep::Done(at - 1);'),
        # A bare LF, or any other byte, for the CR behind a chunk's data
        'chunks-after': ('chunks.rt', "State::DataCr => if byte == b'\\r' { State::DataLf } else { State::Refused }", "State::DataCr => if byte == b'\\r' { State::DataLf } else { State::DataLf }"),
        'chunks-write_size': ('chunks.rt', "    out.push(b'\\r');\n", "    out.push(b'\\n');\n"),
        'frames-read_opcode': ('frames.rt', '        _ => None,\n    }\n}\n\n#[total]\npub fn is_control', '        _ => Some(Opcode::Text),\n    }\n}\n\n#[total]\npub fn is_control'),
        'frames-is_control': ('frames.rt', 'Opcode::Close | Opcode::Ping | Opcode::Pong => true,', 'Opcode::Close | Opcode::Ping | Opcode::Pong => false,'),
        'frames-parse_frame': ('frames.rt', 'length = length * 256 + bytes[at] as u64;', 'length = length * 128 + bytes[at] as u64;'),
        'frames-unmask': ('frames.rt', 'bytes[at] ^= mask', 'bytes[at] |= mask'),
        'frames-opcode_bits': ('frames.rt', 'Opcode::Continuation => 0,', 'Opcode::Continuation => 1,'),
        'frames-server_frame': ('frames.rt', '        head[2] = long[6];\n        head[3] = long[7];', '        head[2] = long[7];\n        head[3] = long[6];'),
        'target-find': ('target.rt', '        if bytes[at] == byte {\n            return at;\n        }\n        at += 1;\n    }\n    at\n', '        if bytes[at] == byte {\n            return at;\n        }\n        at += 1;\n    }\n    from\n'),
        'target-split_target': ('target.rt', '(Span { start: 0, end: mark }, Span { start: mark + 1,', '(Span { start: 0, end: mark + 1 }, Span { start: mark + 1,'),
        'target-decode_percent': ('target.rt', '            at += 3;\n        } else {', '            at += 2;\n        } else {'),
        'target-decode_query': ('target.rt', "if byte == b'+' { b' ' } else { byte }", "if byte == b'+' { b'-' } else { byte }"),
        'target-next_pair': ('target.rt', 'Span { start: at, end }, Span { start: end, end }, next', 'Span { start: at, end }, Span { start: at, end }, next'),
    },
    {
        # The data that came of a chunk isn't taken off what is left of it, so the next request would be taken for data.
        'chunks-impl-Chunks-step': ('chunks.rt', 'State::Data(left - here as u64)', 'State::Data(left)'),
        # Any byte for the LF behind a size
        'chunks-after': ('chunks.rt', "State::SizeEnd(size) => if byte != b'\\n' {\n            State::Refused", "State::SizeEnd(size) => if byte != b'\\n' {\n            State::Data(size)"),
        'chunks-write_size': ('chunks.rt', 'let mut shift = 28;', 'let mut shift = 24;'),
        # A length that is written in more bytes than it needs
        'frames-parse_frame': ('frames.rt', '{ 126 } else { 0x1_0000 }', '{ 126 } else { 0xffff }'),
        'frames-server_frame': ('frames.rt', '    (head, 10)', '    (head, 9)'),
        'target-decode_percent': ('target.rt', '_ => return false,', '_ => return true,'),
        'target-next_pair': ('target.rt', 'Span { start: at, end: mark }', 'Span { start: from, end: mark }'),
    },
    {
        # The limit of what isn't data isn't set again, so many small chunks would use it up.
        'chunks-impl-Chunks-step': ('chunks.rt', 'self.spare = self.limit;', 'self.spare = self.spare;'),
        # The last chunk taken for one of no bytes that others follow
        'chunks-after': ('chunks.rt', '} else if size == 0 {\n            State::Trailer', '} else if size == 0 {\n            State::Size(0, 0)'),
        'frames-parse_frame': ('frames.rt', 'let size = 2 + extra + 4;', 'let size = 2 + extra + 5;'),
        'frames-server_frame': ('frames.rt', '        return (head, 2);', '        return (head, 1);'),
    },
    {
        # At the limit, one more LF ends the body.
        'chunks-impl-Chunks-step': ('chunks.rt', 'if self.spare == 0 {\n                self.state = State::Refused;', 'if self.spare == 0 {\n                self.state = State::LastLf;'),
        # A trailing field right behind another's CR
        'chunks-after': ('chunks.rt', "State::TrailerLf => if byte == b'\\n' { State::Trailer } else { State::Refused }", "State::TrailerLf => if byte == b'\\n' { State::Trailer } else { State::TrailerName }"),
        'frames-parse_frame': ('frames.rt', 'None => return FrameStart::Refused,', 'None => return FrameStart::More,'),
    },
    {
        # A length of 2^63 or more would be waited for.
        'frames-parse_frame': ('frames.rt', 'if bytes[2] >= 0x80 && extra == 8 {\n            return FrameStart::Refused;', 'if bytes[2] >= 0x80 && extra == 8 {\n            return FrameStart::More;'),
    },
    {
        'chunks-impl-Chunks-step': ('chunks.rt', 'if left > here as u64 {', 'if left >= here as u64 {'),
        'frames-parse_frame': ('frames.rt', 'second & 0x80 == 0', 'second & 0x40 == 0'),
        'frames-server_frame': ('frames.rt', 'if length < 126 {', 'if length < 127 {'),
    },
    # These only show beyond the end, or with a size of 0.
    {
        'chunks-impl-Chunks-step': ('chunks.rt', 'while at < bytes.len() {\n            if let State::Data(left)', 'while at != bytes.len() {\n            if let State::Data(left)'),
        'chunks-write_size': ('chunks.rt', '    let mut shift = 28;\n', '    if size == 0 {\n        return;\n    }\n    let mut shift = 28;\n'),
        'target-next_pair': ('target.rt', 'while at < query.len() {\n        let end', 'while at != query.len() {\n        let end'),
    },
]

# ONLY BY A NAME: these are bugs too, and the proofs don't go through with them, but all that antt says is that a name is gone which the proof cites. That is no evidence, so
# they are neither run nor counted. The first two have another version above that is refused for what it does.
NOT_COUNTED = [
    {
        'chunks-impl-Chunks-step': ('chunks.rt', 'if self.spare == 0 {\n                self.state = State::Refused;', 'if self.spare == 0 {\n                self.state = self.state;'),
        'frames-parse_frame': ('frames.rt', '{ 126 } else { 0x1_0000 }', '{ 126 } else { 126 }'),
        'target-decode_query': ('target.rt', 'text.len() - at >= 3', 'text.len() - at > 3'),
    },
    {
        'frames-parse_frame': ('frames.rt', 'bytes[2] >= 0x80', 'bytes[2] > 0x80'),
    },
]

HARMLESS = [
    # The program does the same with these, and they pass.
    {
        'chars-token_end': ('chars.rt', '!is_token(bytes[at]) {\n            return at;\n        }\n        at += 1;\n    }\n    at\n', '!is_token(bytes[at]) {\n            return at;\n        }\n        at += 1;\n    }\n    bytes.len()\n'),
        'chars-lower': ('chars.rt', 'byte + 32', '32 + byte'),
        'chunks-impl-Chunks-step': ('chunks.rt', 'ChunkStep::Data(at, at + left as usize)', 'ChunkStep::Data(at, left as usize + at)'),
        'chunks-after': ('chunks.rt', 'size * 16 + digit as u64', 'digit as u64 + size * 16'),
        'frames-server_frame': ('frames.rt', '        return (head, 2);', '        return (head, 1 + 1);'),
        'target-next_pair': ('target.rt', 'Span { start: mark + 1, end }', 'Span { start: 1 + mark, end }'),
    },
    # So it does with these, but for write_size, which writes capitals. No contract forbids them. Yet the answers follow the code's own words, and are refused.
    {
        'chunks-write_size': ('chunks.rt', "b'a' + (digit - 10)", "b'A' + (digit - 10)"),
        'frames-parse_frame': ('frames.rt', 'length = length * 256 + bytes[at] as u64;', 'length = bytes[at] as u64 + 256 * length;'),
        'target-decode_percent': ('target.rt', '(Some(high), Some(low)) => out.push(high * 16 + low),', '(Some(high), Some(low)) => out.push(low + high * 16),'),
        # The next pair would start at the `&`, and an empty one is passed over.
        'target-next_pair': ('target.rt', 'Span { start: at, end }, Span { start: end, end }, next', 'Span { start: at, end }, Span { start: end, end }, end'),
    },
]
