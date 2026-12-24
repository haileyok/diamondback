#!/usr/bin/env python3
"""Compiles every crate and the program with rustc, as separate crates that depend on each other as they really do.

    tools/rig/build.py [--real store] [--standin CRATE,..] [--only CRATE,..] [ARGUMENTS OF cargo]

The code of a crate is what this checkout has, committed or not. One that --standin names comes from STANDINS below, and the store too, unless --real names it.
Without arguments cargo gets `build`. README.md says what the result is good for. Everything goes to $RIG (default rig/build in $DIAMONDBACK_WORK, see tools/paths.sh).
"""

import argparse
import os
import pathlib
import re
import subprocess
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import paths  # noqa: E402

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parent.parent
RIG = pathlib.Path(os.environ.get("RIG", paths.WORK / "rig/build"))

# In the order of docs/ARCHITECTURE.md: a crate may only use those before it.
ORDER = [
    "say", "encoding", "hash", "cipher", "cbor", "syntax", "json", "mst", "car", "curve", "password", "factor", "token", "space", "store", "repo", "http_wire", "http", "lexicon", "gzip", "oauth",
    "backup", "server", "diamondback",
]  # fmt: skip
STANDINS = {"store": HERE / "store", "backup": HERE / "backup"}
# The model takes the real store's place until told otherwise.
ALWAYS_STANDIN = ["store"]

WORKSPACE = """[workspace]
resolver = "3"
members = [%s]

# A plain crate has no checks at run time under Rattle unless it is asked for them, so a panic here can be corrupt memory there.
# As there, a panic ends the process. Tests are always built to unwind.
[profile.dev]
opt-level = 1
overflow-checks = true
debug = 1
panic = "abort"

[profile.release]
overflow-checks = true
debug = 1
panic = "abort"
"""


def git(*args):
    return subprocess.run(["git", "-C", ROOT, *args], capture_output=True, text=True, check=True).stdout.strip()


def has_code(folder):
    return any((folder / "src").glob("*.rt")) or any((folder / "src").glob("*.rs"))


def source_of(crate, args):
    """A crate's folder, and where that is from in words."""
    if crate not in args.standin:
        folder = ROOT / "crates" / crate
        if has_code(folder):
            changed = ", and changed since" if git("status", "--porcelain", "--", f"crates/{crate}") else ""
            return folder, f"this checkout, {git('log', '-1', '--format=%h', '--', f'crates/{crate}')}{changed}"
    if crate in STANDINS and STANDINS[crate].exists():
        return STANDINS[crate], f"STAND-IN {STANDINS[crate].relative_to(ROOT)}"
    return None, "nowhere"


def used(folder, crates):
    """The crates that its code names."""
    code = "\n".join(re.sub(r"//[^\n]*", "", path.read_text()) for path in (folder / "src").rglob("*.r[ts]"))
    # A module of its own may have a crate's name. Then its BUILD.bazel says whether it uses the crate too, as `server` does with `oauth`.
    own = set(re.findall(r"^\s*(?:pub(?:\([^)]*\))? )?mod (\w+)", code, re.M)) - (declared(folder) or set())
    return {crate for crate in crates if crate not in own and re.search(rf"\b{crate}::|\buse {crate}\b", code)}


def declared(folder):
    build = folder / "BUILD.bazel"
    return set(re.findall(r'"//crates/(\w+)"', build.read_text())) if build.exists() else None


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    if not path.exists() or path.read_text() != text:
        path.write_text(text)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    comma = lambda text: text.split(",")  # noqa: E731
    parser.add_argument("--standin", type=comma, default=[])
    parser.add_argument("--real", type=comma, default=[], help="crates to take as they are although a stand-in is the rule")
    parser.add_argument("--only", type=comma, default=[])
    args, cargo = parser.parse_known_args()
    args.standin += [crate for crate in ALWAYS_STANDIN if crate not in args.real]
    if "store" in args.standin:
        # It copies the store's files, and the model has none.
        args.standin.append("backup")

    sources = {}
    for crate in ORDER:
        if args.only and crate not in args.only:
            continue
        folder, words = source_of(crate, args)
        print(f"  {crate:12} {words}")
        if folder:
            sources[crate] = folder
    # Cargo hashes the path of what is outside the build folder, so with these in the checkout each checkout would make another program of the same commit.
    # Laid out as there, as the shim's lib.rs takes files from beside it.
    for part in ("tools/rig/linux_shim", "tools/net/shim", "crates/store/tools/shim"):
        for path in (ROOT / part).rglob("*"):
            if path.is_file():
                write(RIG / path.relative_to(ROOT), path.read_text())
    write(RIG / "tools/ghosts.rs", (ROOT / "tools/ghosts.rs").read_text())
    members = [f"crates/{crate}" for crate in sources if crate != "gzip"]
    for crate, folder in sources.items():
        names = used(folder, [other for other in sources if other != crate])
        says = declared(folder)
        if says is not None and folder not in STANDINS.values():
            for other in sorted(names - says):
                print(f"mismatch: {crate} uses {other}, but its BUILD.bazel doesn't name it")
            # A crate that only the specs or proofs use is one too.
            texts = " ".join(path.read_text() for part in ("specs", "proofs") for path in (folder / part).rglob("*.antt*"))
            for other in sorted(says - names - set(re.findall(r"\bRattle\.(\w+)\.", texts))):
                print(f"mismatch: {crate}'s BUILD.bazel names {other}, which it doesn't use")
        for other in names:
            if ORDER.index(other) > ORDER.index(crate):
                print(f"mismatch: {crate} uses {other}, which docs/ARCHITECTURE.md puts behind it")
        if crate == "gzip":
            # It uses crates of Rattle's, and this brings all of them with their manifests.
            made = [sys.executable, "-I", ROOT / "tools/gzip/crates.py", RIG / "crates", folder / "src"]
            members += [f"crates/{name}" for name in subprocess.run(made, capture_output=True, text=True, check=True).stdout.split()]
            continue
        out = RIG / "crates" / crate
        subprocess.run([sys.executable, "-I", ROOT / "tools/strip.py", folder / "src", out / "src"], check=True)
        if crate == "diamondback" and "backup" in args.standin:
            write(out / "src/backups.rs", (STANDINS["backup"] / "backups.rs").read_text())
        extra = folder / "extra.toml"
        write(
            out / "Cargo.toml",
            f'[package]\nname = "{crate}"\nversion = "0.0.0"\nedition = "2024"\n\n[dependencies]\nlinux_shim = {{ path = "../../tools/rig/linux_shim" }}\n'
            + "".join(f'{other} = {{ path = "../{other}" }}\n' for other in sorted(names))
            + (extra.read_text() if extra.exists() else ""),
        )
    # The rig's own tests may use any crate, so there are none in a build of a few.
    if not args.only:
        members.append("tests")
        depends = "".join(f'{crate} = {{ path = "../crates/{crate}" }}\n' for crate in sources if crate != "diamondback")
        write(RIG / "tests/Cargo.toml", (HERE / "tests/Cargo.toml").read_text() + depends)
        for name in ("lib.rs", "tests"):
            link, target = RIG / "tests" / name, HERE / "tests" / name
            # Another checkout may have used this folder before.
            if not link.is_symlink() or link.readlink() != target:
                link.unlink(missing_ok=True)
                link.symlink_to(target)
    write(RIG / "Cargo.toml", WORKSPACE % ", ".join(f'"{member}"' for member in members))

    env = paths.toolchain() | {
        "RUSTUP_TOOLCHAIN": "nightly-2026-08-15",
        "RUSTFLAGS": os.environ.get("RUSTFLAGS", "-Awarnings") + (" --cfg real_store" if "store" in args.real else ""),
        "CARGO_BUILD_JOBS": os.environ.get("CARGO_BUILD_JOBS", "4"),
        "TMPDIR": str(RIG.parent / "tmp"),
        "RUST_BACKTRACE": os.environ.get("RIG_BACKTRACE", "0"),
    }
    (RIG.parent / "tmp").mkdir(parents=True, exist_ok=True)
    sys.stdout.flush()
    sys.exit(subprocess.run([*paths.GENTLY, "cargo", *(cargo or ["build"])], cwd=RIG, env=env).returncode)


main()
