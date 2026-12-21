#!/usr/bin/env python3
"""What the tables that OAuth keeps in memory take when they are full, by the real code of those for proofs and assertions and of the clients.

    memory.py [COMPILER]      with rustc, and with Rattle's compiler too if it is named

It works on a copy in OAUTH_WORK/memory. What Rattle's compiler makes runs in a box without a network.
"""

import os
import pathlib
import shutil
import subprocess
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import paths  # noqa: E402

ROOT = pathlib.Path(__file__).resolve().parents[2]
WORK = pathlib.Path(os.environ.get("OAUTH_WORK", paths.WORK / "oauth")) / "memory"
BUILD = """load("@rattle//bazel:rules.bzl", "rattle_binary")

rattle_binary(
    name = "filled",
    deps = ["//crates/cbor", "//crates/json", "//crates/oauth", "@rattle//library/std"],
)
"""


def run(*command, **more):
    ran = subprocess.run([str(part) for part in command], capture_output=True, text=True, **more)
    if ran.returncode:
        sys.exit(f"{command[0]} ended with {ran.returncode}\n{(ran.stdout + ran.stderr)[-3000:]}")
    return ran.stdout


def main(compilers):
    tree = WORK / "tree"
    shutil.rmtree(tree, ignore_errors=True)
    for folder in ("crates", "tools", "vectors"):
        shutil.copytree(ROOT / folder, tree / folder)
    filled = tree / "crates/filled"
    (filled / "src").mkdir(parents=True)
    (filled / "BUILD.bazel").write_text(BUILD)
    shutil.copy(ROOT / "tools/oauth/memory/main.rt", filled / "src")
    shutil.copy(ROOT / "crates/server/src/oauth/used.rt", filled / "src")
    limited = [ROOT / "tools/limited", "-m", "24", "-t", "900"]
    environment = os.environ | {"SCRATCH": str(WORK / "check")}
    run(*limited, tree / "tools/surface/check.sh", "build", "--release", "-q", "-p", "filled", env=environment)
    programs = [("rustc, release", WORK / "check/target/release/filled")]
    for compiler in compilers:
        run(*limited, tree / "tools/rattle/compile.py", compiler, "--out", WORK / "compiled", "--optimize", "3", "--link", "--jobs", "4", "filled")
        programs.append(("Rattle, -O3", WORK / "compiled/filled.link"))
    for name, program in programs:
        print(name)
        for table in range(8):
            box = ["bwrap", "--unshare-all", "--die-with-parent", "--clearenv", "--ro-bind", "/usr", "/usr", "--ro-bind-try", "/nix", "/nix", "--symlink", "usr/lib", "/lib"]
            box += ["--symlink", "usr/lib64", "/lib64", "--ro-bind", program, "/filled", "--proc", "/proc", "/filled", table]
            print("  " + run(ROOT / "tools/limited", "-m", "1", "-t", "120", *box).strip().replace("\n", "\n  "))


main(sys.argv[1:])
