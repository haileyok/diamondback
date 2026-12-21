"""A sample of the bugs that were planted in batch.rt, checkpoint.rt, events.rt, fields.rt, group.rt, pen.rt, sum.rt, table.rt and walk.rt before anybody looked for values. Of all 249, sorted by file,
function, old and new text and then shuffled by Python's `random.Random(20261219).shuffle`, these are the first 20. Beside each is a value for which the changed function's own contract
is false, or why there is none. The others weren't looked at like this. One of the 20 isn't here, as it was no bug and has become part of the code: `#[total]` for `Feed::forget`."""
ROUNDS = [
    {
        # An event with one more byte behind it. No test noticed it, and now one does.
        "batch-event": ("batch.rt", 'sum_of_event(secret, place, &bytes) != sum || !fields.is_done()', 'sum_of_event(secret, place, &bytes) != sum'),
        # count = 2: it goes on behind the first of the two bytes.
        "fields-impl-Fields-a-take": ("fields.rt", 'self.at += count;', 'self.at += count / 2;'),
        # Any outline: `room` asks for a least size above 0, and divides by it.
        "checkpoint-outline": ("checkpoint.rt", 'room(deletion_count, DELETION, fields, length)', 'room(deletion_count, 0, fields, length)'),
        # random = 0: the secret is 2, and its ninth power would be 1, which the type's invariant doesn't allow.
        "sum-impl-Secret-new": ("sum.rt", 'while i < 9 {', 'while i < 8 {'),
        # A whole group that starts at the next page.
        "group-is_group_behind": ("group.rt", 'header(position + page as u64, here)', 'header(position + at as u64, here)'),
        # A single note, and a place in front of it: the search never ends. Nor do the tests, and that isn't counted as noticed.
        "events-impl-Notes-behind": ("events.rt", '                high = middle;\n', '                high = middle + 1;\n'),
        # No bug: what was read never ends behind the end. The contract is true, and nothing notices it.
        "checkpoint-room": ("checkpoint.rt", 'length.saturating_sub(fields.at())', '(length - fields.at())'),
        # Any 40 bytes: only 36 of them are taken.
        "table-take_copy": ("table.rt", '    let page = take_u32(rest)?;\n', '    let page = length;\n'),
        # [0, 0, 0, 1], which would be 0.
        "sum-word": ("sum.rt", 'bytes[at + 3]])', 'bytes[at + 2]])'),
        # A group with one changed byte.
        "group-read": ("group.rt", 'if sum_of(secret, group) != u64_at(bytes, 24) {\n        return None;\n    }\n', ''),
        # [1, 0, 0, 0], which is 1.
        "fields-impl-Fields-a-u32": ("fields.rt", 'u32::from_le_bytes(*', 'u32::from_be_bytes(*'),
        # Always, as 1 isn't 0. Not noticed: positions begin far above 1.
        "pen-impl-Synced-nothing": ("pen.rt", 'Synced { at: 0 }', 'Synced { at: 1 }'),
        # A file without a group, in front of another one.
        "walk-impl-Walk-a-finished": ("walk.rt", 'recover_finished(self.secret, next.first, self.file.first, bytes)', 'recover_finished(self.secret, self.file.first, self.file.first, bytes)'),
        # The contract says only that the regions fit, and that is true. But with less than `HEADER` bytes `split_at` panics. Not noticed: whoever calls it has exactly as many.
        "table-read_header": ("table.rt", '    if bytes.len() != HEADER {\n        return None;\n    }\n', ''),
        # A page with one changed byte.
        "table-impl-Seal-open": ("table.rt", '        if take_u64(&mut sum)? != self.sum(at, content) {\n            return None;\n        }\n', ''),
        # The contract doesn't say which place it is. But for a piece far behind the last one a number would go below 0.
        "table-impl-Regions-piece_page": ("table.rt", '        if piece >= self.piece_count() {\n            return None;\n        }\n', ''),
        # A clean mark from before the end of the log. No test noticed it, and now one does.
        "pen-impl-Pen-left": ("pen.rt", 'if mark.is_clean && mark.synced.position() == ended.end() { Ok(Pen { file: *ended.file(), at: ended.end() }) }', 'if mark.is_clean { Ok(Pen { file: *ended.file(), at: mark.synced.position() }) }'),
        # n = 1.
        "fields-put_u64": ("fields.rt", 'ensures { out.new ≡ out.old ++ little 8 n }\n{\n    out.extend_from_slice(&n.to_le_bytes());', 'ensures { out.new ≡ out.old ++ little 8 n }\n{\n    out.extend_from_slice(&n.to_be_bytes());'),
    },
    {
        # An event with another number than the one of its place.
        "batch-event": ("batch.rt", '    if bytes.get(seq_at..end)? != here.as_slice() {\n        return None;\n    }\n', ''),
    },
]
