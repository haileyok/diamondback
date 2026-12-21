"""The bugs that repo's proofs were tried on: tools/rattle/plant.py repo tools/tree/planted/repo.py

Nearly all are the ones of tools/tree/mutants.py, which the tests and the contracts as tests have to notice. The rounds from 7 on change the text of a condition, and with
it the names of goals. What is refused there by name only says nothing."""
ROUNDS = [
    {
        'batch-apply': ('batch.rt', 'cids.push(batch.write(&mut tree, blocks, i, write)?);', 'cids.insert(0, batch.write(&mut tree, blocks, i, write)?);'),
        'batch-impl-Batch-write': ('batch.rt', 'Err(MstError::Key) => return Err(RepoError::BadKey(i)),', 'Err(MstError::Key) => return Err(RepoError::BadKey(0)),'),
        'batch-impl-Batch-note': ('batch.rt', 'self.nets[self.places[at]].new = new;', 'self.nets[at].new = new;'),
        'batch-search': ('batch.rt', 'Ordering::Equal => return (middle, true),', 'Ordering::Equal => return (low, true),'),
        'batch-slice_of': ('batch.rt', 'slice.push((commit, commit_block));', 'slice.insert(0, (commit, commit_block));'),
        'batch-holds': ('batch.rt', '    false\n}\n\nfn is_among', '    !blocks.is_empty()\n}\n\nfn is_among'),
        'batch-is_among': ('batch.rt', '    false\n}\n\nfn size_of', '    !blocks.is_empty()\n}\n\nfn size_of'),
        'batch-size_of': ('batch.rt', 'size.saturating_add(bytes.len())', 'size.saturating_add(bytes.len() + 1)'),
        'batch-car_of': ('batch.rt', 'car::write_block(cid, bytes, &mut car);', 'car::write_block(root, bytes, &mut car);'),
        'batch-results_of': ('batch.rt', '(Some(_), None) => Some(Action::Delete),', '(Some(_), None) => Some(Action::Update),'),
        'commit-sign_commit': ('commit.rt', 'sha256(&unsigned)', 'sha256(&unsigned[1..])'),
        'commit-commit_block': ('commit.rt', 'if signature.is_some() { 6 }', 'if signature.is_some() { 5 }'),
        'event-commit_event': ('event.rt', 'Some(_) => 12,', 'Some(_) => 11,'),
        'event-sync_event': ('event.rt', '&mut out);\n    Event { account: commit.account, bytes: out, seq_at, time_ms }\n}\n\n/// The header', '&mut out);\n    Event { account: commit.account, bytes: out, seq_at, time_ms: 0 }\n}\n\n/// The header'),
        'event-start': ('event.rt', 'write_int(1, &mut out);', 'write_int(2, &mut out);'),
        'event-write_member': ('event.rt', '    write_text(name, out);\n    write_text(text, out);', '    write_text(text, out);\n    write_text(name, out);'),
        'event-write_seq': ('event.rt', 'out.len() - 8', 'out.len() - 9'),
        'event-write_op': ('event.rt', 'if op.prev.is_some() { 4 }', 'if op.prev.is_some() { 3 }'),
    },
    {
        'batch-apply': ('batch.rt', '        i += 1;\n', '        i += 2;\n'),
        'batch-impl-Batch-write': ('batch.rt', 'self.note(key, old, new);', 'self.note(key, None, new);'),
        'batch-slice_of': ('batch.rt', '{\n                slice.push((cid, bytes.as_slice()));\n            }', '{}'),
        'batch-impl-Batch-note': ('batch.rt', 'self.places.insert(at, self.nets.len());', 'self.places.push(self.nets.len());'),
        'batch-search': ('batch.rt', 'let middle = low + (high - low) / 2;', 'let middle = low + (high - low) / 2 + 1;'),
        'batch-results_of': ('batch.rt', '(None, None) => continue,', '(None, None) => None,'),
        'event-commit_event': ('event.rt', '            write_null(&mut out);\n        }\n    }\n', '            write_text("", &mut out);\n        }\n    }\n'),
        'event-sync_event': ('event.rt', 'write_member("did"', 'write_member("dip"'),
        'event-write_seq': ('event.rt', 'out.len() - 8', 'out.len() - 7'),
    },
    {
        'batch-apply': ('batch.rt', '(Some(head.commit), Some(head.rev), Some(head.data))', '(Some(head.data), Some(head.rev), Some(head.data))'),
        'batch-impl-Batch-note': ('batch.rt', 'self.nets[self.places[at]].new = new;\n            return;', 'return;'),
        'batch-search': ('batch.rt', 'Ordering::Less => low = middle + 1,', 'Ordering::Less => return (middle, false),'),
        'batch-results_of': ('batch.rt', 'changes.push(Change { key, record: new });', 'changes.push(Change { key, record: None });'),
        'event-commit_event': ('event.rt', 'write_text("tooBig", &mut out);\n    write_bool(false', 'write_text("tooBig", &mut out);\n    write_bool(true'),
        'event-write_seq': ('event.rt', 'write_int(NO_SEQ, out);', 'write_int(1, out);'),
    },
    {
        'batch-apply': ('batch.rt', '(Some(head.commit), Some(head.rev), Some(head.data))', '(Some(head.commit), Some(rev), Some(head.data))'),
        'event-commit_event': ('event.rt', 'Event { account: commit.account, bytes: out, seq_at, time_ms }\n}\n\n/// The #sync', 'Event { account: 0, bytes: out, seq_at, time_ms }\n}\n\n/// The #sync'),
    },
    {
        'batch-apply': ('batch.rt', '(Some(head.commit), Some(head.rev), Some(head.data))', '(Some(head.commit), Some(head.rev), Some(data))'),
    },
    {
        'batch-apply': ('batch.rt', 'Commit { account, cid,', 'Commit { account: 0, cid,'),
    },
    {
        'batch-apply': ('batch.rt', 'Commit { account, cid, prev, rev, data,', 'Commit { account, cid, prev, rev: since.unwrap_or(rev), data,'),
    },
    {
        'batch-apply': ('batch.rt', 'car.len() > MAX_SLICE', 'car.len() >= MAX_SLICE'),
        'batch-impl-Batch-write': ('batch.rt', 'if is_update && old.is_none()', 'if false && is_update && old.is_none()'),
        'batch-slice_of': ('batch.rt', '!holds(&slice, cid, bytes) &&', '!holds(&slice[new_nodes.len()..], cid, bytes) &&'),
        'batch-holds': ('batch.rt', 'if *other == cid && *held == bytes {', 'if *other == cid {'),
        'batch-is_among': ('batch.rt', 'if other == cid && held == bytes {', 'if held == bytes {'),
        'batch-results_of': ('batch.rt', 'if old == new { None }', 'if false { None }'),
    },
    {
        'batch-apply': ('batch.rt', 'car.len() > MAX_SLICE', 'size_of(&slice) > MAX_SLICE'),
        'batch-impl-Batch-write': ('batch.rt', 'if is_create && old.is_some() {', 'if false {'),
        'batch-slice_of': ('batch.rt', '!holds(&slice, cid, bytes) &&', '!holds(&slice[..new_nodes.len()], cid, bytes) &&'),
    },
    {
        'batch-slice_of': ('batch.rt', '!is_among(others, cid, bytes) &&', 'true &&'),
    },
    {
        'batch-slice_of': ('batch.rt', '!holds(&slice, cid, bytes) &&', 'true &&'),
    },
]
