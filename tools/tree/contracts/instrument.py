#!/usr/bin/env python3
"""instrument.py CRATE_SRC WRAPPERS COPY: puts the functions of the folder WRAPPERS around those of the same name in COPY, which strip.py
made of CRATE_SRC. Each calls the function itself as NAME_itself, and checks its contract with what it was given and gives.

It fails if a clause of the crate has no check of its name, or the other way around: "file::function", or "Type::function", and then
"requires" and the clause's own name if it has them."""
import pathlib
import re
import sys

source, wrappers, copy = map(pathlib.Path, sys.argv[1:])


def end_of(text, start):
    """Where the block ends that begins there."""
    opening = text[start]
    closing = {"{": "}", "(": ")", "<": ">"}[opening]
    depth = 0
    for i in range(start, len(text)):
        depth += (text[i] == opening) - (text[i] == closing and text[i - 1] != "-")
        if depth == 0:
            return i + 1


def clauses(file):
    text = re.sub(r"(^|\s)//.*$", "", file.read_text(), flags=re.M)
    types = [(m.start(), end_of(text, m.end() - 1), m[1]) for m in re.finditer(r"^(?:impl|pub trait) (\w+)[^{]*\{", text, re.M)]
    for function in re.finditer(r"\bfn (\w+)", text):
        at = function.end()
        while text[at] in "<(":
            at = end_of(text, at)
        at = re.compile(r"\n\s*(?=requires|ensures)|\s*\{|;").search(text, at).end()
        holder = next((name for start, end, name in types if start < function.start() < end), file.stem)
        while clause := re.compile(r"\s*(requires|ensures)( \w+)? (?=\{)").match(text, at):
            at = end_of(text, clause.end())
            yield f"{holder}::{function[1]}{' requires' if clause[1] == 'requires' else ''}{clause[2] or ''}"


wanted = {name for file in source.glob("*.rt") for name in clauses(file)} - {"Blocks::get"}
checked = set()
for file in sorted(wrappers.glob("*.rs")):
    own = file.read_text()
    checked |= set(re.findall(r'\w+\("(\w+::[^"]+)"', own))
    path = copy / file.name
    code = path.read_text()
    for name in sorted(set(re.findall(r"\b(\w+)_itself\b", own))):
        definition = re.compile(rf"\bfn {name}\b")
        ours, theirs = len(definition.findall(own)), len(definition.findall(code))
        if ours != theirs or not ours:
            sys.exit(f"{file}: {ours} functions around {theirs} of the name {name}")
        code = definition.sub(f"fn {name}_itself", code)
    path.write_text(code + "\n// ---- The contracts\n\n" + own)
checked = {name for name in checked if not name.endswith(" invariant")}
if wanted != checked:
    sys.exit(f"{source}: no check of {sorted(wanted - checked)}, and no clause for {sorted(checked - wanted)}")
print(f"{source}: {len(wanted)} clauses are checked", file=sys.stderr)
