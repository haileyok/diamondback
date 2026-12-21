"""Changes that are no bugs, for tools/rattle/plant.py: `tools/rattle/plant.py store crates/store/tools/planted/batch_harmless.py --only`. Whoever makes one of them should have
nothing to prove again. What is refused here says how much the proofs hang on how the code is written."""
F = "batch.rt"
ROUNDS = [
    {
        "batch-behind": (F, "start.checked_add(u32::try_from(count).ok()?)", "u32::try_from(count).ok()?.checked_add(start)"),
        "batch-sections": (F, "        at += section.len();\n", "        at += size as usize;\n"),
        "batch-find_blocks": (F, "checked_sub(cursor.rest().len() + bytes.len())", "checked_sub(bytes.len() + cursor.rest().len())"),
        # The byte in front of a position says that it is a number, so no CAR ends with it.
        "batch-blocks_of": (F, "        if let Some((_, before)) = before.split_last() {\n            find_blocks(before, start.event, &mut blocks);\n        }\n", "        find_blocks(before, start.event, &mut blocks);\n"),
        "batch-find": (F, "its_cid.as_slice() == cid.to_bytes().as_slice() && its_bytes == bytes", "its_bytes == bytes && its_cid.as_slice() == cid.to_bytes().as_slice()"),
        "batch-add_one": (F, "at, length, sum: 0 });\n        out.extend_from_slice(&cid.to_bytes());\n        out.extend_from_slice(bytes);\n", "at, length, sum: 0 });\n        out.extend_from_slice(cid.to_bytes().as_slice());\n        out.extend_from_slice(bytes);\n"),
        "batch-add_missing": (F, "    known.sort_unstable_by_key(|block| (block.prefix, block.at));\n", "    known.sort_unstable_by_key(|block| (block.prefix, block.at, block.length));\n"),
        "batch-put_place": (F, "    put_u32(out, block.at);\n    put_u32(out, block.length);\n    put_u64(out, sum);\n    Some(sum)", "    let Block { at, length, .. } = block;\n    put_u32(out, at);\n    put_u32(out, length);\n    put_u64(out, sum);\n    Some(sum)"),
        "batch-put_commit": (F, "u32::try_from(commit.new_nodes.len() + 1).ok()?", "u32::try_from(1 + commit.new_nodes.len()).ok()?"),
        "batch-encode": (F, "    let mut events = Vec::with_capacity(batch.events.len());", "    let mut events = Vec::new();"),
        "batch-put_position": (F, "    bytes[at..at + 8].copy_from_slice", "    let end = at + 8;\n    bytes[at..end].copy_from_slice"),
        "batch-fill_in": (F, "start + event.event as u64", "u64::from(event.event) + start"),
    },
    {
        "batch-sections": (F, "        if size == 0 || size > (car.len() - at) as u64 {", "        if size > (car.len() - at) as u64 || size == 0 {"),
        "batch-blocks_of": (F, "    blocks.sort_unstable_by_key(|block| (block.prefix, block.at));", "    blocks.sort_unstable_by_key(|block| block.prefix);"),
        "batch-find": (F, "        if block.prefix != prefix {\n            return None;\n        }\n", "        if block.prefix > prefix {\n            return None;\n        }\n"),
        "batch-add_one": (F, "    if find(cid, bytes, known, out).is_none() {", "    let found = find(cid, bytes, known, out);\n    if found.is_none() {"),
        "batch-add_missing": (F, "    if added.is_empty() {\n        out.truncate(kind_at);", "    if added.len() == 0 {\n        out.truncate(kind_at);"),
    },
    {
        # A CAR that began with the position's last byte would have its first block further behind, as its own length and its header come first.
        "batch-blocks_of": (F, "(rest.get(8..), start.at.checked_add(8))", "(rest.get(7..), start.at.checked_add(7))"),
    },
]
