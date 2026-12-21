"""Changes to tails.rt that nobody can notice, for tools/rattle/plant.py: a proof that refuses one of them needs work, but there is no bug."""
F = "tails.rt"
ROUNDS = [
    {
        "tails-impl-Tail-of": (F, "        let mut maps = Vec::with_capacity(1);\n", "        let mut maps = Vec::new();\n"),
        "tails-impl-Tail-from": (F, "        oldest(&self.maps)\n", "        let from = oldest(&self.maps);\n        from\n"),
        "tails-impl-Tail-is_empty": (F, "        self.maps.is_empty()\n    }\n\n    /// Makes", "        self.maps.len() == 0\n    }\n\n    /// Makes"),
        "tails-impl-Tail-commit": (F, "        newest.commit(start, end, rev, changes, blocks);\n        newest.size().saturating_sub(before)\n", "        newest.commit(start, end, rev, changes, blocks);\n        let now = newest.size();\n        now.saturating_sub(before)\n"),
        "tails-impl-Tail-row": (F, "        newest.row(start, end, key, at, length, sum);\n        newest.size().saturating_sub(before)\n", "        newest.row(start, end, key, at, length, sum);\n        if newest.size() < before { 0 } else { newest.size() - before }\n"),
        "tails-impl-Tail-show": (F, "        let mut maps = Vec::with_capacity(self.maps.len());\n        show_all", "        let mut maps = Vec::new();\n        show_all"),
        "tails-impl-Tail-forget": (F, "        let mut left = Vec::with_capacity(maps.len());\n", "        let mut left = Vec::new();\n"),
        "tails-impl-Tail-image": (F, "        take_image(&mut self.maps, &mut keys, &mut copies);\n        (keys, copies)\n", "        take_image(&mut self.maps, &mut keys, &mut copies);\n        let both = (keys, copies);\n        both\n"),
        "tails-show_all": (F, "        out.push(own.show(now));\n", "        let shown = own.show(now);\n        out.push(shown);\n"),
        "tails-oldest": (F, "    own.from().min(oldest(rest))\n", "    let from = oldest(rest);\n    from.min(own.from())\n"),
        "tails-left_of": (F, "    rest.forget(top);\n    if rest.is_empty() { None } else { Some(Own::new(rest)) }\n", "    rest.forget(top);\n    if !rest.is_empty() { Some(Own::new(rest)) } else { None }\n"),
        "tails-is_written_since": (F, "    is_later || is_written_since(rest, key, version)\n", "    let others = is_written_since(rest, key, version);\n    is_later || others\n"),
        "tails-take_image": (F, "    keys.append(&mut its_keys);\n    copies.append(&mut its_copies);\n", "    copies.append(&mut its_copies);\n    keys.append(&mut its_keys);\n"),
        "tails-impl-TailAt-get": (F, "        newest(&self.maps, key, self.version)\n", "        let version = self.version;\n        newest(&self.maps, key, version)\n"),
        "tails-impl-TailAt-last_copy": (F, "        self.maps.get(which)?.last_copy(prefix, before, self.version)\n", "        let map = self.maps.get(which)?;\n        map.last_copy(prefix, before, self.version)\n"),
        "tails-impl-TailAt-again": (F, "        let mut maps = Vec::with_capacity(self.maps.len());\n        again_all", "        let mut maps = Vec::new();\n        again_all"),
        "tails-again_all": (F, "    out.push(map.again());\n    again_all(rest, out);\n", "    let shown = map.again();\n    out.push(shown);\n    again_all(rest, out);\n"),
        "tails-newest": (F, "    match last.get(key, version) {\n        Some(entry) => Some(entry),\n        None => newest(front, key, version),\n    }\n", "    let found = last.get(key, version);\n    if found.is_some() { found } else { newest(front, key, version) }\n"),
        "tails-impl-Tail-freeze": (F, "        self.maps.push(Own::new(Map::new()));\n    }\n\n    /// Files have", "        let new = Own::new(Map::new());\n        self.maps.push(new);\n    }\n\n    /// Files have"),
        "tails-impl-Tail-open": (F, "            self.maps.push(Own::new(Map::new()));\n        }\n", "            let new = Own::new(Map::new());\n            self.maps.push(new);\n        }\n"),
    },
]
