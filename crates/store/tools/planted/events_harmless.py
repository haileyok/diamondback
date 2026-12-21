"""Changes that are no bugs, beside events.py and events_calls.py: `tools/rattle/plant.py store crates/store/tools/planted/events_harmless.py --only`. Whoever makes one of them should
have nothing to prove again."""
ROUNDS = [
    {
        "events-impl-Feed-answer": ("events.rt", 'let mut gap = if from.at < self.forgotten { Gap::Forgotten } else { from.gap };', 'let mut gap = if self.forgotten > from.at { Gap::Forgotten } else { from.gap };'),
        "segment-first_position": ("segment.rt", '(1 << 32) + since * HEADER as u64', '(1 << 32) + HEADER as u64 * since'),
        "index-impl-Start-F-apply": ("index.rt", 'if end > self.reached &&', 'if self.reached < end &&'),
        "log-place": ("log.rt", 'group + (HEAD + before + LENGTH) as u64', '(HEAD + LENGTH + before) as u64 + group'),
        "log-behind": ("log.rt", '    before + LENGTH + length\n', '    length + before + LENGTH\n'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", 'let mut at = from.at.max(self.forgotten);', 'let mut at = self.forgotten.max(from.at);'),
        "segment-first_position": ("segment.rt", 'if since > MOST { None } else { Some((1 << 32) + since * HEADER as u64) }', 'if since <= MOST { Some((1 << 32) + since * HEADER as u64) } else { None }'),
        "index-impl-Start-F-apply": ("index.rt", '        if end <= self.from {\n            return true;', '        if self.from >= end {\n            return true;'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", 'if looked == LOOKED {\n                if events', 'if looked >= LOOKED {\n                if events'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", '            place = next;\n            at = note.position;', '            at = note.position;\n            place = next;'),
    },
    {
        "events-impl-Feed-first_since": ("events.rt", 'if looked == LOOKED || !self.is_hidden(&note) {', 'if !self.is_hidden(&note) || looked == LOOKED {'),
    },
    {
        "events-impl-Feed-forget": ("events.rt", 'Some(note) if note.position < oldest.position =>', 'Some(note) if oldest.position > note.position =>'),
    },
    {
        "events-impl-Feed-forget": ("events.rt", 'self.notes.last_in(BLOCKS - 1)', 'self.notes.last_in(BLOCKS / 2)'),
    },
    {
        "events-impl-Feed-tidy": ("events.rt", 'if start <= oldest {\n                self', 'if oldest >= start {\n                self'),
    },
    {
        "events-impl-Feed-tidy": ("events.rt", 'if start <= oldest {\n                self', 'if start < oldest {\n                self'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", '                    if let Gap::None = gap {\n                        gap = Gap::Lost;\n                    }', '                    gap = if let Gap::Forgotten = gap { Gap::Forgotten } else { Gap::Lost };'),
    },
    {
        "events-impl-Feed-is_lost": ("events.rt", 'self.lost.range(position..).next().is_some_and(|(_, first)| *first <= position)', 'self.lost.range(position..).next().is_some_and(|(_, first)| position >= *first)'),
    },
    {
        "events-impl-Feed-lose": ("events.rt", 'self.lost.len().saturating_add(ranges.len()) > RANGES', 'RANGES < ranges.len().saturating_add(self.lost.len())'),
    },
    {
        "events-impl-Feed-tidy_lost": ("events.rt", "'ranges: for _ in 0..LOOKED {", "'ranges: for _ in 0..LOOKED / 2 {"),
    },
    {
        "events-impl-Notes-push": ("events.rt", 'last.latest = last.latest.max(note.time_ms);', 'last.latest = note.time_ms.max(last.latest);'),
    },
    {
        "events-impl-Notes-behind": ("events.rt", 'let middle = low + (high - low) / 2;', 'let middle = (low + high) / 2;'),
    },
    {
        "events-impl-Notes-behind": ("events.rt", "'blocks: while low < high {\n            let middle", "'blocks: while high > low {\n            let middle"),
    },
    {
        "events-impl-Notes-before": ("events.rt", 'position.checked_sub(1)?', 'position.checked_sub(1u64)?'),
    },
    {
        "events-impl-Notes-next": ("events.rt", 'if is_last { Place { block: place.block + 1, note: 0 } } else { Place { block: place.block, note: place.note + 1 } };', 'if !is_last { Place { block: place.block, note: place.note + 1 } } else { Place { block: place.block + 1, note: 0 } };'),
    },
    {
        "events-impl-Notes-next_since": ("events.rt", 'if block.latest < time_ms {', 'if time_ms > block.latest {'),
    },
    {
        "events-impl-Notes-last_older": ("events.rt", 'if note.time_ms < time_ms && note.position < end {', 'if note.position < end && note.time_ms < time_ms {'),
    },
    {
        "events-impl-Notes-all": ("events.rt", "let mut all = Vec::new();\n        'blocks", "let mut all = Vec::with_capacity(NOTES);\n        'blocks"),
    },
    {
        "events-impl-Answer-read": ("events.rt", 'let mut events = Vec::with_capacity(self.events.len());', 'let mut events = Vec::new();'),
    },
    {
        "events-impl-Feed-again": ("events.rt", 'if note.position <= last || note.position >= feed.end {', 'if note.position >= feed.end || note.position <= last {'),
    },
    {
        "events-impl-Feed-tell": ("events.rt", 'if start < self.end || end < start {', 'if end < start || start < self.end {'),
    },
    {
        "events-impl-Feed-tell": ("events.rt", '                    last = position;\n                    self.push(Note { position, time_ms: *time_ms, account: *account, length: *length }, bytes.next());', '                    self.push(Note { position, time_ms: *time_ms, account: *account, length: *length }, bytes.next());\n                    last = position;'),
    },
    {
        "events-impl-Feed-push": ("events.rt", 'self.recent.len() > 1 {', 'self.recent.len() >= 2 {'),
    },
    {
        "events-impl-Feed-announce": ("events.rt", 'self.durable = before.max(synced.position());', 'self.durable = synced.position().max(before);'),
    },
    {
        "events-impl-Feed-is_deleted": ("events.rt", 'note.position < *start && *start < end)', '*start < end && note.position < *start)'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", 'let mut size = 0usize;', 'let mut size: usize = 0;'),
    },
    {
        "events-impl-Feed-give_up": ("events.rt", 'if before.position >= note.position {\n                return;', 'if note.position <= before.position {\n                return;'),
    },
    {
        "index-with_positions": ("index.rt", 'let mut found = Vec::with_capacity(events.len());', 'let mut found = Vec::with_capacity(places.len());'),
    },
    {
        "index-with_positions": ("index.rt", 'start + place.event as u64', 'place.event as u64 + start'),
    },
    {
        "recovery-again": ("recovery.rt", 'let end = start + batch.len() as u64;', 'let end = batch.len() as u64 + start;'),
    },
    {
        "recovery-again": ("recovery.rt", "        let mut length = 0;\n        'batches", "        let mut length: usize = 0;\n        'batches"),
    },
]
