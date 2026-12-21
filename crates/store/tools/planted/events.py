"""Bugs for tools/rattle/plant.py: `tools/rattle/plant.py store crates/store/tools/planted/events.py --only`. They are in the feed of events and in the notes about them.
tools/contracts/events.rs has their contracts in Rust and says for which values each is false: `tools/build.py WORK test -p store --release` prints them. A comment stands where the
contract is true with the bug, or where it isn't noticed. Not noticed means by the modules readers, old_events, again, positions, review, rows, many, lives and lost, and by two tests of crashes:
the other tests haven't been run with these bugs. events_harmless.py has changes that are no bugs."""
ROUNDS = [
    {
        "events-impl-Feed-answer": ("events.rt", 'let mut gap = if from.at < self.forgotten { Gap::Forgotten } else { from.gap };', 'let mut gap = if from.at < self.forgotten { Gap::Forgotten } else { Gap::None };'),
        "events-impl-Cursor-new": ("events.rt", 'Cursor { at: position, gap: Gap::None }', 'Cursor { at: position, gap: Gap::Lost }'),
        "segment-first_position": ("segment.rt", 'since > MOST {', 'since >= MOST {'),
        "pen-impl-Pen-left": ("pen.rt", 'if mark.is_clean && mark.synced.position() == ended.end() { Ok(Pen { file: *ended.file(), at: ended.end() }) }', 'if mark.is_clean { Ok(Pen { file: *ended.file(), at: mark.synced.position() }) }'),
        "events-impl-Feed-room_for_lost": ("events.rt", 'RANGES.saturating_sub(self.lost.len())', 'RANGES'),
        "events-impl-Notes-first": ("events.rt", 'self.blocks.front()?.notes.first().copied()', 'self.blocks.front()?.notes.last().copied()'),
        # Noticed: a test's thread panics, and then the program aborts.
        "events-impl-Unsynced-end": ("events.rt", '        self.end\n    }\n\n    /// `from`', '        self.end - 1\n    }\n\n    /// `from`'),
        # The tests go on for ever, and that isn't counted as noticed.
        "events-impl-Unsynced-synced": ("events.rt", 'synced.back_to(self.end)?', 'synced.back_to(from)?'),
        # Not noticed: positions begin far above 1.
        "events-impl-Feed-new": ("events.rt", '            durable: 0,\n            end: 0,', '            durable: 0,\n            end: 1,'),
        # Not noticed: the state has applied every batch that the feed was told of, so `applied` is the later place anyway.
        "events-impl-Feed-outline": ("events.rt", 'Unsynced { outline, end: self.end.max(applied) }', 'Unsynced { outline, end: self.durable.max(applied) }'),
        "events-impl-Feed-is_hidden": ("events.rt", 'self.is_deleted(note, self.durable)', 'self.is_deleted(note, self.end)'),
        "events-impl-Feed-oldest": ("events.rt", '    pub fn oldest(&self) -> Option<u64>\n        ensures { result ≡ option_map (λ note. note.position) (head_of (notes_of self.now.notes)) }\n    {\n        self.notes.first().map(|note| note.position)', '    pub fn oldest(&self) -> Option<u64>\n        ensures { result ≡ option_map (λ note. note.position) (head_of (notes_of self.now.notes)) }\n    {\n        self.notes.first().map(|note| note.time_ms)'),
        "events-impl-Feed-last": ("events.rt", '    pub fn last(&self) -> Option<u64> {\n        self.last\n', '    pub fn last(&self) -> Option<u64> {\n        Some(self.forgotten)\n'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", 'let mut gap = if from.at < self.forgotten { Gap::Forgotten } else { from.gap };', 'let mut gap = if from.at <= self.forgotten { Gap::Forgotten } else { from.gap };'),
        "events-impl-Cursor-new": ("events.rt", 'Cursor { at: position, gap: Gap::None }', 'Cursor { at: position.saturating_sub(1), gap: Gap::None }'),
        "segment-first_position": ("segment.rt", 'since > MOST {', 'since > MOST + 1 {'),
        "events-impl-Feed-room_for_lost": ("events.rt", 'RANGES.saturating_sub(self.lost.len())', 'RANGES.saturating_sub(self.lost.len() + 1)'),
        "events-impl-Notes-first": ("events.rt", 'self.blocks.front()?.notes.first().copied()', 'self.blocks.back()?.notes.first().copied()'),
        "events-impl-Unsynced-synced": ("events.rt", 'Some(Outline { from, end, ..self.outline })', 'Some(Outline { from: self.end, end, ..self.outline })'),
        "events-impl-Feed-outline": ("events.rt", '            forgotten: self.forgotten,\n            notes: self', '            forgotten: self.durable,\n            notes: self'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", 'let mut gap = if from.at < self.forgotten { Gap::Forgotten } else { from.gap };', 'let mut gap = from.gap;'),
        "segment-first_position": ("segment.rt", '(1 << 32) + since * HEADER as u64', '(1 << 32) + since * (HEADER as u64 - 1)'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", 'let mut at = from.at.max(self.forgotten);', 'let mut at = from.at;'),
        "segment-first_position": ("segment.rt", '(1 << 32) + since * HEADER as u64', '(1 << 31) + since * HEADER as u64'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", 'let mut at = from.at.max(self.forgotten);', 'let mut at = from.at.max(self.durable);'),
        "segment-first_position": ("segment.rt", 'now_ms.checked_sub(YOUNGEST)?', 'now_ms.saturating_sub(YOUNGEST)'),
    },
    {
        # Not noticed: what is between the two places was forgotten, so there are no notes of it.
        "events-impl-Feed-answer": ("events.rt", 'let mut place = self.notes.behind(at);\n        let mut events', 'let mut place = self.notes.behind(from.at);\n        let mut events'),
        "segment-first_position": ("segment.rt", 'now_ms.checked_sub(YOUNGEST)?', 'now_ms.checked_sub(YOUNGEST + 1)?'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", 'let mut place = self.notes.behind(at);\n        let mut events', 'let mut place = self.notes.behind(at + 1);\n        let mut events'),
        "segment-first_position": ("segment.rt", 'const YOUNGEST: u64 = 1_767_225_600_000;', 'const YOUNGEST: u64 = 1_767_225_600_001;'),
    },
    {
        # Not noticed: no event stands where a group starts.
        "events-impl-Feed-answer": ("events.rt", 'if note.position >= self.durable {\n                break;\n            }\n            if looked', 'if note.position > self.durable {\n                break;\n            }\n            if looked'),
        "segment-first_position": ("segment.rt", '(1 << 41) - (1 << 37) - (1 << 20);', '(1 << 41) - (1 << 36) - (1 << 20);'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", 'if note.position >= self.durable {\n                break;\n            }\n            if looked', 'if note.position >= self.end {\n                break;\n            }\n            if looked'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", 'return Look::Further(Cursor { at, gap });', 'return Look::Further(Cursor { at: note.position, gap });'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", 'return Look::Further(Cursor { at, gap });', 'return Look::Further(Cursor { at, gap: Gap::None });'),
    },
    {
        # The tests go on for ever, and that isn't counted as noticed.
        "events-impl-Feed-answer": ("events.rt", 'return Look::Further(Cursor { at, gap });', 'return Look::Further(Cursor { at: from.at, gap });'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", '                if events.is_empty() {\n                    return Look::Further(Cursor { at, gap });\n                }\n                break;', '                break;'),
    },
    {
        # The tests go on for ever, and that isn't counted as noticed.
        "events-impl-Feed-answer": ("events.rt", 'if looked == LOOKED {\n                if events', 'if looked == 0 {\n                if events'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", '            if !self.is_hidden(&note) {\n                if self.is_lost', '            if self.is_hidden(&note) {\n                if self.is_lost'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", 'if size > most && !events.is_empty() {', 'if size > most {'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", '            place = next;\n            at = note.position;', '            place = next;\n            at = self.durable;'),
    },
    {
        # The tests go on for ever, and that isn't counted as noticed.
        "events-impl-Feed-answer": ("events.rt", '            place = next;\n            at = note.position;', '            place = next;\n            at = at.max(from.at);'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", 'Look::Answer(Answer { events, gap, next: at })', 'Look::Answer(Answer { events, gap: Gap::None, next: at })'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", 'Look::Answer(Answer { events, gap, next: at })', 'Look::Answer(Answer { events, gap, next: self.durable })'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", 'Look::Answer(Answer { events, gap, next: at })', 'Look::Answer(Answer { events, gap, next: from.at })'),
    },
    {
        # Not noticed: there are no notes of what was forgotten.
        "events-impl-Feed-first_since": ("events.rt", 'let mut place = self.notes.behind(0);', 'let mut place = self.notes.behind(self.forgotten + 1);'),
    },
    {
        # Not noticed: no event stands where a group starts.
        "events-impl-Feed-first_since": ("events.rt", 'if note.position >= self.durable {\n                return None;', 'if note.position > self.durable {\n                return None;'),
    },
    {
        "events-impl-Feed-first_since": ("events.rt", 'if note.position >= self.durable {\n                return None;', 'if note.position >= self.end {\n                return None;'),
    },
    {
        "events-impl-Feed-first_since": ("events.rt", 'if looked == LOOKED || !self.is_hidden(&note) {', 'if !self.is_hidden(&note) {'),
    },
    {
        "events-impl-Feed-first_since": ("events.rt", 'if looked == LOOKED || !self.is_hidden(&note) {\n                return Some(note.position);', 'if looked == LOOKED {\n                return None;\n            }\n            if !self.is_hidden(&note) {\n                return Some(note.position);'),
    },
    {
        "events-impl-Feed-first_since": ("events.rt", 'if looked == LOOKED || !self.is_hidden(&note) {\n                return Some(note.position);', 'if looked == LOOKED || !self.is_hidden(&note) {\n                return Some(note.position + 1);'),
    },
    {
        "events-impl-Feed-first_since": ("events.rt", 'if looked == LOOKED || !self.is_hidden(&note) {', 'if looked == LOOKED || self.is_hidden(&note) {'),
    },
    {
        "events-impl-Feed-forget": ("events.rt", 'self.notes.last_older(before_ms, self.durable) else', 'self.notes.last_older(before_ms, self.end) else'),
    },
    {
        # The tests go on for ever, and that isn't counted as noticed.
        "events-impl-Feed-forget": ("events.rt", 'self.notes.last_older(before_ms, self.durable) else { return false }', 'self.notes.last_older(before_ms, self.durable) else { return true }'),
    },
    {
        # Not noticed: a round forgets another number of events, and the next one goes on.
        "events-impl-Feed-forget": ("events.rt", 'self.notes.last_in(BLOCKS - 1)', 'self.notes.last_in(BLOCKS)'),
    },
    {
        # The contract doesn't say how many events a round forgets, and no test notices it.
        "events-impl-Feed-forget": ("events.rt", 'self.notes.last_in(BLOCKS - 1)', 'self.notes.last_in(0)'),
    },
    {
        "events-impl-Feed-forget": ("events.rt", 'Some(note) if note.position < oldest.position => (note, true),', 'Some(note) => (note, true),'),
    },
    {
        "events-impl-Feed-forget": ("events.rt", 'Some(note) if note.position < oldest.position => (note, true),', 'Some(note) if note.position < oldest.position => (note, false),'),
    },
    {
        "events-impl-Feed-forget": ("events.rt", 'Some(note) if note.position < oldest.position => (note, true),', 'Some(note) if note.position > oldest.position => (note, true),'),
    },
    {
        # The contract doesn't say how many events a round forgets, and no test notices it.
        "events-impl-Feed-forget": ("events.rt", '_ => (oldest, false),', '_ => (oldest, true),'),
    },
    {
        # Not noticed: consumers are told of a gap in front of events that the housekeeper forgets in its next rounds.
        "events-impl-Feed-forget": ("events.rt", 'self.give_up(last);\n        self.notes.drop_until(last.position);', 'self.give_up(oldest);\n        self.notes.drop_until(last.position);'),
    },
    {
        "events-impl-Feed-forget": ("events.rt", 'self.give_up(last);\n        self.notes.drop_until(last.position);', 'self.give_up(last);\n        self.notes.drop_until(oldest.position);'),
    },
    {
        "events-impl-Feed-forget": ("events.rt", 'self.give_up(last);\n        self.notes.drop_until(last.position);', 'self.notes.drop_until(last.position);\n        self.give_up(last);'),
    },
    {
        # Not noticed: without any notes there is nothing to hide.
        "events-impl-Feed-tidy": ("events.rt", 'self.oldest().unwrap_or(self.durable);\n        let mut next', 'self.oldest().unwrap_or(self.end);\n        let mut next'),
    },
    {
        # Not noticed: without any notes there is nothing to hide.
        "events-impl-Feed-tidy": ("events.rt", 'self.oldest().unwrap_or(self.durable);\n        let mut next', 'self.oldest().unwrap_or(u64::MAX);\n        let mut next'),
    },
    {
        "events-impl-Feed-tidy": ("events.rt", 'self.oldest().unwrap_or(self.durable);\n        let mut next', 'self.durable;\n        let mut next'),
    },
    {
        # Not noticed: no batch starts one byte behind the place of an event.
        "events-impl-Feed-tidy": ("events.rt", 'if start <= oldest {\n                self', 'if start <= oldest.saturating_add(1) {\n                self'),
    },
    {
        "events-impl-Feed-tidy": ("events.rt", 'if start <= oldest {\n                self', 'if start >= oldest {\n                self'),
    },
    {
        # Not noticed: only slower.
        "events-impl-Feed-tidy": ("events.rt", 'self.deletions.range(next..)', 'self.deletions.range(from..)'),
    },
    {
        "events-impl-Feed-tidy": ("events.rt", 'next = account.checked_add(1)?;', 'next = account.checked_add(2)?;'),
    },
    {
        # The contract is true: it doesn't say that a round goes on where the last one ended. If more deletions stay than a round looks at, the housekeeper never ends, and so don't the tests.
        "events-impl-Feed-tidy": ("events.rt", 'let mut next = from;', 'let mut next = 0;'),
    },
    {
        "events-impl-Feed-tidy": ("events.rt", '        Some(next)\n    }\n\n    /// Forgets the lost', '        None\n    }\n\n    /// Forgets the lost'),
    },
    {
        # Not noticed: a round forgets another number of events, and the next one goes on.
        "events-impl-Notes-last_in": ("events.rt", 'self.blocks.get(block)?.notes.last().copied()', 'self.blocks.get(block)?.notes.first().copied()'),
    },
    {
        # Not noticed: a round forgets another number of events, and the next one goes on.
        "events-impl-Notes-last_in": ("events.rt", 'self.blocks.get(block)?.notes.last().copied()', 'self.blocks.back()?.notes.last().copied()'),
    },
    {
        "events-impl-Answer-read": ("events.rt", 'gap: self.gap, next: Position(next)', 'gap: Gap::None, next: Position(next)'),
    },
    {
        "events-impl-Answer-read": ("events.rt", '            next = position;\n', '            next = self.next;\n'),
    },
    {
        "events-impl-Answer-read": ("events.rt", '            next = position;\n', '            next = position.max(self.next + 1);\n'),
    },
    {
        "events-impl-Feed-tell": ("events.rt", 'start.checked_add(*at as u64)', 'start.checked_add(*at as u16 as u64)'),
    },
    {
        "events-impl-Feed-announce": ("events.rt", 'self.last = Some(note.position);', 'self.last = Some(before);'),
    },
    {
        "events-impl-Feed-again": ("events.rt", 'feed.last = outline.last_event;', 'feed.last = Some(outline.forgotten);'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", 'if self.is_lost(note.position) {', 'if self.is_lost(note.position + 1) {'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", 'if self.is_lost(note.position) {', 'if !self.is_lost(note.position) {'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", '                    if !events.is_empty() {\n                        break;\n                    }\n                    if let Gap::None', '                    if let Gap::None'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", '                    if let Gap::None = gap {\n                        gap = Gap::Lost;\n                    }', '                    gap = Gap::Lost;'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", '                    if let Gap::None = gap {\n                        gap = Gap::Lost;\n                    }', '                    gap = gap;'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", '                    if let Gap::None = gap {\n                        gap = Gap::Lost;\n                    }', '                    if let Gap::None = gap {\n                        gap = Gap::Forgotten;\n                    }'),
    },
    {
        "events-impl-Feed-answer": ("events.rt", '            if !self.is_hidden(&note) {\n                if self.is_lost(note.position) {', '            if !self.is_hidden(&note) || self.is_lost(note.position) {\n                if self.is_lost(note.position) {'),
    },
    {
        "events-impl-Feed-is_lost": ("events.rt", 'self.lost.range(position..).next().is_some_and(|(_, first)| *first <= position)', 'self.lost.range(position + 1..).next().is_some_and(|(_, first)| *first <= position)'),
    },
    {
        "events-impl-Feed-is_lost": ("events.rt", 'self.lost.range(position..).next().is_some_and(|(_, first)| *first <= position)', 'self.lost.range(position..).next().is_some_and(|(_, first)| *first < position)'),
    },
    {
        "events-impl-Feed-is_lost": ("events.rt", 'self.lost.range(position..).next().is_some_and(|(_, first)| *first <= position)', 'self.lost.range(position..).next().is_some()'),
    },
    {
        "events-impl-Feed-is_lost": ("events.rt", 'self.lost.range(position..).next().is_some_and(|(_, first)| *first <= position)', 'self.lost.get(&position).is_some()'),
    },
    {
        # Not noticed: there is room, as losses.rt has asked before.
        "events-impl-Feed-lose": ("events.rt", 'self.lost.len().saturating_add(ranges.len()) > RANGES', 'self.lost.len() > RANGES'),
    },
    {
        "events-impl-Feed-lose": ("events.rt", 'self.lost.len().saturating_add(ranges.len()) > RANGES', 'self.lost.len().saturating_add(ranges.len()) >= RANGES'),
    },
    {
        "events-impl-Feed-lose": ("events.rt", 'self.lost.insert(last, first);', 'self.lost.insert(first, last);'),
    },
    {
        "events-impl-Feed-lose": ("events.rt", 'self.lost.insert(last, first);', 'self.lost.insert(last, last);'),
    },
    {
        "events-impl-Feed-lose": ("events.rt", 'self.lost.insert(last, first);\n        }\n        true', 'self.lost.insert(last, first);\n        }\n        self.forgotten = self.durable;\n        true'),
    },
    {
        "events-impl-Feed-tidy_lost": ("events.rt", "let oldest = self.oldest().unwrap_or(self.durable);\n        'ranges", "let oldest = self.durable;\n        'ranges"),
    },
    {
        "events-impl-Feed-tidy_lost": ("events.rt", 'let Some((&last, _)) = self.lost.range(..oldest).next() else { return false };', 'let Some((&last, _)) = self.lost.range(..=oldest).next() else { return false };'),
    },
    {
        "events-impl-Feed-tidy_lost": ("events.rt", 'self.lost.remove(&last);\n        }\n        true', 'self.lost.remove(&last);\n        }\n        false'),
    },
    {
        # The tests go on for ever, and that isn't counted as noticed.
        "events-impl-Feed-tidy_lost": ("events.rt", 'let Some((&last, _)) = self.lost.range(..oldest).next() else { return false };', 'let Some((&last, _)) = self.lost.range(..oldest).next() else { return true };'),
    },
    {
        "events-impl-Notes-push": ("events.rt", 'if let Some(last) = self.blocks.back_mut()', 'if let Some(last) = self.blocks.front_mut()'),
    },
    {
        "events-impl-Notes-push": ("events.rt", 'last.latest = last.latest.max(note.time_ms);', 'last.latest = last.latest.min(note.time_ms);'),
    },
    {
        "events-impl-Notes-push": ("events.rt", 'last.earliest = last.earliest.min(note.time_ms);', 'last.earliest = last.earliest.max(note.time_ms);'),
    },
    {
        "events-impl-Notes-push": ("events.rt", 'self.blocks.push_back(Block { notes, latest: note.time_ms, earliest: note.time_ms });', 'self.blocks.push_back(Block { notes, latest: note.time_ms, earliest: note.position });'),
    },
    {
        "events-impl-Notes-behind": ("events.rt", 'block.notes.last().is_some_and(|note| note.position <= position)', 'block.notes.last().is_some_and(|note| note.position < position)'),
    },
    {
        "events-impl-Notes-behind": ("events.rt", 'block.notes.partition_point(|note| note.position <= position)', 'block.notes.partition_point(|note| note.position < position)'),
    },
    {
        "events-impl-Notes-before": ("events.rt", 'position.checked_sub(1)?', 'position.checked_sub(0)?'),
    },
    {
        "events-impl-Notes-before": ("events.rt", 'notes.get(note - 1).copied()', 'notes.get(0).copied()'),
    },
    {
        "events-impl-Notes-before": ("events.rt", 'self.blocks.get(block.checked_sub(1)?)?.notes.last().copied()', 'self.blocks.get(block.checked_sub(1)?)?.notes.first().copied()'),
    },
    {
        "events-impl-Notes-next": ("events.rt", 'let is_last = place.note + 1 == block.notes.len();', 'let is_last = place.note == block.notes.len();'),
    },
    {
        "events-impl-Notes-next": ("events.rt", 'Place { block: place.block + 1, note: 0 } } else', 'Place { block: place.block + 1, note: 1 } } else'),
    },
    {
        "events-impl-Notes-next_since": ("events.rt", 'if block.latest < time_ms {', 'if block.latest <= time_ms {'),
    },
    {
        "events-impl-Notes-next_since": ("events.rt", 'if note.time_ms >= time_ms {', 'if note.time_ms > time_ms {'),
    },
    {
        "events-impl-Notes-next_since": ("events.rt", 'place = Place { block: place.block + 1, note: 0 };\n                continue;', 'place = Place { block: place.block + 2, note: 0 };\n                continue;'),
    },
    {
        "events-impl-Notes-last_older": ("events.rt", 'if block.earliest >= time_ms {', 'if block.latest >= time_ms {'),
    },
    {
        # Not noticed: forgotten a millisecond early.
        "events-impl-Notes-last_older": ("events.rt", 'if note.time_ms < time_ms && note.position < end {', 'if note.time_ms <= time_ms && note.position < end {'),
    },
    {
        # Not noticed: no event stands where a group starts.
        "events-impl-Notes-last_older": ("events.rt", 'if note.time_ms < time_ms && note.position < end {', 'if note.time_ms < time_ms && note.position <= end {'),
    },
    {
        # Not noticed: no two events stand one byte apart.
        "events-impl-Notes-drop_until": ("events.rt", 'let Place { block, note } = self.behind(position);\n        if', 'let Place { block, note } = self.behind(position + 1);\n        if'),
    },
    {
        "events-impl-Notes-drop_until": ("events.rt", 'self.blocks.drain(..block);', 'self.blocks.drain(..block / 2);'),
    },
    {
        "events-impl-Notes-all": ("events.rt", 'all.extend_from_slice(&block.notes);', 'all.extend_from_slice(&block.notes[1..]);'),
    },
    {
        "events-impl-Answer-read": ("events.rt", 'Next::Here(position, bytes) => (position, bytes),\n                Next::InLog(note)', 'Next::Here(position, bytes) => (position + 1, bytes),\n                Next::InLog(note)'),
    },
    {
        "events-impl-Answer-read": ("events.rt", 'let mut next = self.next;', 'let mut next = 0;'),
    },
    {
        "events-impl-Answer-read": ("events.rt", 'Err(_) if !events.is_empty() => break,', 'Err(_) if !events.is_empty() => continue,'),
    },
    {
        "events-impl-Feed-again": ("events.rt", 'feed.end = outline.end.position();', 'feed.end = first;'),
    },
    {
        # Not noticed: only in a checkpoint that is damaged and has the right sum.
        "events-impl-Feed-again": ("events.rt", 'if note.position <= last || note.position >= feed.end {', 'if note.position < last || note.position >= feed.end {'),
    },
    {
        # Not noticed: only in a checkpoint that is damaged and has the right sum.
        "events-impl-Feed-again": ("events.rt", 'if note.position <= last || note.position >= feed.end {', 'if note.position <= last || note.position > feed.end {'),
    },
    {
        # Not noticed: no event stands where a group starts.
        "events-impl-Feed-again": ("events.rt", 'if note.position >= first {', 'if note.position > first {'),
    },
    {
        # Not noticed: consumers are told of a gap after a start, where only events are gone whose account was deleted.
        "events-impl-Feed-again": ("events.rt", '} else if !feed.is_deleted(&note, feed.end) {', '} else if !feed.is_deleted(&note, first) {'),
    },
    {
        "events-impl-Feed-again": ("events.rt", 'feed.forgotten = feed.forgotten.max(note.position);', 'feed.forgotten = feed.forgotten.max(note.position - 1);'),
    },
    {
        "events-impl-Feed-tell": ("events.rt", 'if start < self.end || end < start {', 'if start + 1 < self.end || end < start {'),
    },
    {
        "events-impl-Feed-tell": ("events.rt", 'if start < self.end || end < start {', 'if start < self.durable || end < start {'),
    },
    {
        "events-impl-Feed-tell": ("events.rt", 'self.end = end;\n        let mut bytes', 'self.end = start;\n        let mut bytes'),
    },
    {
        "events-impl-Feed-tell": ("events.rt", 'if position <= last || position >= end {', 'if position < last || position >= end {'),
    },
    {
        "events-impl-Feed-tell": ("events.rt", 'if position <= last || position >= end {', 'if position <= last || position > end {'),
    },
    {
        "events-impl-Feed-tell": ("events.rt", "let mut last = start;\n        'parts", "let mut last = 0;\n        'parts"),
    },
    {
        "events-impl-Feed-tell": ("events.rt", 'self.push(Note { position, time_ms: *time_ms,', 'self.push(Note { position, time_ms: *time_ms + 1,'),
    },
    {
        "events-impl-Feed-tell": ("events.rt", 'account: *account, length: *length }, bytes.next());', 'account: *account, length: *at }, bytes.next());'),
    },
    {
        "events-impl-Feed-tell": ("events.rt", 'self.hide(*account, start);', 'self.hide(*account, end);'),
    },
    {
        # Not noticed: the event is read from the disk, not from memory.
        "events-impl-Feed-push": ("events.rt", 'self.recent.push_back((note.position, bytes));', 'self.recent.push_back((note.time_ms, bytes));'),
    },
    {
        "events-impl-Feed-push": ("events.rt", 'self.recent.push_back((note.position, bytes));', 'self.recent.push_front((note.position, bytes));'),
    },
    {
        # The contract doesn't say how many stay in memory, and no test notices it.
        "events-impl-Feed-push": ("events.rt", 'self.recent.len() > 1 {', 'self.recent.len() > 0 {'),
    },
    {
        "events-impl-Feed-push": ("events.rt", 'self.recent.pop_front()', 'self.recent.pop_back()'),
    },
    {
        # The contract doesn't say how many stay in memory, and no test notices it.
        "events-impl-Feed-push": ("events.rt", 'self.recent_bytes > self.room &&', 'self.recent_bytes >= self.room &&'),
    },
    {
        # Not noticed: no event stands where a group starts.
        "events-impl-Feed-hide": ("events.rt", 'self.deletions.insert(account, start);\n    }\n\n    /// The log was', 'self.deletions.insert(account, start + 1);\n    }\n\n    /// The log was'),
    },
    {
        # Not noticed: one thread syncs the log, so no sync is announced after a later one.
        "events-impl-Feed-announce": ("events.rt", 'self.durable = before.max(synced.position());', 'self.durable = synced.position();'),
    },
    {
        # Not noticed: `end` is behind it already, as every batch in the log was told of.
        "events-impl-Feed-announce": ("events.rt", 'self.end = self.end.max(synced.position());', 'self.end = self.end.max(before);'),
    },
    {
        # Not noticed: no event stands where a group starts.
        "events-impl-Feed-announce": ("events.rt", 'let is_new = note.position >= before;', 'let is_new = note.position > before;'),
    },
    {
        # Not noticed: no event stands where a group starts.
        "events-impl-Feed-is_deleted": ("events.rt", 'note.position < *start && *start < end)', 'note.position <= *start && *start < end)'),
    },
    {
        # The tests go on for ever, and that isn't counted as noticed.
        "events-impl-Feed-is_deleted": ("events.rt", 'note.position < *start && *start < end)', 'note.position < *start && *start <= end)'),
    },
    {
        # The contract doesn't say that events come from memory, and no test notices that all are read from the disk.
        "events-impl-Feed-get": ("events.rt", 'self.recent.partition_point(|(position, _)| *position < note.position)', 'self.recent.partition_point(|(position, _)| *position <= note.position)'),
    },
    {
        "events-impl-Feed-get": ("events.rt", 'Some((position, bytes)) if *position == note.position =>', 'Some((position, bytes)) if *position >= note.position =>'),
    },
    {
        # Not noticed: positions begin far above 1.
        "events-impl-Feed-first_since": ("events.rt", 'let mut place = self.notes.behind(0);', 'let mut place = self.notes.behind(1);'),
    },
    {
        "events-impl-Feed-first_since": ("events.rt", 'self.notes.next_since(time_ms, place)', 'self.notes.next_since(time_ms + 1, place)'),
    },
    {
        "events-impl-Feed-forget": ("events.rt", 'self.notes.drop_until(last.position);', 'self.notes.drop_until(last.position - 1);'),
    },
    {
        "events-impl-Feed-give_up": ("events.rt", "'hidden: while note.position > self.forgotten {", "'hidden: while note.position > self.durable {"),
    },
    {
        "events-impl-Feed-give_up": ("events.rt", 'self.forgotten = note.position;\n                return;', 'self.forgotten = last.position;\n                return;'),
    },
    {
        # Not noticed: no two events stand one byte apart.
        "events-impl-Feed-give_up": ("events.rt", 'self.notes.before(note.position) else', 'self.notes.before(note.position - 1) else'),
    },
    {
        # Not noticed: no event stands one byte in front of a batch.
        "events-impl-Feed-deletions": ("events.rt", 'all.push((account, start));', 'all.push((account, start - 1));'),
    },
]
