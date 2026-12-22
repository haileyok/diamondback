"""Bugs for tools/rattle/plant.py: `tools/rattle/plant.py store crates/store/tools/planted/table.py --only`. They are in the keys' pages and fences of an account's file, and in what
reads them. Beside each is a value for which the changed function's own contract is false. table_harmless.py has changes that are no bugs."""
T = "table.rt"
F = "files.rt"
ROUNDS = [
    {
        # [0]
        "table-is_key": (T, "(first == ROW || first == RECORD) && key", "(first == RECORD) && key"),
        # Two keys that start with the same 256 bytes.
        "table-shared": (T, "        i += 1;\n    }\n    i\n}", "        i += 1;\n    }\n    i.min(255)\n}"),
        # Behind [1, 5]: one byte in common, and then 5 again.
        "table-follows": (T, "before[same] < more[0]", "before[same] <= more[0]"),
        # One that ends 36 bytes behind the CAR.
        "table-impl-Regions-holds_block": (T, "self.car - at >= 36 + length as u64", "self.car - at >= length as u64"),
        "table-impl-Regions-holds_row": (T, "self.rows - at >= length as u64", "self.rows >= length as u64"),
        "table-impl-Seal-open": (T, "if take_u64(&mut sum)? != self.sum(at, content) {\n            return None;\n        }\n        Some(content)", "if take_u64(&mut sum)? != self.sum(at, content) {\n            return None;\n        }\n        Some(bytes)"),
        "table-impl-Entries-a-new": (T, "Entries { regions, rest: page, key: Vec::new() }", "Entries { regions, rest: page, key: vec![0; 1] }"),
        "table-impl-Entries-a-step": (T, "Some(Found::At { at, length, rev, sum }) } else { None }", "Some(Found::At { at, length, rev: sum, sum: rev }) } else { None }"),
        "table-impl-Entries-a-next": (T, "            Some(found) => Ok(Some(found)),\n            None => Err(Broken),", "            Some(_) => Ok(Some(Found::Gone)),\n            None => Err(Broken),"),
        # A key between two others: it gets what the second one has.
        "table-find": (T, "Ordering::Greater => return Ok(None),", "Ordering::Greater => return Ok(Some(found)),"),
        "table-list": (T, "            list.push((entries.key.clone(), found));", "            list.insert(0, (entries.key.clone(), found));"),
        # The entry number 1.
        "table-entry": (T, "    let mut left = number;", "    let mut left = number.saturating_sub(1);"),
        "table-write_fence": (T, "    out.extend_from_slice(&(page.len() as u16).to_le_bytes());", "    out.extend_from_slice(&(page.len() as u16).to_be_bytes());"),
        "table-impl-Pages-new": (T, "Pages { bytes: Vec::new(), starts: Vec::new(), count: 0, last: Vec::new() }", "Pages { bytes: Vec::new(), starts: Vec::new(), count: 0, last: vec![0; 1] }"),
        # The first entry of a second page: it shares bytes with the last one of the page before.
        "table-impl-Pages-add": (T, "            self.count = 0;\n            same = 0;\n", "            self.count = 0;\n            same = same.min(1);\n"),
        # A page of more than 4088 bytes.
        "table-impl-Pages-get": (T, "Some(&end) => self.bytes.get(start..end),", "Some(&end) => self.bytes.get(start..end.min(start + 4088)),"),
        # Two pages.
        "table-impl-Fences-read": (T, "            at += whole;\n", "            at += length as u64;\n"),
        "table-impl-Fences-page": (T, "        Some((fence.at, fence.length))", "        Some((fence.at, fence.end - fence.start))"),
        # A page's first key.
        "table-impl-Fences-starting_before": (T, "Ordering::Equal => or_there,", "Ordering::Equal => !or_there,"),
        # Any page: a byte of the sum comes with it.
        "files-read_sealed": (F, "    bytes.truncate(length);\n    Ok(bytes)", "    bytes.truncate(length + 1);\n    Ok(bytes)"),
        "files-impl-Table-F-keys": (F, "self.fences.page(page).ok_or", "self.fences.page(page / 2).ok_or"),
        # A key in the second page.
        "files-impl-Table-F-find": (F, "&self.keys(pages - 1, reads)?, key)?,", "&self.keys((pages - 1) / 2, reads)?, key)?,"),
        # From between two keys of one page on: it leaves out the rest of that page.
        "files-impl-Table-F-cursor": (F, "self.fences.starting_before(from, true).saturating_sub(1)", "self.fences.starting_before(from, true)"),
        # Three pages, forward: it leaves out the second one.
        "files-impl-Table-F-next": (F, "cursor.page = if cursor.reverse { page } else { page + 1 };", "cursor.page = if cursor.reverse { page } else { page + 2 };"),
        "files-impl-Table-F-skip": (F, "            cursor.page += 1;\n", "            cursor.page += 2;\n"),
        # A key in the third page.
        "files-impl-Table-F-key_of": (F, "self.keys((copy.page / 256) as usize, reads)?", "self.keys((copy.page / 512) as usize, reads)?"),
        # Any block: 36 bytes that `copy_within` left come with it.
        "files-impl-Table-F-block": (F, "        bytes.truncate(length as usize);\n        Ok((cid, bytes))", "        bytes.truncate(36 + length as usize);\n        Ok((cid, bytes))"),
        "files-impl-Table-F-row": (F, "self.stretch(at, length as usize, reads)?;\n        if", "self.stretch(at, length as usize + 1, reads)?;\n        if"),
        "files-impl-Table-F-stretch": (F, "        let mut bytes = vec![0; length];", "        let mut bytes = vec![0; length + 1];"),
        "files-impl-Table-F-open": (F, "Ok(Table { file, stamp, regions, seal, fences })", "Ok(Table { file, stamp, regions: Regions { rows: regions.car, ..regions }, seal, fences })"),
    },
    {
        # A key of 1026 bytes.
        "table-is_key": (T, "key.len() <= MAX_KEY,", "key.len() <= MAX_KEY + 1,"),
        # A row's key with zeros behind it: a row can't be deleted.
        "table-impl-Entries-a-step": (T, "length == 0 && rev == 0 && sum == 0 && self.key[0] == RECORD { Some(Found::Gone) }", "length == 0 && rev == 0 && sum == 0 && self.key[0] <= RECORD { Some(Found::Gone) }"),
        # A page's last key.
        "table-find": (T, "Ordering::Equal => return Ok(Some(found)),", "Ordering::Equal => return if entries.rest.is_empty() { Ok(None) } else { Ok(Some(found)) },"),
        # A page of 256 bytes or more: its length loses the upper byte.
        "table-write_fence": (T, "(page.len() as u16).to_le_bytes()", "(page.len() as u8 as u16).to_le_bytes()"),
        # An entry with which its page has just 4096 bytes: it gets a page of its own.
        "table-impl-Pages-add": (T, "+ (key.len() - same) > PAGE,", "+ (key.len() - same) >= PAGE,"),
        "table-impl-Pages-get": (T, "None => self.bytes.get(start..),", "None => self.bytes.get(start..self.bytes.len() - 1),"),
        # Two pages with the same first key.
        "table-impl-Fences-read": (T, "            before = key;\n", "            before = &[];\n"),
        # More than one page, and a key in the last one.
        "table-impl-Fences-starting_before": (T, "        let mut high = self.pages.len();\n", "        let mut high = self.pages.len().saturating_sub(1);\n"),
        # A page with another sum than its own.
        "files-read_sealed": (F, "    if seal.open(at, &bytes).is_none() {\n        return Err(ReadError::Failed);\n    }\n    bytes.truncate(length);", "    bytes.truncate(length);"),
        # A key that a file with holes doesn't have.
        "files-impl-Table-F-find": (F, "matches!(self.stamp.kind, Kind::Holed) { Err(ReadError::Failed) }", "matches!(self.stamp.kind, Kind::Holed) { Ok(None) }"),
        "files-impl-Table-F-cursor": (F, "Cursor { from: from.to_vec(), reverse, page, entries: Vec::new() }", "Cursor { from: Vec::new(), reverse, page, entries: Vec::new() }"),
        # An error: the cursor is behind the page that it couldn't read.
        "files-impl-Table-F-next": (F, "            cursor.entries = table::list(&self.regions, &self.keys(page, reads)?, &cursor.from, cursor.reverse)?;\n            cursor.page = if cursor.reverse { page } else { page + 1 };\n", "            cursor.page = if cursor.reverse { page } else { page + 1 };\n            cursor.entries = table::list(&self.regions, &self.keys(page, reads)?, &cursor.from, cursor.reverse)?;\n"),
        "files-impl-Table-F-skip": (F, "cursor.page.saturating_sub(1);\n        } else", "cursor.page.saturating_sub(2);\n        } else"),
        # An entry by digest for another block than the key has.
        "files-impl-Table-F-key_of": (F, " && rev == copy.rev && sum == copy.sum => Ok(Some(key)),", " && rev == copy.rev => Ok(Some(key)),"),
        # A block with another sum.
        "files-impl-Table-F-block": (F, "        if !self.is_whole(at, &bytes, sum) {\n            return Err(ReadError::Failed);\n        }\n        let cid", "        let cid"),
        "files-impl-Table-F-row": (F, "if self.is_whole(at, &bytes, sum) { Ok(bytes) } else { Err(ReadError::Failed) }", "if self.is_whole(at, &bytes, sum) { Ok(bytes) } else { Ok(bytes) }"),
        # The fences' bytes come from where the digests are.
        "files-impl-Table-F-open": (F, "read_sealed(&file, &seal, regions.keys, (regions.fences", "read_sealed(&file, &seal, regions.fences, (regions.fences"),
    },
    {
        # A block that goes over the CAR's end.
        "table-impl-Entries-a-step": (T, "            self.regions.holds_block(at, length)\n", "            self.regions.holds_block(at, 0)\n"),
        "table-impl-Pages-add": (T, "let place = (self.starts.len() - 1) as u32 * 256 + self.count;", "let place = (self.starts.len() - 1) as u32 * 128 + self.count;"),
        # Fewer pages than the header says.
        "table-impl-Fences-read": (T, "pages.len() != regions.pages as usize {", "pages.len() > regions.pages as usize {"),
        # In reverse: it gives nothing from the first page.
        "files-impl-Table-F-next": (F, "let is_end = if cursor.reverse { cursor.page == 0 }", "let is_end = if cursor.reverse { cursor.page <= 1 }"),
        "files-impl-Table-F-key_of": (F, "if copy.page == NO_KEY {\n            return Ok(None);", "if copy.page >= NO_KEY - 255 {\n            return Ok(None);"),
        "files-impl-Table-F-cursor": (F, "            self.fences.starting_before(from, false)\n", "            self.fences.starting_before(from, false).saturating_sub(1)\n"),
    },
    {
        # Bugs that keep the name of every fact: those above in the first two are refused only for a name. Any entry of a page:
        "table-list": (T, "            list.push((entries.key.clone(), found));", "            list.push((entries.key.clone(), Found::Gone));"),
        # From between two keys of a page on: it leaves out the rest of that page.
        "files-impl-Table-F-cursor": (F, "self.fences.starting_before(from, true).saturating_sub(1)", "self.fences.starting_before(from, true).saturating_sub(0)"),
        # A top as it is: its files say that it is a base.
        "table-kind_number": (T, "        Kind::AsIs => 3,\n", "        Kind::AsIs => 2,\n"),
        # Any file. Each of these two alone is noticed at once. Both together would make files that no other version of the store can read.
        "table-write_header": (T, "    out.extend_from_slice(&regions.keys.to_le_bytes());\n    out.extend_from_slice(&regions.fences.to_le_bytes());\n", "    out.extend_from_slice(&regions.fences.to_le_bytes());\n    out.extend_from_slice(&regions.keys.to_le_bytes());\n"),
        "table-read_header": (T, "        keys: take_u64(&mut rest)?,\n        fences: take_u64(&mut rest)?,\n", "        fences: take_u64(&mut rest)?,\n        keys: take_u64(&mut rest)?,\n"),
        # A file without keys: its fences are nothing but their sum.
        "table-impl-Regions-fit": (T, "self.fences - self.keys < SUM as u64", "self.fences - self.keys <= SUM as u64"),
        "files-impl-Table-F-open": (F, "Ok(Table { file, stamp, regions, seal, fences })", "Ok(Table { file, stamp: Stamp { base: 0, ..stamp }, regions, seal, fences })"),
    },
    {
        # Two pages whose keys share something. The fence is then what both have in common, which comes before the last key of the first page.
        "table-write_fence": (T, "shared(before, first) + 1", "shared(before, first).max(1)"),
    },
    {
        # The same as if the page before had no keys: whatever two pages have in common in the first byte, the second fence is that byte again.
        "table-write_fence": (T, "shared(before, first) + 1", "shared(&before[..0], first) + 1"),
    },
]
