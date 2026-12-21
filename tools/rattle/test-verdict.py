#!/usr/bin/env python3
"""Plants faults in a copy of the program, and says whether verdict.py refuses each at its place.

    tools/rattle/test-verdict.py PASSED [--out FOLDER] [NAME...]

PASSED is the --out of a verdict.py run on this checkout that said `proved`. Each fault starts from a copy of what that run made, without --fresh. So a run that
took something old for new would pass, and each fault here is one for that, too. The faults are in code that visitors reach.

Two of them are accepted, and docs/MEMORY-SAFETY.md says so: Rattle's std asks nothing of who gives it a descriptor, but in words. The last run has no fault, and has to
make the same program as PASSED did. Without that, the refusals would mean nothing.

A refused fault takes a minute, an accepted one six. The status is 0 if all went as it should.
"""

import argparse
import hashlib
import pathlib
import re
import shutil
import subprocess
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import paths  # noqa: E402

OURS = paths.ROOT

# The crate, its file, what is there once, what comes instead, and what the refusal has to name, or None if there is none.
FAULTS = {
    "an index past the end, in a crate without checks": (
        "encoding", "src/digits.rt", "    let mut waiting = 0u32;\n    let mut held = 0;\n    'bytes: for", "    let _past = bytes[bytes.len()];\n    let mut waiting = 0u32;\n    let mut held = 0;\n    'bytes: for", r"`digits-write` has goals.*?goal in_bounds-bytes\b",
    ),
    "a call that doesn't keep a `requires`": (
        "encoding", "src/digits.rt", "    to_text(bytes, 4, &HEX.symbols)", "    to_text(bytes, 6, &HEX.symbols)", r"`digits-hex_encode` has goals.*?goal to_text-requires-clause-symbols\b",
    ),
    "a `requires` that asks for one symbol too few": (
        "encoding", "src/digits.rt", "    requires symbols { length symbols.now ≡ 2 ^ width }\n    ensures { out.new", "    requires symbols { 2 ^ width ≤ length symbols.now + 1 }\n    ensures { out.new", r"`digits-write` has goals.*?goal in_bounds-symbols\b",
    ),
    "an `unsafe` that reads one byte too far": (
        "say", "src/lib.rt", "    let Ok(_turn) = ROOM.lock() else { return };", "    let _past = unsafe { *line.get_unchecked(line.len()) };\n    let Ok(_turn) = ROOM.lock() else { return };", r"`write` has goals.*?goal get_unchecked-_past-requires\b",
    ),
    # No rule covers a raw pointer, whether it leads too far or not. So this one says that such a line can't come in without a proof of its own.
    "the same with a pointer, which no rule covers": (
        "say", "src/lib.rt", "    let Ok(_turn) = ROOM.lock() else { return };", "    let _past = unsafe { *line.as_ptr().add(line.len()) };\n    let Ok(_turn) = ROOM.lock() else { return };", r"no rule proves this statement: this makes or follows a raw pointer",
    ),
    "a proof that isn't there": ("say", "proofs/Safety.antt", None, None, r"`write` has goals.*?goal \S*poll\S*-requires-clause-buffer_1_form\b"),
    "a check that isn't there, before a call of zlib's crates": (
        "gzip", "src/search.rt", "        assert!(at <= data.len() && 8 <= data.len() - at);\n", "", r"`search-impl-Table-a-note` has goals.*?goal \S*requires\S*",
    ),
    "a wrong descriptor for `from_raw_fd`": ("store", "src/linux.rt", "File::from_raw_fd(answer as i32)", "File::from_raw_fd(answer as i32 / 2)", None),
    "a wrong descriptor for `dup2`": ("say", "src/lib.rt", "linux::dup2(own.as_raw_fd() as u32, file)", "linux::dup2(own.as_raw_fd() as u32, 7)", None),
}
# This isn't a fault, but the program has to change with it: no .rt file does.
TEXT = ("lexicon", "src/documents/1.json", "contentVisibilityDeclaration", "contentVisibi1ityDeclaration")


def planted(tree, crate, file, old, new):
    path = tree / "crates" / crate / file
    if old is None:
        path.unlink()
        return
    text = path.read_text()
    if text.count(old) != 1 and crate != TEXT[0]:
        sys.exit(f"{path}: this is there {text.count(old)} times: {old}")
    path.write_text(text.replace(old, new, 1))


def main():
    words = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    words.add_argument("passed", type=pathlib.Path)
    words.add_argument("names", nargs="*", help="only the faults with one of these in their name")
    words.add_argument("--out", type=pathlib.Path, default=paths.WORK / OURS.name / "test-verdict")
    options = words.parse_args()
    out, passed = options.out.resolve(), options.passed.resolve()
    first = hashlib.sha256((passed / "diamondback").read_bytes()).hexdigest()
    wrong = 0

    def run(name, *change):
        """What verdict.py says of the copy with this change, after what PASSED has made."""
        for it in ("tree", "made"):
            shutil.rmtree(out / it, ignore_errors=True)
        for it in ("tools", "crates"):
            source, target = OURS / it, out / "tree" / it
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copytree(source, target, ignore=shutil.ignore_patterns("__pycache__", "target"))
        shutil.copytree(passed, out / "made", copy_function=shutil.copy2)
        if change:
            planted(out / "tree", *change)
        command = [OURS / "tools/limited", "-m", "60", "-t", "7000", out / "tree/tools/rattle/verdict.py", "--out", out / "made"]
        text = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True).stdout
        (out / f"{re.sub(r'[^a-z0-9_]+', '-', name.lower()).strip('-')}.txt").write_text(text)
        return text, re.search(r"^verdict: proved program=(\S+) sha256=(\S+)", text, re.M)

    def told(is_right, name, what):
        nonlocal wrong
        wrong += not is_right
        print(f"{'ok   ' if is_right else 'WRONG'} {name}: {what}", flush=True)

    for name, (crate, file, old, new, where) in FAULTS.items():
        if options.names and not any(it in name for it in options.names):
            continue
        text, proved = run(name, crate, file, old, new)
        if where is None:
            told(bool(proved), name, "accepted, as nothing asks for it" if proved else f"refused, and docs/MEMORY-SAFETY.md says that it isn't:\n{text[-1500:]}")
            continue
        step = re.search(rf"^{crate}: the theorem step failed", text, re.M)
        place = re.search(where, text[step.end() :] if step else "", re.S)
        is_none = text.rstrip().endswith("verdict: none") and not (out / "made/diamondback").exists()
        # Its own words, so that everybody sees whether a goal about the code refused it, or only a name that is gone.
        said = re.findall(r"^(?:error: .*| +--> .*| +goal .*)", text[step.end() :], re.M) if step else []
        why = "\n".join(f"        {line.strip()[:300]}" for line in said[:9])
        told(bool(step and place and is_none and not proved), name, f"refused in {crate}:\n{why}" if step and place and is_none else f"it said this instead:\n{text[-3000:]}")
    if not options.names:
        text, proved = run("another text", *TEXT)
        program = (out / "made/diamondback").read_bytes() if proved else b""
        told(TEXT[3].encode() in program and proved[2] != first, "another text in a file that a source includes", "the program has it" if proved else f"no verdict:\n{text[-1500:]}")
        text, proved = run("no fault")
        told(bool(proved) and proved[2] == first, "no fault", f"proved, and the same program as before, {first}" if proved and proved[2] == first else f"another program than {first}:\n{text[-1500:]}")
    print(f"{wrong} wrong")
    return bool(wrong)


sys.exit(main())
