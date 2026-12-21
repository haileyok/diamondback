#!/usr/bin/env python3
"""Runs the store's tests under rustc with each bug of tools/rattle/plant.py's tables, and says which test notices it:

    tools/try-planted.py WORK TABLE.. [--tests NAME..] [--then-all] [--round NUMBER]

WORK is a folder in your scratch directory, for a copy of the crates and what cargo makes of it. --tests: only tests whose name has one of these in it, one after the other until a
bug is noticed, so begin with the quick ones. --then-all: the whole suite for a bug that none of them noticed.

All bugs are built at once: a changed function has the body of each of its bugs beside the right one, and the variable PLANTED says which of them runs. A bug that isn't in a
function's body gets a build of its own. First everything has to pass without a bug.

It exits with 1 if a bug isn't noticed. Tests get ten times as long as they take without a bug. Those that don't end then, or take too much memory, are named, but nothing caught the
bug if no test failed."""
import argparse, os, pathlib, re, shutil, subprocess, sys, time

ROOT = pathlib.Path(__file__).resolve().parents[3]
PLANTED = """
pub fn planted() -> usize {
    static NUMBER: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *NUMBER.get_or_init(|| std::env::var("PLANTED").map_or(0, |it| it.parse().unwrap()))
}
"""


def place(name, text, old, which):
    """Where the bug's text starts."""
    parts, at = text.split(old), which[0] if which else 0
    if len(parts) < at + 2 or not which and len(parts) != 2:
        sys.exit(f"{name}: {old!r} is there {len(parts) - 1} times")
    return len(old.join(parts[: at + 1]))


def in_body(text, start, old, new):
    """The body that has all that the bug changes."""
    before, after = len(os.path.commonprefix([old, new])), len(os.path.commonprefix([old[::-1], new[::-1]]))
    return next((it for it in bodies(text) if it[0] <= start + before and start + len(old) - after <= it[1]), None)


def bodies(text):
    """The start and the end of what each function has between its braces, without functions in functions. The code is as rustfmt leaves it, and a contract is indented further than
    the brace of the body."""
    found, end = [], 0
    for function in re.finditer(r"^( *)(?:pub(?:\(\w+\))? )?(?:unsafe |async )*fn \w", text, re.M):
        if function.start() < end:
            continue
        opened = re.compile(rf"^{function[1]}(?! ).*\{{$", re.M).search(text, function.start())
        closed = opened and re.compile(rf"^{function[1]}\}}$", re.M).search(text, opened.end())
        if closed:
            found.append((opened.end(), closed.start()))
            end = closed.end()
    return found


def main():
    words = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    words.add_argument("work", type=pathlib.Path)
    words.add_argument("tables", type=pathlib.Path, nargs="+")
    words.add_argument("--tests", nargs="+", default=[])
    words.add_argument("--then-all", action="store_true")
    words.add_argument("--round", type=int)
    options = words.parse_args()
    stages = [[it] for it in options.tests] + ([[]] if options.then_all or not options.tests else [])

    tree = options.work.resolve() / "tree"
    shutil.rmtree(tree, ignore_errors=True)
    for it in ("tools", *(f"crates/{it.name}" for it in (ROOT / "crates").iterdir() if it.is_dir())):
        shutil.copytree(ROOT / it, tree / it, ignore=shutil.ignore_patterns("__pycache__", "target"))
    folder = tree / "crates/store/src"
    (folder / "lib.rt").write_text((folder / "lib.rt").read_text() + PLANTED)

    def tests(planted, stage, seconds):
        command = [ROOT / "tools/limited", "-m", "24", "-t", str(seconds), sys.executable, tree / "crates/store/tools/build.py", options.work / "rust"]
        command += ["test", "-p", "tests", "--release", "--", "--test-threads", "4", *stage]
        run = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace", env={**os.environ, "PLANTED": str(planted)})
        (options.work / "last.txt").write_text(run.stdout)
        if run.returncode == 0 and not re.search(r"^test result: ok\. [1-9]", run.stdout, re.M):
            sys.exit(f"no test has a name like {' '.join(stage)}")
        failed = re.findall(r"^test (\S+) \.\.\. FAILED", run.stdout, re.M)
        if run.returncode not in (0, 124, 137) and not failed:
            # A second panic, in a `drop`, ends the program before it says who failed.
            failed = sorted(set(re.findall(r"^thread '(\S+::\S+)' .*panicked at", run.stdout, re.M)))
        return run.returncode, failed

    right, variants, alone, all_bugs = {}, {}, set(), [None]
    for file in options.tables:
        table = {}
        exec(file.read_text(), table)
        for number, bugs in enumerate(table["ROUNDS"]):
            for name, (source, old, new, *which) in bugs.items():
                if options.round not in (None, number):
                    continue
                text = right.setdefault(source, (folder / source).read_text())
                start = place(name, text, old, which)
                body = in_body(text, start, old, new)
                if body:
                    changed = text[:start] + new + text[start + len(old) :]
                    variants.setdefault((source, body), []).append((len(all_bugs), changed[body[0] : body[1] + len(new) - len(old)]))
                else:
                    alone.add(len(all_bugs))
                all_bugs.append((f"{file.stem} {number} {name}", source, text[:start] + new + text[start + len(old) :]))
    for (source, (start, end)), changed in sorted(variants.items(), reverse=True):
        text = (folder / source).read_text()
        arms = "".join(f"\n{number} => {{{it}}}" for number, it in changed)
        (folder / source).write_text(f"{text[:start]}\nmatch crate::planted() {{{arms}\n_ => {{{text[start:end]}}}\n}}\n{text[end:]}")
    tests(0, stages[0], 1800)  # builds it
    limits = []
    for stage in stages:
        began = time.monotonic()
        status, failed = tests(0, stage, 1800)
        limits.append(max(60, int(10 * (time.monotonic() - began))))
        if status:
            sys.exit(f"without a bug the tests end with {status}: {' '.join(failed)}. See {options.work / 'last.txt'}")

    passed, ended = 0, 0
    for number in sorted(range(1, len(all_bugs)), key=lambda it: (it in alone, it)):
        name, source, text = all_bugs[number]
        if number in alone:
            for it in right:
                (folder / it).write_text(text if it == source else right[it])
        began, stuck = time.monotonic(), []
        for stage, limit in zip(stages, limits):
            status, failed = tests(number, stage, limit + 600 * (number in alone))
            if failed:
                break
            if status:
                stuck.append(f"{' '.join(stage) or 'all'} ended with {status}")
                shutil.copy(options.work / "last.txt", options.work / f"{name.replace(' ', '.')}.txt")
        if failed:
            word = f"noticed by {' '.join(failed[:4])}{f' and {len(failed) - 4} more' if len(failed) > 4 else ''}"
        elif stuck:
            word, ended = "no test failed", ended + 1
        else:
            word, passed = "PASSED", passed + 1
        print(f"{name}: {word}{', and ' if stuck else ''}{', '.join(stuck)}  ({time.monotonic() - began:.0f} s)", flush=True)
    print(f"{len(all_bugs) - 1} bugs, {passed} not noticed, {ended} without a verdict")
    return bool(passed or ended)


sys.exit(main())
