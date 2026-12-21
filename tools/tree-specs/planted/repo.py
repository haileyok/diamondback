"""The bugs that repo's proofs were tried on, for run.py here and for tools/rattle/plant.py."""
# No round changes the text of a condition.
CONDITIONS = 4
ROUNDS = [
    {
        'batch-apply': ('batch.rt', 'Some(head) => (Some(head.commit), Some(head.rev), Some(head.data))', 'Some(head) => (Some(head.commit), Some(rev), Some(head.data))'),
        'batch-impl-Batch-write': ('batch.rt', '        self.note(key, old, new);\n        Ok(cid)', '        self.note(key, old, new);\n        Ok(None)'),
        'batch-impl-Batch-note': ('batch.rt', 'self.nets.push(Net { key, old, new });', 'self.nets.push(Net { key, old: None, new });'),
        'batch-search': ('batch.rt', 'return (middle, true)', 'return (middle, false)'),
        'batch-slice_of': ('batch.rt', '    slice.push((commit, commit_block));\n', '    slice.push((commit, commit_block));\n    slice.push((commit, commit_block));\n'),
        'batch-holds': ('batch.rt', 'if *other == cid && *held == bytes {\n            return true;', 'if *other == cid && *held == bytes {\n            return false;'),
        'batch-is_among': ('batch.rt', 'if other == cid && held == bytes {\n            return true;', 'if other == cid && held == bytes {\n            return false;'),
        'batch-size_of': ('batch.rt', 'let mut size = 0usize;', 'let mut size = 1usize;'),
        'batch-car_of': ('batch.rt', '    car::write_header(root, &mut car);\n', '    car::write_header(root, &mut car);\n    car::write_header(root, &mut car);\n'),
        'batch-results_of': ('batch.rt', '(None, Some(_)) => Some(Action::Create)', '(None, Some(_)) => Some(Action::Update)'),
        'commit-sign_commit': ('commit.rt', 'Cid::of(Codec::DagCbor, &block)', 'Cid::of(Codec::Raw, &block)'),
        'commit-commit_block': ('commit.rt', 'write_int(3, &mut out)', 'write_int(2, &mut out)'),
        'event-commit_event': ('event.rt', 'Some(_) => 12,', 'Some(_) => 13,'),
        'event-sync_event': ('event.rt', 'start("#sync", 5, did, car.len())', 'start("#sync", 4, did, car.len())'),
        'event-start': ('event.rt', 'write_int(1, &mut out)', 'write_int(2, &mut out)'),
        'event-write_member': ('event.rt', '    write_text(name, out);\n    write_text(text, out);\n', '    write_text(text, out);\n    write_text(name, out);\n'),
        'event-write_seq': ('event.rt', 'out.len() - 8', 'out.len() - 9'),
        'event-write_op': ('event.rt', 'Action::Create => "create"', 'Action::Create => "update"'),
    },
    {
        'batch-apply': ('batch.rt', 'let data = tree.finish(&mut new_nodes);', 'let data = tree.finish(&mut others);'),
        'batch-impl-Batch-write': ('batch.rt', '            Some((cid, _)) => Some(*cid),\n            None => None,\n        };\n        let done', '            Some((cid, _)) => Some(Cid::of(Codec::Raw, &cid.digest)),\n            None => None,\n        };\n        let done'),
        'batch-impl-Batch-note': ('batch.rt', 'self.nets[self.places[at]].new = new;', 'self.nets[self.places[at]].old = old;'),
        'batch-search': ('batch.rt', 'Ordering::Greater => high = middle', 'Ordering::Greater => high = low'),
        'batch-slice_of': ('batch.rt', '    for (cid, bytes) in others {\n        slice.push((cid, bytes.as_slice()));\n    }\n    slice\n', '    for (cid, bytes) in others {\n        slice.push((commit, bytes.as_slice()));\n    }\n    slice\n'),
        'batch-results_of': ('batch.rt', '(None, None) => continue', '(None, None) => None'),
        'commit-sign_commit': ('commit.rt', 'key.sign(&sha256(&unsigned))', 'key.sign(&sha256(&sha256(&unsigned)))'),
        'commit-commit_block': ('commit.rt', 'write_map(if signature.is_some() { 6 } else { 5 }, &mut out)', 'write_map(if signature.is_some() { 7 } else { 5 }, &mut out)'),
        'event-commit_event': ('event.rt', '    write_text("tooBig", &mut out);\n    write_bool(false, &mut out);', '    write_text("tooBig", &mut out);\n    write_bool(true, &mut out);'),
        'event-sync_event': ('event.rt', 'Event { account: commit.account, bytes: out, seq_at, time_ms }\n}\n\n/// The header', 'Event { account: commit.account, bytes: out, seq_at, time_ms: 0 }\n}\n\n/// The header'),
        'event-write_op': ('event.rt', 'write_map(if op.prev.is_some() { 4 } else { 3 }, out)', 'write_map(if op.prev.is_some() { 5 } else { 3 }, out)'),
    },
    {
        'batch-apply': ('batch.rt', 'Some(head) => (Some(head.commit), Some(head.rev), Some(head.data))', 'Some(head) => (Some(head.commit), Some(head.rev), Some(head.commit))'),
        'batch-impl-Batch-write': ('batch.rt', 'return Err(RepoError::Absent(i));', 'return Err(RepoError::Absent(0));'),
    },
    {
        'batch-apply': ('batch.rt', '        i += 1;\n    }\n\n    let mut others', '        i += 2;\n    }\n\n    let mut others'),
    },
]

# ONLY BY A NAME: these are bugs too, and the proofs don't go through with them, but all that antt says is that a name is gone which the proof cites. That is no evidence, so
# they are neither run nor counted. Each has another version above that is refused for what it does.
NOT_COUNTED = {
    'batch-apply': ('batch.rt', 'Some(head) => (Some(head.commit), Some(head.rev), Some(head.data))', 'Some(head) => (Some(head.commit), None, Some(head.data))'),
    'batch-impl-Batch-write': ('batch.rt', 'record)), false, true)', 'record)), false, false)'),
    'commit-commit_block': ('commit.rt', 'write_map(if signature.is_some() { 6 } else { 5 }, &mut out)', 'write_map(if signature.is_some() { 6 } else { 6 }, &mut out)'),
    'event-write_op': ('event.rt', 'write_map(if op.prev.is_some() { 4 } else { 3 }, out)', 'write_map(if op.prev.is_some() { 4 } else { 4 }, out)'),
}

# The program does the same with these. Where antt refuses one, the answer follows the code's own words, and the contract isn't broken.
HARMLESS = [
    {
        'batch-size_of': ('batch.rt', 'size = size.saturating_add(bytes.len());', 'size = bytes.len().saturating_add(size);'),
        # How much room is asked for, no contract says.
        'batch-car_of': ('batch.rt', '.saturating_add(64)', '.saturating_add(128)'),
        'commit-commit_block': ('commit.rt', 'if signature.is_some() { 6 } else { 5 }', 'if signature.is_some() { 5 + 1 } else { 5 }'),
        'event-start': ('event.rt', 'write_map(2, &mut out)', 'write_map(1 + 1, &mut out)'),
        'event-write_seq': ('event.rt', 'out.len() - 8', 'out.len() - 4 - 4'),
        'event-write_op': ('event.rt', 'if op.prev.is_some() { 4 } else { 3 }', 'if op.prev.is_some() { 3 + 1 } else { 3 }'),
    },
    # By themselves, since an error in a file of proofs hides whether the other functions there still have theirs
    {
        'batch-apply': ('batch.rt', '        i += 1;\n    }\n\n    let mut others', '        i = 1 + i;\n    }\n\n    let mut others'),
        'batch-search': ('batch.rt', 'Ordering::Less => low = middle + 1', 'Ordering::Less => low = 1 + middle'),
        'batch-holds': ('batch.rt', 'if *other == cid && *held == bytes {\n            return true;', 'if *other == cid && *held == bytes {\n            return *other == cid;'),
        'batch-is_among': ('batch.rt', 'if other == cid && held == bytes {\n            return true;', 'if other == cid && held == bytes {\n            return other == cid;'),
        'event-commit_event': ('event.rt', 'Some(_) => 12,', 'Some(_) => 11 + 1,'),
    },
]
