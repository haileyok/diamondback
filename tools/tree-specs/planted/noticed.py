#!/usr/bin/env python3
"""noticed.py CRATE [--refused] [--sample N] [--seed N] [--only FUNCTION] [--from ROUND] [--harmless]: makes the changes of the crate's tables (see run.py) one at a time, and runs the crate under rustc.

A proof that refuses a change may only have lost the shape that it expects. A bug is one if what the program then does is wrong, and this says how that shows:

    breaks CLAUSES    these contracts are false for some values, so the goal that antt refused is false too. Only this shows that the proof caught the bug. mst's and repo's contracts
                      are checked at every call of their tests (tools/tree/contracts), http_wire's on inputs made for each function (tools/net/contracts), and there it also says what they were.
                      crates/http has none
    noticed by TESTS  these tests of the crate fail. It says something about the tests: they may ask for more than the contract does, or miss what breaks it. A run ends after two minutes, and
                      then only those are named that had failed by then
    dies, no end      it can't be run to its end. Something is wrong, but it doesn't say what

--harmless takes the HARMLESS changes, which nothing should notice. --refused leaves out the bugs that change conditions, and those that antt didn't refuse in run.py's last run. --sample takes N of the bugs by chance, and --seed says which chance. Needs rustc, from docs/WORKING.md."""
import argparse, collections, os, pathlib, random, re, shutil, subprocess, sys

HERE = pathlib.Path(__file__).resolve().parent
OURS = HERE.parents[2]
sys.path[:0] = [str(HERE), str(OURS / "tools")]
sys.dont_write_bytecode = True
import paths
import run as tables

OUT = paths.WORK / OURS.name / "noticed"


def ran(command, seconds=300, **more):
    return subprocess.run([OURS / "tools/limited", "-m", "16", "-t", str(seconds), *paths.GENTLY, *command], capture_output=True, text=True, **more)


def failed(it):
    lines = (it.stdout + it.stderr).splitlines()
    return [line.split()[1] for line in lines if line.startswith("test ") and line.endswith("FAILED")]


def verdict(it, names, word):
    if "error: could not compile" in it.stderr or "error[E" in it.stderr:
        sys.exit("it doesn't compile: " + it.stderr[:2000])
    if names:
        return f"{word} {' '.join(names)}"
    return {0: "", 124: "no end", 137: "no end"}.get(it.returncode, "dies")


def wire(tree, out):
    """crates/http_wire: its contracts, and its tests in tools/net."""
    source, checks = out / "src", tree / "tools/net/contracts"
    shutil.rmtree(source, ignore_errors=True)
    ran(["python3", "-I", tree / "tools/strip.py", tree / "crates/http_wire/src", source], check=True)

    def built(*more):
        it = ran(["rustc", "--edition", "2024", "-O", "-Coverflow-checks=on", "-Awarnings", "-L", out, "--out-dir", out, *more])
        if it.returncode:
            sys.exit("it doesn't compile: " + it.stderr[:2000])

    if not (out / "liblinux_shim.rlib").exists():
        built("--crate-type", "rlib", "--crate-name", "linux_shim", tree / "tools/net/shim/linux_shim.rs")
    shutil.copy(checks / "spec.rs", source)
    for file in sorted(it for it in checks.glob("*.rs") if it.name != "spec.rs"):
        shutil.copy(file, source / f"contract_{file.name}")
        with (source / file.name).open("a") as code:
            code.write(f'\n#[cfg(test)]\n#[path = "contract_{file.name}"]\npub(crate) mod contract;\n')
    with (source / "lib.rs").open("a") as code:
        code.write("\n#[cfg(test)]\nmod spec;\n")
    built("--test", "--crate-name", "contracts", source / "lib.rs")
    built("--crate-type", "rlib", "--crate-name", "http_wire", source / "lib.rs")
    built("--test", "--crate-name", "wire_tests", "--extern", "http_wire", "--extern", "linux_shim", tree / "tools/net/tests/wire.rs")
    it = ran([out / "contracts"], 120)
    says = verdict(it, [name.replace("::contract", "") for name in failed(it)], "breaks")
    if says.startswith("breaks"):
        first = [line for line in it.stdout.splitlines() if re.match(r"\w+: |\w+(\.\w+)? = |limit = ", line)]
        says += f", at {first[0]}" if first else ", with a panic"
    it = ran([out / "wire_tests"], 120)
    return says, verdict(it, failed(it), "noticed by")


def tree_and_repo(tree, out):
    """crates/mst and crates/repo: their contracts at each call, and the tests of what they return."""
    environment = dict(os.environ, TREE_SCRATCH=str(out), CARGO_BUILD_JOBS="4")
    it = ran([tree / "tools/tree/run.sh", "test", "-p", "contracts", "--", "--nocapture"], 600, env=dict(environment, CONTRACTS="1"))
    broken = [line[14:] for line in (it.stdout + it.stderr).splitlines() if line.startswith("FIRST BROKEN: ") and line[14:]]
    says = verdict(it, broken, "breaks")
    it = ran([tree / "tools/tree/run.sh"], env=environment)
    return says, verdict(it, failed(it), "noticed by")


def server(tree, out):
    """crates/http, which has no contracts: its tests in tools/net. If they notice nothing, edges.py of tools/net/attack, and then the fuzzer there for a short time."""
    checked = ["-Coverflow-checks=on", "-Awarnings"]
    build = ran([tree / "tools/net/build.sh", out, "--test", *checked])
    rustc = ["rustc", "--edition", "2024", "-O", *checked, "-L", out, "--extern", "http", "--extern", "http_wire", "--extern", "linux_shim"]
    for more in (["--test", "--crate-name", "server", tree / "tools/net/tests/server.rs"], ["-Cpanic=abort", "--crate-name", "fuzz", tree / "tools/net/attack/fuzz.rs"]):
        build = build if build.returncode else ran([*rustc, "--out-dir", out, *more])
    if build.returncode:
        sys.exit("it doesn't compile: " + build.stderr[:2000])
    names = []
    # The tests open some 11,000 connections, so they have a loopback of their own (docs/WORKING.md).
    alone = ["bwrap", "--dev-bind", "/", "/", "--unshare-net", "--die-with-parent"]
    for test in ("http_unit", "server"):
        it = ran([*alone, out / test, "--test-threads", "4"], 120)
        names += failed(it) or [f"{test} ({verdict(it, [], '')})"] * (it.returncode != 0)
    attack = tree / "tools/net/attack"
    slower = {"edges.py": ([attack / "edges.py", attack / "twins.py"], ["python3", "./edges.py", "./fuzz"]), "fuzz.rs": ([], ["./fuzz", "1", "20", "32"])}
    for name, (files, command) in slower.items():
        if not names and subprocess.run([attack / "boxed.sh", out / "fuzz", *files, "--", *command], capture_output=True, env=dict(os.environ, TIME="240")).returncode:
            names = [name]
    return "", f"noticed by {' '.join(names)}" if names else ""


HOW = {"http_wire": wire, "mst": tree_and_repo, "repo": tree_and_repo, "http": server}


def main():
    options = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    options.add_argument("crate", choices=HOW)
    options.add_argument("--sample", type=int)
    options.add_argument("--seed", type=int, default=1)
    options.add_argument("--refused", action="store_true")
    options.add_argument("--only", action="append", help="only the bugs of this function")
    options.add_argument("--from", type=int, default=0, dest="first", help="only the rounds from this one on")
    options.add_argument("--harmless", action="store_true")
    options = options.parse_args()
    rounds, conditions = tables.tables(options.crate, options.harmless)
    bugs = [(number, name, bug) for number, it in enumerate(rounds) for name, bug in it.items() if name in (options.only or [name]) and number >= options.first]
    if options.refused:
        said = [tables.words(options.crate, (tables.OUT / options.crate / f"{number}.txt").read_text(), it) for number, it in enumerate(rounds[:conditions])]
        bugs = [(number, name, bug) for number, name, bug in bugs if number < conditions and said[number][name][0] == "refused"]
        print(f"{len(bugs)} bugs that antt refused", flush=True)
    if options.sample:
        bugs = sorted(random.Random(options.seed).sample(bugs, options.sample), key=lambda it: it[:2])
    out = OUT / options.crate
    tree = out / "tree"
    shutil.rmtree(tree, ignore_errors=True)
    for folder in ("crates", "tools", "vectors"):
        shutil.copytree(OURS / folder, tree / folder, ignore=shutil.ignore_patterns("__pycache__", "target"))
    says = HOW[options.crate](tree, out)
    if any(says):
        sys.exit(f"the crate as it is: {' and '.join(says)}")
    contracts, tests = collections.Counter(), collections.Counter()
    for number, name, (file, old, new, *which) in bugs:
        path = tree / "crates" / options.crate / "src" / file
        code = path.read_text()
        parts = code.split(old)
        at = which[0] if which else 0
        if len(parts) < at + 2 or not which and len(parts) != 2:
            sys.exit(f"{name}: {old!r} is in {file} {len(parts) - 1} times")
        path.write_text(old.join(parts[: at + 1]) + new + old.join(parts[at + 1 :]))
        says, noticed = HOW[options.crate](tree, out)
        path.write_text(code)
        # `body-impl-BodyReader-part` is `body::part` or `BodyReader::part` in the names of the contracts.
        module, *_, kind, function = name.replace("-impl-", "-").split("-") if "-impl-" in name else [name.split("-")[0], *name.split("-")]
        own = f"({re.escape(module)}|{re.escape(kind)})::{re.escape(function)}".lower()
        if options.crate == "http":
            says = "it has no contract"
        elif not says and options.crate == "http_wire" and not (OURS / f"tools/net/contracts/{name.split('-')[0]}.rs").exists():
            says = "its contract isn't checked here"
        contracts["none" if not says else says if not says.startswith("breaks") else "their own" if re.search(rf"\b{own}\b", says.lower()) else "another's only"] += 1
        tests["noticed" if noticed.startswith("noticed") else noticed or "NOT NOTICED"] += 1
        old, new = (" ".join(it.split())[:50] for it in (old, new))
        print(f"{number} {name}: `{old}` -> `{new}`: {says or 'breaks no contract'}; {noticed or 'NOT NOTICED by the tests'}"[:420], flush=True)
    for what, counts in ("breaks the contract of", contracts), ("the tests", tests):
        print(f"{what}:", ", ".join(f"{n} {word}" for word, n in counts.most_common()))


if __name__ == "__main__":
    main()
