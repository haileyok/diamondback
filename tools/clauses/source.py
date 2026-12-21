"""Reads the parts of Rattle's source that contracts are about: items, their types and their clauses, and what a path names.

It is no compiler. A body is read only for the closures and the functions in it, and `cfg`s but `cfg(test)` count as met.
"""

import pathlib
import re

TOKEN = re.compile(
    r"""(?P<space>\s+|//(?![/!])[^\n]*|////[^\n]*)
    |(?P<doc>//[/!][^\n]*)
    |(?P<comment>/\*)
    |(?P<string>(?:b|c)?r(?P<h>\#*)"[\s\S]*?"(?P=h)|[bc]?"(?:[^"\\]|\\[\s\S])*")
    |(?P<char>b?'(?:\\(?:x[0-9a-fA-F]{2}|u\{[^}]*\}|.)|[^\\'\n])')
    |(?P<life>'[A-Za-z_]\w*)
    |(?P<word>(?:r\#)?[^\W\d]\w*)
    |(?P<number>\d\w*(?:\.\d\w*)?)
    |(?P<punct>->|=>|::|\.\.|[\s\S])""",
    re.X,
)
OPEN, CLOSE = {"(": ")", "[": "]", "{": "}"}, {")", "]", "}"}
CLAUSES = {"requires", "ensures", "panics_only_if", "total_if", "always", "canceled", "spec"}
# Who may use an item, a method or a field: only its module, no more than its crate (`pub(crate)` and the like), or whoever can name it
PRIVATE, IN_CRATE, PUBLIC = range(3)


class Problem(Exception):
    pass


class Rule(str):
    """What the compiler refuses, and not only what this tool can't read."""


class Tok:
    """`made` is None in the source, and in what a macro wrote "rule" or "argument". `is_antt` says that a rule's `{` opens AnTT."""

    __slots__ = ("kind", "text", "line", "column", "before", "made", "is_antt")

    def __init__(self, kind, text, line, column, before, made=None):
        self.kind, self.text, self.line, self.column, self.before = kind, text, line, column, before
        self.made, self.is_antt = made, False

    def __repr__(self):
        return f"{self.text}@{self.line}"


def lex(text):
    """The tokens, each with the space before it. A doc comment is the attribute that it stands for."""
    tokens, at, before, line, start = [], 0, "", 1, 0
    while at < len(text):
        it = TOKEN.match(text, at)
        kind, end = it.lastgroup, it.end()
        if kind == "h":
            kind = "string"
        if kind == "comment":
            depth, end = 1, at + 2
            while depth and end < len(text):
                if text.startswith("/*", end):
                    depth, end = depth + 1, end + 2
                elif text.startswith("*/", end):
                    depth, end = depth - 1, end + 2
                else:
                    end += 1
        whole = text[at:end]
        if kind in ("space", "comment"):
            before += whole if kind == "space" and not whole.startswith("//") else " " + "\n" * whole.count("\n")
        elif kind == "doc":
            inner = whole.startswith("//!")
            for part in ["#", *(["!"] if inner else []), "[", "doc", "=", '"' + whole[3:].replace('"', "'").replace("\\", "/") + '"', "]"]:
                tokens.append(Tok("string" if part[0] == '"' else "word" if part == "doc" else "punct", part, line, at - start, before))
                before = ""
        else:
            tokens.append(Tok(kind, whole, line, at - start, before))
            before = ""
        line += whole.count("\n")
        if "\n" in whole:
            start = at + whole.rfind("\n") + 1
        at = end
    return tokens


def text_of(tokens):
    return "".join((it.before if index else "") + it.text for index, it in enumerate(tokens))


class Clause:
    """A piece of AnTT in the source: its lines, each with where it is there."""

    def __init__(self, keyword, name, tokens, line, star=False):
        self.keyword, self.name, self.line, self.star = keyword, name, line, star
        self.tokens = tokens

    @property
    def text(self):
        return text_of(self.tokens)

    def lines(self):
        """(text, source line, column where the text begins), dedented as a whole."""
        rows = []
        for it in self.tokens:
            if "\n" in it.before and rows:
                rows.append(["", it.line, it.column])
            elif not rows:
                rows.append(["", it.line, it.column])
            else:
                rows[-1][0] += it.before
            rows[-1][0] += it.text
        return rows


class Item:
    def __init__(self, kind, name, line, **rest):
        self.kind, self.name, self.line = kind, name, line
        self.module = None
        self.generics, self.where = [], []
        self.__dict__.update(rest)

    @property
    def path(self):
        return [*self.module.path, self.name]

    @property
    def crate(self):
        return self.module.crate

    def __repr__(self):
        return f"{self.kind} {'::'.join(self.path) if self.module else self.name}"


# ---- Types are tuples: ("path", [(name, [arguments])..], self type or None), ("ref", is_mut, type), ("slice", type),
# ("array", type, tokens of the length), ("tuple", types), ("fn",), ("pointer",), ("dyn",), ("never",), ("infer",), ("impl", bounds),
# ("const", tokens)


class Parser:
    def __init__(self, tokens, macros=None, depth=0):
        self.tokens, self.at, self.macros, self.depth = tokens, 0, macros if macros is not None else {}, depth
        self.problems = []

    def within(self, tokens):
        """One for a part of these tokens, that says what it finds to this one."""
        inner = Parser(tokens, self.macros, self.depth)
        inner.problems = self.problems
        return inner

    def refuse(self, line, what):
        if (line, what) not in self.problems:
            self.problems.append((line, Rule(what)))

    # ---- Tokens

    def peek(self, ahead=0):
        return self.tokens[self.at + ahead].text if self.at + ahead < len(self.tokens) else ""

    def kind(self, ahead=0):
        return self.tokens[self.at + ahead].kind if self.at + ahead < len(self.tokens) else ""

    @property
    def line(self):
        return self.tokens[min(self.at, len(self.tokens) - 1)].line if self.tokens else 0

    def next(self):
        if self.at >= len(self.tokens):
            raise Problem("the source ends early")
        self.at += 1
        return self.tokens[self.at - 1]

    def eat(self, *texts):
        for index, text in enumerate(texts):
            if self.peek(index) != text:
                return False
        self.at += len(texts)
        return True

    def expect(self, text):
        if not self.eat(text):
            raise Problem(f"line {self.line}: expected {text} and found {self.peek()}")

    def word(self):
        if self.kind() != "word":
            raise Problem(f"line {self.line}: expected a name and found {self.peek()}")
        return self.next().text.removeprefix("r#")

    def group(self):
        """The tokens inside the brackets that open here."""
        start, depth = self.at, 0
        while True:
            text = self.next()
            if text.kind == "punct":
                depth += (text.text in OPEN) - (text.text in CLOSE)
            if depth == 0:
                return self.tokens[start + 1 : self.at - 1]

    def until(self, *stops):
        """Up to one of these outside brackets, which stays."""
        start = self.at
        while self.at < len(self.tokens) and self.peek() not in stops:
            if self.peek() in OPEN and self.kind() == "punct":
                self.group()
            else:
                self.at += 1
        return self.tokens[start : self.at]

    # ---- Types

    def lifetime_or_binder(self):
        if self.eat("for"):
            self.angles()

    def angles(self):
        self.expect("<")
        depth = 1
        while depth:
            text = self.next().text
            depth += (text == "<") - (text == ">")

    def type(self):
        self.lifetime_or_binder()
        if self.eat("("):
            types = []
            while not self.eat(")"):
                types.append(self.type())
                if not self.eat(",") and self.peek() != ")":
                    self.expect(",")
                if len(types) == 1 and self.tokens[self.at - 1].text != "," and self.peek() == ")":
                    self.next()
                    return types[0]
            return ("tuple", types)
        if self.eat("&"):
            if self.kind() == "life":
                self.next()
            pin = self.eat("pin")
            is_mut = self.eat("mut")
            if pin and not is_mut:
                self.eat("const")
            return ("ref", is_mut, self.type())
        if self.eat("*"):
            self.next()
            self.type()
            return ("pointer",)
        if self.eat("["):
            element = self.type()
            if self.eat(";"):
                length = self.until("]")
                self.expect("]")
                return ("array", element, length)
            self.expect("]")
            return ("slice", element)
        if self.eat("!"):
            return ("never",)
        if self.eat("_"):
            return ("infer",)
        if self.peek() in ("unsafe", "extern", "fn"):
            self.eat("unsafe")
            if self.eat("extern") and self.kind() == "string":
                self.next()
            self.expect("fn")
            self.group()
            if self.eat("->"):
                self.type()
            return ("fn",)
        if self.peek() in ("dyn", "impl"):
            word = self.next().text
            return ("dyn",) if word == "dyn" and self.bounds() is not None else ("impl", self.bounds())
        if self.eat("<"):
            own = self.type()
            trait = self.type() if self.eat("as") else None
            self.expect(">")
            self.expect("::")
            rest = self.path()
            return ("path", rest, (own, trait))
        return ("path", self.path(), None)

    def path(self):
        segments = []
        self.eat("::")
        while True:
            name, arguments = self.word(), []
            if self.peek() == "::" and self.peek(1) == "<":
                self.next()
            if self.peek() == "<":
                arguments = self.arguments()
            elif self.peek() == "(" and name in ("Fn", "FnMut", "FnOnce", "AsyncFn", "AsyncFnMut", "AsyncFnOnce"):
                inner = Parser(self.group())
                given = []
                while inner.at < len(inner.tokens):
                    given.append(inner.type())
                    inner.eat(",")
                arguments = [("tuple", given), self.type() if self.eat("->") else ("tuple", [])]
            segments.append((name, arguments))
            if not (self.peek() == "::" and self.kind(1) == "word"):
                return segments
            self.next()

    def arguments(self):
        self.expect("<")
        found = []
        while not self.eat(">"):
            if self.kind() == "life":
                self.next()
            elif self.kind() == "word" and self.peek(1) == "=":
                self.next()
                self.next()
                self.type()
            elif self.kind() == "word" and self.peek(1) == ":" and self.peek(2) != ":":
                self.next()
                self.next()
                self.bounds()
            elif self.peek() == "{":
                found.append(("const", self.group()))
            elif self.kind() in ("number", "char", "string") or self.peek() == "-":
                found.append(("const", self.until(",", ">")))
            else:
                found.append(self.type())
            if not self.eat(",") and self.peek() != ">":
                self.expect(",")
        return found

    def bounds(self):
        """Traits, without lifetimes and markers such as `?Sized`."""
        found = []
        while True:
            if self.kind() == "life":
                self.next()
            elif self.eat("("):
                found += self.bounds()
                self.expect(")")
            elif self.peek() in ("?", "~"):
                self.next()
                self.eat("const")
                self.type()
            elif self.kind() == "word" or self.peek() == "::":
                self.lifetime_or_binder()
                found.append(self.type())
            if not self.eat("+"):
                return found

    def generics(self):
        found = []
        if not self.eat("<"):
            return found
        while not self.eat(">"):
            self.attributes()
            if self.kind() == "life":
                self.next()
                if self.eat(":"):
                    self.until(",", ">")
            elif self.peek() in ("level", "logic") and self.kind(1) == "word":
                self.next()
                found.append(("level", self.word(), []))
            elif self.eat("const"):
                name = self.word()
                self.expect(":")
                found.append(("const", name, self.type()))
                if self.eat("="):
                    self.until(",", ">")
            else:
                name = self.word()
                found.append(("type", name, self.bounds() if self.eat(":") else []))
                if self.eat("="):
                    self.type()
            if not self.eat(",") and self.peek() != ">":
                self.expect(",")
        return found

    def where_clause(self):
        found = []
        if not self.eat("where"):
            return found
        while self.peek() not in ("{", ";", "", "ghost", *CLAUSES):
            if self.kind() == "life":
                self.next()
                self.expect(":")
                self.until(",", "{", ";", *CLAUSES)
            elif self.peek() == "logic" and self.kind(1) == "word":
                self.next()
                self.next()
            else:
                self.lifetime_or_binder()
                own = self.type()
                if self.eat(">"):  # a bound between levels
                    self.until(",", "{", ";", *CLAUSES)
                else:
                    self.expect(":")
                    found.append((own, self.bounds()))
            if not self.eat(","):
                break
        return found

    # ---- Attributes and items

    def attributes(self):
        """Whether to leave out the item that these are on, and their texts."""
        found = []
        while self.peek() == "#" and (self.peek(1) == "[" or self.peek(1) == "!" and self.peek(2) == "["):
            self.next()
            self.eat("!")
            found.append(text_of(self.group()))
        return found

    def visibility(self):
        if self.eat("pub"):
            if self.peek() == "(" and self.peek(1) in ("crate", "super", "self", "in"):
                self.group()
                return IN_CRATE
            return PUBLIC
        return PRIVATE

    def items(self, end=""):
        """Those up to `end`. One that can't be read is a problem, and is passed over."""
        found = []
        while self.at < len(self.tokens) and self.peek() != end:
            start = self.at
            try:
                found += self.item()
                if self.at == start:
                    raise Problem(f"line {self.line}: a stray {self.peek()}")
            except Problem as problem:
                self.problems.append((self.tokens[start].line, str(problem)))
                self.at = max(self.at, start + 1)
                while self.at < len(self.tokens) and self.peek() != end:
                    if self.peek() == "{":
                        self.group()
                        break
                    if self.peek() in ("(", "["):
                        self.group()
                    elif self.next().text == ";":
                        break
        return found

    def item(self):
        attributes = self.attributes()
        if self.at >= len(self.tokens) or self.peek() in CLOSE:
            return []
        is_left_out = any(re.match(r"cfg\s*\(\s*(test|not\s*\(\s*target_arch)", it) for it in attributes)
        found = self.item_after(attributes)
        for it in found:
            it.attributes = attributes
        return [] if is_left_out else found

    def item_after(self, attributes):
        line = self.line
        if self.peek() == "ghost" and self.peek(1) == "{":
            self.next()
            inner = self.group()
            self.eat(";")
            return [Item("import", "", line, clause=Clause("import", None, inner, line))]
        if self.peek() == "macro_rules" and self.peek(1) == "!":
            self.at += 2
            name, rules = self.word(), Parser(self.group())
            self.eat(";")
            parsed = []
            while rules.at < len(rules.tokens):
                pattern = rules.group()
                rules.expect("=>")
                body = rules.group()
                if not any(it.made for it in body):  # one that a macro wrote can have no contracts
                    find_antt(body)
                for it in body:
                    it.made = "rule"
                parsed.append((pattern, body))
                rules.eat(";")
            self.macros[name] = parsed
            return [Item("macro", name, line, rules=parsed)]
        if self.kind() == "word" and self.peek(1) == "!" or self.peek(1) == "::" and self.peek() not in ("extern", "use"):
            path = self.path()
            self.expect("!")
            name = path[-1][0]
            given = self.group()
            self.eat(";")
            if name not in self.macros:
                return [Item("invocation", name, line)]
            for pattern, body in self.macros[name]:
                bound = match(pattern, given)
                if bound is not None:
                    if self.depth > 6:
                        raise Problem(f"line {line}: {name}! is too deep")
                    if find_antt(given, mark=False):
                        self.refuse(line, f"{name}!: a contract can't be passed to a macro")
                    elif any(it.is_antt for it in body) and any(it.text in ("enum", "fn", "impl", "struct", "trait") for it in given):
                        self.refuse(line, f"{name}!: {NO_CONTRACT}, as it is passed an item")
                    inner = Parser(transcribe(body, bound, self.refuse), self.macros, self.depth + 1)
                    inner.problems = self.problems
                    return inner.items()
            raise Problem(f"line {line}: no rule of {name}! fits")

        is_public = self.visibility()
        words = []
        while self.peek() in ("unsafe", "const", "async", "extern", "default", "final", "asm", "safe", "auto") and self.peek(1) not in ("{", ":", "="):
            if self.peek() == "const" and self.peek(1) not in ("unsafe", "async", "extern", "fn", "safe"):
                break
            if self.peek() == "extern" and self.peek(1) == "crate":
                break
            words.append(self.next().text)
            if words[-1] == "extern" and self.kind() == "string":
                self.next()
        if words and words[-1] == "extern" and self.peek() == "{" or self.peek() == "extern":
            if self.eat("extern"):
                if self.kind() == "string":
                    self.next()
                if self.eat("crate"):
                    self.until(";")
                    self.next()
                    return []
            inner = self.within(self.group())
            found = inner.items()
            return found

        word = self.next().text
        if word == "use":
            found = []
            self.use([], found)
            self.expect(";")
            return [Item("use", alias or "", line, target=path, is_public=is_public) for path, alias in found]
        if word == "mod":
            name = self.word()
            if self.eat(";"):
                return [Item("mod", name, line, items=None, is_public=is_public)]
            inner = self.within(self.group())
            found = inner.items()
            return [Item("mod", name, line, items=found, is_public=is_public)]
        if word in ("struct", "union") or word == "enum":
            return [self.data(word, line, is_public)]
        if word == "type":
            name = self.word()
            generics = self.generics()
            bounds = self.bounds() if self.eat(":") else []
            where = self.where_clause()
            aliased = self.type() if self.eat("=") else None
            where += self.where_clause()
            self.expect(";")
            return [Item("alias", name, line, generics=generics, where=where, aliased=aliased, bounds=bounds)]
        if word in ("const", "static"):
            self.eat("mut")
            name = self.word()
            generics = self.generics()
            self.expect(":")
            kind = self.type()
            value = self.until(";") if self.eat("=") else []
            self.expect(";")
            return [Item(word, name, line, type=kind, value=value, generics=generics)]
        if word == "trait":
            name, generics = self.word(), self.generics()
            supers = self.bounds() if self.eat(":") else []
            where = self.where_clause()
            inner = self.within(self.group())
            ghosts, items = inner.members()
            return [Item("trait", name, line, generics=generics, where=where, supers=supers, ghosts=ghosts, items=items, is_public=is_public)]
        if word == "impl":
            generics = self.generics()
            is_negative = self.eat("!")
            own, trait, given = self.type(), None, ""
            if self.eat("for"):
                self.lifetime_or_binder()
                trait, own = own, self.type()
            if self.eat("as"):
                given = self.word()
            where = self.where_clause()
            if self.eat(";"):
                return []
            inner = self.within(self.group())
            ghosts, items = inner.members()
            if is_negative:
                return []
            return [Item("impl", given, line, generics=generics, where=where, own=own, trait=trait, ghosts=ghosts, items=items)]
        if word == "fn":
            found = self.function(line)
            found.is_public = is_public
            return [found]
        raise Problem(f"line {line}: what is {word}?")

    def use(self, before, found):
        if self.eat("::"):
            before = ["::"]
        if self.eat("{"):
            while not self.eat("}"):
                self.use(before, found)
                self.eat(",")
            return
        if self.eat("*"):
            found.append((before, "*"))
            return
        name = self.word()
        if self.eat("::"):
            self.use([*before, name], found)
            return
        path = before if name == "self" and before else [*before, name]
        alias = self.next().text if self.eat("as") else path[-1]
        found.append((path, alias))

    def ghost(self):
        """`ghost name: { type } = { value }`, with either part left out."""
        line, start = self.line, self.at
        self.expect("ghost")
        name = self.word()
        if self.peek() == "<":
            self.angles()
        kind = Clause("ghost", name, self.antt(start), line) if self.eat(":") else None
        value = Clause("ghost", name, self.antt(start), line) if self.eat("=") else None
        return (name, kind, value, line)

    def antt(self, start):
        """The AnTT text here, in a contract that begins at the token `start`."""
        before, opening = self.tokens[start : self.at], self.tokens[self.at :][:1]
        if opening and opening[0].made and not opening[0].is_antt:
            given = [it.text for it in before if it.made == "argument"]
            self.refuse(before[0].line, NO_CONTRACT + (f", as `{given[0]}` in it comes from an argument" if given else ""))
        return self.group()

    def members(self):
        ghosts, items = [], []
        while self.at < len(self.tokens):
            start = self.at
            self.attributes()
            if self.at >= len(self.tokens):
                break
            if self.peek() == "ghost" and self.peek(1) != "{":
                ghosts.append(self.ghost())
                self.eat(";")
            else:
                self.at = start
                before = len(self.problems)
                try:
                    items += self.item()
                except Problem as problem:
                    if len(self.problems) == before:
                        self.problems.append((self.tokens[start].line, str(problem)))
                    self.at = max(self.at, start + 1)
                    while self.at < len(self.tokens) and self.peek() not in ("fn", "pub", "ghost", "#"):
                        self.group() if self.peek() in OPEN else self.next()
        return ghosts, items

    def fields(self, tokens, is_named):
        inner, fields, ghosts = self.within(tokens), [], []
        while inner.at < len(inner.tokens):
            attributes = inner.attributes()
            if inner.at >= len(inner.tokens):
                break
            if inner.peek() == "ghost" and is_named:
                ghosts.append(inner.ghost())
            else:
                is_public, line = inner.visibility(), inner.line
                name = inner.word() if is_named else str(len(fields))
                if is_named:
                    inner.expect(":")
                fields.append((name, inner.type(), is_public, line))
            if not inner.eat(",") and inner.at < len(inner.tokens):
                inner.expect(",")
        return fields, ghosts

    def data(self, word, line, is_public):
        name, generics = self.word(), self.generics()
        where = self.where_clause()
        if word != "enum":
            if self.peek() == "(":
                fields, ghosts = self.fields(self.group(), False)
                where += self.where_clause()
                self.expect(";")
            elif self.eat(";"):
                fields, ghosts = [], []
            else:
                fields, ghosts = self.fields(self.group(), True)
            return Item("struct", name, line, generics=generics, where=where, variants=[(name, fields, ghosts, line)], is_public=is_public)

        inner, variants = self.within(self.group()), []
        while inner.at < len(inner.tokens):
            inner.attributes()
            if inner.at >= len(inner.tokens):
                break
            at, variant, fields, ghosts = inner.line, inner.word(), [], []
            if inner.peek() in ("(", "{"):
                is_named = inner.peek() == "{"
                fields, ghosts = self.fields(inner.group(), is_named)
            if inner.eat("="):
                inner.until(",")
            variants.append((variant, fields, ghosts, at))
            inner.eat(",")
        return Item("enum", name, line, generics=generics, where=where, variants=variants, is_public=is_public)

    def function(self, line):
        name, generics = self.word(), self.generics()
        parameters, passed, given = [], [], Parser(self.group())
        while given.at < len(given.tokens):
            given.attributes()
            start = given.at
            parameters.append(given.parameter())
            passed += [(it.line, it.text) for it in given.tokens[start : given.at] if it.made == "argument" and it.text == parameters[-1][0]][:1]
            if not given.eat(",") and given.at < len(given.tokens):
                given.expect(",")
        result = self.type() if self.eat("->") else ("tuple", [])
        where, clauses, ghosts = [], [], []
        while True:
            if self.peek() == "where":
                where += self.where_clause()
            elif self.peek() == "ghost":
                ghosts.append(self.ghost())
            elif self.peek() in CLAUSES:
                clauses.append(self.clause())
            elif self.peek() == "for" and self.kind(1) == "string":  # machine code
                self.until("{")
                self.group()
            else:
                break
        for at, it in passed if clauses else ():
            self.refuse(at, f"beside a clause, each parameter must be a name or `_`, and `{it}` comes from a macro's argument")
        body = []
        if not self.eat(";"):
            if self.peek() != "{":
                raise Problem(f"line {self.line}: expected a body and found {self.peek()}")
            body = self.group()
        return Item("fn", name, line, generics=generics, where=where, parameters=parameters, result=result, clauses=clauses, ghosts=ghosts, body=body)

    def clause(self):
        start, line, keyword, name, star = self.at, self.line, self.next().text, None, False
        if self.eat("*"):
            star = True
        if self.peek() != "{":
            name = self.word()
        return Clause(keyword, name, self.antt(start), line, star)

    def parameter(self):
        """Its name as a clause binds it, and its type. `self`'s is None if it is left out."""
        start = self.at
        is_reference = self.eat("&")
        if is_reference and self.kind() == "life":
            self.next()
        is_mut = self.eat("mut")
        if self.peek() == "self" and self.peek(1) != "::":
            self.next()
            if self.eat(":"):
                return ("self", self.type())
            own = ("path", [("Self", [])], None)
            return ("self", ("ref", is_mut, own) if is_reference else own)
        self.at = start
        self.eat("mut")
        if self.kind() == "word" and self.peek(1) == ":":
            name = self.word()
        else:
            self.until(":")
            name = "_"
        self.expect(":")
        return (name, self.type())


# ---- Macros


def match(pattern, given):
    """What each `$name` of a rule stands for, or None."""
    bound = {}
    at = match_from(Parser(pattern), Parser(given), bound)
    return bound if at else None


def match_from(rule, given, bound):
    while rule.at < len(rule.tokens):
        if rule.peek() == "$" and rule.peek(1) == "(":
            rule.next()
            inner = rule.group()
            separator = None
            if rule.peek() not in ("*", "+", "?"):
                separator = rule.next().text
            rule.next()
            rows = []
            while given.at < len(given.tokens):
                start, row = given.at, {}
                if rows and separator and not given.eat(separator):
                    break
                if not match_from(Parser(inner), given, row) or given.at == start:
                    given.at = start
                    break
                rows.append(row)
            for name in re.findall(r"\$\s*(\w+)", text_of(inner)):
                bound[name] = [row.get(name, []) for row in rows]
        elif rule.peek() == "$":
            rule.next()
            name = rule.word()
            rule.expect(":")
            fragment, start = rule.word(), given.at
            try:
                if fragment == "ident":
                    given.word()
                elif fragment in ("ty", "path"):
                    given.type()
                elif fragment == "meta":
                    given.until("]")
                elif fragment == "vis":
                    given.visibility()
                elif fragment in ("tt", "literal", "lifetime", "block"):
                    given.eat("-")
                    given.group() if given.peek() in OPEN else given.next()
                else:
                    given.until(",", ";", "=>")
            except Problem:
                return False
            bound[name] = given.tokens[start : given.at]
        elif rule.peek() in OPEN and rule.kind() == "punct":
            if given.peek() != rule.peek():
                return False
            inner = Parser(given.group())
            if not match_from(Parser(rule.group()), inner, bound) or inner.at < len(inner.tokens):
                return False
        elif not given.eat(rule.next().text):
            return False
    return True


NO_CONTRACT = "this macro can't write a contract here; docs/MACROS.md says where one can"
NO_CONSTANT = "a `$name` in antt text has to be a number with no sign or suffix, `true`, `false`, or a path like `specs::Order::less`"
NO_REPEATING = "the macro's variables don't repeat as its body needs"


def find_antt(tokens, mark=True):
    """Marks each `{` that opens AnTT, as compiler/syntax/expand/src/antt_text.rt finds them: a rule needn't parse, so by its tokens alone."""
    after, depth, header, at, found = "other", 0, None, 0, 0
    while at < len(tokens):
        text, was = tokens[at].text, after
        if text == "{" and was in ("keyword", "ghost", "opening"):
            tokens[at].is_antt, found, after = mark, found + 1, "text"
            within = Parser(tokens)
            within.at = at
            within.group()
            at = within.at
            continue
        is_name = tokens[at].kind == "word" and text not in KEYWORDS
        is_in_header = header == depth
        if was == "fn" and (is_name or text == "$"):
            header = depth
        elif is_in_header and text in (";", "{", "}", ")", "]"):
            header = None
        if tokens[at].kind == "punct":
            depth += (text in OPEN) - (text in CLOSE)
        after = "other"
        if text == "$":
            after = "dollar"
        elif was == "dollar" and is_name:
            pass
        elif text == "prove" and was not in ("keyword", "ghost"):
            after = "prove"
        elif text == "!" and was == "prove" or text == ":" and was == "ghost name" or text == "=" and was in ("ghost name", "text"):
            after = "opening"
        elif text in ("->", ":", "::", "+", "&", "const", "dyn", "impl", "mut"):
            after = "prefix"
        elif was == "prefix" and is_name:
            pass
        elif text == "fn":
            after = "fn"
        elif text in ("ensures", "requires") or is_in_header and text in ("always", "canceled", "panics_only_if", "spec", "total_if"):
            after = "keyword"
        elif text == "for" and is_in_header:
            after = "for"
        elif was == "for" and tokens[at].kind == "string":
            after = "opening"
        elif text == "ghost" and was != "dollar":
            after = "ghost"
        elif text == "*" and was == "keyword":
            after = "keyword"
        elif is_name and was == "keyword":
            after = "opening"
        elif is_name and was == "ghost":
            after = "ghost name"
        at += 1
    return found


KEYWORDS = set("as async await break const continue crate dyn else enum ensures extern false fn for ghost if impl in let loop match mod move mut pub ref requires return self Self static struct super trait true type unsafe use where while".split())


def constant(tokens):
    """What a `$name` in AnTT is given, as AnTT and with its type if that needs saying, or None."""
    given = [it.text for it in tokens]
    if given in (["true"], ["false"]):
        return "", given[0]
    if len(given) == 1:
        if not re.fullmatch(r"0x_*[0-9a-fA-F][0-9a-fA-F_]*|[0-9][0-9_]*", given[0]):
            return None
        digits = given[0].replace("_", "")
        return " : ℕ", numeral(int(digits, 16 if digits.startswith("0x") else 10))
    if len(given) > 1 and given[0] == "specs" and len(given) % 2 and all(it == "::" for it in given[1::2]) and all(re.match(r"[A-Za-z]\w*$", it) for it in given[2::2]):
        return "", ".".join(given[::2])
    return None


def numeral(value):
    """AnTT's own numerals fit 32 bits."""
    return str(value) if value < 1 << 32 else f"({numeral(value >> 32)} * 65536 * 65536 + {value & 0xFFFFFFFF})"


def transcribe_antt(tokens, bound, refuse):
    """AnTT is copied as it is, and each `$name` in it is a variable that a `let` around it binds. A name that can't be one is replaced
    all the same, to check the rest."""
    lets, out, at = {}, [], 0
    while at < len(tokens):
        token = tokens[at]
        name = tokens[at + 1].text if token.text == "$" and at + 1 < len(tokens) and not tokens[at + 1].before else None
        if name not in bound:
            if token.text == "$" and name == "(":
                refuse(token.line, NO_REPEATING)
            out.append(token)
            at += 1
            continue
        given, value = bound[name], None
        if given and isinstance(given[0], list):
            refuse(token.line, f"`${name}`: {NO_REPEATING}")
            given = []
        elif value := constant(given):
            lets[name] = value
        else:
            refuse(token.line, f"`${name}` is `{text_of(given)}`: {NO_CONSTANT}")
        for index, it in enumerate(tokens[at : at + 2] if value else given):
            out.append(Tok(it.kind, it.text, token.line, token.column, it.before if value or index else token.before, "rule" if value else "argument"))
        at += 2
    if not lets:
        return out
    words = lex(" ".join(f"let ${name}{kind} = {value} in" for name, (kind, value) in lets.items()))
    for it in words:
        it.line, it.column = out[0].line, out[0].column
    first = out[0]
    out[0] = Tok(first.kind, first.text, first.line, first.column, first.before if "\n" in first.before else "\n", first.made)
    return [*words, *out]


def transcribe(body, bound, refuse):
    out, it = [], Parser(body)
    while it.at < len(it.tokens):
        if it.peek() == "$" and it.peek(1) == "(":
            it.next()
            inner = it.group()
            separator = None
            if it.peek() not in ("*", "+", "?"):
                separator = it.next()
            it.next()
            names = [name for name in re.findall(r"\$\s*(\w+)", text_of(inner)) if isinstance(bound.get(name), list) and (not bound[name] or isinstance(bound[name][0], list))]
            for row in range(max((len(bound[name]) for name in names), default=0)):
                if row and separator:
                    out.append(separator)
                out += transcribe(inner, {**bound, **{name: bound[name][row] for name in names if row < len(bound[name])}}, refuse)
        elif it.at < len(body) and body[it.at].is_antt:
            out.append(body[it.at])
            out += transcribe_antt(it.group(), bound, refuse)
            out.append(body[it.at - 1])
        elif it.peek() == "$" and it.peek(1) in bound:
            before = it.next().before
            given = bound[it.word()]
            for index, token in enumerate(given):
                copy = Tok(token.kind, token.text, it.tokens[it.at - 1].line, it.tokens[it.at - 1].column, token.before if index else before, "argument")
                out.append(copy)
        else:
            out.append(it.next())
    return out


# ---- Modules and paths


class Module:
    def __init__(self, crate, path, file, parent):
        self.crate, self.path, self.file, self.parent = crate, path, file, parent
        self.types, self.values, self.uses, self.globs = {}, {}, {}, []
        self.all, self.imports = [], []
        self.unread = {}  # the files of modules that nothing has asked for

    def __repr__(self):
        return "::".join([self.crate.name, *self.path])


class Crate:
    """A crate's folder. `find` gives the crate that a name stands for in it. A lazy one reads a file when a path leads there."""

    def __init__(self, name, folder, find, is_lazy=False):
        self.name, self.folder, self.find, self.is_lazy = name, pathlib.Path(folder), find, is_lazy
        self.problems, self.macros, self.modules = [], {}, []
        root = next((it for it in (self.folder / "src/lib.rt", self.folder / "src/main.rt") if it.exists()), None)
        if root is None:
            raise Problem(f"{folder} has no src/lib.rt")
        self.root = self.read(root, [], None)

    def read(self, file, path, parent):
        parser = Parser(lex(file.read_text()), self.macros)
        items = parser.items()
        self.problems += [(file, line, what) for line, what in parser.problems]
        module = Module(self, path, file, parent)
        self.fill(module, items, file.parent if file.name in ("lib.rt", "main.rt", "mod.rt") else file.with_suffix(""))
        return module

    def fill(self, module, items, folder):
        self.modules.append(module)
        for it in items:
            it.module = module
            module.all.append(it)
            if it.kind == "mod":
                if it.items is None:
                    file = next((f for f in (folder / f"{it.name}.rt", folder / it.name / "mod.rt") if f.exists()), None)
                    if file is None:
                        continue
                    module.unread[it.name] = file
                    if not self.is_lazy:
                        child(module, it.name)
                else:
                    inner = Module(self, [*module.path, it.name], module.file, module)
                    self.fill(inner, it.items, folder / it.name)
                    module.types[it.name] = inner
            elif it.kind in ("struct", "enum", "trait", "alias"):
                module.types[it.name] = it
            elif it.kind in ("const", "static", "fn"):
                module.values[it.name] = it
            elif it.kind == "use":
                if it.name == "*":
                    module.globs.append(it.target)
                else:
                    module.uses.setdefault(it.name, []).append(it.target)
            elif it.kind == "import":
                module.imports.append(it.clause)
            for member in getattr(it, "items", None) or []:
                if it.kind in ("impl", "trait"):
                    member.module = module

    def impls(self):
        return [it for module in self.modules for it in module.all if it.kind == "impl"]

    def of_kind(self, *kinds):
        return [it for module in self.modules for it in module.all if it.kind in kinds]


def child(module, name):
    """A module's item among types, for which its file may have to be read."""
    if name in module.unread:
        module.types[name] = module.crate.read(module.unread.pop(name), [*module.path, name], module)
    return module.types.get(name)


def lookup(module, name, of, seen):
    """What a name is in a module, seen from inside it: `of` is "types" or "values"."""
    if (id(module), name, of) in seen:
        return None
    seen = seen | {(id(module), name, of)}
    if of == "types":
        child(module, name)
    if name in getattr(module, of):
        return getattr(module, of)[name]
    for target in module.uses.get(name, []):
        if found := resolve(module, target, of, seen):
            return found
    for target in module.globs:
        inside = resolve(module, target, "types", seen)
        if isinstance(inside, Module):
            if found := lookup(inside, name, of, seen):
                return found
        elif isinstance(inside, Item) and inside.kind == "enum":
            for variant in inside.variants:
                if variant[0] == name:
                    return ("variant", inside, name)
    return None


def resolve(module, path, of="types", seen=frozenset()):
    """The item, the module or the variant that a path names, or None."""
    first, rest = path[0], path[1:]
    if first == "crate":
        at = module.crate.root
    elif first == "self":
        at = module
    elif first == "super":
        at = module.parent
    elif first == "::":  # another crate, also if a module here has its name
        name, rest = rest[0], rest[1:]
        at = module.crate.find(name) if rest or of == "types" else None
        at = at.root if at else None
    else:
        at = lookup(module, first, "types" if rest else of, seen)
        if at is None:
            at = module.crate.find(first) if rest or of == "types" else None
            at = at.root if at else None
        if at is None and not seen and (std := module.crate.find("std")):
            for prelude in (std, module.crate.find("core")):
                inside = prelude and lookup(prelude.root, "prelude", "types", frozenset())
                if isinstance(inside, Module) and (at := lookup(inside, first, "types" if rest else of, frozenset())):
                    break
    for index, name in enumerate(rest):
        is_last = index == len(rest) - 1
        if isinstance(at, Module):
            at = module.parent if name == "super" and at is module else at.parent if name == "super" else lookup(at, name, of if is_last else "types", seen)
        elif isinstance(at, Item) and at.kind == "enum" and is_last:
            return ("variant", at, name) if any(it[0] == name for it in at.variants) else None
        else:
            return None
    return at
