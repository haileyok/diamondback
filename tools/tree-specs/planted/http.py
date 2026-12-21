"""Bugs in what crates/http has to do right around the parsers of http_wire: to show them the bytes of a connection in their order and each once, to go on where they say, and to read what
stands behind a body as the next request, and nothing else. And, further down, in how a connection ends whose answer was cut. It has no contracts, so this is for noticed.py only, which says whether a test under rustc catches them. The names on the left are the
files and functions."""
CONDITIONS = 100
ROUNDS = [
    # ---- Bytes that come, event_loop.rt. How they are put together is http_wire's (http_wire_inbox.py), and here is what it is told.
    # A byte is lost where a read had more than could be used.
    {'event_loop-use_input': ('event_loop.rt', 'inbox.keep(new, used);', 'inbox.keep(new, used + 1);')},
    # All of a read comes again.
    {'event_loop-use_input': ('event_loop.rt', 'inbox.keep(new, used);', 'inbox.keep(new, 0);')},
    # What is left over of a read is lost, if nothing was before.
    {'event_loop-use_input': ('event_loop.rt', 'inbox.keep(new, used);', 'inbox.keep(&[], used);')},
    # New bytes are lost if some wait.
    {'event_loop-use_input': ('event_loop.rt', 'inbox.show(new);', 'inbox.show(if inbox.is_empty() { new } else { &[] });')},
    # What waits is forgotten.
    {'event_loop-use_input': ('event_loop.rt', '        connection.inbox = inbox;\n', '')},
    # ---- Where a body begins and ends
    # A request's last byte is read as the first of its body, or of the next request.
    {'serving-start_request': ('serving.rt', '*at += request.size;', '*at += request.size - 1;')},
    {'serving-start_request': ('serving.rt', '*at += request.size;', '*at += request.size + 1;')},
    # Its body is the next request.
    {'serving-admit': ('serving.rt', 'if !has_body {', 'if !has_body || framing == Framing::Chunked {')},
    {'serving-answer_early': ('serving.rt', 'if framing != Framing::Empty {', 'if false {')},
    {'serving-answer_early': ('serving.rt', '            _ => false,\n        };\n        if is_short {\n            if framing != Framing::Empty {', '            _ => true,\n        };\n        if is_short {\n            if let Framing::Length(_) = framing {')},
    # What isn't a body, or is too long, and what follows it, are read as requests.
    {'connection-take_parts': ('connection.rt', 'Part::Refused => return Taken::Refused', 'Part::Refused => return Taken::Done')},
    {'serving-break_body': ('serving.rt', 'let head = connection.head.take();\n        connection.keeps_alive = false;', 'let head = connection.head.take();')},
    {'serving-refuse': ('serving.rt', 'connection.keeps_alive = false;\n        connection.drop_body(ClientError::Broken);\n        connection.head = None;', 'connection.drop_body(ClientError::Broken);\n        connection.head = None;')},
    # ---- The pieces
    # A piece that fills the pipe is lost, or comes twice.
    {'connection-take_parts': ('connection.rt', 'gathered.extend_from_slice(piece);', 'gathered.splice(0..0, piece.iter().copied());')},
    {'body-push': ('body.rt', '        queue.add(bytes);\n        if queue.size < FULL {', '        if queue.size + bytes.len() >= FULL { queue.writer_waits = true; return Room::Full; }\n        queue.add(bytes);\n        if queue.size < FULL {')},
    # A body whose last byte filled the pipe never ends.
    {'connection-take_parts': ('connection.rt', 'if taking.reader.left() != Some(0) {', 'if true {')},
    # What came before the pipe was full comes again.
    {'event_loop-use_body': ('event_loop.rt', '        match taken {\n            Taken::More | Taken::Full => Step::Wait,', '        if taken == Taken::Full { *at = 0; }\n        match taken {\n            Taken::More | Taken::Full => Step::Wait,')},
    # ---- The answers of others, upstream.rt
    {'upstream-start_response': ('upstream.rt', '*at += head.size;', '*at += head.size - 1;')},
    # A response that ended with the connection counts as whole.
    {'upstream-end_upstream': ('upstream.rt', 'may_end()', 'left().is_none()')},
    # ---- The reset that says that an answer was cut, and what was sent before it, serving.rt
    # It comes at once, and takes whole answers along.
    {'event_loop-progress': ('event_loop.rt', 'if connection.ends_by_closing { self.reset_when_taken(connection) }', 'if connection.ends_by_closing { false }')},
    # What was sent isn't all counted, so it comes too early.
    {'serving-send_now': ('serving.rt', '            connection.sent += sent as u64;\n', '')},
    {'event_loop-progress': ('event_loop.rt', '                connection.sent += sent;\n', '')},
    # A client that has said that it sends no more gets it at once.
    {'event_loop-end_input': ('event_loop.rt', 'Stage::Lingering => connection.ends_by_closing,', 'Stage::Lingering => false,')},
    # Whoever takes nothing keeps its place for ever. Whoever goes on sending and takes everything is reset late. Whoever's kernel takes nothing for 5 s is reset, though it reads all the time.
    {'serving-reset_when_taken': ('serving.rt', 'left > 0 && self.now < connection.began + LINGER_IN_ALL', 'left > 0')},
    {'serving-linger_on': ('serving.rt', 'if !connection.ends_by_closing {', 'if true {')},
    {'serving-reset_when_taken': ('serving.rt', 'self.now < connection.began + LINGER_IN_ALL', 'self.now < (connection.moved_at + LINGER).min(connection.began + LINGER_IN_ALL)')},
    # What the kernel holds for it doesn't count.
    {'connection-memory': ('connection.rt', 'if is_unread || self.stage == Stage::Lingering && self.ends_by_closing {', 'if is_unread {')},
    # It ends by a plain end, so the cut answer looks whole.
    {'serving-reset_when_taken': ('serving.rt', 'connection.stage = Stage::Lingering;\n            connection.begin_transfer(self.now);\n', 'connection.stage = Stage::Lingering;\n            connection.begin_transfer(self.now);\n            connection.ends_by_closing = false;\n')},
    # ---- What takes a rare state to show
    # A single byte that is left over is lost.
    {'event_loop-use_input': ('event_loop.rt', '        inbox.keep(new, used);', '        let used = if used + 1 == bytes.len() { bytes.len() } else { used };\n        inbox.keep(new, used);')},
    # The rest of a body that a handler has dropped is the next request.
    {'serving-forget_body': ('serving.rt', 'pub fn forget_body(&mut self, connection: &mut Connection) {', 'pub fn forget_body(&mut self, connection: &mut Connection) {\n        connection.incoming = None;')},
    # A client that asked first and was refused sends its next request instead of the body, and that is taken for the body.
    {'serving-answer_early': ('serving.rt', '(length <= UNWANTED && !waits)', '(length <= UNWANTED)')},
    # The answer to a HEAD announces a body and has none, so the next answer is taken for it.
    {'upstream-start_response': ('upstream.rt', 'parse_response(rest, &LIMITS, connection.to_head)', 'parse_response(rest, &LIMITS, false)')},
    # What came behind an answer is the answer to the next request, which may be another visitor's.
    {'event_loop-use_bytes': ('event_loop.rt', 'Stage::Idle => Step::Close,', 'Stage::Idle => Step::Wait,')},
]
NOT_COUNTED = []
HARMLESS = [
    {'serving-reset_when_taken': ('serving.rt', 'connection.deadline = self.now + 1000;\n        left', 'connection.deadline = self.now + 500;\n        left')},
    {'serving-reset_when_taken': ('serving.rt', '            connection.drop_body(ClientError::Broken);\n            connection.inbox', '            connection.inbox')},
    {'event_loop-use_input': ('event_loop.rt', 'inbox.keep(new, used);', 'inbox.keep(&new[..], used);')},
    {'event_loop-use_input': ('event_loop.rt', 'if bytes.is_empty() {', 'if new.is_empty() && bytes.is_empty() {')},
]
