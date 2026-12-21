"""The bugs that the proofs of http_wire's head.rt were tried on, for run.py here. http_wire.py has those of the crate's other files."""


def at(function, *bugs):
    """The bugs of one function: the text that is there, and what stands there instead"""
    return {f"head-{function}": [("head.rt", old, new) for old, new in bugs]}


def rounds(*functions):
    """One bug of each function in each round"""
    all_of = {name: bugs for it in functions for name, bugs in it.items()}
    return [{name: bugs[number] for name, bugs in all_of.items() if number < len(bugs)} for number in range(max(map(len, all_of.values())))]


HEAD = "    RequestStart::Whole(RequestHead {\n        size,\n        method,\n        name: Span { start: 0, end: name_end },\n        target,\n        minor,\n"
ANSWER = "ResponseStart::Whole(ResponseHead { size, status, minor, fields, framing, keeps_alive })"

VALUES = rounds(
    at("has_crlf", ("Some(bytes[at + 1] == b'\\n')", "Some(bytes[at + 1] == b'\\r')"), ("        return Some(false);\n    }\n    if bytes.len() - at < 2", "        return Some(true);\n    }\n    if bytes.len() - at < 2")),
    at("read_line", ("Line::Field(field, line_end + 2)", "Line::Field(field, line_end + 1)"), ("Some(true) => Line::Last(at + 2)", "Some(true) => Line::Last(at + 1)"),
        ("name: Span { start: at, end: name_end }", "name: Span { start: at, end: line_end }"), ("value: Span { start, end } };", "value: Span { start, end: line_end } };"),
        ("            Some(false) => Line::Refused(Refusal::Field),\n            Some(true) => Line::Last", "            Some(false) => Line::More,\n            Some(true) => Line::Last")),
    at("read_fields", ("Fields::Whole(fields, end)", "Fields::Whole(fields, at)"), ("return Fields::Refused(Refusal::TooLarge)", "return Fields::More"), ("Line::More => return Fields::More", "Line::More => return Fields::Refused(Refusal::Field)")),
    at("read_version", ("b'0' => Ok(0)", "b'0' => Ok(1)"), ("        _ => Err(Refusal::Version),", "        _ => Ok(1),")),
    at("read_length", ("let mut number: u64 = 0;", "let mut number: u64 = 1;"), ("number = number * 10 + (text[at] - b'0') as u64;", "number = number * 10 + (text[at] - b'0') as u64 / 2;"),
        ("number = number * 10 + (text[at] - b'0') as u64;", "number = number * 9 + (text[at] - b'0') as u64;")),
    at("one_more", ("{ 1 } else { 2 }", "{ 2 } else { 1 }"), ("{ 1 } else { 2 }", "{ 1 } else { 3 }")),
    at("is_valid_host", ("            return false;\n        }\n    }\n    true", "            return true;\n        }\n    }\n    true")),
    at("read_connection", ("facts.closes = true;", "facts.closes = false;"), ("facts.may_upgrade = true;", "facts.keeps = true;"), ("trimmed_end(list, start, end)]", "end]")),
    at("read_field", ("facts.length = read_length(value);", "facts.length = read_length(name);"), ("facts.host_is_bad = !is_valid_host(value);", "facts.host_is_bad = is_valid_host(value);"),
        ("facts.lengths = one_more(facts.lengths);", "facts.lengths = one_more(facts.hosts);"), ("                facts.expects_else = true;", "                facts.expects_else = false;"),
        ("facts.codings = one_more(facts.codings);", "facts.codings = 1;")),
    at("read_facts", ("        codings: 0,", "        codings: 1,"), ("&bytes[field.value.start..field.value.end], &mut facts", "name, &mut facts"), ("        to_websocket: false,\n    };", "        to_websocket: true,\n    };")),
    at("read_framing", ("return Ok(Some(Framing::Chunked));", "return Ok(Some(Framing::Length(0)));"), ("Some(length) => Ok(Some(Framing::Length(length)))", "Some(length) => Ok(Some(Framing::Length(length / 2)))"),
        ("return Err(Refusal::Coding);", "return Ok(Some(Framing::Chunked));")),
    at("read_method", ("        Method::Put\n", "        Method::Post\n"), ("        Method::Other\n    }\n}", "        Method::Get\n    }\n}")),
    at("may_end", ("        at += 1;\n    }\n    false\n}\n\n/// What", "        at += 2;\n    }\n    false\n}\n\n/// What"), ("    let mut at = from;\n    while at < bytes.len() {\n        if bytes[at] == b'\\n'", "    let mut at = bytes.len() / 2 + from / 2;\n    while at < bytes.len() {\n        if bytes[at] == b'\\n'")),
    at("too_short", ("{ RequestStart::Refused(Refusal::TooLarge) } else { RequestStart::More }", "{ RequestStart::More } else { RequestStart::Refused(Refusal::TooLarge) }")),
    at("within", ("&bytes[..limits.bytes]", "&bytes[..limits.bytes - 1]"), ("&bytes[..limits.bytes]", "&bytes[bytes.len() - limits.bytes..]")),
    at("parse_request",
        ("name: Span { start: 0, end: name_end }", "name: Span { start: 1, end: name_end }"),
        (HEAD, HEAD.replace("size,", "size: target.end,")),
        ("Ok(None) => Framing::Empty,", "Ok(None) => Framing::Length(0),"),
        ("Ok(None) => Framing::Empty,\n        Err(refusal) => return RequestStart::Refused(refusal),", "Ok(None) => Framing::Empty,\n        Err(refusal) => return RequestStart::More,"),
        ("return RequestStart::Refused(Refusal::Host);", "return RequestStart::More;"),
        ("read_fields(bytes, target.end + 11, limits.fields)", "read_fields(bytes, target.end + 11, limits.bytes)"),
        ("read_fields(bytes, target.end + 11, limits.fields)", "read_fields(bytes, target.end + 10, limits.fields)"),
        ("Fields::Whole(fields, size) => (fields, size),\n    };\n    let facts = read_facts(bytes, &fields);\n    let framing = match read_framing(&facts, minor) {\n        Ok(Some(framing)) => framing,\n        Ok(None) => Framing::Empty,",
         "Fields::Whole(fields, size) => (fields, size),\n    };\n    let facts = read_facts(bytes, &fields);\n    let framing = match read_framing(&facts, 1) {\n        Ok(Some(framing)) => framing,\n        Ok(None) => Framing::Empty,"),
        ("read_method(&bytes[..name_end])", "read_method(&bytes[..name_end - 1])"),
        (HEAD, HEAD.replace("minor,", "minor: 1,")),
        (HEAD, HEAD.replace("target,", "target: Span { start: 0, end: target.end },"))),
    at("is_bodiless"),
    at("parse_response",
        ("Ok(None) => Framing::Close,", "Ok(None) => Framing::Empty,"),
        ("(bytes[10] - b'0') as u16 * 10", "(bytes[10] - b'0') as u16 * 11"),
        ("{ Framing::Empty } else { framing }", "{ Framing::Length(0) } else { framing }"),
        ("read_fields(bytes, line_end + 2, limits.fields)", "read_fields(bytes, line_end + 1, limits.fields)"),
        ("read_fields(bytes, line_end + 2, limits.fields)", "read_fields(bytes, line_end + 2, limits.bytes)"),
        (ANSWER, ANSWER.replace("size,", "size: line_end,")),
        (ANSWER, ANSWER.replace("keeps_alive", "keeps_alive: !facts.closes")),
        ("Ok(None) => Framing::Close,\n        Err(refusal) => return ResponseStart::Refused(refusal),", "Ok(None) => Framing::Close,\n        Err(refusal) => return ResponseStart::More,"),
        ("        ResponseStart::Refused(Refusal::TooLarge)\n    } else {\n        ResponseStart::More", "        ResponseStart::More\n    } else {\n        ResponseStart::Refused(Refusal::TooLarge)"),
        ("        Some(false) => return ResponseStart::Refused(Refusal::Line),", "        Some(false) => return ResponseStart::More,"),
        (ANSWER, ANSWER.replace("status,", "status: 200,")),
        ("value_end(bytes, 12)", "value_end(bytes, 13)")),
)

# These change the text of a condition, and with it the names of goals and facts.
CONDITIONS = len(VALUES)
ROUNDS = VALUES + rounds(
    at("has_crlf", ("bytes.len() - at < 2", "bytes.len() - at < 3")),
    at("read_line", ("name_end == at || bytes[name_end] != b':'", "name_end == at || bytes[name_end] != b';'")),
    at("read_fields", ("fields.len() >= most", "fields.len() > most")),
    at("read_version", ("bytes[at + 6] == b'.'", "bytes[at + 6] == b','"), ("bytes[at + 5] != b'1'", "bytes[at + 5] != b'2'")),
    at("is_digit", ("byte <= b'9'", "byte < b'9'"), ("b'0' <= byte", "b'/' <= byte")),
    at("read_length", ("text.len() > 15", "text.len() > 16"), ("text[0] == b'0' && text.len() > 1", "text[0] == b'0' && text.len() > 2")),
    at("one_more", ("count == 0", "count == 1")),
    at("read_connection", ('b"close"', 'b"clone"'), ("list[end] != b','", "list[end] != b';'")),
    at("read_field", ("        14 => if", "        15 => if"), ('same_name(value, b"chunked")', 'same_name(value, b"chunk")')),
    at("read_framing", ("facts.lengths > 1", "facts.lengths > 2"), ("facts.lengths > 0 || minor == 0", "facts.lengths > 0 || minor == 1"), ("facts.codings > 1 || !facts.is_chunked", "!facts.is_chunked")),
    at("read_method", ('b"PATCH"', 'b"PITCH"')),
    at("may_end", ("bytes[at - 2] == b'\\n')", "bytes[at - 2] == b'\\r')")),
    at("too_short", ("size >= limits.bytes", "size > limits.bytes")),
    at("within", ("if bytes.len() > limits.bytes { &", "if bytes.len() > limits.bytes + 1 { &")),
    at("parse_request",
        ("facts.hosts > 1", "facts.hosts > 2"), ("facts.expects && minor == 1 &&", "facts.expects &&"), ("(minor == 1 || facts.keeps),", "(minor == 0 || facts.keeps),"),
        ("bytes[target.end + 10] != b'\\n'", "bytes[target.end + 10] != b'\\r'"), ("target.end - target.start != 1", "target.end - target.start != 2"),
        ("method == Method::Get,", "method == Method::Post,"), ("if facts.expects_else {", "if facts.expects {")),
    at("is_bodiless", ("status == 204", "status == 205"), ("status < 200", "status <= 200")),
    at("parse_response",
        ("to_head || is_bodiless(status)", "to_head && is_bodiless(status)"), ("bytes[9] == b'0'", "bytes[9] == b'1'"), ("bytes[12] != b'\\r'", "bytes[12] != b'\\n'"),
        ("framing != Framing::Close;", "framing != Framing::Empty;"), ("bytes.len() >= limits.bytes {\n        Resp", "bytes.len() > limits.bytes {\n        Resp"),
        ("&& is_digit(bytes[11]);", "&& is_digit(bytes[10]);")),
)

# After these the program does what it did. Where one is refused, as most are, the proof has lost the shape that it expects: so "refused" alone doesn't say of a bug that the
# contract catches it. The tests in tools/net/tests/wire.rs fail with each bug above but the `{ 3 }` in `one_more`, which nobody sees outside of the parser.
HARMLESS = rounds(
    at("read_line", ("Line::Field(field, line_end + 2)", "Line::Field(field, 2 + line_end)")),
    at("read_length", ("number = number * 10 + (text[at] - b'0') as u64;", "number = (text[at] - b'0') as u64 + 10 * number;")),
    at("read_facts", ("&bytes[field.value.start..field.value.end], &mut facts", "&bytes[field.value.start..][..field.value.end - field.value.start], &mut facts")),
    at("parse_request", ("name: Span { start: 0, end: name_end }", "name: Span { start: 1 - 1, end: name_end }"), ("read_fields(bytes, target.end + 11, limits.fields)", "read_fields(bytes, 11 + target.end, limits.fields)"),
        # This says "more" where it might refuse one byte earlier, and the contract leaves that open. So does the next with `14`.
        ("bytes.len() - target.end < 11", "bytes.len() - target.end < 12")),
    at("parse_response", ("read_fields(bytes, line_end + 2, limits.fields)", "read_fields(bytes, 2 + line_end, limits.fields)"), ("(bytes[10] - b'0') as u16 * 10", "10 * (bytes[10] - b'0') as u16"), ("bytes.len() < 13", "bytes.len() < 14")),
)
