"""The AnTT modules that hold a crate's clauses, each as a definition whose parameters are what the clause sees."""

import re

from source import CLAUSES, NO_CONTRACT, Clause, Item, Module, Parser, Problem, lex, resolve, text_of
from values import RESERVED, SIGNED, VOCABULARY, Env, Unsupported, World, closes_at_end, dashed, parenthesized, quoted, type_arguments, values_name

WORD = r"(?<![\w.«$-])%s(?![\w»-])"
PATHS = re.compile(r"(?<![\w.«$-])types\.([^\W\d][\w-]*)(?:\.([\w-]+))?")


def words(text):
    """The names that an AnTT text begins paths with."""
    return set(re.findall(r"(?<![\w.«$-])[^\W\d][\w?'-]*", text))


class Check:
    """A definition: its name, what it sees, its type, and where its text is from."""

    def __init__(self, module, clause, what, binders, goal, replace):
        self.module, self.clause, self.what, self.binders, self.goal, self.replace = module, clause, what, binders, goal, replace
        self.name = None


class Skip:
    def __init__(self, module, line, what, why):
        self.module, self.line, self.what, self.why = module, line, what, why


class Import:
    """One `ghost { .. };`"""

    def __init__(self, clause):
        self.clause, text = clause, " ".join(clause.text.split())
        self.is_known, self.names, self.alias = True, [], None
        if it := re.fullmatch(r"from ([\w.-]+)(.*?) use (.*)", text):
            self.path, self.arguments = it[1], it[2].strip()
            for name in it[3].split(","):
                name, _, alias = name.strip().partition(" as ")
                self.names.append((name, alias.strip() or name))
        elif it := re.fullmatch(r"use ([\w.-]+)(.*?)(?: as ([\w-]+))?", text):
            self.path, self.arguments, self.alias = it[1], it[2].strip(), it[3] or it[1].split(".")[-1]
        else:
            self.is_known, self.path, self.arguments = False, "", ""


class Reader:
    """Finds what a crate's contracts say."""

    def __init__(self, world, crate, prelude=()):
        self.world, self.crate, self.prelude = world, crate, prelude
        self.checks, self.skips, self.findings, self.traits = [], [], [], {}
        for module in crate.modules:
            for it in module.all:
                self.item(module, it)

    def scope(self, module):
        """The imports that a module's clauses have, outer ones first."""
        found = []
        while module:
            found = [*module.imports, *found]
            module = module.parent if module.parent and module.parent.file == module.file else None
        return found

    def skip(self, module, line, what, why):
        self.skips.append(Skip(module, line, what, str(why)))

    # ---- Values

    def value(self, kind, env, extra=None):
        """`extra` collects the associated types that it names, each a parameter of its own."""
        if extra is not None:
            kind = self.projected(kind, env, extra)
        return self.world.value(kind, env, self.used)

    def projected(self, kind, env, extra):
        head = kind[0]
        again = lambda it: self.projected(it, env, extra)
        if head == "ref":
            return ("ref", kind[1], again(kind[2]))
        if head == "slice":
            return ("slice", again(kind[1]))
        if head == "array":
            return ("array", again(kind[1]), kind[2])
        if head == "tuple":
            return ("tuple", [again(it) for it in kind[1]])
        if head != "path":
            return kind
        _, segments, qualified = kind
        names = [it[0] for it in segments]
        name = None
        if qualified and len(names) == 1 and qualified[0][0] == "path" and len(qualified[0][1]) == 1:
            name = (qualified[0][1][0][0], names[0])
        elif len(names) == 2 and (names[0] == "Self" or names[0] in env.types):
            name = tuple(names)
        if name:
            if name[0] == "Self" and name[1] in getattr(env, "associated", {}):
                env.types[f"Self::{name[1]}"] = env.associated[name[1]]
            else:
                full = f"{name[0]}-{name[1]}"
                if (full, "Type 0") not in extra:
                    extra.append((full, "Type 0"))
                env.types[f"{name[0]}::{name[1]}"] = full
            return ("path", [(f"{name[0]}::{name[1]}", [])], None)
        return ("path", [(n, [again(a) if a[0] != "const" else a for a in given]) for n, given in segments], qualified)

    # ---- Items

    def item(self, module, it):
        self.used = set()
        if it.kind in ("struct", "enum"):
            self.ghost_fields(module, it)
        elif it.kind == "fn":
            self.function(module, it, None)
        elif it.kind == "impl":
            self.impl(module, it)
        elif it.kind == "trait":
            self.trait(module, it)

    def generic(self, *items):
        """Binders for the parameters of an item and of what it is in."""
        types, binders, bounds = {}, [], []
        for it in items:
            for parameter in it.generics if it else []:
                if parameter[0] == "type":
                    types[parameter[1]] = parameter[1]
                    binders.append((parameter[1], "Type 0"))
                    bounds += [(parameter[1], bound) for bound in parameter[2]]
                elif parameter[0] == "const":
                    name = parameter[2][1][0][0] if parameter[2][0] == "path" else ""
                    binders.append((parameter[1], "the-Bool" if name == "bool" else "the-Int" if name in SIGNED else "the-Nat"))
            for own, traits in it.where if it else []:
                if own[0] == "path" and len(own[1]) == 1:
                    bounds += [(own[1][0][0], trait) for trait in traits]
        return types, binders, bounds

    def members(self, module, clause_text, bounds, env, extra):
        """Records of the members of each bound that a text names."""
        found = []
        for name in sorted(words(clause_text)):
            for own, bound in bounds:
                if bound[0] != "path" or name != f"{own}-{bound[1][-1][0]}" or any(name == it[0] for it in found):
                    continue
                trait = resolve(module, [s[0] for s in bound[1]])
                if not isinstance(trait, Item) or trait.crate.is_lazy:
                    raise Unsupported(f"`{name}`, whose trait is the library's")
                if id(trait) not in self.traits:
                    self.trait_first(trait)
                arguments = [parenthesized(self.value(one, env, extra)) if one[0] != "const" else "0" for one in bound[1][-1][1]]
                for alias in associated(trait):
                    full = f"{own}-{alias}"
                    if (full, "Type 0") not in extra:
                        extra.append((full, "Type 0"))
                    arguments.append(full)
                found.append((name, " ".join([f"{self.trait_module(trait)}.{trait.name}-Members", *arguments[: len(trait.generics)], own, *arguments[len(trait.generics) :]])))
        return found

    def trait_module(self, trait):
        name = "-".join(["traits", trait.crate.name, *trait.module.path])
        self.used.add(name)
        return name

    def ghost_fields(self, module, it):
        types, binders, bounds = self.generic(it)
        for variant, fields, ghosts, _ in it.variants:
            for name, kind, given, line in ghosts:
                what = f"ghost {name} of {'::'.join(it.path)}"
                if kind is None:
                    self.skip(module, line, what, "it has no type")
                    continue
                try:
                    env, extra = Env(module, dict(types)), []
                    seen = [(f"field-{f}" if f[0].isdigit() else f, self.value(t, env, extra)) for f, t, _, _ in fields]
                    records = self.members(module, kind.text, bounds, env, extra)
                    self.unbound(module, kind.text, [*binders, *extra, *records, *seen])
                    self.add(module, kind, what, [*binders, *extra, *records, *seen], "a type", {})
                except Unsupported as problem:
                    self.skip(module, line, what, f"it sees or names {problem}")

    def function(self, module, it, around, own=None, associated_types=None, before=(), replace=None):
        what = f"fn {it.name}" if around is None else f"fn {around}::{it.name}"
        clauses = [*it.clauses]
        types, binders, bounds = self.generic(getattr(it, "inside", None), it)
        env = Env(module, types, own)
        env.associated = associated_types or {}
        extra = []
        try:
            seen = [(name, self.value(kind, env, extra)) for name, kind in it.parameters]
            is_main = it.name == "main" and not module.path and not around
            result = "the-Nat" if is_main else self.value(it.result, env, extra)
            problem = None
        except Unsupported as found:
            problem, seen = found, []
        ghosts = []
        for name, kind, given, line in it.ghosts:
            if kind is None:
                continue
            if problem:
                self.skip(module, line, f"ghost {name} of {what}", f"its function has {problem}")
                continue
            # A ghost parameter comes before the others, and sees the generics and the ghosts before it.
            self.clause(module, kind, f"ghost {name} of {what}", [*before, *binders], extra, ghosts, bounds, env, "a type", replace)
            ghosts.append((name, kind))
        for clause in clauses:
            title = f"{clause.keyword}{' ' + clause.name if clause.name else ''} of {what}"
            if problem:
                self.skip(module, clause.line, title, f"its function has {problem}")
            elif clause.keyword == "spec" or clause.star:
                self.skip(module, clause.line, title, "it is a triple" if clause.keyword == "spec" else "it is a formula")
            else:
                after = [("result", result)] if clause.keyword == "ensures" else []
                self.clause(module, clause, title, [*before, *binders], extra, [*ghosts, *seen, *after], bounds, env, "a type", replace)
        self.closures(module, it, what, dict(seen), env, [*before, *binders], bounds, extra, replace, problem)

    def clause(self, module, clause, title, before, extra, seen, bounds, env, goal, replace):
        about = words(clause.text) - {name for name, _ in seen}
        if about & {"io", "this-call"} or clause.keyword == "always":
            self.skip(module, clause.line, title, "it is about the run's log or its call")
            return
        try:
            extra = list(extra)
            records = self.members(module, clause.text, bounds, env, extra)
            self.unbound(module, clause.text, [*before, *extra, *records, *seen])
        except Unsupported as problem:
            self.skip(module, clause.line, title, f"it names {problem}")
            return
        self.add(module, clause, title, [*before, *extra, *records, *seen], goal, replace or {})

    def unbound(self, module, text, binders):
        """A type's name and a dash begin what the compiler gives for a bound or a type, such as `T-Ord` or `File-ghosts`."""
        bound = {name for name, _ in binders} | {alias for it in self.scope(module) for _, alias in Import(it).names}
        for name in sorted(words(text) - bound):
            first, dash, _ = name.partition("-")
            if dash and (re.match(r"[A-Z]|result$|dyn$", first) or first in bound):
                raise Unsupported(f"`{name}`, which this tool doesn't bind")
        if it := re.search(r"(?<![\w.«$-])types\.[\w-]+-(view|back|name)(?![\w-])", text):
            raise Unsupported(f"`{it[0]}`, which this tool doesn't make")

    def patterns(self, module, clause, what):
        """AnTT takes a name in a pattern that is no constructor, or a literal, for a variable that fits everything."""
        known = {"Some", "None", "Ok", "Err", "Ready", "Pending"} | {alias for it in self.scope(module) for _, alias in Import(it).names}
        for pattern in re.findall(r"(?<=[\[\n|])\s*\|?([^|↦\[\]\n]*)↦", clause.text):
            for word in re.findall(r"\$\w+", pattern):
                self.findings.append((module, clause.line, f"{what}: `{word}` in the pattern `{pattern.strip()}` is a new variable there, which fits everything"))
            for word in re.findall(r"(?<![\w.:-])(?:[A-Z][\w-]*|zero|suc|-\d+|'[^']+')(?![\w.])", pattern):
                if word not in known:
                    self.findings.append((module, clause.line, f"{what}: `{word}` in the pattern `{pattern.strip()}` is no constructor there, so it is a variable that fits everything"))

    def add(self, module, clause, what, binders, goal, replace):
        check = Check(module, clause, what, binders, goal, dict(replace))
        check.used = set(self.used)
        self.patterns(module, clause, what)
        self.checks.append(check)
        return check

    def closures(self, module, it, what, seen, env, before, bounds, extra, replace, problem):
        """Those in a body that have clauses. Captures are the function's parameters, as the types of other variables aren't known."""
        tokens, at = it.body, 0
        local = {}
        for index, token in enumerate(tokens):
            if token.text == "let" and index + 1 < len(tokens):
                rest = [t for t in tokens[index + 1 : index + 5] if t.text != "mut"]
                name = rest[0].text if rest and rest[0].kind == "word" else None
                if name and len(rest) > 1 and rest[1].text == ":":
                    parser = Parser(tokens[index + 1 :])
                    try:
                        parser.eat("mut")
                        parser.word()
                        parser.expect(":")
                        local[name] = parser.type()
                    except Problem:
                        local[name] = None
                elif name:
                    local[name] = None
        while at < len(tokens):
            if tokens[at].text not in CLAUSES or at + 1 >= len(tokens) or tokens[at + 1].text not in ("{", "*") and (at + 2 >= len(tokens) or tokens[at + 2].text != "{"):
                at += 1
                continue
            parser = Parser(tokens)
            parser.at = at
            clauses = []
            while parser.peek() in CLAUSES:
                clauses.append(parser.clause())
            if tokens[at].made:
                parser.refuse(tokens[at].line, f"{NO_CONTRACT}, as it is one in a body")
            self.findings += [(module, line, problem) for line, problem in parser.problems]
            head = self.closure_head(tokens, at)
            at = parser.at
            for clause in clauses:
                title = f"{clause.keyword} of a closure in {what}"
                if problem or head is None:
                    self.skip(module, clause.line, title, f"its function has {problem}" if problem else "the closure's head wasn't read")
                    continue
                parameters, result = head
                names = words(clause.text)
                mine = {name for name, _ in parameters}
                try:
                    others = {t.text for t in tokens if t.kind == "word"} - set(seen) - mine - set(self.prelude) - {"result", "specs", "types", "elim", "let", "in"}
                    others -= {alias for one in self.scope(module) for _, alias in Import(one).names} | {before_name for before_name, _ in before}
                    unknown = sorted(name for name in names if name not in mine and (local[name] is None if name in local else name in others))
                    if unknown:
                        raise Unsupported(f"it sees {', '.join(unknown)}, a variable whose type isn't written")
                    if "after" in names:
                        raise Unsupported("it names `after`")
                    more = list(extra)
                    captured = [(name, seen[name] if local.get(name) is None else self.value(local[name], env, more)) for name in sorted(names - mine) if name in seen or local.get(name)]
                    given = []
                    for name, kind in parameters:
                        if kind is None:
                            if name in names:
                                raise Unsupported(f"the type of its parameter {name} isn't written")
                        else:
                            given.append((name, self.value(kind, env, more)))
                    if clause.keyword == "ensures":
                        if result is None and "result" in names:
                            raise Unsupported("its result's type isn't written")
                        given += [("result", self.value(result, env, more))] if result else []
                except Unsupported as why:
                    self.skip(module, clause.line, title, why)
                    continue
                self.clause(module, clause, title, before, more, [*captured, *given], bounds, env, "a type", replace)

    def closure_head(self, tokens, at):
        """The parameters and the result of the closure whose clauses begin at `at`."""
        for start in range(at - 1, max(-1, at - 120), -1):
            if tokens[start].text != "|":
                continue
            parser = Parser(tokens[: at])
            parser.at = start + 1
            try:
                result = parser.type() if parser.eat("->") else None
            except Problem:
                continue
            if parser.at != at:
                continue
            if start and tokens[start - 1].text == "|" and (start < 2 or tokens[start - 2].text in "(,={;" or tokens[start - 2].text in ("move", "return")):
                return [], result
            for first in range(start - 1, max(-1, start - 80), -1):
                if tokens[first].text == "|":
                    parser = Parser(tokens[first + 1 : start])
                    found = []
                    try:
                        while parser.at < len(parser.tokens):
                            parser.eat("&")
                            parser.eat("mut")
                            name = parser.word() if parser.kind() == "word" else "_"
                            if name == "_" and parser.peek() not in (":", ",", ""):
                                parser.until(":", ",")
                            found.append((name, parser.type() if parser.eat(":") else None))
                            parser.eat(",")
                        return found, result
                    except Problem:
                        return None
            return None
        return None

    def trait(self, module, it):
        types, binders, bounds = self.generic(it)
        inner = {name: name for name in associated(it)}
        own = [*binders, ("Self", "Type 0"), *((name, "Type 0") for name in inner)]
        members = []
        env = Env(module, {**types, **inner}, "Self")
        env.associated = inner
        constants = []
        for constant in it.items:
            if constant.kind == "const":
                try:
                    constants.append((constant.name, self.value(constant.type, env)))
                except Unsupported as problem:
                    self.skip(module, constant.line, f"const {it.name}::{constant.name}", problem)
        record = {"item": it, "module": module, "own": own, "members": [(name, kind, None) for name, kind in constants], "used": self.used}
        for name, kind, given, line in it.ghosts:
            what = f"ghost {name} of trait {it.name}"
            if kind is None:
                self.skip(module, line, what, "it has no type")
                continue
            before = [(n, t) for n, t, _ in record["members"]]
            check = self.add(module, kind, what, [*own, *constants, *members], "a type", {})
            members.append((name, kind))
            record["members"].append((name, kind, check))
            if given:
                self.add(module, given, f"{what}, its default", [*own, *constants, *members[:-1]], kind, {})
        if record["members"]:
            self.traits[id(it)] = record
        for method in it.items:
            if method.kind == "fn":
                before = [*own, *constants, *members]
                clause_words = set().union(*(words(c.text) for c in method.clauses)) if method.clauses else set()
                if f"Self-{it.name}" in clause_words:
                    before.append((f"Self-{it.name}", " ".join([f"{self.trait_module(it)}.{it.name}-Members", *(n for n, _ in own)])))
                self.function(module, method, it.name, "Self", inner, before)

    def impl(self, module, it):
        self.scoped(module, it)
        types, binders, bounds = self.generic(it)
        name = it.own[1][-1][0] if it.own[0] == "path" else "a type"
        trait = it.trait[1][-1][0] if it.trait and it.trait[0] == "path" else None
        try:
            env = Env(module, dict(types))
            extra = []
            own = parenthesized(self.value(it.own, env, extra))
        except Unsupported as problem:
            own, extra = None, []
            for member in it.items:
                for clause in getattr(member, "clauses", []):
                    self.skip(module, clause.line, f"{clause.keyword} of fn {name}::{member.name}", f"`Self` has {problem}")
            for ghost in it.ghosts:
                self.skip(module, ghost[3], f"ghost {ghost[0]} of {name}", f"`Self` has {problem}")
            return
        aliases = {}
        for member in it.items:
            if member.kind == "alias" and member.aliased:
                try:
                    aliases[member.name] = parenthesized(self.value(member.aliased, Env(module, dict(types), own), extra))
                except Unsupported:
                    pass
        if trait in ("Model", "Owns"):
            self.model(module, it, name, binders, extra, bounds)
        elif it.ghosts:
            self.witness(module, it, name, own, aliases, [*binders, *extra], env, bounds)
        for member in it.items:
            if member.kind == "fn":
                member.inside = it
                self.function(module, member, name, own, aliases, tuple(extra), {"Self": own})

    def scoped(self, module, it):
        """An impl's or a trait's own imports, which this gives to the whole module."""
        for member in it.items:
            if member.kind == "import" and member.clause not in module.imports:
                module.imports.append(member.clause)

    def model(self, module, it, name, binders, extra, bounds):
        subject = resolve(module, [s[0] for s in it.own[1]])
        values = {ghost[0]: ghost for ghost in it.ghosts}
        if not isinstance(subject, Item) or "Value" not in values:
            self.skip(module, it.line, f"the model of {name}", "it has no `Value`")
            return
        self.world.need_model(subject)
        self.used.add(f"{self.crate.name}-models")
        arguments = [a[1][0][0] if a and a[0] == "path" and len(a[1]) == 1 else "(Unit {0})" for a in type_arguments(subject, it.own[1][-1][1])]
        whole = " ".join([f"{self.crate.name}-models.{values_name(subject)}", *arguments])
        env = Env(module, {b: b for b, k in binders if k == "Type 0"})
        given = [("given", values["given"][1])] if "given" in values and values["given"][1] else []
        for variant, fields, _, line in subject.variants:
            title = f"make_{variant}" if variant in ("Value", "any", "given") else variant
            ghost = values.pop(title, None)
            if ghost is None or ghost[2] is None:
                if it.trait[1][-1][0] == "Owns":
                    continue
                self.findings.append((module, it.line, f"the model of {name} has no function `{title}`"))
                continue
            what = f"{title} of the model of {name}"
            try:
                sees = [self.value(kind, env, extra) for _, kind, _, _ in fields]
            except Unsupported as problem:
                self.skip(module, ghost[3], what, f"a field has {problem}")
                continue
            goal = " → ".join([*(f"({s})" for s in sees), *(f"({g[1].text})" for g in given), whole])
            self.add(module, ghost[2], what, [*binders, *extra], goal, {})
            self.order(module, ghost, what, fields, bool(given))
            is_public = [field[2] for field in fields]
            if sorted(is_public, reverse=True) != is_public:
                self.findings.append((module, line, f"{name} has a model, so it must declare its public fields first"))
        values.pop("Value", None)
        for ghost_name, kind, value, line in values.values():
            what = f"ghost {ghost_name} of the model of {name}"
            if ghost_name == "any" and value:
                self.add(module, value, what, [*binders, *extra], whole, {})
            elif ghost_name == "facts" and value and "T-facts" not in value.text:
                self.add(module, value, what, [*binders, *extra], f"{parenthesized(whole)} → Type 0", {})
            else:
                self.skip(module, line, what, "this tool doesn't know its type")

    def order(self, module, ghost, what, fields, is_given):
        """A model's function has to be one λ that spells its fields in order, each as itself or as `_`."""
        if sum(not field[0].isdigit() for field in fields) + is_given < 2:
            return
        head = re.match(r"\s*λ\s+([^.]*)\.", ghost[2].text)
        spelled = head[1].split() if head else None
        named = [field[0] for field in fields] + (["given"] if is_given else [])
        if spelled is None:
            self.findings.append((module, ghost[3], f"{what} isn't one λ over its fields"))
        elif len(fields) + is_given != len(spelled) or any(s not in (f, "_") for s, f in zip(spelled, named) if not f[0].isdigit() and f != "given"):
            self.findings.append((module, ghost[3], f"{what} spells `{' '.join(spelled)}`, and the fields are `{' '.join(named)}`"))

    def witness(self, module, it, name, own, aliases, binders, env, bounds):
        """An impl's ghost members, each at the type that its trait gives it."""
        trait = resolve(module, [s[0] for s in it.trait[1]])
        label = it.trait[1][-1][0]
        record = None
        if isinstance(trait, Item) and not trait.crate.is_lazy:
            if id(trait) not in self.traits:
                self.trait_first(trait)
            record = self.traits.get(id(trait))
        if record is None:
            for ghost in it.ghosts:
                self.skip(module, ghost[3], f"ghost {ghost[0]} of {label} for {name}", "its trait is the library's")
            return
        inside = self.trait_module(trait)
        wanted = {ghost[0]: ghost for ghost in it.ghosts}
        given = [parenthesized(self.value(one, env)) if one[0] != "const" else "0" for one in it.trait[1][-1][1]]
        arguments = [*given[: len(trait.generics)], own, *(aliases.get(alias, "(Unit {0})") for alias in associated(trait))]
        defined = []
        for member, kind, check in record["members"]:
            ghost = wanted.pop(member, None)
            if ghost is None or ghost[2] is None:
                if check is None:
                    self.skip(module, it.line, f"{label} for {name}", f"the value of its constant {member} isn't computed here")
                # Whatever it is, the rest see it as a parameter.
                binders = [*binders, (member, " ".join([f"{inside}.{trait.name}-{member}-Type", *arguments, *defined]))]
                defined.append(member)
                continue
            self.trait_module(trait)
            goal = " ".join([f"{inside}.{trait.name}-{member}-Type", *arguments, *defined])
            what = f"ghost {member} of {label} for {name}"
            try:
                extra = []
                records = self.members(module, ghost[2].text, bounds, env, extra)
                self.unbound(module, ghost[2].text, [*binders, *extra, *records])
            except Unsupported as problem:
                self.skip(module, ghost[3], what, f"it names {problem}")
                binders = [*binders, (member, goal)]
                defined.append(member)
                continue
            for new in [*extra, *records]:
                if new not in binders:
                    binders = [*binders, new]
            made = self.add(module, ghost[2], what, binders, goal, {"Self": own})
            defined.append(parenthesized(" ".join([f"@{len(self.checks) - 1}@", *(b for b, _ in binders)])))
            made.replace.update({m: d for (m, _, _), d in zip(record["members"], defined[:-1]) if m not in {b for b, _ in binders}})
        for ghost in wanted.values():
            self.findings.append((module, ghost[3], f"{label} has no ghost member `{ghost[0]}`"))

    def trait_first(self, trait):
        """Only the record, for an impl that is read before its trait."""
        before = (self.checks, self.skips, self.findings, self.used)
        self.checks, self.skips, self.findings, self.used = [], [], [], set()
        self.trait(trait.module, trait)
        self.checks, self.skips, self.findings, self.used = before


def associated(trait):
    return [it.name for it in trait.items if it.kind == "alias"]


# ---- Planted errors


def planted(check, imported):
    """Copies of a check that are each wrong in one way: (the kind of error, the copy). One that lacks an import has its name."""
    text = check.clause.text
    seen = [name for name, _ in check.binders]

    def copy(changed, binders=None):
        it = Check(check.module, Clause(check.clause.keyword, None, lex(changed), check.clause.line), check.what, binders or check.binders, check.goal, check.replace)
        it.used, it.of = check.used, check
        return it

    def first(pattern, by):
        changed = re.sub(pattern, by, text, count=1)
        return copy(changed) if changed != text else None

    names = "|".join(re.escape(quoted(name)) for name in seen if name != "_")
    used = re.search(rf"(?<![\w.«$-])({names})(?![\w»-])", text) if names else None
    is_bound = used and re.search(rf"(λ[^.]*|\()\s*{re.escape(used[1])}\b[^.]*(\.| :)", text)
    made = [
        ("a spec's name misspelled", first(r"(?<![\w.«$-])specs((?:\.[^\W\d][\w?'-]*)+)", lambda m: f"specs{m[1]}_x")),
        ("a name of `types` misspelled", first(r"(?<![\w.«$-])types\.([\w-]+)", lambda m: f"types.{m[1]}_x")),
        ("a parameter misspelled", copy(text[: used.start()] + "no_such_name" + text[used.end() :]) if used else None),
        ("a value of the wrong type", copy(text[: used.start()] + "refl" + text[used.end() :]) if used and not is_bound else None),
        ("a `.now`, `.old` or `.new` left out", first(r"(?<=[\w»])\.(now|old|new)\b", "")),
        ("`.now` for `.new` or the reverse", first(r"(?<=[\w»])\.(now|old|new)\b", lambda m: ".new" if m[1] == "now" else ".now")),
        ("a `ghost` import left out", next((name for name in sorted(words(text) & imported)), None) and copy(text)),
    ]
    return [(kind, it) for kind, it in made if it]
