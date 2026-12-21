"""Bugs in how the housekeeper gives up events that can't be read. No contract speaks of that, so the table is for the store's tests:
`crates/store/tools/try-planted.py WORK crates/store/tools/planted/losses.py --tests lost:: readers::`. A comment stands where these two
modules don't notice it. The other tests haven't been run with these bugs."""
ROUNDS = [
    {
        # Not noticed: no event stands where a file starts.
        "losses-impl-Stretch-new": ("losses.rt", 'find(|first| from < *first)', 'find(|first| from <= *first)'),
        # Not noticed: it reads further than it has to.
        "losses-impl-Stretch-go_on": ("losses.rt", 'self.end = ranges.last()?.1 + 1;', 'self.end = ranges.last()?.1 + (1 << 30);'),
        "losses-impl-Stretch-look_further": ("losses.rt", 'pass.is_open = false;\n        }\n        let mut unread', '}\n        let mut unread'),
        "losses-impl-Stretch-is_one": ("losses.rt", 'partition_point(|range| range.1 < position)', 'partition_point(|range| range.1 <= position)'),
        "losses-is_disk_there": ("losses.rt", 'return shared.can_write(),', 'return true,'),
        "losses-impl-Losses-step": ("losses.rt", 'shared.has_tried(stretch.from);\n                return 0;', 'return 0;'),
        "engine-impl-Shared-D-read_event": ("engine.rt", 'if self.unread.fetch_min(note.position, Ordering::Relaxed) > note.position {\n                self.call();\n            }', 'let _ = self.unread.fetch_min(note.position, Ordering::Relaxed);'),
        # Not noticed: a place that somebody came to meanwhile is forgotten, until they come again.
        "engine-impl-Shared-D-has_tried": ("engine.rt", 'let _ = self.unread.compare_exchange(position, u64::MAX, Ordering::Relaxed, Ordering::Relaxed);', 'let _ = position;\n        self.unread.store(u64::MAX, Ordering::Relaxed);'),
        "engine-impl-Shared-D-forget_events": ("engine.rt", '        while self.feed.lock().unwrap().tidy_lost() {\n            leave_to_others();\n        }\n', ''),
        "housekeeper-impl-Housekeeper-D-round": ("housekeeper.rt", 'pause.min(losses_ms)', 'pause.max(losses_ms.min(1))'),
    },
    {
        "losses-impl-Stretch-new": ("losses.rt", 'let end = next.or_else(|| segments.last().map(|segment| segment.end)).unwrap_or(0);', 'let end = segments.iter().map(|segment| segment.end).find(|end| from < *end).unwrap_or(0) + next.unwrap_or(0) * 0;'),
        "losses-impl-Stretch-go_on": ("losses.rt", 'self.end = ranges.last()?.1 + 1;', 'self.end = ranges.first()?.1 + 1;'),
        "losses-impl-Stretch-look_further": ("losses.rt", 'pass.is_open = false;\n                if position >= self.end {\n                    return false;\n                }\n                continue;', 'if position >= self.end {\n                    return false;\n                }\n                continue;'),
        "losses-impl-Stretch-is_one": ("losses.rt", 'is_some_and(|range| range.0 <= position)', 'is_some()'),
        "losses-is_disk_there": ("losses.rt", 'return shared.can_write(),', '{\n                        let _ = shared.can_write();\n                        return true;\n                    }'),
        # Not noticed: if there is no room for a second time, the owner doesn't hear it again.
        "losses-impl-Losses-step": ("losses.rt", 'self.is_full = false;\n', ''),
        "engine-impl-Shared-D-read_event": ("engine.rt", 'self.unread.fetch_min(note.position, Ordering::Relaxed)', 'self.unread.swap(note.position, Ordering::Relaxed)'),
    },
    {
        "losses-impl-Stretch-new": ("losses.rt", 'let end = next.or_else(|| segments.last().map(|segment| segment.end)).unwrap_or(0);', 'let end = from + 1 + next.unwrap_or(0) * 0;'),
        "losses-impl-Stretch-go_on": ("losses.rt", 'if let Some(pause) = PAUSES.get(self.looks) {', 'if let Some(pause) = PAUSES.get(self.looks + 1) {'),
        "losses-impl-Stretch-look_further": ("losses.rt", 'if position >= self.end {\n                    return false;\n                }\n                continue;', 'continue;'),
        "losses-is_disk_there": ("losses.rt", 'for _ in 0..TRIES {', 'for _ in 0..1 {'),
        "losses-impl-Losses-step": ("losses.rt", 'if !std::mem::replace(&mut self.is_full, true) {', 'if true {'),
        "engine-impl-Shared-D-read_event": ("engine.rt", 'if let Err(ReadError::Failed) = event {', 'if event.is_err() {'),
    },
    {
        "losses-impl-Stretch-new": ("losses.rt", 'ranges: vec![(first, u64::MAX)]', 'ranges: vec![(from, from)]'),
        "losses-impl-Stretch-go_on": ("losses.rt", 'self.looks += 1;\n            return Some(*pause);', 'return Some(*pause);'),
        "losses-impl-Stretch-look_further": ("losses.rt", 'if position >= self.end {\n                    return false;\n                }\n                continue;', 'return false;'),
        "losses-impl-Losses-step": ("losses.rt", 'if !is_ahead(stretch.next_ms, now, LATER) {', 'if stretch.next_ms <= now {'),
        "losses-is_disk_there": ("losses.rt", 'map(|last| last - 1)', 'map(|last| last)'),
    },
    {
        "losses-impl-Stretch-new": ("losses.rt", 'ranges: vec![(first, u64::MAX)]', 'ranges: vec![(from, u64::MAX)]'),
        # Not noticed: there is room, as each look asks for it first.
        "losses-impl-Stretch-go_on": ("losses.rt", 'if !shared.feed.lock().unwrap().lose(ranges) {\n                return Some(LATER);\n            }', 'let _ = shared.feed.lock().unwrap().lose(ranges);'),
        "losses-impl-Stretch-look_further": ("losses.rt", 'if pass.ranges.len() == pass.most {\n                    return false;\n                }\n', ''),
        "losses-impl-Losses-step": ("losses.rt", 'stretch.next_ms = now + pause;', 'stretch.next_ms = now;'),
        "losses-is_disk_there": ("losses.rt", 'None => {}\n                Some((_, true))', 'None => return false,\n                Some((_, true))'),
    },
    {
        # Not noticed: no event stands where a file starts.
        "losses-impl-Stretch-new": ("losses.rt", 'rfind(|first| *first <= from)', 'rfind(|first| *first < from)'),
        "losses-impl-Stretch-go_on": ("losses.rt", 'for ranges in self.ranges.rchunks(RANGES) {', 'for ranges in self.ranges.chunks(RANGES).take(1) {'),
        "losses-impl-Stretch-look_further": ("losses.rt", 'last.1 = position;', 'last.1 = last.1.max(last.0);'),
        "losses-is_disk_there": ("losses.rt", 'Some((position, false)) => places.push(position),', 'Some((_, false)) => return false,'),
    },
    {
        # Not noticed: it looks at the whole log, and that is only slower.
        "losses-impl-Stretch-new": ("losses.rt", 'rfind(|first| *first <= from)', 'find(|first| *first <= from)'),
        "losses-impl-Stretch-go_on": ("losses.rt", '        shared.report(&self.lost(shared, events, &accounts));\n', '        let _ = (events, accounts);\n'),
        "losses-impl-Stretch-look_further": ("losses.rt", 'pass.events += 1;', 'pass.events = 1;'),
        # Not noticed: no two events stand one byte apart.
        "losses-is_disk_there": ("losses.rt", 'Some((position, false)) => places.push(position),', 'Some((position, false)) => places.push(position + 1),'),
    },
    {
        "losses-impl-Stretch-new": ("losses.rt", 'pass: Pass::new(shared, first)', 'pass: Pass::new(shared, from)'),
        "losses-impl-Stretch-look_further": ("losses.rt", 'pass.accounts.insert(account);', 'pass.accounts.insert(0);'),
        # Not noticed: it asks in each turn if the disk is there, and that only costs.
        "losses-impl-Stretch-go_on": ("losses.rt", '            self.pass.is_begun = true;\n', ''),
        "losses-is_disk_there": ("losses.rt", 'newest.into_iter().chain(files).collect()', 'files.collect();\n    let _ = newest'),
    },
    {
        # Not noticed: no two events stand one byte apart.
        "losses-impl-Stretch-look_further": ("losses.rt", 'pass.from = Cursor::new(events.next.0);', 'pass.from = Cursor::new(events.next.0 + 1);'),
        "losses-impl-Stretch-go_on": ("losses.rt", 'PAUSES.get(self.looks)', 'PAUSES[..3].get(self.looks)'),
        "losses-is_disk_there": ("losses.rt", 'newest.into_iter().chain(files).collect()', 'newest.into_iter().collect();\n    let _ = &files'),
    },
    {
        "losses-impl-Stretch-look_further": ("losses.rt", 'if self.is_one(note.position) {', 'if true {'),
        "losses-impl-Stretch-go_on": ("losses.rt", '        if !is_disk_there(shared, look) {\n            return Some(LATER);\n        }\n        // From', '        // From'),
        # Not noticed: another order.
        "losses-is_disk_there": ("losses.rt", 'newest.into_iter().chain(files).collect()', 'files.chain(newest).collect()'),
    },
    {
        "losses-impl-Stretch-look_further": ("losses.rt", 'if self.is_one(note.position) {', 'if note.position >= self.from {'),
        "losses-impl-Stretch-go_on": ("losses.rt", 'if !is_disk_there(shared, look) {\n                return Some(LATER);\n            }\n            self.pass.is_begun = true;', 'self.pass.is_begun = true;'),
        "losses-is_disk_there": ("losses.rt", '(tries > TRIES && began', '(began'),
    },
    {
        "losses-impl-Stretch-look_further": ("losses.rt", 'if !look() || began.elapsed().as_millis() >= TURN {', 'if !look() {'),
        "losses-is_disk_there": ("losses.rt", 'tries > TRIES &&', 'tries >= TRIES &&'),
    },
    {
        "losses-impl-Stretch-look_further": ("losses.rt", 'if !look() || began.elapsed().as_millis() >= TURN {', 'if began.elapsed().as_millis() >= TURN {'),
        "losses-is_disk_there": ("losses.rt", '(tries > TRIES && began.elapsed().as_millis() >= TURN)', 'false'),
    },
    {
        # Not noticed: another order.
        "losses-is_disk_there": ("losses.rt", 'shared.segments().into_iter().rev()', 'shared.segments().into_iter()'),
    },
]
