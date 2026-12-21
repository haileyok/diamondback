#!/usr/bin/env python3
"""plant.py CRATE TABLE [ROUND..] [--only] [--again] [--out FOLDER]: plants bugs in a copy of a crate that passes prove.py, and says what refuses each. Nothing in the checkout changes.

TABLE is a Python file with ROUNDS = [{FUNCTION: (FILE below src, OLD, NEW[, WHICH])}, ..]: at most one bug for each function in a round, by the name that prove.py gives
it. OLD has to be there once, or WHICH says which one is meant, from 0. A round takes about as long as prove.py for the whole crate, or with --only as long as it does for the
round's functions alone. That is for a crate whose other functions are known to pass: what a changed constant or type does to them isn't seen.

A line for each bug, with the goals that fail:

    refused    a goal fails by what it says. Only this is evidence
    name only  only an answer's name for a goal or a fact is gone. Goals and facts are named after conditions, so any change in an `if`'s or `while`'s text does that, a right
               one too. It says nothing about the contract: plant one that leaves the conditions as they are
    in proof   the compiler stopped inside of an answer, at a step whose type says something else now. That is what a wrong goal looks like if the answer is more than a tactic, but
               the goal's own text isn't in the log, so read there what the types were
    broken     the changed crate doesn't get as far as its goals
    PASSED     the contract says too little, or the bug isn't one

One error can keep the prover from the other functions of a module. Those that it hid are tried again without the rest, in a round whose number has a `+`.

A constant that the compiler computes takes its bug to all who use it, so give it a round of its own: its false invariant is given to every goal as a fact, and anything follows from
it, so a bug beside it may look as if it PASSED. A round with an error that isn't a function's says so. The last line names the functions of the table that no round refused by a goal,
and the exit status is 0 only if there are none and nothing passed.

--again proves nothing and reads the logs that are in FOLDER."""
import argparse, pathlib, re, shutil, subprocess, sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import paths  # noqa: E402

OURS = paths.ROOT
GONE = re.compile(r"has no (?:field )?`|goal that the function doesn't have")


def copied(tree, crate, bugs):
    shutil.rmtree(tree, ignore_errors=True)
    for it in ("tools", *(f"crates/{it.name}" for it in (OURS / "crates").iterdir() if it.is_dir())):
        shutil.copytree(OURS / it, tree / it, ignore=shutil.ignore_patterns("__pycache__", "target"))
    for name, (file, old, new, *which) in bugs.items():
        path = tree / "crates" / crate / "src" / file
        parts = path.read_text().split(old)
        at = which[0] if which else 0
        if len(parts) < at + 2 or not which and len(parts) != 2:
            sys.exit(f"{name}: {old!r} is in {file} {len(parts) - 1} times")
        path.write_text(old.join(parts[: at + 1]) + new + old.join(parts[at + 1 :]))


def places(folder):
    """For each file of proofs the lines where an answer begins, and whose it is."""
    return {str(it.relative_to(folder)): [(number, found[1]) for number, line in enumerate(it.read_text().split("\n"), 1) if (found := re.match(r"\s*(?:pub )?(?:abbrev )?(\S+) .*-goal\b", line))] for it in folder.rglob("*.antt")}


def in_answers(name, text, begins):
    """The answers of a function that has no verdict in which there is an error, and whether each of these errors is only about a name."""
    found, only_names = [], True
    for error, file, line in re.findall(r"^error: (.*)\n +--> \S*/proofs/(\S+?\.antt):(\d+)", text, re.M):
        answer = next((it for number, it in reversed(begins.get(file, [])) if number <= int(line)), "")
        if answer.startswith(f"{name}-"):
            found += [answer.removeprefix(f"{name}-")] if answer.removeprefix(f"{name}-") not in found else []
            only_names &= bool(GONE.search(error))
    return found, only_names


def judged(name, text, answers, begins):
    """A word for one bug, and why."""
    if re.search(rf"^(?:proved|by trait|no contract) \(\d+\):\n(?:  .*\n)*  (?:.* )?{re.escape(name)}(?: .*)?$", text, re.M):
        return "PASSED", ""
    block = re.search(rf"^(?:refused|out of time): {re.escape(name)}  .*\n((?:.+\n?)*)", text, re.M)
    if not block:
        found, only_names = in_answers(name, text, begins)
        return ("broken" if not found else "name only" if only_names else "in proof"), " ".join(found)
    misfits = {goal.removeprefix(f"{name}-"): why for goal, why in re.findall(r"^    its answer (\S+) (.*)", block[1], re.M)}
    # Asked for single functions, prove.py gives the compiler's own text, and that names a closure's goals without the closure.
    goals = []
    for error in re.split(r"^(?=error: )", block[1], flags=re.M):
        inside = re.match(rf"error: `{re.escape(name)}(-[^`]+)` has goals", error)
        found = re.findall(r"^    goal (\S+), line" if error.startswith("error: ") else r"^    (?!its answer|\.\. and)([a-zA-Z_]\S*), line", error, re.M)
        if more := re.search(r"^\.\. and \d+ more lines, with the goals (.*)", error, re.M):
            found += more[1].split(", ")
        goals += [f"{inside[1][1:]}-{it}" if inside else it for it in found]
    is_renamed = any("goal that the function doesn't have" in why for why in misfits.values())
    real = [it for it in goals if (not GONE.search(misfits[it]) if it in misfits else f"{name}-{it}" not in answers and not is_renamed)]
    if real:
        return "refused", " ".join(real)
    return ("name only" if misfits else "broken"), " ".join(goals)


def main():
    words = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    words.add_argument("crate")
    words.add_argument("table", type=pathlib.Path)
    words.add_argument("rounds", nargs="*", type=int)
    words.add_argument("--only", action="store_true", help="prove only the functions that have a bug")
    words.add_argument("--again", action="store_true", help="read the logs of an earlier run")
    words.add_argument("--out", type=pathlib.Path, help="where the copy and the logs go ($DIAMONDBACK_WORK/CHECKOUT/plant)")
    options = words.parse_args()
    out = (options.out or paths.WORK / OURS.name / "plant").resolve()
    out.mkdir(parents=True, exist_ok=True)
    table = {}
    exec(options.table.read_text(), table)
    proofs = OURS / "crates" / options.crate / "proofs"
    answers = set(re.findall(r"^ *pub (\S+) .*-goal\b", "\n".join(it.read_text() for it in proofs.rglob("*.antt")), re.M))
    begins = places(proofs)
    tried, refused, passed = set(), set(), 0
    # What an error elsewhere hid gets a round of its own, `0+`.
    rounds = [(str(number), bugs) for number, bugs in enumerate(table["ROUNDS"]) if not options.rounds or number in options.rounds]
    while rounds:
        number, bugs = rounds.pop(0)
        log = out / f"{options.table.stem}.{number}.txt"
        if options.again:
            text = log.read_text()
        else:
            copied(out / "tree", options.crate, bugs)
            command = [OURS / "tools/limited", "-m", "24", "-t", "2400", out / "tree/tools/rattle/prove.py", options.crate, *(bugs if options.only else []), "--out", out / "proved"]
            text = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True).stdout
            log.write_text(text)
        if "\nverdict: broken" in text or "\nverdict: " not in text:
            sys.exit(f"round {number}: prove.py came to no verdict, see {log}\n{text[-600:]}")
        words = {name: judged(name, text, answers, begins) for name in bugs}
        hidden = {name: bugs[name] for name, (word, _) in words.items() if word == "broken"}
        # Without the others they may come as far as their goals.
        is_next = 0 < len(hidden) < len(bugs) and (not options.again or (out / f"{options.table.stem}.{number}+.txt").exists())
        if is_next:
            rounds.insert(0, (f"{number}+", hidden))
        print(f"round {number}, {log}{f', and {len(hidden)} come again without the others' if is_next else ''}", flush=True)
        if others := int(re.search(r"^verdict: .* other_errors=(\d+)", text, re.M)[1]):
            print(f"  {others} errors aren't about a function, so this round's words may be wrong. Read its log", flush=True)
        for name, (file, old, new, *_) in bugs.items():
            if is_next and name in hidden:
                continue
            word, why = words[name]
            tried.add(name)
            refused |= {name} if word == "refused" else set()
            passed += word == "PASSED"
            old, new = (" ".join(it.split())[:60] for it in (old, new))
            print(f"  {word:10} {name}: `{old}` -> `{new}`{': ' if why else ''}{why}"[:300], flush=True)
    left = sorted(tried - refused)
    print(f"{len(tried)} functions, {passed} bugs passed, no goal refused one in {len(left)}{': ' if left else ''}{' '.join(left)}")
    return bool(left or passed)


sys.exit(main())
