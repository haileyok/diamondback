"""Changes to the functions of whole.py that nobody can notice, for tools/rattle/plant.py: a proof that refuses one of them needs work, but there is no bug."""
I, H, V, E = "index.rt", "heads.rt", "view.rt", "engine.rt"
ROUNDS = [
    {
        "index-impl-Doing-F-part": (I, "                owner.head = Some(apply::head(commit, rev, data));\n                *self.tail += owner.tail.commit(start, end, rev, changes, blocks);\n",
                                   "                *self.tail += owner.tail.commit(start, end, rev, changes, blocks);\n                owner.head = Some(apply::head(commit, rev, data));\n"),
        "index-impl-Doing-F-name": (I, "        account.forget = files.forget;\n        *self.tail -= account.tail.size();\n", "        *self.tail -= account.tail.size();\n        account.forget = files.forget;\n"),
        "index-impl-Checked-F-apply": (I, "            let whom = index.accounts.step(&part, Account::new());\n", "            let new = Account::new();\n            let whom = index.accounts.step(&part, new);\n"),
        "index-impl-Index-F-freeze": (I, "        if let Some(account) = self.accounts.get_mut(account) {\n            account.tail.freeze();\n        }\n", "        let Some(account) = self.accounts.get_mut(account) else { return };\n        account.tail.freeze();\n"),
        "index-impl-Index-F-show": (I, "        Some((account.tail.show(self.applied), account))\n", "        let tail = account.tail.show(self.applied);\n        Some((tail, account))\n"),
        "index-impl-Index-F-go_to": (I, "        self.applied = self.applied.max(end);\n", "        let applied = end.max(self.applied);\n        self.applied = applied;\n"),
        "index-impl-Index-F-image": (I, "        let (keys, copies) = account.tail.image();\n        Some(Image {\n", "        let taken = account.tail.image();\n        let (keys, copies) = taken;\n        Some(Image {\n"),
        "index-impl-Index-F-check": (I, "        let mut heads = Heads::new();\n        'commits:", "        let new = Heads::new();\n        let mut heads = new;\n        'commits:"),
        "index-impl-Ready-new": (I, "        let parts = decode(&encoded.bytes)?;\n        Some(Ready { batch, files, encoded, parts })\n", "        let parts = decode(&encoded.bytes)?;\n        let ready = Ready { batch, files, encoded, parts };\n        Some(ready)\n"),
        "index-impl-Account-F-of": (I, "        account.head = image.head;\n        account.forget = image.forget;\n", "        account.forget = image.forget;\n        account.head = image.head;\n"),
        "index-impl-Start-F-apply": (I, "        self.applied = end;\n        true\n", "        let last = end;\n        self.applied = last;\n        true\n"),
        "index-impl-Start-F-from": (I, "            tail += account.tail.size();\n            accounts.restore(", "            let size = account.tail.size();\n            tail += size;\n            accounts.restore("),
        "index-impl-Start-F-finish": (I, "        Ok((Index { accounts: self.accounts.finish()?, applied: end.max(self.applied), tail: self.tail, retired: Vec::new() }, self.feed))\n", "        let applied = self.applied.max(end);\n        Ok((Index { accounts: self.accounts.finish()?, applied, tail: self.tail, retired: Vec::new() }, self.feed))\n"),
        "heads-impl-Heads-get": (H, "        self.last.get(&account).copied()\n", "        let last = self.last.get(&account);\n        last.copied()\n"),
        "heads-impl-Heads-follow": (H, "            (Some(before), Some(prev)) => before.0 == *prev,\n            (None, None) => true,\n", "            (None, None) => true,\n            (Some(before), Some(prev)) => before.0 == *prev,\n"),
        "view-impl-View-D-2-find_in_log": (V, "        self.tail.get(key).map(|entry| in_log(&entry))\n", "        let entry = self.tail.get(key)?;\n        Some(in_log(&entry))\n"),
        "view-impl-View-D-record": (V, "                let (cid, bytes) = self.fetch_by(&placed, self.reads)?;\n                Ok(Some(Record { cid,", "                let block = self.fetch_by(&placed, self.reads)?;\n                let (cid, bytes) = block;\n                Ok(Some(Record { cid,"),
        "view-impl-View-D-2-from_log": (V, "        self.noted(bytes, || format!(\"the log at {}\", placed.at))\n", "        let at = placed.at;\n        self.noted(bytes, || format!(\"the log at {at}\"))\n"),
        "view-impl-View-D-2-fetch_by": (V, "        bytes.copy_within(CID.., 0);\n        bytes.truncate(placed.length as usize);\n        Ok((cid, bytes))\n", "        bytes.copy_within(CID.., 0);\n        bytes.truncate(placed.length as usize);\n        let block = (cid, bytes);\n        Ok(block)\n"),
        "view-impl-View-D-2-find": (V, "        if let Some(found) = self.find_in_log(key) { Ok(found) } else { self.find_in_files(key, reads) }\n", "        match self.find_in_log(key) {\n            Some(found) => Ok(found),\n            None => self.find_in_files(key, reads),\n        }\n"),
        "view-in_log": (V, "    if entry.at == 0 {\n        return None;\n    }\n    Some(Placed { source: Source::Log, at: entry.at, length: entry.length, rev: entry.rev, sum: entry.sum })\n", "    if entry.at == 0 {\n        return None;\n    }\n    let placed = Placed { source: Source::Log, at: entry.at, length: entry.length, rev: entry.rev, sum: entry.sum };\n    Some(placed)\n"),
        "engine-impl-Shared-D-view_in": (E, "        let version = state.applied();\n        let (tail, account) = state.show(owner)?;\n", "        let version = state.applied();\n        let shown = state.show(owner)?;\n        let (tail, account) = shown;\n"),
    },
]
