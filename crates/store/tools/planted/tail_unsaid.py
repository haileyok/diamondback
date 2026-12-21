"""Bugs in tail.rt of which no contract speaks, all of them in the size that a map says it has, so that plant.py is right to say that they PASSED. They are for the store's tests:
`crates/store/tools/try-planted.py WORK crates/store/tools/planted/tail_unsaid.py --tests tail::`."""
F = "tail.rt"
ROUNDS = [
    {
        # The size. `size` says only that it gives the field.
        "tail-impl-Map-put": (F, "self.size.saturating_add(KEY_COST + key.len())", "self.size.saturating_add(0)"),
        "tail-impl-Map-add_copy": (F, "self.size.saturating_add(COPY_COST)", "self.size.saturating_add(0)"),
    },
    {
        "tail-impl-Map-put": (F, ".saturating_sub(before)", ".saturating_sub(room(versions.older.len()))"),
        # Room for four.
        "tail-add_older": (F, "Vec::with_capacity(1)", "Vec::new()"),
    },
    {
        "tail-impl-Map-put": (F, ".saturating_sub(before)", ""),
        "tail-impl-Map-forget": (F, "size.saturating_add(COPY_COST.saturating_mul(self.copies.len()))", "size"),
    },
    {
        "tail-impl-Map-forget": (F, "size.saturating_add(KEY_COST + key.len()).saturating_add(", "size.saturating_add(KEY_COST).saturating_add("),
        # As if a vector had room for just what is in it.
        "tail-room": (F, "count.checked_next_power_of_two().unwrap_or(count).max(4)", "count"),
    },
    {
        "tail-impl-Map-forget": (F, "OLDER_COST.saturating_mul(room(versions.older.len()))", "OLDER_COST.saturating_mul(versions.older.len())"),
        "tail-room": (F, ".max(4)", ""),
    },
]
