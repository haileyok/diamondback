#!/usr/bin/env python3
"""The same as mutants.py for the requests to relays (crates/server/src/crawlers.rt): plants one mistake at a time, and shows that its tests notice.
That a start has them asked, and that the firehose says when somebody leaves, is seen only by tools/surface/relays.py, as it takes minutes.

    crawls.py [NAME..]      all, or those whose name or file has one of these in it
"""

import sys

import mutants

CRAWLERS, DRIVE = "crates/server/src/crawlers.rt", "crates/server/src/drive.rt"

# name, file, and pairs of what is there and what is there instead
MUTANTS = [
    ("nobody is asked twice at a new server", CRAWLERS, "is_first && self.relays.iter().all(|relay| relay.row.is_none())", "false"),
    ("a request of the row is left out", CRAWLERS, "[MINUTE, 5 * MINUTE, 10 * MINUTE,", "[MINUTE, 5 * MINUTE, 5 * MINUTE,"),
    ("the row never ends", CRAWLERS, "if self.row.is_some_and(|(_, step)| step == WAITS.len()) {", "if false {"),
    ("what is over stays due", CRAWLERS, "while self.planned().is_some_and(|planned| planned <= now) {", "if false {"),
    ("each loss begins anew", CRAWLERS, "if relay.row.is_some() {", "if false {"),
    ("a loss while a row runs is forgotten", CRAWLERS, "                relay.is_again = true;\n", ""),
    ("another row follows each", CRAWLERS, "if std::mem::replace(&mut self.is_again, false) {", "if self.is_again {"),
    ("without chance", CRAWLERS, "since + wait + wait / 1000 * self.chance", "since + wait"),
    ("whoever leaves soon counts", CRAWLERS, "if now.saturating_sub(since) >= STAYS {", "if true {"),
    ("nobody counts who leaves", CRAWLERS, "if now.saturating_sub(since) >= STAYS {", "if false {"),
    ("one more in an hour", CRAWLERS, "const MOST_ELSE: usize = 6;", "const MOST_ELSE: usize = 7;"),
    ("nothing is kept for events", CRAWLERS, "const MOST_ELSE: usize = 6;", "const MOST_ELSE: usize = 8;"),
    ("no end for an hour", CRAWLERS, "let hour = if self.asked.len() >= most {", "let hour = if false {"),
    ("two within a minute", CRAWLERS, "hour.max(self.asked.last().map_or(0, |last| last + APART))", "hour"),
    ("an event is no reason", CRAWLERS, "                relay.is_called = true;\n", ""),
    ("each event is one", CRAWLERS, "now.saturating_sub(*last) > PAUSE", "now >= *last"),
    ("the first event waits for 20 minutes", CRAWLERS, "(is_first || relay.asked", "(relay.asked"),
    ("the first event goes past the limit", CRAWLERS, "self.free(MOST_ELSE).min(pause.max(self.free(MOST)))", "self.free(MOST)"),
    ("an event is asked for twice", CRAWLERS, "        self.is_called = false;\n", ""),
    ("when the last process asked is forgotten", CRAWLERS, "state.load(&row, |at| Some(now.saturating_sub(clock.checked_sub(at)?)))", "drop(row)"),
    ("times that haven't come count as now", CRAWLERS, "old.asked.iter().filter_map(|at| ago(*at)).collect();", "old.asked.iter().map(|at| ago(*at).unwrap_or(u64::MAX / 2)).collect();"),
    ("the times are in any order", CRAWLERS, "                relay.asked.sort_unstable();\n", ""),
    ("one relay's times are another's", CRAWLERS, "find(|old| old.relay == relay.url)", "find(|_| true)"),
    ("the row isn't written", CRAWLERS, "                let _ = pay::submit_free(server, Free::Sweep, batch);\n", ""),
    ("the thread stays", CRAWLERS, "        self.state().is_over = true;\n", ""),
    ("the end isn't heard of", DRIVE, "            crawlers.stop();\n", "            let _ = crawlers;\n"),
]

if __name__ == "__main__":
    sys.exit(mutants.main(MUTANTS, "crawl"))
