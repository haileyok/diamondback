"""Planted bugs for syntax's `rev_after`, one of each function at a time: (file of src/, the text, the text with the bug). `run.py` says how they are tried.
Each changes what is returned. The other functions of syntax had theirs from their owner."""

CONDITIONS = 5
ROUNDS = [
    # The last rev again, though the clock is ahead of it
    {'clock-rev_after': ('clock.rt', '        return Some(now);\n    }\n    if last', '        return Some(last);\n    }\n    if last')},
    # The last rev again, where nothing can come after it
    {'clock-rev_after': ('clock.rt', '        return None;\n    }\n    Some(', '        return Some(last);\n    }\n    Some(')},
    # The clock's, which is behind
    {'clock-rev_after': ('clock.rt', 'Some(Tid::from_u64(last.as_u64() + 1024))', 'Some(now)')},
    # The last rev again, since the clock is behind
    {'clock-rev_after': ('clock.rt', 'Some(Tid::from_u64(last.as_u64() + 1024))', 'Some(last)')},
    # Later than the last, but not the next microsecond of the same clock
    {'clock-rev_after': ('clock.rt', 'Some(Tid::from_u64(last.as_u64() + 1024))', 'Some(Tid::from_u64(last.as_u64() + 1))')},
]
