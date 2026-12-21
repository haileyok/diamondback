#!/usr/bin/env python3
"""Lists what is left to prove before the program that verdict.py makes is known to be memory safe.

    tools/rattle/safety.py [--out FOLDER] [--minutes N] [--final] CRATE...|all

It works on a copy (checked.py, `to_prove`). There a crate that proved.txt names is as it is, with its contracts and proofs. In every other one each module checks its
indices and its arithmetic at run time, and all that we say of our code is taken out: `ensures`, `requires`, invariants, models, `#[total]`, specs/, and proofs/ but
for proofs/Safety.antt, which needs no contract of ours. What Rattle's prover then still asks for is that nothing undefined happens. A program without such goals may
stop with a panic, never end, or give a wrong answer, but it doesn't touch memory that isn't its own.

Our own `requires` can go, since a body checks its indices itself. Where one was there for the sake of a call further down, that call's goal is in the list.

    unsafe                      what an `unsafe` block promises
    requires of Rattle's        what a function of the standard library, or of another crate of Rattle's own, asks of its caller. Nothing checks it at run time
    the prover's limits         code that it can't make a proof for yet, whether it is right or not
    other                       all else

It also names each `unsafe` block with a promise that the prover never asks for, since that isn't in the verdict. `from_raw_fd` is one: std says in words only that
the descriptor has to be ours.

It is prove.py's trial. **--final** also runs the steps that count, for each crate that has nothing left. The last line
is for scripts. `safe` needs --final, and without it the word is `trial`, both with status 0. It is 1 for `open`, and 2 for `broken`, where it can't tell of some crate:

    verdict: WORD crates=N functions=N left=N unsafe=N requires=N limits=N other=N broken=N

`functions` counts what `derive` wrote as well, and `left` those that have goals.
"""

import argparse
import collections
import contextlib
import io
import pathlib
import re
import sys

import checked
import compile
import prove
from strip import TOKEN, closed, solid  # checked.py knows where it is

KINDS = ("unsafe", "requires of Rattle's", "the prover's limits", "other")


class Goal:
    def __init__(self, crate, function, text):
        self.crate, self.function, self.text = crate, function, text
        self.name, self.callee, self.owner, self.kind = "", "", "", "other"
        line = 0
        if found := re.match(r"(\S+?)(?:, | at )line (\d+) : (.*)", text):
            self.name, line, self.text = found[1], int(found[2]), found[3]
        self.place = f"crates/{crate.path.name}/src/{function.file}:{line or function.item.line}" if function.item else f"crates/{crate.path.name}: {function.name}"
        if not self.name:
            self.kind = "the prover's limits"
        elif "-requires" in self.name:
            self.callee = self.name.partition("-")[0]
            is_unsafe = function.item and any(line in it for it in unsafe_lines((crate.path / "src" / function.file).read_text()))
            self.kind = "unsafe" if is_unsafe or self.callee == "read" else "requires of Rattle's"


def unsafe_lines(text):
    """The lines of each `unsafe` block, and of the body of each `unsafe fn`."""
    ts, found = [it[0] for it in TOKEN.finditer(text)], []
    for i, token in enumerate(ts):
        if token == "unsafe" and ts[solid(ts, i + 1)] in ("{", "fn", "extern"):
            opened = ts.index("{", i)
            first = 1 + "".join(ts[:opened]).count("\n")
            found.append(range(first, first + "".join(ts[opened : closed(ts, opened)]).count("\n") + 1))
    return found


def source_of(crate, memory={}):  # noqa: B006
    if crate.path not in memory:
        memory[crate.path] = "\n".join(it.read_text() for it in sorted((crate.path / "src").rglob("*.r[ts]")))
    return memory[crate.path]


def owner_of(callee, crates):
    """The crate of Rattle's that has a function of this name with a `requires`. A crate that ours names itself comes before the standard library."""
    for crate in sorted(crates, key=lambda it: "library" in it.path.parts):
        if re.search(rf"\bfn {callee}\b(?:(?!\bfn\b)[^{{])*?\brequires\b", source_of(crate)):
            return crate.name
    return "?"


def is_on_trust(callee, crates):
    """Whether Rattle's functions of this name are all `unsafe`, and one has no `requires`, so that what it needs is said in words only."""
    found = [it for crate in crates for it in re.findall(rf"(\bunsafe )?\bfn {callee}\b([^{{;]*)", source_of(crate))]
    return bool(found) and all(unsafe for unsafe, _ in found) and any("requires" not in rest for _, rest in found)


def unasked(name, rattles):
    """The `unsafe` blocks with a promise that no goal is about: those that call nothing with a `requires`, or something that is on trust."""
    found = []
    for file in sorted((compile.OURS / "crates" / name / "src").rglob("*.rt")):
        lines = file.read_text().split("\n")
        for block in unsafe_lines("\n".join(lines)):
            text = "\n".join(lines[block.start - 1 : block.stop - 1])
            called = re.findall(r"\b(\w+)\s*\(", text[text.index("unsafe") :] if "unsafe" in text else text)
            if all(owner_of(it, rattles) == "?" for it in called) or any(is_on_trust(it, rattles) for it in called):
                found.append(f"{file.relative_to(compile.OURS)}:{block.start}  {lines[block.start - 1].strip()}")
    return found


def goals_of(prover, label, options):
    """How many functions the crate has, the goals that are left, and what kept the prover from judging the rest."""
    prover.prepare(label)
    crate = prover.crates[label]
    everything = prover.functions(crate, label)
    _, log = prove.prove_all(prover, label, everything, options)
    # Its first run was over the whole crate. The later ones name functions, and then the compiler doesn't say what is wrong with a constant or a static.
    names = {it.name for it in everything}
    others = [it for it in prove.errors_in(log.read_text())[0] if not (it.name and prove.base(it.name) in names)]
    goals = []
    for function in everything:
        if function.status == "refused":
            goals += [Goal(crate, function, text) for error in function.left for text in error.left or [error.message]]
    rattles = [it for it in prover.crates.values() if it.is_library]
    for goal in goals:
        goal.owner = owner_of(goal.callee, rattles) if goal.callee else ""
    # A long function is refused as "out of time" and one that nothing was said of as "not shown". Neither may pass for safe.
    unknown = [f"{it.name} is {it.status}" for it in everything if it.status not in ("proved", "refused")] + [f"{it.path or crate.name}:{it.line}: {it.message}" for it in others]
    return everything, goals, unknown, log


def main():
    words = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    words.add_argument("crates", nargs="+")
    words.add_argument("--out", default=str(prove.SCRATCH / "safety"))
    words.add_argument("--compiler")
    words.add_argument("--minutes", type=float, default=20)
    words.add_argument("--each-minutes", type=float, default=5)
    words.add_argument("--jobs", type=int, default=3)
    words.add_argument("--final", action="store_true")
    options = words.parse_args()
    out = pathlib.Path(options.out).resolve()
    names = options.crates if options.crates != ["all"] else [pathlib.PurePath(it).name for it in compile.in_order([f"//crates/{it.parent.name}" for it in sorted((compile.OURS / "crates").glob("*/BUILD.bazel"))])[1] if it.startswith("//crates/")]
    whole = checked.to_prove(compile.OURS, out / "source")
    compile.OURS = prove.OURS = out / "source"
    options.out, final, options.final = str(out / "proved"), options.final, False
    count, left, broken = 0, 0, []
    kinds, by_kind, silent = collections.Counter(), collections.defaultdict(list), []
    for name in names:
        label, said = f"//crates/{name}", io.StringIO()
        try:
            with contextlib.redirect_stdout(said):
                prover = prove.Prover(options)
                everything, goals, unknown, log = goals_of(prover, label, options)
                is_final = final and not goals and not unknown and prove.finish(prover, label)
        except prove.Broken as problem:
            everything, goals, unknown, log, is_final = [], [], [str(problem)], "", False
        functions = {id(it.function) for it in goals}
        count, left = count + len(everything), left + len(functions)
        silent += unasked(name, [it for it in prover.crates.values() if it.is_library] if everything else [])
        for goal in goals:
            kinds[goal.kind] += 1
            by_kind[goal.kind].append(goal)
        if "one by one" in said.getvalue():
            unknown.append("its functions were tried one by one, which doesn't show what is wrong outside of them")
        if final and not goals and not unknown and not is_final:
            unknown.append("it passed the trial, and not the steps that count")
        if unknown:
            broken.append(name)
        word = "BROKEN" if unknown else f"{len(goals)} goals in {len(functions)}" if goals else "nothing left" + (", and proved" if is_final else "")
        print(f"{name}: {len(everything)} functions, {word}{', with its contracts' if name in whole else ''}", flush=True)
        for it in [*unknown[:5], *(f"{goal.place}  {goal.name}" for goal in goals)]:
            print(f"    {prove.shorten(it, 12)}", flush=True)
        if unknown and log:
            print(f"    {len(unknown)} of these, see {log}")
    for kind in KINDS:
        if by_kind[kind]:
            print(f"\n{kind} ({kinds[kind]}):")
        for goal in by_kind[kind]:
            print(f"    {goal.place}  {f'{goal.callee} of {goal.owner}: ' if goal.callee else ''}{goal.text[:200]}")
    if silent:
        print(f"\n`unsafe` with a promise that the prover never asks for, to be read by a person ({len(silent)}):\n    " + "\n    ".join(silent))
    word = "broken" if broken else "open" if kinds else "safe" if final else "trial"
    numbers = {"crates": len(names), "functions": count, "left": left, "unsafe": kinds[KINDS[0]], "requires": kinds[KINDS[1]], "limits": kinds[KINDS[2]], "other": kinds[KINDS[3]], "broken": len(broken)}
    print(f"\nverdict: {word} " + " ".join(f"{name}={number}" for name, number in numbers.items()))
    return {"safe": 0, "trial": 0, "open": 1, "broken": 2}[word]


if __name__ == "__main__":
    sys.exit(main())
