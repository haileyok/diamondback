#!/usr/bin/env python3
"""Compiles our crates with a Rattle compiler, without Bazel and without any proof.

    tools/rattle/compile.py COMPILER [--out FOLDER] [--check] [--link] [--optimize dev|3] [--checked] [--jobs N] CRATE...

COMPILER is `rattle`, or the bootstrap's first one (build/stage1/bootstrap), which has no optimizer and no prover but takes the same language.
CRATE is a folder of crates/, or `all`. The crates below it, and the standard library, are compiled first.

--check stops at each crate's interface and MIR: the names, types and borrows are checked, and no code is written. A crate's errors
don't stop those that don't need it. --link makes an executable of a crate with a main.rt.

--optimize 3 makes the code of a release and needs a compiler with an optimizer, which `rattle` is: the whole server takes less than a minute with it. Without it the code is
the baseline's, several times slower.

Nothing that this makes has a theorem. Modules with `#![dialect(Rust)]` check bounds and overflow at run time and panic. Plain ones don't: Rattle leaves
those to the proofs, so a mistake that would be a panic under rustc can overwrite memory there. Run it only where that can do no harm.

--checked compiles a copy in which each of our modules is in the Rust dialect, but for those that proved.txt names. There a bad index, an overflow and a division by zero
end the process. The copy is OUT/checked/source, what it makes is in OUT/checked, and the source isn't touched. It says what stayed without checks.
Two things aren't checked in it either: what a function `requires`, and `unsafe`. That goes for the standard library and the other crates of Rattle's own that ours use, such as
gzip's `inflate`: they stay as they are, since they come with proofs, but those take it for granted that a caller keeps each `requires`.

RATTLE_REPO names the checkout with library/. It is only read. What has the hash of its inputs isn't compiled again.
"""

import argparse
import concurrent.futures
import hashlib
import pathlib
import re
import subprocess
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import paths  # noqa: E402

OURS = paths.ROOT
RATTLE = paths.RATTLE_REPO / "rattle"
LIBRARY = "core,os,access,heap,global,alloc,std"


class Crate:
    def __init__(self, label):
        self.is_library = label.startswith("@rattle//")
        self.path = (RATTLE if self.is_library else OURS) / label.split("//")[1]
        self.name = self.path.name
        build = self.path / "BUILD.bazel"
        if not build.exists():
            raise SystemExit(f"{build} isn't there")
        text = re.sub(r"#.*", "", build.read_text())
        deps = re.search(r"\bdeps = \[(.*?)\]", text, re.S)
        labels = re.findall(r'"([^"]+)"', deps[1]) if deps else []
        # Inside of the compiler's repository, //library/x is @rattle//library/x.
        self.needs = ["@rattle" + it if self.is_library and it.startswith("//") else it for it in labels]
        if self.path != RATTLE / "library/core":
            self.needs.insert(0, "@rattle//library/core")
        roots = [self.path / "src" / it for it in ("lib.rt", "main.rt") if (self.path / "src" / it).exists()]
        if len(roots) != 1:
            raise SystemExit(f"{self.path} has {len(roots)} roots")
        self.root = roots[0]
        self.is_program = self.root.name == "main.rt"


def in_order(labels):
    """Each crate after those that it needs."""
    crates, order = {}, []

    def visit(label):
        if label in crates:
            return
        crates[label] = Crate(label)
        for need in crates[label].needs:
            visit(need)
        order.append(label)

    for label in labels:
        visit(label)
    return crates, order


class Compiler:
    def __init__(self, options):
        self.options = options
        self.compiler = pathlib.Path(options.compiler).resolve()
        self.out = pathlib.Path(options.out).resolve()
        self.out.mkdir(parents=True, exist_ok=True)
        self.id = hashlib.sha256(self.compiler.read_bytes()).hexdigest()

    def step(self, crate, step, words, extension=None):
        output = self.out / f"{crate.name}.{extension or step}"
        command = [str(self.compiler), step, "--library-crates", LIBRARY, "--crate-name", crate.name, "--output", str(output), *map(str, words)]
        digest = hashlib.sha256((self.id + "\0".join(command).replace(str(self.out), "OUT")).encode())  # so a copied folder is as good as the first
        for path in [*sorted(it for it in crate.path.rglob("*") if it.is_file()), *(pathlib.Path(it) for it in map(str, words) if it.startswith(str(self.out)))]:
            digest.update(path.name.encode() + b"\0" + hashlib.sha256(path.read_bytes()).digest())
        stamp = output.with_name(output.name + ".made-from")
        if output.exists() and stamp.exists() and stamp.read_text() == digest.hexdigest():
            return "", 0
        stamp.unlink(missing_ok=True)
        ran = subprocess.run([*paths.GENTLY, *command], cwd=OURS, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace")
        (self.out / f"{crate.name}.{extension or step}.log").write_text(ran.stdout)
        if ran.returncode == 0 and output.exists():
            stamp.write_text(digest.hexdigest())
        return ran.stdout, ran.returncode or (0 if output.exists() else 1)

    def crate(self, crates, label):
        """The crate's first step that fails, with what it printed."""
        crate = crates[label]
        given = []
        for need in crate.needs:
            given += ["--interface", self.out / f"{crates[need].name}.interface"]
            given += ["--codegen-interface", self.out / f"{crates[need].name}.codegen-interface"]
        steps = [("interface", [])]
        steps.append(("codegen-interface", []))
        # The interface step doesn't look into every body. A library's bodies are the compiler's own business.
        steps.append(("mir", []) if self.options.check and not crate.is_library else None)
        optimize = self.options.optimize
        steps.append(None if self.options.check else ("bodies", []) if optimize else ("object", ["--baseline"]))
        for one in steps:
            if one is None:
                continue
            step, options = one
            text, status = self.step(crate, step, [*options, *given, crate.root])
            if status:
                return step, text, status
        if optimize and not self.options.check:
            # It may inline any function below it, so it reads the bodies of every crate below, its own first.
            below = [self.out / f"{crates[it].name}.bodies" for it in in_order([label])[1] if it != label]
            text, status = self.step(crate, "object", [*(["-O3"] if optimize == "3" else []), self.out / f"{crate.name}.bodies", *below])
            if status:
                return "object", text, status
        return None


def main():
    global OURS
    words = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    words.add_argument("compiler")
    words.add_argument("crates", nargs="+")
    words.add_argument("--out", default=str(paths.WORK / "compiled"), help="$DIAMONDBACK_WORK/compiled")
    words.add_argument("--check", action="store_true")
    words.add_argument("--link", action="store_true")
    words.add_argument("--optimize", choices=["dev", "3"], help="with an optimizer: a dev build, or -O3")
    words.add_argument("--checked", action="store_true", help="with checks of indices and overflow in all that isn't proved")
    words.add_argument("--jobs", type=int, default=6)
    options = words.parse_args()
    names = options.crates
    if names == ["all"]:
        names = sorted(it.parent.name for it in (OURS / "crates").glob("*/BUILD.bazel"))
    if options.checked:
        import checked  # it needs more of tools/, which a copy with only this file and paths.py doesn't have

        if found := checked.exposed(OURS, checked.proved()):
            raise SystemExit("proved.txt names what others can reach, and nothing here proves that they keep to what it asks for:\n  " + "\n  ".join(found))
        options.out = pathlib.Path(options.out).resolve() / "checked"
        plain = checked.copy(OURS, options.out / "source", checked.proved())
        OURS = options.out / "source"
        print(f"checked: indices and overflow are checked at run time in every module of ours{', but not in ' + ', '.join(plain) if plain else ''}")
    chosen = [f"//crates/{name}" for name in names]
    crates, order = in_order(chosen)
    if options.checked:
        print(f"         and not in Rattle's own crates, whose proofs trust their callers: {', '.join(crates[it].name for it in order if crates[it].is_library)}")
    compiler = Compiler(options)

    failed, waiting = {}, {}
    with concurrent.futures.ThreadPoolExecutor(options.jobs) as pool:

        def run(label):
            for need in crates[label].needs:
                waiting[need].result()
            broken = [crates[need].name for need in crates[label].needs if need in failed]
            if broken:
                failed[label] = None
                return f"-      {crates[label].name}: not tried, as {', '.join(broken)} failed"
            fault = compiler.crate(crates, label)
            if fault is None:
                return f"ok     {crates[label].name}"
            failed[label] = fault
            step, text, status = fault
            errors = len(re.findall(r"^error", text, re.M))
            return f"FAILED {crates[label].name}: {step}, exit {status}, {errors} errors, see {compiler.out}/{crates[label].name}.{step}.log"

        # One thread for each crate would wait for others, so they are given in order: whatever a crate needs has a thread before it.
        for label in order:
            waiting[label] = pool.submit(run, label)
        for label in order:
            print(waiting[label].result(), flush=True)

    if options.link and not failed:
        for label in chosen:
            if not crates[label].is_program:
                continue
            below = in_order([label])[1]
            text, status = compiler.step(crates[label], "link", ["--unproved", *(compiler.out / f"{crates[it].name}.object" for it in below)])
            print(f"{'ok    ' if not status else 'FAILED'} {crates[label].name}: link{'' if not status else ', see ' + str(compiler.out) + '/' + crates[label].name + '.link.log'}")
            if status:
                return 1
            (compiler.out / f"{crates[label].name}.link").chmod(0o755)
            print(f"       {compiler.out / crates[label].name}.link, {'with' if options.checked else 'WITHOUT'} those checks at run time")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
