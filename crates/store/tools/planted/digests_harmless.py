"""Changes that are no bugs, beside digests.py: `tools/rattle/plant.py store crates/store/tools/planted/digests_harmless.py --only`."""
T = "table.rt"
F = "files.rt"
COUNT = "        let count = if left < {0} as u64 {{ left as usize }} else {{ {0} }};\n"
LESS = "        let count = left.min({0} as u64) as usize;\n"
ROUNDS = [
    {
        "table-write_copy": (T, "    out.extend_from_slice(&prefix.to_le_bytes());\n    out.extend_from_slice(&copy.at.to_le_bytes());\n", "    out.extend_from_slice(prefix.to_le_bytes().as_slice());\n    let at = copy.at;\n    out.extend_from_slice(&at.to_le_bytes());\n"),
        "table-read_copies": (T, "if !is_after || !has_page || !regions.holds_block(copy.at, copy.length) {", "if !has_page || !regions.holds_block(copy.at, copy.length) || !is_after {"),
        "table-first_copy": (T, "        if copies[middle].0 < prefix {\n            low = middle + 1;\n        } else {\n            high = middle;\n        }", "        if prefix <= copies[middle].0 {\n            high = middle;\n        } else {\n            low = middle + 1;\n        }"),
        "table-impl-Regions-piece_page": (T, COUNT.format("PIECES"), LESS.format("PIECES")),
        "table-impl-Regions-copy_page": (T, COUNT.format("COPIES"), LESS.format("COPIES")),
        "table-piece_sum": (T, "    let mut rest = page.get(number.checked_mul(SUM)?..)?;\n", "    let at = number.checked_mul(SUM)?;\n    let mut rest = page.get(at..)?;\n"),
        "table-prefix_of": (T, "    let d = &cid.digest;\n", "    let d = cid.digest;\n"),
        "table-is_cid": (T, "    *bytes == cid.to_bytes()\n", "    cid.to_bytes() == *bytes\n"),
        "table-impl-Pages-is_empty": (T, "        self.starts.is_empty()\n", "        self.starts.len() == 0\n"),
        "table-impl-Fences-is_empty": (T, "        self.pages.is_empty()\n", "        self.pages.len() == 0\n"),
        "files-impl-Table-F-copies": (F, "        Ok(read_copies(&self.regions, &read_sealed(&self.file, &self.seal, at, length, reads)?)?)\n", "        let page = read_sealed(&self.file, &self.seal, at, length, reads)?;\n        Ok(read_copies(&self.regions, &page)?)\n"),
        # A search that always takes the middle finds the same.
        "files-impl-Table-F-first": (F, "let page = if guesses < GUESSES {", "let page = if guesses > GUESSES {"),
        "files-impl-Table-F-digests": (F, "if its != prefix {", "if prefix != its {"),
        "files-impl-Table-F-starts_with": (F, "        let mut there = [0; 36];\n        self.file.read(at, &mut there, reads)?;\n        Ok(table::is_cid", "        let mut there = [1; 36];\n        self.file.read(at, &mut there, reads)?;\n        Ok(table::is_cid"),
        "files-impl-Table-F-reach": (F, "if at < self.regions.car { self.regions.car } else { self.regions.rows }", "if at >= self.regions.car { self.regions.rows } else { self.regions.car }"),
        "files-impl-Table-F-car_length": (F, "        self.regions.car - HEADER as u64\n    }", "        let car = self.regions.car;\n        car - HEADER as u64\n    }"),
    },
    {
        "table-read_copies": (T, "Vec::with_capacity(page.len() / COPY)", "Vec::new()"),
        "table-first_copy": (T, "    let mut low = 0;\n    let mut high = copies.len();\n    while low < high {\n        let middle", "    let mut high = copies.len();\n    let mut low = 0;\n    while low < high {\n        let middle"),
        # `low` is `high` there.
        "files-impl-Table-F-first": (F, "            } else if first < prefix {\n                let number = first_copy(&copies, prefix);\n                return Ok(Some((page, copies, number)));\n            } else {", "            } else if first < prefix {\n                return Ok(Some((page, first_copy(&copies, prefix), copies))).map(|it| it.map(|(page, number, copies)| (page, copies, number)));\n            } else {"),
        "files-impl-Table-F-digests": (F, "        let mut found = Vec::new();\n        let (mut page, mut copies", "        let mut found = Vec::with_capacity(4);\n        let (mut page, mut copies"),
    },
    {
        "files-impl-Table-F-first": (F, "if last < prefix {", "if prefix > last {"),
        "files-impl-Table-F-digests": (F, "(from / COPIES, self.copies(from / COPIES, reads)?, from % COPIES)", "(from / COPIES, self.copies(from / COPIES, reads)?, from - from / COPIES * COPIES)"),
    },
]
