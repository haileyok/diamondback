"""Changes that are no bugs, beside checkpoint.py: `tools/rattle/plant.py store crates/store/tools/planted/checkpoint_harmless.py`. Each function still does what its contract says, and
where it does something else than before, no contract speaks of it."""
F = "checkpoint.rt"
ROUNDS = [
    {
        "checkpoint-impl-Writer-new": (F, "let mut out = Vec::new();\n        put_u64(&mut out, MAGIC);", "let mut out = Vec::with_capacity(HEAD);\n        put_u64(&mut out, MAGIC);"),
        "checkpoint-impl-Writer-take": (F, "self.out.len() - self.out.len() % 4", "self.out.len() / 4 * 4"),
        "checkpoint-impl-Writer-image": (F, "i += 1;\n        }\n        end < all\n    }\n\n    /// Writes a part of the outline", "i = 1 + i;\n        }\n        end < all\n    }\n\n    /// Writes a part of the outline"),
        "checkpoint-impl-Writer-outline": (F, "outline.notes.len().saturating_add(outline.deletions.len())", "outline.deletions.len().saturating_add(outline.notes.len())"),
        "checkpoint-impl-Writer-finish": (F, "self.out.len().div_ceil(4) * 4", "4 * self.out.len().div_ceil(4)"),
        # A count of 2^32 or more would be written as another number either way.
        "checkpoint-put_count": (F, "unwrap_or(u32::MAX)", "unwrap_or(0)"),
        # No key is as long.
        "checkpoint-put_key": (F, "key.len().min(MAX_KEY) as u16", "key.len().min(MAX_KEY + 1) as u16"),
        "checkpoint-put_copy": (F, "let (prefix, copy) = copy;", "let prefix = &copy.0;\n    let copy = &copy.1;"),
        "checkpoint-read_head": (F, "    Some((from, time_ms))\n", "    let found = (from, time_ms);\n    Some(found)\n"),
        "checkpoint-read": (F, "let mut images = Vec::new();", "let mut images = Vec::with_capacity(1);"),
        # Less room than there are entries, and the vector grows.
        "checkpoint-image": (F, "room(key_count, KEY, fields, length)", "room(key_count, 2 * KEY, fields, length)"),
        "checkpoint-outline": (F, "let mut notes = room(note_count, NOTE, fields, length);", "let mut notes = Vec::new();"),
        "checkpoint-room": (F, "(count as usize).min(length.saturating_sub(fields.at()) / least)", "(length.saturating_sub(fields.at()) / least).min(count as usize)"),
    },
    {
        "checkpoint-impl-Writer-image": (F, "image.keys.len().saturating_add(image.copies.len())", "image.copies.len().saturating_add(image.keys.len())"),
        "checkpoint-impl-Writer-outline": (F, "i += 1;\n        }\n        end < all\n    }\n\n    /// The last bytes", "i = 1 + i;\n        }\n        end < all\n    }\n\n    /// The last bytes"),
        "checkpoint-image": (F, "keys.push((key, stamp, Entry { at, length: value_length, rev, sum }));", "keys.push((key, stamp, Entry { sum, rev, length: value_length, at }));"),
        "checkpoint-outline": (F, "deletions.push((account, fields.u64()?));", "let position = fields.u64()?;\n        deletions.push((account, position));"),
        "checkpoint-read": (F, "let (from, _) = read_head(secret, text)?;", "let from = read_head(secret, text)?.0;"),
    },
]
