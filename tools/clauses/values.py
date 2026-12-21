"""What a clause sees of a Rattle type, as AnTT, by the rules of rattle/compiler/proving/statements (README.md and src/data).

A crate's `types` has its structs, enums, variants and constants. A type with an `impl Model` or an `impl Owns` is seen as its
`Value`, which the compiler keeps in `contracts` and we in a module `models`.
"""

import re

from source import Item, Module, Parser, Problem, resolve, text_of

UNSIGNED = {"u8": 8, "u16": 16, "u32": 32, "u64": 64, "u128": 128, "usize": 64}
SIGNED = {"i8": 8, "i16": 16, "i32": 32, "i64": 64, "i128": 128, "isize": 64}
VOCABULARY = """from Prim.Native.Nat use ℕ as the-Nat
from RattleGenerated.Logic.Types.Values use DynValue as the-Dyn, Unseen as the-Unseen
from RattleGenerated.Prelude use Poll as the-Poll, Result as the-Result, ThisTarget as the-Target
from RattleIeee.Float use Float as the-Float
from RattleIntegers.Integer use ℤ as the-Int
from RattleLanguage.Value use Pointer as the-Pointer
from RattleOwnership.Model use Model as the-Code
from RattleOwnership.References use MutValue as the-Mut, RefValue as the-Ref
from std.Bool use Bool as the-Bool
from std.List use List as the-List
from std.Option use Option as the-Option
"""
RESERVED = set("data record where module mutual deriving use mod pub unfoldable abbrev axiom unfold open unfolding ruleset let in do elim as infix infixl infixr Type coe fcoe tcoe hcom com".split())
PRELUDE_TYPES = {("core", "option", "Option"): "the-Option", ("core", "result", "Result"): "the-Result", ("core", "task", "Poll"): "the-Poll"}


class Unsupported(Exception):
    """A type that this tool can't state."""


def quoted(name):
    return f"«{name}»" if name in RESERVED or "::" in name else name


def parenthesized(text):
    return f"({text})" if " " in text and not (text[0] == "(" and closes_at_end(text)) else text


def closes_at_end(text):
    depth = 0
    for index, it in enumerate(text):
        depth += (it == "(") - (it == ")")
        if depth == 0:
            return index == len(text) - 1
    return False


def type_parameters(item):
    return [it for it in item.generics if it[0] == "type"]


def type_arguments(item, given):
    """What stands for each type parameter, without the constants; None for an allocator that is left out."""
    parameters = [it for it in item.generics if it[0] != "level"]
    return [given[index] if index < len(given) else None for index, it in enumerate(parameters) if it[0] == "type"]


def dashed(item):
    return "-".join(item.path)


def values_name(item):
    return f"{dashed(item)}-Value"


class Env:
    """What the names in a type mean: its module, the values of type parameters, and those of `Self`."""

    def __init__(self, module, types=None, own=None, early=None):
        self.module, self.types, self.own, self.early = module, types or {}, own, early
        # In a field's type, the associated types that nobody can name there. Each stands as `Unit`, and what is around it stays what it is.
        self.unnamed = None


class World:
    """The types and the models that something has asked for, by crate."""

    def __init__(self):
        self.types, self.models, self.notes = {}, {}, {}
        self.index, self.cache, self.rings = {}, {}, {}
        self.library_specs = {}

    def note(self, crate, text):
        found = self.notes.setdefault(crate.name, [])
        if text not in found:
            found.append(text)

    # ---- Reading a type

    def associated(self, env, name):
        if env.unnamed is None:
            raise Unsupported(f"the associated type {name}")
        env.unnamed.append(name)
        return "Unit {0}"

    def value(self, kind, env, used):
        """`used` collects the modules that the term names, such as `cbor-types`."""
        head = kind[0]
        inner = lambda it: parenthesized(self.value(it, env, used))
        if head == "ref":
            return ("the-Mut " if kind[1] else "the-Ref ") + inner(kind[2])
        if head in ("slice", "array"):
            return "the-List " + inner(kind[1])
        if head == "tuple":
            if not kind[1]:
                return "Unit {0}"
            return " × ".join(inner(it) for it in kind[1])
        if head == "never":
            return "Unit {0}"
        if head == "fn":
            return "the-Code"
        if head == "pointer":
            return "the-Pointer"
        if head == "dyn":
            return "the-Dyn"
        if head != "path":
            raise Unsupported("an `impl Trait`" if head == "impl" else "a type that is left out")

        _, segments, qualified = kind
        names = [it[0] for it in segments]
        if qualified:
            return self.associated(env, names[-1])
        if names == ["Self"]:
            if env.own is None:
                raise Unsupported("Self")
            return env.own
        if names[0] == "Self" or len(names) > 1 and names[0] in env.types:
            return self.associated(env, "::".join(names))
        if len(names) == 1:
            name = names[0]
            if name in env.types:
                return env.types[name]
            if name in UNSIGNED or name == "char":
                return "the-Nat"
            if name in SIGNED:
                return "the-Int"
            if name in ("f32", "f64"):
                return "the-Float"
            if name == "bool":
                return "the-Bool"
            if name == "str":
                return "the-List the-Nat"
        it = resolve(env.module, names)
        if not isinstance(it, Item) or it.kind not in ("struct", "enum", "alias"):
            raise Unsupported(f"the type {'::'.join(names)}, which wasn't found")
        given = segments[-1][1]
        if it.kind == "alias":
            types = {p[1]: parenthesized(self.value(a, env, used)) for p, a in zip(type_parameters(it), type_arguments(it, given)) if a}
            if it.aliased is None:
                raise Unsupported(f"the alias {it.name}")
            return self.value(it.aliased, Env(it.module, types, None, env.early), used)
        return self.named(it, given, env, used)

    def arguments(self, it, given, env, used):
        """One for each type parameter. An allocator is the only one that may be left out."""
        types = [p for p in it.generics if p[0] == "type"]
        return [parenthesized(self.value(one, env, used)) if one and not self.is_phantom(it, p) else "(Unit {0})" for p, one in zip(types, type_arguments(it, given))]

    def named(self, it, given, env, used):
        path = (it.crate.name, *it.path)
        arguments = self.arguments(it, given, env, used)
        if path in PRELUDE_TYPES:
            return " ".join([PRELUDE_TYPES[path], *arguments])
        is_early = env.early is it.crate
        if self.described(it):
            if is_early:
                return " ".join([values_name(it), *arguments])
            self.need_model(it)
            used.add(f"{it.crate.name}-models")
            return " ".join([f"{it.crate.name}-models.{values_name(it)}", *arguments])
        self.need_type(it)
        held = [other for other in self.held_described(it)]
        name = self.type_name(it)
        if is_early:
            return " ".join([name, *arguments, *(values_name(other) for other in held)])
        used.add(f"{it.crate.name}-types")
        for other in held:
            self.need_model(other)
            used.add(f"{it.crate.name}-models")
        return " ".join([f"{it.crate.name}-types.{name}", *arguments, *(f"{it.crate.name}-models.{values_name(other)}" for other in held)])

    # ---- What the types of a crate reach

    def described(self, it):
        """Its `impl Model` or `impl Owns`."""
        key = ("described", id(it))
        if key not in self.cache:
            self.cache[key] = None
            modules = [it.module] if it.crate.is_lazy else it.crate.modules
            for module in modules:
                for impl in module.all:
                    if impl.kind == "impl" and impl.trait and impl.trait[0] == "path" and impl.trait[1][-1][0] in ("Model", "Owns") and impl.own[0] == "path":
                        if resolve(module, [s[0] for s in impl.own[1]]) is it:
                            self.cache[key] = impl
        return self.cache[key]

    def held(self, it):
        """The items that its fields mention, but for those behind a pointer, in a signature or in a `PhantomData`."""
        key = ("held", id(it))
        if key not in self.cache:
            found = []
            for _, fields, _, _ in it.variants:
                for field in fields:
                    self.mentioned(field[1], it.module, found, {g[1] for g in it.generics})
            self.cache[key] = found
        return self.cache[key]

    def mentioned(self, kind, module, found, parameters):
        head = kind[0]
        if head in ("ref",):
            self.mentioned(kind[2], module, found, parameters)
        elif head in ("slice", "array"):
            self.mentioned(kind[1], module, found, parameters)
        elif head == "tuple":
            for it in kind[1]:
                self.mentioned(it, module, found, parameters)
        elif head == "path" and not kind[2]:
            names = [it[0] for it in kind[1]]
            if len(names) == 1 and names[0] in parameters:
                return
            it = resolve(module, names)
            if isinstance(it, Item) and it.kind == "alias" and it.aliased:
                self.mentioned(it.aliased, it.module, found, {g[1] for g in it.generics})
            elif isinstance(it, Item) and it.kind in ("struct", "enum"):
                if it.name == "PhantomData":
                    return
                if it not in found:
                    found.append(it)
            given = kind[1][-1][1]
            if isinstance(it, Item) and it.kind in ("struct", "enum"):
                types = [p for p in it.generics if p[0] == "type"]
                given = [one for parameter, one in zip(types, type_arguments(it, given)) if one and not self.is_phantom(it, parameter)]
            for argument in given:
                if argument[0] != "const":
                    self.mentioned(argument, module, found, parameters)

    def is_phantom(self, it, parameter):
        """Whether no field holds a value of this parameter, which then says nothing: only a `PhantomData` or the like has it."""
        if it.name in ("PhantomData", "NonNull"):
            return True
        key = ("phantom", id(it), parameter[1])
        if key not in self.cache:
            self.cache[key] = True  # while it is found out, as for a type that holds itself
            has_private = it.crate.is_lazy and any(not field[2] for _, fields, _, _ in it.variants for field in fields)
            is_plain = not (parameter[2] or it.where or self.described(it) or has_private or any(ghosts for _, _, ghosts, _ in it.variants))
            self.cache[key] = is_plain and not any(self.has(field[1], it.module, parameter[1]) for _, fields, _, _ in it.variants for field in fields)
        return self.cache[key]

    def has(self, kind, module, parameter):
        """Whether a type holds a value of a parameter."""
        head = kind[0]
        if head == "ref":
            return self.has(kind[2], module, parameter)
        if head in ("slice", "array"):
            return self.has(kind[1], module, parameter)
        if head == "tuple":
            return any(self.has(it, module, parameter) for it in kind[1])
        if head != "path":
            return False
        names = [it[0] for it in kind[1]]
        if kind[2] or names[0] == parameter:
            return True
        it, given = resolve(module, names), kind[1][-1][1]
        if isinstance(it, Item) and it.kind in ("struct", "enum"):
            types = [p for p in it.generics if p[0] == "type"]
            return any(one and self.has(one, module, parameter) and not self.is_phantom(it, p) for p, one in zip(types, type_arguments(it, given)))
        return any(self.has(one, module, parameter) for one in given if one[0] != "const")

    def held_described(self, it):
        """Those of its crate with a model that it reaches through plain types, by their paths."""
        found, seen, pending = {}, {id(it)}, [it]
        while pending:
            for other in self.held(pending.pop()):
                if other.crate is not it.crate:
                    continue
                if self.described(other):
                    found["::".join(other.path)] = other
                elif id(other) not in seen:
                    seen.add(id(other))
                    pending.append(other)
        return [found[path] for path in sorted(found)]

    def ring(self, it):
        """The plain types that reach it and that it reaches, itself first in the order of paths; empty if it doesn't recur."""
        if id(it) not in self.rings:
            reach = {}

            def reached(one):
                if id(one) not in reach:
                    found, pending = {}, [one]
                    while pending:
                        for other in self.held(pending.pop()):
                            if other.crate is it.crate and not self.described(other) and id(other) not in found:
                                found[id(other)] = other
                                pending.append(other)
                    reach[id(one)] = found
                return reach[id(one)]

            members = [other for other in reached(it).values() if id(it) in reached(other)]
            self.rings[id(it)] = sorted(members, key=lambda other: "::".join(other.path))
        return self.rings[id(it)]

    # ---- Names in `types`

    def names(self, crate):
        """What each name in a crate's `types` is: a type, an enum for its variant, or a constant."""
        if crate.name not in self.index:
            found, variants = {}, {}
            for it in crate.of_kind("enum"):
                for variant in it.variants:
                    variants.setdefault(variant[0], []).append(it)
            for it in crate.of_kind("struct", "enum"):
                if not self.described(it):
                    found.setdefault(self.type_name(it, variants), []).append(it)
            for name, enums in variants.items():
                found.setdefault(name, []).extend(it for it in enums if not self.described(it))
            for it in crate.of_kind("const", "static"):
                name = dashed(it)
                found.setdefault(f"{name}-Constant" if name in variants else name, []).append(it)
            for impl in crate.impls():
                if impl.trait is None and impl.own[0] == "path":
                    for it in impl.items:
                        if it.kind == "const":
                            it.of_impl = impl
                            found.setdefault("-".join([*impl.module.path, f"impl-{impl.own[1][-1][0]}", it.name]), []).append(it)
            self.index[crate.name] = found
        return self.index[crate.name]

    def type_name(self, it, variants=None):
        """A type at the crate's root that shares its name with a variant gets a suffix."""
        if len(it.path) == 1:
            if variants is None:
                key = ("variants", it.crate.name)
                if key not in self.cache:
                    self.cache[key] = {variant[0] for other in it.crate.of_kind("enum") for variant in other.variants}
                variants = self.cache[key]
            if it.name in variants:
                return f"{it.name}-Type"
        return dashed(it)

    def need_names(self, crate, names):
        for name in names:
            for it in self.names(crate).get(name, []):
                if it.kind in ("const", "static"):
                    self.need_constant(it, name)
                else:
                    self.need_type(it)

    # ---- Declaring

    def out(self, crate):
        return self.types.setdefault(crate.name, {"order": [], "done": set(), "used": set(), "crate": crate})

    def need_type(self, it):
        out = self.out(it.crate)
        if id(it) in out["done"]:
            return
        ring = self.ring(it)
        members = ring or [it]
        for member in members:
            out["done"].add(id(member))
        for member in members:
            for other in self.held(member):
                if other.crate is it.crate and not self.described(other) and other not in members:
                    self.need_type(other)
        text = self.declare_ring(members, out["used"]) if ring else None
        if text is not None:
            out["order"].append((it, text))
        else:
            for member in members:
                out["order"].append((member, self.declare(member, out["used"], is_unseen=bool(ring))))

    def binders(self, it, held):
        texts = [f"({p[1]} : Type 0)" for p in type_parameters(it)]
        for other in held:
            texts.append(f"({values_name(other)} : {'Type 0 → ' * len(type_parameters(other))}Type 0)")
        return "".join(f" {text}" for text in texts)

    def field_type(self, it, kind, used):
        env = Env(it.module, {p[1]: p[1] for p in type_parameters(it)}, None, it.crate)
        held = self.held_described(it)
        env.own = " ".join([self.type_name(it), *(p[1] for p in type_parameters(it)), *(values_name(o) for o in held)])
        env.unnamed = []
        place = f"{'::'.join(it.path)} (line {it.line})"
        try:
            text = self.value(kind, env, used)
        except Unsupported as problem:
            self.note(it.crate, f"{place} has a field with {problem}, and the field stands as `Unit`")
            return "Unit {0}"
        for name in env.unnamed:
            self.note(it.crate, f"{place} has a field with the associated type {name}, which stands as `Unit` in it")
        return text

    def declare(self, it, used, is_unseen):
        name, held = quoted(self.type_name(it)), self.held_described(it)
        binders = self.binders(it, held)
        if is_unseen or it.kind == "enum" and not it.variants:
            if is_unseen:
                self.note(it.crate, f"{'::'.join(it.path)} recurs in a way that no data type can, so clauses see an `Unseen`")
            return f"abbrev pub {name} :{binders and binders + ' →'} Type 0\n{name}{''.join(' _' for _ in type_parameters(it) + held)} = {'the-Unseen' if is_unseen else 'Unit {0}'}\n"
        if it.kind == "struct":
            taken = {p[1] for p in type_parameters(it)}
            rows = []
            for field, kind, _, _ in it.variants[0][1]:
                field = f"field-{field}" if field[0].isdigit() else field
                rows.append(f"  pub {quoted(field)} : {self.field_type(it, kind, used)}\n")
            if taken & {field[0] for field in it.variants[0][1]}:
                self.note(it.crate, f"{it.name} has a field with a parameter's name")
            if not rows:
                return f"pub record {name}{binders} : Type 0 where\n"
            return f"pub record {name}{binders} : Type 0 where\n" + "".join(rows)
        whole = " ".join([name, *(p[1] for p in type_parameters(it)), *(values_name(o) for o in held)])
        rows = []
        for variant, fields, _, _ in it.variants:
            parts = [parenthesized(self.field_type(it, kind, used)) for _, kind, _, _ in fields]
            rows.append(f"  {quoted(variant)} : {' → '.join([*parts, whole])}\n")
        return f"pub data {name}{binders} : Type 0 where\n" + "".join(rows)

    def declare_ring(self, members, used):
        """One block, with a copy of each list, option and pair on the way to a member. None if a field holds one in another way."""
        ids = {id(it) for it in members}
        held = self.held_described(members[0])
        parameters = [p[1] for p in type_parameters(members[0])]
        after = "".join(f" {it}" for it in [*parameters, *(values_name(o) for o in held)])
        copies = {}

        def holds(kind, module, generics):
            found = []
            self.mentioned(kind, module, found, generics)
            return any(id(it) in ids for it in found)

        def piece(kind, it, variant, pairs):
            generics = {g[1] for g in it.generics}
            while kind[0] == "path" and not kind[2] and [s[0] for s in kind[1]] != ["Self"]:
                target = resolve(it.module, [s[0] for s in kind[1]])
                if isinstance(target, Item) and target.kind == "alias" and not target.generics:
                    kind = target.aliased
                else:
                    break
            if not holds(kind, it.module, generics):
                return parenthesized(self.field_type(it, kind, used)), None
            if kind[0] == "array":
                return copy(piece(kind[1], it, variant, pairs), "list")
            if kind[0] == "tuple" and len(kind[1]) == 2:
                pairs[0] += 1
                part = "pair" if pairs[0] == 1 else f"pair-{pairs[0]}"
                part = f"{variant}-{part}" if it.kind == "enum" else part
                left, right = (piece(k, it, variant, pairs)[0] for k in kind[1])
                full = f"{dashed(it)}-{part}"
                copies.setdefault(full, [f"{full}-make : {left} → {right} → {full}{after}"])
                return parenthesized(f"{full}{after}"), (it, part)
            if kind[0] != "path":
                raise Unsupported("another container")
            target = resolve(it.module, [s[0] for s in kind[1]])
            if id(target) in ids:
                return parenthesized(f"{quoted(self.type_name(target))}{after}"), (target, "")
            names, given = (target.crate.name, target.name), kind[1][-1][1]
            if names == ("alloc", "Box"):
                return piece(given[0], it, variant, pairs)
            if names == ("alloc", "Vec"):
                return copy(piece(given[0], it, variant, pairs), "list")
            if names == ("core", "Option"):
                return copy(piece(given[0], it, variant, pairs), "option")
            raise Unsupported("another container")

        def copy(inside, word):
            inner, (owner, part) = inside
            part = f"{part}-{word}" if part else word
            full = f"{dashed(owner)}-{part}"
            whole = f"{full}{after}"
            if word == "list":
                rows = [f"{full}-nil : {whole}", f"{full}-cons : {inner} → {parenthesized(whole)} → {whole}"]
            else:
                rows = [f"{full}-none : {whole}", f"{full}-some : {inner} → {whole}"]
            copies.setdefault(full, rows)
            return parenthesized(whole), (owner, part)

        plain = {id(it): [v[0] if it.kind == "enum" else "make" for v in it.variants] for it in members}
        blocks = []
        try:
            for it in members:
                rows = []
                for variant, fields, ghosts, _ in it.variants:
                    if ghosts:
                        raise Unsupported("a ghost field")
                    name = variant if it.kind == "enum" else "make"
                    if any(name in plain[id(other)] for other in members if other is not it):
                        name = f"{dashed(it)}::{name}"
                    pairs = [0]
                    parts = [piece(kind, it, variant, pairs)[0] for _, kind, _, _ in fields]
                    rows.append(f"{quoted(name)} : {' → '.join([*parts, quoted(self.type_name(it)) + after])}")
                blocks.append((quoted(self.type_name(it)), rows))
        except Unsupported:
            return None
        binders = self.binders(members[0], held)
        lines = ["mutual"] if len(blocks) + len(copies) > 1 else []
        pad = "  " if lines else ""
        for name, rows in [*blocks, *copies.items()]:
            lines += [f"{pad}pub data {name}{binders} : Type 0 where", *(f"{pad}  {row}" for row in rows), ""]
        return "\n".join(lines) + "\n"

    # ---- Constants

    def need_constant(self, it, name):
        out = self.out(it.crate)
        if (id(it), name) in out["done"]:
            return
        out["done"].add((id(it), name))
        kind, module = it.type, it.module
        while kind[0] == "path" and isinstance(alias := resolve(module, [s[0] for s in kind[1]]), Item) and alias.kind == "alias":
            kind, module = alias.aliased, alias.module
        element = kind[1] if kind[0] == "array" else kind
        scalar = element[1][0][0] if element[0] == "path" and len(element[1]) == 1 else None
        if scalar not in {**UNSIGNED, **SIGNED, "bool": 1, "char": 1}:
            self.note(it.crate, f"types.{name} is a constant that isn't a number or an array of them, so no clause can name it")
            return
        of = {"bool": "the-Bool"}.get(scalar, "the-Int" if scalar in SIGNED else "the-Nat")
        whole = f"the-List {of}" if kind[0] == "array" else of
        try:
            found = self.evaluate(it.value, it.module, getattr(it, "of_impl", None))
            text = f"[ {', '.join(written(one, scalar) for one in found)} ]" if kind[0] == "array" else written(found, scalar)
            if kind[0] == "array" and not found:
                text = "[]"
            text = f"abbrev pub {quoted(name)} : {whole}\n{quoted(name)} = {text}\n"
        except (Unsupported, Problem, SyntaxError, TypeError, ValueError, ZeroDivisionError, RecursionError) as problem:
            self.note(it.crate, f"the value of types.{name} wasn't computed ({problem}), so it stands for any")
            text = f"axiom pub {quoted(name)} : {whole}\n"
        out["order"].append((it, text))

    def evaluate(self, tokens, module, impl, depth=0):
        """A constant expression of numbers, which is all that ours need."""
        if depth > 30:
            raise Unsupported("a cycle")
        parts, at = [], 0
        while at < len(tokens):
            it = tokens[at]
            if it.kind == "number":
                parts.append(str(int(re.sub(r"_|(?<=[\da-fA-F])[ui](8|16|32|64|128|size)$", "", it.text), 0)))
            elif it.kind == "char":
                body = it.text.removeprefix("b")[1:-1]
                parts.append(str(ord(body.encode().decode("unicode_escape") if body[0] == "\\" else body)))
            elif it.kind == "string" and it.text[0] == "b":
                parts.append(str(list(eval(it.text))))
            elif it.text in ("true", "false"):
                parts.append(it.text.capitalize())
            elif it.text == "as":
                at += 2
                continue
            elif it.kind == "word":
                path = [it.text]
                while at + 2 < len(tokens) and tokens[at + 1].text == "::":
                    path.append(tokens[at + 2].text)
                    at += 2
                parts.append(self.constant(path, module, impl, depth))
                if at + 4 < len(tokens) + 1 and [t.text for t in tokens[at + 1 : at + 5]] == [".", "len", "(", ")"]:
                    parts[-1] = f"len({parts[-1]})"
                    at += 4
            elif it.text == ";":
                parts.append(";")
            elif it.text == "/":
                parts.append("//")
            elif it.text == "*" and (not parts or parts[-1] in ("(", "[", ",")):
                pass  # a dereference
            elif it.text in "()[],+-*%&|^<>!":
                parts.append(it.text)
            else:
                raise Unsupported(f"`{it.text}` in it")
            at += 1
        text = " ".join(parts).replace("< <", "<<").replace("> >", ">>")
        if match := re.fullmatch(r"\[ (.*) ; (.*) \]", text):
            text = f"[ {match[1]} ] * ( {match[2]} )"
        if "!" in text or ";" in text:
            raise Unsupported("`!` in it")
        if len(text) > 200000:
            raise Unsupported("too long")
        return eval(text, {"__builtins__": {}, "len": len})

    def constant(self, path, module, impl, depth):
        if len(path) == 2 and path[0] in {**UNSIGNED, **SIGNED}:
            bits, is_signed = {**UNSIGNED, **SIGNED}[path[0]], path[0] in SIGNED
            known = {"MAX": 2 ** (bits - is_signed) - 1, "MIN": -(2 ** (bits - 1)) if is_signed else 0, "BITS": bits}
            if path[1] in known:
                return f"({known[path[1]]})"
        if len(path) == 2 and path[0] == "Self" and impl:
            for it in impl.items:
                if it.kind == "const" and it.name == path[1]:
                    return f"({self.evaluate(it.value, module, impl, depth + 1)})"
        it = resolve(module, path, "values")
        if not isinstance(it, Item) or it.kind not in ("const", "static"):
            raise Unsupported(f"`{'::'.join(path)}` in it")
        return f"({self.evaluate(it.value, it.module, getattr(it, 'of_impl', None), depth + 1)})"

    # ---- Models

    def need_model(self, it):
        out = self.models.setdefault(it.crate.name, {"order": [], "done": set(), "crate": it.crate})
        if id(it) in out["done"]:
            return
        out["done"].add(id(it))
        impl = self.described(it)
        value = next((ghost[2] for ghost in impl.ghosts if ghost[0] == "Value" and ghost[2]), None)
        if value is None:
            self.note(it.crate, f"{'::'.join(it.path)} has a model with no `Value`")
        out["order"].append((it, impl, value))


def written(number, scalar):
    if scalar == "bool":
        return "true" if number else "false"
    if scalar in SIGNED:
        return f"pos {number}" if number >= 0 else f"negsuc {-number - 1}"
    return str(number)
