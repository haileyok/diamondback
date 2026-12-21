"""Copies of our crates in which run-time checks stand where proofs are still missing. compile.py --checked uses it.

In plain Rattle nothing checks an index or an overflow at run time, since a proof has to. In a module with `#![dialect(Rust)]` both panic, and a panic ends
the process. So in a copy every module goes into that dialect, but for what proved.txt names. The source stays as it is.

This doesn't make a program safe. What is left are calls of functions with a `requires`, of the standard library's as well as ours, and `unsafe`.
"""

import pathlib
import re
import shutil
import sys

HERE = pathlib.Path(__file__).resolve().parent
sys.path[:0] = [str(HERE.parent), str(HERE.parent / "clauses")]
import source  # noqa: E402
from strip import CLAUSES, PAIRS, TOKEN, change, closed, is_blank, solid  # noqa: E402

PROVED = HERE / "proved.txt"
RUST, PLAIN = "#![dialect(Rust)]", "#![dialect(Rattle)]"
LIB = """from RattleGenerated.Prelude use ThisTarget
mod proofs ⦃this_target : ThisTarget⦄ where

MODULESpub from Rattle.core.specs.Lemmas.Auto use auto as default_tactic
"""

# What an `impl` of a trait of Rattle's has to say, whatever we say of our code. With this it says nothing: all values have the same key.
OWED = {"HasKey": "ghost Key = { ℕ }; ghost key = { λ _. 0 };"}
# What stands in the place of `std::algebra` where nothing is said, at the end of a crate's root. An `Element` is a part of some ghost state: it takes no room, its functions
# do nothing, and only a contract can say what it is worth. To join two parts Rattle's asks for a proof that they are of one state, and without our contracts nobody knows that.
NO_GHOSTS = """
// From tools/rattle/checked.py
mod no_ghosts {
    use std::marker::PhantomData;

    pub unsafe trait Algebra {}

    #[derive(Drop)]
    pub struct Element<A>(PhantomData<A>);

    impl<A> Element<A> {
        #[inline]
        pub fn new() -> Self {
            Element(PhantomData)
        }

        #[inline]
        pub fn split(self) -> (Self, Self) {
            (self, Element(PhantomData))
        }

        #[inline]
        pub fn join(self, _other: Self) -> Self {
            self
        }
    }
}
"""


def proved(path=PROVED):
    """The crates, as `crate`, and the modules, as `crate::module`, that keep the dialect that they have."""
    return {it for line in path.read_text().splitlines() if (it := line.partition("#")[0].strip())}


def dialects(tokens):
    """Where a dialect is chosen: the place of each such attribute, and the one behind it. It doesn't look into comments and texts."""
    at = 0
    while at < len(tokens):
        if tokens[at] == "#" and tokens[bang := solid(tokens, at + 1)] == "!" and tokens[opened := solid(tokens, bang + 1)] == "[":
            end = closed(tokens, opened)
            if tokens[solid(tokens, opened + 1)] == "dialect":
                yield at, end
                at = end
                continue
        at += 1


def without_drop(tokens):
    """Takes the bound `Drop` from the parameters of each `impl`, as in `impl<T: Drop + Copy>`. In plain Rattle a type may be one that has to be used up, so code that lets a
    value of it go has to ask for `Drop`. The Rust dialect asks for it of every parameter by itself, so nothing is lost, and refuses an `impl` that says it. It takes the bound of
    a function or a type. In a `where` it stays, and the compiler says so.
    """
    for start in [at for at, it in enumerate(tokens) if it == "impl"]:
        at, depth = solid(tokens, start + 1), 0
        if tokens[at : at + 1] != ["<"]:
            continue
        found = [(None, at)]  # what comes next, one after the other, up to the bracket that closes this one
        while at < len(tokens) and (depth or len(found) == 1):
            if tokens[at] in PAIRS:
                at = closed(tokens, at) - 1
            is_arrow = tokens[at] == ">" and tokens[at - 1] in ("-", "=")
            depth += (tokens[at] == "<") - (tokens[at] == ">" and not is_arrow)
            found.append((tokens[at] if depth == 1 else None, at))
            at = solid(tokens, at + 1)
        for (before, comma), (it, place), (after, plus) in zip(found[1:], found[2:], found[3:]):
            if it != "Drop" or before not in (":", "+") or before == ":" == tokens[comma - 1]:
                continue
            if before == "+" or after != "+":
                tokens[comma] = tokens[place] = ""
            else:
                tokens[place] = tokens[plus] = ""


def in_dialect(text, wanted, is_root):
    """The text with each dialect that it chooses made this one. A root chooses it in any case. No line gets another number."""
    tokens = [it[0] for it in TOKEN.finditer(text)]
    found = list(dialects(tokens))
    for start, end in found:
        lines = "".join(tokens[start:end]).count("\n")
        tokens[start:end] = [wanted + "\n" * lines, *[""] * (end - start - 1)]
    if wanted == RUST:
        without_drop(tokens)
    # A crate's root has it before anything else, and all of its modules take it over from there.
    is_first = found and not any(not is_blank(it) for it in tokens[: found[0][0]])
    return ("" if is_first or not is_root else f"{wanted} ") + "".join(tokens)


def module_of(file, folder):
    """`crate::a::b` for the file src/a/b.rt or src/a/b/mod.rt of a crate."""
    parts = [folder.parent.name, *file.relative_to(folder).with_suffix("").parts]
    return "::".join(parts[:-1] if parts[-1] in ("lib", "main", "mod") else parts)


def copy(ours, target, kept, rewritten=lambda text: text, folders=("src",)):
    """Copies crates/ of the checkout `ours` to `target`, and says what stays plain there. `rewritten` is for the crates that aren't in `kept`."""
    shutil.rmtree(target, ignore_errors=True)
    known, plain = set(), []
    for build in sorted((ours / "crates").glob("*/BUILD.bazel")):
        crate, to = build.parent, target / "crates" / build.parent.name
        for folder in folders:
            if (crate / folder).is_dir():
                shutil.copytree(crate / folder, to / folder)
        shutil.copy(build, to)
        for file in sorted((to / "src").rglob("*.r[ts]")):
            module, is_root = module_of(file, to / "src"), file.parent == to / "src" and file.stem in ("lib", "main")
            known.add(module)
            text = file.read_text()
            if file.suffix == ".rs":
                continue  # always in the Rust dialect, and it can't say so
            if crate.name in kept or module in kept:
                plain.append(module)
                if module in kept and not is_root and not list(dialects([it[0] for it in TOKEN.finditer(text)])):
                    text = f"{PLAIN} {text}"
            else:
                text = in_dialect(text, RUST, is_root)
            file.write_text(text if crate.name in kept else rewritten(text))
    if missing := sorted(kept - known):
        raise SystemExit(f"{PROVED} names {', '.join(missing)}, which isn't there")
    return plain


# Bounds that promise nothing which a proof could build on. What a closure is asked for and gives stands in a `requires`.
EMPTY = {"Copy", "Fn", "FnMut", "FnOnce", "Send", "Sized", "Sync", "Unpin"}


def exposed(ours, kept):
    """What stays plain and could be broken by code of ours that has no proof: a line for each, none if all is well.

    A proof takes what is asked of a caller for granted. So nothing that another crate can reach may ask for anything, unless all crates that need this one stay plain
    too. It is asked by a `requires`, by a ghost that the caller gives, by a condition on a type whose fields anybody can set, and by a bound, since the trait may
    promise something of a type that is the caller's. What may be within reach counts. Of a module that stays plain without its crate, all that is in it counts.
    """
    needs = {it.parent.name: set(re.findall(r'"//crates/([^"/:]+)"', it.read_text())) for it in (ours / "crates").glob("*/BUILD.bazel")}
    found = []
    for name in sorted({it.partition("::")[0] for it in kept} & set(needs)):
        users = set()
        while more := {it for it in needs if needs[it] & {name, *users}} - users:
            users |= more
        if name in kept and users <= kept:
            continue
        crate = source.Crate(name, ours / "crates" / name, lambda _: None)
        faults = {(file, line, f"can't be read here: {what}") for file, line, what in crate.problems}
        if name in kept:
            within = within_reach(crate, needs[name], faults)
        else:
            within = [it for it in crate.of_kind("fn", "struct", "enum", "impl", "trait") if repr(it.module) in kept]
            within += [member for it in within if it.kind in ("impl", "trait") for member in it.items if member.kind == "fn"]
        for it in within:
            what, asks = f"{it.module}::{it.name}" if it.name else f"an impl in {it.module}", []
            if it.kind == "fn":
                asks += ["a `requires`"] * any(clause.keyword == "requires" for clause in it.clauses)
                asks += [f"the ghost `{ghost}`" for ghost, kind, value, _ in it.ghosts if kind and not value]
            for _, fields, ghosts, _ in getattr(it, "variants", []):
                if it.kind == "enum" or name not in kept or any(field[2] == source.PUBLIC for field in fields):
                    asks += [f"the condition `{ghost}`, with fields that others can set" for ghost, kind, value, _ in ghosts if kind and not value]
            asks += [f"the bound `{bound}`" for bound in sorted(bounds_of(it) - EMPTY)]
            faults |= {(it.module.file, it.line, f"{what} has {ask}") for ask in asks}
        found += [f"{file.relative_to(ours)}:{line}: {what}" for file, line, what in sorted(faults)]
    return found


def bounds_of(it):
    """The names of the traits that a function, a type or an impl asks of a type, `dyn` for one that it takes as an object."""
    found = set()

    def look(types):
        for one in types:
            if isinstance(one, (tuple, list)):
                if one and one[0] == "impl":
                    note(one[1])
                elif one and one[0] == "dyn":
                    found.add("dyn")
                look(one)

    def note(bounds):
        found.update(bound[1][-1][0] for bound in bounds if bound[0] == "path")
        look(bounds)

    for given in it.generics:
        if given[0] == "type":
            note(given[2])
    for _, bounds in it.where:
        note(bounds)
    look(kind for _, kind in getattr(it, "parameters", []))
    return found


def within_reach(crate, others, faults):
    """The functions, types, impls and traits of a crate that another one may use. A `pub use` that can't be followed goes to `faults`."""
    found, seen = [], set()

    def enter(module):
        if id(module) in seen:
            return
        seen.add(id(module))
        for it in module.all:
            if getattr(it, "is_public", None) != source.PUBLIC:
                continue
            if it.kind == "fn":
                found.append(it)
            elif it.kind == "mod":
                follow(it, it.name, [module.types.get(it.name)])
            elif it.kind == "use" and it.target[0] != "::" and (it.target[0] in module.types or it.target[0] not in {"alloc", "core", "std", *others}):
                follow(it, "::".join(it.target), [source.resolve(module, it.target, of) for of in ("types", "values")])

    def follow(it, name, targets):
        if not any(targets):
            faults.add((it.module.file, it.line, f"can't be followed here: {it.kind} {name}"))
        for target in targets:
            if isinstance(target, source.Module):
                enter(target)
            elif isinstance(target, source.Item) and target.kind == "fn":
                found.append(target)

    enter(crate.root)
    # A value may get out in many ways, whether or not its type can be named. So all methods that are `pub` count, and all of a trait that isn't the crate's own secret.
    found += [it for it in crate.of_kind("struct", "enum", "trait") if it.is_public == source.PUBLIC]
    for it in crate.of_kind("impl", "trait"):
        trait = it if it.kind == "trait" else it.trait and source.resolve(it.module, [part for part, _ in it.trait[1]])
        if not isinstance(trait, source.Item) or trait.is_public == source.PUBLIC:
            members = [member for member in it.items if member.kind == "fn" and (it.kind == "trait" or it.trait or member.is_public == source.PUBLIC)]
            found += [*members, *[it] * bool(members and it.kind == "impl")]
    return found


def to_prove(ours, target):
    """Copies crates/ to `target` in the form in which safety.py proves them, and names those that keep all that is said of them: what proved.txt has.

    A crate that isn't there has checks at run time instead, and says nothing of itself. Of its proofs only proofs/Safety.antt is left, whose answers need no
    contract of ours, beside the library's own tactic.
    """
    whole = proved()
    if modules := sorted(it for it in whole if "::" in it):
        raise SystemExit(f"{PROVED} names {', '.join(modules)}, and only a whole crate can keep its contracts here")
    copy(ours, target, whole, without_contracts)
    for build in sorted((target / "crates").glob("*/BUILD.bazel")):
        name, proofs = build.parent.name, build.parent / "proofs"
        if name in whole:
            for folder in ("specs", "proofs"):
                shutil.copytree(ours / "crates" / name / folder, build.parent / folder)
            continue
        root = next(it for it in (build.parent / "src/lib.rt", build.parent / "src/main.rt") if it.exists())
        if any("crate::no_ghosts::" in it.read_text() for it in (build.parent / "src").rglob("*.rt")):
            root.write_text(root.read_text() + NO_GHOSTS)
        # A crate may say that it isn't proved yet, and that is about contracts that aren't in the copy.
        text = re.sub(r"^.*\bproved = False\b.*\n", "", build.read_text(), flags=re.M)
        if not re.search(r"\bconst_eval = True\b", text):
            # In the Rust dialect a constant's arithmetic needs it.
            text = re.sub(r"\n\)\s*$", "\n    const_eval = True,\n)\n", text)
        build.write_text(text)
        proofs.mkdir()
        safety = ours / "crates" / name / "proofs/Safety.antt"
        if safety.exists():
            shutil.copy(safety, proofs)
        (proofs / "Lib.antt").write_text(LIB.replace("MODULES", "pub mod Safety\n\n" if safety.exists() else ""))
    return whole


def without_contracts(text):
    """The same code, of which nothing is said: no clause, invariant, model or `total`. No line gets another number.

    Our own `requires` go too. What a body needs one for is an index or an overflow, which are checked here, or a call of what has a `requires` itself, and that
    call's goal stays.

    Ghost state goes with them, as OWED and NO_GHOSTS have it.
    """
    ts, out, i = [it[0] for it in TOKEN.finditer(text)], [], 0
    while i < len(ts):
        if ts[i] == "use" and (path := re.match(r"use\s+(?:core|std)::algebra::", "".join(ts[i : i + 12]))):
            ts[i : i + len(TOKEN.findall(path[0]))] = ["use", " ", "crate", ":", ":", "no_ghosts", ":", ":"]
        if ts[i] == "impl" and (owed := OWED.get(implemented(ts, i))):
            opened = ts.index("{", i)  # its other members come after this, without what is said there
            out += [*ts[i:opened], "{ ", owed]
            i = opened + 1
            continue
        found = is_contract(ts, i) and change(ts, i, ())
        end = found[0] if found else i + 1
        out.append(found[1] + "\n" * "".join(ts[i:end]).count("\n") if found else ts[i])
        i = end
    return "".join(out)


def implemented(ts, i):
    """The last name of the trait that the `impl` at i is of, without what is in its brackets, or nothing."""
    end = next((at for at in range(i, len(ts)) if ts[at] in ("{", ";")), i)
    header = "".join(it for it in ts[i:end] if not it.startswith(("//", "/*")))
    found = re.fullmatch(r"impl\s*(?:<.*>)?\s*(?:\w+\s*::\s*)*(\w+)\s*(?:<.*>)?\s+for\s.*", header, re.S)
    return found and found[1]


def is_contract(ts, i):
    """Whether what strip.py would change here is a contract, and not something that rustc lacks."""
    if ts[i] == "#":
        opened = solid(ts, i + 1)
        opened = solid(ts, opened + 1) if ts[opened] == "!" else opened
        return ts[opened] == "[" and ts[solid(ts, opened + 1)] in ("total", "never_panics", "partial")
    if ts[i] == "use":
        return bool(re.fullmatch(r"use (?:core|std)::marker::Model", "".join(ts[i : ts.index(";", i)])))
    return ts[i] in CLAUSES or ts[i] in ("ghost", "prove", "impl", "unsafe")
