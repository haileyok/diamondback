#!/usr/bin/env python3
"""What a look at an account's map costs behind a plain Mutex and through a reader's end of shared.rt, with one reader and with four of one account, alone and beside a writer.

    shared-cost.py WORK [COMPILER]      with rustc, and with Rattle's compiler too if it is named

It works on a copy in WORK. The numbers are nanoseconds: the least of seven runs, and in brackets the median. The machine's other work is in them, so look at the least first."""
import os, pathlib, shutil, subprocess, sys

ROOT = pathlib.Path(__file__).resolve().parents[3]
HERE = pathlib.Path(__file__).resolve().parent
BUILD = """load("@rattle//bazel:rules.bzl", "rattle_binary")

rattle_binary(
    name = "shared_cost",
    deps = ["//crates/store", "@rattle//library/std"],
)
"""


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
    ours = tree / "crates/shared_cost"
    (ours / "src").mkdir(parents=True)
    (ours / "BUILD.bazel").write_text(BUILD)
    shutil.copy(HERE / "shared-cost/main.rt", ours / "src")
    # Under rustc as one of the tests' examples, which build.py knows how to build.
    run(sys.executable, "-B", tree / "tools/strip.py", ours / "src", tree / "crates/store/tools/tests/examples")
    run(*limited, sys.executable, "-B", tree / "crates/store/tools/build.py", work / "rust", "build", "--release", "-p", "tests", "--example", "main")
    programs = [("rustc, release", work / "rust/target/release/examples/main")]
    for compiler in compilers:
        run(*limited, tree / "tools/rattle/compile.py", compiler, "--checked", "--out", work / "compiled", "--optimize", "3", "--link", "--jobs", "4", "shared_cost")
        programs.append(("Rattle, -O3, with run-time checks", work / "compiled/checked/shared_cost.link"))
    for name, program in programs:
        seen = {}
        for line in run(ROOT / "tools/limited", "-m", "2", "-t", "600", program).splitlines()[1:]:
            readers, writer, *times = line.split(", ")
            seen.setdefault((readers, writer), []).append([int(it) for it in times])
        print(name)
        for (readers, writer), times in seen.items():
            old, new = (sorted(it) for it in zip(*times))
            beside = " beside a writer" if writer == "true" else ""
            print(f"  {readers} reader(s){beside}: Mutex {old[0]} ({old[len(old) // 2]}), end {new[0]} ({new[len(new) // 2]})")


main(sys.argv[1], sys.argv[2:])
