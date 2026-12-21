#!/usr/bin/env python3
"""Whether check-clauses.py refuses the names in contracts that the compiler refuses, and no others.

    tools/clauses/test_names.py FOLDER [--compiler]

Each case becomes a crate in FOLDER. A line that ends with `refused` in a comment has to be refused, and every other taken. `--compiler` also asks
the whole compiler, by the steps of tools/rattle/prove.py, and compares. ANTT_CACHE_DIR as for check-clauses.py.
"""

import argparse
import pathlib
import re
import shutil
import subprocess
import sys

TOOLS = pathlib.Path(__file__).resolve().parents[1]
RULE = 'load("@rattle//bazel:rules.bzl", "rattle_library")\n\nrattle_library(\n    name = "%s",\n    deps = [%s],\n)\n'
LIB = "from RattleGenerated.Prelude use ℕ, ◌≤◌\n%s\npub is_small : ℕ → Type 0\nis_small n = n ≤ 9\n"
TINY = "from RattleGenerated.Prelude use ℕ, ◌≤◌\n%s\npub is_tiny : ℕ → Type 0\nis_tiny n = n ≤ 1\n"
ONE = "pub fn one() -> u8 ensures { specs.is_small result } { 1 }\n"

WORD = """#[derive(Drop)]
pub struct Word { a: u8 }
impl PartialEq for Word {%s
    fn eq(&self, other: &Word) -> bool { self.a == other.a }
}
impl Eq for Word {}%s
"""
IMPLS = """from RattleGenerated.Prelude use Bool, eqb, length, []
from Prim.Native.Nat use ℕ
use Rattle.owed_and_given.types as types

pub impl-PartialEq-for-Word-eq : types.Word → types.Word → Bool
impl-PartialEq-for-Word-eq _ _ = eqb 0 0
"""

MODULES = """ghost { use Rattle.low.specs as low_specs };
ghost { use Rattle.modules.specs.Bare as bare };
ghost { from Rattle.modules.specs.Hidden use is_tiny };

pub fn passed_on() -> u8 ensures { specs.Sizes.is_tiny result } { 1 }
pub fn hidden() -> u8 ensures { specs.Hidden.is_tiny result } { 1 } // refused
pub fn renamed() -> u8 ensures { specs.renamed.is_tiny result } { 1 }
pub fn by_its_own_name() -> u8 ensures { specs.Renamed.is_tiny result } { 1 } // refused
pub fn without_as() -> u8 ensures { specs.Bare.is_tiny result } { 1 }
pub fn private() -> u8 ensures { specs.private.is_tiny result } { 1 } // refused
pub fn deep() -> u8 ensures { specs.Sizes.Deep.is_tiny result } { 1 } // refused
pub fn of_a_type() -> u8 ensures { specs.is_flat specs.Shape.round } { 1 }
pub fn of_low() -> u8 ensures { low_specs.Sizes.is_tiny result } { 1 } // refused
pub fn by_an_import() -> u8 ensures { bare.is_tiny result } { 1 }
pub fn imported() -> u8 ensures { is_tiny result } { 1 }
pub fn by_its_whole_path() -> u8 ensures { Rattle.modules.specs.Bare.is_tiny result } { 1 }
pub fn by_a_path_of_no_use() -> u8 ensures { Rattle.modules.specs.Hidden.is_tiny result } { 1 } // refused
pub fn in_a_comment() -> u8
    ensures {
        -- specs.Hidden.is_tiny
        specs.Sizes.is_tiny result
    }
{ 1 }
pub fn a_parameter(low_specs: u8) requires { low_specs ≤ 9 } {}
"""

# Nobody can name what `D::File` is, and the rest of the field can be named all the same.
UNNAMED = """pub trait Disk { type File; }
pub struct Log<F> { secret: u64, file: F }
pub struct Shared<D: Disk> { log: Log<D::File> }

impl<D: Disk> Shared<D> {
    pub fn secret(&self) -> u64 ensures { result ≡ self.now.log.secret } { self.log.secret }
    pub fn misspelt(&self) -> u64 ensures { result ≡ self.now.log.secrt } { self.log.secret } // refused
}
"""

VARIANTS = """ghost { from Rattle.variants.specs.Model use Imported };
#[derive(Drop)]
pub enum Step {
    Passed { key: u8, value: u8 },
    Declared { key: u8, value: u8 },
    Plain { key: u8, value: u8 },
    InData { key: u8, value: u8 },
    Ofdata { key: u8, value: u8 },
    Named { key: u8, value: u8 },
    Imported { key: u8, value: u8 },
    Kept { key: u8, open: u8 },
    Two(u8, u8),
    One { key: u8 },
}
#[derive(Drop)]
pub enum Other { Passed, Nothing }

fn passed() requires { specs.is_it specs.Passed } {} // refused
fn declared() requires { specs.is_it specs.Declared } {}
fn plain() requires { specs.is_it specs.Plain } {}
fn a_type() requires { specs.InData } {} // refused
fn of_a_type() requires { specs.is_that specs.InData.Ofdata } {} // refused
fn named() requires { specs.is_it specs.names.Named } {}
fn imported() requires { specs.is_it Imported } {}
fn in_order(it: Step, key: u8, value: u8) requires { it ≡ types.Passed key value } {}
fn out_of_order(it: Step, key: u8, value: u8) requires { it ≡ types.Kept value key } {} // refused
fn by_type(it: Step, key: u8, value: u8) requires { it ≡ types.Step.Passed key value } {}
fn by_type_out_of_order(it: Step, key: u8, value: u8) requires { it ≡ types.Step.Passed value key } {} // refused
fn of_another(it: Other) requires { it ≡ types.Other.Passed } {}
fn of_another_without_its_type(it: Other) requires { it ≡ types.Passed } {} // refused
fn escaped(it: Step, key: u8, open: u8) requires { it ≡ types.Kept key «open» } {}
fn unnamed(it: Step) requires { elim it [ types.Kept _ _ ↦ ⊤ | _ ↦ ⊤ ] } {}
fn other_names(it: Step) requires { elim it [ types.Kept a b ↦ ⊤ | _ ↦ ⊤ ] } {} // refused
fn pattern_of_another(it: Other) requires { elim it [ types.Passed ↦ ⊤ | _ ↦ ⊤ ] } {}
fn in_a_pair(it: Option<(Other, u8)>) requires { elim it [ Some (types.Passed, n) ↦ n ≤ 9 | _ ↦ ⊤ ] } {}
fn in_a_pair_out_of_order(it: Option<(Step, u8)>) requires { elim it [ Some (types.Passed a b, n) ↦ n ≤ 9 | _ ↦ ⊤ ] } {} // refused
fn no_names(it: Step, a: u8) requires { it ≡ types.Two a a } {}
fn one_name(it: Step, a: u8) requires { it ≡ types.One a } {}
fn a_sum(it: Step, key: u8, value: u8) requires { it ≡ types.Kept (key + 1) value } {} // refused
fn in_parentheses(it: Step, key: u8, value: u8) requires { it ≡ types.Passed (key) value } {} // refused
fn a_binder() requires { (Kept : ℕ) → Kept ≤ 9 } {} // refused
fn on_two_lines(it: Step, key: u8, value: u8)
    requires {
        it ≡ types.Passed key -- the first
          value
    }
{}
fn in_a_comment(it: u8)
    requires {
        -- not types.Kept
        it ≤ 9
    }
{}
fn a_closure(n: u8) -> u8 { let f = |m: u8| -> u8 requires { specs.is_it specs.Passed } { m }; f(n) }
#[derive(Drop)]
pub struct Held { key: u8, ghost valid: { specs.is_it specs.Passed } } // refused
pub trait Weighed { ghost weight: { ℕ } = { 1 }; }
impl Weighed for Held { ghost weight = { let it = specs.Passed in 2 }; } // refused
"""
MODEL = """from RattleGenerated.Prelude use ℕ, ◌≤◌

pub data Kind : Type 0 where
  first : Kind

abbrev pub Passed : Kind
Passed = first

abbrev pub Imported : Kind
Imported = first

pub is_it : Kind → Type 0
is_it _ = 1 ≤ 9
"""
OF_MODEL = """pub mod Model
pub mod Names
pub use Rattle.variants.specs.Names as names
pub from Rattle.variants.specs.Model use Kind, Passed, is_it
use Rattle.variants.specs.Model as model

abbrev pub Declared : model.Kind
Declared = model.Passed

pub Plain : model.Kind
Plain = model.Passed

pub data InData : Type 0 where
  Ofdata : InData

pub is_that : InData → Type 0
is_that _ = 1 ≤ 9
"""

PASTED = "macro_rules! make { ($($name:ident, $given:path;)*) => {$( pub fn $name(n: u8) -> u8 ensures { $given result } { n } )*}; }%s\nmake! { %s }\n"
MACROS = "in_lib, specs::is_small; by_its_file, specs::Names::is_tiny; hidden, specs::Hidden::is_tiny; passed_on, specs::is_near; deep, specs::Names::Deep::is_tiny;"
OF_MACROS = "pub mod Names\npub mod Hidden\npub use Rattle.%s.specs.Names as names\npub from Rattle.%s.specs.Hidden use is_tiny as is_near\n"

STD, LOW = "@rattle//library/std", "//crates/low"
# What each crate's BUILD.bazel lists, and its files
CASES = {
    "low": ([STD], {"src/lib.rt": ONE + "#[derive(Drop)]\npub enum Size { Large, Small }\n", "specs/Lib": LIB % "pub mod Sizes", "specs/Sizes": TINY % ""}),
    "listed": ([STD, LOW], {"src/lib.rt": ONE, "specs/Lib": LIB % "from Rattle.low.specs use is_small as is_little"}),
    "missing": ([STD], {"src/lib.rt": ONE, "specs/Lib": LIB % "from Rattle.low.specs use is_small as is_little -- refused"}),
    "missing_for_types": ([STD], {"src/lib.rt": ONE, "specs/Lib": LIB % "use Rattle.low.types as low_types -- refused"}),
    "missing_for_a_clause": ([STD], {"src/lib.rt": "ghost { from Rattle.low.specs use is_small }; // refused\npub fn one() -> u8 ensures { is_small result } { 1 }\n"}),
    "only_below_another": ([STD, "//crates/listed"], {"src/lib.rt": ONE, "specs/Lib": LIB % "from Rattle.low.specs use is_small as is_little -- refused"}),
    "in_a_comment": ([STD], {"src/lib.rt": ONE, "specs/Lib": LIB % "-- as in Rattle.low.specs.is_small"}),
    "in_the_library": ([STD], {"src/lib.rt": ONE, "specs/Lib": LIB % "use Rattle.core.specs as core_specs\nuse Rattle.os.specs as os_specs"}),
    "without_std": ([], {"src/lib.rt": ONE, "specs/Lib": LIB % "use Rattle.core.specs as core_specs\nuse Rattle.alloc.specs as alloc_specs -- refused"}),
    "modules": ([STD, LOW], {
        "src/lib.rt": MODULES, "specs/Hidden": TINY % "", "specs/Renamed": TINY % "", "specs/Bare": TINY % "", "specs/Private": TINY % "",
        "specs/Sizes": TINY % "pub mod Deep", "specs/Sizes/Deep": TINY % "",
        "specs/Lib": LIB % "pub mod Sizes\npub mod Hidden\npub mod Renamed\npub mod Bare\npub mod Private\npub use Rattle.modules.specs.Sizes as Sizes\n"
        "pub use Rattle.modules.specs.Renamed as renamed\npub use Rattle.modules.specs.Bare\nuse Rattle.modules.specs.Private as private\n\n"
        "pub data Shape : Type 0 where\n  round : Shape\n\npub is_flat : Shape → Type 0\nis_flat _ = 1 ≤ 9\n"}),
    "a_module_named_like_a_crate": ([STD, LOW], {
        "src/lib.rt": "ghost { use Rattle.low.types as low_types };\nmod low;\nuse ::low::Size;\nuse low::Size as Ours;\n\nfn of_ours(it: Ours) requires { elim it [ low_types.Large ↦ ⊤ | _ ↦ ⊤ ] } {} // refused\n"
        "fn of_the_crate(it: Size) requires { elim it [ low_types.Large ↦ ⊤ | _ ↦ ⊤ ] } {}\n",
        "src/low.rt": "#[derive(Drop)]\npub enum Size { Few, Many }\n", "specs/Lib": LIB % ""}),
    "a_closure": ([STD], {
        "src/lib.rt": "pub fn one(n: u8) -> u8 { let f = |m: u8| -> u8 requires { specs.Sizes.is_tiny m } { m }; f(n) } // refused\n",
        "specs/Lib": LIB % "pub mod Sizes", "specs/Sizes": TINY % ""}),
    "a_field_with_an_unnamed_part": ([STD], {"src/lib.rt": UNNAMED}),
    "variants": ([STD], {
        "src/lib.rt": VARIANTS, "specs/Lib": LIB % OF_MODEL, "specs/Model": MODEL,
        "specs/Names": "from Rattle.variants.specs.Model use Kind, first\n\nabbrev pub Named : Kind\nNamed = first\n"}),
    "macros": ([STD], {
        "src/lib.rt": PASTED % ("", MACROS), "specs/Lib": LIB % (OF_MACROS % ("macros", "macros")), "specs/Hidden": TINY % "",
        "specs/Names": TINY % "pub mod Deep", "specs/Names/Deep": TINY % ""}),
    "an_alias_in_a_macro": ([STD], {
        "src/lib.rt": PASTED % (" // refused", "by_an_alias, specs::names::is_tiny;"), "specs/Names": TINY % "", "specs/Hidden": TINY % "",
        "specs/Lib": LIB % (OF_MACROS % ("an_alias_in_a_macro", "an_alias_in_a_macro"))}),
    "owed": ([STD], {"src/lib.rt": (WORD % ("", " // refused")).replace("for Word {\n", "for Word { // refused\n")}),
    "owed_and_given": ([STD], {
        "src/lib.rt": (WORD % ("", " // refused")).replace("for Word {\n", "for Word { // refused\n"), "specs/Lib": LIB % "", "specs/Impls": IMPLS}),
}
# The compiler refuses these without saying where.
NOWHERE = {"an_alias_in_a_macro"}


def refused(folder):
    """The marked lines"""
    found = set()
    for file in [*folder.rglob("*.rt"), *folder.rglob("*.antt")]:
        found |= {(file.name, number) for number, line in enumerate(file.read_text().split("\n"), 1) if re.search(r"(//|--) refused$", line)}
    return found


def ask_compiler(root, name):
    """The lines that the contracts step refuses, or the headers' check in the next one."""
    sys.path[:0] = [str(root / "tools/rattle"), str(root / "tools/clauses")]
    import prove

    prover, label = prove.Prover(argparse.Namespace(compiler=None, out=str(root / "out"), minutes=5, final=False)), f"//crates/{name}"
    try:
        prover.prepare(label)
        crate = prover.crates[label]
        ran, _ = prover.trial(label, [prover.functions(crate, label)[0].name], "headers", 1, 5, {})
        text = ran.text
    except prove.StepFailed as problem:
        crate = prover.crates[label]
        text = next(it for it in (prover.file(crate, f"{step}.log") for step in ("contracts", "interface")) if it.exists()).read_text()
        if f"{name}: the" not in str(problem):
            text = str(problem)
    said = [it for it in re.findall(r"^error: (.*)\n(?: *--> (\S+):(\d+):\d+)?", text, re.M) if "has goals that" not in it[0] and "no proof can be generated" not in it[0]]
    return {(pathlib.Path(file).name, int(line)) if file else ("", it) for it, file, line in said}


def main():
    is_compared, root = "--compiler" in sys.argv, pathlib.Path(sys.argv[1]).resolve()
    shutil.rmtree(root / "crates", ignore_errors=True)
    shutil.rmtree(root / "tools", ignore_errors=True)
    for it in ("rattle", "clauses"):
        shutil.copytree(TOOLS / it, root / "tools" / it, ignore=shutil.ignore_patterns("__pycache__"))
    shutil.copy(TOOLS / "paths.py", root / "tools")
    shutil.copy(TOOLS.parent / "MODULE.bazel", root)
    wrong = 0
    for name, (deps, files) in CASES.items():
        crate = root / "crates" / name
        for path, text in {**files, "BUILD.bazel": RULE % (name, ", ".join(f'"{it}"' for it in deps))}.items():
            file = crate / (path + ".antt" if path.startswith("specs/") else path)
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_text(text)
    for name in CASES:
        expected = refused(root / "crates" / name)
        said = subprocess.run([sys.executable, str(TOOLS / "check-clauses.py"), name, "--root", str(root)], capture_output=True, text=True).stdout
        found = {(pathlib.Path(file).name, int(line)) for file, line in re.findall(rf"^crates/{name}/(\S+?):(\d+): ", said, re.M)}
        answers = [("", found)]
        if is_compared:
            its = ask_compiler(root, name)
            answers.append((" by the compiler", expected if name in NOWHERE and its and all(not file for file, _ in its) else its))
        for by, lines in answers:
            wrong += lines != expected
            print(f"{'ok    ' if lines == expected else 'FAILED'} {name}{by}", *([] if lines == expected else [f"\n  taken: {sorted(expected - lines)}\n  refused: {sorted(lines - expected)}\n{said}"]), flush=True)
    print(f"{len(CASES)} cases, {wrong} wrong")
    sys.exit(bool(wrong))


main()
