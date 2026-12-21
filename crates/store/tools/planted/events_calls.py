"""Bugs in what calls the feed, from the replay to the housekeeper. Most of these functions have no contract, so the table is for the store's tests:
`crates/store/tools/try-planted.py WORK crates/store/tools/planted/events_calls.py --tests lives:: readers:: old_events:: again:: --then-all`. A comment stands where it isn't
noticed. Not noticed means by the modules readers, old_events, again, positions, review, rows, many, lives and lost, and by two tests of crashes:
the other tests haven't been run with these bugs."""
ROUNDS = [
    {
        # Not noticed: every batch ends behind both.
        "index-impl-Start-F-new": ("index.rt", 'feed: Feed::new(room), from, reached: 0 }', 'feed: Feed::new(room), from, reached: from }'),
        "index-impl-Start-F-from": ("index.rt", 'let feed = Feed::again(room, outline, first)?;', 'let feed = Feed::again(room, outline, outline.from)?;'),
        "index-impl-Start-F-apply": ("index.rt", 'if end > self.reached &&', 'if end >= self.reached &&'),
        # The tests go on for ever, and that isn't counted as noticed.
        "index-impl-Start-F-finish": ("index.rt", 'applied: end, tail: self.tail, retired', 'applied: end + 1, tail: self.tail, retired'),
        "index-with_positions": ("index.rt", 'put_position(&mut bytes, event.seq_at, start + place.event as u64);', 'put_position(&mut bytes, event.seq_at, start + place.at as u64);'),
        "index-impl-Checked-F-apply": ("index.rt", 'log.add(encoded.bytes, &places, kind)?', 'log.add(encoded.bytes, &[], kind)?'),
        "log-place": ("log.rt", 'group + (HEAD + before + LENGTH) as u64', 'group + (HEAD + before) as u64'),
        "log-behind": ("log.rt", '    before + LENGTH + length\n', '    before + LENGTH + length + 1\n'),
        "log-room_of": ("log.rt", 'group::size_of(batches) as u64', 'group::size_of(batches + LENGTH) as u64'),
        "log-impl-Log-F-put": ("log.rt", 'let end = start + length as u64;', 'let end = start + (LENGTH + length) as u64;'),
        "recovery-again": ("recovery.rt", 'let start = place(at, length);', 'let start = place(first, length);'),
        "recovery-open": ("recovery.rt", 'Start::from(&outline, images, oldest.first, options.event_bytes)', 'Start::from(&outline, images, newest.first, options.event_bytes)'),
        "engine-impl-Shared-D-ask": ("engine.rt", '(feed.answer(from, max_bytes), self.log.segments())', '(feed.answer(from, max_bytes / 2), self.log.segments())'),
        "engine-impl-Shared-D-outline": ("engine.rt", 'outline(state.accounts.next(), state.applied)', 'outline(state.accounts.next(), 0)'),
        "engine-impl-Shared-D-drop_segment": ("engine.rt", 'if before.min(events) < next {', 'if before < next {'),
        "engine-impl-Shared-D-event_at": ("engine.rt", 'position - EVENT_HEAD as u64, EVENT_HEAD + length, reads', 'position - EVENT_HEAD as u64, EVENT_HEAD + length - 1, reads'),
        "checkpoints-write_file": ("checkpoints.rt", 'let synced = durable(outline.end())?;', 'let end = outline.end();\n    let synced = durable(0)?;'),
        "recovery-make_first": ("recovery.rt", '|first| first.max(least)', '|first| first'),
        "engine-impl-Engine-D-events_after": ("engine.rt", 'Look::Further(_) if reads == Reads::Cached', 'Look::Further(_) if reads == Reads::Wait'),
        # Not noticed: forgotten a millisecond early.
        "engine-impl-Shared-D-forget_events": ("engine.rt", 'lock().unwrap().forget(before_ms)', 'lock().unwrap().forget(before_ms + 1)'),
    },
    {
        "index-impl-Start-F-from": ("index.rt", 'let reached = outline.end.position();', 'let reached = outline.from;'),
        # Not noticed: a batch starts at least 4 bytes behind the end of the last one, or before it.
        "index-impl-Start-F-apply": ("index.rt", 'if end > self.reached &&', 'if start > self.reached &&'),
        "index-with_positions": ("index.rt", 'put_position(&mut bytes, event.seq_at, start + place.event as u64);', 'put_position(&mut bytes, event.seq_at, start);'),
        "index-impl-Checked-F-apply": ("index.rt", 'with_positions(std::mem::take(&mut ready.batch.events), start, &places)', 'with_positions(std::mem::take(&mut ready.batch.events), end, &places)'),
        # Noticed: a test's thread panics, and then the program aborts.
        "log-room_of": ("log.rt", 'assert!(batches < 1 << 48);', 'assert!(batches < 1 << 20);'),
        "log-impl-Log-F-put": ("log.rt", 'fill_in(&mut bytes, start, events);', 'fill_in(&mut bytes, end, events);'),
        "recovery-again": ("recovery.rt", 'length = behind(length, batch.len());', 'length = behind(0, batch.len());'),
        "recovery-open": ("recovery.rt", 'again(&mut index, newest.first, groups)?', 'again(&mut index, oldest.first, groups)?'),
        "recovery-make_first": ("recovery.rt", '|first| first.max(least)', '|first| first.min(least)'),
        "engine-impl-Engine-D-events_after": ("engine.rt", 'Look::Further(next) => from = next,', 'Look::Further(next) => {\n                    from = next;\n                    return Ok(Events { events: vec![], gap: crate::types::Gap::None, next: position });\n                }'),
        "engine-impl-Shared-D-forget_events": ("engine.rt", 'if !has_more {\n                break;', 'if has_more || !has_more {\n                break;'),
    },
    {
        "index-impl-Start-F-from": ("index.rt", 'feed, from: outline.from, reached })', 'feed, from: reached, reached })'),
        "index-impl-Start-F-apply": ("index.rt", 'if end > self.reached &&', 'if end > self.from &&'),
        "index-with_positions": ("index.rt", 'put_position(&mut bytes, event.seq_at, start + place.event as u64);', 'put_position(&mut bytes, event.seq_at - 1, start + place.event as u64);'),
        "index-impl-Checked-F-apply": ("index.rt", 'feed.lock().unwrap().tell(start, end, &ready.parts, events)', 'feed.lock().unwrap().tell(end, end, &ready.parts, events)'),
        "log-impl-Log-F-put": ("log.rt", 'group.batches.push((start, Arc::new(bytes)));', 'group.batches.push((end, Arc::new(bytes)));'),
        "recovery-again": ("recovery.rt", 'let end = start + batch.len() as u64;', 'let end = start + batch.len() as u64 + 1;'),
        "recovery-open": ("recovery.rt", 'again(&mut index, header.first, walk.finished', 'again(&mut index, oldest.first, walk.finished'),
        "recovery-make_first": ("recovery.rt", 'by_clock.is_none()', 'by_clock.is_some()'),
        "engine-impl-Engine-D-events_after": ("engine.rt", 'let mut from = Cursor::new(position.0);', 'let mut from = Cursor::new(position.0 + 1);'),
        "engine-impl-Shared-D-forget_events": ("engine.rt", 'let mut account = 0;', 'let mut account = 3;'),
    },
    {
        # Noticed: a test's thread panics, and then the program aborts.
        "index-impl-Start-F-from": ("index.rt", 'tail += account.tail();\n            accounts.restore', 'tail = account.tail();\n            accounts.restore'),
        "index-impl-Start-F-apply": ("index.rt", 'self.feed.tell(start, end, &parts, Vec::new())', 'self.feed.tell(start + 1, end, &parts, Vec::new())'),
        "index-impl-Checked-F-apply": ("index.rt", 'feed.lock().unwrap().tell(start, end, &ready.parts, events)', 'feed.lock().unwrap().tell(start, end + 1, &ready.parts, events)'),
        "log-impl-Log-F-put": ("log.rt", 'group.length = behind(group.length, length);', 'group.length = behind(0, length);'),
        "recovery-again": ("recovery.rt", 'if !index.apply(start, end, parts) {', 'if !index.apply(at, end, parts) {'),
        "recovery-open": ("recovery.rt", 'feed.announce(pen.synced());', 'feed.announce(reached);'),
        "recovery-make_first": ("recovery.rt", 'by_clock.map_or(least,', 'by_clock.map_or(1 << 32,'),
        "engine-impl-Shared-D-forget_events": ("engine.rt", '            account = next;\n', '            account = next + 1;\n'),
    },
    {
        "index-impl-Start-F-apply": ("index.rt", 'self.feed.tell(start, end, &parts, Vec::new())', 'self.feed.tell(start, end + 1, &parts, Vec::new())'),
        "index-impl-Checked-F-apply": ("index.rt", 'feed.lock().unwrap().tell(start, end, &ready.parts, events)', 'feed.lock().unwrap().tell(start, end, &[], events)'),
        "log-impl-Log-F-put": ("log.rt", 'queue.end = group.start + room_of(group.length);', 'queue.end = group.start + room_of(length);'),
        "recovery-again": ("recovery.rt", 'at += room_of(length);', 'at += room_of(0);'),
        "recovery-open": ("recovery.rt", 'let end = ended.end();', 'let end = from;'),
        "engine-impl-Shared-D-forget_events": ("engine.rt", 'let Some(next) = next else { break };', 'let Some(next) = next.filter(|_| false) else { break };'),
    },
    {
        # Not noticed: a batch that the checkpoint has is applied again, and changes nothing.
        "index-impl-Start-F-apply": ("index.rt", '        if end <= self.from {\n            return true;', '        if end < self.from {\n            return true;'),
        "index-impl-Checked-F-apply": ("index.rt", 'index.applied = end;', 'index.applied = start;'),
        # Noticed: a test's thread panics, and then the program aborts.
        "log-impl-Log-F-put": ("log.rt", 'queue.waiting += length;', 'queue.waiting += 1;'),
        "recovery-again": ("recovery.rt", "let mut at = first;\n    'groups", "let mut at = first + 1;\n    'groups"),
    },
    {
        "index-impl-Start-F-apply": ("index.rt", '        if end <= self.from {\n            return true;', '        if end <= self.reached {\n            return true;'),
        "index-impl-Checked-F-apply": ("index.rt", '        let Some(told) = told else {\n            log.stop(io::Error::other(format!("the batch at {start} came too late for its events")));', '        let Some(told) = told else {'),
        # Not noticed: after a start, a server where nothing happens begins one more file of the log, or one fewer.
        "recovery-again": ("recovery.rt", 'any(|part| !matches!(part, Part::Files(_)))', 'any(|part| matches!(part, Part::Files(_)))'),
    },
]
