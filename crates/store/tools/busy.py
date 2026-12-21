#!/usr/bin/env python3
"""What a record and an export cost one thread and four that read the same account, alone and beside a writer.

    busy.py WORK [--from TREE ..] [--with COMPILER] [--turns N] [--no-build]

It works on copies in WORK, and puts its stores there. --from: also with the crates of other trees, for a before and after. --with: also with Rattle's compiler. The programs run in
turns, and the numbers are microseconds, by the clock and of a thread's own CPU time: the least of all rounds, and in brackets the middle one. The machine's other work is in them, so
look at the least first."""
import argparse, pathlib, shutil, subprocess, sys

ROOT = pathlib.Path(__file__).resolve().parents[3]
HERE = pathlib.Path(__file__).resolve().parent
BUILD = """load("@rattle//bazel:rules.bzl", "rattle_binary")

rattle_binary(
    name = "busy",
    deps = ["//crates/car", "//crates/cbor", "//crates/mst", "//crates/store", "//crates/syntax", "@rattle//library/std"],
)
"""


def run(*command, **more):
    ran = subprocess.run([str(part) for part in command], capture_output=True, text=True, **more)
    if ran.returncode:
        sys.exit(f"{command[0]} ended with {ran.returncode}\n{(ran.stdout + ran.stderr)[-3000:]}")
    return ran.stdout


def built(work, source, compiler, is_built):
    """The programs of one tree, by the compiler's name."""
    tree, limited = work / "tree", [ROOT / "tools/limited", "-m", "16", "-t", "1700"]
    programs = {"rustc": work / "rust/target/release/examples/main"}
    if compiler:
        programs["Rattle"] = work / "compiled/checked/busy.link"
    if is_built:
        return programs
    shutil.rmtree(tree, ignore_errors=True)
    for folder in ("crates", "tools"):
        shutil.copytree(source / folder, tree / folder, ignore=shutil.ignore_patterns("target", "__pycache__"))
    ours = tree / "crates/busy"
    (ours / "src").mkdir(parents=True)
    (ours / "BUILD.bazel").write_text(BUILD)
    shutil.copy(HERE / "busy/main.rt", ours / "src")
    # Under rustc as one of the tests' examples, which build.py knows how to build.
    run(sys.executable, "-B", tree / "tools/strip.py", ours / "src", tree / "crates/store/tools/tests/examples")
    run(*limited, sys.executable, "-B", tree / "crates/store/tools/build.py", work / "rust", "build", "--release", "-p", "tests", "--example", "main")
    if compiler:
        run(*limited, tree / "tools/rattle/compile.py", compiler, "--checked", "--out", work / "compiled", "--optimize", "3", "--link", "--jobs", "4", "busy")
    return programs


def main():
    words = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    words.add_argument("work", type=pathlib.Path)
    words.add_argument("--from", dest="trees", nargs="+", type=pathlib.Path, default=[])
    words.add_argument("--with", dest="compiler", type=pathlib.Path)
    words.add_argument("--turns", type=int, default=3)
    words.add_argument("--no-build", action="store_true")
    options = words.parse_args()
    work = options.work.resolve()
    programs = {}
    for source in [*(it.resolve() for it in options.trees), ROOT]:
        folder = work / source.name
        folder.mkdir(parents=True, exist_ok=True)
        for compiler, program in built(folder, source, options.compiler and options.compiler.resolve(), options.no_build).items():
            programs[compiler, source.name] = program
    seen = {}
    for _ in range(options.turns):
        for which, program in programs.items():
            store = work / "store"
            shutil.rmtree(store, ignore_errors=True)
            for line in run(ROOT / "tools/limited", "-m", "8", "-t", "900", program, store).splitlines():
                name, numbers = line.rsplit(": ", 1)
                seen.setdefault(name, {}).setdefault(which, []).append([int(it) / 1000 for it in numbers.split(", ")])
            shutil.rmtree(store, ignore_errors=True)
    for name, by_program in seen.items():
        print(name)
        for (compiler, tree), rounds in by_program.items():
            clock, cpu = (sorted(it) for it in zip(*rounds))
            print(f"  {compiler:6} {tree:20} {clock[0]:9.2f} ({clock[len(clock) // 2]:.2f}), CPU {cpu[0]:9.2f} ({cpu[len(cpu) // 2]:.2f})")


main()
