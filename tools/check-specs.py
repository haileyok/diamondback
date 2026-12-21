#!/usr/bin/env python3
"""Checks a crate's specs/ and lemmas/ with antt alone, without the rattle compiler.

    tools/check-specs.py CRATE [--holes] [ANTT-CHECK-OPTION...]

It mounts what a clause can see: std, native, RattleGenerated.Prelude and the specs of the crates below this one, under the
names that Bazel gives them. It can't check anything that imports Rattle.CRATE.types or .crate, which the compiler generates,
nor proofs/. So passing here means "antt accepts the specs", and never "proved".

It refuses two things that antt accepts here and the compiler doesn't, also in the crates below: specs that name a crate which
BUILD.bazel doesn't declare, and a file that the module above it doesn't enter. A file X.antt.later is X.antt for the
compiler. So a module has to be in Lib.antt and in Lib.antt.later, if there is one.

This can't mount crates of Rattle's own beside its library, such as those of its zlib, on which gzip's specs build: they need types
that the compiler generates. A crate that names some is left to its own tool, tools/gzip/check-specs.py for gzip, if it has one.

The exit status: 0 for accepted, 1 for refused, 3 if antt hit a limit, and 2 if nothing was checked for want of such a tool.
"""
import json, shutil, os, pathlib, re, subprocess, sys

import paths

root = paths.ROOT
rattle = paths.RATTLE_REPO / "rattle"
antt = rattle / "build/cargo/release/antt"

if len(sys.argv) < 2 or sys.argv[1].startswith("-"):
    sys.exit(__doc__)
crate, options = sys.argv[1], sys.argv[2:]
if "--holes" in options:
    options[options.index("--holes")] = "--allow-holes"
cache = os.environ.get("ANTT_CACHE_DIR")
if not cache or not os.path.isabs(cache):
    sys.exit("set ANTT_CACHE_DIR to an absolute folder of your own (docs/WORKING.md)")

work = pathlib.Path(cache).parent / "specs-projects"

def project(name):
    """A project folder for one crate's specs, whose src is a link to them."""
    specs = root / "crates" / name / "specs"
    if not (specs / "Lib.antt").is_file():
        return None
    folder = work / name
    folder.mkdir(parents=True, exist_ok=True)
    link = folder / "src"
    if link.is_symlink():
        link.unlink()
    elif link.exists():
        shutil.rmtree(link)
    # The compiler has specs/Impls.antt as `crate.impls`, a module beside `specs`. Its contracts step checks it, and this can't.
    if (specs / "Impls.antt").exists():
        out = shutil.ignore_patterns("Impls.antt", "Impls")
        shutil.copytree(specs, link, copy_function=os.symlink, ignore=lambda folder, names: out(folder, names) if folder == str(specs) else ())
        print(f"{name}: specs/Impls.antt isn't checked here; tools/rattle/prove.py {name} does")
    else:
        link.symlink_to(specs)
    return folder

generated = json.loads((rattle / "logic/generated/antt-project.json").read_text())
base = rattle / "logic/generated"
mounts = {n: str((base / p).resolve()) for n, p in generated.get("mounts", {}).items()}
mounts[generated["name"]] = str(base)
mounts["text"] = str(rattle.parent / "antt/lib/native-text")
for name, folder in {"Assertions": "assertions", "Denotation": "semantics/denotation", "Descriptions": "descriptions", "Guarantees": "guarantees",
        "Ieee": "semantics/ieee", "Integers": "semantics/integers", "Language": "semantics/language", "LinuxInputs": "linux/inputs",
        "LinuxSignatures": "linux/signatures", "Machine": "semantics/machine", "Ownership": "ownership", "Specs": "specs", "Triples": "triples"}.items():
    mounts.setdefault("Rattle" + name, str(rattle / "logic" / folder))

def lay_out_library(name):
    """The specs of core or std as `Rattle.core.specs`, but for the files about types that only the compiler generates."""
    source, folder = rattle / "library" / name / "specs", work / name
    shutil.rmtree(folder, ignore_errors=True)
    shutil.copytree(source, folder / "src/specs", ignore=shutil.ignore_patterns("Invariants.antt", "*.later"))
    (folder / "src/specs/Lib.antt").rename(folder / "src/specs.antt")
    (folder / "src/Lib.antt").write_text("pub mod specs\n")
    (folder / "antt-project.json").write_text(json.dumps({"name": "Diamondback" + name.capitalize(), "mounts": {**mounts, f"Rattle.{name}": "."},
        "native-extensions": generated.get("native-extensions", ["nat"])}, indent=2))
    return folder

def imported(name):
    """The crates of ours whose specs this one's import."""
    text = "\n".join(f.read_text() for f in (root / "crates" / name / "specs").rglob("*.antt"))
    return {c for c in re.findall(r"\bRattle\.(\w+)\.specs\b", text) if c != name and (root / "crates" / c).is_dir()}

def needs(name):
    """The labels that the crate's BUILD.bazel declares, by the name that each has in a `use` line."""
    text = re.sub(r"#.*", "", (root / "crates" / name / "BUILD.bazel").read_text())
    deps = re.search(r"\bdeps = \[(.*?)\]", text, re.S)
    return {label.rsplit("/", 1)[1]: label for label in (re.findall(r'"([^"]+)"', deps[1]) if deps else [])}

def not_mounted(name):
    """Crates of Rattle's own that the specs name, but for its library."""
    text = "\n".join(f.read_text() for f in (root / "crates" / name / "specs").rglob("*.antt"))
    named = set(re.findall(r"^(?:pub )?(?:from|use) Rattle\.(\w+)\.specs\b", text, re.M))
    return {label for other, label in needs(name).items() if other in named and label.startswith("@rattle//") and not label.startswith("@rattle//library/")}

def undeclared(name):
    """Where the specs name another crate that isn't among the `deps` of this one."""
    declared = {name, "core", *needs(name)}
    for file in sorted((root / "crates" / name / "specs").rglob("*.antt*")):
        for at, line in enumerate(file.read_text().split("\n"), 1):
            for other in sorted(set(re.findall(r"\bRattle\.([a-z]\w*)", line.split("--")[0])) - declared):
                yield f"{file.relative_to(root)}:{at}: names Rattle.{other}, which crates/{name}/BUILD.bazel doesn't declare"

def not_entered(name):
    """Files that the module above them doesn't enter, as antt reads the specs here and as the compiler is given them."""
    specs = root / "crates" / name / "specs"
    here = {str(it.relative_to(specs)): it for it in specs.rglob("*.antt")}
    later = {str(it.relative_to(specs)).removesuffix(".later"): it for it in specs.rglob("*.antt.later")}
    for files in (here, {**here, **later}):
        for module, file in sorted(files.items()):
            parts = pathlib.PurePath(module).with_suffix("").parts
            # prove.py enters Types.antt.later itself if there is no Lib.antt.later. Impls.antt is a module beside `specs`.
            if parts == ("Lib",) or parts[0] == "Impls" or (parts == ("Types",) and "Lib.antt" not in later):
                continue
            above = files.get("/".join(parts[:-1]) + ".antt" if parts[1:] else "Lib.antt")
            if above is None or not re.search(rf"^(pub )?mod {parts[-1]}\b", above.read_text(), re.M):
                yield f"{file.relative_to(root)}: isn't entered in {above.relative_to(root) if above else 'any module: the one above it has no file'}"

faults, unknown = [], set()

def lay_out(name, above=()):
    if name in above:
        sys.exit("specs import each other: " + " -> ".join([*above, name]))
    folder = project(name)
    if folder is None:
        sys.exit(f"crates/{name}/specs/Lib.antt doesn't exist")
    faults.extend(it for it in (*undeclared(name), *not_entered(name)) if it not in faults)
    unknown.update(not_mounted(name))
    below = {f"Rattle.{c}.specs": str(lay_out(c, (*above, name))) for c in sorted(imported(name))}
    # A project's own name has no dots, so its dotted name is a mount of itself.
    (folder / "antt-project.json").write_text(json.dumps({
        "name": "Diamondback" + name.capitalize() + "Specs",
        "mounts": {**mounts, **below, f"Rattle.{name}.specs": "."},
        "native-extensions": generated.get("native-extensions", ["nat"])}, indent=2))
    return folder

for name in ("core", "std"):
    mounts[f"Rattle.{name}"] = str(lay_out_library(name))
own = lay_out(crate)
command = [*paths.GENTLY, str(antt), "check", *options, "src"]
tool = root / "tools" / crate / "check-specs.py"
if unknown:
    print(f"{crate}: its specs name {', '.join(sorted(unknown))}, which this can't mount.", f"{tool.relative_to(root)} checks them:" if tool.exists() else
        f"NOT CHECKED, and that is no fault of theirs. tools/rattle/prove.py {crate} checks them", flush=True)
    code = subprocess.run([sys.executable, tool, *options], cwd=root).returncode if tool.exists() else 2
else:
    code = subprocess.run(command, cwd=own).returncode
for it in faults:
    print("error:", it, file=sys.stderr)
sys.exit(1 if faults else code)
