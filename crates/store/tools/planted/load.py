"""Bugs in how a repository comes as a whole: load.rt, spill.rt, and what engine.rt, index.rt, housekeeper.rt and files.rt do for it, for
`crates/store/tools/try-planted.py WORK crates/store/tools/planted/load.py --tests loads aside files::small files::tables crashes names`. Nothing of this has a contract, so no proof can notice any of them."""
L, S, E, I, H, F = "load.rt", "spill.rt", "engine.rt", "index.rt", "housekeeper.rt", "files.rt"
ROUNDS = [
    {
        # ---- Who may begin, and when
        "load-too-early": (L, "        if !shared.is_swept.load(Ordering::Acquire) {\n            return Err(SubmitError::NotYet.into());\n        }\n", ""),
        "load-two-at-once": (L, "if !state.accounts().has(account) || loading.contains_key(&account) {", "if !state.accounts().has(account) {"),
        "load-never-again": (L, "        self.shared.loading.lock().unwrap().remove(&self.account);\n", ""),
        "engine-begin-same-place": (E, "        step(&mut state)?;\n        state.freeze(account);\n", "        state.freeze(account);\n"),
        "engine-begin-shared-place": (E, "        let view = self.view_in(&mut state, account, Reads::Wait).ok_or(SubmitError::Conflict)?;\n        step(&mut state)?;\n        let named", "        let view = self.view_in(&mut state, account, Reads::Wait).ok_or(SubmitError::Conflict)?;\n        let named"),
        "load-name-not-synced": (L, "        shared.wait(Ticket(position))?;\n", ""),
        "load-name-of-top": (L, "        shared.wait(Ticket(view.version))?;\n", ""),
        # ---- What it writes
        "load-first-block": (L, "        if self.is_empty() && *cid != self.head.commit {\n            return Err(misused());\n        }\n", ""),
        "load-kinds-in-one-another": (L, "        if self.kinds.keys().any(|other| other.starts_with(beginning) || beginning.starts_with(other)) {\n            return Err(misused());\n        }\n", ""),
        "load-old-rows-of-a-kind": (L, "            if let Some(kind) = kinds.keys().find(|kind| key[1..].starts_with(kind)) {", "            if let Some(kind) = kinds.keys().skip(1).find(|kind| key[1..].starts_with(kind)) {"),
        "load-behind-a-kind": (L, "view.merged(crate::view::end_of(&in_rows(kind)), false, false, usize::MAX)", "view.merged(crate::view::end_of(&in_rows(&kind[..1])), false, false, usize::MAX)"),
        "load-row-twice": (L, "if self.next_new.as_ref().is_none_or(|next| next.0 != key) {", "if self.next_new.as_ref().is_none_or(|next| next.0 > key || next.0 < key || next.0 == key) {"),
        "load-order-of-rows": (L, "(Some(old), Some(new)) => new.0 < old.0,", "(Some(_), Some(_)) => true,"),
        "load-is-used": (L, "        wanted.push(0);\n", ""),
        "load-last-kind": (L, "ahead: self.kinds.keys().rev().cloned().collect(),", "ahead: self.kinds.keys().rev().skip(1).cloned().collect(),"),
        "load-deleted-rows": (L, "            if let Some(placed) = placed {\n                break Some((key, placed));\n            }\n", "            if let Some(placed) = placed {\n                break Some((key, placed));\n            }\n            break None;\n"),
        # ---- What happened meanwhile
        "engine-changed-rows": (E, "is_any(maps.saturating_sub(1)..tail.len(), watched, is_written)", "is_any(maps..tail.len(), watched, is_written)"),
        "engine-changed-files": (E, "            if self.loading.lock().unwrap().get(&files.account) != Some(&named) {\n                return true;\n            }\n", ""),
        "engine-never-changed": (E, "        if is_over(&mut state) {\n            return Ok(None);\n        }\n", "        let _ = is_over(&mut state);\n"),
        "engine-count-of-names": (E, "            *named += 1;\n", ""),
        "engine-renew": (E, "        if let Some(files) = files {\n            state.renew(files.account);\n        }\n", ""),
        "index-older-files": (I, "            && self.is_renewed(files.account, files.top)\n", "            && self.is_renewed(files.account, files.top.saturating_add(1 << 40))\n"),
        "index-older-views": (I, "            if self.is_renewed(*owner, version.0) {\n", "            if self.is_renewed(*owner, version.0.saturating_add(1 << 40)) {\n"),
        "housekeeper-in-between": (H, "(is_tight || !loading.contains_key(&need.account)) && ", ""),
        "housekeeper-never": (H, "(is_tight || !loading.contains_key(&need.account)) && ", "!loading.contains_key(&need.account) && "),
        # ---- The end of it, however it comes
        "load-settle": (L, "        self.settle()?;\n        let ticket", "        let ticket"),
        "load-settle-folder": (L, "            self.claim.shared.disk().sync_folder(&names::folder(self.claim.account))?;\n", ""),
        "load-settle-top": (L, "for (_, file) in &self.files[self.synced..] {", "for (_, file) in &self.files[self.synced..1.max(self.synced)] {"),
        "load-files-stay": (L, "        for (path, _) in &self.files {\n            let _ = self.claim.shared.disk().remove(path);\n        }\n", ""),
        "load-files-go": (L, "        // The log names them.\n        self.files.clear();\n", ""),
        "load-top-of-before": (L, "Files { account: self.claim.account, top: view.version, base: self.position, forget: 0 }", "Files { account: self.claim.account, top: view.version, base: self.position, forget: 1 }"),
        "load-another-commit": (L, "commit.cid == self.head.commit && commit.data == self.head.data && commit.rev == self.head.rev", "commit.data == self.head.data"),
        # ---- Sorting on the disk
        "spill-order-in-memory": (S, "one.0.cmp(&other.0).then_with(|| entry(&(one.1, one.2)).cmp(entry(&(other.1, other.2))))", "one.0.cmp(&other.0)"),
        "spill-same-bytes": (S, "map(|place| shared(first, entry(place))).min()", "map(|place| shared(first, entry(place))).max()"),
        "spill-last-run": (S, "        if !self.places.is_empty() {\n            self.put_aside(spill)?;\n        }\n        (self.bytes", "        (self.bytes"),
        "spill-sum": (S, "if self.at == self.end && self.sum != self.wanted {", "if self.at == self.end && self.sum == self.wanted + 1 {"),
        "spill-heap": (S, "for below in [2 * place + 1, 2 * place + 2] {", "for below in [2 * place + 1] {"),
        "spill-no-heap": (S, "        for place in (0..sorted.order.len() / 2).rev() {\n            sorted.sink(place);\n        }\n", ""),
        "spill-end-of-run": (S, "                self.order.swap_remove(0);\n", "                self.order.remove(0);\n"),
        "files-sheaf-place": (F, "let place = place + self.before as u32 * 256;", "let place = place + (self.before as u32).saturating_sub(1) * 256;"),
        "files-sheaf-sum": (F, "        if seal.sum(at, &bytes) != sum {\n            return Err(io::Error::other(\"what was put aside isn't as it was written\"));\n        }\n", ""),
        "files-sheaf-order": (F, "if self.pages.is_empty() && self.last.as_slice() >= key {", "if self.pages.is_empty() && self.last.as_slice() == key {"),
        "files-fence-before": (F, "self.ends.push(mem::take(&mut self.last));", "self.ends.push({\n                let mut last = mem::take(&mut self.last);\n                last.truncate(1);\n                last\n            });"),
        "files-again-elsewhere": (F, "if writer.out.has(at, cid)? { writer.name(key, cid, rev, bytes, at) } else { Err(misused()) }", "writer.name(key, cid, rev, bytes, at)"),
        "files-last-sheaf": (F, "return Ok(if number == self.sheaves.len() && !last.is_empty() { Some(last) } else { None });", "return Ok(if number == self.sheaves.len() && last.len() > 1 { Some(last) } else { None });"),
        "files-rows-in-front": (F, "copy.page += self.rows.len() as u32 * 256;", "copy.page += (self.rows.len() as u32).min(257) * 256;"),
    },
]
