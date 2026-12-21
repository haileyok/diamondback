#!/usr/bin/env python3
"""Checks crates/gzip's specs and lemmas with antt alone, without the rattle compiler.

    tools/gzip/check-specs.py [ANTT-CHECK-OPTION...]

As tools/check-specs.py, and with the specs of rattle/examples/zlib's `format` and `lemmas` mounted, which say what a
deflate stream is. Passing means "antt accepts them", and never "proved": of the contracts in src/, only the names that they
take from the specs are looked up, in a second project.
"""
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import paths  # noqa: E402

root = pathlib.Path(__file__).resolve().parents[2]
rattle = paths.RATTLE_REPO / "rattle"
cache = os.environ.get("ANTT_CACHE_DIR")
if not cache or not os.path.isabs(cache):
    sys.exit("set ANTT_CACHE_DIR to an absolute folder of your own (docs/WORKING.md)")
work = pathlib.Path(cache).parent / "specs-projects"

base = rattle / "logic/generated"
generated = json.loads((base / "antt-project.json").read_text())
extensions = generated.get("native-extensions", ["nat"])
mounts = {name: str((base / path).resolve()) for name, path in generated.get("mounts", {}).items()}
mounts[generated["name"]] = str(base)


def lay_out(name, project, source, below):
    """A project with a copy of these specs, since antt follows no links to folders."""
    folder = work / name
    shutil.rmtree(folder, ignore_errors=True)
    shutil.copytree(source, folder / "src")
    (folder / "antt-project.json").write_text(json.dumps({
        "name": project, "mounts": {**mounts, **below, f"Rattle.{name}": "."}, "native-extensions": extensions}, indent=2))
    return str(folder)


example = rattle / "examples/zlib"
below = {"Rattle.core": str(work / "core")}
core = work / "core"
shutil.rmtree(core, ignore_errors=True)
shutil.copytree(rattle / "library/core/specs", core / "src/specs", ignore=shutil.ignore_patterns("Invariants.antt", "*.later"))
(core / "src/specs/Lib.antt").rename(core / "src/specs.antt")
(core / "src/Lib.antt").write_text("pub mod specs\n")
(core / "antt-project.json").write_text(json.dumps({"name": "DiamondbackCore", "mounts": {**mounts, "Rattle.core": "."}, "native-extensions": extensions}))

# `format` as a whole, since its specs use the tables of its source. The compiler would generate `types`.
folder = work / "format"
shutil.rmtree(folder, ignore_errors=True)
shutil.copytree(example / "format/specs", folder / "src/specs")
(folder / "src/specs/Lib.antt").rename(folder / "src/specs.antt")
(folder / "src/Lib.antt").write_text("pub mod types\npub mod specs\n")
statics = re.findall(r"static (\w+): \[usize; \d+\] = \[([^\]]*)\]", (example / "format/src/tables.rt").read_text())
assert len(statics) == 5
(folder / "src/types.antt").write_text("from Prim.Native.Nat use ℕ\nfrom std.List use List, [], ◌∷◌\n" + "".join(
    f"\nabbrev pub tables-{name} : List ℕ\ntables-{name} = [ {', '.join(re.findall(r'[0-9]+', values))} ]\n" for name, values in statics))
(folder / "antt-project.json").write_text(json.dumps({
    "name": "ZlibFormat", "mounts": {**mounts, **below, "Rattle.format": "."}, "native-extensions": extensions}, indent=2))
below["Rattle.format"] = str(folder)
below["Rattle.lemmas.specs"] = lay_out("lemmas.specs", "ZlibLemmas", example / "lemmas/specs", dict(below))

# Of `common`, what doesn't need more of its generated types than the error.
folder = work / "common"
shutil.rmtree(folder, ignore_errors=True)
(folder / "src/specs").mkdir(parents=True)
for name in ("Claims", "Lists", "Symbols"):
    shutil.copy(example / f"common/specs/{name}.antt", folder / "src/specs")
(folder / "src/specs.antt").write_text("pub mod Claims\npub mod Lists\npub mod Symbols\n")
(folder / "src/types.antt").write_text("pub data Error : Type 0 where\n  Invalid : Error\n  TooSmall : Error\n")
(folder / "src/Lib.antt").write_text("pub mod types\npub mod specs\n")
(folder / "antt-project.json").write_text(json.dumps({
    "name": "ZlibCommon", "mounts": {**mounts, **below, "Rattle.common": "."}, "native-extensions": extensions}, indent=2))
below["Rattle.common"] = str(folder)
own = lay_out("gzip.specs", "DiamondbackGzipSpecs", root / "crates/gzip/specs", below)
sources = "".join(path.read_text() for path in sorted((root / "crates/gzip/src").glob("*.rt")))
names = sorted(set(re.findall(r"\bspecs\.([\w-]+\??)", sources)))
user = work / "names"
shutil.rmtree(user, ignore_errors=True)
(user / "src").mkdir(parents=True)
(user / "src/Lib.antt").write_text("from Rattle.gzip.specs use\n    " + ",\n    ".join(names) + "\n")
(user / "antt-project.json").write_text(json.dumps({
    "name": "DiamondbackGzipNames", "mounts": {**mounts, **below, "Rattle.gzip.specs": own}, "native-extensions": extensions}, indent=2))
antt = [*paths.GENTLY, str(rattle / "build/cargo/release/antt"), "check"]
for folder in (own, user):
    if status := subprocess.run([*antt, *sys.argv[1:], "src"], cwd=folder).returncode:
        sys.exit(status)
print(f"the contracts take {len(names)} names from the specs, and all are there")
