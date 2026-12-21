"""What the compiler refuses of the names in a contract and antt doesn't, as this tool lays a crate out in another way.

Each rule is the compiler's own, found in its source and compared with what it says: `test_names.py FOLDER --compiler`.
"""

import re

from contracts import Import
from source import Clause, Item, resolve
from values import quoted

PASTED = re.compile(r"let \$\w+ = (specs(?:\.\w+)*\.(\w+)) in\s")
PATH = re.compile(r"(?<![\w.«$-])[^\W\d][\w?'-]*(?:\.[^\W\d][\w?'-]*)+")
TOKEN = re.compile(r"[()\[\]{}⦃⦄⟦⟧,;]|[^\s()\[\]{}⦃⦄⟦⟧,;]+")
OPEN = dict(zip("([{⦃⟦", ")]}⦄⟧"))
CLOSE = set(OPEN.values())


def plain(text):
    return re.sub(r"(?<!\S)--[^\n]*", "", text)


def title(it):
    if it.kind != "impl":
        return f"{it.kind} {'::'.join(it.path)}"
    return "impl " + " for ".join(kind[1][-1][0] if kind[0] == "path" else kind[0] for kind in (it.trait, it.own) if kind)


def contracts(crate):
    """Each clause, ghost field and ghost member, as its module, what it is, its text and the names that hide an import in it.

    A closure's are left out."""
    for module in crate.modules:
        for it in module.all:
            for one in [it, *(getattr(it, "items", None) or [] if it.kind in ("impl", "trait") else [])]:
                name = title(it) if one is it else f"{one.kind} {one.name} of {title(it)}"
                hidden = {parameter[0] for parameter in getattr(one, "parameters", None) or []} | {"result"}
                for clause in getattr(one, "clauses", None) or []:
                    yield module, f"{clause.keyword}{' ' + clause.name if clause.name else ''} of {name}", clause, hidden
                for ghosts in [getattr(one, "ghosts", None) or [], *(variant[2] for variant in getattr(one, "variants", None) or [])]:
                    for ghost in ghosts:
                        for clause in ghost[1:3]:
                            if isinstance(clause, Clause):
                                yield module, f"ghost {ghost[0]} of {name}", clause, hidden


class Exports:
    """What each module of a crate's `specs/` passes on."""

    def __init__(self, named):
        self.named, self.read = named, {}

    def file(self, path):
        root, *inner = path.split(".")
        crate = self.named(inner[0]) if root == "Rattle" and len(inner) > 1 and inner[1] == "specs" else None
        if crate:
            for ending in (".antt.later", ".antt"):
                file = crate.folder / "specs" / ("/".join(inner[2:] or ["Lib"]) + ending)
                if file.exists():
                    return file
        return None

    def of(self, path):
        """Its modules by the names that others can use, the items that it passes on, the modules that it passes on whole, and those below it."""
        if path not in self.read:
            file, found = self.file(path), None
            if file:
                text, found = plain(file.read_text()), ({}, {}, [], set(), set())
                for other, alias in re.findall(r"^\s*pub use ([\w.-]+)[^\n]*?(?: as ([\w?'-]+))?\s*$", text, re.M):
                    found[0][alias or other.split(".")[-1]] = other
                for other, listed in re.findall(r"^\s*pub from ([\w.-]+)[^\n]*? use((?:[^\n]|\n )*)", text, re.M):
                    for one in listed.split(","):
                        name, _, alias = one.strip().partition(" as ")
                        if name == "*":
                            found[2].append(other)
                        else:
                            found[1][alias.strip() or name] = (other, name)
                found[3].update(re.findall(r"^\s*pub mod ([\w?'-]+)", text, re.M))
                found[4].update(re.findall(r"^\s*pub (?:data|record) ([\w?'-]+)", text, re.M))
            self.read[path] = found
        return self.read[path]

    def inside(self, path, name):
        """The module that `name` is in this one, False if it is one that can't be named from elsewhere, or None if it is something else."""
        if not (found := self.of(path)):
            return None
        modules, items, wholes, below, declared = found
        if name in modules:
            return modules[name]
        if name in items:
            return self.inside(*items[name]) or None
        for other in wholes:
            if at := self.inside(other, name):
                return at
        return False if name in below - declared else None


class Constructor:
    def __init__(self, name, owner, fields):
        self.name, self.owner, self.fields = name, owner, fields


class Names:
    def __init__(self, world, crate, named, checks):
        """`named` finds a crate by its name."""
        self.world, self.crate, self.checks = world, crate, checks
        self.exports, self.root = Exports(named), f"Rattle.{crate.name}.specs"
        self.constructors, self.owners = [], {}
        for it in crate.of_kind("struct", "enum"):
            owner = "-".join(it.path)
            self.owners |= {f"types.{owner}": owner, f"Rattle.{crate.name}.types.{owner}": owner}
            if it.kind == "struct" and not world.ring(it):
                continue
            for variant, fields, _, _ in it.variants:
                name = variant if it.kind == "enum" else "make"
                if len(fields) > 1 and not fields[0][0][0].isdigit():
                    self.constructors += [Constructor(one, owner, [field[0] for field in fields]) for one in (name, f"{owner}::{name}")]
        self.declared = self.functions()

    def functions(self):
        """The functions that specs/Lib.antt declares itself, and those that are named like a constructor in a module to which it gives a name."""
        found = set()
        for alias, path in [("", self.root), *((self.exports.of(self.root) or [{}])[0].items())]:
            file = self.exports.file(path)
            for name in re.findall(r"^\s*(?:[a-z]+ )*pub (?:abbrev |unfoldable |pattern )*(?!(?:mod|use|from|data|record|ruleset|syntax) )([^\s:]+)[^\n]*? :\s", plain(file.read_text()), re.M) if file else ():
                if not alias:
                    found.add(name)
                elif name == "make" or name[:1].isupper():
                    found.add(f"{alias}.{name}")
        return found

    def wrong(self):
        """The file, the line and the text of each. What a macro writes several times is said of the first."""
        found = {}
        for module, what, clause, hidden in contracts(self.crate):
            for text in [*self.pasted(clause), *self.modules(module, clause, hidden), *self.misplaced(module, clause)]:
                found.setdefault((module.file, clause.line, text), what)
        for check in self.checks:
            if " of a closure in " in check.what:
                for text in self.modules(check.module, check.clause, {name for name, _ in check.binders}):
                    found.setdefault((check.module.file, check.clause.line, text), check.what)
        for it in self.crate.impls():
            for text in self.owed(it):
                found.setdefault((it.module.file, it.line, text), title(it))
        return [(file, line, f"{what}: {text}") for (file, line, text), what in found.items()]

    def owed(self, it):
        """The ghost members that a trait gives no value, and that neither the impl nor an Impls.antt has. A derived impl's are the compiler's."""
        trait = resolve(it.module, [step[0] for step in it.trait[1]]) if it.trait else None
        if not isinstance(trait, Item) or it.own[0] != "path":
            return
        # The compiler calls it by the paths that the impl writes, as in `sync-impl-mst-Blocks-for-Path-holds`.
        name, own = ("-".join(step[0] for step in kind[1]) for kind in (it.trait, it.own))
        files = [file for of in ("specs", "proofs") for file in [self.crate.folder / of / "Impls.antt", *(self.crate.folder / of / "Impls").rglob("*.antt")] if file.exists()]
        written, given = "\n".join(plain(file.read_text()) for file in files), {ghost[0] for ghost in it.ghosts}
        for member, kind, value, _ in trait.ghosts:
            if value is None and member not in given and not re.search(rf"\bimpl-{name}(-[\w-]+)?-for-{own}(-[\w-]+)?-{member}(?![\w?'-])", written):
                full = "-".join([*it.module.path, f"impl-{name}-for-{own}-{member}"])
                yield f"it owes `{member}`, which {trait.name} leaves open. It can be a `ghost` in the impl, or `{full}` in specs/Impls.antt, or in proofs/Impls.antt if it is only a proof"

    def imports(self, module):
        while module:
            yield from (it for it in map(Import, module.imports) if it.is_known)
            module = module.parent if module.parent and module.parent.file == module.file else None

    # ---- Modules

    def pasted(self, clause):
        """A macro's `$name` that is given `specs::a::b` is `b` of the file specs/a.antt, whatever Lib.antt calls it."""
        for path, item in PASTED.findall(clause.text):
            module = self.root + path.removeprefix("specs").removesuffix(f".{item}")
            if not self.exports.file(module):
                yield f"module `{module}`: there is no such module. What a macro is given names a module by its file, and not by an alias from specs/Lib.antt"

    def modules(self, module, clause, hidden):
        """A path in a clause can go only through a module that the one before it passes on under that name. `pub mod` alone doesn't."""
        heads = {"specs": self.root}
        for it in reversed([*self.imports(module)]):
            heads |= {it.alias: it.path} if it.alias else {alias: self.exports.inside(it.path, name) for name, alias in it.names}
        for path in dict.fromkeys(PATH.findall(plain(PASTED.sub("", clause.text)))):
            head, *inner, _ = path.split(".")
            if head == "Rattle" and "Rattle" not in hidden:
                files = [it for it in (path.rsplit(".", count)[0] for count in range(1, len(inner))) if self.exports.file(it)]
                if files and files[0] not in (self.root, *heads.values()):
                    yield f"`{path}`: its whole path can stand here only if a `ghost {{ use {files[0]} }};` names the module"
                continue
            at = None if head in hidden else heads.get(head)
            for name in inner if at else ():
                before, at = at, self.exports.inside(at, name)
                if at is False:
                    file = self.exports.file(before)
                    yield f"`{path}`: module `{before}` has no `{name}` that can be named from here. It needs `pub use {before}.{name} as {name}` in {file.parent.name}/{file.name}"
                if not at:
                    break

    # ---- Constructors

    def misplaced(self, module, clause):
        """A name that ends like a variant with several named fields is taken for it, and has to be given those in order, each by its own name or
        as `_`. README.md of the compiler's proving/statements says which names it passes over."""
        tokens = [it.rstrip(".") or it for it in TOKEN.findall(plain(PASTED.sub("", clause.text)))]
        reported = set()
        for index, token in enumerate(tokens):
            for it in self.constructors:
                if token != it.name and not token.endswith(f".{it.name}") or token in reported:
                    continue
                given, end = arguments(tokens, index + 1)
                if all(field in (name, quoted(name), "_") for name, field in zip(it.fields, given)) and len(given) >= len(it.fields):
                    continue
                if self.is_of_another_type(token, it) or token.removeprefix("specs.") in self.declared and token.startswith("specs."):
                    continue
                if self.is_from_elsewhere(token, it, module) or ends_a_pattern(tokens, end) and self.has_another_count(it, given):
                    continue
                reported.add(token)
                spelled = " ".join([it.name, *map(quoted, it.fields)])
                hint = ", unless specs/Lib.antt declares it itself: `pub from` isn't enough" if token.startswith("specs.") else ""
                yield f"`{token}` is taken for the variant `{spelled}`, whose fields it has to list in order, each by its own name or `_`{hint}"

    def is_of_another_type(self, path, constructor):
        owner = self.owners.get(path.rpartition(".")[0])
        return ":" not in constructor.name and owner not in (None, constructor.owner)

    def is_from_elsewhere(self, path, constructor, module):
        own = f"Rattle.{self.crate.name}.types."
        if path.startswith(("types.", own)):
            return False
        (first, dot, rest), is_imported = path.partition("."), False
        for it in self.imports(module):
            for whole in [it.path] if it.alias == first else [f"{it.path}.{name}" for name, alias in it.names if alias == first]:
                if whole.startswith(own) and not self.is_of_another_type(whole + dot + rest, constructor):
                    return False
                is_imported = True
        return is_imported

    def has_another_count(self, constructor, given):
        """AnTT picks among constructors of one name, and a pattern has all the fields of the one that it picks."""
        count = len(constructor.fields)
        if len(given) <= count:
            return len(given) < count
        others = [it.fields[count] for it in self.constructors if it.name == constructor.name and len(it.fields) > count]
        return given[count][0] in "([" or given[count] in ("_", *others)


def arguments(tokens, at):
    """What a name is applied to, and where that ends. A level in braces is no argument."""
    found = []
    while at < len(tokens) and tokens[at] not in CLOSE | {",", ";", "|", "↦", "in", "with"}:
        begin, depth = at, 0
        while True:
            depth += (tokens[at] in OPEN) - (tokens[at] in CLOSE)
            at += 1
            if depth <= 0 or at >= len(tokens):
                break
        if tokens[begin] != "{":
            found.append(" ".join(tokens[begin:at]))
    return found, at


def ends_a_pattern(tokens, at):
    """Whether a case's left side, or an item of a tuple there, ends here."""
    while at < len(tokens) and tokens[at] == ")":
        at += 1
    if at < len(tokens) and tokens[at] == ",":
        while at < len(tokens) and tokens[at] not in ("↦", "|", "[", "]"):
            at += 1
    return at < len(tokens) and tokens[at] == "↦"
