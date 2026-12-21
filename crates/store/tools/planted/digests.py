"""Bugs for tools/rattle/plant.py: `tools/rattle/plant.py store crates/store/tools/planted/digests.py --only`. They are in the entries by digest of an account's file: the bytes of
one, a page of them, and the search for all with a prefix. Beside each is a value for which the changed function's own contract is false. digests_harmless.py has changes that are no
bugs."""
T = "table.rt"
F = "files.rt"
ROUNDS = [
    {
        # Any entry whose rev and sum differ. With the same change in `take_copy` the store would read what it writes, but no other version could.
        "table-write_copy": (T, "    out.extend_from_slice(&copy.rev.to_le_bytes());\n    out.extend_from_slice(&copy.sum.to_le_bytes());\n", "    out.extend_from_slice(&copy.sum.to_le_bytes());\n    out.extend_from_slice(&copy.rev.to_le_bytes());\n"),
        # The same entry twice.
        "table-read_copies": (T, "last.page) < (prefix", "last.page) <= (prefix"),
        # A page that has an entry with this prefix.
        "table-first_copy": (T, "if copies[middle].0 < prefix {", "if copies[middle].0 <= prefix {"),
        # Piece 512.
        "table-impl-Regions-piece_page": (T, "self.digests + page * (PAGE + SUM) as u64", "self.digests + page * PAGE as u64"),
        # Page 1.
        "table-impl-Regions-copy_page": (T, "page.checked_mul((COPIES * COPY + SUM) as u64)?", "page.checked_mul((COPIES * COPY) as u64)?"),
        "table-piece_sum": (T, "page.get(number.checked_mul(SUM)?..)?", "page.get(number.checked_mul(SUM)?.saturating_sub(1)..)?"),
        "table-prefix_of": (T, "d[5], d[6], d[7]])", "d[5], d[7], d[6]])"),
        "table-is_cid": (T, "    *bytes == cid.to_bytes()\n", "    bytes[4..] == cid.to_bytes()[4..]\n"),
        # One page.
        "table-impl-Pages-is_empty": (T, "        self.starts.is_empty()\n", "        self.starts.len() < 2\n"),
        "table-impl-Fences-is_empty": (T, "        self.pages.is_empty()\n", "        self.pages.len() < 2\n"),
        "files-impl-Table-F-copies": (F, "self.regions.copy_page(page as u64).ok_or", "self.regions.copy_page(page as u64 / 2).ok_or"),
        # The page's last entry has the prefix, and no page after it.
        "files-impl-Table-F-first": (F, "            if last < prefix {", "            if last <= prefix {"),
        # More entries than there is room for: the next call begins one too late.
        "files-impl-Table-F-digests": (F, "Some(page * COPIES + next)", "Some(page * COPIES + next + 1)"),
        "files-impl-Table-F-starts_with": (F, "Ok(table::is_cid(&there, cid))", "Ok(table::is_cid(&there, cid) || reads == Reads::Cached)", 1),
        # The first row.
        "files-impl-Table-F-reach": (F, "if at < self.regions.car {", "if at <= self.regions.car {"),
        "files-impl-Table-F-car_length": (F, "        self.regions.car - HEADER as u64\n    }", "        self.regions.car\n    }"),
    },
    {
        "table-write_copy": (T, "    out.extend_from_slice(&copy.length.to_le_bytes());\n    out.extend_from_slice(&copy.page.to_le_bytes());\n", "    out.extend_from_slice(&copy.page.to_le_bytes());\n    out.extend_from_slice(&copy.length.to_le_bytes());\n"),
        # The entry of a key in a page that the file hasn't.
        "table-read_copies": (T, "if !is_after || !has_page || !regions", "if !is_after || !regions"),
        # All prefixes are below it.
        "table-first_copy": (T, "    let mut high = copies.len();\n", "    let mut high = copies.len().saturating_sub(1);\n"),
        # A piece behind the last one, if that is the first of a page.
        "table-impl-Regions-piece_page": (T, "if piece >= self.piece_count() {", "if piece > self.piece_count() {"),
        "table-impl-Regions-copy_page": (T, "if page >= self.copy_pages() {", "if page > self.copy_pages() {"),
        # The first entry with the prefix is the last one of the page before.
        "files-impl-Table-F-first": (F, "} else if first < prefix {", "} else if first <= prefix {"),
        # The entries with the prefix go on in the next page.
        "files-impl-Table-F-digests": (F, "            next = 0;\n        }", "            next = 1;\n        }"),
    },
    {
        # A block behind the CAR.
        "table-read_copies": (T, "|| !has_page || !regions.holds_block(copy.at, copy.length) {", "|| !has_page {"),
        # The first entry with the prefix is the first one of a page.
        "files-impl-Table-F-first": (F, "(high, copies, 0)", "(high, copies, 1)"),
        # There are more in the last page.
        "files-impl-Table-F-digests": (F, "if page as u64 == self.regions.copy_pages() {", "if page as u64 + 1 >= self.regions.copy_pages() {"),
    },
    {
        # All prefixes in the file are greater, and the search ends before the first page was read.
        "files-impl-Table-F-first": (F, "                after = Some(copies);\n", ""),
        # It says that these were all.
        "files-impl-Table-F-digests": (F, "return Ok((found, Some(page * COPIES + next)));", "return Ok((found, None));"),
    },
    {
        # An entry with a prefix just below, where a search goes on. No caller asks for that, but the contract speaks of any `from`.
        "files-impl-Table-F-digests": (F, "if its != prefix {", "if its > prefix {"),
    },
]
