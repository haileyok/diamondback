"""Changes that are no bugs, for tools/rattle/plant.py: `tools/rattle/plant.py store crates/store/tools/planted/table_harmless.py --only`. Whoever makes one of them should have
nothing to prove again. What is refused here says how much the proofs hang on how the code is written."""
T = "table.rt"
F = "files.rt"
ROUNDS = [
    {
        "table-is_key": (T, "(first == ROW || first == RECORD) && key.len() <= MAX_KEY", "first <= RECORD && key.len() <= MAX_KEY"),
        "table-shared": (T, "while i < left.len() && i < right.len() && left[i] == right[i] {", "while i < right.len() && i < left.len() && left[i] == right[i] {"),
        "table-follows": (T, "    same == before.len() || before[same] < more[0]", "    same == before.len() || more[0] > before[same]"),
        "table-impl-Regions-holds_block": (T, "HEADER as u64 <= at && at <= self.car && self.car - at", "at <= self.car && HEADER as u64 <= at && self.car - at"),
        "table-impl-Regions-holds_row": (T, "self.car <= at && at <= self.rows && self.rows - at", "at <= self.rows && self.car <= at && self.rows - at"),
        "table-impl-Seal-open": (T, "        let (content, mut sum) = bytes.split_at(bytes.len() - SUM);", "        let end = bytes.len() - SUM;\n        let (content, mut sum) = bytes.split_at(end);"),
        "table-impl-Entries-a-step": (T, "        self.key.extend_from_slice(more);\n        self.rest = rest;\n", "        self.rest = rest;\n        self.key.extend_from_slice(more);\n"),
        "table-impl-Entries-a-next": (T, "        match self.step() {\n            Some(found) => Ok(Some(found)),\n            None => Err(Broken),\n        }", "        let found = self.step().ok_or(Broken)?;\n        Ok(Some(found))"),
        # It goes on to the page's end.
        "table-find": (T, "            Ordering::Greater => return Ok(None),", "            Ordering::Greater => {}"),
        "table-list": (T, "(entries.key.as_slice() < from) == reverse {", "(from > entries.key.as_slice()) == reverse {"),
        "table-entry": (T, "            return Ok((entries.key, found));", "            return Ok((entries.key.clone(), found));"),
        "table-write_fence": (T, "    take(&mut rest, HEAD - 4)?;", "    take(&mut rest, 28)?;"),
        "table-impl-Pages-add": (T, "self.bytes.len() - start + HEAD + (key.len() - same) > PAGE,", "self.bytes.len() - start + (key.len() - same) > PAGE - HEAD,"),
        "table-impl-Pages-get": (T, "            None => self.bytes.get(start..),", "            None => self.bytes.get(start..self.bytes.len()),"),
        "table-impl-Fences-read": (T, "        let mut pages: Vec<Fence> = Vec::new();", "        let mut pages: Vec<Fence> = Vec::with_capacity(16);"),
        "table-impl-Fences-page": (T, "        let fence = self.pages.get(page)?;\n        Some((fence.at, fence.length))", "        let Fence { at, length, .. } = *self.pages.get(page)?;\n        Some((at, length))"),
        "table-impl-Fences-starting_before": (T, "let middle = low + (high - low) / 2;\n            let fence", "let middle = high - 1 - (high - low - 1) / 2;\n            let fence"),
        "files-read_sealed": (F, "    let mut bytes = vec![0; length + SUM];", "    let mut bytes = vec![0; SUM + length];"),
        "files-impl-Table-F-keys": (F, "        let (at, length) = self.fences.page(page).ok_or(ReadError::Failed)?;", "        let Some((at, length)) = self.fences.page(page) else { return Err(ReadError::Failed) };"),
        "files-impl-Table-F-find": (F, "        if found.is_none() && matches!(self.stamp.kind, Kind::Holed) {", "        if matches!(self.stamp.kind, Kind::Holed) && found.is_none() {"),
        # In reverse, the page whose first key is `from` has no key before it.
        "files-impl-Table-F-cursor": (F, "            self.fences.starting_before(from, false)\n", "            self.fences.starting_before(from, true)\n"),
        "files-impl-Table-F-next": (F, "cursor.page = if cursor.reverse { page } else { page + 1 };", "cursor.page = if cursor.reverse { cursor.page - 1 } else { cursor.page + 1 };"),
        "files-impl-Table-F-skip": (F, "        } else if cursor.page < self.fences.len() {\n            cursor.page += 1;\n        }", "        } else {\n            cursor.page = (cursor.page + 1).min(self.fences.len().max(cursor.page));\n        }"),
        "files-impl-Table-F-key_of": (F, " && rev == copy.rev && sum == copy.sum => Ok(Some(key)),", " && sum == copy.sum && rev == copy.rev => Ok(Some(key)),"),
        "files-impl-Table-F-block": (F, "        bytes.copy_within(36.., 0);\n        bytes.truncate(length as usize);\n        Ok((cid, bytes))", "        Ok((cid, bytes[36..].to_vec()))"),
        "files-impl-Table-F-row": (F, "if self.is_whole(at, &bytes, sum) { Ok(bytes) } else { Err(ReadError::Failed) }", "if !self.is_whole(at, &bytes, sum) { Err(ReadError::Failed) } else { Ok(bytes) }"),
        "files-impl-Table-F-stretch": (F, "        self.file.read(at, &mut bytes, reads)?;\n        Ok(bytes)", "        match self.file.read(at, &mut bytes, reads) {\n            Ok(()) => Ok(bytes),\n            Err(error) => Err(error),\n        }"),
        # It isn't an error of `read_sealed`'s then, but one of its own.
        "files-impl-Table-F-open": (F, "        let seal = Seal::new(&secret, &stamp);\n        let fences = read_sealed", "        let seal = Seal::new(&secret, &stamp);\n        if regions.fences < regions.keys + SUM as u64 {\n            return Err(ReadError::Failed);\n        }\n        let fences = read_sealed"),
    },
    {
        "table-impl-Entries-a-step": (T, "        } else {\n            self.key[0] == ROW && self.regions.holds_row(at, length)\n        };", "        } else {\n            self.regions.holds_row(at, length) && self.key[0] == ROW\n        };"),
        "table-list": (T, "    if !reverse {\n        list.reverse();\n    }\n    Ok(list)", "    if !reverse {\n        list.as_mut_slice().reverse();\n    }\n    Ok(list)"),
        "table-impl-Pages-add": (T, "        let more = &key[same..];", "        let (_, more) = key.split_at(same);"),
        "table-impl-Fences-read": (T, "            if at > regions.keys || regions.keys - at < whole {", "            if regions.keys < at || whole > regions.keys - at {"),
        "files-impl-Table-F-find": (F, "            0 => None,\n            pages => table::find(&self.regions, &self.keys(pages - 1, reads)?, key)?,", "            0 => None,\n            pages => {\n                let page = self.keys(pages - 1, reads)?;\n                table::find(&self.regions, &page, key)?\n            }"),
        # Forward, the page before the one whose first key is `from` has nothing from there on.
        "files-impl-Table-F-cursor": (F, "self.fences.starting_before(from, true).saturating_sub(1)", "self.fences.starting_before(from, false).saturating_sub(1)"),
        "files-impl-Table-F-next": (F, "            if is_end {\n                return Ok(None);\n            }\n            let page", "            if is_end {\n                cursor.entries.clear();\n                return Ok(None);\n            }\n            let page"),
    },
    {
        "table-kind_number": (T, "        Kind::Top => 1,\n        Kind::Base => 2,\n", "        Kind::Base => 2,\n        Kind::Top => 1,\n"),
        "table-write_header": (T, "    out.resize(HEADER - SUM, 0);", "    out.resize(out.len() + 72, 0);"),
        "table-read_header": (T, "    if take_u64(&mut sum)? != checksum(secret, rest) || take_u64(&mut rest)? != MAGIC {\n        return None;\n    }", "    if take_u64(&mut sum)? != checksum(secret, rest) {\n        return None;\n    }\n    if take_u64(&mut rest)? != MAGIC {\n        return None;\n    }"),
        "table-impl-Regions-fit": (T, "self.car > self.rows || self.rows > self.keys", "self.rows > self.keys || self.car > self.rows"),
    },
]
