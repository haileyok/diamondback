#!/usr/bin/env python3
"""run.py CRATE [ROUND..] [--only FUNCTION] [--read] [--harmless]: plants the bugs of CRATE.py and of any CRATE_*.py beside it, a round at a time, and proves only the functions that
have one. It says what refuses each:

    refused    a goal can't be shown, or an answer's proof no longer has its type. Only this can be evidence, and noticed.py says whether it is
    name only  only a name is gone that a proof cites. Goals and facts are named after conditions, calls and patterns, so a right change can do that too
    PASSED     the contract says too little, or the bug isn't one

It takes a third of the time of tools/rattle/plant.py, which tries the whole crate. It also finds whose proof an error in a lemma is, which prove.py calls "not shown".
--harmless makes the tables' HARMLESS changes instead, after which the program does the same as before: one that is refused would show that a refusal is no evidence.
--read judges what the last run printed. The last lines count the bugs in the text of a condition by themselves, and name each function that no bug outside of one has tried."""
import argparse, collections, functools, pathlib, re, subprocess, sys

HERE = pathlib.Path(__file__).resolve().parent
OURS = HERE.parents[2]
sys.path.insert(0, str(OURS / "tools"))
import paths  # noqa: E402

OUT = paths.WORK / OURS.name / "planted"
GONE = re.compile(r"has no (?:field )?`|goal that the function doesn't have|is not in scope|expected type `[\w-]+-known-\d+ ")
HEAD = re.compile(r"(?:pub |abbrev |unfoldable |record |data )*([^\s(){}=:]+)")


@functools.lru_cache(None)
def definitions(file):
    """Each name at the start of a line, or of one inside a `mod _ .. where`, with the lines that are its own."""
    found, name = collections.defaultdict(str), None
    where, inside = {}, False
    for number, line in enumerate(file.read_text().split("\n"), 1):
        if line[:1].strip():
            inside = line.startswith("mod _")
        start = line[2:] if inside and line.startswith("  ") else line
        if start[:1].strip() and not start.startswith(("--", "from ", "mod ", "unfolding ")):
            head = HEAD.match(start)
            name = head[1] if head else name
        if name:
            found[name] += line + "\n"
            where[number] = name
    return found, where


def owners(file, line, functions):
    """The functions whose answers use the definition at this line of a proof file, or are it."""
    try:
        found, where = definitions(file)
    except OSError:
        return set()
    uses = {name: set(re.findall(r"[^\s(){}\[\],;.]+", text)) for name, text in found.items()}
    seen, left = set(), [where.get(line)]
    while left:
        it = left.pop()
        if it and it not in seen:
            seen.add(it)
            left += [name for name, words in uses.items() if it in words]
    return {it for it in functions for name in seen if re.match(rf"{re.escape(it)}-(?!impl-)", name)}


def judged(text, bugs):
    """For each function the errors of its proof and the goals that are left, and what is proved."""
    real, names, proved = collections.defaultdict(list), collections.defaultdict(list), set()
    for kind, body in re.findall(r"^(refused|proved \(\d+\)|out of time):(.*\n(?:(?!refused: |not shown |out of time: |verdict: |proved \().*\n)*)", text, re.M):
        if kind.startswith("proved"):
            proved |= {it for it in bugs if re.search(rf"(?<![\w-]){re.escape(it)}(?![\w-])", body)}
    for block in re.split(r"\n(?=error: |refused: )", text):
        first = block.split("\n   -->")[0].split("\n  -->")[0]
        if block.startswith("refused: "):
            name = block.split()[1]
            real[name] += []
            continue
        if not block.startswith("error: "):
            continue
        tactic = re.match(r"error: `(\S+)` has goals that its tactic doesn't prove", block)
        if tactic:
            goals = re.findall(r"^    goal (\S+), line", block, re.M)
            goals += re.sub(r".*with the goals ", "", "".join(re.findall(r"^\.\. and \d+ more lines, with the goals .*", block, re.M))).replace(",", " ").split()
            names[tactic[1]] += [f"goal {it}" for it in goals]
            continue
        place = re.search(r"--> (\S+):(\d+):\d+", block)
        if not place:
            continue
        has_gone = GONE.search(block.split("(to paste this")[0])
        # A name that is gone from a `use` line belongs to no definition, but it says whose it was.
        used = {it for it in bugs if re.search(rf"has no `{re.escape(it)}-known-", first)}
        for it in owners(pathlib.Path(place[1]), int(place[2]), bugs) or used:
            (names if has_gone else real)[it].append(" ".join(first.split()))
    return real, names, proved


def words(crate, text, bugs):
    """What refuses each bug of a round, by what prove.py printed: the word, and why."""
    answers = {it for file in (OURS / f"crates/{crate}/proofs").rglob("*.antt") for it in definitions(file)[0]}
    real, names, proved = judged(text, bugs)
    found = {}
    for name in bugs:
        # A goal that has no answer is the tactic's, which has no names to lose. If a goal was renamed, it may be that one.
        if "goal that the function doesn't have" not in " ".join(names[name]):
            real[name] += [it for it in names[name] if it.startswith("goal ") and f"{name}-{it[5:]}" not in answers]
        word = "PASSED" if name in proved else "refused" if real[name] else "name only" if names[name] or f"\nrefused: {name} " in text else "not shown"
        found[name] = word, "; ".join(dict.fromkeys(it.removeprefix("error: ")[:150] for it in real[name] or names[name]))
    return found


def tables(crate, is_harmless):
    """The rounds of all tables of a crate, and the number of the first that changes conditions. A function has its bugs in one table, so rounds go together."""
    others = tuple(it.name for it in (OURS / "crates").glob(f"{crate}_*"))
    files = [HERE / f"{crate}.py", *sorted(it for it in HERE.glob(f"{crate}_*.py") if not it.name.startswith(others))]
    plain, conditions, whose = [], [], {}
    for file in files:
        if not file.exists():
            continue
        table = {"HARMLESS": []}
        exec(file.read_text(), table)
        rounds, first = (table["HARMLESS"], len(table["HARMLESS"])) if is_harmless else (table["ROUNDS"], table["CONDITIONS"])
        for number, bugs in enumerate(rounds):
            for name in bugs:
                if whose.setdefault(name, file) != file:
                    sys.exit(f"{name} is in {file.name} and in {whose[name].name}")
            into, at = (plain, number) if number < first else (conditions, number - first)
            if at == len(into):
                into.append({})
            into[at].update(bugs)
    return plain + conditions, len(plain)


def main():
    options = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    options.add_argument("crate")
    options.add_argument("rounds", nargs="*", type=int)
    options.add_argument("--only", action="append", help="only the bugs of this function")
    options.add_argument("--read", action="store_true")
    options.add_argument("--harmless", action="store_true")
    options = options.parse_args()
    crate, out = options.crate, OUT / options.crate
    space = {"__file__": str(OURS / "tools/rattle/plant.py"), "__name__": "plant"}
    exec(compile((OURS / "tools/rattle/plant.py").read_text().replace("\nsys.exit(main())\n", "\n"), "plant.py", "exec"), space)
    rounds, conditions = tables(crate, options.harmless)
    out.mkdir(parents=True, exist_ok=True)
    chosen = options.rounds or range(len(rounds))
    counts, plain, tried = collections.Counter(), set(), set()
    for number in chosen:
        bugs = {name: bug for name, bug in rounds[number].items() if name in (options.only or [name])}
        if not bugs:
            continue
        log = out / f"{'harmless-' if options.harmless else ''}{number}.txt"
        if not options.read:
            space["copied"](out / "tree", crate, bugs)
            command = [OURS / "tools/limited", "-m", "24", "-t", "3000", out / "tree/tools/rattle/prove.py", crate, *bugs, "--out", out / "proved"]
            log.write_text(subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True).stdout)
        text = log.read_text()
        if "\nverdict: broken" in text or "\nverdict: " not in text:
            sys.exit(f"round {number}: prove.py came to no verdict\n{text[-900:]}")
        is_condition = number >= conditions
        print(f"round {number}{', in conditions' if is_condition else ''}: {log}", flush=True)
        for name, (word, why) in words(crate, text, bugs).items():
            tried.add(name)
            counts[word, is_condition] += 1
            if word == "refused" and not is_condition:
                plain.add(name)
            _, old, new, *_ = bugs[name]
            old, new = (" ".join(it.split())[:50] for it in (old, new))
            print(f"  {word:10} {name}: `{old}` -> `{new}`: {why}"[:360], flush=True)
    for is_condition in (False, True):
        print("in conditions: " if is_condition else "elsewhere: ", ", ".join(f"{n} {word}" for (word, it), n in counts.items() if it == is_condition))
    if options.harmless:
        return
    print(f"{len(tried)} functions, no refusal outside of a condition for {len(tried - plain)}: {' '.join(sorted(tried - plain))}")


if __name__ == "__main__":
    main()
