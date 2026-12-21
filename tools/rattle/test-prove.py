#!/usr/bin/env python3
"""Checks that prove.py never says more than the compiler did.

    tools/rattle/test-prove.py

A script stands in for the compiler: it writes empty files for the steps that this isn't about, and its `theorem` answers as each test tells it to, in
the words of the compiler's cli/rattle/src/sources.rs. The crate has the functions `a`, `b`, `b2` and `m` of a type, which have contracts, `needs` with
only a `requires`, `bare` with nothing, and a derived one.
"""

import os
import pathlib
import re
import struct
import subprocess
import sys
import tempfile

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

LIB = """#![total]
#[derive(Clone)]
pub struct Type;
impl Type {
    pub fn m(&self) -> u8
        ensures { result ≡ 1 }
    { 1 }
}
pub fn a() -> u8
    ensures { result ≡ 1 }
{ 1 }
pub fn b() -> u8
    ensures { result ≡ 1 }
{ 1 }
pub fn b2() -> u8
    ensures { result ≡ 1 }
{ 1 }
pub fn needs(it: u8)
    requires { it ≡ 1 }
{}
pub fn bare() {}
"""
PATHS = ["a", "a::closure-1", "a::closure-1::FnMut::call_mut", "b", "b2", "needs", "bare", "LIMIT", "Type::impl-Type::m", "Type::impl-Clone::clone"]

# What has its clause in a trait of the library: `clone` says with a ghost what that means here, and `fmt` doesn't.
BY_TRAIT = """pub struct Other;
impl Clone for Other {
    ghost is_clone = { λ value copy. copy ≡ value };
    fn clone(&self) -> Other { Other }
}
impl std::fmt::Debug for Other {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { Ok(()) }
}
"""
BY_TRAIT_PATHS = ["Other::impl-Clone-for-Other::clone", "Other::impl-Debug-for-Other::fmt"]

PROOFS = """from Rattle.tiny.crate.needs use a-returns-goal,
    b2-returns-goal
from Rattle.tiny.crate.needs use
    a-returns-then-goal, b2-returns-then-goal
mod proofs where

-- What b2 needs
pub b2-returns {l} : b2-returns-goal {l}
unfolding more
b2-returns known = elim known [
    omega
]

pub a-returns {l} : a-returns-goal {l}
a-returns known = lemma

lemma : 1 = 1
lemma = refl

mod _ {l} where
  pub b-returns : b-returns-goal {l}
  b-returns known =
      omega

  more : 1 = 1
  more = refl
"""

STAND_IN = r'''#!/usr/bin/env python3
import pathlib, sys, time
step, words = sys.argv[1], sys.argv[2:]
given = [value for option, value in zip(words, words[1:]) if option == "--only"]
output = pathlib.Path(words[words.index("--output") + 1])
def goal(name): return f"error: `{name}` has goals that proofs/ doesn't answer\n --> src/lib.rt:1:1\n  |\n 1 | x\n  | ^\n    goal ensures-1 at line 3 : result ≡ 1\n      -- no answer\n"
def by_hand(name, what): return f"error: no proof can be generated yet for {what}\n --> src/lib.rt:1:1\n  |\n  | prove the function as `{name}-by_hand` in proofs/\n"
lib = pathlib.Path(dict(it.split("=", 1) for option, it in zip(words, words[1:]) if option == "--antt" and it.startswith("Lib.antt"))["Lib.antt"]).absolute() if step == "theorem" else ""
answers = lib.read_text() if lib else ""
def missing(goal, *more): return f"error: module `Rattle.tiny.crate.needs` has no `{goal}` that can be named from here (did you mean `b-goal`?)" + (". Further on in this line, not found: " + ", ".join(f"`{it}` (did you mean `b-goal`?)" for it in more) if more else "") + f"\n --> {lib}:1:40\n  |\n"
def misfit(line): return f"error: expected type `1`\n --> {lib}:{line}:1\n  |\n"
other = "error: expected `)`\n --> proofs/Lib.antt:7:1\n  |\n"
def among(name): return not given or any(name.startswith(it) for it in given)
def say(errors, count=None):
    if errors: print("\n".join(errors) + f"\nfound {count or len(errors)} errors"); sys.exit(1)
if step == "theorem":
    exec(pathlib.Path("ANSWER").read_text())
    sys.exit(0)
output.mkdir(exist_ok=True) if step == "logic" else output.write_bytes(pathlib.Path("MIR").read_bytes() if step == "mir" else b"rattle 0123456789abcdef it\n")
for more in (".below", ".layouts", ".records") if step == "contracts" else ():
    pathlib.Path(f"{output}{more}").write_bytes(b"")
if "--codegen-output" in words: pathlib.Path(words[words.index("--codegen-output") + 1]).write_bytes(b"")
'''


def mir(paths):
    """The form that names_in reads."""
    compact = lambda it: bytes([it]) if it < 255 else b"\xff" + struct.pack("<I", it)  # noqa: E731
    entries = b"".join(struct.pack("<Q", 7) + compact(len(f"tiny::{it}")) + f"tiny::{it}".encode() + struct.pack("<I", 3) + b"abc" for it in paths)
    return b"rattle 0 MIR\n" + struct.pack("<Q", 2) + b"vv" + bytes(12) + compact(len(paths)) + entries + b"\0" * 9


# What the theorem step does, the words after CRATE, and what the last line then has to be, with what the text has to have in it.
CASES = {
    "all is fine": ("", "", "trial functions=6 proved=4 by_trait=0 no_contract=2 refused=0 out_of_time=0 not_shown=0 derived=1 derived_open=0 other_errors=0", ""),
    "one is refused, and the rest passes alone": (
        'say([goal("b")] if among("b") and not given else [])', "",
        "open functions=6 proved=3 by_trait=0 no_contract=2 refused=1", "goal ensures-1 at line 3 : result ≡ 1|ensures-1 at line 3 : result ≡ 1",
    ),
    "the refused one starts like another": (
        'say([goal("b2")] if among("b2") else [])', "", "open functions=6 proved=3 by_trait=0 no_contract=2 refused=1", "refused: b2",
    ),
    "one more is refused only when the first is gone": (
        'say([goal("b")] if not given else [goal("a")] if "a" in given else [])', "", "open functions=6 proved=2 by_trait=0 no_contract=2 refused=2", "refused: a",
    ),
    "an error in a file hides all": ("say([other])", "", "open functions=6 proved=0 by_trait=0 no_contract=0 refused=0 out_of_time=0 not_shown=6", "expected `)`"),
    "a file's error stays after a refusal": ('say([goal("a")] * (not given) + [other])', "", "open functions=6 proved=0 by_trait=0 no_contract=0 refused=1 out_of_time=0 not_shown=5", ""),
    "a constant's error is only in the first round, and stays": (
        'say([goal("a"), other] if not given else [])', "", "open functions=6 proved=3 by_trait=0 no_contract=2 refused=1 out_of_time=0 not_shown=0 derived=1 derived_open=0 other_errors=1", "expected `)`",
    ),
    "a constant is all that's wrong": (
        'say([goal("ORDER")] if not given else [])', "", "open functions=6 proved=4 by_trait=0 no_contract=2 refused=0 out_of_time=0 not_shown=0 derived=1 derived_open=0 other_errors=1", "ORDER",
    ),
    "a constant is wrong, and a function": (
        'say([goal("ORDER"), goal("a")] if not given else [goal("a")] if "a" in given else [])', "", "open functions=6 proved=3 by_trait=0 no_contract=2 refused=1 out_of_time=0 not_shown=0 derived=1 derived_open=0 other_errors=1", "ORDER",
    ),
    "one by one, nobody looks at the constants": (
        "time.sleep(60) if not given else None", "--minutes 0.02", "trial functions=6 proved=4", "weren't checked, and what these functions take from them was taken as given; --final does",
    ),
    "a closure's goals are its function's": ('say([goal("a-closure-1")] if among("a") else [])', "", "open functions=6 proved=3 by_trait=0 no_contract=2 refused=1", "refused: a  src/lib.rt:9\n    closure-1-ensures-1 at"),
    "an unknown name isn't dropped": ('say([goal("elsewhere")])', "", "open functions=6 proved=0 by_trait=0 no_contract=0 refused=0 out_of_time=0 not_shown=6", "elsewhere"),
    "one with no proof": ('say([by_hand("a", "a loop in a closure")] if among("a") else [])', "", "open functions=6 proved=3 by_trait=0 no_contract=2 refused=1", "a loop in a closure"),
    "one needs a size": (
        'say(["error: `a` is recursive and has to end, so it needs a size\\n --> src/lib.rt:1:1\\n"] if among("a") else [])', "",
        "open functions=6 proved=3 by_trait=0 no_contract=2 refused=1", "needs a size",
    ),
    "one is too large for antt": (
        'say([by_hand("a", "a function whose proof exceeds antt\'s step or memory limit; split it")] if among("a") else [])', "",
        "open functions=6 proved=3 by_trait=0 no_contract=2 refused=0 out_of_time=1", "out of time: a",
    ),
    "errors that weren't printed": ('say([goal("b2")], 150) if not given or "b" in given else None', "", "open functions=6 proved=0 by_trait=0 no_contract=0 refused=1 out_of_time=0 not_shown=5", ""),
    "a derived one is refused": ('say([goal("Type-impl-Clone-clone")] if among("Type-impl-Clone-clone") else [])', "", "open functions=6 proved=4 by_trait=0 no_contract=2 refused=0 out_of_time=0 not_shown=0 derived=1 derived_open=1", ""),
    "all takes too long, and then one does": (
        'time.sleep(60) if among("b2") and (not given or given == ["b2"]) else None', "--minutes 0.02 --each-minutes 0.02",
        "open functions=6 proved=3 by_trait=0 no_contract=2 refused=0 out_of_time=1", "it took more than 0.02 minutes",
    ),
    "an answer that doesn't fit is its function's, and the others pass without it": (
        'say([misfit(11)] if "b2-returns {" in answers else [goal("b2")] if among("b2") else [])', "", "open functions=6 proved=3 by_trait=0 no_contract=2 refused=1", "its answer b2-returns doesn't fit",
    ),
    "an answer in an unnamed module of the file is its function's too": (
        'say([misfit(23)] if "b-returns known" in answers else [other] if "omega" in answers.split("mod _")[1] or "more = refl" not in answers else [])', "",
        "open functions=6 proved=3 by_trait=0 no_contract=2 refused=1", "its answer b-returns doesn't fit",
    ),
    "a second broken answer shows only without the first": (
        'say([misfit(11)] if "b2-returns {" in answers else [misfit(15)] if "a-returns {" in answers else [])', "", "open functions=6 proved=2 by_trait=0 no_contract=2 refused=2", "its answer a-returns doesn't fit",
    ),
    "a lemma that doesn't fit is nobody's": ('say([misfit(18)])', "", "open functions=6 proved=0 by_trait=0 no_contract=0 refused=0 out_of_time=0 not_shown=6", "expected type"),
    "an answer to a goal that isn't there any more": (
        'say([missing("b2-returns-goal")] if "b2-returns-goal" in answers or "b2-returns {" in answers else [other] if "use a-returns-goal\\n" not in answers else [])', "",
        "open functions=6 proved=3 by_trait=0 no_contract=2 refused=1", "its answer b2-returns is for a goal that the function doesn't have",
    ),
    "answers to two goals that aren't there any more": (
        'say([missing("b2-returns-then-goal", "a-returns-then-goal")] if "then-goal" in answers else [])', "",
        "open functions=6 proved=2 by_trait=0 no_contract=2 refused=2", "its answer a-returns-then is for a goal that the function doesn't have",
    ),
    "nothing is left of an answer that is taken out": (
        'say([misfit(11)] if "b2-returns {" in answers else [other] if "]" in answers or "unfolding" in answers or "a-returns known" not in answers else [])', "",
        "open functions=6 proved=3 by_trait=0 no_contract=2 refused=1", "its answer b2-returns doesn't fit",
    ),
    "a derived one's reason": ('say([goal("Type-impl-Clone-clone")] if among("Type-impl-Clone-clone") else [])', "", "open functions=6 proved=4", "refused: Type-impl-Clone-clone  (derived)\n    ensures-1"),
    "a clause in the library's trait": ("", "", "trial functions=8 proved=4 by_trait=1 no_contract=3 refused=0", "Other-impl-Clone-for-Other-clone (Clone with is_clone)"),
    "one alone, with another's broken answer": ('say([misfit(11)] if "b2-returns {" in answers else [])', "a", "trial functions=1 proved=1", ""),
    "one alone, with a broken answer": ('say([misfit(11)] if "b2-returns {" in answers else [])', "b2", "open functions=1 proved=0 by_trait=0 no_contract=0 refused=1", "expected type"),
    "one alone": ("say([] if given == ['a'] else [other])", "a", "trial functions=1 proved=1", "taken as given; a trial of the whole crate does"),
    "one alone, refused": ('say([goal("b")])', "b", "open functions=1 proved=0 by_trait=0 no_contract=0 refused=1", "no answer"),
    "one alone, and another that starts like it": ('say([goal("b2")])', "b", "trial functions=1 proved=1", ""),
    "one that isn't there": ("", "bar", "broken", "there is bare"),
    "a crash": ("print('Segmentation fault'); sys.exit(139)", "", "broken", "exit 139"),
    "no such step": ("print(\"error: the bootstrap compiler doesn't have this step\"); sys.exit(1)", "", "open functions=6 proved=0", "doesn't have this step"),
    "the last steps": ("output.write_text('it') if '--trial' not in words else None", "--final", "proved functions=6 proved=4", ""),
    "the last step writes nothing, where it did before": ("pass", "--final", "broken", "theorem step failed"),
}


def main():
    with tempfile.TemporaryDirectory() as folder:
        folder = pathlib.Path(folder)
        crate = folder / "ours/crates/tiny"
        (crate / "src").mkdir(parents=True)
        (crate / "src/lib.rt").write_text(LIB)
        (crate / "BUILD.bazel").write_text('rattle_library(\n    name = "tiny",\n)\n')
        (crate / "proofs").mkdir()
        (crate / "proofs/Lib.antt").write_text(PROOFS)
        stand_in = folder / "stand-in"
        stand_in.write_text(STAND_IN.replace("ANSWER", str(folder / "answer")).replace("MIR", str(folder / "mir")))
        stand_in.chmod(0o755)

        def tool(*words):
            code = f"import sys, compile, prove, pathlib; compile.OURS = prove.OURS = pathlib.Path({str(folder / 'ours')!r}); sys.argv[1:] = {['tiny', *words, '--compiler', str(stand_in), '--out', str(folder / 'out')]!r}; sys.exit(prove.main())"
            return subprocess.run([sys.executable, "-c", code], cwd=HERE, env={**os.environ, "PROVING": str(folder / "proving")}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)

        wrong = 0
        for name, (answer, words, verdict, text) in CASES.items():
            (folder / "answer").write_text(answer)
            has_trait = "library's trait" in name
            (crate / "src/lib.rt").write_text(LIB + BY_TRAIT * has_trait)
            (folder / "mir").write_bytes(mir(PATHS + BY_TRAIT_PATHS * has_trait))
            for it in (folder / "out").rglob("*.made-from"):
                it.unlink()
            ran = tool(*words.split())
            last = re.sub(r" crate=tiny", "", ran.stdout.strip().split("\n")[-1])
            status = {"proved": 0, "trial": 0, "open": 1, "broken": 2}[verdict.split()[0]]
            if not last.startswith(f"verdict: {verdict}") or not any(it in ran.stdout for it in text.split("|")) or ran.returncode != status:
                wrong += 1
                print(f"WRONG: {name}: exit {ran.returncode}, wanted `{verdict}` and `{text}`\n{ran.stdout}\n")

        # A result stays good while all below src/ is as it was. A text that `include_str!` takes in counts too.
        (folder / "answer").write_text("output.write_text('it') if '--trial' not in words else None")
        (crate / "src/names.txt").write_text("one")
        tool("--final")
        again = tool("--final").stdout
        (crate / "src/names.txt").write_text("two")
        after = tool("--final").stdout
        if "tiny: theorem in" in again or "tiny: theorem in" not in after:
            wrong += 1
            print(f"WRONG: an included text changes, and the result is kept or made anew when it shouldn't be:\n{again}\n{after}")
        print(f"{len(CASES) + 1} cases, {wrong} wrong")
        return bool(wrong)


sys.exit(main())
