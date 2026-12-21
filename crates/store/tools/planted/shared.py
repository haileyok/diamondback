"""Bugs in shared.rt, for tools/rattle/plant.py and `crates/store/tools/try-planted.py WORK crates/store/tools/planted/shared.py --tests shared::`. What is wrong only for the proofs is
in shared_ghosts.py, as no test can see it.

A closure's contract sees only what the closure takes along. So a bug must go on naming each parameter, or the contract doesn't get as far as its goals."""
F = "shared.rt"
ROUNDS = [
    {
        # A snapshot that shows what was written after it.
        "shared-impl-Shown-get": (F, "{ map.get(key, version) }", "{ map.get(key, version.saturating_add(100)) }"),
        "shared-impl-Shown-take_from": (F, "map.take_from(from, reverse, version, count, out)", "map.take_from(from, reverse, version.saturating_add(100), count, out)"),
        "shared-impl-Shown-last_copy": (F, "{ map.last_copy(prefix, before, version) }", "{ map.last_copy(prefix, before, version.saturating_add(100)) }"),
        # A change since the state before, which readers may have seen.
        "shared-impl-Own-commit": (F, "apply::commit(map, start, end, rev,", "apply::commit(map, start.saturating_sub(1), end, rev,"),
        "shared-impl-Own-row": (F, "apply::row(map, start, end, key,", "apply::row(map, start.saturating_sub(1), end, key,"),
        "shared-impl-Shown-ask": (F, "                work(&held.map)\n", "                work(&Map::new())\n"),
        "shared-impl-Own-new": (F, "Held { map, part }", "Held { map: Map::new(), part }"),
    },
    {
        "shared-impl-Shown-get": (F, "{ map.get(key, version) }", "{ map.get(key, version.saturating_sub(1)) }"),
        "shared-impl-Shown-take_from": (F, "map.take_from(from, reverse, version, count, out)", "map.take_from(from, !reverse, version, count, out)"),
        "shared-impl-Shown-last_copy": (F, "{ map.last_copy(prefix, before, version) }", "{ map.last_copy(prefix, before, version.saturating_sub(1)) }"),
        "shared-impl-Own-commit": (F, "rev, changes, blocks);\n", "rev, changes, { let mut fewer = blocks; fewer.pop(); fewer });\n"),
        "shared-impl-Own-row": (F, "apply::row(map, start, end, key, at, length, sum);", "apply::row(map, start, end, key, length, at, sum);"),
        "shared-impl-Own-write": (F, "let answer = work(&mut held.map);", "let answer = work(&mut Map::new());"),
        # Whoever is shown the map finds one that nobody writes to.
        "shared-impl-Own-show": (F, "Shown { held: self.held.clone(), part: KeyedMutex::new(Snapshot { part }), was: self.now.clone() }", "Shown { held: Arc::new(KeyedMutex::new(Held { map: Map::new(), part: Part::none() })), part: KeyedMutex::new(Snapshot { part }), was: self.now.clone() }"),
    },
    {
        "shared-impl-Shown-get": (F, "{ map.get(key, version) }", "{ map.get(&key[..key.len().min(2)], version) }"),
        "shared-impl-Shown-take_from": (F, "map.take_from(from, reverse, version, count, out)", "map.take_from(from, reverse, version, count.saturating_add(1), out)"),
        "shared-impl-Shown-last_copy": (F, "{ map.last_copy(prefix, before, version) }", "{ let _ = map.last_copy(prefix, before, version); None }"),
        # Later than the readers think.
        "shared-impl-Own-commit": (F, "apply::commit(map, start, end, rev,", "apply::commit(map, start.max(end), end.saturating_add(1), rev,"),
        # What the end says without the lock.
        "shared-impl-Own-write": (F, "(answer, now, held.map.from(), held.map.last(), held.map.size())", "let size = held.map.size();\n            (answer, now, held.map.from(), held.map.last(), size.saturating_sub(size.min(1)))"),
        "shared-impl-Own-new": (F, "(map.from(), map.last(), map.size())", "(map.from(), map.from(), map.size())"),
    },
    {
        "shared-impl-Own-write": (F, "(answer, now, held.map.from(), held.map.last(), held.map.size())", "(answer, now, held.map.last(), held.map.last(), held.map.size())"),
        "shared-impl-Own-last": (F, "        self.last\n", "        self.from\n"),
        "shared-impl-Own-row": (F, "apply::row(map, start, end, key, at,", "apply::row(map, start, end, key, at.max(1),"),
        "shared-impl-Shown-take_from": (F, "map.take_from(from, reverse, version, count, out)", "map.take_from(&from[..from.len().min(1)], reverse, version, count, out)"),
        "shared-impl-Shown-last_copy": (F, "{ map.last_copy(prefix, before, version) }", "{ map.last_copy(prefix.saturating_add(1), before, version) }"),
    },
    {
        "shared-impl-Own-commit": (F, "apply::commit(map, start, end, rev,", "apply::commit(map, start, end, rev.saturating_add(1),"),
        "shared-impl-Own-row": (F, "apply::row(map, start, end, key, at,", "apply::row(map, start.max(end), end.saturating_add(1), key, at,"),
        "shared-impl-Own-write": (F, "(self.now, self.from, self.last, self.size) = (now, from, last, size);", "(self.now, self.from, self.size) = (now, from, size);\n        let _ = last;"),
        "shared-impl-Own-size": (F, "        self.size\n", "        self.size.saturating_add(self.size)\n"),
    },
]
