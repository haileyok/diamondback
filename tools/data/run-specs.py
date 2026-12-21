#!/usr/bin/env python3
"""Runs the grammars in crates/syntax/specs on texts whose answer is known, inside antt.

usage: ANTT_CACHE_DIR=.. tools/data/run-specs.py [TEXTS_PER_FORMAT]

The texts are all of the interop files' and some of vectors/data/syntax.tsv. A spec that is a function to Bool computes, so this
tests the statement itself, not the code. Run tools/check-specs.py syntax first: this uses the project that it lays out.
"""
import json, os, pathlib, re, subprocess, sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import paths  # noqa: E402

root = pathlib.Path(__file__).resolve().parent.parent.parent
sample = int(sys.argv[1]) if len(sys.argv) > 1 else 300
cache = pathlib.Path(os.environ["ANTT_CACHE_DIR"])
rattle = paths.RATTLE_REPO / "rattle"
specs = {
    "at-identifier": "Identifier.is_identifier", "at-uri": "AtUri.is_at_uri", "cid": "CidText.is_cid_text", "datetime": "Datetime.is_datetime",
    "did": "Did.is_did", "handle": "Handle.is_handle", "language": "Language.is_language", "nsid": "Nsid.is_nsid",
    "record-key": "RecordKey.is_record_key", "space-ref": "AtUri.is_space_ref", "tid": "Tid.is_tid", "uri": "Uri.is_uri",
}
files = {"atidentifier": "at-identifier", "aturi": "at-uri", "recordkey": "record-key"}

cases = {name: [] for name in specs}
for path in sorted((root / "vectors/data/interop").iterdir()):
    kind = files.get(path.name.split("_")[0], path.name.split("_")[0])
    for line in path.read_text().split("\n"):
        if line and not line.startswith("#"):
            cases[kind].append((path.stem.endswith("_valid"), line.encode()))
print("interop texts:", sum(map(len, cases.values())))
taken = {name: {"0": 0, "1": 0} for name in specs}
for line in (root / "vectors/data/syntax.tsv").read_text().splitlines():
    name, verdict, text = line.split("\t")
    text = bytes.fromhex(text)
    # Half of them valid ones, as far as there are, and none of the very long.
    if name in specs and taken[name][verdict] < sample / 2 and len(text) < 700:
        taken[name][verdict] += 1
        cases[name].append((verdict == "1", text))

folder = cache.parent / "specs-projects/run"
(folder / "src").mkdir(parents=True, exist_ok=True)
project = json.loads((folder.parent / "syntax/antt-project.json").read_text())
project["name"] = "Run"
project["mounts"]["Rattle.syntax.specs"] = str(folder.parent / "syntax")
(folder / "antt-project.json").write_text(json.dumps(project))
lines = ["from std.Bool use Bool", "from std.List use List, [], map, ◌∷◌", "from Prim.Native.Nat use ℕ"]
lines += [f"use Rattle.syntax.specs.{module}" for module in sorted({spec.split(".")[0] for spec in specs.values()})]
for name, spec in specs.items():
    texts = ", ".join("[" + (" " + ", ".join(map(str, text)) + " " if text else "") + "]" for _, text in cases[name])
    lines += ["", f"abbrev pub {name.replace('-', '_')} : List Bool", f"{name.replace('-', '_')} = map {spec} [ {texts} ]"]
(folder / "src/Lib.antt").write_text("\n".join(lines) + "\n")

failed = 0
for name in specs:
    run = subprocess.run([*paths.GENTLY, str(rattle / "build/cargo/release/antt"), "nf", "--whole",
                          "src/Lib.antt", name.replace("-", "_")], cwd=folder, capture_output=True, text=True)
    answers = [word == "true" for word in re.findall(r"\b(true|false)\b", run.stdout)]
    if run.returncode or len(answers) != len(cases[name]):
        sys.exit(f"{name}: exit {run.returncode}, {len(answers)} answers for {len(cases[name])} texts\n{run.stdout[-2000:]}\n{run.stderr[-2000:]}")
    wrong = [text for answer, (expected, text) in zip(answers, cases[name]) if answer != expected]
    failed += len(wrong)
    print(f"{name}: {len(answers)} texts, {sum(answers)} valid, {len(wrong)} wrong", *wrong[:5])
sys.exit(failed > 0)
