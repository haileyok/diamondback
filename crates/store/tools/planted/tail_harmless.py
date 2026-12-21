"""Changes that are no bugs, beside tail.py: `tools/rattle/plant.py store crates/store/tools/planted/tail_harmless.py --only`. Each function still does what its contract says. Those that are alone
change a name or an order for which an answer in proofs/ asks, and the error there would hide the others of their round."""
F, A = "tail.rt", "apply.rt"
SELF = "    {\n        self."
ROUNDS = [
    {
        "tail-impl-Map-new": (F, "Map { keys: BTreeMap::new(), copies: BTreeMap::new(), from: u64::MAX, last: 0, size: 0 }", "Map { size: 0, last: 0, from: u64::MAX, copies: BTreeMap::new(), keys: BTreeMap::new() }"),
        "tail-impl-Map-is_empty": (F, "self.keys.is_empty() && self.copies.is_empty()", "self.copies.is_empty() && self.keys.is_empty()"),
        "tail-impl-Map-size": (F, SELF + "size\n", "    {\n        let size = self.size;\n        size\n"),
        "tail-impl-Map-from": (F, SELF + "from\n", "    {\n        let from = self.from;\n        from\n"),
        "tail-impl-Map-last": (F, SELF + "last\n", "    {\n        let last = self.last;\n        last\n"),
        "tail-impl-Map-begin": (F, "self.from.min(start)", "start.min(self.from)"),
        "tail-impl-Map-add_copy": (F, "        self.size = self.size.saturating_add(COPY_COST);\n        self.copies.insert((prefix, copy.at, copy.key_at), (copy.length, copy.key_length, copy.rev, copy.sum));\n",
                                   "        self.copies.insert((prefix, copy.at, copy.key_at), (copy.length, copy.key_length, copy.rev, copy.sum));\n        self.size = self.size.saturating_add(COPY_COST);\n"),
        "tail-impl-Map-take_from": (F, "out.push((key.clone(), entry));", "let one = (key.clone(), entry);\n                    out.push(one);", 0),
        "tail-impl-Map-last_copy": (F, "Some(Copy { at, key_at, key_length, length, rev, sum })", "let copy = Copy { sum, rev, length, key_length, key_at, at };\n        Some(copy)"),
        "tail-impl-Map-forget": (F, "*at >= position", "position <= *at"),
        "tail-impl-Map-newest": (F, "all.push((key.clone(), versions.stamp, versions.newest));", "let entry = versions.newest;\n            all.push((key.clone(), versions.stamp, entry));"),
        "tail-impl-Map-copies": (F, "Vec::with_capacity(self.copies.len())", "Vec::new()"),
        "apply-in_part": (A, "Vec::with_capacity(key.len() + 1)", "Vec::new()"),
        "apply-in_rows": (A, "in_part(ROW, key)", "in_part(0, key)"),
        "apply-in_records": (A, "in_part(RECORD, key)", "in_part(1, key)"),
        "apply-head": (A, "Head { commit: cid(commit), rev: Tid::from_u64(rev), data: cid(root) }", "Head { data: cid(root), rev: Tid::from_u64(rev), commit: cid(commit) }"),
        "apply-commit": (A, "        let mut key = change.key;\n        key.insert(0, RECORD);\n", "        let key = in_records(&change.key);\n"),
        # `put` says itself what the last batch is, and no entry asks for `from`.
        "apply-row": (A, "    tail.begin(start, end);\n    let at = if at == 0 { 0 } else { start.saturating_add(u64::from(at)) };\n    tail.put(in_rows(key), end, Entry { at, length, rev: 0, sum });\n",
                      "    let at = if at == 0 { 0 } else { start.saturating_add(u64::from(at)) };\n    tail.put(in_rows(key), end, Entry { at, length, rev: 0, sum });\n    tail.begin(start, end);\n"),
    },
    {
        "tail-impl-Map-take_from": (F, "if out.len() >= count {", "if count <= out.len() {", 0),
        "tail-impl-Map-last_copy": (F, "if at < version =>", "if version > at =>"),
        "tail-impl-Map-forget": (F, "let stays = versions.stamp > position;", "let stays = position < versions.stamp;"),
        "tail-add_older": (F, "if older.is_empty() {", "if older.len() == 0 {"),
        "tail-room": (F, "if count < 2 {", "if count <= 1 {"),
        "tail-impl-Map-newest": (F, "Vec::with_capacity(self.keys.len())", "Vec::new()"),
        "tail-impl-Map-copies": (F, "all.push((prefix, Copy { at, key_at, key_length, length, rev, sum }));", "let copy = Copy { sum, rev, length, key_length, key_at, at };\n            all.push((prefix, copy));"),
        "apply-in_part": (A, "whole.extend_from_slice(key);", "whole.extend_from_slice(&key[..]);"),
        "apply-commit": (A, "Copy { at, key_at: 0, key_length: 0, length: block.length, rev, sum: block.sum }", "Copy { sum: block.sum, rev, length: block.length, key_length: 0, key_at: 0, at }"),
        "apply-row": (A, "if at == 0 { 0 } else { start.saturating_add(u64::from(at)) }", "if at != 0 { start.saturating_add(u64::from(at)) } else { 0 }"),
    },
    {
        # Its `from` and `last` are the same whether they are set before the entries or after them.
        "tail-impl-Map-again": (F, "        map.begin(from, last);\n        'keys: for (key, stamp, entry) in keys {\n            map.put(key, stamp, entry);\n        }\n        'copies: for (prefix, copy) in copies {\n            map.add_copy(prefix, copy);\n        }\n",
                                "        'keys: for (key, stamp, entry) in keys {\n            map.put(key, stamp, entry);\n        }\n        'copies: for (prefix, copy) in copies {\n            map.add_copy(prefix, copy);\n        }\n        map.begin(from, last);\n"),
    },
    {
        "tail-impl-Map-put": (F, "self.last = self.last.max(stamp);", "self.last = stamp.max(self.last);"),
    },
    {
        "tail-impl-Map-get": (F, "self.keys.get(key)?.at(version)", "let versions = self.keys.get(key)?;\n        versions.at(version)"),
        # The vector is as full as before, with other room.
        "tail-add_older": (F, "Vec::with_capacity(1)", "Vec::with_capacity(2)"),
    },
    {
        "tail-impl-Map-last_written": (F, "Some(self.keys.get(key)?.stamp)", "let versions = self.keys.get(key)?;\n        Some(versions.stamp)"),
    },
    {
        "tail-impl-Versions-at": (F, "Some(self.older[after.checked_sub(1)?].1)", "let last = after.checked_sub(1)?;\n        Some(self.older[last].1)"),
    },
    {
        "tail-impl-Map-put": (F, "self.size.saturating_add(KEY_COST + key.len())", "self.size.saturating_add(KEY_COST).saturating_add(key.len())"),
    },
    {
        "tail-impl-Versions-at": (F, "|(stamp, _)| *stamp <= version", "|(stamp, _)| version >= *stamp"),
    },
]
