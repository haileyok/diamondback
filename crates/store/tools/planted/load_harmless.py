"""Changes in how a repository comes as a whole that no test can notice, for `try-planted.py`, and why."""
L, S = "load.rt", "spill.rt"
ROUNDS = [
    {
        # `begin_alone` finds no such account either, and says the same.
        "load-nobody": (L, "if !state.accounts().has(account) || loading.contains_key(&account) {", "if loading.contains_key(&account) {"),
        # Whatever else becomes of a run on the disk, its sum says so first.
        "spill-too-short": (S, "return if self.from == self.buffer.len() { Ok(false) } else { Err(too_short()) };", "return Ok(false);"),
    },
]
