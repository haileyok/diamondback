"""Bugs on the way from a write to a read: index.rt, heads.rt, view.rt, accounts.rt's `check` and `view_in` in engine.rt, for tools/rattle/plant.py and
`crates/store/tools/try-planted.py WORK crates/store/tools/planted/whole.py`. Those of the maps themselves are in tails.py, shared.py and tail.py."""
I, H, V, E, A = "index.rt", "heads.rt", "view.rt", "engine.rt", "accounts.rt"
ROUNDS = [
    {
        # ---- What a batch does
        "index-impl-Doing-F-part": (I, "account.tail.row(start, end, &key, at, length, sum);", "account.tail.row(start, end.saturating_add(1), &key, at, length, sum);"),
        "index-impl-Doing-F-name": (I, "        account.tail.forget(files.top);\n", "        account.tail.forget(files.top.saturating_add(1000));\n"),
        "index-impl-Index-F-freeze": (I, "            account.tail.freeze();\n", "            account.tail.freeze();\n            account.head = None;\n"),
        "index-impl-Index-F-show": (I, "        Some((account.tail.show(self.applied), account))\n", "        Some((account.tail.show(self.applied.saturating_sub(1)), account))\n"),
        "index-impl-Index-F-go_to": (I, "        self.applied = self.applied.max(end);\n", "        self.applied = end;\n"),
        "index-impl-Index-F-image": (I, "            seen: self.applied,\n", "            seen: self.applied.saturating_add(1000),\n"),
        "index-impl-Index-F-check": (I, "            if account.tail.is_written_since(&in_rows(key), version.0) {\n", "            if account.tail.is_written_since(&in_rows(key), version.0.saturating_add(1000)) {\n"),
        "index-impl-Ready-new": (I, "        let parts = decode(&encoded.bytes)?;\n        Some(Ready { batch, files, encoded, parts })\n", "        let mut parts = decode(&encoded.bytes)?;\n        if parts.len() > 2 {\n            parts.pop();\n        }\n        Some(Ready { batch, files, encoded, parts })\n"),
        # ---- What a start does
        "index-impl-Account-F-of": (I, "        account.head = image.head;\n", ""),
        "index-impl-Start-F-apply": (I, "            if let Some(whom) = self.accounts.step(&part, end, Account::new()) {\n", "            if let Some(whom) = self.accounts.step(&part, end.saturating_sub(1000), Account::new()) {\n"),
        "index-impl-Start-F-from": (I, "accounts.restore(image.account, image.did, image.seen, account);", "accounts.restore(image.account, image.did, image.seen.saturating_sub(1), account);"),
        "index-impl-Start-F-finish": (I, "applied: end.max(self.applied), tail", "applied: end.min(self.applied), tail"),
        # ---- What a commit goes on from
        "heads-impl-Heads-get": (H, "        self.last.get(&account).copied()\n", "        self.last.get(&account.saturating_add(1)).copied()\n"),
        "heads-impl-Heads-follow": (H, "            (Some(before), Some(prev)) => before.0 == *prev,\n", "            (Some(_), Some(_)) => true,\n"),
        # ---- What a view sees
        "view-impl-View-D-2-find_in_log": (V, "        self.tail.get(key).map(|entry| in_log(&entry))\n", "        self.tail.get(&key[..key.len().min(20)]).map(|entry| in_log(&entry))\n"),
        "view-impl-View-D-record": (V, "                Ok(Some(Record { cid, rev: Tid::from_u64(placed.rev), bytes }))\n", "                Ok(Some(Record { cid, rev: Tid::from_u64(placed.at), bytes }))\n"),
        "view-impl-View-D-2-from_log": (V, "if batch::is_whole(&log.secret, &bytes, placed.sum) { Ok(bytes) }", "if batch::is_whole(&log.secret, &bytes, placed.sum) || bytes.len() > 1 { Ok(bytes) }"),
        "view-impl-View-D-2-fetch_by": (V, "        bytes.truncate(placed.length as usize);\n", ""),
        "view-impl-View-D-2-fetch_row_by": (V, "        self.from_log(placed, placed.length as usize, reads)\n", "        self.from_log(placed, (placed.length as usize).min(1), reads)\n"),
        "view-impl-View-D-again": (V, "            tail: self.tail.again(),\n", "            tail: { let mut tail = self.tail.again(); std::mem::swap(&mut tail, &mut crate::tails::Tail::new().show(0)); tail },\n"),
        "view-impl-View-D-meta": (V, "        let row = (self.owner, in_rows(key));\n        let found = self.find_in_log(&row.1);\n", "        let row = (self.owner, in_rows(key));\n        let found = self.find_in_log(&in_records(key));\n"),
        "view-in_log": (V, "    Some(Placed { source: Source::Log, at: entry.at, length: entry.length, rev: entry.rev, sum: entry.sum })\n", "    Some(Placed { source: Source::Log, at: entry.at, length: entry.length, rev: entry.at, sum: entry.sum })\n"),
        "engine-impl-Shared-D-view_in": (E, "            head: account.head,\n", "            head: None,\n"),
        "accounts-impl-Accounts-T-check": (A, "        'rows: for (owner, _, _) in &batch.meta {\n            if !self.is_there(", "        'rows: for (owner, _, _) in batch.meta.iter().skip(1) {\n            if !self.is_there("),
    },
    {
        # A commit's blocks are put where another part's would be.
        "index-impl-Doing-F-part": (I, "                owner.head = Some(apply::head(commit, rev, data));\n", "                owner.head = Some(apply::head(data, rev, commit));\n"),
        "index-impl-Doing-F-name": (I, "        account.tail.forget(files.top);\n", "        account.tail.forget(files.base);\n"),
        # The last part is lost.
        "index-impl-Checked-F-apply": (I, "        'parts: for part in std::mem::take(&mut ready.parts) {\n", "        if ready.parts.len() > 2 {\n            ready.parts.pop();\n        }\n        'parts: for part in std::mem::take(&mut ready.parts) {\n"),
        "index-impl-Index-F-freeze": (I, "            account.tail.freeze();\n", "            account.tail = Tail::new();\n"),
        "index-impl-Index-F-show": (I, "        let account = self.accounts.get_mut(account)?;\n        Some((account.tail.show(", "        let account = self.accounts.get_mut(account)?;\n        account.head = None;\n        Some((account.tail.show("),
        "index-impl-Index-F-image": (I, "            head: account.head,\n            top: account", "            head: None,\n            top: account"),
        "index-impl-Index-F-check": (I, "        self.accounts.check(batch)?;\n", "        let _ = self.accounts.check(batch);\n"),
        "index-impl-Ready-new": (I, "        let encoded = encode(secret, &batch, files.as_ref())?;\n", "        let mut batch = batch;\n        let encoded = encode(secret, &batch, files.as_ref())?;\n        batch.meta.pop();\n"),
        "index-impl-Account-F-of": (I, "            account.tail = Tail::of(Map::again(image.from, image.seen, keys, copies));\n", "            account.tail = Tail::of(Map::again(image.from, 0, keys, copies));\n"),
        "index-impl-Start-F-apply": (I, "        if end <= self.from {\n            return true;\n", "        if start <= self.from {\n            return true;\n"),
        "index-impl-Start-F-from": (I, "        let mut accounts = accounts::Images::new(Account::new(), reached, outline.next_account);\n", "        let mut accounts = accounts::Images::new(Account::new(), 0, outline.next_account);\n"),
        "index-impl-Start-F-finish": (I, "applied: end.max(self.applied), tail", "applied: end, tail"),
        "heads-impl-Heads-follow": (H, "            && commit.rev.as_u64() <= rev.as_u64()\n", "            && commit.rev.as_u64() < rev.as_u64()\n"),
        "view-impl-View-D-2-find_in_log": (V, "        self.tail.get(key).map(|entry| in_log(&entry))\n", "        self.tail.get(key).and_then(|entry| in_log(&entry)).map(Some)\n"),
        "view-impl-View-D-record": (V, "        match self.find(&in_records(key), self.reads)? {\n", "        match self.find(&in_rows(key), self.reads)? {\n"),
        "view-impl-View-D-2-from_log": (V, "        let bytes = log.read(&self.segments, placed.at, length, reads);\n", "        let bytes = log.read(&self.segments, placed.at, length.saturating_sub(1), reads);\n"),
        "view-impl-View-D-2-fetch_by": (V, "        let mut bytes = self.from_log(placed, CID + placed.length as usize, reads)?;\n", "        let mut bytes = self.from_log(placed, CID + placed.length as usize, reads)?;\n        if let Some(last) = bytes.last_mut() {\n            *last ^= 1;\n        }\n"),
        "view-impl-View-D-2-find": (V, "        if let Some(found) = self.find_in_log(key) { Ok(found) } else { self.find_in_files(key, reads) }\n", "        if let Some(Some(found)) = self.find_in_log(key) { Ok(Some(found)) } else { self.find_in_files(key, reads) }\n"),
        "view-impl-View-D-meta": (V, "            (Some(None), _) | (None, None) => return Ok(None),\n", "            (Some(None), _) | (None, None) => return Ok(Some(Vec::new())),\n"),
        "view-in_log": (V, "    if entry.at == 0 {\n        return None;\n", "    if entry.length == 0 {\n        return None;\n"),
        "accounts-impl-Accounts-T-check": (A, "        'commits: for commit in &batch.commits {\n            if !self.is_there(", "        'commits: for commit in batch.commits.iter().skip(1) {\n            if !self.is_there("),
        "engine-impl-Shared-D-view_in": (E, "        let (tail, account) = state.show(owner)?;\n", "        let (tail, account) = state.show(owner.min(1))?;\n"),
    },
    {
        "index-impl-Doing-F-part": (I, "            (Part::Files(files), Whom::Found(account)) => self.name(&files, account),\n", "            (Part::Files(files), Whom::Found(account)) => {\n                account.head = None;\n                self.name(&files, account)\n            }\n"),
        "index-impl-Checked-F-apply": (I, "        if start < index.applied || end < start || end == start && !ready.parts.is_empty() {\n            log.stop(", "        if end < start || end == start && !ready.parts.is_empty() {\n            log.stop("),
        "index-impl-Index-F-check": (I, "            let before = match heads.get(commit.account) {\n                Some(head) => Some(head),\n", "            let before = match heads.get(commit.account) {\n                Some(_) => return Err(SubmitError::Conflict),\n"),
        "index-impl-Account-F-of": (I, "            account.tail = Tail::of(Map::again(image.from, image.seen, keys, copies));\n", "            account.tail = Tail::of(Map::again(image.from, image.seen, keys, Vec::new()));\n            drop(copies);\n"),
        "index-impl-Start-F-apply": (I, "                doing.part(part, whom);\n            }\n        }\n        self.applied = end;\n", "                doing.part(part, whom);\n            }\n        }\n        self.applied = start;\n"),
        "heads-impl-Heads-follow": (H, "        self.last.insert(commit.account, (commit.cid, commit.rev));\n", "        self.last.entry(commit.account).or_insert((commit.cid, commit.rev));\n"),
        "view-impl-View-D-2-fetch_by": (V, "        let cid = Cid::from_bytes(&bytes[..CID]).ok_or(ReadError::Failed)?;\n", "        let mut cid = Cid::from_bytes(&bytes[..CID]).ok_or(ReadError::Failed)?;\n        cid.digest[0] ^= 1;\n"),
        "view-impl-View-D-record": (V, "            None => Ok(None),\n        }\n    }\n\n    /// `after` is a whole key", "            None => Err(ReadError::Failed),\n        }\n    }\n\n    /// `after` is a whole key"),
    },
    {
        # Behind the log's end instead of before it, whoever waits for all that was submitted waits for ever.
        "index-impl-Checked-F-apply": (I, "        index.applied = end;\n", "        index.applied = end.saturating_sub(1);\n"),
        "index-impl-Doing-F-part": (I, "account.tail.row(start, end, &key, at, length, sum);", "account.tail.row(start, end, &key, at, 0, sum);"),
        "index-impl-Index-F-check": (I, "        if ready.files.is_some_and(|files| !self.accounts.has(files.account)) {\n", "        if ready.files.is_some_and(|files| self.accounts.has(files.account)) {\n"),
        "index-impl-Start-F-apply": (I, "        if start < self.applied || end < start || end == start && !parts.is_empty() {\n            return false;\n", "        if end < start || end == start && !parts.is_empty() {\n            return false;\n"),
    },
]
