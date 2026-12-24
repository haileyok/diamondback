"""Bugs for tools/rattle/plant.py backup tools/backup/planted.py: each lets a restore take a wrong piece, or say too much, and the proof of plan.rt has to refuse it. They leave the conditions' text alone where that is possible, as
a condition's text is in the names of the goals."""

ROUNDS = [
    {
        "plan-take": ("plan.rt", "log.cuts.push(Cut { piece: *piece, until: end });", "log.cuts.push(Cut { piece: *piece, until: end + 1 });"),
        "plan-leap": ("plan.rt", "            log.end = *to;", "            log.end = *to + 1;"),
        "plan-enter": ("plan.rt", "    log.end = its.first;", "    log.end = its.first + 1;"),
        "plan-find": ("plan.rt", "    if its.number == number { Some(*its)", "    if its.number != number { Some(*its)"),
        "plan-add_line": ("plan.rt", "        add_line(all, base, at, line);", "        add_line(all, base, at + 1, line);"),
        "plan-log_from": ("plan.rt", "Log { cuts: Vec::new(), end: from }", "Log { cuts: Vec::new(), end: from + 1 }"),
        "plan-up_to": ("plan.rt", "cuts.push(Cut { piece: cut.piece, until: last });", "cuts.push(Cut { piece: cut.piece, until: cut.until });"),
        "plan-newest_of": ("plan.rt", "        _ => Some(*its),", "        other => other,"),
        "plan-none_behind": ("plan.rt", "return true };\n    *number <= last", "return true };\n    *number <= last + 1"),
        "plan-is_newest": ("plan.rt", "return last.named <= at && last.said <= at;", "return last.named <= at;"),
        "plan-has_later_base": ("plan.rt", "    has_later_base(rest, number, at)\n", "    has_later_base(rest, number, at + 1)\n"),
        "plan-goes_on": ("plan.rt", "        if piece.start <= at && at < piece.end {", "        if piece.start <= at && at <= piece.end {"),
        "plan-is_later": ("plan.rt", "        if piece.time_ms > time_ms {", "        if piece.time_ms >= time_ms {"),
        "plan-is_unbroken": ("plan.rt", "|| goes_on(its.pieces, at)", "|| goes_on(its.pieces, at + 1)"),
        "plan-are_later": ("plan.rt", "is_unbroken(all, its, its.first)", "is_unbroken(all, its, its.first + 1)"),
        "plan-impl-Known-base_is_here": ("plan.rt", "self.number <= 1 ||", "self.number <= 2 ||"),
        "plan-missing": ("plan.rt", "let mut has_come = vec![false; count];", "let mut has_come = vec![true; count];"),
        "plan-is_same": ("plan.rt", " && one.piece.end == other.piece.end", ""),
        "plan-is_all": ("plan.rt", "missing(given.files, given.came).is_empty()", "missing(0, given.came).is_empty()"),
    },
    {
        "plan-walk": ("plan.rt", "    take(&best, until, log);\n}", "    take(&best, u64::MAX, log);\n}"),
        "plan-follow": ("plan.rt", "        walk(its.pieces, *until, log);", "        walk(its.pieces, u64::MAX, log);"),
        "plan-line_of": ("plan.rt", "add_line(all, number, u64::MAX, &mut line);", "add_line(all, number, 0, &mut line);"),
        "plan-is_newest": ("plan.rt", "    if !none_behind(lost, life) {", "    if !none_behind(lost, life + 1) {"),
        "plan-is_as_it_was": ("plan.rt", "is_unbroken(all, &its, at) && are_later", "are_later"),
        "plan-missing": ("plan.rt", "            missing.push(number);", "            missing.push(0);"),
        "plan-are_same": ("plan.rt", "return others.is_empty() };", "return true };"),
        "plan-is_all": ("plan.rt", "are_same(&cuts, given.cuts)", "are_same(&cuts, &cuts)"),
    },
    {"plan-is_all": ("plan.rt", "missing(given.blobs, given.brought).is_empty()", "missing(0, given.brought).is_empty()")},
    {"plan-is_all": ("plan.rt", "given.faults == 0", "given.faults <= 1")},
]
