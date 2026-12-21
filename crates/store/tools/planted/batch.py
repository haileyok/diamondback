"""Bugs for tools/rattle/plant.py: `tools/rattle/plant.py store crates/store/tools/planted/batch.py --only`. They are in what finds a commit's blocks in the events and in what
writes the events' positions. Beside each is a value for which the changed function's own contract is false. batch_harmless.py has changes that are no bugs."""
F = "batch.rt"
ROUNDS = [
    {
        # start = 0 and count = 1.
        "batch-behind": (F, "start.checked_add(u32::try_from(count).ok()?)", "start.checked_sub(u32::try_from(count).ok()?)"),
        # The CAR's last block, which then ends 36 bytes behind it.
        "batch-sections": (F, "u32::try_from(content.len())) else", "u32::try_from(section.len())) else"),
        # A CAR at the end of the CBOR, whose first block then starts where the CAR ends.
        "batch-find_blocks": (F, "checked_sub(cursor.rest().len() + bytes.len())", "checked_sub(cursor.rest().len())"),
        # An event with a CAR right behind its position: the block in it is said to be 8 bytes further in front.
        "batch-blocks_of": (F, "(rest.get(8..), start.at.checked_add(8))", "(rest.get(8..), Some(start.at))"),
        # Two blocks with the same bytes, but not the same CID.
        "batch-find": (F, "cid.to_bytes().as_slice() && its_bytes == bytes", "cid.to_bytes().as_slice() || its_bytes == bytes"),
        # An empty block at 100: it is said to be at 0, and to have 100 bytes.
        "batch-add_one": (F, "at, length, sum: 0 });\n        out", "at: length, length: at, sum: 0 });\n        out"),
        # An event at 29 that has its position in front: the block at 0 goes over that. No commit has such a block, so no test notices it.
        "batch-add_missing": (F, "    known.append(&mut added);\n", "    known.append(&mut added);\n    known.push(Block { prefix: 0, at: 0, length: 0, sum: 0 });\n"),
        "batch-put_place": (F, "    put_u32(out, block.at);\n    put_u32(out, block.length);\n", "    put_u32(out, block.length);\n    put_u32(out, block.at);\n"),
        # A commit whose root isn't its own CID.
        "batch-put_commit": (F, "put_place(secret, &commit.cid, &commit.commit_block", "put_place(secret, &commit.data, &commit.commit_block"),
        # Two events.
        "batch-encode": (F, "events.push(put_event(secret, event, &mut out)?);", "events.insert(0, put_event(secret, event, &mut out)?);"),
        # The position 1.
        "batch-put_position": (F, "position.to_be_bytes());", "position.to_le_bytes());"),
        # An event at 29 with its position at 40.
        "batch-fill_in": (F, "event.at as usize, start + event.event as u64", "event.event as usize, start + event.at as u64"),
    },
    {
        # start = 2^32 - 1 and count = 1. No batch is as large, so no test can notice it.
        "batch-behind": (F, "start.checked_add(u32::try_from(count).ok()?)", "Some(start.wrapping_add(count as u32))"),
        # The second block of a CAR that isn't at the front: it is counted from the CBOR's start.
        "batch-sections": (F, "(behind(start, at), u32", "(u32::try_from(at).ok(), u32"),
        # A CAR behind 5 other bytes.
        "batch-find_blocks": (F, "let Some(at) = behind(start, at) else { return };\n            sections(bytes, at, blocks);", "sections(bytes, start.saturating_sub(at as u32), blocks);"),
        # An event with a block over its position.
        "batch-blocks_of": (F, "find_blocks(before, start.event, &mut blocks);", "find_blocks(&event.bytes, start.event, &mut blocks);"),
        # A known block that is as long, with the same CID, but other bytes.
        "batch-find": (F, "cid.to_bytes().as_slice() && its_bytes == bytes", "cid.to_bytes().as_slice() && its_bytes.len() == bytes.len()"),
        # Any block: it ends 36 bytes too late.
        "batch-add_one": (F, "        out.extend_from_slice(&cid.to_bytes());\n        out.extend_from_slice(bytes);\n    }\n    Some(())", "        out.extend_from_slice(bytes);\n    }\n    Some(())"),
        # A batch with a block that no event has: its kind has the wrong length.
        "batch-add_missing": (F, "out.get_mut(kind_at + 1..start)?.copy_from_slice(&length.to_le_bytes());", "out.get_mut(kind_at + 1..start)?.copy_from_slice(&length.to_be_bytes());"),
        "batch-put_place": (F, "    put_u64(out, sum);\n    Some(sum)\n", "    put_u64(out, sum);\n    Some(block.sum)\n"),
        # A commit with a node.
        "batch-put_commit": (F, "    'nodes: for (cid, bytes) in &commit.new_nodes {\n        put_place(secret, cid, bytes", "    'nodes: for (cid, _) in &commit.new_nodes {\n        put_place(secret, cid, &commit.commit_block"),
        # The bytes in front of the position go.
        "batch-put_position": (F, "bytes[at..at + 8].copy_from_slice", "bytes[..8].copy_from_slice"),
        # An event at 29: its position is that of its batch.
        "batch-fill_in": (F, "event.at as usize, start + event.event as u64", "event.at as usize, start"),
    },
    {
        # Bugs that keep the name of every fact, as those above in these two are refused only for a name. Here a block that is known gets one byte more.
        "batch-find": (F, "            return Some(*block);", "            return Some(Block { length: block.length.wrapping_add(1), ..*block });"),
        # New files whose top and base differ.
        "batch-encode": (F, "put_u64(&mut out, files.top);\n        put_u64(&mut out, files.base);", "put_u64(&mut out, files.base);\n        put_u64(&mut out, files.top);"),
    },
]
