#!/usr/bin/env python3
"""Turns plain Rattle into Rust that rustc accepts, for testing logic without the Rattle compiler.

    rt2rs.py SOURCE_DIR TARGET_DIR

After tools/codec/rt2rs.py, with what rattle/examples/zlib needs too: it drops the machine code of an `asm fn` and keeps
its Rattle body, and points what only Rattle's library has at tools/gzip/rattle_std.rs. That rustc accepts the result says
nothing of the contracts, which nobody has checked.
"""

import pathlib
import re
import sys

CLAUSES = ("requires", "ensures", "total_if", "panics_only_if", "canceled", "always", "spec")
MARKS = ("total", "never_panics", "partial", "unconfined", "targets", "dialect")


def skip_text(text, at):
    """The end of a comment, a string or a character that starts at `at`, or `at` if none does."""
    if text.startswith("//", at):
        end = text.find("\n", at)
        return len(text) if end < 0 else end
    if text[at] == '"':
        at += 1
        while text[at] != '"':
            at += 2 if text[at] == "\\" else 1
        return at + 1
    if text[at] == "'":
        found = re.compile(r"'(\\u\{[0-9a-fA-F]+\}|\\x..|\\.|[^\\'])'").match(text, at)
        return found.end() if found else at + 1  # a lifetime
    return at


def block_end(text, at):
    """The end of the block whose `{` is at `at`."""
    assert text[at] == "{", text[at : at + 40]
    depth = 0
    while True:
        after = skip_text(text, at)
        if after > at:
            at = after
            continue
        depth += {"{": 1, "}": -1}.get(text[at], 0)
        at += 1
        if depth == 0:
            return at


def take_out(text, pattern, tail=""):
    """Removes each match of `pattern`, which ends just before a `{`, with its block and then `tail`."""
    finder, kept, at, copied = re.compile(pattern), [], 0, 0
    while at < len(text):
        found = finder.match(text, at)
        if found and (at == 0 or not (text[at - 1].isalnum() or text[at - 1] in "_#")):
            end = block_end(text, found.end())
            rest = re.compile(tail).match(text, end)
            end = rest.end() if rest else end
            kept.append(text[copied:at])
            at = copied = end
        else:
            at = max(skip_text(text, at), at + 1)
    kept.append(text[copied:])
    return "".join(kept)


def to_rust(text):
    # Machine code has comments that begin with `--` and may hold an apostrophe.
    text = re.sub(r"^\s*-- .*\n", "", text, flags=re.M)
    text = take_out(text, r'for "[^"]*"\s*(?=\{)')
    text = re.sub(r"\basm fn\b", "fn", text)
    text = take_out(text, r"(unsafe )?impl(<[^{]*?>)? (Model|Owns) for [^{]*(?=\{)")
    text = take_out(text, r"ghost( \w+:| \w+ =)?\s*(?=\{)", r"\s*[;,]")
    text = take_out(text, r"prove!\s*(?=\{)", r"\s*;")
    text = take_out(text, r"(%s)\b\*?( \w+)?\s*(?=\{)" % "|".join(CLAUSES))
    text = re.sub(r"#!?\[(%s)(\([^\]]*\))?\]" % "|".join(MARKS), "", text)
    text = re.sub(r"\bDrop, |, Drop\b(?=[,)])", "", text)
    text = re.sub(r"#\[derive\(Drop\)\]", "", text)
    text = re.sub(r"use (core|std)::marker::Model;", "", text)
    text = re.sub(r"use (core::slice|std::vec)::", "use rattle_std::", text)
    # rustc has many of these as traits' methods.
    text = re.sub(r"use core::simd::(?:prelude::)?\{[^}]*\};", "use core::simd::{*, prelude::*};", text)
    text = re.sub(r"\bVec::zeroed\b", "rattle_std::zeroed", text)
    if ".extend_zeroed(" in text or "one_zeroed" in text:
        text = re.sub(r"^((?://(?!/).*\n|\s*\n|#!.*\n)*)", r"\1#[allow(unused_imports)] use rattle_std::ExtendZeroed;\n", text, count=1)
    return text


def main():
    source, target = map(pathlib.Path, sys.argv[1:3])
    for path in sorted(source.rglob("*.r[ts]")):
        out = (target / path.relative_to(source)).with_suffix(".rs")
        out.parent.mkdir(parents=True, exist_ok=True)
        text = path.read_text()
        text = to_rust(text) if path.suffix == ".rt" else text
        if path.name == "lib.rt":
            text = "#![feature(portable_simd)]\n#![allow(unused_labels, unused_imports, mismatched_lifetime_syntaxes, dead_code)]\n" + text
        out.write_text(text)


if __name__ == "__main__":
    main()
