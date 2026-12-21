#!/usr/bin/env python3
"""Makes the program `diamondback` out of proofs: an executable that the compiler gives only with a theorem about its machine code.

    tools/rattle/verdict.py [--out FOLDER] [--compiler FILE] [--minutes N] [--fresh] [--contracts | --theorems]

What the theorem says of it is in docs/MEMORY-SAFETY.md, and what it rests on. In short: it never does anything undefined, so it never reads or writes memory
that isn't its own. It may stop with a panic.

It takes the copy that safety.py proves: each crate in proved.txt whole, and every other one with checks at run time and with nothing said of it. For each crate
below the program, Rattle's own library with the others, it runs the steps `contracts`, `theorem` and `typing`, and then `verdict`, which links the theorems,
checks the whole and compiles what was proved at -O3. That is what a proved build with Bazel does (bazel/proofs.bzl), without Bazel. Nothing here is a trial.

A step runs again only if something that it reads has changed. antt trusts the files that it finds in its cache, and Rattle's threat model names stale ones as its first
known hole, so each step here begins with an empty cache, as under Bazel. **What counts is a run from nothing:** --fresh, with PROVING an empty folder, as the checked
logic and the contracts of Rattle's library are shared with prove.py otherwise.

The program is OUT/diamondback, and OUT/diamondback.verdict says from what it was made. **--theorems** stops before the verdict: then every crate is proved, and there is no program.
**--contracts** stops before the proofs, after two minutes or less. It's for a merge: it shows that the compiler takes the copy as code of its own, which `compile.py --checked --check` doesn't look at. It proves
nothing. What is left to prove is for safety.py.
The last line is for scripts, with status 0 only for `proved`, `theorems` or `contracts`:

    verdict: proved program=OUT/diamondback sha256=.. crates=N axioms=N
"""

import argparse
import hashlib
import pathlib
import shutil
import struct
import subprocess
import sys

import checked
import compile
import prove
from prove import THREADS, attribute, each

PROGRAM = "//crates/diamondback"
# What the last step may take, as one of prove.py's shared slots. It waits until there is as much, and 25 GB beside it. For our 33 crates it took 3.1 GB.
VERDICT_GB = 12


class Whole(prove.Prover):
    def __init__(self, options):
        super().__init__(options)
        self.library = self.out / "library-theorems"
        self.library.mkdir(exist_ok=True)
        self.bodies = self.out / "bodies"
        self.bodies.mkdir(exist_ok=True)

    def step(self, name, step, words, reads, folder, library=(), output=None, **rest):
        """Like prove.py's, but as Bazel has it: only a crate in Rattle's library/ is the standard library's, and may declare what it likes. And no step finds a cache."""
        output = output or folder / f"{name}.{step}"
        if output.is_relative_to(self.out):
            shutil.rmtree(f"{output}.cache", ignore_errors=True)
        # The program has these names in the texts of its panics. As every step runs in OURS, they can go without its folder, and the program is the same wherever it is made.
        words = [str(it).removeprefix(f"{prove.OURS}/") for it in words]
        return super().step(name, step, words, reads, folder, [it for it in library if (prove.RATTLE / "library" / it).is_dir()], output, **rest)

    def folder(self, crate):
        """The shared one only for what prove.py makes in the same way."""
        return self.shared / "library" if crate.path.parent == prove.RATTLE / "library" else self.out

    def place(self, crate):
        return self.library if crate.is_library else self.out

    def theorem(self, label):
        """The file that the verdict links for a crate."""
        crate, folder = self.crates[label], self.place(self.crates[label])
        name, library, is_sliced = crate.name, [crate.name] if crate.is_library else [], attribute(crate, "sliced")
        words, proofs = self.theorem_words(label), prove.walk(crate.path / "proofs")
        sources = prove.sources_of(crate)
        below = [self.file(self.crates[it], "contracts") for it in self.below(label)]
        untyped = self.step(
            name, "theorem", ["--threads", THREADS, *(["--sliced"] if is_sliced else []), *words], [*sources, *proofs, *below, self.file(crate, "contracts")],
            folder, library=library, count=2, output=folder / f"{name}.untyped",
        )
        if is_sliced:
            return untyped  # the verdict types what it takes of it
        layouts = [pathlib.Path(f"{it}.layouts") for it in below]
        return self.step(name, "typing", [*self.logic_words, *each("--contracts", below), "--threads", THREADS, untyped], [untyped, *below, *layouts], folder, library=library, output=folder / f"{name}.typed")

    def hints(self, label):
        """A crate's bodies. They guide the optimizer, and the theorem holds whatever is in them."""
        crate = self.crates[label]
        words = [word for need in crate.needs for option, kind in (("--interface", "rti"), ("--codegen-interface", "rtc")) for word in (option, self.file(self.crates[need], kind))]
        sources = prove.sources_of(crate)
        return self.step(crate.name, "bodies", [*words, crate.root], [*sources, *words[1::2]], self.bodies, library=[crate.name] if crate.is_library else [])

    def theorems(self):
        """Of all crates, in the order in which a verdict links them."""
        self.prepare(PROGRAM)
        # Ours first, as they are what may have changed.
        made = {label: self.theorem(label) for label in sorted(self.order, key=lambda it: self.crates[it].is_library)}
        return [made[label] for label in self.order]

    def linux(self):
        """A verdict also reads the proofs about its platform (bazel/BUILD.bazel, `linux_logic`). They are checked on top of a copy of the logic. Says how to name all."""
        name, folder = "RattleLinuxHost", prove.RATTLE / "logic/linux/host/src"
        files = sorted((str(it.relative_to(folder)) for it in prove.walk(folder)), key=str.encode)
        contents = b"".join((folder / it).read_bytes() + b"\0" for it in files)
        line = " ".join([name, hashlib.sha256(struct.pack("<Q", len(contents)) + contents).hexdigest(), *files])
        below, hashes, checked = self.shared / "checked-logic", self.out / "linux.hashes", self.out / "checked-linux-logic"
        text = (self.shared / "logic.hashes").read_text() + line + "\n"
        if not hashes.exists() or hashes.read_text() != text:
            shutil.rmtree(checked, ignore_errors=True)
            shutil.copytree(below, checked)
            hashes.write_text(text)
        libraries = [*self.logic_words[self.logic_words.index("--logic") :], "--logic", f"{name}={folder}"]
        words = ["--logic-hashes", hashes, *libraries]
        return ["--checked-logic", self.step("linux", "logic", [*words, "--threads", THREADS], [hashes], self.out, output=checked), *words]

    def verdict(self, theorems):
        bodies = [self.hints(label) for label in self.order]
        logic = self.linux()
        prove.SLOT_GB = VERDICT_GB
        program = self.step(
            self.crates[PROGRAM].name, "verdict", [*logic, "--threads", THREADS, "-O3", *each("--bodies", bodies), *theorems],
            [*theorems, *bodies], self.out,
        )
        return program, (self.out / f"{self.crates[PROGRAM].name}.verdict.log").read_text()


def main():
    words = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    words.add_argument("--out", default=str(prove.SCRATCH / "verdict"))
    words.add_argument("--compiler")
    words.add_argument("--minutes", type=float, default=120, help="for one step (120)")
    words.add_argument("--fresh", action="store_true")
    words.add_argument("--theorems", action="store_true")
    words.add_argument("--contracts", action="store_true")
    words.add_argument("--commit", help="for the note beside the program, if this isn't run in a checkout")
    options = words.parse_args()
    out = pathlib.Path(options.out).resolve()
    if options.fresh:
        shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True, exist_ok=True)
    commit = options.commit or subprocess.run(["git", "-C", compile.OURS, "describe", "--always", "--dirty", "--abbrev=40"], capture_output=True, text=True).stdout.strip()
    whole = checked.to_prove(compile.OURS, out / "source")
    print(f"with their own contracts: {', '.join(sorted(whole)) or 'none'}; every other crate of ours has checks at run time", flush=True)
    compile.OURS = prove.OURS = out / "source"
    options.out, options.final = str(out / "steps"), True
    program, note = out / "diamondback", out / "diamondback.verdict"
    for it in (program, note):
        it.unlink(missing_ok=True)  # what is there after a run that failed would be an earlier one's
    try:
        prover = Whole(options)
        if options.contracts:
            prover.prepare(PROGRAM)
            print(f"\nverdict: contracts crates={len(prover.order)}")
            return 0
        theorems = prover.theorems()
        if options.theorems:
            print(f"\nverdict: theorems crates={len(theorems)}")
            return 0
        made, said = prover.verdict(theorems)
    except prove.Broken as problem:
        print(f"\n{problem}\n\nverdict: none")
        return 1
    shutil.copy(made, program)
    program.chmod(0o755)
    digest, axioms = hashlib.sha256(program.read_bytes()).hexdigest(), said.count("axiom")
    print(f"\nthe compiler said: {said.strip() or 'nothing, so there is no axiom'}")
    note.write_text(f"commit {commit}\ncompiler {hashlib.sha256(prover.compiler.read_bytes()).hexdigest()}\nprogram {digest}\nwhole {' '.join(sorted(whole))}\n{said}")
    print(f"\nverdict: proved program={program} sha256={digest} crates={len(prover.order)} axioms={axioms}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
