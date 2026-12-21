"""Lays out antt projects for a crate's clauses, runs antt, and says what it found in terms of the source."""

import json
import os
import pathlib
import re
import shutil
import subprocess
import sys

sys.path.append(str(pathlib.Path(__file__).resolve().parents[1]))
import paths  # noqa: E402
from contracts import PATHS, WORD, Clause, Import, Reader, planted
from names import Names, contracts, plain
from source import CLAUSES, Crate, Problem, Rule, lex, resolve
from values import VOCABULARY, World, dashed, quoted, type_arguments, values_name

LIBRARY = ("core", "alloc", "std", "os", "global", "heap", "arena", "bump", "access")
DIAGNOSTIC = re.compile(r"^(?P<file>\S+?\.antt):(?P<line>\d+):(?P<column>\d+): (?P<text>.*)$")
UNREAD = "this tool couldn't read"


def without_impls(folder, names):
    """`specs/Impls.antt` is no part of `specs`: the compiler has it as `crate.impls`, and its own contracts step is what checks it."""
    is_top = pathlib.Path(folder).name == "specs"
    return {it for it in names if it == "Invariants.antt" or is_top and it in ("Impls.antt", "Impls")}


class Text:
    """A file being written, which knows where each line is from."""

    def __init__(self):
        self.lines, self.origins = [], {}

    def add(self, text="", origin=None):
        for line in text.split("\n"):
            self.lines.append(line)
            if origin:
                self.origins[len(self.lines)] = origin

    def clause(self, clause, file, check, replace, pad=4):
        """A piece of the source, each line of which stands for its own."""
        rows = clause.lines()
        left = min((column for _, _, column in rows), default=0)
        for text, line, column in rows:
            for word, by in replace.items():
                text = re.sub(WORD % re.escape(word), lambda _: by, text)
            self.lines.append(" " * (pad + column - left) + text)
            self.origins[len(self.lines)] = (file, line, "clause", check)

    def __str__(self):
        return "\n".join(self.lines) + "\n"


def flat(kind):
    return " ".join(re.sub(r"--[^\n]*", "", kind.text).split()) if isinstance(kind, Clause) else kind


class Tool:
    def __init__(self, rattle, root, folder, work, options):
        self.rattle, self.root, self.folder, self.options = rattle, root, folder, options
        self.crates = {}
        self.crate = self.open(folder)
        self.work = work / self.crate.name
        base = rattle / "logic/generated"
        self.generated = json.loads((base / "antt-project.json").read_text())
        self.mounts = {name: str((base / path).resolve()) for name, path in self.generated.get("mounts", {}).items()}
        self.mounts |= {self.generated["name"]: str(base), "text": str(rattle.parent / "antt/lib/native-text")}
        for file in (rattle / "logic").rglob("antt-project.json"):
            if "tests" not in file.parts:
                self.mounts.setdefault(json.loads(file.read_text())["name"], str(file.parent))
        self.mounts["reals"] = str(rattle.parent / "antt/lib/reals")
        self.prelude, self.origin = read_prelude((base / "src/Prelude.antt").read_text())
        self.dropped, self.opaque = set(), set()

    # ---- Crates

    def open(self, folder):
        folder = folder.resolve()
        if folder not in self.crates:
            self.crates[folder] = None
            beside = dependencies(folder, self.rattle, self.root)
            name = beside.pop(None)

            def find(other):
                if other in beside:
                    return self.open(beside[other])
                if other == name:
                    return self.crates[folder]
                if other in LIBRARY and (self.rattle / "library" / other / "src").is_dir():
                    return self.open(self.rattle / "library" / other)
                if (self.root / "crates" / other / "src").is_dir() and self.root in folder.parents:
                    return self.open(self.root / "crates" / other)
                return None

            self.crates[folder] = Crate(name, folder, find, folder.parent == (self.rattle / "library").resolve())
            self.crates[folder].beside = set(beside)
        return self.crates[folder]

    def named(self, name):
        opened = [it for it in self.crates.values() if it]
        return next((it for it in opened if it.name == name), None) or next((found for it in opened if (found := it.find(name))), None)

    # ---- Texts

    def header(self, module, crate, is_specs=True):
        """What a source module's AnTT sees, but for `types`."""
        text = Text()
        listed = [Import(it) for it in reader_scope(module)]
        mine = {alias for it in listed for _, alias in it.names}
        names = [name for name in self.prelude if name not in mine]
        text.add("from RattleGenerated.Prelude use\n    " + ", ".join(names))
        for line in VOCABULARY.strip().split("\n"):
            text.add(line)
        aliases = {}
        for it in listed:
            origin = (module.file, it.clause.line, "import", it)
            if id(it.clause) in self.dropped or not it.is_known:
                continue
            if it.alias:
                aliases[it.path] = it.alias
            text.add(" ".join(it.clause.text.split()), origin)
        if is_specs and (crate.folder / "specs").is_dir():
            if f"Rattle.{crate.name}.specs" not in aliases:
                text.add(f"use Rattle.{crate.name}.specs as specs")
        return text, aliases

    def imports(self, text, used, aliases, crate):
        """`use` lines for the generated modules that terms name, and what to call each."""
        called = {}
        for it in sorted(used | {f"{crate.name}-types"}):
            if it.startswith("traits-"):
                _, other, name = f"{it}-".split("-", 2)
                text.add(f"use Rattle.{other}.traits.{name.strip('-') or 'root'} as {it}")
                continue
            other, _, kind = it.rpartition("-")
            path = f"Rattle.{other}.{kind}"
            if path in aliases:
                called[it] = aliases[path]
            elif it == f"{crate.name}-types":
                called[it] = "types"
                text.add(f"use {path} as types")
            else:
                text.add(f"use {path} as {it}")
        return called

    def clause_module(self, module, checks):
        text, aliases = self.header(module, self.crate)
        used = set().union(*(check.used for check in checks))
        called = self.imports(text, used, aliases, self.crate)
        text.add()
        checks = [check for check in checks if check.name not in self.dropped]
        if checks:
            text.add("mod _ ⦃this_target : the-Target⦄ where")
        for check in checks:
            self.definition(text, check, called, check.clause, check.name)
        return text

    def definition(self, text, check, called, clause, name):
        def term(kind):
            it = flat(kind)
            for old, new in called.items():
                it = re.sub(WORD % re.escape(old), new, it)
            return re.sub(r"@(\d+)@", lambda m: self.reader.checks[int(m[1])].name, it)

        binders = [(quoted(name), term(kind)) for name, kind in check.binders if name != "_"]
        origin = (check.module.file, check.clause.line, "what it sees", check)
        # A parameter that is called `types` hides `types` from the clause, but not from the types of the others.
        apart = {n for n, _ in binders} & {"types", "specs"}
        outer = [(f"{n}_" if n in apart else n, kind) for n, kind in binders]
        text.add("")
        replace = {word: term(by) for word, by in check.replace.items()}
        begin = f"  {name} : " + "".join(f"({n} : {kind}) → " for n, kind in outer)
        if check.goal == "a type" and not apart:  # of any universe, which only a parameter's type may be
            text.add(begin + "(_ :", origin)
            text.clause(clause, check.module.file, check, replace, 6)
            text.add("    ) → Unit {0}", origin)
            text.add("  " + " ".join([name, *(n for n, _ in binders), "_ = tt"]), origin)
        else:
            text.add(begin + ("Type 0" if check.goal == "a type" else term(check.goal)), origin)
            text.add("  " + " ".join([name, *(n for n, _ in binders), "="]), origin)
            text.clause(clause, check.module.file, check, replace, 6)

    def traits_module(self, records):
        module = records[0]["module"]
        text, aliases = self.header(module, module.crate)
        used = set().union(*(record["used"] for record in records)) - {"-".join(["traits", module.crate.name, *module.path])}
        called = self.imports(text, used, aliases, module.crate)

        def term(kind):
            it = flat(kind)
            for old, new in called.items():
                it = re.sub(WORD % re.escape(old), new, it)
            return it

        for record in records:
            trait, own = record["item"], record["own"]
            names, binders = [n for n, _ in own], [f"({n} : {k})" for n, k in own]
            rows = []
            for name, kind, check in record["members"]:
                full = f"{trait.name}-{name}-Type"
                origin = (module.file, check.clause.line if check else trait.line, "clause", check)
                text.add("")
                level = "Type 1" if "Type 0" in flat(kind) else "Type 0"
                text.add(f"abbrev pub {full} : {' → '.join([*binders, level])}", origin)
                text.add(f"{' '.join([full, *names])} = {term(kind)}", origin)
                binders.append(f"({name} : {' '.join([full, *names])})")
                rows.append((f"  pub {name} : {' '.join([full, *names])}", origin))
                names.append(name)
            text.add("")
            text.add(f"pub record {trait.name}-Members {' '.join(f'({n} : {k})' for n, k in own)} : Type 1 where")
            for row, origin in rows:
                text.add(row, origin)
        return text

    def models_modules(self, crate, order):
        """One for each source module that has a model, as its `Value` is written in that module's words."""
        modules, texts, facade = {}, {}, Text()
        for it, impl, value in order:
            modules.setdefault(id(impl.module), (impl.module, []))[1].append((it, impl, value))
        for module, rows in modules.values():
            is_library = crate.is_lazy
            is_opaque = is_library and id(module) in self.opaque
            text, aliases = self.header(module, crate, not is_library)
            replace = {}
            if is_library and not is_opaque:
                for _, _, value in rows:
                    if value:
                        replace |= self.library_names(crate, value.text, text)
            text.add(f"use Rattle.{crate.name}.types as types")
            for it, impl, value in rows:
                name = values_name(it)
                arguments = [a[1][0][0] if a and a[0] == "path" and len(a[1]) == 1 else "_" for a in type_arguments(it, impl.own[1][-1][1])]
                origin = (module.file, value.line if value else impl.line, "a model", None)
                text.add("")
                if is_opaque:
                    binders = "".join(f" (T{index} : Type 0)" for index in range(len(arguments)))
                    text.add(f"pub data {name}{binders} : Type 0 where\n  {name}-unknown : {name}{''.join(f' T{index}' for index in range(len(arguments)))}", origin)
                    self.world.note(crate, f"what a clause sees of {'::'.join(it.path)} needs types that only the compiler generates, so it stands as a type of which nothing is known")
                    continue
                text.add(f"abbrev pub {name} : {'Type 0 → ' * len(arguments)}Type 0", origin)
                text.add(" ".join([name, *arguments, "="]), origin)
                if value:
                    text.clause(value, module.file, None, replace)
                else:
                    text.add("    Unit {0}")
            label = "-".join(module.path) or "root"
            texts[f"models/{label}.antt"] = text
            facade.add(f"pub mod {label}")
            facade.add(f"pub from Rattle.{crate.name}.models.{label} use " + ", ".join(values_name(it) for it, _, _ in rows))
        facade.lines.sort(key=lambda it: not it.startswith("pub mod"))
        texts["models.antt"] = facade
        return texts

    def library_names(self, crate, written, text):
        """`specs.NAME` in a library's model, without its whole `specs`, which needs types that only the compiler generates."""
        lib = (crate.folder / "specs/Lib.antt").read_text()
        lib = re.sub(r"--[^\n]*", "", lib)
        modules = {it[2]: it[1] for it in re.findall(r"pub use ([\w.]+)()? as ([\w-]+)", lib)} if False else {
            alias: path for path, alias in re.findall(r"pub use ([\w.]+) as ([\w-]+)", lib)}
        items = {}
        for path, listed in re.findall(r"pub from ([\w.]+) use((?:[^\n]|\n[ \t])*)", lib):
            for one in listed.split(","):
                name, _, alias = one.strip().partition(" as ")
                items[alias.strip() or name] = (path, name)
        replace = {}
        for name in set(re.findall(r"(?<![\w.-])specs\.([\w-]+)", written)):
            if name in modules:
                line = f"use {modules[name]} as specs-{name}"
            elif name in items:
                line = f"from {items[name][0]} use {items[name][1]} as specs-{name}"
            else:
                self.world.note(crate, f"specs.{name} isn't in {crate.name}'s Lib.antt")
                continue
            if line not in text.lines:
                text.add(line)
            replace[f"specs.{name}"] = f"specs-{name}"
        return replace

    def types_text(self, crate, out):
        text = Text()
        text.add(VOCABULARY.strip())
        text.add("from RattleGenerated.Prelude use [], ◌∷◌, false, pos, true\nfrom RattleIntegers.Integer use negsuc")
        for it in sorted(out["used"]):
            other, _, kind = it.rpartition("-")
            if other != crate.name:
                text.add(f"use Rattle.{other}.{kind} as {it}")
        for it, declared in out["order"]:
            text.add("")
            text.add(declared.rstrip("\n"), (it.module.file, it.line, "a type", None))
        return text

    # ---- What the specs name

    def scan(self, texts):
        """Asks for the generated names in these texts and in every spec that they import."""
        for text in texts:
            text = re.sub(r"--[^\n]*", "", text)
            for name, rest in set(re.findall(r"\bRattle\.(\w+)\.specs((?:\.\w+)*)", text)):
                self.scan_module(name, rest.strip(".").split(".") if rest else [])
            for name, listed in re.findall(r"from Rattle\.(\w+)\.types(?: \{[^}]*\})? use((?:[^\n]|\n[ \t])*)", text):
                self.want(name, [it.split(" as ")[0].strip() for it in listed.split(",")])
            for name, alias in re.findall(r"use Rattle\.(\w+)\.types(?: \{[^}]*\})? as ([\w-]+)", text):
                self.want(name, re.findall(WORD % (re.escape(alias) + r"\.([\w-]+(?:\.[\w-]+)?)"), text))

    def scan_module(self, name, path):
        crate = self.named(name)
        if crate and not crate.is_lazy and (name, "all") not in self.scanned:
            self.scanned.add((name, "all"))
            self.scan([it.read_text() for it in (crate.folder / "specs").rglob("*.antt*") if it.name != "Invariants.antt"])
        while crate and (key := (name, *path)) not in self.scanned:
            self.scanned.add(key)
            file = crate.folder / "specs" / ("/".join(path) + ".antt" if path else "Lib.antt")
            for it in (file, file.with_name(file.name + ".later")):
                if it.is_file():
                    text = it.read_text()
                    self.scan([text])
                    for inner in re.findall(r"^pub mod (\w+)", text, re.M):
                        self.scan_module(name, [*path, inner])
            path = path[:-1]
            if not path:
                break

    def want(self, name, names):
        crate = self.named(name)
        if not crate:
            return
        for it in names:
            first = it.split(".")[0]
            if not crate.is_lazy:
                self.world.need_names(crate, [first])
            elif first and (name, first) not in self.scanned:
                self.scanned.add((name, first))
                path = first.removesuffix("-Type").split("-")
                for of in ("types", "values"):
                    found = resolve(crate.root, ["self", *path], of)
                    if getattr(found, "kind", None) in ("struct", "enum") and not self.world.described(found):
                        self.world.need_type(found)
                        break
                    if getattr(found, "kind", None) in ("const", "static"):
                        self.world.need_constant(found, first)
                        break

    # ---- Running

    def run(self):
        self.world = World()
        self.reader = Reader(self.world, self.crate, self.prelude)
        self.name_checks()
        findings = [(module.file, line, text) for module, line, text in self.reader.findings]
        findings += self.imports_wrong() + self.undeclared() + Names(self.world, self.crate, self.named, self.reader.checks).wrong() + self.overlooked()
        errors, self.other = {}, []
        for turn in range(60):
            log = self.lay_out_and_check()
            found, others, fatal = self.understand(log)
            if fatal & self.opaque:
                continue
            for key, text in found.items():
                errors.setdefault(key, text)
            if not fatal:
                self.other = others
                break
            self.dropped |= fatal
        else:
            others.append(("tool", "gave up after 60 turns"))
            self.other = others
        said = self.report(errors, findings)
        if "--planted" in self.options:
            types = (self.work / self.crate.name / "src/types.antt").read_text()
            said["refused"], said["planted"], is_known = self.plant()
            (self.work / self.crate.name / "src/types.antt").write_text(types)
            if said["refused"] != said["planted"] or not is_known:
                said["word"] = "broken"
        return said

    def plant(self):
        """Breaks a copy of each clause that is well formed in each way that it can be, and counts what antt refuses."""
        copies, bare = {}, {}
        for check in self.reader.checks:
            if check.name not in self.sound:
                continue
            imported = {alias for clause in reader_scope(check.module) for _, alias in Import(clause).names}
            for kind, it in planted(check, imported):
                it.name, it.kind = f"{check.name}-{len(copies.get(id(check.module), [])) + len(bare.get(id(check.module), []))}", kind
                (bare if "import" in kind else copies).setdefault(id(check.module), []).append(it)
        found = {}
        for _ in range(60):
            texts = {}
            for label, group in (("clauses/planted", copies), ("clauses/bare", bare)):
                for checks in group.values():
                    module, kept = checks[0].module, self.dropped
                    if group is bare:
                        self.dropped = kept | {id(clause) for clause in reader_scope(module)}
                    texts[f"{label}-{'-'.join(module.path) or 'root'}.antt"] = self.clause_module(module, checks)
                    self.dropped = kept
            more, _, fatal = self.understand(self.lay_out_and_check(texts), True)
            found |= more
            if not fatal - self.dropped:
                break
            self.dropped = self.dropped | fatal
        kinds, passed = {}, []
        for it in [one for group in (copies, bare) for checks in group.values() for one in checks]:
            row = kinds.setdefault(it.kind, [0, 0])
            row[1] += 1
            if it.name in found:
                row[0] += 1
            else:
                passed.append(it)
        print(f"{self.crate.name}: planted errors, refused of all: " + "; ".join(f"{kind}: {row[0]} of {row[1]}" for kind, row in sorted(kinds.items())))
        for it in passed:
            print(f"  passed: {os.path.relpath(it.module.file, self.root)}:{it.clause.line}: {it.kind}: {' '.join(it.clause.text.split())[:200]}")
        if self.unreached:
            print(f"  not reached: {self.unreached}")
        return sum(row[0] for row in kinds.values()), sum(row[1] for row in kinds.values()), not self.unreached

    def name_checks(self):
        taken = set()
        for check in self.reader.checks:
            name = f"{check.what.split()[0]}-{check.clause.line}".replace("_", "-")
            name = name if re.match(r"[A-Za-z]", name) else "it-" + name
            index = 2
            while name in taken:
                name, index = f"{check.what.split()[0]}-{check.clause.line}-{index}".replace("_", "-"), index + 1
            taken.add(name)
            check.name = f"at-{name}"

    def within_reach(self):
        """The crates whose specs and types this one's can name: itself, those in its BUILD.bazel, and all of the library that is below it. Bazel's rule adds core."""
        found, pending, seen = {self.crate.name, *self.crate.beside, "core"}, [self.crate.folder], set()
        while pending:
            if (folder := pending.pop().resolve()) not in seen:
                seen.add(folder)
                if folder.parent == (self.rattle / "library").resolve():
                    found.add(folder.name)
                pending += [path for name, path in dependencies(folder, self.rattle, self.root).items() if name]
        return found

    def undeclared(self):
        """The first place in each file of specs/, and in each clause, that names a crate which BUILD.bazel doesn't."""
        found, reach = [], self.within_reach()

        def look(file, line, text):
            for name in dict.fromkeys(re.findall(r"(?<![\w.])Rattle\.(\w+)\.", text)):
                if name not in reach:
                    at = line + text[: re.search(rf"(?<![\w.])Rattle\.{name}\.", text).start()].count("\n")
                    found.append((file, at, f"names Rattle.{name}, and {name} isn't among the `deps` in BUILD.bazel: the compiler won't find it"))

        for file in sorted((self.crate.folder / "specs").rglob("*.antt*")):
            if file.suffix == ".later" or not file.with_name(file.name + ".later").exists():
                look(file, 1, plain(file.read_text()))
        for module, _, clause, _ in contracts(self.crate):
            look(module.file, clause.tokens[0].line if clause.tokens else clause.line, plain(clause.text))
        return list(dict.fromkeys(found))

    def imports_wrong(self):
        """What the compiler refuses of an import before AnTT sees it."""
        found, reach = [], self.within_reach()
        for module in self.crate.modules:
            for clause in module.imports:
                it = Import(clause)
                at = (module.file, clause.line)
                if not it.is_known:
                    found.append((*at, f"an import that isn't read: {clause.text}"))
                    continue
                if match := re.match(r"Rattle\.(\w+)\.(\w+)", it.path):
                    if match[1] not in reach:
                        found.append((*at, f"imports from {it.path}, and {match[1]} isn't among the `deps` in BUILD.bazel: the compiler won't find it"))
                    elif match[2] not in ("specs", "types"):
                        found.append((*at, f"imports from {it.path}, and only `specs` and `types` can be imported"))
                    crate = self.named(match[1])
                    path = it.path.split(".")[3:]
                    if match[2] == "specs" and crate and crate.folder == self.crate.folder:
                        pass
                    if match[2] == "specs" and crate and path and not (crate.folder / "specs" / ("/".join(path) + ".antt")).exists() and not (crate.folder / "specs" / ("/".join(path) + ".antt.later")).exists():
                        found.append((*at, f"{it.path} has no file; a `ghost` import takes the path that specs/Lib.antt gives, and not its alias"))
                for name, alias in it.names:
                    if alias in self.origin and self.origin[alias] != it.path and name[:1].islower():
                        found.append((*at, f"imports `{alias}` from {it.path} over the prelude's, which is {self.origin[alias]}'s"))
        return found

    def overlooked(self):
        """Clauses that are written and that this neither checked nor passed over."""
        seen = {(it.module.file, it.clause.line) for it in self.reader.checks} | {(it.module.file, it.line) for it in self.reader.skips}
        found = [(file, line, what if isinstance(what, Rule) else f"{UNREAD} this: {what}") for file, line, what in self.crate.problems]
        self.written = 0
        for file in sorted({module.file for module in self.crate.modules}):
            tokens = lex(file.read_text())
            for index, token in enumerate(tokens[:-2]):
                if token.text in CLAUSES and token.kind == "word" and (tokens[index + 1].text == "{" or tokens[index + 1].text == "*" or tokens[index + 2].text == "{" and tokens[index + 1].kind == "word"):
                    if tokens[index - 1].text in ("fn", "mod", ".", "let", "struct", "=", "match", "if", "in"):
                        continue
                    self.written += 1
                    if (file, token.line) not in seen:
                        found.append((file, token.line, f"{UNREAD} this: `{token.text}` was overlooked. Is it in code that is left out?"))
        return found

    def lay_out_and_check(self, instead=None):
        """`instead` is modules to check in place of the clauses."""
        shutil.rmtree(self.work, ignore_errors=True)
        self.scanned = getattr(self, "scanned", set())
        texts = {}
        by_module = {}
        for check in self.reader.checks:
            by_module.setdefault(id(check.module), (check.module, []))[1].append(check)
        for check in self.reader.checks:
            for piece in [check.clause, check.goal, *(kind for _, kind in check.binders)]:
                named = PATHS.findall(piece.text if isinstance(piece, Clause) else piece)
                self.world.need_names(self.crate, [name for name, _ in named])
        for module in self.crate.modules:
            for clause in module.imports:
                self.scan([" ".join(clause.text.split())])
        self.scan_module(self.crate.name, [])
        for module, checks in by_module.values() if instead is None else ():
            texts[f"clauses/{'-'.join(module.path) or 'root'}.antt"] = self.clause_module(module, checks)
        records = {}
        for record in self.reader.traits.values():
            records.setdefault(id(record["module"]), []).append(record)
        texts |= instead or {}
        by_crate = {self.crate.name: texts}
        for rows in records.values():
            module = rows[0]["module"]
            by_crate.setdefault(module.crate.name, {})[f"traits/{'-'.join(module.path) or 'root'}.antt"] = self.traits_module(rows)
        for of in by_crate.values():
            for kind in ("clauses", "traits"):
                inner = [it for it in of if it.startswith(kind + "/")]
                if inner:
                    of[f"{kind}.antt"] = Text()
                    for it in sorted(inner):
                        of[f"{kind}.antt"].add(f"pub mod {it.split('/')[1].removesuffix('.antt')}")
        # Any of these can bring in specs, which can name more types.
        self.scan([str(text) for of in by_crate.values() for text in of.values()])
        size = None
        while size != (size := (self.size(), len(self.scanned))):
            for crate in [it for it in self.crates.values() if it and not it.is_lazy]:
                self.scan_module(crate.name, [])  # all of it is checked, whatever it was opened for
            for name, out in list(self.world.models.items()):
                for text in self.models_modules(out["crate"], out["order"]).values():
                    self.scan([str(text)])
                for _, _, value in out["order"]:
                    if value:
                        self.want(name, [it[0] for it in PATHS.findall(value.text)])
            for name, out in list(self.world.types.items()):
                self.scan([str(self.types_text(out["crate"], out))])
        self.files = {}
        crates = {it.name: it for it in self.crates.values() if it}
        for name, crate in crates.items():
            mine = dict(by_crate.get(name, {}))
            if out := self.world.models.get(name):
                mine |= self.models_modules(crate, out["order"])
            out = self.world.types.get(name) or {"order": [], "used": set()}
            mine["types.antt"] = self.types_text(crate, out)
            self.lay_out(crate, mine, crates)
        antt = [*paths.GENTLY, str(self.rattle / "build/cargo/release/antt"), "check", "-j", "4", "src"]
        ran = subprocess.run(antt, cwd=self.work / self.crate.name, capture_output=True, text=True)
        (self.work / "log").write_text(ran.stdout + ran.stderr)
        self.code = ran.returncode
        return ran.stdout + ran.stderr

    def size(self):
        return sum(len(it["order"]) for it in [*self.world.types.values(), *self.world.models.values()])

    def lay_out(self, crate, texts, crates):
        folder = self.work / crate.name
        specs = crate.folder / "specs"
        (folder / "src").mkdir(parents=True)
        tops = {path.split("/")[0].removesuffix(".antt") for path in texts}
        if specs.is_dir():
            shutil.copytree(specs, folder / "src/specs", ignore=without_impls, copy_function=os.symlink if crate.is_lazy else shutil.copy)
            lib = folder / "src/specs/Lib.antt"
            if not crate.is_lazy:
                is_lib_later = lib.with_name("Lib.antt.later").exists()
                for later in sorted((folder / "src/specs").rglob("*.antt.later")):
                    if later.name == "Types.antt.later" and not is_lib_later:
                        self.take_in(crate, lib, later)
                    else:
                        self.world.note(crate, f"specs/{later.name} was taken in as {later.stem}")
                        later.replace(later.with_suffix(""))
            if lib.exists():
                lib.rename(folder / "src/specs.antt")
                tops.add("specs")
        for path, text in texts.items():
            (folder / "src" / path).parent.mkdir(exist_ok=True)
            (folder / "src" / path).write_text(str(text))
            self.files[str(folder / "src" / path)] = text
        (folder / "src/Lib.antt").write_text("".join(f"pub mod {it}\n" for it in sorted(tops)))
        named = set().union(*(re.findall(r"\bRattle\.(\w+)\.", re.sub(r"--[^\n]*", "", it.read_text())) for it in (folder / "src").rglob("*.antt")))
        (folder / "antt-project.json").write_text(json.dumps({
            "name": "Clauses" + crate.name.capitalize().replace("_", ""),
            "mounts": {**self.mounts, **{f"Rattle.{it}": str(self.work / it) for it in sorted(named) if it in crates and it != crate.name}, f"Rattle.{crate.name}": "."},
            "native-extensions": self.generated.get("native-extensions", ["nat"])}, indent=2))

    def take_in(self, crate, lib, later):
        """`Types.antt.later` as it will be: a file of `specs`, which `Lib` passes on unless that file imports `Lib`."""
        later.rename(later.with_suffix(""))
        text = lib.read_text()
        cycle = re.search(rf"\bRattle\.{crate.name}\.specs use", lib.with_name("Types.antt").read_text())
        if re.search(r"^pub mod Types\b", text, re.M):
            return
        head, last, rest = text.rpartition("pub mod ")
        line, _, rest = rest.partition("\n")
        lib.write_text(f"{head}{last}{line}\npub mod Types\n" + ("" if cycle else f"pub from Rattle.{crate.name}.specs.Types use *\n") + rest)
        self.world.note(crate, "specs/Types.antt.later was taken in as Types.antt, " + (
            "which Lib.antt can't pass on, as it imports Lib.antt: name its items by a `ghost` import" if cycle else "with Lib.antt passing on all of it"))

    def understand(self, log, is_by_name=False):
        """The errors by check or import, those that are elsewhere, and what to leave out to get at the rest."""
        found, others, fatal, self.follow = {}, [], set(), set()
        blocks, current = [], None
        for line in log.split("\n"):
            if it := DIAGNOSTIC.match(line):
                current = ("warning" if it["text"].startswith("warning") else "error", it["file"], int(it["line"]), int(it["column"]), [it["text"]])
                blocks.append(current)
            elif re.match(r"^\S+: (\d+ declaration|library|\d+ librar)", line):
                current = None
            elif current and line.strip():
                current[4].append(line)
        for level, file, line, column, text in blocks:
            if level == "warning" or text[0].startswith("note:"):
                continue
            path = pathlib.Path(file)
            path = path if path.is_absolute() else self.work / self.crate.name / path
            path = pathlib.Path(os.path.normpath(path))
            known = self.files.get(str(path))
            origin = None
            if known:
                at = line
                while at and at not in known.origins:
                    at -= 1
                origin = known.origins.get(at)
            crate = self.named(path.relative_to(self.work).parts[0]) if self.work in path.parents else None
            if crate and crate.is_lazy and "models" in path.parts and text[0].startswith("Scope: module"):
                for _, impl, _ in self.world.models[crate.name]["order"]:
                    if path.stem == ("-".join(impl.module.path) or "root") and id(impl.module) not in self.opaque:
                        self.opaque.add(id(impl.module))
                        fatal.add(id(impl.module))
            if origin is None:
                others.append(self.elsewhere(path, crate, f"{line}:{column}", text[0]))
                continue
            source, source_line, part, check = origin
            if is_by_name:
                if re.match(r"(Parse|Lex)\w*:", text[0]):  # antt reads no further in that file
                    if re.match(r"  at-\S+ :", known.lines[line - 1]):
                        check = next((known.origins[it][3] for it in range(line - 1, 0, -1) if it in known.origins), check)
                    fatal.add(getattr(check, "name", ""))
                for name in {getattr(check, "name", "")} | set(re.findall(r"\bat-[\w-]+", text[0])):
                    found[name] = text[0]
                continue
            is_parse = bool(re.match(r"(Parse|Lex)\w*:", text[0]))
            if is_parse and re.match(r"  at-\S+ :", known.lines[line - 1]):  # the one before hasn't ended
                source, source_line, part, check = next((known.origins[it] for it in range(line - 1, 0, -1) if it in known.origins), origin)
            if not is_parse and part == "what it sees" or text[0].startswith("DependsOnUnadmitted"):
                if check is not None:
                    self.follow.add((source, source_line, check.what))
                continue
            key = (source, source_line, "ghost import" if isinstance(check, Import) else check.what if check else part)
            found.setdefault(key, "\n".join(text))
            if isinstance(check, Import):
                fatal.add(id(check.clause))
            elif is_parse and check is not None:
                fatal.add(check.name)
        # A module that antt gave up on says nothing of the clauses in it.
        self.admitted, self.unreached = 0, []
        said = {it[1]: (int(it[2]), int(it[3] or 0) + int(it[4] or 0)) for it in re.finditer(r"^src/(clauses/\S+\.antt): (\d+) declaration\(s\) admitted(?:, (\d+) rejected)?(?:, (\d+) with holes)?", log, re.M)}
        for path, text in self.files.items():
            path = os.path.relpath(path, self.work / self.crate.name / "src")
            if path.startswith("clauses/"):
                expected = sum(1 for line in text.lines if re.match(r"  at-\S+ :", line))
                admitted, rejected = said.get(path, (0, 0))
                self.admitted += admitted
                if admitted + rejected != expected:
                    self.unreached.append((path, expected - admitted - rejected))
        # Which clauses antt has admitted: it says how many, and which it refused, but not all that rest on those.
        if not is_by_name:
            self.sound = set()
            broken = any("/traits/" in it[1] and it[0] == "error" and not it[4][0].startswith("note:") for it in blocks)
            bad = {(file, what) for file, _, what in found} | {(file, what) for file, _, what in self.follow}
            by_file = {}
            for check in self.reader.checks:
                by_file.setdefault(f"clauses/{'-'.join(check.module.path) or 'root'}.antt", []).append(check)
            for path, checks in by_file.items():
                left = [it.name for it in checks if (it.module.file, it.what) not in bad and not (broken and any("traits-" in str(kind) for _, kind in [*it.binders, ("", it.goal)]))]
                if len(left) == said.get(path, (0, 0))[0]:
                    self.sound |= set(left)
        return found, others, fatal

    def elsewhere(self, path, crate, at, text):
        """Whose error it is: the crate's own specs', those of a crate below, or this tool's. What only follows from another is none."""
        lost = re.match(r"Scope: module `Rattle\.(\w+)[^`]*`: not found", text)
        if crate is None or str(path) in self.files or lost and self.named(lost[1]):
            return "tool", f"{path}:{at}: {text}"
        inner = path.relative_to(self.work / crate.name / "src")
        file = crate.folder / ("specs/Lib.antt" if inner.name == "specs.antt" else inner)
        file = file if file.exists() else file.with_name(file.name + ".later")
        follows = re.match(r"DependsOnUnadmitted|Scope: module `[^`]*`: (has errors|rests on)", text)
        shown = os.path.relpath(file, self.root) if self.root in file.parents else file
        return "follows" if follows else "own" if crate is self.crate else "below", f"{shown}:{at}: {text}"

    # ---- Reporting

    def report(self, errors, findings):
        shown = lambda file: os.path.relpath(file, self.root) if self.root in pathlib.Path(file).parents else str(file)
        lines = {}
        for (file, line, what), text in errors.items():
            lines.setdefault((shown(file), line), []).append(f"{what + ': ' if what else ''}{text}")
        for file, line, text in findings:
            lines.setdefault((shown(file), line), []).append(text)
        name, count = self.crate.name, len(self.reader.checks)
        for (file, line), texts in sorted(lines.items()):
            for text in texts:
                first, *rest = text.split("\n")
                print(f"{file}:{line}: {first}")
                for it in rest[: 12 if "--verbose" in self.options else 5]:
                    print(f"    {it[:240]}")
        of = {kind: [text for where, text in self.other if where == kind] for kind in ("own", "below", "tool", "follows")}
        for kind, title in ("own", "in its specs"), ("below", "in the specs of a crate below"), ("tool", "a fault of this tool"), ("follows", "that follows from another"):
            for text in of[kind][:10]:
                print(f"{title}: {text[:400]}")
        reasons = {}
        for it in self.reader.skips:
            reasons.setdefault(it.why, []).append(f"{shown(it.module.file)}:{it.line}")
        for why, places in sorted(reasons.items()):
            print(f"not checked, as {why}: {len(places)}: {', '.join(places[:8])}{' ..' if len(places) > 8 else ''}")
        for crate, notes in sorted(self.world.notes.items()):
            for note in notes:
                print(f"guessed for {crate}: {note}")
        print(f"the `types` that this made: {self.work / name / 'src/types.antt'}")
        lost = count - self.admitted - len({key for key in errors if key[2] not in ("ghost import", "a model", "a type")})
        if lost > 0:
            places = sorted({f"{shown(file)}:{line}" for file, line, _ in self.follow} | {f"in {path}" for path, _ in self.unreached})
            print(f"not checked, as they see something that is wrong: {lost}: {', '.join(places[:12])}{' ..' if len(places) > 12 else ''}")
        # A model or a type of a crate below can be wrong in that crate's source.
        above = [key for key in lines if self.crate.folder not in (self.root / key[0]).parents]
        of["below"] += [lines.pop(key) for key in above]
        unread = sum(all(it.startswith(UNREAD) for it in texts) for texts in lines.values())
        wrong, missed = len(lines) - unread + len(of["own"]), len(self.reader.skips) + max(0, lost)
        is_known = not (of["tool"] or unread) and (self.code == 0 or lines or self.other or above)
        print(f"{name}: {self.written} clauses are written; {count + len(self.reader.skips)} definitions were made of them, of which {self.admitted} are well formed")
        return {"word": "broken" if of["tool"] else "wrong" if wrong else "broken" if not is_known else "partly" if missed else "ok", "crate": name, "clauses": self.written,
                "well_formed": self.admitted, "not_checked": missed, "wrong": wrong, "wrong_below": len(of["below"]), "unread": unread + len(of["tool"])}


def reader_scope(module):
    found = []
    while module:
        found = [*module.imports, *found]
        module = module.parent if module.parent and module.parent.file == module.file else None
    return found


def read_prelude(text):
    """The names that every clause sees, and the module that each is from. A glob can only bring those of a module below one's own."""
    origin = {}
    for path, listed in re.findall(r"^pub from ([\w.]+) use((?:[^\n]|\n )*)", text, re.M):
        for one in listed.split(","):
            name, _, alias = one.strip().partition(" as ")
            origin[alias.strip() or name] = path
    for name in re.findall(r"^(?:abbrev pub|pub data|  )\s*(\S+)(?: \([^)]*\))? : ", text, re.M):
        origin[name] = "RattleGenerated.Prelude"
    return sorted(origin), origin


def dependencies(folder, rattle, root):
    """The folders of the crates that this one's Bazel rule names, and its own name under None."""
    found = {None: folder.name}
    build = folder / "BUILD.bazel"
    if not build.is_file():
        return found
    text = build.read_text()
    rule = re.search(r"rattle_(?:library|binary|proc_macro)\((.*?)\n\)", text, re.S)
    if not rule:
        return found
    if name := re.search(r'^\s*name = "([^"]+)"', rule[1], re.M):
        found[None] = name[1]
    top = folder
    while top.parent != top and not (top / "MODULE.bazel").exists():
        top = top.parent
    for labels in re.findall(r"^\s*(?:deps|proc_macro_deps) = \[(.*?)\]", rule[1], re.M | re.S):
        for label in re.findall(r'"([^"]+)"', labels):
            path, _, name = label.removeprefix("@rattle").removeprefix("//").partition(":")
            base = rattle if label.startswith("@rattle") else top if (top / "MODULE.bazel").exists() else root
            other = base / path if path else folder
            if (other / "src").is_dir():
                found[name or other.name] = other
    return found
