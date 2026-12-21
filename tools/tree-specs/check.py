#!/usr/bin/env python3
"""Computes the specs of mst and repo on vectors that others made, with antt, and on wrong specs that have to fail.

    tools/tree-specs/check.py                 all claims
    tools/tree-specs/check.py --mutants       each wrong spec of MUTANTS, against a part of the claims
    tools/tree-specs/check.py --only 3,by_hand

ANTT_CACHE_DIR has to be set, as for tools/check-specs.py, which this runs first.
"""

import argparse
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import paths  # noqa: E402
from events import chosen
from examples import File, OPEN, by_hand, commit_blocks, commit_claims, emptied, events, fixture_claims, from_the_firehose, refusals
from oracle import ROOT, fixtures, sequences

CACHE = pathlib.Path(os.environ["ANTT_CACHE_DIR"])
WORK = CACHE.parent / "specs-projects"
ANTT = paths.RATTLE_REPO / "rattle/build/cargo/release/antt"

# (file, what the spec says, what a wrong one says)
MUTANTS = [
    ("mst/specs/Keys.antt", "cond (leb 64 byte) 0", "cond (leb 32 byte) 0"),
    ("mst/specs/Keys.antt", "(4 + leading_pairs rest)", "(3 + leading_pairs rest)"),
    ("mst/specs/Keys.antt", "cond (eqb a b) (1 + shared left right) 0", "0"),
    ("mst/specs/Blocks.antt", "entry before key value after.left", "entry [] key value after.left"),
    ("mst/specs/Tree.antt", "tree_in (suc (highest", "tree_in (suc (suc (highest"),
    ("mst/specs/Tree.antt", "(row at under (between ++ [ it ]) rest)", "(row at under (it ∷ between) rest)"),
    ("mst/specs/Tree.antt", "tree [] = node (last empty)", "tree [] = empty"),
    ("mst/specs/Edits.antt", "lift (at - layer key) (alone key value)", "alone key value"),
    ("mst/specs/Edits.antt", "lift (layer key - 1 - top it)", "lift (layer key - top it)"),
    ("mst/specs/Edits.antt", "tidy (last empty) = empty", "tidy (last empty) = node (last empty)"),
    ("mst/specs/Edits.antt", "then_do (take_out key it) trim", "take_out key it"),
    ("mst/specs/Edits.antt", "trim (node (last it)) = trim it", "trim (node (last it)) = some (node (last it))"),
    ("mst/specs/Edits.antt", "| Equal ↦ merge_rows (last it) rest", "| Equal ↦ some rest"),
    ("mst/specs/Covering.antt", "is_no_later Equal = true", "is_no_later Equal = false"),
    ("mst/specs/Covering.antt", "Less ↦ upto (way key it) next value (shut_row rest)", "Less ↦ upto (shut it) next value (shut_row rest)"),
    ("mst/specs/Covering.antt", "cond (is_same found op.cid)", "cond true"),
    ("repo/specs/Commit.antt", "(Int (pos 3))", "(Int (pos 2))"),
    ("repo/specs/Writes.antt", "key_of write ∷ without (key_of write) (keys_of rest)", "key_of write ∷ keys_of rest"),
    ("repo/specs/Writes.antt", "cond (is_same (find key old) (find key new)) []", "cond (is_same (find key old) (find key new)) [ record { key = key; prev = find key old; cid = find key new } ]"),
    ("repo/specs/Event.antt", "op_values [] = no_values", "op_values [] = value_then Null no_values"),
]


def project(files, folder, specs):
    shutil.rmtree(folder, ignore_errors=True)
    (folder / "src").mkdir(parents=True)
    of_repo = json.loads((WORK / "repo/antt-project.json").read_text())
    mounts = of_repo["mounts"] | {f"Rattle.{crate}.specs": str(path) for crate, path in specs.items()}
    (folder / "antt-project.json").write_text(json.dumps(of_repo | {"name": folder.name.capitalize(), "mounts": mounts}))
    for name, file in files.items():
        (folder / f"src/{name.capitalize()}.antt").write_text(str(file))
    (folder / "src/Lib.antt").write_text("".join(f"pub mod {name.capitalize()}\n" for name in files))
    return folder


def check(folder):
    """antt's exit status, the names of the claims that it refused, and what it printed."""
    done = subprocess.run([*paths.GENTLY, str(ANTT), "check", "-j", "4", "src"], cwd=folder, capture_output=True, text=True)
    out = done.stdout + done.stderr
    return done.returncode, set(re.findall(r"\bin `(\w+)`", out)), out


def claims(only, small):
    files = {}

    def add(name, fill):
        if not only or name in only:
            fill(files.setdefault(name, File()))

    add("by_hand", by_hand)
    add("fixtures", lambda file: [fixture_claims(file, i, it) for i, it in enumerate(fixtures())])
    add("emptied", emptied)
    add("firehose", from_the_firehose)
    if not small:
        add("commits", commit_blocks)
    add("events", lambda file: events(file, chosen()))
    for i, commits in enumerate(sequences()):
        if small and i not in (3, 10, 22):
            continue
        add(f"s{i}", lambda file: [commit_claims(file, commit) for commit in commits])
        if f"s{i}" in files:
            for commit in commits:
                if len(commit.ops) <= 5:
                    refusals(files[f"s{i}"], commit)
    return files


def main():
    options = argparse.ArgumentParser()
    options.add_argument("--mutants", action="store_true")
    options.add_argument("--only", default="")
    options = options.parse_args()
    done = subprocess.run([ROOT / "tools/check-specs.py", "repo"], capture_output=True, text=True)
    if done.returncode:
        sys.exit(done.stdout + done.stderr)
    files = claims(set(filter(None, options.only.split(","))), options.mutants)
    here = {crate: WORK / crate for crate in ("mst", "repo")}
    status, refused, out = check(project(files, WORK / "examples", here))
    count = sum(file.count for file in files.values())
    print(f"{count} claims, {len(refused)} refused, exit status {status}")
    if status:
        sys.exit(out[:4000])

    if not options.mutants:
        return
    survived = 0
    for n, (path, right, wrong) in enumerate(MUTANTS):
        specs = {}
        for crate in here:
            specs[crate] = WORK / f"mutant/{crate}"
            shutil.rmtree(specs[crate], ignore_errors=True)
            shutil.copytree(ROOT / f"crates/{crate}/specs", specs[crate] / "src")
        for crate in here:
            its = json.loads((WORK / crate / "antt-project.json").read_text())
            its["mounts"] |= {f"Rattle.{one}.specs": str(at) for one, at in specs.items() if one == "mst" or crate == "repo"}
            its["name"] += "Mutant"
            (specs[crate] / "antt-project.json").write_text(json.dumps(its))
        target = specs[path.split("/")[0]] / "src" / path.split("/")[2]
        text = target.read_text()
        assert right in text, (path, right)
        if "tree_in (suc (suc" in wrong:
            text = text.replace("tree (it ∷ rest) = tree_in (suc (highest (it ∷ rest))) (it ∷ rest)", "tree (it ∷ rest) = tree_in (suc (suc (highest (it ∷ rest)))) (it ∷ rest)")
        else:
            text = text.replace(right, wrong)
        target.write_text(text)
        # The mutant itself has to be a spec: its own lemmas are not what refuses it here.
        for one in specs.values():
            shutil.rmtree(one / "src/Lemmas", ignore_errors=True)
            lib = one / "src/Lib.antt"
            lib.write_text("\n".join(line for line in lib.read_text().splitlines() if line != "pub mod Lemmas") + "\n")
        status, refused, out = check(project(files, WORK / "mutant-examples", specs))
        broken = "DependsOnUnadmitted" in out or "Parse" in out or "Scope" in out or status not in (0, 1)
        verdict = "ISN'T A SPEC" if broken else "refused" if refused else "SURVIVED"
        survived += verdict != "refused"
        print(f"{n:2} {verdict}, {len(refused)} claims broken: {path.split('/')[2]}: {right}  =>  {wrong}", flush=True)
        if verdict != "refused":
            print("\n".join(line for line in out.splitlines() if not line.startswith(" "))[:800])
    sys.exit(1 if survived else 0)


if __name__ == "__main__":
    main()
