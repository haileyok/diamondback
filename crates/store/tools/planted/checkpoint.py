"""Bugs for tools/rattle/plant.py: `tools/rattle/plant.py store crates/store/tools/planted/checkpoint.py`. Beside each is a value for which the changed function's own contract is
false. checkpoint_harmless.py has changes that are no bugs."""
F = "checkpoint.rt"
ROUNDS = [
    {
        # from = 1, time_ms = 2: the second field is 2.
        "checkpoint-impl-Writer-new": (F, "put_u64(&mut out, from);", "put_u64(&mut out, time_ms);"),
        # 4 bytes: 4 of them stay, and that isn't below 4.
        "checkpoint-impl-Writer-take": (F, "self.out.len() - self.out.len() % 4", "self.out.len() - self.out.len() % 8"),
        # Step 0 of any image with top = 1, base = 2.
        "checkpoint-impl-Writer-image": (F, "put_u64(out, image.top);\n            put_u64(out, image.base);", "put_u64(out, image.base);\n            put_u64(out, image.top);"),
        # Step 0 with one note and no deletion.
        "checkpoint-impl-Writer-outline": (F, "put_count(out, outline.notes.len());\n            put_count(out, outline.deletions.len());", "put_count(out, outline.deletions.len());\n            put_count(out, outline.notes.len());"),
        # One byte is left: the last word ends in ones.
        "checkpoint-impl-Writer-finish": (F, "self.out.resize(self.out.len().div_ceil(4) * 4, 0);", "self.out.resize(self.out.len().div_ceil(4) * 4, 1);"),
        # A count of 1.
        "checkpoint-put_count": (F, "put_u32(out, u32::try_from(count).unwrap_or(u32::MAX));", "put_u32(out, u32::try_from(count).unwrap_or(u32::MAX) ^ 1);"),
        # A key of 1,025 bytes, the longest that there is: its length is written as 1,024.
        "checkpoint-put_key": (F, "key.len().min(MAX_KEY) as u16", "key.len().min(MAX_KEY - 1) as u16"),
        # at = 1, key_at = 2.
        "checkpoint-put_copy": (F, "put_u64(out, copy.at);\n    put_u64(out, copy.key_at);", "put_u64(out, copy.key_at);\n    put_u64(out, copy.at);"),
        # The front of start 1 and time 2 gives (2, 1).
        "checkpoint-read_head": (F, "Some((from, time_ms))\n", "Some((time_ms, from))\n"),
        # A text that lacks one byte, filled up with a 1 and with the right sum behind it: it is no file, and is taken.
        "checkpoint-read": (F, "'zeros: for &byte in zeros {", "'zeros: for &byte in zeros.get(1..).unwrap_or(zeros) {"),
        # A key with rev = 1, sum = 2.
        "checkpoint-image": (F, "let rev = fields.u64()?;\n        let sum = fields.u64()?;\n        let value_length", "let sum = fields.u64()?;\n        let rev = fields.u64()?;\n        let value_length"),
        # A note with position 1, time 2.
        "checkpoint-outline": (F, "let position = fields.u64()?;\n        let time_ms = fields.u64()?;", "let time_ms = fields.u64()?;\n        let position = fields.u64()?;"),
        # 5 bytes: it says 4.
        "checkpoint-impl-Writer-len": (F, "self.out.len()\n    }\n\n    #[total]\n    pub fn is_empty", "self.out.len() & !3\n    }\n\n    #[total]\n    pub fn is_empty"),
    },
    {
        # Secret 1, both numbers 0: the sum is that of the magic's two words, and here it is 0.
        "checkpoint-impl-Writer-new": (F, "let sum = checksum(secret, &out);", "let sum = checksum(secret, &[]);"),
        # The bytes 1, 0, 0, 0 from state 0: the state is 1, and here it stays 0.
        "checkpoint-impl-Writer-take": (F, "self.sum.add(&taken);", "self.sum.add(&self.out);"),
        # Step 0 of an image with a head whose root isn't its commit.
        "checkpoint-impl-Writer-image": (F, "&head.data.to_bytes()", "&head.commit.to_bytes()"),
        # Step 0: the mark is that of an image.
        "checkpoint-impl-Writer-outline": (F, "put_u32(out, OUTLINE);", "put_u32(out, IMAGE);"),
        # Any: the last bit of the sum is another.
        "checkpoint-impl-Writer-finish": (F, "put_u64(&mut last, self.sum.finish());", "put_u64(&mut last, self.sum.finish() ^ 1);"),
        # An entry with length = 1 and at = 0.
        "checkpoint-put_key": (F, "put_u32(out, entry.length);", "put_u32(out, entry.at as u32);"),
        # key_length = 1.
        "checkpoint-put_copy": (F, "put_u16(out, copy.key_length);", "put_u16(out, copy.key_length & !1);"),
        # Secret 1, the front of start 1 and time 2: the sum of its first 16 bytes is lower by 2, so it is refused.
        "checkpoint-read_head": (F, "bytes.get(..HEAD - 8)?", "bytes.get(..HEAD - 16)?"),
        # A right file: the text without its last 4 bytes has another sum.
        "checkpoint-read": (F, "bytes.split_at(bytes.len() - 8)", "bytes.split_at(bytes.len() - 12)"),
        # A copy with block_length = 1.
        "checkpoint-image": (F, "copies.push((prefix, Copy { at, key_at, key_length, length: block_length, rev, sum }));", "copies.push((prefix, Copy { at, key_at, key_length, length: block_length & !1, rev, sum }));"),
        # A deletion at position 1.
        "checkpoint-outline": (F, "deletions.push((account, fields.u64()?));", "deletions.push((account, fields.u64()? & !1));"),
    },
    {
        # Step 1 of an image with 513 keys: it begins with entry 256.
        "checkpoint-impl-Writer-image": (F, "let mut i = step.saturating_mul(STEP);\n        while i < end {\n            if i < image", "let mut i = step.saturating_mul(STEP / 2);\n        while i < end {\n            if i < image"),
        # Step 0 with a deletion: the account is behind the position.
        "checkpoint-impl-Writer-outline": (F, "put_u32(out, account);\n                put_u64(out, position);", "put_u64(out, position);\n                put_u32(out, account);"),
        # Two keys: it gives an image with one.
        "checkpoint-image": (F, "for _ in 0..key_count {", "for _ in 0..key_count.min(1) {"),
        # Two notes: it gives an outline with one.
        "checkpoint-outline": (F, "for _ in 0..note_count {", "for _ in 0..note_count.min(1) {"),
        # A file's text with 4 more zeros and the right sum behind them: it is no file, and is taken.
        "checkpoint-read": (F, "fields.take(text.len() - fields.at())?", "fields.take((text.len() - fields.at()).min(3))?"),
        # A stamp of 1.
        "checkpoint-put_key": (F, "put_u64(out, *stamp);", "put_u64(out, *stamp & !1);"),
    },
    {
        # Step 0 of an image with 513 keys: it says that there is nothing more.
        "checkpoint-impl-Writer-image": (F, "end < all\n    }\n\n    /// Writes a part of the outline", "end + 1 < all\n    }\n\n    /// Writes a part of the outline"),
        # Step 0 of an outline with 513 notes writes all of them, and step 1 would write the last one again.
        "checkpoint-impl-Writer-outline": (F, "let end = step.saturating_add(1).saturating_mul(STEP).min(all);\n        let mut i = step.saturating_mul(STEP);\n        while i < end {\n            if i < outline", "let end = step.saturating_add(1).saturating_mul(STEP + 1).min(all);\n        let mut i = step.saturating_mul(STEP);\n        while i < end {\n            if i < outline"),
        # A DID of one byte.
        "checkpoint-image": (F, "fields.take(did_length as usize)?", "fields.take(did_length as usize & !1)?"),
        # A last event at position 1.
        "checkpoint-outline": (F, "1 => Some(fields.u64()?),", "1 => Some(fields.u64()? & !1),"),
    },
]
