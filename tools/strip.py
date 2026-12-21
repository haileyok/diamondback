#!/usr/bin/env python3
"""Turns our Rattle into Rust that rustc takes, by leaving out what only Rattle has.

    tools/strip.py FROM TO          every file of the folder FROM, such as crates/x/src, into TO, with .rs instead of .rt
    tools/strip.py --list FROM      what it would take out or rewrite there, with file and line, and writes nothing

It changes what is listed here and nothing else, and every line keeps its number: an error in TO/x.rs:12 is one in FROM/x.rt:12.
What it takes out or rewrites is what rustc can't tell us about, so with each stands what the Rattle compiler may still say.

  Taken out                                         so rustc says nothing about
  1. requires, ensures, total_if, panics_only_if,   whether a contract holds, or is even well formed. A caller that breaks a `requires`
     canceled, always, spec, with their { .. }      isn't noticed, unless the stand-in for std asserts it
  2. ghost { .. };  ghost x: { .. },                invariants of types, models, and what proofs import
     ghost x = { .. };  ghost x: { .. } = { .. };
  3. prove! { .. };                                 the same
  4. impl Model for .. { .. }, impl Owns for ..,    models
     and the import of Model
  5. #[total] #[never_panics] #[partial]            whether the code ends, panics or does IO where it says that it doesn't
     #[unconfined], also as #![..]
  6. #![targets(..)]                                `n as u32` and the like, which have to be proved to fit
  7. #![dialect(Rust)]                              which modules are in which dialect: in plain Rattle nothing checks an index or an overflow at run
                                                    time, and `lock()` gives a guard and not a Result, so `lock().unwrap()` is right in the Rust dialect only
  8. #[may_dangle] #[no_more]                       what they allow
  9. Drop in #[derive(..)]                          a value of a type without Drop that goes out of scope. Under Rattle that is an error (types are
                                                    linear), under rustc every type may be dropped. A missing derive(Drop) shows up only there
 10. `: Drop` and `+ Drop` in bounds and dyn types  the same

  Rewritten                                         so rustc says nothing about
 11. use std::os::linux;                            whether the real module has the call, and what it requires. The stand-in (crate linux_shim) has
     becomes: use linux_shim as linux;              the signatures as their authors copied them
 12. read_vectored_with in use std::io::{..};       the same
     becomes: use linux_shim::read_vectored_with;
 13. #![targets(..)] in lib.rt or main.rt           nothing more. It only stands there because nightly Rust wants to be asked for SIMD
     becomes: #![feature(portable_simd)]
     if a file of the folder names std::simd
 14. use std::signal::..;                           the same as for 11
     becomes: use linux_shim::signal::..;
 15. use std::algebra::..;  use std::cell::{..}     whether what stands behind a `KeyedMutex` is what the ghost state says. The stand-in (tools/ghosts.rs, a part of
     with HasKey or Seen;  KeyedMutex in            linux_shim) has a Mutex, and types without a size for the rest
     use std::sync::{..};
     becomes: use linux_shim::ghosts::..;
 16. use std::alloc::release_kept;                  that Rattle's heap gives back what it keeps. The stand-in does nothing: glibc has settings for that
     becomes: use linux_shim::release_kept;

Files that aren't .rt are copied as they are, since include_str! may read them.

And whatever it does or doesn't touch, that rustc takes the result doesn't mean that Rattle will. Rattle's std lacks many methods that Rust's has, and
rustc's borrow checker, type inference and pattern matching are not Rattle's.
"""

import pathlib
import re
import sys

MARKS = {"total", "never_panics", "partial", "unconfined", "targets", "dialect", "may_dangle", "no_more"}
CLAUSES = {"requires", "ensures", "total_if", "panics_only_if", "canceled", "always", "spec"}
GHOST_TRAITS = re.compile(r"(?:unsafe\s+)?impl\s*(?:<.*>)?\s*(?:Model|Owns)\s+for\b", re.S)
TOKEN = re.compile(
    r"""//[^\n]*                                        # comments
      | /\*.*?\*/
      | b?r(?P<h>\#*)".*?"(?P=h)                        # strings
      | b?"(?:\\.|[^"\\])*"
      | b?'(?:\\(?:x..|u\{[^}]*\}|.)|[^'\\\n])'         # characters
      | '?\w+                                           # lifetimes and words
      | \s+
      | .""",
    re.S | re.X,
)
# What nightly Rust has to be asked for, and how to see that a crate uses it.
FEATURES = {"portable_simd": re.compile(r"\b(?:std|core)::simd\b")}
PAIRS = {"{": "}", "(": ")", "[": "]"}


def is_blank(token):
    return token.isspace() or token.startswith(("//", "/*"))


def solid(ts, i):
    """The first place from i that is neither space nor comment."""
    while i < len(ts) and is_blank(ts[i]):
        i += 1
    return i


def closed(ts, i):
    """The place behind the bracket that closes the one at i."""
    opens, closes, depth = ts[i], PAIRS[ts[i]], 0
    for j in range(i, len(ts)):
        depth += (ts[j] == opens) - (ts[j] == closes)
        if depth == 0:
            return j + 1
    raise SyntaxError("nothing closes " + opens)


def next_block(ts, i):
    """The place behind the next { .. }."""
    while ts[i] != "{":
        i += 1
    return closed(ts, i)


def with_end(ts, i, ends):
    """i, or the place behind the separator that follows."""
    j = solid(ts, i)
    return j + 1 if j < len(ts) and ts[j] in ends else i


def imports(statement):
    """What a `use` becomes, or None if it stays."""
    if re.fullmatch(r"use (?:core|std)::marker::Model;", statement):
        return ""
    if statement == "use std::os::linux;":
        return "use linux_shim as linux;"
    if signal := re.fullmatch(r"use std::(signal::.*);", statement, re.S):
        return f"use linux_shim::{signal[1]};"
    if statement == "use std::alloc::release_kept;":
        return "use linux_shim::release_kept;"
    if statement == "use std::io::read_vectored_with;":
        return "use linux_shim::read_vectored_with;"
    names = re.fullmatch(r"use std::io::\{([^{}]*)\};", statement)
    if names and re.search(r"\bread_vectored_with\b", names[1]):
        rest = [name.strip() for name in names[1].split(",") if name.strip() not in ("", "read_vectored_with")]
        return "use linux_shim::read_vectored_with; use std::io::{%s};" % ", ".join(rest)
    if re.match(r"use std::algebra::", statement) or re.fullmatch(r"use std::cell::(?:\{(?:HasKey|Seen|[\s,])*\}|HasKey|Seen);", statement):
        return re.sub(r"std::(?:algebra|cell)", "linux_shim::ghosts", statement)
    names = re.fullmatch(r"use std::sync::\{([^{}]*)\};", statement)
    if names and re.search(r"\bKeyedMutex\b", names[1]):
        rest = [name.strip() for name in names[1].split(",") if name.strip() not in ("", "KeyedMutex")]
        return "use linux_shim::ghosts::KeyedMutex; use std::sync::{%s};" % ", ".join(rest)
    return None


def change(ts, i, features):
    """If something that rustc shouldn't see begins at i: where it ends, and what stands there instead."""
    word, j = ts[i], solid(ts, i + 1)
    following = ts[j] if j < len(ts) else ""
    if word == "#":
        k = solid(ts, j + 1) if following == "!" else j
        if ts[k] != "[":
            return None
        name, end = ts[solid(ts, k + 1)], closed(ts, k)
        if name == "targets" and following == "!" and features:
            return end, "#![feature(%s)]" % ", ".join(features)
        if name in MARKS:
            return end, ""
        if name == "derive":
            listed = "".join(t for t in ts[k:end] if not is_blank(t))[len("[derive(") : -len(")]")].split(",")
            if "Drop" in listed:
                names = [name for name in listed if name not in ("", "Drop")]
                return end, "#[derive(%s)]" % ", ".join(names) if names else ""
    elif word in CLAUSES:
        k = solid(ts, j + 1) if following == "*" else j
        if re.fullmatch(r"\w+", ts[k]):
            k = solid(ts, k + 1)
        if ts[k] == "{":
            return closed(ts, k), ""
    elif word == "ghost":
        end = next_block(ts, j)
        if ts[solid(ts, end)] == "=":
            end = next_block(ts, end)
        return with_end(ts, end, ",;"), ""
    elif word == "prove" and following == "!":
        return with_end(ts, closed(ts, solid(ts, j + 1)), ";"), ""
    elif word == "impl" or word == "unsafe" and following == "impl":
        k = j
        while ts[k] not in "{;(":
            k += 1
        if ts[k] == "{" and GHOST_TRAITS.match("".join(ts[i:k])):
            return closed(ts, k), ""
    elif word == "+" and following == "Drop":
        return j + 1, ""
    elif word == ":" and following == "Drop" and ts[i - 1] != ":":
        k = solid(ts, j + 1)
        return (solid(ts, k + 1), ": ") if ts[k] == "+" else (j + 1, ":")
    elif word == "use":
        end = ts.index(";", i) + 1
        instead = imports("".join(ts[i:end]))
        if instead is not None:
            return end, instead
    return None


def features_of(folder):
    texts = [path.read_text() for path in folder.rglob("*.rt")]
    return [name for name, sign in FEATURES.items() if any(sign.search(text) for text in texts)]


def convert_file(path, folder):
    """`convert`, for a file of a crate whose src is this folder."""
    features = features_of(folder) if path.parent == folder and path.name in ("lib.rt", "main.rt") else []
    text, changes = convert(path.read_text(), features)
    if features and "#![feature(" not in text:
        sys.exit(f"{path} needs a line #![targets(..)], which becomes #![feature({', '.join(features)})]")
    return text, changes


def convert(text, features=()):
    """The Rust, and what was changed: (line, what stood there, what stands there now)."""
    ts, out, changes, i, line = [m.group(0) for m in TOKEN.finditer(text)], [], [], 0, 1
    while i < len(ts):
        found = change(ts, i, features)
        end, instead = found or (i + 1, ts[i])
        was = "".join(ts[i:end])
        lines = was.count("\n")
        if found:
            changes.append((line, was, instead))
            instead += "\n" * (lines - instead.count("\n"))
        out.append(instead)
        line += lines
        i = end
    return "".join(out), changes


def strip(text):
    return convert(text)[0]


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    if sys.argv[1] == "--list":
        folder = pathlib.Path(sys.argv[2])
        for path in sorted(folder.rglob("*.rt")):
            for line, was, now in convert_file(path, folder)[1]:
                print(f"{path}:{line}: {' '.join(was.split())}" + (f"  =>  {now}" if now else ""))
        return
    source, target = map(pathlib.Path, sys.argv[1:])
    if not any(source.rglob("*.r[ts]")):
        sys.exit(f"{source} has no code")
    made = set()
    for path in sorted(p for p in source.rglob("*") if p.is_file()):
        to = target / path.relative_to(source)
        content = path.read_bytes()
        if path.suffix == ".rt":
            to, content = to.with_suffix(".rs"), convert_file(path, source)[0].encode()
        made.add(to)
        to.parent.mkdir(parents=True, exist_ok=True)
        if not to.exists() or to.read_bytes() != content:  # an untouched file isn't compiled again
            to.write_bytes(content)
    for path in target.rglob("*"):
        if path.is_file() and path not in made:
            path.unlink()


if __name__ == "__main__":
    main()
