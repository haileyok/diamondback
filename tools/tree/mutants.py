#!/usr/bin/env python3
"""Breaks one thing at a time in a copy of crates/mst and crates/repo, and says which of tools/tree's tests notice.

    tools/tree/mutants.py [NUMBER..]
    CONTRACTS=1 tools/tree/mutants.py [NUMBER..]    says which contracts notice, in the order in which they first did

It takes 5 seconds for each, or 25 for the contracts. It fails if a mutant survives that shouldn't, if it has no end (300 seconds, 16 GB), or if
its text isn't in the code any more. The copy and what it builds are in $TREE_SCRATCH/mutants, or mutants-contracts
(tree in $DIAMONDBACK_WORK by default, see tools/paths.sh).

planted/repo.py plants them in front of the proofs."""

import os
import pathlib
import shutil
import subprocess
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import paths  # noqa: E402

ROOT = pathlib.Path(__file__).resolve().parents[2]
CONTRACTS = os.environ.get("CONTRACTS") == "1"
WORK = pathlib.Path(os.environ.get("TREE_SCRATCH", paths.WORK / "tree")) / "mutants"
if CONTRACTS:
    WORK = WORK.with_name("mutants-contracts")

# File, what it has, and what it gets instead.
MUTANTS = [
    # Reading and writing blocks.
    ("mst/node", "if bytes[at] == NULL { at + 1 } else { at + LINK }", "at + LINK"),
    ("mst/node", "place.is_between = false", "{}"),
    ("mst/node", "is_between: count > 0 }", "is_between: true }"),
    ("mst/node", "place.index = i;", "place.index = i - 1;"),
    ("mst/node", "if !after.is_empty() {", "if false {"),
    ("mst/node", "if n < least {", "if n < least && false {"),
    ("mst/node", "*a, *b]) as u64, 1 << 8, rest)", "*a, *b]) as u64, 24, rest)"),
    ("mst/node", "Codec::Raw => None,", "Codec::Raw => Some((Child::Stored(cid), rest)),"),
    ("mst/node", "rest.len() > MAX_KEY - prefix", "rest.len() > MAX_KEY"),
    ("mst/node", "rest.is_empty()", "false"),
    ("mst/node", "before[prefix] < rest[0]", "before[prefix] <= rest[0]"),
    ("mst/node", "prefix > before.len() ||", "false ||"),
    # Which nodes are read, how, and what is checked of them.
    ("mst/read", "place.is_between && place.index == node.index", "place.is_between"),
    ("mst/read", "if layer <= own {", "if layer < own {"),
    ("mst/read", "    children[index] = child;\n", "    children[index] = child;\n    children.swap(0, index);\n"),
    ("mst/read", "Some(cid) => Some(Block { cid, bytes }),", "Some(_) => None,"),
    ("mst/read", "    if node.is_bare() {\n        return Err(MstError::Misplaced(cid));", "    if false {\n        return Err(MstError::Misplaced(cid));"),
    ("mst/read", "if !node.is_bare() && !fits(&node, layer)", "if !fits(&node, layer)"),
    ("mst/read", "if !node.is_bare() && !fits(&node, layer)", "if false"),
    ("mst/read", "            if !fits(&node, layer) {", "            if false {"),
    ("mst/walk", "fits(&node, layer) &&", "true &&"),
    ("mst/walk", "            is_root\n        } else {", "            is_root || !self.strict\n        } else {"),
    ("mst/walk", "bytes.len() > MAX_NODE", "false"),
    ("mst/walk", "bytes.len() > MAX_NODE", "bytes.len() >= MAX_NODE"),
    ("mst/read", "(layer > 0 || no_child(&node.children))", "true"),
    ("mst/walk", "!is_key(&items[i].key) ||", "false ||"),
    ("mst/walk", "let is_known = is_root && i == 0;", "let is_known = i == 0;"),
    ("mst/tree", "if layer > own {", "if layer >= own {"),
    ("mst/tree", "if layer > own {", "if false {"),
    ("mst/tree", "leads(node, first) && (keys.len() == 1 || leads(node, last))", "leads(node, first)"),
    ("mst/tree", "leads(node, first) && (keys.len() == 1 || leads(node, last))", "leads(node, last)"),
    ("mst/tree", "leads(node, first) && (keys.len() == 1 || leads(node, last))", "false"),
    ("mst/tree", "end = if found { first + 1 } else { first };", "end = first;"),
    ("mst/tree", "        next = first;\n", "        next = if found { first + 1 } else { first };\n"),
    # Edits.
    ("mst/tree", "        self.trim();\n", ""),
    ("mst/tree", "return open_seam(blocks, before, after, layer - 1);", "return Ok(());"),
    ("mst/tree", "            open_top(blocks, if before.is_empty()", "            return Ok(());\n            open_top(blocks, if before.is_empty()"),
    ("mst/edit", "            node.cid = None;\n            insert", "            insert"),
    ("mst/edit", "            node.cid = None;\n            replace", "            replace"),
    ("mst/edit", "            node.cid = None;\n            remove", "            remove"),
    ("mst/edit", "if let Some(cid) = cid {", "if let Some(cid) = cid && false {"),
    ("mst/edit", "if let Some(block) = read {", "if let Some(block) = read && false {"),
    ("mst/edit", "        (read, None)\n", "        (None, None)\n"),
    ("mst/edit", "        (None, read)\n", "        (None, None)\n"),
    ("mst/edit", "            node.is_bare()\n", "            false\n"),
    # Commits.
    ("repo/batch", "!holds(&slice, cid, bytes) &&", "!holds(&slice[new_nodes.len()..], cid, bytes) &&"),
    ("repo/batch", "!holds(&slice, cid, bytes) &&", "!holds(&slice[..new_nodes.len()], cid, bytes) &&"),
    ("repo/batch", "!is_among(others, cid, bytes) &&", "true &&"),
    ("repo/batch", "for &place in &batch.places {", "for place in 0..batch.places.len() {"),
    ("repo/batch", "car.len() > MAX_SLICE", "car.len() >= MAX_SLICE"),
    ("repo/batch", "car.len() > MAX_SLICE", "size_of(&slice) > MAX_SLICE"),
    ("repo/batch", "if old == new { None }", "if false { None }"),
    ("repo/event", "Some(_) => 12,", "Some(_) => 11,"),
    ("repo/event", "if op.prev.is_some() { 4 }", "if op.prev.is_some() { 3 }"),
    ("repo/event", "out.len() - 8", "out.len() - 9"),
    ("repo/commit", "if signature.is_some() { 6 }", "if signature.is_some() { 5 }"),
    # Checks of what comes from outside.
    ("mst/key", "byte >= 16", "byte >= 17"),
    ("mst/key", "if part == 0 || slashes == 1", "if slashes == 1"),
    ("mst/node", "if count > rest.len() / LEAST_ENTRY {", "if false {"),
    ("mst/tree", "if cid != value {", "if true {"),
    ("mst/tree", "            self.layer = 0;\n", ""),
    ("mst/walk", "            Ordering::Equal => return Err(MstError::Unordered),\n", "            Ordering::Equal => {}\n"),
    ("repo/batch", "if is_update && old.is_none()", "if false && is_update && old.is_none()"),
    ("repo/batch", "!holds(&slice, cid, bytes) &&", "true &&"),
    ("repo/event", "            write_null(&mut out);\n        }\n    }\n", "            write_text(\"\", &mut out);\n        }\n    }\n"),
    ("repo/event", "out.len() - 8", "out.len() - 7"),
    ("repo/event", "write_text(\"tooBig\", &mut out);\n    write_bool(false", "write_text(\"tooBig\", &mut out);\n    write_bool(true"),
    ("repo/event", "write_member(\"did\"", "write_member(\"dip\""),
    ("repo/commit", "sha256(&unsigned)", "sha256(&unsigned[1..])"),
    # A walk that steps over what it couldn't read.
    ("mst/walk", "let bytes = fetch(blocks, cid)?;", "let bytes = fetch(blocks, cid).inspect_err(|_| self.pass())?;"),
    # One at least for each function that none of the others changes.
    ("mst/key", "|| byte == b'~'", ""),
    ("mst/key", "left.cmp(right)", "left.len().cmp(&right.len()).then(left.cmp(right))"),
    ("mst/key", "let mut i = 0;\n    while i < left.len()", "let mut i = 0;\n    while i + 1 < left.len()"),
    ("mst/key", "out.extend_from_slice(bytes);", "out.extend(bytes.iter().skip(1));"),
    ("mst/node", "Child::Stored(_) => false,\n            Child::Open(_) => false,", "Child::Stored(_) => true,\n            Child::Open(_) => false,"),
    ("mst/node", "self.items.is_empty() && no_child", "no_child"),
    ("mst/node", "if !child.is_empty() {", "if false {"),
    ("mst/node", "    children.push(Child::Empty);\n    children.push(Child::Empty);\n", "    children.push(Child::Empty);\n"),
    ("mst/node", "let [0xd8, 0x2a, 0x58, 0x25, 0, bytes @ ..]", "let [0xd8, 0x2a, 0x58, _, _, bytes @ ..]"),
    ("mst/node", "let prefix = shared(before, key);", "let prefix = 0;"),
    ("mst/node", "Child::Empty => write_null(out),", "Child::Empty => {}"),
    ("mst/node", "    let left = bytes.len();\n    let (child, bytes) = read_child(bytes)?;", "    let (child, bytes) = read_child(bytes)?;\n    let left = bytes.len();"),
    ("mst/node", "Some(entry.rest)\n}", "Some(&entry.rest[1..])\n}"),
    ("mst/read", "Err(MstError::Block(error, cid))", "Err(MstError::Block(BlockError::Missing, cid))"),
    ("mst/read", "Err(error) => Err(MstError::Block(error, cid)),", "Err(_) => Err(MstError::Malformed(cid)),"),
    ("mst/tree", "Tree { root: bare(), layer: 0 }", "Tree { root: Child::Empty, layer: 0 }"),
    ("mst/tree", "Tree { root: Child::Stored(root), layer: 0 }", "Tree { root: Child::Stored(Cid { digest: [0; 32], ..root }), layer: 0 }"),
    ("mst/tree", "        self.layer = layer;\n        self.root = root;", "        self.root = root;"),
    ("mst/tree", "if let Some(cid) = node.cid {", "if let Some(cid) = node.cid && false {"),
    ("mst/tree", "    children.push(Child::Empty);\n    Child::Open(Box::new(Node { items: Vec::new(), children, read: None }))", "    Child::Open(Box::new(Node { items: Vec::new(), children, read: None }))"),
    ("mst/tree", "Ordering::Equal => return (i, true),", "Ordering::Equal => return (i + 1, true),"),
    ("mst/edit", "Ordering::Equal => return (i, true),", "Ordering::Equal => return (i, false),"),
    ("mst/edit", "let (before, after) = split(take_last(&mut children), key);", "let (after, before) = split(take_last(&mut children), key);"),
    ("mst/edit", "    match children.pop() {", "    children.reverse();\n    match children.pop() {"),
    ("mst/edit", "    items.append(&mut items_after);\n", ""),
    ("mst/edit", "children.push(merge(last, next));", "children.push(last);"),
    ("mst/edit", "while layer < to {", "while layer + 1 < to {"),
    ("mst/edit", "while layer < to {", "while layer <= to {"),
    ("mst/edit", "insert(&mut node.child, layer - 1, item, own);", "insert(&mut node.child, layer, item, own);"),
    ("mst/edit", "return Child::Stored(block.cid);", "return Child::Empty;"),
    ("mst/walk", "Walk { strict: true,", "Walk { strict: false,"),
    ("mst/walk", "Walk { strict: false, root: Some(root),", "Walk { strict: false, root: None,"),
    ("mst/walk", "frame.layer.saturating_sub(1)", "frame.layer"),
    ("mst/walk", "Child::Empty => frame.next += 1,", "Child::Empty => frame.next += 2,"),
    ("mst/walk", "                self.path.pop();\n                continue 'path;", "                return Ahead::End;"),
    ("mst/walk", "        self.root = None;\n", ""),
    ("mst/walk", "&theirs.node.items[theirs.next / 2].key)", "&theirs.node.items[0].key)"),
    ("mst/walk", "Ordering::Less => found.push(removed(&mut before)?),", "Ordering::Less => found.push(added(&mut after)?),"),
    ("mst/walk", "old: Some(value), new: None", "old: None, new: Some(value)"),
    ("mst/walk", "if old != new {", "if true {"),
    ("repo/batch", "cids.push(batch.write(&mut tree, blocks, i, write)?);", "cids.insert(0, batch.write(&mut tree, blocks, i, write)?);"),
    ("repo/batch", "self.nets[self.places[at]].new = new;", "self.nets[at].new = new;"),
    ("repo/batch", "self.nets[self.places[at]].new = new;\n            return;", "return;"),
    ("repo/batch", "Ordering::Less => low = middle + 1,", "Ordering::Less => return (middle, false),"),
    ("repo/batch", "if *other == cid && *held == bytes {", "if *other == cid {"),
    ("repo/batch", "if other == cid && held == bytes {", "if held == bytes {"),
    ("repo/batch", "size.saturating_add(bytes.len())", "size.saturating_add(bytes.len() + 1)"),
    ("repo/batch", "car::write_block(cid, bytes, &mut car);", "car::write_block(root, bytes, &mut car);"),
    ("repo/batch", "(Some(_), None) => Some(Action::Delete),", "(Some(_), None) => Some(Action::Update),"),
    ("repo/batch", "changes.push(Change { key, record: new });", "changes.push(Change { key, record: None });"),
    ("repo/batch", "(Some(head.commit), Some(head.rev), Some(head.data))", "(Some(head.data), Some(head.rev), Some(head.data))"),
    ("repo/batch", "(Some(head.commit), Some(head.rev), Some(head.data))", "(Some(head.commit), Some(rev), Some(head.data))"),
    ("repo/batch", "(Some(head.commit), Some(head.rev), Some(head.data))", "(Some(head.commit), Some(head.rev), Some(data))"),
    ("repo/batch", "Commit { account, cid,", "Commit { account: 0, cid,"),
    ("repo/event", "write_int(1, &mut out);", "write_int(2, &mut out);"),
    ("repo/event", "    write_text(name, out);\n    write_text(text, out);", "    write_text(text, out);\n    write_text(name, out);"),
    ("repo/event", "write_int(NO_SEQ, out);", "write_int(1, out);"),
    ("repo/event", "Event { account: commit.account, bytes: out, seq_at, time_ms }\n}\n\n/// The #sync", "Event { account: 0, bytes: out, seq_at, time_ms }\n}\n\n/// The #sync"),
    # What a function promises beside its value, of what is in memory and whether it changed.
    ("mst/tree", "        self.root = root;\n", ""),
    ("mst/tree", "        self.search(blocks, key, layer_of(key))\n",
        "        let found = self.search(blocks, key, layer_of(key));\n"
        "        if let Child::Open(node) = &self.root { if let Some(block) = &node.read { self.root = Child::Stored(block.cid) } }\n        found\n"),
    ("mst/tree", "        search(blocks, &mut self.root, self.layer, key, own)\n",
        "        if let Child::Open(node) = &mut self.root { node.read = None }\n"
        "        search(blocks, &mut self.root, self.layer, key, own)\n"),
    ("mst/tree", "items: Vec::new(), children, read: None }))", "items: Vec::new(), children, read: Some(crate::node::Block { cid: Cid { codec: cbor::Codec::DagCbor, digest: [0; 32] }, bytes: vec![] }) }))"),
    ("mst/tree", "    if before.is_empty() || after.is_empty() {\n", "    if before.is_empty() || after.is_empty() {\n        mem::swap(before, after);\n"),
    ("mst/read", "Ok(bytes) => Ok(bytes),", "Ok(bytes) => Ok(bytes[1..].to_vec()),"),
    ("mst/read", "cid: Some(cid), index, at, child", "cid: None, index, at, child"),
    ("mst/read", "        None => None,\n    };\n    Node {", "        None => Some(Block { cid: Cid::of(cbor::Codec::DagCbor, &bytes), bytes }),\n    };\n    Node {"),
    ("mst/walk", "Walk { strict: true, root: Some(root),", "Walk { strict: true, root: None,"),
    ("repo/batch", "Commit { account, cid, prev, rev, data,", "Commit { account, cid, prev, rev: since.unwrap_or(rev), data,"),
    ("repo/event", "&mut out);\n    Event { account: commit.account, bytes: out, seq_at, time_ms }\n}\n\n/// The header",
        "&mut out);\n    Event { account: commit.account, bytes: out, seq_at, time_ms: 0 }\n}\n\n/// The header"),
    # What the proofs of repo have to refuse as well, with those of repo above.
    ("repo/batch", "if is_create && old.is_some() {", "if false {"),
    ("repo/batch", "Err(MstError::Key) => return Err(RepoError::BadKey(i)),", "Err(MstError::Key) => return Err(RepoError::BadKey(0)),"),
    ("repo/batch", "self.note(key, old, new);", "self.note(key, None, new);"),
    ("repo/batch", "let middle = low + (high - low) / 2;", "let middle = low + (high - low) / 2 + 1;"),
    ("repo/batch", "Ordering::Equal => return (middle, true),", "Ordering::Equal => return (low, true),"),
    ("repo/batch", "self.places.insert(at, self.nets.len());", "self.places.push(self.nets.len());"),
    ("repo/batch", "        i += 1;\n", "        i += 2;\n"),
    ("repo/batch", "slice.push((commit, commit_block));", "slice.insert(0, (commit, commit_block));"),
    ("repo/batch", "(None, None) => continue,", "(None, None) => None,"),
]

# No result shows these: a tree without keys whose layer or root is another one, blocks that are the same but for a broken SHA-256, how much
# memory is asked for, and an edge that changes sides before both sides are merged. The contracts notice them.
ONLY_FOR_CONTRACTS = {60, 85, 114, 115, 116, 132}
# And no contract may speak of these: a node that is read in full where it could be passed (`costs` notices), and the order of the records in
# a CAR, on which no reader may depend (the reference's vectors notice).
NOT_FOR_CONTRACTS = {28, 31, 48}


def main():
    chosen = [int(number) for number in sys.argv[1:]] or range(len(MUTANTS))
    shutil.rmtree(WORK / "copy", ignore_errors=True)
    for folder in ["crates", "tools/tree", "vectors/tree"]:
        shutil.copytree(ROOT / folder, WORK / "copy" / folder)
    for file in ["strip.py", "paths.sh"]:
        shutil.copy(ROOT / "tools" / file, WORK / "copy/tools")
    environment = dict(os.environ, TREE_SCRATCH=str(WORK), CARGO_BUILD_JOBS="4")
    is_good = True
    for number in chosen:
        file, old, new = MUTANTS[number]
        path = pathlib.Path("crates", file.replace("/", "/src/") + ".rt")
        code = (WORK / "copy" / path).read_text()
        if code.count(old) != 1:
            print(f"{number} {file}: {old!r} is there {code.count(old)} times", flush=True)
            is_good = False
            continue
        (WORK / "copy" / path).write_text(code.replace(old, new))
        command = [ROOT / "tools/limited", "-t", "300", WORK / "copy/tools/tree/run.sh"] + (["test", "-p", "contracts", "--", "--nocapture"] if CONTRACTS else [])
        run = subprocess.run(command, env=environment, capture_output=True, text=True)
        (WORK / "copy" / path).write_text(code)
        lines = (run.stdout + run.stderr).splitlines()
        failed = [line.split()[1] for line in lines if line.startswith("test ") and line.endswith("FAILED")]
        if CONTRACTS:
            failed = [line.removeprefix("FIRST BROKEN: ") for line in lines if line.startswith("FIRST BROKEN: ") and line[14:]]
        what = " ".join(failed)
        if not failed:
            is_expected = number in (NOT_FOR_CONTRACTS if CONTRACTS else ONLY_FOR_CONTRACTS)
            is_compiled = "error: could not compile" not in run.stderr
            what = "survived, as it should" if is_expected else "SURVIVED"
            if run.returncode != 0:
                is_expected = is_compiled and run.returncode not in (124, 137)
                what = "dies" if is_expected else "HAS NO END" if is_compiled else "DOESN'T COMPILE"
            is_good = is_good and is_expected
        print(f"{number} {file}: {old.strip()!r} -> {new.strip()!r}: {what}", flush=True)
    sys.exit(not is_good)


if __name__ == "__main__":
    main()
