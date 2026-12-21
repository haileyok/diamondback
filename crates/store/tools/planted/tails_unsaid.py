"""Bugs in tails.rt of which no contract speaks: the sizes, what the housekeeper asks for, and that later batches get a map of their own. plant.py is right to say that they PASSED. They
are for the store's tests: `crates/store/tools/try-planted.py WORK crates/store/tools/planted/tails_unsaid.py --tests tails::`."""
F = "tails.rt"
ROUNDS = [
    {
        "tails-impl-Tail-size": (F, "            size = size.saturating_add(map.size());\n", "            size = map.size();\n"),
        "tails-impl-Tail-commit": (F, "        newest.size().saturating_sub(before)\n", "        newest.size()\n", 0),
        # The batches after the freeze go into the frozen map: right for whoever asks, but new files can't take its place without a copy.
        "tails-impl-Tail-freeze": (F, "        self.maps.push(Own::new(Map::new()));\n    }\n\n    /// Files have", "    }\n\n    /// Files have"),
        "tails-impl-TailAt-copies": (F, "        'maps: for map in &self.maps {\n            all.append(", "        'maps: for map in &self.maps[..self.maps.len().min(1)] {\n            all.append("),
    },
    {
        "tails-impl-Tail-row": (F, "        newest.size().saturating_sub(before)\n", "        newest.size()\n", 1),
    },
]
