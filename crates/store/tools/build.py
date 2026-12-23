#!/usr/bin/env python3
"""Builds crates/store with rustc, less what only Rattle has, and runs cargo on it:

    tools/build.py WORK [ARGUMENTS OF cargo]        "test -p tests --release" if there are none

WORK is a folder in your scratch directory. What rustc says is about the logic, and not whether Rattle takes the code.

STORE_LIMITS=small in the environment: with small_limits.py. Take another WORK for that, and only tests that don't count reads or wait for all events in one answer:
`test -p tests --release -- crashes:: house:: keeper:: files:: names:: nodes:: revs:: review:: rows::`.
"""

import os
import pathlib
import sys

here = pathlib.Path(__file__).resolve().parent
root = here.parents[2]
sys.path.insert(0, str(root / "tools"))
import paths  # noqa: E402
from small_limits import smaller  # noqa: E402
from strip import convert_file  # noqa: E402

NEEDS = {
    "encoding": [],
    "hash": [],
    "cbor": ["encoding", "hash"],
    "car": ["encoding", "hash", "cbor"],
    "syntax": [],
    "mst": ["cbor", "hash"],
}

# In place of crates/say, whose Linux calls the shim here doesn't have. tools/rig/check-all.sh tests the real one.
SAY = """#[macro_export]
macro_rules! say {
    ($($input:tt)*) => { ::std::eprintln!($($input)*) };
}
"""

CHECKED = """
opt-level = 3
overflow-checks = true
debug-assertions = true
"""


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    if not path.exists() or path.read_text() != text:
        path.write_text(text)


def crate(work, name, needs):
    made = set()
    folder = root / "crates" / name / "src"
    for source in folder.rglob("*"):
        if not source.is_file():
            continue
        path = source.relative_to(folder)
        target = work / name / "src" / (path.with_suffix(".rs") if path.suffix == ".rt" else path)
        text = convert_file(source, folder)[0] if path.suffix == ".rt" else source.read_text()
        if name == "store" and os.environ.get("STORE_LIMITS") == "small":
            text = smaller(path.stem, text)
        # The tests are in a crate of their own, and some have to see how the store is made. Contracts are written out beside the functions, as they speak of
        # private fields: `test -p store --release` runs those.
        contracts = here / "contracts" / f"{path.stem}.rs"
        if name == "store" and contracts.exists():
            text += f'\n#[cfg(test)]\n#[path = "{contracts}"]\nmod contracts;\n'
        write(target, text.replace("pub(crate)", "pub") if name == "store" else text)
        made.add(target)
    for old in (work / name / "src").rglob("*.rs"):
        if old not in made:
            old.unlink()
    needs = "".join(f'{need} = {{ path = "../{need}" }}\n' for need in needs)
    write(work / name / "Cargo.toml", f'[package]\nname = "{name}"\nversion = "0.0.0"\nedition = "2024"\n\n[dependencies]\n{needs}\n[lints.rust]\nunused_labels = "allow"\n')


def main():
    work = pathlib.Path(sys.argv[1]).resolve()
    arguments = sys.argv[2:] or ["test", "-p", "tests", "--release"]
    for name, needs in NEEDS.items():
        crate(work, name, needs)
    crate(work, "store", list(NEEDS) + ["linux_shim", "say"])
    write(work / "say" / "src" / "lib.rs", SAY)
    write(work / "say" / "Cargo.toml", '[package]\nname = "say"\nversion = "0.0.0"\nedition = "2024"\n')
    write(work / "linux_shim" / "src" / "lib.rs", (here / "shim" / "linux_shim.rs").read_text() + "\npub mod ghosts;\n")
    write(work / "linux_shim" / "src" / "ghosts.rs", (root / "tools" / "ghosts.rs").read_text())
    write(work / "linux_shim" / "Cargo.toml", '[package]\nname = "linux_shim"\nversion = "0.0.0"\nedition = "2024"\n')
    tests = work / "tests"
    if not tests.is_symlink():
        tests.symlink_to(here / "tests")
    members = ", ".join(f'"{name}"' for name in [*NEEDS, "store", "linux_shim", "say", "tests"])
    # `release` checks what Rattle would have us prove. `bench` is for measuring.
    write(work / "Cargo.toml", f'[workspace]\nresolver = "3"\nmembers = [{members}]\n\n[profile.release]{CHECKED}\n[profile.bench]\nopt-level = 3\ndebug = true\noverflow-checks = false\ndebug-assertions = false\n')
    os.chdir(work)
    command = [*paths.GENTLY, "cargo", *arguments[:1], "--offline", "-j", "4", *arguments[1:]]
    os.execvpe(command[0], command, os.environ | paths.toolchain())


main()
