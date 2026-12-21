#!/usr/bin/env python3
"""Checks that `compile.py --checked` makes a program that stops where the same source, compiled without it, goes on with garbage.

    tools/rattle/test-checked.py [COMPILER]        default: $COMPILER, or the one of $RATTLE_REPO

A crate in plain Rattle has one function for each fault, in its root, in modules of modules, in one that says `#![dialect(Rattle)]`, inside of another file and
from a macro. A program calls the one that it is told to. Each index that is too large still lies in the array that the slice is of, so the unchecked program
reads a wrong byte and no foreign memory. All of it runs in bwrap, without a network and with nothing to write to.

It takes about two minutes the first time, for the standard library. What it makes stays in $DIAMONDBACK_WORK/checked-test, or $CHECKED_TEST.
"""

import os
import pathlib
import shutil
import subprocess
import sys

HERE = pathlib.Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent)]
import checked  # noqa: E402
import paths  # noqa: E402

OUT = pathlib.Path(os.environ.get("CHECKED_TEST", paths.WORK / "checked-test"))
SIGILL = 132

FILES = {
    "tiny/BUILD.bazel": 'rattle_library(\n    name = "tiny",\n    deps = ["@rattle//library/std"],\n)\n',
    "tiny/src/lib.rt": """//! Plain Rattle. This isn't an attribute: #![dialect(Rust)]
pub mod outer;
pub mod plain;
pub mod kept;

pub const TEXT: &str = "#![dialect(Rattle)]";

// Plain Rattle needs both bounds, since the old value goes, and the Rust dialect refuses the one of the `impl`.
#[derive(Drop)]
pub struct Held<T> { pub it: T }
impl<T: Drop> Held<T> { pub fn put(&mut self, it: T) { self.it = it; } }
pub fn last<T: Drop>(held: Held<T>, it: T) -> Held<T> { let mut held = held; held.put(it); held }

pub fn at(list: &[u8], i: usize) -> u8 { list[i] }
pub fn set(list: &mut [u8], i: usize) { list[i] = 9; }
pub fn part(list: &[u8], from: usize, to: usize) -> usize { list[from..to].len() }
pub fn add(a: u8, b: u8) -> u8 { a + b }
pub fn less(a: usize, b: usize) -> usize { a - b }
pub fn times(a: u32, b: u32) -> u32 { a * b }
pub fn shifted(a: u32, by: u32) -> u32 { a << by }
pub fn grown(a: u8, b: u8) -> u8 { let mut it = a; it += b; it }

macro_rules! made {
    ($name:ident) => { pub fn $name(list: &[u8], i: usize) -> u8 { list[i] } };
}
made!(from_macro);

pub mod inside {
    #![dialect(Rattle)]
    pub fn at(list: &[u8], i: usize) -> u8 { list[i] }
}
""",
    "tiny/src/outer.rt": "pub mod inner;\npub fn at(list: &[u8], i: usize) -> u8 { list[i] }\n",
    "tiny/src/outer/inner.rt": "pub fn at(list: &[u8], i: usize) -> u8 { list[i] }\npub fn add(a: u8, b: u8) -> u8 { a + b }\n",
    "tiny/src/plain.rt": "//! It says so itself.\n\n#![dialect(\n    Rattle\n)]\n\npub fn at(list: &[u8], i: usize) -> u8 { list[i] }\n",
    "tiny/src/kept.rt": "pub fn at(list: &[u8], i: usize) -> u8 { list[i] }\n",
    "run/BUILD.bazel": 'rattle_binary(\n    name = "run",\n    deps = [\n        "//crates/tiny",\n        "@rattle//library/std",\n    ],\n)\n',
    "run/src/main.rt": """#![dialect(Rust)]

fn main() {
    let mut words = std::env::args().skip(1);
    let name = words.next().unwrap();
    // As an argument, so that no compiler can know the answer
    let n: usize = words.next().unwrap().parse().unwrap();
    let mut all = [10u8, 11, 12, 13, 14, 15, 16, 17];
    let answer = match name.as_str() {
        "at" => tiny::at(&all[..4], n) as usize,
        "held" => all[tiny::last(tiny::Held { it: 0usize }, n).it] as usize,
        "set" => { tiny::set(&mut all[..4], n); all.iter().position(|it| *it == 9).unwrap() }
        "part" => tiny::part(&all[..4], 1, n),
        "add" => tiny::add(200, n as u8) as usize,
        "less" => tiny::less(5, n) % 1000,
        "times" => tiny::times(1 << 30, n as u32) as usize,
        "shifted" => tiny::shifted(1, n as u32) as usize,
        "grown" => tiny::grown(200, n as u8) as usize,
        "from_macro" => tiny::from_macro(&all[..4], n) as usize,
        "inside" => tiny::inside::at(&all[..4], n) as usize,
        "outer" => tiny::outer::at(&all[..4], n) as usize,
        "inner" => tiny::outer::inner::at(&all[..4], n) as usize,
        "inner-add" => tiny::outer::inner::add(200, n as u8) as usize,
        "plain" => tiny::plain::at(&all[..4], n) as usize,
        "kept" => tiny::kept::at(&all[..4], n) as usize,
        _ => panic!(),
    };
    println!("{}", answer);
}
""",
}

# The function, an argument that is right with its answer, and one that isn't, with what a program without checks makes of it. None: it isn't asked.
# An overflow there doesn't have to wrap: with -O3 a u8 has held 300, which as an index passes the end of a table of 256.
CASES = {
    "at": (3, 13, 5, 15), "set": (3, 3, 5, 5), "part": (4, 3, 6, 5), "add": (55, 255, 100, (44, 300)), "less": (5, 0, 6, None), "times": (3, 3 << 30, 4, (0, 1 << 32)),
    "shifted": (31, 1 << 31, 32, None), "grown": (55, 255, 100, (44, 300)), "from_macro": (3, 13, 5, 15), "inside": (3, 13, 5, 15), "outer": (3, 13, 5, 15),
    "inner": (3, 13, 5, 15), "inner-add": (55, 255, 100, (44, 300)), "plain": (3, 13, 5, 15), "kept": (3, 13, 5, 15), "held": (3, 13, 8, None),
}


# What others can reach and break. `low` stays plain unless `kept` names others, `high` needs it, and `top` needs `high`. With each what is found in it.
ASKS = "fn it(i: usize) requires { i < 4 } {}"
REACH = [
    ("nothing is asked", {"low/src/lib.rt": "pub fn it(i: usize) ensures { result = i } {}"}, []),
    ("a function", {"low/src/lib.rt": f"pub {ASKS}"}, ["low::it has a `requires`"]),
    ("a private one", {"low/src/lib.rt": ASKS}, []),
    ("one for the crate", {"low/src/lib.rt": f"pub(crate) {ASKS}"}, []),
    ("in a module", {"low/src/lib.rt": "pub mod a;", "low/src/a.rt": f"pub {ASKS}"}, ["low::a::it has a `requires`"]),
    ("in a private module", {"low/src/lib.rt": "mod a;", "low/src/a.rt": f"pub {ASKS}"}, []),
    ("in a module for the crate", {"low/src/lib.rt": f"pub(crate) mod a {{ pub mod b {{ pub {ASKS} }} }}"}, []),
    ("passed on", {"low/src/lib.rt": f"mod a {{ pub {ASKS} }}\npub use a::it;"}, ["low::a::it has a `requires`"]),
    ("passed on by another name", {"low/src/lib.rt": f"mod a {{ pub {ASKS} }}\npub use a::{{it as other}};"}, ["low::a::it has a `requires`"]),
    ("passed on with all", {"low/src/lib.rt": f"mod a {{ pub {ASKS} }}\npub use self::a::*;"}, ["low::a::it has a `requires`"]),
    ("passed on in two steps", {"low/src/lib.rt": f"mod a {{ pub mod b {{ pub {ASKS} }} }}\nmod c {{ pub use crate::a::b; }}\npub use c::b;"}, ["low::a::b::it has a `requires`"]),
    ("passed on in the crate", {"low/src/lib.rt": f"mod a {{ pub {ASKS} }}\npub(crate) use a::it;"}, []),
    ("passed on from nowhere", {"low/src/lib.rt": "pub use a::it;"}, ["can't be followed here: use a::it"]),
    ("another crate's", {"low/src/lib.rt": "pub use std::mem::swap;"}, []),
    ("a method", {"low/src/lib.rt": f"mod a {{ pub struct S; impl S {{ pub {ASKS} }} }}"}, ["low::a::it has a `requires`"]),
    ("a private method", {"low/src/lib.rt": f"pub struct S; impl S {{ {ASKS} }}"}, []),
    ("a trait's method", {"low/src/lib.rt": f"pub struct S; impl Iterator for S {{ {ASKS} }}"}, ["low::it has a `requires`"]),
    ("a trait", {"low/src/lib.rt": "pub trait T { fn it(i: usize) requires { i < 4 }; }"}, ["low::it has a `requires`"]),
    ("a private trait", {"low/src/lib.rt": f"pub struct S; trait T {{ {ASKS} }} impl T for S {{ {ASKS} }}"}, []),
    ("made by a macro", {"low/src/lib.rt": f"macro_rules! m {{ ($n:ident) => {{ pub fn $n(i: usize) requires {{ i < 4 }} {{}} }}; }}\nm!(it);"}, ["low::it has a `requires`"]),
    ("a ghost", {"low/src/lib.rt": "pub fn it(i: usize) ghost small: { i < 4 } {}"}, ["low::it has the ghost `small`"]),
    ("a condition", {"low/src/lib.rt": "pub struct S { pub i: usize, ghost small: { i < 4 } }"}, ["low::S has the condition `small`, with fields that others can set"]),
    ("a condition on what is hidden", {"low/src/lib.rt": "pub struct S { pub(crate) i: usize, j: u8, ghost small: { i < 4 } }"}, []),
    ("a condition on a variant", {"low/src/lib.rt": "pub enum E { A { i: usize, ghost small: { i < 4 } } }"}, ["low::E has the condition `small`, with fields that others can set"]),
    ("a ghost with a value", {"low/src/lib.rt": "pub struct S { pub i: usize, ghost twice: { Nat } = { i + i } }"}, []),
    ("a bound", {"low/src/lib.rt": "pub fn it<R: std::io::Read>(from: &mut R) {}"}, ["low::it has the bound `Read`"]),
    ("a bound behind where", {"low/src/lib.rt": "pub fn it<R>(from: R) where R: Send + Read {}"}, ["low::it has the bound `Read`"]),
    ("a bound on what is taken", {"low/src/lib.rt": "pub fn it(from: &mut impl Read, to: &mut dyn Write) {}"}, ["low::it has the bound `Read`", "low::it has the bound `dyn`"]),
    ("a bound of an impl", {"low/src/lib.rt": "pub struct S<R> { r: R } impl<R: Read> S<R> { pub fn it(&mut self) {} }"}, ["an impl in low has the bound `Read`"]),
    ("a bound that promises nothing", {"low/src/lib.rt": "pub fn it<T: Copy + ?Sized, F: Fn(u8) -> u8>(t: T, f: F) {}"}, []),
    ("some that need it stay plain", {"kept": ["low", "high"], "low/src/lib.rt": f"pub {ASKS}"}, ["low::it has a `requires`"]),
    ("all that need it stay plain", {"kept": ["low", "high", "top"], "low/src/lib.rt": f"pub {ASKS}", "high/src/lib.rt": "pub fn it<R: Read>(r: R) {}"}, []),
    ("what can't be read", {"low/src/lib.rt": "pub fn it("}, ["can't be read here: the source ends early"]),
    ("a module alone, with a private function", {"kept": ["low::a"], "low/src/lib.rt": f"mod a {{ {ASKS} }}"}, ["low::a::it has a `requires`"]),
    ("a module alone, and another asks", {"kept": ["low::a"], "low/src/lib.rt": f"pub mod a {{}} pub {ASKS}"}, []),
]


def compiled(compiler, folder, words, kept=(), status=0):
    """What compile.py says when it makes the program from the files above, where these modules count as proved."""
    code = f"import sys, pathlib, checked, compile; compile.OURS = pathlib.Path({str(folder)!r}); checked.proved = lambda: {set(kept)!r}; sys.argv[1:] = {[str(compiler), *words, 'run']!r}; sys.exit(compile.main())"
    ran = subprocess.run([sys.executable, "-c", code], cwd=HERE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if ran.returncode != status:
        raise SystemExit(f"compile.py {' '.join(words)} ended with {ran.returncode}:\n{ran.stdout}")
    return ran.stdout


def ask(program, name, number):
    box = ["bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--clearenv", "--ro-bind", program, "/run-it", "--proc", "/proc", "--dev", "/dev", "/run-it", name, str(number)]
    ran = subprocess.run([*paths.GENTLY, "timeout", "20", *map(str, box)], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace")
    return ran.returncode, ran.stdout.strip()


def main():
    compiler = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else paths.COMPILER)
    ours = OUT / "ours"
    for name, text in FILES.items():
        file = ours / "crates" / name
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text)
    wrong = count = 0

    def expect(what, found, wanted):
        nonlocal wrong, count
        count += 1
        if found != wanted:
            wrong += 1
            print(f"WRONG: {what}: {found}, wanted {wanted}")

    for level, words in (("-O3", ["--optimize", "3"]), ("without an optimizer", [])):
        out = OUT / ("o3" if words else "baseline")
        words = [*words, "--link", "--jobs", "4", "--out", str(out)]
        told = compiled(compiler, ours, words)
        expect(f"{level}: what it says of the usual program", "run.link, WITHOUT those checks" in told, True)
        told = compiled(compiler, ours, [*words, "--checked"], {"tiny::kept"})
        expect(f"{level}: what it says of the checked one", ("in every module of ours, but not in tiny::kept" in told, "run.link, with those checks" in told), (True, True))
        for name, text in FILES.items():
            expect(f"{level}: the source of {name}", (ours / "crates" / name).read_text(), text)
        for name, (right, answer, bad, garbage) in CASES.items():
            for kind, program in (("usual", out / "run.link"), ("checked", out / "checked/run.link")):
                expect(f"{level}: {kind}: {name} {right}", ask(program, name, right), (0, str(answer)))
                status, text = ask(program, name, bad)
                if kind == "checked" and name != "kept":
                    # What a shell and bwrap say of a process that SIGILL ended
                    expect(f"{level}: {kind}: {name} {bad} ({text[-80:]})", status, SIGILL)
                elif garbage is not None:
                    expect(f"{level}: {kind}: {name} {bad}: {text}", (status, text in map(str, garbage if isinstance(garbage, tuple) else [garbage])), (0, True))
    for text, is_root, wanted in (
        ("//! a\nmod b;\n", True, "#![dialect(Rust)] //! a\nmod b;\n"), ("mod b;\n", False, "mod b;\n"), ("//! a\n\n#![dialect(Rust)]\n", True, "//! a\n\n#![dialect(Rust)]\n"),
        ("# ! [ dialect\n( Rattle ) ]\n", False, "#![dialect(Rust)]\n\n"), ('// #![dialect(Rattle)]\nconst A: &str = "#![dialect(Rattle)]";\n', False, '// #![dialect(Rattle)]\nconst A: &str = "#![dialect(Rattle)]";\n'),
        # In the Rust dialect no parameter of an `impl` may say that it can be forgotten.
        ("impl<T: Drop> A<T> {}\n", False, "impl<T > A<T> {}\n"), ("impl<T: Drop + Copy, U: Copy + Drop> A<T, U> {}\n", False, "impl<T:   Copy, U: Copy  > A<T, U> {}\n"),
        ("impl<F: Fn(u8) -> u8 + Drop, T: Into<[u8; { 1 + 1 }]> + Drop + Copy, U: ops::Drop> A<F> {}", False, "impl<F: Fn(u8) -> u8  , T: Into<[u8; { 1 + 1 }]>   + Copy, U: ops::Drop> A<F> {}"),
        ("fn f<T: Drop>(t: impl Read) { g(E::Drop, a + Drop) }", False, "fn f<T: Drop>(t: impl Read) { g(E::Drop, a + Drop) }"),
        ("impl Drop for A {}\n#[derive(Clone, Drop)] // T: Drop\nstruct B;\n", False, "impl Drop for A {}\n#[derive(Clone, Drop)] // T: Drop\nstruct B;\n"),
    ):
        expect(repr(text), checked.in_dialect(text, checked.RUST, is_root), wanted)
    for what, sources, wanted in REACH:
        tree = OUT / "reach"
        shutil.rmtree(tree, ignore_errors=True)
        for name, needs in (("low", ()), ("high", ("low",)), ("top", ("high",))):
            (tree / "crates" / name / "src").mkdir(parents=True)
            (tree / "crates" / name / "BUILD.bazel").write_text(f'rattle_library(name = "{name}", deps = [{", ".join(f'"//crates/{it}"' for it in needs)}])\n')
            (tree / "crates" / name / "src/lib.rt").write_text("")
        kept = set(sources.pop("kept", ["low"]))
        for file, text in sources.items():
            (tree / "crates" / file).write_text(text)
        expect(f"reach: {what}", [it.partition(": ")[2] for it in checked.exposed(tree, kept)], wanted)
    # The same by the whole script, with a crate that says so of a function: refused before anything is compiled.
    tree = OUT / "planted"
    shutil.rmtree(tree, ignore_errors=True)
    shutil.copytree(ours, tree)
    file = tree / "crates/tiny/src/kept.rt"
    file.write_text(file.read_text().replace("-> u8 {", "-> u8 requires { i < length list.now } {"))
    told = compiled(compiler, tree, ["--link", "--out", str(OUT / "refused"), "--checked"], {"tiny::kept"}, status=1)
    expect("a crate with a `requires` within reach", ("tiny::kept::at has a `requires`" in told, (OUT / "refused").exists()), (True, False))
    print(f"{count} checks, {wrong} wrong")
    return bool(wrong)


sys.exit(main())
