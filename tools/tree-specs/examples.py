"""Turns vectors into claims for antt, which it checks by computing the specs. `check.py` runs them.

A claim is (name, statement). It says that a spec gives what another implementation gave, or that it refuses what is wrong.
"""

import base64
import json
from itertools import permutations

from events import SEQ, TIME
from oracle import CBOR, ROOT, car_blocks, cid_from, cid_of, decode, layer, record, tree

OPEN = "unfolding layer link block cid commit_block native.List.replicate"
USES = """from Rattle.cbor.specs.Data use Cid, DagCbor, Raw
from Rattle.mst.specs.Blocks use Block, block, blocks, cid, link, root, root_of
from Rattle.mst.specs.Covering use Op, cover, is_same, touches, undo, way
use Rattle.mst.specs.Edits
from Rattle.mst.specs.Keys use Key, is_key, layer
use Rattle.mst.specs.Records
from Rattle.mst.specs.Records use Records
from Rattle.mst.specs.Tree use Tree, empty, last, node, records_of, stored, tree, upto
from Rattle.repo.specs.Commit use Commit, commit_block, commit_cid
from Rattle.repo.specs.Event use commit_event, sync_event
from Rattle.repo.specs.Writes use Write, create, delete, ops, perform_all, update
from std.Bool use Bool, false, true
from std.List use List, [], map, ◌∷◌
use std.Option
from std.Option use Option, none, some
from std.Path use refl, ◌≡◌
from text.TextBytes use bytes
"""


def items(them):
    them = list(them)
    return "[ " + ", ".join(them) + " ]" if them else "[]"


def numbers(them):
    return items(map(str, them))


def text(key):
    return f'(bytes "{key.decode()}")'


def cid(it):
    return f"(record {{ codec = {'DagCbor' if it[1] == CBOR else 'Raw'}; digest = {numbers(it[4:])} }})"


def option(it):
    return f"(some {it})" if it else "none"


class File:
    """A module: definitions, and claims by `refl`."""

    def __init__(self):
        self.text, self.count, self.values = [USES], 0, {}

    def define(self, name, type_, body):
        self.text.append(f"\nabbrev {name} : {type_}\n{name} = {body}")

    def claim(self, name, statement):
        self.text.append(f"\n{name} : {statement}\n{OPEN}\n{name} = refl")
        self.count += 1

    def value(self, it):
        """A CID by a short name."""
        if it is None:
            return None
        if it not in self.values:
            self.values[it] = f"v{len(self.values)}"
            self.define(self.values[it], "Cid", cid(it))
        return self.values[it]

    def records(self, them):
        return items([f"({text(key)}, {self.value(them[key])})" for key in sorted(them)])

    def cids(self, them):
        return items([cid(it) for it in them])

    def op(self, op):
        key, old, new = op
        return f"record {{ key = {text(key)}; prev = {option(self.value(old))}; cid = {option(self.value(new))} }}"

    def ops(self, them):
        return items(map(self.op, them))

    def __str__(self):
        return "\n".join(self.text) + "\n"


GIVES = "map (λ it. it.0) (blocks ({})) ≡ {}"


def commit_claims(file, commit):
    """What atmos and the reference made of a commit (vectors/tree/sequences.jsonl)."""
    s, name = file, commit.name
    changes = [(key, None if action == "delete" else cid_of(record(n))) for action, key, n in commit.writes]
    writes = [f"{action} {text(key)}" + ("" if action == "delete" else f" {numbers(record(n))}") for action, key, n in commit.writes]
    keys = items(map(text, commit.keys))
    s.define(f"{name}_old", "Records", s.records(commit.old))
    s.define(f"{name}_new", "Records", s.records(commit.new))
    s.define(f"{name}_writes", "List Write", items(writes))
    s.define(f"{name}_changes", "List (Key × Option Cid)", items([f"({text(key)}, {option(s.value(it))})" for key, it in changes]))
    s.define(f"{name}_ops", "List Op", s.ops(commit.ops))
    s.define(f"{name}_part", "Tree", f"cover {keys} (tree {name}_new)")

    s.claim(f"{name}_root", f"root {name}_new ≡ {cid(commit.root)}")
    s.claim(f"{name}_map", f"Records.change_all {name}_changes {name}_old ≡ {name}_new")
    s.claim(f"{name}_tree", f"Edits.change_all {name}_changes (tree {name}_old) ≡ some (tree {name}_new)")
    s.claim(f"{name}_writes_do", f"perform_all {name}_writes {name}_old ≡ some {name}_new")
    s.claim(f"{name}_ops_are", f"ops {name}_writes {name}_old {name}_new ≡ {name}_ops")
    s.claim(f"{name}_covering", GIVES.format(f"{name}_part", s.cids(node.cid for node in commit.covering)))
    s.claim(f"{name}_way", GIVES.format(
        f"way {text(commit.writes[0][1])} (tree {name}_new)", s.cids(node.cid for node in commit.tree.way(commit.writes[0][1]))))
    old = f"≡ some {cid(commit.old_tree.cid)}"
    s.claim(f"{name}_undone", f"Option.map root_of (undo {name}_ops {name}_part) {old}")
    s.claim(f"{name}_undone_backwards", f"Option.map root_of (undo {s.ops(commit.ops[::-1])} {name}_part) {old}")


def fixture_claims(file, i, fixture):
    """The reference's covering proofs, whose keys have their layers in their names, and what goes wrong without a part of them."""
    s, name, value = file, f"f{i}", cid_from(fixture["leafValue"])
    keys = lambda what: [key.encode() for key in fixture[what]]
    old = {key: value for key in keys("keys")}
    new = {key: value for key in keys("keys") + keys("adds") if key not in keys("dels")}
    ops = [(key, None, value) for key in keys("adds")] + [(key, value, None) for key in keys("dels")]
    named = keys("adds") + keys("dels")
    old_root, new_root = cid_from(fixture["rootBeforeCommit"]), cid_from(fixture["rootAfterCommit"])
    assert tree(old).cid == old_root and tree(new).cid == new_root
    assert {cid_from(it) for it in fixture["blocksInProof"]} <= {node.cid for node in tree(new).covering(named)}
    s.define(f"{name}_new", "Records", s.records(new))
    s.define(f"{name}_part", "Tree", f"cover {items(map(text, named))} (tree {name}_new)")
    s.claim(f"{name}_old", f"root {s.records(old)} ≡ {cid(old_root)}")
    s.claim(f"{name}_new_root", f"root {name}_new ≡ {cid(new_root)}")
    for n, order in enumerate(permutations(ops)):
        s.claim(f"{name}_undone_{n}", f"Option.map root_of (undo {s.ops(order)} {name}_part) ≡ some {cid(old_root)}")
    # An op that is left out leaves another root.
    for n in range(len(ops)):
        s.claim(f"{name}_less_{n}", f"{is_old(s, ops[:n] + ops[n + 1:], f'{name}_part', old_root)} ≡ some false")


def is_old(file, ops, part, root):
    """Whether undoing gives the old root. `none`: it can't be undone."""
    return f"Option.map (λ it. is_same (some (root_of it)) (some {file.value(root)})) (undo {file.ops(ops)} {part})"


def emptied(file):
    """Commits that replace the only record (vectors/tree/emptied.json)."""
    s = file
    for n, case in enumerate(json.loads((ROOT / "vectors/tree/emptied.json").read_text())):
        name, (old_key, old_n) = f"emptied_{n}", case["before"]
        old, writes = {old_key.encode(): cid_of(record(old_n))}, [(action, key.encode(), it) for action, key, it in case["writes"]]
        new = {key: cid_of(record(it)) for action, key, it in writes if action == "create" and ["delete", key.decode(), None] not in case["writes"]}
        (new_key, value), = new.items()
        ops = [(new_key, None, value), (old_key.encode(), old[old_key.encode()], None)]
        changes = [f"({text(key)}, {option(it and s.value(cid_of(record(it))))})" for _, key, it in writes]
        s.define(f"{name}_old", "Records", s.records(old))
        s.define(f"{name}_new", "Records", s.records(new))
        s.define(f"{name}_writes", "List Write", items(f"{action} {text(key)}" + (f" {numbers(record(it))}" if it else "") for action, key, it in writes))
        s.define(f"{name}_part", "Tree", f"cover {items(text(key) for key, *_ in ops)} (tree {name}_new)")
        s.claim(f"{name}_root", f"root {name}_new ≡ {cid(cid_from(case['root']))}")
        s.claim(f"{name}_tree", f"Edits.change_all {items(changes)} (tree {name}_old) ≡ some (tree {name}_new)")
        s.claim(f"{name}_writes_do", f"perform_all {name}_writes {name}_old ≡ some {name}_new")
        for m, order in enumerate(permutations(ops)):
            s.claim(f"{name}_undone_{m}", f"Option.map root_of (undo {s.ops(order)} {name}_part) ≡ some {cid(tree(old).cid)}")


def refusals(file, commit):
    """False claims about what a commit did, each of which has to be refused."""
    s, name, part = file, commit.name, f"{commit.name}_part"
    root, other = commit.old_tree.cid, cid_of(b"another")
    for n, (key, old, new) in enumerate(commit.ops):
        rest = commit.ops[:n] + commit.ops[n + 1:]
        with_op = lambda op: rest[:n] + [op] + rest[n:]
        s.claim(f"{name}_without_{n}", f"{is_old(s, rest, part, root)} ≡ some false")
        s.claim(f"{name}_wrong_prev_{n}", f"{is_old(s, with_op((key, other, new)), part, root)} ≡ some false")
        s.claim(f"{name}_wrong_cid_{n}", f"{is_old(s, with_op((key, old, other)), part, root)} ≡ none")
        if new and old:  # an update isn't a deletion
            s.claim(f"{name}_not_gone_{n}", f"{is_old(s, with_op((key, old, None)), part, root)} ≡ none")
            s.claim(f"{name}_not_new_{n}", f"{is_old(s, with_op((key, None, new)), part, root)} ≡ some false")
    # A record whose value is another, or that is missing, gives another root.
    for n, key in enumerate(sorted(commit.new)[:4]):
        for what, them in ("less", {**commit.new, key: None}), ("changed", {**commit.new, key: other}):
            them = {k: v for k, v in them.items() if v}
            s.claim(f"{name}_{what}_{n}", f"is_same (some (root {s.records(them)})) (some {s.value(commit.root)}) ≡ false")


def by_hand(file):
    """Cases that the vectors don't have or don't name."""
    s, value, other = file, cid_of(record(1)), cid_of(record(2))
    at = lambda n, i=0: [key for key in (f"a.b.c/{j}".encode() for j in range(5000)) if layer(key) == n][i]

    # A commit that removes the last key and then adds one of a lower layer: the root is that of the same map in a new repository.
    high, low = at(3), at(0)
    s.claim("emptied", f"Edits.change_all [ ({text(high)}, none), ({text(low)}, some {s.value(value)}) ] (tree {s.records({high: value})})"
                       f" ≡ some (tree {s.records({low: value})})")
    s.claim("emptied_root", f"root {s.records({low: value})} ≡ {cid(tree({low: value}).cid)}")

    # The empty tree has a node, of which each implementation gives the CID.
    s.claim("nothing", f"root [] ≡ {cid(cid_from('bafyreie5737gdxlw5i64vzichcalba3z2v5n6icifvx5xytvske7mr3hpm'))}")
    s.claim("nothing_left", f"Edits.change {text(high)} none (tree {s.records({high: value})}) ≡ some (tree [])")

    # Removing a key joins what is left and right of it. With only the way to it, that needs a block which isn't there.
    left, middle, right = min(at(0, i) for i in range(9)), None, max(at(0, i) for i in range(9))
    middle = next(at(1, i) for i in range(99) if left < at(1, i) < right)
    outer = next(at(2, i) for i in range(99) if at(2, i) > right)
    three = {left: value, middle: value, right: value, outer: value}
    created = s.ops([(middle, None, value)])
    before = {key: it for key, it in three.items() if key != middle}
    s.define("three", "Tree", f"tree {s.records(three)}")
    s.claim("way_is_too_little", f"undo {created} (way {text(middle)} three) ≡ none")
    s.claim("cover_is_enough", f"Option.map root_of (undo {created} (cover [ {text(middle)} ] three)) ≡ some (root {s.records(before)})")

    # Why a relay has to read what is next to a key that was written, and not only what undoing needs. The old map has `low_key` and
    # `high_key`. The new tree has `wrong` before `low_key`'s node, whose key comes before it. Nothing but `wrong` was created, and undoing
    # that gives the old root, so `Accepts` lets it pass. But this new root is no map's. `AcceptsStrictly` refuses it.
    wrong, *_, high_key = sorted(at(1, i) for i in range(50))
    low_key = next(at(0, i) for i in range(50) if wrong < at(0, i) < high_key)
    s.define("bad", "Tree", f"node (upto (stored {s.value(tree({low_key: value}).cid)}) {text(wrong)} {s.value(other)}"
                            f" (upto empty {text(high_key)} {s.value(value)} (last empty)))")
    s.claim("bad_is_accepted", f"Option.map root_of (undo {s.ops([(wrong, None, other)])} bad) ≡ some (root {s.records({low_key: value, high_key: value})})")
    s.claim("bad_isnt_open", f"touches none (some {text(wrong)}) [ {text(wrong)} ] ≡ true")
    right_one = s.records({wrong: other, low_key: value, high_key: value})
    s.claim("bad_is_no_tree", f"is_same (some (root_of bad)) (some (root {right_one})) ≡ false")

    # The reference's lists of keys that it takes, and of those that it refuses (packages/repo/tests/mst.test.ts).
    good = "coll/3jui7kd54zh2y|coll/self|coll/example.com|com.example/rkey|coll/~1.2-3_|coll/dHJ1ZQ|coll/pre:fix|coll/_"
    bad = ("|asdf|nested/collection/asdf|coll/|/rkey|coll/jalapeñoA|coll/coöperative|coll/abc💩|coll/key$|coll/key%|coll/key(|coll/key)|coll/key+"
           "|coll/key=|coll/@handle|coll/any space|coll/#extra|coll/any+space|coll/number[3]|coll/number(3)|coll/dHJ1ZQ==|/|//|a//b|a/b/")
    for verdict, them in ("true", good), ("false", bad):
        for n, key in enumerate(them.split("|")):
            s.claim(f"key_{verdict}_{n}", f"is_key {numbers(key.encode())} ≡ {verdict}")
    s.claim("key_longest", f"is_key {numbers(b'coll/' + b'a' * 1019)} ≡ true")
    s.claim("key_too_long", f"is_key {numbers(b'coll/' + b'a' * 1020)} ≡ false")

    # Layers that the reference and atmos have in their tests, and the 156 keys of example_keys.txt, which are named after theirs.
    known = [("", 0), ("asdf", 0), ("blue", 1), ("2653ae71", 0), ("88bfafc7", 2), ("2a92d355", 4), ("884976f5", 6),
             ("app.bsky.feed.post/454397e440ec", 4), ("app.bsky.feed.post/9adeb165882c", 8)]
    known += [(key, int(key[1])) for key in (ROOT / "vectors/tree/example_keys.txt").read_text().split()]
    for n, (key, its) in enumerate(known):
        s.claim(f"layer_{n}", f"layer {numbers(key.encode())} ≡ {its}")


def commit_of(did, rev, root):
    return f"(record {{ did = {numbers(did.encode())}; rev = {numbers(rev.encode())}; root = {cid(root)} }})"


def commit_blocks(file):
    """The CIDs of commit blocks that the reference signed (vectors/tree-specs/commits.txt)."""
    did = "did:plc:ewvi7nxzyoun6zhxrhs64oiz"
    for n, line in enumerate((ROOT / "vectors/tree-specs/commits.txt").read_text().splitlines()):
        rev, root, signature, its_cid = line.split()
        file.claim(f"commit_{n}", f"commit_cid {commit_of(did, rev, cid_from(root))} {numbers(bytes.fromhex(signature))} ≡ {cid(cid_from(its_cid))}")


def events(file, chosen):
    """Frames that atmos wrote (vectors/tree-specs/events.txt)."""
    frames = [line.split() for line in (ROOT / "vectors/tree-specs/events.txt").read_text().splitlines()]
    frames = {(name, kind): bytes.fromhex(frame) for name, kind, frame in frames}
    for i, (before, commit) in enumerate(chosen):
        s, it = file, f"{commit_of(commit.did, commit.rev, commit.root)} {numbers(commit.signature)}"
        old = f"(some {commit_of(before.did, before.rev, before.root)})" if before else "none"
        sent = items(f"({cid(its)}, {numbers(block)})" for its, block in commit.slice)
        s.claim(f"{commit.name}_event", f"commit_event {SEQ + i} {numbers(TIME.encode())} {old} {it} {s.ops(commit.ops)} {sent} ≡ {numbers(frames.pop((commit.name, 'commit')))}")
        if i % 8 == 0:
            s.claim(f"{commit.name}_sync", f"sync_event {SEQ + i} {numbers(TIME.encode())} {it} ≡ {numbers(frames.pop((commit.name, 'sync')))}")
    assert not frames


def from_the_firehose(file):
    """Events of the network from February 2025, which indigo has in its tests: the commits, and what their blocks have of the trees."""
    for n, path in enumerate(sorted((ROOT / "vectors/tree-specs/firehose").glob("*.json"))):
        event = json.loads(path.read_text())
        root, them = car_blocks(base64.b64decode(event["blocks"]["$bytes"] + "=="))
        blocks = dict(them)
        commit = decode(blocks[root])[0]
        s, name, sent = file, f"real{n}", []

        def part(at):
            """The tree, as far as its blocks are there."""
            if at is None:
                return "empty"
            if at[1] not in blocks:
                return f"(stored {s.value(at[1])})"
            sent.append(at[1])
            it, before = decode(blocks[at[1]])[0], b""
            children = [part(it["l"])]
            row = []
            for entry in it["e"]:
                before = before[: entry["p"]] + entry["k"]
                row.append(f"{text(before)} {s.value(entry['v'][1])}")
                children.append(part(entry["t"]))
            inner = f"(last {children.pop()})"
            for its in reversed(row):
                inner = f"(upto {children.pop()} {its} {inner})"
            return f"(node {inner})"

        s.define(f"{name}_part", "Tree", part(commit["data"]))
        if commit["prev"] is None:  # two of them name the commit before, as version 3 allows and we don't
            s.claim(f"{name}_commit", f"commit_cid {commit_of(commit['did'], commit['rev'], commit['data'][1])} {numbers(commit['sig'])} ≡ {cid(root)}")
        s.claim(f"{name}_root", f"root_of {name}_part ≡ {cid(commit['data'][1])}")
        s.claim(f"{name}_blocks", f"blocks {name}_part ≡ {items(f'({cid(its)}, {numbers(blocks[its])})' for its in sent)}")
        assert len(sent) + len(event["ops"]) + 1 == len(blocks)
        for m, op in enumerate(event["ops"]):
            value = cid_from(op["cid"]["$link"])
            s.claim(f"{name}_has_{m}", f"Edits.get {text(op['path'].encode())} {name}_part ≡ some (some {s.value(value)})")
