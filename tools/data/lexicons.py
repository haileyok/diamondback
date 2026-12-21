#!/usr/bin/env python3
"""Writes crates/lexicon/src/documents/1.json and so on: every lexicon that the reference's PDS checks against, one document a line.

    lexicons.py DIR

Each file is a list of its own and has less than 60,000 characters, as Rattle's prover takes no text of over 65,536. Lexicons::builtin names the files.

DIR holds the documents that `lex install` fetched, which is packages/pds/lexicons in a built checkout of atproto. What no check
reads is left out: descriptions, known values, errors, permission sets and what methods answer.
"""

import json
import pathlib
import sys

TO, MOST = pathlib.Path(__file__).resolve().parents[2] / "crates/lexicon/src/documents", 60_000
UNREAD = {"description", "knownValues", "errors", "output", "message", "revision"}


def without_unread(value, is_names=False):
    """`is_names` where the keys are names of properties or definitions, which may be any of those words."""
    if isinstance(value, list):
        return [without_unread(item) for item in value]
    if not isinstance(value, dict):
        return value
    return {
        key: without_unread(item, not is_names and key in ("properties", "defs"))
        for key, item in value.items()
        if is_names or key not in UNREAD
    }


def main():
    documents = []
    for path in sorted(pathlib.Path(sys.argv[1]).rglob("*.json")):
        document = without_unread(json.loads(path.read_text()))
        document.pop("$type", None)
        document["defs"] = {name: item for name, item in document["defs"].items() if item["type"] not in ("permission-set", "space")}
        documents.append(document)
    documents.sort(key=lambda document: document["id"])
    lines = [json.dumps(document, ensure_ascii=False, separators=(",", ":")) for document in documents]
    write(lines)


def write(lines):
    lists = [[]]
    for line in lines:
        if sum(len(it) + 2 for it in lists[-1]) + len(line) + 4 > MOST:
            lists.append([])
        lists[-1].append(line)
    for old in TO.glob("*.json"):
        old.unlink()
    TO.mkdir(exist_ok=True)
    for number, one in enumerate(lists, 1):
        (TO / f"{number}.json").write_text("[\n" + ",\n".join(one) + "\n]\n")


main()
