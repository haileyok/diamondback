#!/usr/bin/env python3
"""What an account's map takes, and what it counts, for some mixes of keys, versions and copies.

    cost.py WORK [COMPILER]      with rustc, and with Rattle's compiler too if it is named

It works on a copy in WORK. The numbers are bytes for each key, version or copy, by the pages that the process has more afterwards."""
import pathlib, shutil, subprocess, sys

ROOT = pathlib.Path(__file__).resolve().parents[3]
HERE = pathlib.Path(__file__).resolve().parent
BUILD = """load("@rattle//bazel:rules.bzl", "rattle_binary")

rattle_binary(
    name = "tail_cost",
    deps = ["//crates/store", "@rattle//library/std"],
)
"""
MIXES = ["one after the other", "in any order", "two versions", "three versions", "six versions", "forty versions", "copies"]
KEYS = 200_000


def run(*command, **more):
    ran = subprocess.run([str(part) for part in command], capture_output=True, text=True, **more)
    if ran.returncode:
        sys.exit(f"{command[0]} ended with {ran.returncode}\n{(ran.stdout + ran.stderr)[-3000:]}")
    return ran.stdout


def main(work, compilers):
    work = pathlib.Path(work).resolve()
    tree, limited = work / "tree", [ROOT / "tools/limited", "-m", "16", "-t", "900"]
    shutil.rmtree(tree, ignore_errors=True)
    for folder in ("crates", "tools"):
        shutil.copytree(ROOT / folder, tree / folder, ignore=shutil.ignore_patterns("target", "__pycache__"))
    ours = tree / "crates/tail_cost"
    (ours / "src").mkdir(parents=True)
    (ours / "BUILD.bazel").write_text(BUILD)
    shutil.copy(HERE / "costs/tail.rt", ours / "src/main.rt")
    # Under rustc as one of the tests' examples, which build.py knows how to build.
    run(sys.executable, "-B", tree / "tools/strip.py", ours / "src", tree / "crates/store/tools/tests/examples")
    run(*limited, sys.executable, "-B", tree / "crates/store/tools/build.py", work / "rust", "build", "--release", "-p", "tests", "--example", "main")
    programs = [("rustc", work / "rust/target/release/examples/main")]
    for compiler in compilers:
        run(*limited, tree / "tools/rattle/compile.py", compiler, "--checked", "--out", work / "compiled", "--optimize", "3", "--link", "--jobs", "4", "tail_cost")
        programs.append(("Rattle", work / "compiled/checked/tail_cost.link"))
    for name, program in programs:
        print(name)
        for mix in MIXES:
            took, counted = (int(it) for it in run(ROOT / "tools/limited", "-m", "2", "-t", "600", program, mix).split(", "))
            print(f"  {mix:20} takes {took / KEYS:4.0f}, counts {counted / KEYS:4.0f}: {took / counted:.2f} times")


main(sys.argv[1], sys.argv[2:])
