"""Bugs for tools/rattle/plant.py: `tools/rattle/plant.py store crates/store/tools/planted/tail.py --only`. Beside each is a value for which the changed function's own contract is
false. tail_harmless.py has changes that are no bugs, and tail_unsaid.py has bugs of which no contract speaks."""
F, A = "tail.rt", "apply.rt"
SELF = "    {\n        self."
ROUNDS = [
    {
        # An empty map's last batch would end at 1.
        "tail-impl-Map-new": (F, "last: 0, size: 0 }", "last: 1, size: 0 }"),
        # from = 1, last = 2: `from` is 2.
        "tail-impl-Map-again": (F, "map.begin(from, last);", "map.begin(last, from);"),
        # A map with a key and no copy.
        "tail-impl-Map-is_empty": (F, "self.keys.is_empty() && self.copies.is_empty()", "self.keys.is_empty() || self.copies.is_empty()"),
        # A size of 1.
        "tail-impl-Map-size": (F, SELF + "size\n", SELF + "size & !1\n"),
        # from = 1, last = 2.
        "tail-impl-Map-from": (F, SELF + "from\n", SELF + "last\n"),
        # An empty map, whose `from` is the highest number.
        "tail-impl-Map-begin": (F, "self.from.min(start)", "self.from.max(start)"),
        # A key with stamp 1, written at 3: in the state 2 it had nothing any more.
        "tail-impl-Map-put": (F, "add_older(&mut versions.older, (versions.stamp, versions.newest));", "add_older(&mut versions.older, (stamp, versions.newest));"),
        # One older version, and another.
        "tail-add_older": (F, "    older.push(version);", "    older.insert(0, version);"),
        # 5.
        "tail-room": (F, ".max(4)", ".min(4)"),
        # at = 1, key_at = 2.
        "tail-impl-Map-add_copy": (F, "(prefix, copy.at, copy.key_at), (copy", "(prefix, copy.key_at, copy.at), (copy"),
        # A key that was written after the state.
        "tail-impl-Map-get": (F, "self.keys.get(key)?.at(version)", "self.keys.get(key)?.at(u64::MAX)"),
        # A row, whose rev is 0.
        "tail-impl-Map-last_written": (F, "Some(self.keys.get(key)?.stamp)", "Some(self.keys.get(key)?.newest.rev)"),
        # Down from a key that is there.
        "tail-impl-Map-take_from": (F, "self.keys.range(..from).rev()", "self.keys.range(..=from).rev()"),
        # A copy that stands just at the end of the state: it isn't in it. No batch makes one there, as each block has its batch's head in front.
        "tail-impl-Map-last_copy": (F, "_ => (prefix, version, 0),", "_ => (prefix, version, 1),"),
        # A key whose stamp is the position.
        "tail-impl-Map-forget": (F, "let stays = versions.stamp > position;", "let stays = versions.stamp >= position;"),
        # A key that wasn't in the last batch: it gets the stamp of that one.
        "tail-impl-Map-newest": (F, "all.push((key.clone(), versions.stamp, versions.newest));", "all.push((key.clone(), self.last, versions.newest));"),
        # at = 1, key_at = 2.
        "tail-impl-Map-copies": (F, "all.push((prefix, Copy { at, key_at, key_length,", "all.push((prefix, Copy { at: key_at, key_at: at, key_length,"),
        # A state that is an older entry's own.
        "tail-impl-Versions-at": (F, "|(stamp, _)| *stamp <= version", "|(stamp, _)| *stamp < version"),
        # Any key, and below digests that differ.
        "apply-in_part": (A, "whole.push(part);", "whole.push(part ^ 1);"),
        "apply-in_rows": (A, "in_part(ROW, key)", "in_part(RECORD, key)"),
        "apply-head": (A, "commit: cid(commit), rev: Tid::from_u64(rev), data: cid(root)", "commit: cid(root), rev: Tid::from_u64(rev), data: cid(commit)"),
        # The state from before the batch has the record already.
        "apply-commit": (A, "tail.put(key, end, entry);", "tail.put(key, start, entry);"),
        # A value of 1 byte.
        "apply-row": (A, "Entry { at, length, rev: 0, sum }", "Entry { at, length: 0, rev: 0, sum }"),
    },
    {
        # An empty map, which would keep all of the log.
        "tail-impl-Map-new": (F, "from: u64::MAX, last: 0", "from: 0, last: 0"),
        # from = 1, last = 2.
        "tail-impl-Map-last": (F, SELF + "last\n", SELF + "from\n"),
        # last = 3, one key that was written at 1, asked for in the state 2.
        "tail-impl-Map-again": (F, "map.put(key, stamp, entry);", "map.put(key, last, entry);"),
        # A map with a copy and no key.
        "tail-impl-Map-is_empty": (F, "self.keys.is_empty() && self.copies.is_empty()", "self.keys.is_empty() && self.keys.is_empty()"),
        # start = 1, end = 2 and an empty map.
        "tail-impl-Map-begin": (F, "self.last.max(end)", "self.last.max(start)"),
        # A map with last = 3, and a key from 1 that is written at 2: in the state 2 it isn't there.
        "tail-impl-Map-put": (F, "versions.stamp = stamp;", "versions.stamp = self.last;"),
        # rev = 1, sum = 2.
        "tail-impl-Map-add_copy": (F, "copy.rev, copy.sum));", "copy.sum, copy.rev));"),
        # A key that was written after the state, downwards.
        "tail-impl-Map-take_from": (F, "if let Some(entry) = versions.at(version) {", "if let Some(entry) = versions.at(u64::MAX) {", 0),
        # Two records with one block, whose keys stand at 1 and 2: after the second the first isn't found.
        "tail-impl-Map-last_copy": (F, "if at < version => (prefix, at, key_at),", "if at < version => (prefix, at, 0),"),
        # A copy at the position. No batch makes one.
        "tail-impl-Map-forget": (F, "*at >= position", "*at > position"),
        # A row: its rev is 0, and no stamp is.
        "tail-impl-Map-newest": (F, "all.push((key.clone(), versions.stamp, versions.newest));", "all.push((key.clone(), versions.stamp, Entry { rev: versions.stamp, ..versions.newest }));"),
        # rev = 1, sum = 2.
        "tail-impl-Map-copies": (F, "Copy { at, key_at, key_length, length, rev, sum }));", "Copy { at, key_at, key_length, length, rev: sum, sum: rev }));"),
        # Two older entries: it gives the one before the right one.
        "tail-impl-Versions-at": (F, "after.checked_sub(1)?", "after.checked_sub(2)?"),
        # A key of one byte.
        "apply-in_part": (A, "whole.extend_from_slice(key);", "whole.extend_from_slice(&key[..key.len() / 2]);"),
        # Any key.
        "apply-in_records": (A, "in_part(RECORD, key)", "in_part(ROW, key)"),
        # Any rev.
        "apply-head": (A, "Tid::from_u64(rev)", "Tid::from_u64(rev ^ 1)"),
        # A node's place would be that of a record's key too.
        "apply-commit": (A, "Copy { at, key_at: 0, key_length: 0,", "Copy { at, key_at: at, key_length: 0,"),
        # Any key: the row isn't there, and a record is.
        "apply-row": (A, "tail.put(in_rows(key), end,", "tail.put(in_records(key), end,"),
    },
    {
        # A record's copy.
        "tail-impl-Map-again": (F, "map.add_copy(prefix, copy);", "map.add_copy(prefix, Copy { key_length: 0, ..copy });"),
        # A map with last = 3, and a new key that is written at 2: in the state 2 it isn't there.
        "tail-impl-Map-put": (F, "Versions { stamp, newest: entry, older: Vec::new() }", "Versions { stamp: self.last, newest: entry, older: Vec::new() }"),
        # One older version: it is gone.
        "tail-add_older": (F, "if older.is_empty() {", "if older.len() < 2 {"),
        # 1.
        "tail-room": (F, "{ count } else", "{ 0 } else"),
        # prefix = 1, at = 2.
        "tail-impl-Map-add_copy": (F, "self.copies.insert((prefix, copy.at, copy.key_at)", "self.copies.insert((copy.at, prefix, copy.key_at)"),
        # One more than was asked for.
        "tail-impl-Map-take_from": (F, "if out.len() >= count {", "if out.len() > count {", 1),
        # A record's copy.
        "tail-impl-Map-last_copy": (F, "Some(Copy { at, key_at, key_length, length, rev, sum })", "Some(Copy { at, key_at: 0, key_length, length, rev, sum })"),
        # A key's older entry whose stamp is the position.
        "tail-impl-Map-forget": (F, "versions.older.retain(|(stamp, _)| *stamp > position);", "versions.older.retain(|(stamp, _)| *stamp >= position);"),
        # Any sum but 0.
        "tail-impl-Versions-at": (F, "Some(self.newest)", "Some(Entry { sum: 0, ..self.newest })"),
        # A record that is there twice gets its key's place.
        "apply-commit": (A, "Some(block) => Entry { at: start.saturating_add(u64::from(block.at)),", "Some(block) => Entry { at: start.saturating_add(u64::from(change.key_at)),"),
        # Only `grows`: an empty map, start = 1, end = 2. `from` is 2.
        "apply-row": (A, "tail.begin(start, end);\n    let at", "tail.begin(end, start);\n    let at"),
    },
    {
        # A deleted record would be one of the commit before.
        "apply-commit": (A, "None => Entry { at: 0, length: 0, rev, sum: 0 },", "None => Entry { at: 0, length: 0, rev: 0, sum: 0 },"),
        # A key that had a value of 1 byte, and gets one of 2.
        "tail-impl-Map-put": (F, "versions.newest = entry;", "versions.newest = Entry { length: versions.newest.length, ..entry };"),
        # A key with a newer entry than the state, upwards: it comes with that one.
        "tail-impl-Map-take_from": (F, "out.push((key.clone(), entry));", "out.push((key.clone(), versions.newest));", 1),
    },
    {
        # A record whose key stands at 1 and its block at 2.
        "apply-commit": (A, "tail.add_copy(block.prefix, Copy { at, key_at, key_length,", "tail.add_copy(block.prefix, Copy { at: key_at, key_at: at, key_length,"),
        # A map with last = 3, and an entry from 2.
        "tail-impl-Map-put": (F, "self.last = self.last.max(stamp);", "self.last = stamp.max(stamp);"),
    },
    # What of the log a map needs: `needs` of `forget` and `again`, and `grows` of `commit` and `row`. With such a bug the log is cut where somebody still reads.
    {
        # Any map in which something stays: it needs no log at all.
        "tail-impl-Map-forget": (F, "self.from.max(position)", "self.from.max(u64::MAX)"),
        # from = 2, one key with stamp 3, whose value stands at 2. It gets the stamp 1, from before `from`. In every state from 3 on that looks the same, so `keys` doesn't tell.
        "tail-impl-Map-again": (F, "map.put(key, stamp, entry);", "map.put(key, stamp / 2, entry);"),
        # An empty map, start = 1, end = 2: `from` is 2. Nothing else notices, as no entry has it.
        "apply-commit": (A, "tail.begin(start, end);\n    'changes", "tail.begin(end, end);\n    'changes"),
        # start = 2, at = 1: the value would stand at 1.
        "apply-row": (A, "start.saturating_add(u64::from(at))", "u64::from(at)"),
    },
    {
        # A key with stamp 3 and last = 3: from = 3, and its value is in front.
        "tail-impl-Map-forget": (F, "self.from.max(position)", "self.from.max(self.last)"),
        # from = 1.
        "tail-impl-Map-again": (F, "map.begin(from, last);", "map.begin(from.saturating_add(1), last);"),
        # start = 2, a node at 1: its copy would stand at 1.
        "apply-commit": (A, "let at = start.saturating_add(u64::from(block.at));", "let at = u64::from(block.at);"),
        # A row that goes over the end of all numbers, so that `there` says nothing: start = 2^64 - 1 and at = 2 give the place 1.
        "apply-row": (A, "start.saturating_add(u64::from(at))", "start.wrapping_add(u64::from(at))"),
    },
    {
        # A key with stamp 3 whose value stands at 1, position = 1. No batch has a value just where it starts.
        "tail-impl-Map-forget": (F, "self.from.max(position)", "self.from.max(position.saturating_add(1))"),
        # start = 2^32, a record at 1: its place would be 1.
        "apply-commit": (A, "at: start.saturating_add(u64::from(block.at)), length: block.length, rev, sum: block.sum },", "at: start.saturating_add(u64::from(block.at)) & 0xffff_ffff, length: block.length, rev, sum: block.sum },"),
        # start = 1, end = 2: the state 1 has the row already.
        "apply-row": (A, "tail.put(in_rows(key), end,", "tail.put(in_rows(key), start,"),
    },
    {
        # from = 1, last = 2: `last` is 1. It does no harm today: index.rt throws away a map whose `last` isn't behind the files, but one thread writes the files and the checkpoints,
        # and what the log has behind the checkpoint puts `last` right.
        "tail-impl-Map-again": (F, "map.begin(from, last);", "map.begin(from, from);"),
        # The log stays for longer than anybody needs it.
        "tail-impl-Map-forget": (F, "self.from.max(position)", "self.from.max(self.from)"),
    },
    {
        # An empty map that still needs the log. index.rt drops it.
        "tail-impl-Map-forget": (F, "if self.is_empty() { u64::MAX }", "if self.is_empty() { position }"),
    },
]
