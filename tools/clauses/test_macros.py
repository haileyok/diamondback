#!/usr/bin/env python3
"""Whether check-clauses.py refuses in a macro what the compiler refuses there.

    tools/clauses/test_macros.py FOLDER [COMPILER INTERFACES]

Each case becomes a crate in FOLDER. With a compiler and the folder where tools/rattle/compile.py put the library's interfaces, this also asks
that compiler, and compares. Some cases only a proved build refuses, so the bootstrap's first compiler takes those. ANTT_CACHE_DIR as for check-clauses.py.
"""

import pathlib
import subprocess
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import paths  # noqa: E402

TOOL = paths.ROOT / "tools/check-clauses.py"
LIBRARY = ["core", "os", "access", "heap", "global", "alloc", "std"]

SPECS = {
    "Lib": "pub mod Names\npub use Rattle.CRATE.specs.Names as names\n",
    "Names": "from RattleGenerated.Prelude use Bool, List, eqb, length, ℕ, ◌≤◌\n\npub is_did : List ℕ → Bool\nis_did text = eqb (length text) 3\n\n"
    "pub is_handle : List ℕ → Bool\nis_handle text = eqb (length text) 4\n\npub small : ℕ → Type 0\nsmall n = n ≤ 9\n",
}

FIELD = """macro_rules! names { ($($Name:ident, $given:%s;)*) => {$(
    #[derive(Drop)]
    pub struct $Name { text: String, ghost %s }
)*}; }
names! { %s }
"""
CLAUSE = "macro_rules! same { (%s) => { pub fn same(n: u8) -> u8 %s { n } }; }\nsame! { %s }\n"

CONSTANT, WRITES = "a `$name` in antt text has to be a number", "this macro can't write a contract here"
REPEATS, SYNTAX = "the macro's variables don't repeat as its body needs", "this macro's arguments or its expansion have a syntax error"
# The source, what check-clauses.py has to say of it (None: `ok`), and what the compiler says if that differs (None: it takes it).
CASES = {
    "a_path": (FIELD % ("path", "valid: { $given text ≡ true }", "Did, specs::Names::is_did; Handle, specs::Names::is_handle;"), None),
    "a_number": (CLAUSE % ("$p:literal", "ensures { result < $p }", "256"), None),
    "in_hexadecimal": (CLAUSE % ("$p:literal", "ensures { result < $p }", "0x1_00"), None),
    "a_wide_number": (CLAUSE % ("$p:literal", "ensures { result < $p }", "18446744073709551615"), None),
    "a_boolean": (CLAUSE % ("$p:literal", "ensures { cond $p (result ≡ n) ⊤ }", "true"), None),
    "on_two_lines": (CLAUSE % ("$p:path, $q:literal", "ensures {\n    ($p n)\n      × (n ≤ $q)\n}", "specs::Names::small, 9"), None),
    "a_word": (FIELD % ("ident", "valid: { specs.names.$given text ≡ true }", "Did, is_did; Handle, is_handle;"), CONSTANT),
    "a_word_alone": (FIELD % ("ident", "valid: { $given text ≡ true }", "Did, is_did;"), CONSTANT),
    "a_path_in_a_path": (FIELD % ("path", "valid: { specs.names.$given text ≡ true }", "Did, specs::Names::is_did;"), "has no `$given`", None),
    "no_such_spec": (FIELD % ("path", "valid: { $given text ≡ true }", "Did, specs::Names::is_dad;"), "has no `is_dad`", None),
    "another_root": (CLAUSE % ("$p:path", "ensures { $p n }", "crate::specs::Names::small"), CONSTANT),
    "only_specs": (CLAUSE % ("$p:path", "ensures { $p n }", "specs"), CONSTANT),
    "a_suffix": (CLAUSE % ("$p:expr", "ensures { result < $p }", "256u32"), CONSTANT),
    "a_sum": (CLAUSE % ("$p:expr", "ensures { result < $p }", "255 + 1"), CONSTANT),
    "in_a_comment": (CLAUSE % ("$p:literal, $q:ident", "ensures {\n    -- $q\n    result < $p }", "256, why"), CONSTANT),
    "in_a_pattern": (CLAUSE % ("$p:literal", "ensures { elim result [ | $p ↦ ⊤ | _ ↦ ⊤ ] }", "3"), "is a new variable there", None),
    "of_no_rule": (CLAUSE % ("$p:literal", "ensures { result < $q }", "3"), "`$q` is not in scope", None),
    "a_repetition": (CLAUSE % ("$($p:path;)*", "ensures { ⊤ $( × ($p n))* }", "specs::Names::small; specs::Names::small;"), REPEATS),
    "one_of_many": (CLAUSE % ("$($p:path;)*", "ensures { $p n }", "specs::Names::small; specs::Names::small;"), REPEATS),
    "the_name_of_a_ghost": (FIELD % ("ident", "$given: { ⊤ }", "Did, valid;"), WRITES, SYNTAX),
    "the_name_of_a_member": ("pub trait Weighed { ghost weight: { ℕ } = { 1 }; }\nmacro_rules! weigh { ($g:ident) => { impl Weighed for u8 { ghost $g = { 2 }; } }; }\nweigh! { weight }\n", WRITES),
    "the_name_of_a_clause": (CLAUSE % ("$g:ident", "ensures $g { result ≡ n }", "kept"), WRITES, SYNTAX),
    "the_kind_of_a_clause": (CLAUSE % ("$g:ident", "$g { result ≡ n }", "ensures"), WRITES, SYNTAX),
    "a_parameter": ("macro_rules! same { ($p:ident) => { pub fn same($p: u8) -> u8 ensures { result ≡ p } { $p } }; }\nsame! { p }\n", "each parameter must be a name", None),
    "a_clause_passed": ("macro_rules! same { ($($it:tt)*) => { $($it)* }; }\nsame! { pub fn same(n: u8) -> u8 ensures { result ≡ 1 } { 1 } }\n", "a contract can't be passed to a macro", SYNTAX),
    "an_item_passed": ("macro_rules! same { ($body:block) => { pub fn same(n: u8) -> u8 ensures { result ≡ n } $body }; }\nsame! { { fn inner() {} n } }\n", WRITES),
    "in_a_body": ("macro_rules! same { () => { pub fn same(n: u8) -> u8 { let f = |m: u8| -> u8 ensures { result ≡ m } { m }; f(n) } }; }\nsame! { }\n", WRITES),
}


def main():
    folder, compiler = pathlib.Path(sys.argv[1]).resolve(), sys.argv[2:]
    wrong = 0
    for name, (source, expected, *other) in CASES.items():
        crate = folder / name
        for path, text in {"src/lib.rt": source, **{f"specs/{it}.antt": text.replace("CRATE", name) for it, text in SPECS.items()}}.items():
            (crate / path).parent.mkdir(parents=True, exist_ok=True)
            (crate / path).write_text(text)
        said = subprocess.run([sys.executable, str(TOOL), str(crate)], capture_output=True, text=True).stdout
        is_right = f"verdict: {'wrong' if expected else 'ok'} " in said and (expected or "") in said
        print("ok    " if is_right else "FAILED", name, "" if is_right else "\n" + said)
        wrong += not is_right
        if compiler:
            command = [compiler[0], "interface", "--library-crates", ",".join(LIBRARY), "--crate-name", "try", "--output", str(folder / "interface")]
            for it in LIBRARY:
                command += ["--interface", f"{compiler[1]}/{it}.interface", "--codegen-interface", f"{compiler[1]}/{it}.codegen-interface"]
            ran = subprocess.run([*paths.GENTLY, *command, str(crate / "src/lib.rt")], capture_output=True, text=True)
            says, needs = ran.stdout + ran.stderr, other[0] if other else expected
            if bool(ran.returncode) != bool(needs) or (needs or "") not in says:
                print(f"FAILED {name}: the compiler: {says or 'takes it'}")
                wrong += 1
    print(f"{len(CASES)} cases, {wrong} wrong")
    sys.exit(bool(wrong))


main()
