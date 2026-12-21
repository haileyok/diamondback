"""Vectors about trees and commits, and a second tree to compare the specs with.

Everything here is checked against what other implementations wrote before a claim is made of it: roots and lists of nodes against
vectors/tree/sequences.jsonl (atmos and the reference), and the blocks of events against the frames in vectors/tree-specs.
"""

import base64
import hashlib
import json
import pathlib

ROOT = pathlib.Path(__file__).resolve().parents[2]
RAW, CBOR = 0x55, 0x71


def cid_of(block, codec=CBOR):
    return bytes([1, codec, 0x12, 32]) + hashlib.sha256(block).digest()


def cid_from(text):
    return base64.b32decode(text[1:].upper() + "=" * (-len(text[1:]) % 8))


def cid_text(cid):
    return "b" + base64.b32encode(cid).decode().lower().rstrip("=")


def head(kind, n):
    if n < 24:
        return bytes([kind << 5 | n])
    size = next(s for s in (1, 2, 4, 8) if n < 256**s)
    return bytes([kind << 5 | (24 + (1, 2, 4, 8).index(size))]) + n.to_bytes(size, "big")


def encode(it):
    """A value: None, bool, int, str, bytes, ("cid", bytes), list, dict."""
    if it is None or isinstance(it, bool):
        return {None: b"\xf6", False: b"\xf4", True: b"\xf5"}[it]
    if isinstance(it, int):
        return head(0, it) if it >= 0 else head(1, -1 - it)
    if isinstance(it, str):
        return head(3, len(it.encode())) + it.encode()
    if isinstance(it, bytes):
        return head(2, len(it)) + it
    if isinstance(it, tuple):
        return b"\xd8\x2a" + encode(b"\0" + it[1])
    if isinstance(it, list):
        return head(4, len(it)) + b"".join(map(encode, it))
    order = sorted(it, key=lambda key: (len(key.encode()), key.encode()))
    return head(5, len(it)) + b"".join(encode(key) + encode(it[key]) for key in order)


def decode(b, i=0):
    """The value at `i`, and where it ends."""
    kind, n = b[i] >> 5, b[i] & 31
    i += 1
    if 24 <= n < 28 and kind != 7:
        size = 1 << (n - 24)
        n, i = int.from_bytes(b[i : i + size], "big"), i + size
    if kind == 0:
        return n, i
    if kind == 1:
        return -1 - n, i
    if kind == 2:
        return b[i : i + n], i + n
    if kind == 3:
        return b[i : i + n].decode(), i + n
    if kind == 4:
        them = []
        for _ in range(n):
            it, i = decode(b, i)
            them.append(it)
        return them, i
    if kind == 5:
        them = {}
        for _ in range(n):
            key, i = decode(b, i)
            them[key], i = decode(b, i)
        return them, i
    if kind == 6:
        it, i = decode(b, i)
        return ("cid", it[1:]), i
    return {20: False, 21: True, 22: None}[n], i


def varint(b, i):
    n = shift = 0
    while True:
        n |= (b[i] & 127) << shift
        i, shift = i + 1, shift + 7
        if b[i - 1] < 128:
            return n, i


def car_blocks(car):
    """The root and the blocks of a CAR."""
    size, i = varint(car, 0)
    root = decode(car[i : i + size])[0]["roots"][0][1]
    i, them = i + size, []
    while i < len(car):
        size, i = varint(car, i)
        cid, block = car[i : i + 36], car[i + 36 : i + size]
        assert cid_of(block, cid[1]) == cid
        them.append((cid, block))
        i += size
    return root, them


def layer(key):
    digits = "".join(f"{byte:08b}" for byte in hashlib.sha256(key).digest())
    return (len(digits) - len(digits.lstrip("0"))) // 2


class Node:
    """A node of the tree of `records`, a sorted list of (key, value). The specs go through that list once for each layer. This cuts it at
    the keys of the layer that they give, and gives each part to a node below."""

    def __init__(self, records, at, low=None, high=None):
        self.low, self.high = low, high  # the keys next to all that it holds
        cuts = [i for i, (key, _) in enumerate(records) if layer(key) == at]
        self.records = [records[i] for i in cuts]
        starts, ends = [0] + [i + 1 for i in cuts], cuts + [len(records)]
        bounds = [low] + [key for key, _ in self.records] + [high]
        self.children = [
            Node(records[start:end], at - 1, bounds[n], bounds[n + 1]) if start < end else None
            for n, (start, end) in enumerate(zip(starts, ends))
        ]
        before, entries = b"", []
        for (key, value), child in zip(self.records, self.children[1:]):
            same = next((i for i, (a, b) in enumerate(zip(before, key)) if a != b), min(len(before), len(key)))
            entries.append({"k": key[same:], "p": same, "t": child and ("cid", child.cid), "v": ("cid", value)})
            before = key
        self.block = encode({"e": entries, "l": self.children[0] and ("cid", self.children[0].cid)})
        self.cid = cid_of(self.block)

    def nodes(self):
        """Each before those below it."""
        return [self] + [node for child in self.children if child for node in child.nodes()]

    def covering(self, keys):
        spans = lambda node: any((node.low is None or node.low <= key) and (node.high is None or key <= node.high) for key in keys)
        return [self] + [node for child in self.children if child and spans(child) for node in child.covering(keys)]

    def way(self, key):
        i = sum(one < key for one, _ in self.records)
        found = i < len(self.records) and self.records[i][0] == key
        child = None if found else self.children[i]
        return [self] + (child.way(key) if child else [])


def tree(records):
    them = sorted(records.items())
    return Node(them, max((layer(key) for key, _ in them), default=0))


def digest(cids):
    return hashlib.sha256("\n".join(map(cid_text, cids)).encode()).hexdigest()


def record(n):
    return encode({"n": n})


class Commit:
    """A commit of sequences.jsonl, whose vectors its own tree has passed."""

    def __init__(self, raw, old, name):
        self.name, self.old = name, old
        self.writes = [(action, key.encode(), n) for action, key, n in raw["writes"]]
        self.new, self.keys, touched = dict(old), [], {}
        for action, key, n in self.writes:
            assert (key in self.new) == (action != "create")
            if key not in touched:
                self.keys.append(key)
            touched[key] = n
            if action == "delete":
                del self.new[key]
            else:
                self.new[key] = cid_of(record(n))
        self.ops = [(key, old.get(key), self.new.get(key)) for key in self.keys if old.get(key) != self.new.get(key)]
        self.tree, self.old_tree = tree(self.new), tree(old)
        self.root, self.raw = cid_from(raw["root"]), raw
        assert self.tree.cid == self.root, name
        had = {node.cid for node in self.old_tree.nodes()}
        assert digest(sorted((node.cid for node in self.tree.nodes() if node.cid not in had), key=cid_text)) == raw["nodes"], name
        self.covering = self.tree.covering(self.keys)
        if "slice" in raw:
            records = {cid_of(record(touched[key])) for key in self.keys if key in self.new}
            cids = records | {node.cid for node in self.covering} | {cid_from(raw["commit"])}
            assert digest(sorted(cids, key=cid_text)) == raw["slice"], name
            assert digest(node.cid for node in self.tree.way(self.writes[0][1])) == raw["proof"], name


def sequences():
    """Each a list of commits, one after the other."""
    for i, line in enumerate((ROOT / "vectors/tree/sequences.jsonl").read_text().splitlines()):
        run, old, commits = json.loads(line), {}, []
        for j, raw in enumerate(run["commits"]):
            commits.append(Commit(raw, old, f"s{i}_{j}"))
            old = commits[-1].new
        yield commits


def fixtures():
    return json.loads((ROOT / "vectors/tree/commit-proof-fixtures.json").read_text())


if __name__ == "__main__":
    them = [commit for commits in sequences() for commit in commits]
    print(len(them), "commits,", sum("slice" in commit.raw for commit in them), "with a slice, agree with their vectors")
