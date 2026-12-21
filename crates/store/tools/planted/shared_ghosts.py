"""What would make the proofs in shared.rt wrong and changes nothing that runs, for tools/rattle/plant.py. No test can notice it: the parts take no room."""
F = "shared.rt"
ROUNDS = [
    {
        "shared-look": (F, "(Part { of: mine }, Part { of: its })", "(Part { of: its }, Part { of: mine })"),
        "shared-note": (F, "own.of.join(its.of).split();\n    (Part { of: own }, Part { of: its })", "own.of.join(its.of).split();\n    (Part { of: its }, Part { of: own })"),
        "shared-show": (F, "(Part { of: own }, Part { of: reader })", "(Part { of: reader }, Part { of: own })"),
        "shared-begin": (F, "Element::new().split();\n    (Part { of: own }, Part { of: its })", "Element::new().split();\n    (Part { of: its }, Part { of: own })"),
        "shared-impl-Own-new": (F, "Own { held: Arc::new(KeyedMutex::new(Held { map, part })), part: own, now, from, last, size }", "Own { held: Arc::new(KeyedMutex::new(Held { map, part })), part: Part::none(), now, from, last, size }"),
        # The map changes and nobody notes it.
        "shared-impl-Own-write": (F, "            (*own, held.part) = note(own.take(), held.part.take(), now.clone(), start);\n", ""),
        # The writer keeps no part of what it knew, or tells the reader less.
        "shared-impl-Own-show": (F, "        self.part = own;\n", ""),
        "shared-impl-Own-read": (F, "            (*own, held.part) = look(own.take(), held.part.take());\n            work(&held.map)", "            work(&held.map)"),
        "shared-impl-Shown-ask": (F, "                (*part, held.part) = look(part.take(), held.part.take());\n", ""),
    },
    {
        "shared-impl-Own-write": (F, "now.clone(), start)", "now.clone(), start.saturating_add(1))"),
        "shared-impl-Own-show": (F, "show(self.part.take(), now)", "show(self.part.take(), now.saturating_add(1))"),
        "shared-impl-Own-read": (F, "(*own, held.part) = look(own.take(), held.part.take());\n            work(&held.map)", "let _ = look(own.take(), held.part.take());\n            work(&held.map)"),
        "shared-impl-Shown-ask": (F, "(*part, held.part) = look(part.take(), held.part.take());", "let _ = look(part.take(), held.part.take());"),
        "shared-show": (F, "let (own, reader) = own.of.split();", "let (own, reader) = (own.of, Element::new());"),
    },
    {
        # Before the change, so the note speaks of the old map.
        "shared-impl-Own-write": (
            F,
            "            let answer = work(&mut held.map);\n            let now = Seen::of(&held.map);\n",
            "            let now = Seen::of(&held.map);\n            let answer = work(&mut held.map);\n",
        ),
        # A reader's end that speaks of another map than it has, and a writer's that goes on speaking of the old one.
        "shared-impl-Own-show": (F, "was: self.now.clone() }", "was: Seen::of(&Map::new()) }"),
        "shared-impl-Shown-again": (F, "was: self.was.clone() }", "was: Seen::of(&Map::new()) }"),
        "shared-impl-Own-new": (F, "let now = Seen::of(&map);", "let now = Seen::of(&Map::new());"),
    },
    {
        "shared-impl-Own-write": (F, "(self.now, self.from, self.last, self.size) = (now, from, last, size);", "(self.from, self.last, self.size) = (from, last, size);\n        let _ = now;"),
        "shared-twice": (F, "    let (one, other) = part.of.split();\n", "    let (one, other) = (part.of, Element::new());\n"),
        "shared-impl-Shown-again": (F, "            mine.part = one;\n", "            let _ = one;\n"),
    },
]
