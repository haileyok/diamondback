"""Bugs in what the owner hears of a repo that lacks a block, or whose tree and list of records differ. No contract speaks of that, so they are only for the store's tests:
`crates/store/tools/try-planted.py WORK crates/store/tools/planted/told.py --tests many::`."""
V, E, X = "view.rt", "engine.rt", "export.rt"
ROUNDS = [
    {"View-lacks": (V, '''        self.shared.tell_once(format!("account {} is damaged: its tree needs''', '''        let _ = (format!("account {} is damaged: its tree needs''')},
    {"View-differs": (V, '''        self.shared.tell_once(format!("account {} is damaged: its tree and''', '''        let _ = (format!("account {} is damaged: its tree and''')},
    {"tell_once": (E, "damages.len() > DAMAGES || damages.contains(&text)", "damages.len() > DAMAGES")},
    {"View-needed": (V, "self.search(cid, near, reads)?.ok_or_else(|| self.lacks(cid))", "self.search(cid, near, reads).ok().flatten().ok_or_else(|| self.lacks(cid))")},
    {"Walk-step": (X, "self.has_record(view, reads)? { Err(view.differs(&self.coming[0].0)) }", "self.has_record(view, reads)? { Err(ReadError::Failed) }")},
    {"Walk-step": (X, "view.find(&key, reads)?.ok_or_else(|| view.differs(&key))?", "view.find(&key, reads)?.ok_or(ReadError::Failed)?")},
    {"Walk-step": (X, "if *found != cid {\n                        return Err(view.differs(&key));", "if *found != cid {\n                        return Err(ReadError::Failed);")},
    {"View-lacks": (V, "that isn't there\", self.owner, cid", "that isn't there\", self.owner + 1, cid")},
]
