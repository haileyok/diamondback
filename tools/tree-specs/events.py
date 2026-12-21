"""Has atmos write the events of some commits of sequences.jsonl: events.py PROGRAM > events.txt, where PROGRAM is events.go, built.

A line has the commit's name, its kind, and the frame in hex. The CAR's blocks are in an order that the specs leave free.
"""

import base64
import json
import subprocess
import sys

from oracle import ROOT, cid_from, cid_text, encode, record, sequences

SEQ, TIME = 1 << 32, "2026-12-18T12:00:00.000Z"
MOST, EVERY = 8, 6  # events of at most so many blocks, and one in so many of those


def signatures():
    """By the commit's CID: its rev, and its signature."""
    lines = (ROOT / "vectors/tree-specs/commits.txt").read_text().splitlines()
    return {cid_from(cid): (rev, bytes.fromhex(signature)) for rev, _, signature, cid in map(str.split, lines)}


def varint(n):
    return bytes([n]) if n < 128 else bytes([n % 128 + 128]) + varint(n // 128)


def car(root, blocks):
    framed = lambda part: varint(len(part)) + part
    header = encode({"roots": [("cid", root)], "version": 1})
    return framed(header) + b"".join(framed(cid + block) for cid, block in blocks)


def commit_block(did, rev, data, signature):
    return encode({"did": did, "rev": rev, "sig": signature, "data": ("cid", data), "prev": None, "version": 3})


def slice_of(commit, block):
    """The commit, the nodes and the records, each once."""
    last = {key: n for _, key, n in commit.writes}
    blocks = {cid_from(commit.raw["commit"]): block} | {node.cid: node.block for node in commit.covering}
    for key in commit.keys:
        if key in commit.new:
            blocks[commit.new[key]] = record(last[key])
    return list(blocks.items())


def chosen():
    """(the commit before or None, the commit, its slice) of those that are small enough."""
    did, them, count = "did:plc:ewvi7nxzyoun6zhxrhs64oiz", signatures(), 0
    for commits in sequences():
        before = None
        for commit in commits:
            if "commit" in commit.raw:
                rev, signature = them[cid_from(commit.raw["commit"])]
                commit.did, commit.rev, commit.signature = did, rev, signature
                commit.slice = slice_of(commit, commit_block(did, rev, commit.root, signature))
                if len(commit.slice) <= MOST and (before or commit is commits[0]):
                    count += 1
                    if count % EVERY == 1:
                        yield before, commit
            before = commit if "commit" in commit.raw else None


if __name__ == "__main__":
    link = lambda cid: cid and {"$link": cid_text(cid)}
    blob = lambda it: {"$bytes": base64.b64encode(it).decode().rstrip("=")}
    names, lines = [], []
    for i, (before, commit) in enumerate(chosen()):
        cid = cid_from(commit.raw["commit"])
        ops = [
            {"action": "create" if not old else "update" if new else "delete", "path": key.decode(), "cid": link(new)}
            | ({"prev": link(old)} if old else {})
            for key, old, new in commit.ops
        ]
        event = {"blobs": [], "blocks": blob(car(cid, commit.slice)), "commit": link(cid), "ops": ops, "rebase": False, "tooBig": False,
                 "repo": commit.did, "rev": commit.rev, "seq": SEQ + i, "since": before and before.rev, "time": TIME}
        names.append(f"{commit.name} commit")
        lines.append(json.dumps(event | ({"prevData": link(before.root)} if before else {})))
        if i % 8 == 0:
            sync = {"blocks": blob(car(cid, commit.slice[:1])), "did": commit.did, "rev": commit.rev, "seq": SEQ + i, "time": TIME}
            names.append(f"{commit.name} sync")
            lines.append(json.dumps(sync))
    frames = subprocess.run([sys.argv[1]], input="\n".join(lines), text=True, capture_output=True, check=True).stdout.split()
    for name, frame in zip(names, frames, strict=True):
        print(name, frame)
