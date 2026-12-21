"""Changes in shared.rt that are no bugs, for tools/rattle/plant.py. What is refused here says how much the proofs hang on how the code is written."""
F = "shared.rt"
ROUNDS = [
    {
        "shared-impl-Shown-get": (F, "{ map.get(key, version) }", "{ let found = map.get(key, version); found }"),
        "shared-impl-Shown-take_from": (F, "            map.take_from(from, reverse, version, count, out)\n", "            map.take_from(from, reverse, version, count, out);\n"),
        "shared-impl-Shown-last_copy": (F, "{ map.last_copy(prefix, before, version) }", "{ let found = map.last_copy(prefix, before, version); found }"),
        "shared-impl-Shown-ask": (F, "                work(&held.map)\n", "                let answer = work(&held.map);\n                answer\n"),
        "shared-impl-Own-new": (F, "        Own { held: Arc::new(KeyedMutex::new(Held { map, part })), part: own, now, from, last, size }", "        let held = Arc::new(KeyedMutex::new(Held { map, part }));\n        Own { held, part: own, now, from, last, size }"),
        "shared-impl-Own-show": (F, "        self.part = own;\n        Shown { held: self.held.clone(), part: KeyedMutex::new(Snapshot { part }), was: self.now.clone() }", "        let shown = Shown { held: self.held.clone(), part: KeyedMutex::new(Snapshot { part }), was: self.now.clone() };\n        self.part = own;\n        shown"),
        "shared-impl-Own-read": (F, "            work(&held.map)\n        })", "            let answer = work(&held.map);\n            answer\n        })", 0),
        "shared-impl-Own-write": (F, "            (answer, now, held.map.from(), held.map.last(), held.map.size())\n", "            let size = held.map.size();\n            (answer, now, held.map.from(), held.map.last(), size)\n"),
        "shared-impl-Own-commit": (F, "            apply::commit(map, start, end, rev, changes, blocks);\n", "            apply::commit(map, start, end, rev, changes, blocks)\n"),
        "shared-impl-Own-row": (F, "            apply::row(map, start, end, key, at, length, sum);\n", "            apply::row(map, start, end, key, at, length, sum)\n"),
        "shared-look": (F, "    let (mine, its) = mine.of.join(its.of).split();\n    (Part { of: mine }, Part { of: its })", "    let whole = mine.of.join(its.of);\n    let (mine, its) = whole.split();\n    (Part { of: mine }, Part { of: its })"),
        "shared-begin": (F, "    let (own, its) = Element::new().split();\n", "    let whole = Element::new();\n    let (own, its) = whole.split();\n"),
        "shared-note": (F, "    let (own, its) = own.of.join(its.of).split();\n", "    let whole = own.of.join(its.of);\n    let (own, its) = whole.split();\n"),
        "shared-show": (F, "    (Part { of: own }, Part { of: reader })", "    let reader = Part { of: reader };\n    (Part { of: own }, reader)"),
    },
    {
        "shared-look": (F, "mine.of.join(its.of).split()", "its.of.join(mine.of).split()"),
        "shared-note": (F, "own.of.join(its.of).split()", "its.of.join(own.of).split()"),
        "shared-impl-Own-write": (F, "(self.now, self.from, self.last, self.size) = (now, from, last, size);", "self.now = now;\n        self.from = from;\n        self.last = last;\n        self.size = size;"),
        "shared-impl-Own-new": (F, "let (from, last, size) = (map.from(), map.last(), map.size());", "let (from, last) = (map.from(), map.last());\n        let size = map.size();"),
    },
]
