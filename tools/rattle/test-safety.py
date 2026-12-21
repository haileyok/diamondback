#!/usr/bin/env python3
"""Checks that safety.py finds what isn't safe, and nothing else, with the whole compiler on a small crate.

    tools/rattle/test-safety.py

The crate is in plain Rattle, with contracts and `#[total]`. It has functions that the checks make safe, and one for each thing that they don't.
"""

import os
import pathlib
import subprocess
import sys
import tempfile

HERE = pathlib.Path(__file__).resolve().parent

LIB = """//! Plain Rattle
#![total]

mod behind;
mod within;

ghost { from Rattle.tiny.specs use nothing };

/// No goal: the index and the sum are checked, and nothing is said of the answer.
pub fn index(list: &[u8], i: usize) -> u8
    requires { i < length list.now }
    ensures { result ≡ nothing }
{ list[i] + 1 }

#[total]
pub fn slice(list: &[u8], n: usize) -> &[u8] { &list[n..2 * n] }

/// No goal, though it never ends.
#[partial]
pub fn forever() -> u8 { 'on: loop {} }

/// Nothing undefined happens in a panic.
#[partial]
pub fn wrong() -> u8 { panic!("wrong") }

pub fn unchecked(list: &[u8], i: usize) -> u8
    requires { i < length list.now }
{ unsafe { *list.get_unchecked(i) } }

pub fn text(bytes: Vec<u8>) -> String { unsafe { String::from_utf8_unchecked(bytes) } }

pub fn fine() -> String { unsafe { String::from_utf8_unchecked(Vec::new()) } }

#[partial]
pub fn adopted(number: i32) -> std::os::fd::OwnedFd {
    use std::os::fd::FromRawFd;
    unsafe {
        std::os::fd::OwnedFd::from_raw_fd(number)
    }
}

#[partial]
pub fn both(number: i32, list: &[u8]) -> std::os::fd::OwnedFd {
    use std::os::fd::FromRawFd;
    unsafe { list.get_unchecked(0); std::os::fd::OwnedFd::from_raw_fd(number) }
}

pub fn count(text: &str) -> usize { text.len() }
pub fn long() -> usize { count(include_str!("long.txt")) }

pub const LONG: &str = include_str!("long.txt");
pub fn constant() -> usize { count(LONG) }
"""
WITHIN = """#![dialect(Rattle)]
use std::os::linux;

pub fn sum(list: &[u64]) -> u64 {
    let mut it = 0;
    'all: for one in list { it += one; }
    it
}

#[partial]
#[unconfined]
pub fn random(buffer: &mut [u8]) -> isize { linux::getrandom(buffer, 0) }
"""
# Ghost state, and a lock that keeps a key. Whether two parts are of one state is for contracts to say, so in the copy nobody may be asked for it. What a closure does under the lock counts as anywhere.
BEHIND = """#![dialect(Rattle)]
use std::algebra::{Algebra, Element};
use std::cell::HasKey;
use std::sync::{Arc, KeyedMutex};

ghost { from Rattle.tiny.specs use fits };

pub struct Parts;

unsafe impl Algebra for Parts {
    ghost compose = { fits };
}

#[derive(Drop)]
pub struct Held {
    list: Vec<u8>,
    part: Element<Parts>,
}

/// Its key is in our specs.
impl /* of */ HasKey for Held {
    ghost Key = { ℕ };
    ghost key = { λ held. held.part.name };
}

pub fn made(list: Vec<u8>) -> (Element<Parts>, Arc<KeyedMutex<Held>>) {
    let (own, part) = Element::new().split();
    (own, Arc::new(KeyedMutex::new(Held { list, part })))
}

#[partial]
pub fn read<R, F: FnOnce(&[u8]) -> R>(own: Element<Parts>, held: &KeyedMutex<Held>, work: F) -> R
    requires { own.name ≡ held.now.first.part.name }
{
    held.with(move |held|
        requires { own.name ≡ held.old.part.name }
        ensures key { held.new.part.name ≡ held.old.part.name }
    {
        let part = std::mem::replace(&mut held.part, Element::new());
        held.part = own.join(part);
        work(&held.list)
    })
}

#[partial]
pub fn first(held: &KeyedMutex<Held>) -> u8 { held.with(|held| unsafe { *held.list.get_unchecked(0) }) }
"""
WANTED = """tiny: 23 functions, BROKEN
    crates/tiny/src/lib.rt:51: no proof can be generated yet for so long a string
unsafe (4):
crates/tiny/src/behind.rt:46  with of std
crates/tiny/src/lib.rt:28  get_unchecked of core
crates/tiny/src/lib.rt:30  from_utf8_unchecked of core
crates/tiny/src/lib.rt:45  get_unchecked of core
requires of Rattle's (1):
crates/tiny/src/within.rt:12  getrandom of std:
the prover's limits (1):
crates/tiny/src/lib.rt:49  no proof can be generated yet for so long a string
to be read by a person (2):
crates/tiny/src/lib.rt:37  unsafe {
crates/tiny/src/lib.rt:45  unsafe { list
verdict: broken crates=1 functions=23 left=6 unsafe=4 requires=1 limits=1 other=0 broken=1"""


def main():
    with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as folder:
        ours = pathlib.Path(folder) / "ours"
        src = ours / "crates/tiny/src"
        src.mkdir(parents=True)
        (src / "lib.rt").write_text(LIB)
        (src / "within.rt").write_text(WITHIN)
        (src / "behind.rt").write_text(BEHIND)
        (src / "long.txt").write_text("a" * 70_000)
        (ours / "crates/tiny/BUILD.bazel").write_text('rattle_library(\n    name = "tiny",\n    deps = ["@rattle//library/std"],\n)\n')
        code = f"import sys, pathlib, checked, compile, safety; checked.proved = set; compile.OURS = pathlib.Path({str(ours)!r}); sys.argv[1:] = ['tiny', '--out', {folder + '/out'!r}]; sys.exit(safety.main())"
        ran = subprocess.run([sys.executable, "-c", code], cwd=HERE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        missing = [it for it in WANTED.split("\n") if it not in ran.stdout]
        untouched = (src / "lib.rt").read_text() == LIB
    if missing or ran.returncode != 2 or not untouched:
        print(f"WRONG: exit {ran.returncode}, {'' if untouched else 'the source was changed, '}without {missing}:\n{ran.stdout}")
        return 1
    print(f"{len(WANTED.splitlines())} lines as they have to be")
    return 0


sys.exit(main())
