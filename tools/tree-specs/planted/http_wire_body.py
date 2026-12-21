"""Bugs in body.rt of http_wire, each of which would take a part of the next request for the body or the other way around, or leave a connection waiting. For run.py and noticed.py here."""
# The rounds from this one on change the text of a condition, and with it the names of goals and facts.
CONDITIONS = 11
ROUNDS = [
    {
        # A request without a body would take all that follows for one.
        'body-impl-BodyReader-new': ('body.rt', 'Framing::Empty => BodyReader::Length(0)', 'Framing::Empty => BodyReader::Close'),
        # One byte of the next request goes to the body.
        'body-impl-BodyReader-part': ('body.rt', '*left -= (end - from) as u64;', '*left -= (end - from) as u64 - 1;'),
        'body-impl-BodyReader-may_end': ('body.rt', 'BodyReader::Length(0) => true,\n            _ => false,', 'BodyReader::Length(0) => true,\n            _ => true,'),
        'body-impl-BodyReader-left': ('body.rt', 'Some(*left)', 'Some(0)'),
    },
    {
        # A length above 4 GiB loses its upper half.
        'body-impl-BodyReader-new': ('body.rt', 'BodyReader::Length(length)', 'BodyReader::Length(length & 0xffff_ffff)'),
        # What isn't a body is taken for one that ended, and the rest for the next request.
        'body-impl-BodyReader-part': ('body.rt', 'ChunkStep::Refused => Part::Refused', 'ChunkStep::Refused => Part::Done'),
        # A body that was cut short looks whole.
        'body-impl-BodyReader-may_end': ('body.rt', 'BodyReader::Close | BodyReader::Length(0) => true', 'BodyReader::Close | BodyReader::Length(1) => true'),
        'body-impl-BodyReader-left': ('body.rt', '            _ => None,\n', '            _ => Some(0),\n'),
    },
    {
        'body-impl-BodyReader-new': ('body.rt', 'Framing::Close => BodyReader::Close', 'Framing::Close => BodyReader::Length(0)'),
        # The end of a chunked body is read again, as the next request's first bytes.
        'body-impl-BodyReader-part': ('body.rt', '                ChunkStep::Done(end) => {\n                    *at = end;', '                ChunkStep::Done(end) => {\n                    *at = end - 1;'),
        'body-impl-BodyReader-may_end': ('body.rt', 'BodyReader::Close | BodyReader::Length(0) => true', 'BodyReader::Length(0) => true'),
    },
    {
        'body-impl-BodyReader-new': ('body.rt', 'Chunks::new(BETWEEN)', 'Chunks::new(2 * BETWEEN)'),
        # What came behind the body in the same read is lost.
        'body-impl-BodyReader-part': ('body.rt', '                ChunkStep::Done(end) => {\n                    *at = end;', '                ChunkStep::Done(end) => {\n                    *at = end.max(bytes.len());'),
    },
    # The line with a chunk's size goes into the body.
    {'body-impl-BodyReader-part': ('body.rt', 'Part::Data(&bytes[start..end])', 'Part::Data(&bytes[from..end])')},
    # A chunk's data is read twice, the second time as what follows it.
    {'body-impl-BodyReader-part': ('body.rt', '*at = end;\n                    Part::Data(&bytes[start..end])', '*at = start;\n                    Part::Data(&bytes[start..end])')},
    # What came of a line is read again with the next bytes.
    {'body-impl-BodyReader-part': ('body.rt', 'ChunkStep::More => {\n                    *at = bytes.len();', 'ChunkStep::More => {\n                    *at = from;')},
    # The end of a body with a length is never said.
    {'body-impl-BodyReader-part': ('body.rt', 'return Part::Done;', 'return Part::More;')},
    # A body whose rest is still to come has ended, and that rest is the next request.
    {'body-impl-BodyReader-part': ('body.rt', 'return Part::More;\n                }\n                let here', 'return Part::Done;\n                }\n                let here')},
    {'body-impl-BodyReader-part': ('body.rt', 'return Part::More;\n                }\n                *at = bytes.len();', 'return Part::Done;\n                }\n                *at = bytes.len();')},
    # The last byte that came of a body without a length is lost.
    {'body-impl-BodyReader-part': ('body.rt', 'Part::Data(&bytes[from..])', 'Part::Data(&bytes[from..bytes.len() - 1])')},
    # ---- In conditions
    # A body ends one byte too early.
    {'body-impl-BodyReader-part': ('body.rt', 'if *left == 0 {', 'if *left <= 1 {')},
]
NOT_COUNTED = []
HARMLESS = [
    {
        'body-impl-BodyReader-new': ('body.rt', 'Chunks::new(BETWEEN)', 'Chunks::new(4096 + 4096)'),
        'body-impl-BodyReader-part': ('body.rt', 'if *left > here as u64 {', 'if *left >= here as u64 {'),
        'body-impl-BodyReader-may_end': ('body.rt', 'BodyReader::Close | BodyReader::Length(0) => true', 'BodyReader::Length(0) | BodyReader::Close => true'),
        'body-impl-BodyReader-left': ('body.rt', 'Some(*left)', 'Some(*left + 0)'),
    },
    # antt refuses the five from here on, whose proof has another shape.
    {'body-impl-BodyReader-part': ('body.rt', '{ from + *left as usize }', '{ *left as usize + from }')},
    {'body-impl-BodyReader-part': ('body.rt', '*left -= (end - from) as u64;', '*left = *left + from as u64 - end as u64;')},
    {'body-impl-BodyReader-part': ('body.rt', 'Part::Data(&bytes[start..end])', 'Part::Data(&bytes[..end][start..])')},
    {'body-impl-BodyReader-part': ('body.rt', 'if *left == 0 {', 'if *left < 1 {')},
    {'body-impl-BodyReader-part': ('body.rt', '*at = bytes.len();\n                Part::Data(&bytes[from..])', '*at = bytes.len();\n                Part::Data(&bytes[from..*at])')},
]
