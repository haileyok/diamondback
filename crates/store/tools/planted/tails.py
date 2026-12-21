"""Bugs in tails.rt, for tools/rattle/plant.py and `crates/store/tools/try-planted.py WORK crates/store/tools/planted/tails.py`."""
F = "tails.rt"
IS_EMPTY = "        if self.maps.is_empty() {\n            self.maps.push(Own::new(Map::new()));\n        }\n"
ROUNDS = [
    {
        "tails-impl-Tail-of": (F, "        maps.push(Own::new(map));\n", "        maps.push(Own::new(Map::new()));\n        drop(map);\n"),
        "tails-impl-Tail-is_empty": (F, "        self.maps.is_empty()\n    }\n\n    /// Makes", "        self.maps.len() <= 1\n    }\n\n    /// Makes"),
        "tails-impl-Tail-open": (F, IS_EMPTY, "        self.maps.push(Own::new(Map::new()));\n        self.maps.swap(0, 0);\n        while self.maps.len() > 1 {\n            self.maps.pop();\n        }\n"),
        "tails-impl-Tail-commit": (F, "newest.commit(start, end, rev, changes, blocks);", "newest.commit(start, end, rev, changes, { let mut fewer = blocks; fewer.pop(); fewer });"),
        "tails-impl-Tail-row": (F, "newest.row(start, end, key, at, length, sum);", "newest.row(start, end, key, length, at, sum);"),
        "tails-impl-Tail-show": (F, "TailAt { maps, version: now }", "TailAt { maps, version: now.saturating_sub(1) }"),
        # What the newest map has is gone.
        "tails-impl-Tail-forget": (F, "        self.maps = left;\n", "        left.pop();\n        self.maps = left;\n"),
        "tails-impl-Tail-is_written_since": (F, "        is_written_since(&mut self.maps, key, version)\n", "        is_written_since(&mut self.maps, key, version.saturating_add(1000))\n"),
        "tails-impl-Tail-image": (F, "        (keys, copies)\n    }\n}\n", "        copies.pop();\n        (keys, copies)\n    }\n}\n"),
        "tails-show_all": (F, "        out.push(own.show(now));\n        show_all(rest, now, out);\n", "        show_all(rest, now, out);\n        out.push(own.show(now));\n"),
        "tails-oldest": (F, "own.from().min(oldest(rest))", "own.from().max(oldest(rest))"),
        "tails-left_of": (F, "    if own.last() <= top {\n", "    if own.last() <= top.saturating_add(100) {\n"),
        "tails-is_written_since": (F, "        Some(stamp) => stamp > version,\n", "        Some(stamp) => stamp > version.saturating_add(100),\n"),
        "tails-take_image": (F, "    keys.append(&mut its_keys);\n    copies.append(&mut its_copies);\n    take_image(rest, keys, copies);\n", "    take_image(rest, keys, copies);\n    keys.append(&mut its_keys);\n    copies.append(&mut its_copies);\n"),
        "tails-impl-TailAt-get": (F, "        newest(&self.maps, key, self.version)\n", "        newest(&self.maps, key, self.version.saturating_sub(1))\n"),
        "tails-impl-TailAt-len": (F, "        self.maps.len()\n    }\n\n    /// As `Map::last_copy`", "        self.maps.len().min(1)\n    }\n\n    /// As `Map::last_copy`"),
        "tails-impl-TailAt-last_copy": (F, "self.maps.get(which)?.last_copy(prefix, before, self.version)", "self.maps.get(which)?.last_copy(prefix, before, self.version.saturating_sub(1000))"),
        "tails-impl-TailAt-take_from": (F, "            map.take_from(from, reverse, self.version, count, out);\n", "            map.take_from(from, reverse, self.version.saturating_sub(1), count, out);\n"),
        "tails-impl-TailAt-again": (F, "        TailAt { maps, version: self.version }\n", "        TailAt { maps, version: self.version.saturating_sub(1) }\n"),
        "tails-again_all": (F, "    out.push(map.again());\n    again_all(rest, out);\n", "    again_all(rest, out);\n    out.push(map.again());\n"),
        "tails-newest": (F, "    let [front @ .., last] = maps else { return None };\n    match last.get(key, version) {\n        Some(entry) => Some(entry),\n        None => newest(front, key, version),",
                         "    let [last, front @ ..] = maps else { return None };\n    match last.get(key, version) {\n        Some(entry) => Some(entry),\n        None => newest(front, key, version),"),
    },
    {
        "tails-impl-Tail-commit": (F, "        newest.commit(start, end, rev, changes, blocks);\n", "        newest.commit(start, end, rev.saturating_add(1), changes, blocks);\n"),
        "tails-impl-Tail-row": (F, "newest.row(start, end, key, at, length, sum);", "newest.row(start, end, &key[..key.len().min(3)], at, length, sum);"),
        # Later than the readers think, so that one of them could see a batch that isn't whole.
        "tails-impl-Tail-show": (F, "        show_all(&mut self.maps, now, &mut maps);\n", "        show_all(&mut self.maps, now.saturating_add(1), &mut maps);\n"),
        "tails-impl-Tail-freeze": (F, "        self.maps.push(Own::new(Map::new()));\n    }\n\n    /// Files have", "        self.maps.clear();\n        self.maps.push(Own::new(Map::new()));\n    }\n\n    /// Files have"),
        "tails-impl-Tail-forget": (F, "if let Some(own) = left_of(own, top) {", "if let Some(own) = left_of(own, top.saturating_add(1)) {"),
        "tails-impl-Tail-image": (F, "        (keys, copies)\n    }\n}\n", "        keys.pop();\n        (keys, copies)\n    }\n}\n"),
        "tails-show_all": (F, "        show_all(rest, now, out);\n", "        show_all(rest, now, out);\n        if rest.len() > 1 {\n            out.pop();\n        }\n"),
        "tails-oldest": (F, "    let [own, rest @ ..] = owns else { return u64::MAX };\n", "    let [own, rest @ ..] = owns else { return u64::MAX >> 1 };\n"),
        "tails-left_of": (F, "    if own.from() >= top {\n", "    if own.from() >= top.saturating_sub(100) {\n"),
        "tails-is_written_since": (F, "    is_later || is_written_since(rest, key, version)\n", "    is_later && is_written_since(rest, key, version)\n"),
        "tails-take_image": (F, "    copies.append(&mut its_copies);\n", "    if copies.is_empty() {\n        copies.append(&mut its_copies);\n    }\n"),
        "tails-impl-TailAt-last_copy": (F, "self.maps.get(which)?.last_copy(prefix, before, self.version)", "self.maps.get(which.saturating_add(1))?.last_copy(prefix, before, self.version)"),
        "tails-impl-TailAt-take_from": (F, "            map.take_from(from, reverse, self.version, count, out);\n", "            map.take_from(from, !reverse, self.version, count, out);\n"),
        "tails-impl-TailAt-again": (F, "        again_all(&self.maps, &mut maps);\n", "        again_all(&self.maps[..self.maps.len().min(1)], &mut maps);\n"),
        "tails-again_all": (F, "    again_all(rest, out);\n", "    if rest.len() > 1 {\n        again_all(rest, out);\n    }\n"),
        "tails-newest": (F, "        None => newest(front, key, version),\n", "        None => None,\n"),
    },
    {
        # Only the first map would do as well: they are in order.
        "tails-impl-Tail-from": (F, "        oldest(&self.maps)\n", "        oldest(&self.maps[self.maps.len().min(1)..])\n"),
        # The whole map goes, though later batches wrote into it.
        "tails-left_of": (F, "    rest.forget(top);\n    if rest.is_empty() { None } else { Some(Own::new(rest)) }\n", "    rest.forget(top.saturating_add(1000));\n    if rest.is_empty() { None } else { Some(Own::new(rest)) }\n"),
        "tails-impl-Tail-commit": (F, "        let [_front @ .., newest] = self.maps.as_mut_slice() else { return 0 };\n        let before = newest.size();\n        newest.commit(", "        let [newest, _front @ ..] = self.maps.as_mut_slice() else { return 0 };\n        let before = newest.size();\n        newest.commit("),
        "tails-impl-Tail-row": (F, "        let [_front @ .., newest] = self.maps.as_mut_slice() else { return 0 };\n        let before = newest.size();\n        newest.row(", "        let [newest, _front @ ..] = self.maps.as_mut_slice() else { return 0 };\n        let before = newest.size();\n        newest.row("),
        "tails-impl-Tail-forget": (F, "                left.push(own);\n", "                left.insert(0, own);\n"),
        "tails-is_written_since": (F, "map.last_written(key) });", "map.last_written(&key[1..]) });"),
        "tails-impl-TailAt-take_from": (F, "            map.take_from(from, reverse, self.version, count, out);\n", "            map.take_from(from, reverse, self.version, count.saturating_sub(1), out);\n"),
        "tails-impl-TailAt-last_copy": (F, "self.maps.get(which)?.last_copy(prefix, before, self.version)", "self.maps.get(which)?.last_copy(prefix, before.map(|it| (it.0, it.1.saturating_add(1))), self.version)"),
    },
]
