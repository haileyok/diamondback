#!/usr/bin/env python3
"""Proves a crate with the whole Rattle compiler, without Bazel, and says for each function how far it is.

    tools/rattle/prove.py CRATE [FUNCTION..] [--final] [--compiler FILE] [--minutes N] [--jobs N] [--out FOLDER]

With no FUNCTION it tries the whole crate. A FUNCTION is what the lists call it, such as `digits-write`: `write` in the module `digits`, and
`parse-impl-Parser-a-key` for a method. Then only those are proved, what they call is taken at its word, and the goals are printed in full.

    proved        antt accepted a proof of all that its contract says, in a trial
    by trait      its clause stands in a trait of the library, and the impl's ghosts, which the list names, say what that means here
    no contract   it has no clause but `requires`, so nothing is said of what it does; it is only safe, and total if it or the crate says so
    refused       goals are left, or no proof can be generated. What is left to show is under it
    out of time   antt's own limit of steps or memory, or --minutes, or the memory that a process may have here
    not shown     an error elsewhere, such as in proofs/Lib.antt, kept antt from saying anything of it

`derive` writes functions too. They are proved with the others, and are counted apart. A closure counts as a part of the function around it.

It is a trial: the proofs aren't linked, and nothing is written. **--final** runs the steps that count, `theorem` and `typing`, once all is proved.
Only after that is a library proved, and a program needs a verdict as well.

The last line is for scripts, with status 0 for `proved` and `trial`, 1 for `open`, and 2 for `broken`, where the tool can't tell:

    verdict: WORD crate=NAME functions=N proved=N by_trait=N no_contract=N refused=N out_of_time=N not_shown=N derived=N derived_open=N

What all crates share lies in $DIAMONDBACK_WORK/proving, or $PROVING: the checked logic, the standard library's contracts, and six slots, which keep all
who prove at once to 6 processes and 40 GB. The first run with a compiler makes those, and the others wait for it.
"""

import argparse
import concurrent.futures
import contextlib
import copy
import fcntl
import hashlib
import json
import os
import pathlib
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import threading
import time

HERE = pathlib.Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent), str(HERE.parent / "clauses")]
from compile import OURS, RATTLE, in_order  # noqa: E402
import paths  # noqa: E402
import source  # noqa: E402

SCRATCH = paths.WORK
SHARED = pathlib.Path(os.environ.get("PROVING", SCRATCH / "proving"))
# antt gives one task up to 8 GB. All slots together are 40 GB, and a whole crate's theorem takes two.
# On a machine that does nothing else less may stay free: PROVE_LEAST_FREE_GB.
SLOTS, SLOT_GB, LEAST_FREE_GB = 6, 6.6, float(os.environ.get("PROVE_LEAST_FREE_GB", 25))
THREADS = 4
# The compiler prints no more errors than this, and then only counts.
MOST_ERRORS = 100
MOST_ROUNDS = 8
MALLOC = {"GLIBC_TUNABLES": "glibc.malloc.top_pad=67108864:glibc.malloc.hugetlb=1:glibc.malloc.tcache_count=1000"}


FIRST_LIB = """from RattleGenerated.Prelude use ThisTarget
mod proofs ⦃this_target : ThisTarget⦄ where

pub from Rattle.core.specs.Lemmas.Auto use auto as default_tactic
"""


class Broken(Exception):
    """The tool can't tell. The text says why."""


# ---- The machine


def free_gb():
    return int(re.search(r"MemAvailable:\s+(\d+)", pathlib.Path("/proc/meminfo").read_text())[1]) / 1e6


@contextlib.contextmanager
def locked(path, told=None):
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path, "a") as file:
        try:
            fcntl.flock(file, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            if told:
                print(told, flush=True)
            fcntl.flock(file, fcntl.LOCK_EX)
        yield


@contextlib.contextmanager
def slots(count):
    """Some of the six that everyone shares. One process at a time collects its own, so two can't wait for each other."""
    held = []
    try:
        with locked(SHARED / "slots/queue"):
            while len(held) < count or free_gb() < LEAST_FREE_GB + SLOT_GB * count:
                for number in range(SLOTS):
                    if len(held) == count or number in [it[0] for it in held]:
                        continue
                    file = open(SHARED / f"slots/{number}", "a")
                    try:
                        fcntl.flock(file, fcntl.LOCK_EX | fcntl.LOCK_NB)
                        held.append((number, file))
                    except BlockingIOError:
                        file.close()
                if len(held) < count or free_gb() < LEAST_FREE_GB + SLOT_GB * count:
                    time.sleep(1)
        yield
    finally:
        for _, file in held:
            file.close()


class Ran:
    def __init__(self, text, status, stopped, seconds, peak):
        self.text, self.status, self.stopped, self.seconds, self.peak = text, status, stopped, seconds, peak


def run(command, log, minutes, count):
    """Runs a step in `count` slots. `stopped` says why, if this had to end it."""
    with slots(count):
        limit, started, peak, stopped = SLOT_GB * count, time.time(), 0, None
        with open(log, "w") as out:
            process = subprocess.Popen(["setpriv", "--pdeathsig", "KILL", *paths.GENTLY, *map(str, command)], cwd=OURS, stdout=out, stderr=subprocess.STDOUT, env={**os.environ, **MALLOC})
            while process.poll() is None:
                try:
                    peak = max(peak, int(re.search(r"VmRSS:\s+(\d+)", pathlib.Path(f"/proc/{process.pid}/status").read_text())[1]) / 1e6)
                except (OSError, TypeError):
                    pass  # it has just ended
                if peak > limit:
                    stopped = f"more than {limit:.0f} GB of memory"
                elif time.time() - started > minutes * 60:
                    stopped = f"more than {minutes:g} minutes"
                if stopped:
                    process.kill()
                    process.wait()
                    break
                time.sleep(0.2)
    return Ran(pathlib.Path(log).read_text(errors="replace"), process.returncode, stopped, time.time() - started, peak)


# ---- The steps


class Prover:
    def __init__(self, options):
        self.options = options
        self.compiler = pathlib.Path(options.compiler or paths.COMPILER).resolve()
        if not self.compiler.exists():
            raise Broken(f"there is no compiler: {self.compiler}")
        self.id = self.source_hash()
        self.shared = SHARED / self.id
        self.out = pathlib.Path(options.out or SCRATCH / OURS.name / "proved").resolve() / self.id
        self.out.mkdir(parents=True, exist_ok=True)
        self.logic_words, self.broken, self.has_told = [], set(), False
        self.stood_for = {}  # each file that stands in for one of proofs/, and that one

    def source_hash(self):
        """What the compiler puts in each of its files. It is the same for each stage of the bootstrap, so what one has made the next can read."""
        with tempfile.TemporaryDirectory() as folder:
            root, output = pathlib.Path(folder) / "lib.rt", pathlib.Path(folder) / "it"
            root.write_text("")
            subprocess.run([self.compiler, "interface", "--crate-name", "it", "--output", output, root], check=False)
            found = re.match(rb"rattle ([0-9a-f]{16}) ", output.read_bytes()) if output.exists() else None
        if not found:
            raise Broken(f"{self.compiler} doesn't say which compiler it is")
        return found[1].decode()

    def step(self, name, step, words, reads, folder, library=(), output=None, count=1, minutes=None, beside=()):
        """Runs a step unless its output was made from the same files. A failure raises Broken, with the step's words."""
        output = output or folder / f"{name}.{step}"
        command = [self.compiler, step, "--crate-name", name, *(["--library-crates", ",".join(library)] if library else []), "--output", output, *words]
        digest = hashlib.sha256((self.id + self.unplaced("\0".join(map(str, command[1:])))).encode())
        for path in reads:
            digest.update(self.unplaced(str(path)).encode() + b"\0" + hashlib.sha256(pathlib.Path(path).read_bytes()).digest())
        stamp = output.with_name(output.name + ".made-from")
        if stamp.exists() and stamp.read_text() == digest.hexdigest() and output.exists() and all(output.with_name(output.name + it).exists() for it in beside):
            return output
        stamp.unlink(missing_ok=True)
        if output.is_file():
            output.unlink()  # so that a step that writes nothing can't pass for one that did
        # antt trusts the cache beside an output, so it stays only as long as the logic does, whose hash is in the folder's name.
        log = folder / f"{name}.{step}.log"
        ran = run(command, log, minutes or self.options.minutes, count)
        if ran.stopped:
            raise Broken(f"{name}: the {step} step took {ran.stopped}")
        if ran.status or not output.exists():
            raise StepFailed(name, step, ran, log)
        stamp.write_text(digest.hexdigest())
        print(f"{name}: {step} in {ran.seconds:.0f} s, {ran.peak:.1f} GB", flush=True)
        return output

    def unplaced(self, text):
        """Without the folders, so that what is made stays good in a copy, and for another checkout's prove.py."""
        for folder, name in ((self.shared, "SHARED"), (self.out, "OUT"), (OURS, "OURS")):
            text = text.replace(str(folder), name)
        return text

    def logic(self):
        """Has the logic checked once for this compiler, and says how the other steps name it."""
        table = SHARED / "call-table/src"
        if not table.exists():
            # The bootstrap writes it from the x86 model, and starts by deleting it. The compiler refuses one that differs from its own.
            shutil.copytree(RATTLE / "build/call-table/src", table.with_name("new"), dirs_exist_ok=True)
            table.with_name("new").rename(table)
        words, lines = [], []
        for name, folder in libraries(table):
            files = sorted((str(it.relative_to(folder)) for it in walk(folder)), key=str.encode)
            contents = b"".join((folder / it).read_bytes() + b"\0" for it in files)
            lines.append(" ".join([name, hashlib.sha256(struct.pack("<Q", len(contents)) + contents).hexdigest(), *files]))
            words += ["--logic", f"{name}={folder}"]
        hashes = self.shared / "logic.hashes"
        text = "\n".join(lines) + "\n"
        if not hashes.exists() or hashes.read_text() != text:
            shutil.rmtree(self.shared / "checked-logic", ignore_errors=True)  # its cache is of other files
            hashes.write_text(text)
        words = ["--logic-hashes", hashes, *words]
        checked = self.step("logic", "logic", [*words, "--threads", THREADS], [hashes], self.shared, output=self.shared / "checked-logic")
        self.logic_words = ["--checked-logic", checked, *words]

    def prepare(self, label):
        """All that the crate's own theorem reads."""
        self.crates, self.order = in_order([label])
        with locked(self.shared / "lock", "someone else is checking the logic and the library's contracts, which this needs too; waiting"):
            (self.shared / "library").mkdir(parents=True, exist_ok=True)
            self.logic()
            for it in self.order:
                if self.crates[it].is_library:
                    self.contracts(it)
        for it in self.order:
            if not self.crates[it].is_library:
                self.contracts(it)

    def folder(self, crate):
        return self.shared / "library" if crate.is_library else self.out

    def file(self, crate, step):
        return self.folder(crate) / f"{crate.name}.{step}"

    def below(self, label):
        """The crates below one, each after those that it needs."""
        return [it for it in in_order([label])[1] if it != label]

    def given(self, label):
        crate, words = self.crates[label], []
        for need in crate.needs:
            words += ["--interface", self.file(self.crates[need], "rti")]
        if attribute(crate, "const_eval"):
            for need in crate.needs:
                words += ["--codegen-interface", self.file(self.crates[need], "rtc")]
        return words

    def contracts_below(self, label):
        """Those of its direct dependencies and of the whole library, which no crate passes on."""
        crate = self.crates[label]
        return [self.file(self.crates[it], "contracts") for it in self.below(label) if it in crate.needs or self.crates[it].is_library]

    def contracts(self, label):
        crate = self.crates[label]
        folder, sources = self.folder(crate), sources_of(crate)
        interfaces = [word for need in crate.needs for option, kind in (("--interface", "rti"), ("--codegen-interface", "rtc")) for word in (option, self.file(self.crates[need], kind))]
        self.step(
            crate.name, "interface", ["--codegen-output", self.file(crate, "rtc"), *interfaces, crate.root],
            [*sources, *interfaces[1::2]], folder, library=[crate.name] if crate.is_library else [], output=self.file(crate, "rti"),
        )
        below = [self.crates[it].name for it in self.below(label) if self.crates[it].is_library]
        given, specs = self.given(label), self.specs(crate)
        contracts = self.contracts_below(label)
        words = [*self.logic_words, *depth(crate), "--threads", THREADS, *given, *each("--contracts", contracts), *named("--antt", specs), "--untracked", crate.root]
        reads = [*sources, *specs.values(), *given[1::2], *contracts, *(pathlib.Path(f"{it}.below") for it in contracts)]
        large = 2 if attribute(crate, "large") else 1
        self.step(crate.name, "contracts", words, reads, folder, library=[*below, *([crate.name] if crate.is_library else [])], count=large, beside=(".below", ".layouts", ".records"))

    def specs(self, crate):
        """What the contracts step reads, by the names that it has for them."""
        found, folder = {}, crate.path / "specs"
        for it in walk(folder):
            found[str(it.relative_to(folder))] = it
        if (crate.path / "lemmas").is_dir():
            for it in walk(crate.path / "lemmas"):
                found["Lemmas/" + str(it.relative_to(crate.path / "lemmas"))] = it
        for it in [crate.path / "proofs/Impls.antt", *walk(crate.path / "proofs/Impls")]:
            if it.exists():
                found["../" + str(it.relative_to(crate.path))] = it
        self.take_in_later(crate, found)
        return found

    def take_in_later(self, crate, found):
        """`X.antt.later` waited for a compiler that can check it. It counts as X.antt here, and tools/check-clauses.py does the same."""
        later = {str(it.relative_to(crate.path / "specs")).removesuffix(".later"): it for it in sorted((crate.path / "specs").rglob("*.antt.later"))}
        found.update(later)
        if "Types.antt" not in later or "Lib.antt" in later:
            return
        text = found["Lib.antt"].read_text()
        if re.search(r"^pub mod Types\b", text, re.M):
            return
        cycle = re.search(rf"\bRattle\.{crate.name}\.specs use", later["Types.antt"].read_text())
        head, last, rest = text.rpartition("pub mod ")
        line, _, rest = rest.partition("\n")
        text = f"{head}{last}{line}\npub mod Types\n" + ("" if cycle else f"pub from Rattle.{crate.name}.specs.Types use *\n") + rest
        lib = self.folder(crate) / f"{crate.name}.specs-Lib.antt"
        if not lib.exists() or lib.read_text() != text:
            lib.write_text(text)
        found["Lib.antt"] = lib

    def functions(self, crate, label):
        """The compiler's own list of the crate's functions, and what the source says of each."""
        interfaces = [word for need in crate.needs for option, kind in (("--interface", "rti"), ("--codegen-interface", "rtc")) for word in (option, self.file(self.crates[need], kind))]
        sources = sources_of(crate)
        mir = self.step(crate.name, "mir", [*interfaces, crate.root], [*sources, *interfaces[1::2]], self.out)
        found = functions(crate, names_in(mir.read_bytes()))
        for it in found:
            if it.outside and it.outside[1] and self.library_says(it.outside[0], it.name.rpartition("-")[2]):
                it.by_trait = f"{it.outside[0]} with {', '.join(it.outside[1])}"
        return found

    def library_says(self, trait, method):
        """Whether the library's traits of this name have a clause at this method that says what it does. Without ghosts of the impl it may still say nothing."""
        cache = self.shared / "traits.json"
        if not hasattr(self, "traits"):
            if not cache.exists():
                self.shared.mkdir(parents=True, exist_ok=True)
                said = {}
                for name in ("core", "alloc", "std"):
                    for it in source.Crate(name, RATTLE / "library" / name, lambda _: None).of_kind("trait"):
                        for one in (one for one in it.items if one.kind == "fn"):
                            says = any(clause.keyword == "ensures" for clause in one.clauses)
                            said[f"{it.name}::{one.name}"] = says and said.get(f"{it.name}::{one.name}", True)
                new = cache.with_name(f"traits.{os.getpid()}")
                new.write_text(json.dumps(said, indent=0, sort_keys=True))
                new.rename(cache)
            self.traits = json.loads(cache.read_text())
        return self.traits.get(f"{trait}::{method}", False)

    def theorem_words(self, label, broken=()):
        """`broken` has the answers to leave out, each as its file and its name."""
        crate = self.crates[label]
        proofs = {str(it.relative_to(crate.path / "proofs")): it for it in walk(crate.path / "proofs")}
        if "Lib.antt" not in proofs and not self.options.final:
            # Without a default tactic every goal is open, however simple.
            print(f"{crate.name} has no proofs/Lib.antt, so this one stands in for it:\n\n{FIRST_LIB}", flush=True) if not self.has_told else None
            self.has_told = True
            proofs["Lib.antt"] = self.out / f"{crate.name}.first-Lib.antt"
            proofs["Lib.antt"].write_text(FIRST_LIB)
        for name in {it for it, _ in broken}:
            text = without(proofs[name].read_text(), {answer for file, answer in broken if file == name})
            proofs[name] = self.out / f"{crate.name}.without-{hashlib.sha256((name + text).encode()).hexdigest()[:12]}.antt"
            # Runs beside this one may be reading the same file.
            new = proofs[name].with_suffix(f".{threading.get_ident()}")
            new.write_text(text)
            new.rename(proofs[name])
            self.stood_for[proofs[name]] = crate.path / "proofs" / name
        for impls in [it for it in proofs if it == "Impls.antt" or it.startswith("Impls/")]:
            del proofs[impls]  # its contracts have them
        unproved = [word for it in listed(crate, "unproved") for word in ("--unproved-module", it)]
        return [
            *self.logic_words, *depth(crate), *self.given(label), *each("--contracts", [*self.contracts_below(label), self.file(crate, "contracts")]),
            *unproved, *named("--antt", proofs), "--untracked", crate.root,
        ]

    def trial(self, label, only, name, count, minutes, by_name):
        """A trial of the whole crate, or of these functions alone.

        One answer that doesn't fit ends the whole step, whomever it is for. So its function is refused, and the step runs again without it.
        """
        crate = self.crates[label]
        words = ["--trial", "--threads", THREADS, *each("--records", [f"{self.file(self.crates[it], 'contracts')}.records" for it in self.below(label)])]
        for it in only:
            words += ["--only", it]
        if only:
            words.append("--no-callees")
        output, log = self.out / f"{crate.name}.{name}", self.out / f"{crate.name}.{name}.log"
        while True:
            broken = frozenset(self.broken)  # as it is now: the runs beside this one add to it
            ran = run([self.compiler, "theorem", "--crate-name", crate.name, "--output", output, *words, *self.theorem_words(label, broken)], log, minutes, count)
            for stand_in, original in list(self.stood_for.items()):
                ran.text = ran.text.replace(str(stand_in), str(original))
            found = set()
            for error in errors_in(ran.text)[0] if ran.status and not ran.stopped else ():
                for file, answer in answers_at(crate, error):
                    function = by_name.get(max((it for it in by_name if f"{answer}-".startswith(f"{it}-")), key=len, default=None))
                    if function:
                        found.add((file, answer))
                        function.status = "refused"
                        what = "is for a goal that the function doesn't have" if answer.endswith("-goal") else "doesn't fit"
                        about = copy.copy(error)
                        # A record without the field that is asked for may be written out in front of that, over more than is shown here.
                        missing = re.search(r"^ +(has no field `[^`]+`)", error.text, re.M)
                        about.left = [f"its answer {answer.removesuffix('-goal')} {what} ({error.path}:{error.line}): {f'{missing[1]}: ' if missing else ''}{error.message}"]
                        if about.left not in [it.left for it in function.left]:
                            function.left.append(about)
            if found <= broken:
                return ran, log
            self.broken |= found


class StepFailed(Broken):
    def __init__(self, name, step, ran, log):
        super().__init__(f"{name}: the {step} step failed, exit {ran.status}. All of it is in {log}\n{shorten(ran.text, 40)}")


def libraries(table):
    """The logic's libraries and their folders, in the order of bazel/BUILD.bazel."""
    rules, own = (RATTLE / "bazel/BUILD.bazel").read_text(), (RATTLE / "antt/BUILD.bazel").read_text()
    for logic in ("compiler_logic", "stated_logic", "logic"):
        block = re.search(rf'^logic\(\n    name = "{logic}",.*?^\)', rules, re.S | re.M)
        for label, name in re.findall(r'"//([^"]+)": "(\w+)"', block[0]):
            if label.startswith("antt:"):
                yield name, RATTLE / "antt" / re.search(rf'name = "{label[5:]}",\s*folder = "([^"]+)"', own)[1] / "src"
            else:
                yield name, table if label == "logic/linux/table" else RATTLE / label / "src"


def sources_of(crate):
    """All below src/, since `include_str!` takes in files of any kind.

    The library's own results are shared by all checkouts, whose versions of this file may differ. They have to agree on what those were made from, or each
    makes them anew under the others' feet. Nobody edits the library, so for it the list stays what it was.
    """
    return sorted(it for it in (crate.path / "src").rglob("*.r[ts]" if crate.is_library else "*") if it.is_file())


def walk(folder):
    """The .antt files below a folder, through links."""
    return sorted(pathlib.Path(at) / it for at, _, files in os.walk(folder, followlinks=True) for it in files if it.endswith(".antt"))


ANSWER = re.compile(r"(?:pub )?(?!(?:pub|from|use|mod|open|abbrev|ruleset|where|unfolding)\b|--)(\S+)")


def definitions(lines):
    """Where each definition starts, with its name, or with None for a line that ends the one above it. Those of an unnamed module in the file are two spaces further in."""
    is_inside = False
    for at, line in enumerate(lines):
        # A bracket at the start of a line closes one of the definition above it, and an `unfolding` line belongs to the signature there.
        if re.match(r"(?!unfolding )[^\s)\]}]", line):
            is_inside = line.startswith("mod _")
        elif is_inside and re.match(r"  (?!unfolding )[^\s)\]}]", line):
            line = line[2:]
        else:
            continue
        found = ANSWER.match(line)
        yield at, found and found[1]


def answers_at(crate, error):
    """The definitions of proofs/ that an error is about, each with its file. Only one that names goals which `needs` hasn't is about more than one."""
    folder = f"crates/{crate.path.name}/proofs/"
    if not error.path or not error.path.startswith(folder) or error.path.endswith("Invariants.antt"):
        return []
    file = error.path.removeprefix(folder)
    if re.match(r"module `\S+\.crate\.needs` has no `(\S+-goal)`", error.message):
        return [(file, it) for it in re.findall(r"`(\S+-goal)`", re.sub(r"\(did you mean [^)]*\)", "", error.message))]
    lines = (OURS / error.path).read_text().split("\n")[: error.line]
    return [(file, next((name for _, name in reversed(list(definitions(lines))) if name), ""))]


def without(text, names):
    """The file with these definitions as empty lines, so that the others stay where they are. A name that ends in `-goal` is one that `needs` hasn't, so its answer
    goes, and its place in the `use` line."""
    for name in {it for it in names if it.endswith("-goal")}:
        text = USE_GOALS.sub(lambda it: without_item(it, name), text)  # noqa: B023
    names = names | {it.removesuffix("-goal") for it in names}
    lines, is_out = text.split("\n"), False
    starts = dict(definitions(lines))
    for at in range(len(lines)):
        is_out = starts[at] in names if at in starts else is_out
        lines[at] = "" if is_out else lines[at]
    return "\n".join(lines)


# `from Rattle.CRATE.crate.needs use a-goal, b-goal`, to its last line. The names may start on the line below.
USE_GOALS = re.compile(r"^from \S+\.crate\.needs use((?:[ \t]*\n)?(?:[ \t]+[^\n]*\n?)+)", re.M)


def without_item(statement, name):
    """The statement without this name, on as many lines as before."""
    items = statement[1].split(",")
    left = [it for it in items if it.strip() != name]
    if len(left) == len(items):
        return statement[0]
    lines = statement[0].count("\n")
    kept = f"from {statement[0].split()[1]} use{','.join(left).rstrip()}" if any(it.strip() for it in left) else ""
    return kept + "\n" * (lines - kept.count("\n"))


def each(option, values):
    return [word for it in values for word in (option, it)]


def named(option, files):
    return [word for name, path in files.items() for word in (option, f"{name}={path}")]


def build_text(crate):
    return re.sub(r"#.*", "", (crate.path / "BUILD.bazel").read_text())


def attribute(crate, name):
    return bool(re.search(rf"\b{name} = True\b", build_text(crate)))


def listed(crate, name):
    found = re.search(rf"\b{name} = \[(.*?)\]", build_text(crate), re.S)
    return re.findall(r'"([^"]+)"', found[1]) if found else []


def depth(crate):
    found = re.search(r"\bneeds_type_depth = (\d+)", build_text(crate))
    return ["--max-type-depth", found[1]] if found else []


# ---- Which functions there are


def names_in(file):
    """The paths of the functions and constants in a file of MIR: a header, and a list of (id, name, length, body)."""

    def compact(at):
        return (file[at], at + 1) if file[at] < 255 else (struct.unpack_from("<I", file, at + 1)[0], at + 5)

    try:
        at = file.index(b"\n") + 1
        at += 8 + struct.unpack_from("<Q", file, at)[0] + 12  # the versions, the type depth and an id
        count, at = compact(at)
        found = []
        for _ in range(count):
            length, at = compact(at + 8)
            found.append(file[at : at + length].decode())
            at += length
            at += 4 + struct.unpack_from("<I", file, at)[0]
    except (IndexError, ValueError, struct.error):
        raise Broken("this compiler writes MIR in another form than this tool reads") from None
    return found


class Function:
    def __init__(self, path):
        self.path = path
        self.name = path.partition("::")[2].replace("::", "-")  # as the prover calls it
        if path.endswith("::uses"):
            self.name += "-item-1"
        self.item, self.file, self.is_derived, self.status, self.left = None, None, False, None, []
        self.by_trait = None  # the library's trait whose clause this function meets, and what the impl says of it

    @property
    def place(self):
        return f"src/{self.file}:{self.item.line}" if self.item else ""

    @property
    def has_contract(self):
        """`requires` says only what it needs, and nothing of what it does."""
        return any(it.keyword != "requires" for it in self.clauses)


def functions(crate, paths):
    """The functions that someone wrote or derived, without constants. Closures belong to the function around them."""
    read = source.Crate(crate.name, crate.path, lambda _: None)
    found = []
    for path in paths:
        parts = path.split("::")
        if any(it.startswith("closure-") for it in parts) or re.fullmatch(r"[A-Z][A-Z0-9_]*|promoted-\d+|constant-value", parts[-1]):
            continue
        function = Function(path)
        function.item, clauses, trait = written(read, parts[1:])
        # `Type::impl-Trait` is how the compiler calls what `derive` writes, and `impl-Trait-for-Type` is written by hand.
        function.is_derived = function.item is None and any(re.fullmatch(r"impl-\w+", it) for it in parts[2:-1])
        if function.item:
            function.file = function.item.module.file.relative_to(crate.path / "src")
        function.clauses, function.trait = clauses, trait
        function.outside = outside(function.item, read) if function.item and not clauses else None
        function.is_total = bool(function.item) and any(it.strip() == "total" for it in function.item.attributes)
        found.append(function)
    return found


def outside(item, read):
    """The trait that the function's impl is of, if it isn't one of the crate's, and the ghosts that the impl gives it."""
    impl = next((it for it in item.module.all if it.kind == "impl" and it.trait and item in it.items), None)
    if not impl or (trait := impl.trait[1][-1][0]) in {it.name for it in read.of_kind("trait")}:
        return None
    lines = item.module.file.read_text().split("\n")
    return trait, re.findall(r"^\s*ghost (\w+)\b[^\n]*=", "\n".join(lines[impl.line - 1 : item.line]), re.M)


def written(read, parts):
    """The source of the function with this path: its item, its clauses, and its trait if those are that one's."""
    *around, name = parts
    module, at = read.root, 0
    while at < len(around) and isinstance(module.types.get(around[at]), source.Module):
        module, at = module.types[around[at]], at + 1
    rest = around[at:]
    if not rest:
        item = module.values.get(name)
        return (item, item.clauses, None) if item and item.kind == "fn" else (None, [], None)
    words = set(re.split(r"\W+", rest[-1])) - {"impl", "for", ""}
    best = None
    # `impl-Type`, `impl-Trait-for-Type`, and `impl-Trait` for what `derive` writes, which has no source, though another type's impl may look like it
    for impl in (it for it in module.all if it.kind == "impl" and bool(it.trait) == ("-for-" in rest[-1])):
        item = next((it for it in impl.items if it.kind == "fn" and it.name == name), None)
        header = set(re.findall(r"\w+", f"{impl.own} {impl.trait or ''}")) - {"path", "None", "tuple", "ref"}
        if item and rest[-1].startswith("impl-") and words & header:
            fit = (len(words & header) - len(header - words), item, impl)
            best = max(best, fit, key=lambda it: it[0]) if best else fit
    if best is None:
        return None, [], None
    _, item, impl = best
    if not impl.trait:
        return item, item.clauses, None
    trait = re.findall(r"\w+", str(impl.trait))[1]
    of_trait = next((it for it in read.of_kind("trait") if it.name == trait), None)
    clauses = next((it.clauses for it in of_trait.items if it.kind == "fn" and it.name == name), []) if of_trait else []
    return item, clauses, trait


# ---- What the compiler says


class Said:
    """One error: what it is about, and what is left to show."""

    def __init__(self, text):
        lines = text.rstrip().split("\n")
        self.text, self.message = text.rstrip(), lines[0].removeprefix("error: ")
        at = re.search(r"^ *--> (\S+?):(\d+):(\d+)$", text, re.M)
        self.path, self.line = (at[1].removeprefix(f"{OURS}/"), int(at[2])) if at else (None, 0)
        self.name, self.kind, self.left = None, "other", []
        goals = re.match(r"`(\S+)` has goals that (?:proofs/ doesn't answer|its tactic doesn't prove)", self.message)
        by_hand = re.search(r"prove the function as `(\S+)-by_hand`", text)
        bug = re.match(r"compiler bug: the proof generated for `(\S+)` doesn't check", self.message)
        if goals:
            self.name, self.kind = goals[1], "goals"
            # A closure's goals get its name before theirs, or its `returns` would look like that of the function around it.
            inside = goals[1].removeprefix(base(goals[1])).removeprefix("-")
            self.left = [f"{inside}-{it}" if inside else it for it in re.findall(r"^    goal (.*)$", text, re.M)]
        elif bug:
            self.name, self.kind = bug[1], "goals"
            self.left = ["the compiler's own proof doesn't check: " + (re.findall(r"antt says: (.*)", text) or [""])[0]]
        elif by_hand:
            self.name = by_hand[1]
            self.kind = "limit" if "exceeds antt's step or memory limit" in self.message or "nests too deeply for antt" in self.message else "goals"
            self.left = [self.message]
        elif about := re.match(r"`(\S+)` is recursive and has to end", self.message):
            self.name, self.kind, self.left = about[1], "goals", [self.message]


def errors_in(text):
    """Each error, and whether the compiler left some out."""
    said = [Said(it) for it in re.split(r"^(?=error: |found \d+ errors?$)", text, flags=re.M) if it.startswith("error: ")]
    counted = re.search(r"^found (\d+) errors?$", text, re.M)
    return said, bool(counted) and int(counted[1]) > min(len(said), MOST_ERRORS)


def base(name):
    """A closure's goals are the function's around it, and so are those of an `async fn`'s future."""
    return re.split(r"-(?:closure-\d+|\{)", name)[0]


def judge(ran, wanted, by_name):
    """Marks what a run says of the wanted functions, and returns the errors that aren't a function's.

    They are only `proved` if the run was fine, or if all its errors are about functions that aren't among them: `--only` takes each name that starts
    like one of theirs. While some of them are refused, the rest has no answer yet, and has to be tried again without those.
    """
    chosen, wanted = wanted, [it for it in wanted if it.status is None]
    if ran.status == 0:
        for it in wanted:
            it.status = "proved"
        return []
    said, is_cut = errors_in(ran.text)
    if not said:
        raise Broken(f"the theorem step ended with exit {ran.status} and no error that this tool can read:\n{shorten(ran.text, 30)}")
    others, is_refusing = [], False
    for error in said:
        function = by_name.get(base(error.name)) if error.name else None
        if function is None:
            others.append(error)
            continue
        is_refusing |= function in chosen
        if function in wanted:
            function.status = "out of time" if error.kind == "limit" else "refused"
        if error.text not in [it.text for it in function.left]:
            function.left.append(error)
    if not others and not is_cut and not is_refusing:
        for it in wanted:
            it.status = "proved"
    return others


def add_new(others, more):
    others.extend(it for it in more if it.text not in [other.text for other in others])


WIDTH = 240  # what is shown of a line of an error; `--width`


def shorten(text, most):
    lines = [it[:WIDTH] for it in text.strip().split("\n")]
    goals = [it[1] for it in map(re.compile(r"    goal ([^,:\s]+)").match, lines[most:]) if it]
    more = f".. and {len(lines) - most} more lines" + (f", with the goals {', '.join(goals)}" if goals else "")
    return "\n".join(lines[:most] + ([more] if len(lines) > most else []))


# ---- The course of a run


def prove_all(prover, label, everything, options):
    """Tries the whole crate, and then again what is left without those that were refused, until all of a run passes."""
    crate = prover.crates[label]
    by_name, others, only = {it.name: it for it in everything}, [], []
    # The step proves only as much of such a module as others use, and doesn't say what that was.
    left_out = tuple(f"{it.replace('::', '-')}-" for it in listed(crate, "unproved"))
    rest = [it for it in everything if not (left_out and it.name.startswith(left_out))]
    for number in range(1, MOST_ROUNDS + 1):
        ran, log = prover.trial(label, only, "theorem" if number == 1 else "rest", 2, options.minutes, by_name)
        ended = f", stopped after {ran.stopped}" if ran.stopped else ""
        print(f"{crate.name}: a trial of {len(rest)} functions in {ran.seconds:.0f} s, {ran.peak:.1f} GB{ended}", flush=True)
        if ran.stopped:
            one_by_one(prover, label, rest, by_name, options, others)
            break
        # Only the first round speaks of constants and statics: `--only` takes functions.
        add_new(others, judge(ran, rest, by_name))
        before, rest = len(rest), [it for it in rest if it.status is None]
        # A constant's or a static's error hides what became of the functions, and the next round doesn't have it.
        if not rest or (len(rest) == before and not (number == 1 and any(it.name for it in others))):
            break
        only = [it.name for it in rest]
    for it in everything:
        it.status = it.status or "not shown"
    return others, prover.out / f"{crate.name}.theorem.log"


def one_by_one(prover, label, wanted, by_name, options, others):
    print(f"{prover.crates[label].name}: {len(wanted)} functions one by one, {options.jobs} at once, with up to {options.each_minutes:g} minutes for each", flush=True)
    guard = threading.Lock()

    def try_one(function):
        ran, _ = prover.trial(label, [function.name], f"only-{function.name}", 1, options.each_minutes, by_name)
        with guard:
            if ran.stopped:
                function.status, function.left = "out of time", [Said(f"error: it took {ran.stopped}")]
                function.left[0].left = [f"it took {ran.stopped}"]
            else:
                add_new(others, judge(ran, [function], by_name))

    with concurrent.futures.ThreadPoolExecutor(options.jobs) as pool:
        for it in [pool.submit(try_one, it) for it in wanted]:
            it.result()
    other = "--final does" if options.functions == [] else "a trial of the whole crate does"
    print(f"{prover.crates[label].name}: constants and statics weren't checked, and what these functions take from them was taken as given; {other}")


def report(crate, everything, others, log, full):
    """Short, unless someone asked about single functions."""
    own, derived = [it for it in everything if not it.is_derived], [it for it in everything if it.is_derived]

    def kind(it):
        return it.status if it.status != "proved" or it.has_contract else "by trait" if it.by_trait else "no contract"

    groups = {word: [it for it in own if kind(it) == word] for word in ("proved", "by trait", "no contract", "refused", "out of time", "not shown")}
    for word in ("proved", "by trait", "no contract"):
        if groups[word]:
            print(f"\n{word} ({len(groups[word])}):")
            line = " "
            for it in groups[word]:
                note = f" ({it.by_trait})" if word == "by trait" else " (total)" if it.is_total and word == "no contract" else ""
                if len(line) + len(it.name) + len(note) > 150:
                    print(line)
                    line = " "
                line += f" {it.name}{note}"
            print(line)
    for word in ("refused", "out of time"):
        for it in [*groups[word], *(it for it in derived if it.status == word)]:
            print(f"\n{word}: {it.name}  {it.place or '(derived)'}{'' if it.has_contract or it.by_trait or it.is_derived else '  (it has no contract)'}")
            for error in it.left:
                if full:
                    print("".join(f"    {it[:220]}\n" for it in error.left if it.startswith("its answer ")) + shorten(error.text, 150))
                    continue
                for left in error.left[:4]:
                    print(f"    {left[:220]}")
                if len(error.left) > 4:
                    print(f"    .. and {len(error.left) - 4} more: {', '.join(re.split('[,: ]', left)[0] for left in error.left[4:])}")
                if not error.left:
                    print(f"    {error.message[:220]}")
    if groups["not shown"]:
        print(f"\nnot shown ({len(groups['not shown'])}), as antt stopped at the errors below: {' '.join(it.name for it in groups['not shown'][:30])}")
    if open_ones := [it for it in derived if it.status != "proved"]:
        print(f"\nderived and not proved: {' '.join(it.name for it in open_ones)}")
    for error in others[: None if full else 8]:
        print("\n" + (shorten(error.text, 60) if full else f"{error.path or crate.name}{':' + str(error.line) if error.line else ''}: {error.message[:300]}"))
    if len(others) > 8 and not full:
        print(f".. and {len(others) - 8} more errors")
    if not full and (groups["refused"] or others):
        print(f"\nAll of what the compiler says: {log}\nOne function: tools/rattle/prove.py {crate.name} FUNCTION")
    return groups, derived


def counts(groups, derived, others):
    numbers = {"functions": sum(map(len, groups.values())), **{word.replace(" ", "_"): len(its) for word, its in groups.items()}}
    return {**numbers, "derived": len(derived), "derived_open": sum(it.status != "proved" for it in derived), "other_errors": len(others)}


def finish(prover, label):
    """The two steps that count for a library, with nothing of the trial's in them."""
    crate = prover.crates[label]
    if re.search(r"\bproved = False\b", build_text(crate)):
        raise Broken(f"{crate.name}'s BUILD.bazel says `proved = False`")
    words, proofs = prover.theorem_words(label), walk(crate.path / "proofs")
    sources = sources_of(crate)
    below = [prover.file(prover.crates[it], "contracts") for it in prover.below(label)]
    contracts = prover.file(crate, "contracts")
    untyped = prover.step(crate.name, "theorem", ["--threads", THREADS, *words], [*sources, *proofs, *below, contracts], prover.out, count=2, output=prover.out / f"{crate.name}.final-theorem")
    layouts = [pathlib.Path(f"{it}.layouts") for it in below]
    prover.step(crate.name, "typing", [*prover.logic_words, *each("--contracts", below), "--threads", THREADS, untyped], [untyped, *below, *layouts], prover.out)
    for name in listed(crate, "unproved"):
        print(f"{crate.name}: BUILD.bazel leaves the module {name} unproved, so the crate doesn't count as proved")
    return not listed(crate, "unproved")


def main():
    global WIDTH
    words = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    words.add_argument("crate")
    words.add_argument("functions", nargs="*")
    words.add_argument("--final", action="store_true")
    words.add_argument("--compiler")
    words.add_argument("--out")
    words.add_argument("--minutes", type=float, default=30, help="for a step of the whole crate (30)")
    words.add_argument("--each-minutes", type=float, default=5, help="for one function, if the whole crate took too long (5)")
    words.add_argument("--jobs", type=int, default=3, help="functions at once, then (3)")
    words.add_argument("--width", type=int, default=WIDTH, help=f"how much of a line of an error is shown ({WIDTH})")
    options = words.parse_args()
    WIDTH = options.width
    word, numbers = "broken", {}
    try:
        if options.final and options.functions:
            raise Broken("--final is for a whole crate")
        label = f"//crates/{options.crate}"
        prover = Prover(options)
        prover.prepare(label)
        crate = prover.crates[label]
        with locked(prover.out / f"{crate.name}.lock", f"another run is proving {crate.name} in {prover.out}; waiting"):
            everything = prover.functions(crate, label)
            wanted, others = everything, []
            if options.functions:
                known = {it.name: it for it in everything}
                if missing := [it for it in options.functions if it not in known]:
                    near = [it for it in known if any(one in it for one in missing)]
                    raise Broken(f"{crate.name} has no {', '.join(missing)}{'; there is ' + ', '.join(near[:12]) if near else ''}")
                wanted = [known[it] for it in options.functions]
                one_by_one(prover, label, wanted, known, options, others)
                for it in wanted:
                    it.status = it.status or "not shown"
                log = prover.out
            else:
                others, log = prove_all(prover, label, everything, options)
            groups, derived = report(crate, wanted, others, log, bool(options.functions))
            numbers = counts(groups, derived, others)
            is_open = any(it.status != "proved" for it in wanted) or others
            word = "open" if is_open else "trial"
            if options.final and not is_open:
                word = "proved" if finish(prover, label) else "open"
    except Broken as problem:
        print(f"\n{problem}")
        word = "broken"
    print(f"\nverdict: {word} crate={options.crate}" + "".join(f" {name}={count}" for name, count in numbers.items()))
    return {"proved": 0, "trial": 0, "open": 1, "broken": 2}[word]


if __name__ == "__main__":
    sys.exit(main())
