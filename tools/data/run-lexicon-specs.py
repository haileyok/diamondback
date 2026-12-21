#!/usr/bin/env python3
"""Runs crates/lexicon/specs on the vectors in vectors/data, inside antt.

usage: ANTT_CACHE_DIR=.. tools/data/run-lexicon-specs.py [CASES_PER_FILE [PATTERN]]

The specs are functions, so this tests the statements themselves, not the code: which records, queries and bodies the reference
takes, what it reads from them, and the words with which it refuses the others. With PATTERN, only lines that it is found in count. What `load` makes of the documents has no spec, so
this makes the schemas itself. GRAPHEME_BREAK_TEST may name Unicode's file of that name. Run tools/check-specs.py lexicon first: this
uses the project that it lays out.
"""
import concurrent.futures, json, os, pathlib, re, subprocess, sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import paths  # noqa: E402

root = pathlib.Path(__file__).resolve().parent.parent.parent
sample = int(sys.argv[1]) if len(sys.argv) > 1 else 300
pattern = sys.argv[2] if len(sys.argv) > 2 else ""
cache = pathlib.Path(os.environ["ANTT_CACHE_DIR"])
antt = paths.RATTLE_REPO / "rattle/build/cargo/release/antt"
LONGEST, BATCH = 2500, 40

HEAD = """from Prim.Native.Nat use ℕ, ◌*◌, ◌+◌, ◌-◌
use Rattle.json.specs as json
from Rattle.json.specs.Data use Json, Null, Object, members
from Rattle.lexicon.specs.Check use Pairs
from Rattle.lexicon.specs.Graphemes use count
from Rattle.lexicon.specs.Lexicons use Invalid, Unknown, Valid, Verdict, input_answer, params_answer, verdict
from Rattle.lexicon.specs.Schema use
    AnyKey, Array, AtIdentifier, AtUri, Blob, Boolean, Bytes, Cid, Datetime, Default, Did, Handle, Integer, Language, Link, Literal, Never,
    Nsid, Object, OneOf, Record, RecordKey, Schemas, SpaceRef, Text, Tid, Token, Union, Unknown, Uri
from Rattle.syntax.specs.Characters use is_same
from RattleGenerated.Prelude use Err, Ok, Result
from RattleIntegers.Integer use negsuc, pos
from native.Bool use eqb, ltb
from std.Bool use Bool as Truth, cond, false, true
from std.List use List, [], ◌++◌, ◌∷◌
from std.Option use Option, none, some
from text.TextBytes use bytes

abbrev pub digit : ℕ → ℕ
digit c = cond (ltb c 58) (c - 48) (c - 87)

abbrev pub unhex : List ℕ → List ℕ
unhex (a ∷ b ∷ rest) = (digit a * 16 + digit b) ∷ unhex rest
unhex _ = []

abbrev pub or_null : Option Json → Json
or_null (some it) = it
or_null none = Null

abbrev pub parse : List ℕ → Json
parse source = or_null (json.parsed 1000 1048576 (unhex source))

abbrev pub words : Verdict → List ℕ
words Valid = bytes "valid"
words Unknown = bytes "unknown"
words (Invalid message) = message

abbrev pub records : Schemas → (collection rkey place source expected : List ℕ) → Truth
records schemas collection rkey place source expected =
    is_same (words (verdict schemas collection (unhex rkey) (parse source) place)) (unhex expected)

abbrev pub gives : (is_read : Truth) (expected : List ℕ) → Result Json (List ℕ) → Truth
gives true expected (Ok it) = is_same (json.written it) (unhex expected)
gives false expected (Err message) = is_same message (unhex expected)
gives _ _ _ = false

abbrev pub as_object : Result Pairs (List ℕ) → Result Json (List ℕ)
as_object (Ok them) = Ok (Object (members them))
as_object (Err message) = Err message

abbrev pub queries : Schemas → (method : List ℕ) → List (List ℕ × List ℕ) → (is_read : Truth) (expected : List ℕ) → Truth
queries schemas method query is_read expected = gives is_read expected (as_object (params_answer schemas method query))

abbrev pub bodies : Schemas → (method source : List ℕ) (is_read : Truth) (expected : List ℕ) → Truth
bodies schemas method source is_read expected = gives is_read expected (input_answer schemas method (parse source))

abbrev pub graphemes : (text : List ℕ) (expected : ℕ) → Truth
graphemes text expected = eqb (count (unhex text)) expected
"""

def in_hex(text):
    text = text.encode("utf-8", "surrogatepass").hex()
    return f'(bytes "{text}")' if text else "[]"

def named(text):
    """A name, which is ASCII"""
    assert text.isascii() and '"' not in text and "\\" not in text, text
    return f'(bytes "{text}")' if text else "[]"

def listed(items):
    return "[ " + ", ".join(items) + " ]" if items else "[]"

def option(value, write):
    return "none" if value is None else f"(some {write(value)})"

def natural(n):
    return str(n)

def integer(n):
    return f"(pos {n})" if n >= 0 else f"(negsuc {-n - 1})"

def boolean(it):
    return "true" if it else "false"

def value(it):
    return f"(parse {in_hex(json.dumps(it, ensure_ascii=False))})"

documents = {document["id"]: document["defs"] for file in sorted((root / "crates/lexicon/src/documents").glob("*.json")) for document in json.loads(file.read_text())}
FORMATS = {"at-identifier": "AtIdentifier", "at-uri": "AtUri", "cid": "Cid", "datetime": "Datetime", "did": "Did", "handle": "Handle",
           "language": "Language", "nsid": "Nsid", "record-key": "RecordKey", "space-ref": "SpaceRef", "tid": "Tid", "uri": "Uri"}
KEYS = {"any": "AnyKey", "tid": "Tid", "nsid": "Nsid"}

class Schemas:
    """What one collection or method needs, as the reference's lex-builder makes it of the documents."""
    def __init__(self, name):
        self.all, self.places, self.names, self.methods = [], {}, [], []
        document, _, inner = name.partition("#")
        if document in documents and (inner or "main") in documents[document]:
            definition = documents[document][inner or "main"]
            if definition["type"] in ("query", "procedure", "subscription"):
                parameters = self.properties(document, definition.get("parameters", {}))
                schema = definition.get("input", {}).get("schema")
                place = None if schema is None else self.contained(document, schema)
                self.methods.append(f"({named(name)}, record {{ parameters = {parameters}; input = {option(place, natural)} }})")
            else:
                self.names.append(f"({named(name)}, {self.place(document, inner or 'main')})")

    def term(self):
        return f"record {{ all = {listed(self.all)}; names = {listed(self.names)}; methods = {listed(self.methods)} }}"

    def add(self, make):
        self.all.append("Never")
        place = len(self.all) - 1
        self.all[place] = make()
        return place

    def place(self, document, name):
        """Of a definition"""
        full = document if name == "main" else f"{document}#{name}"
        if full not in self.places:
            self.places[full] = len(self.all)
            self.add(lambda: self.definition(document, full, documents[document][name]))
        return self.places[full]

    def definition(self, document, full, it):
        if it["type"] == "object":
            return f"Object (some {named(full)}) {self.properties(document, it)}"
        if it["type"] == "token":
            return f"Token {named(full)}"
        if it["type"] == "record":
            key = it.get("key", "any")
            key = KEYS.get(key) or f"(Literal {named(key.removeprefix('literal:'))})"
            return f"Record {key} {named(full)} {self.contained(document, it['record'])}"
        return self.schema(document, it)

    def referred(self, document, reference):
        other, _, name = reference.partition("#")
        other, name = other or document, name or "main"
        return (other if name == "main" else f"{other}#{name}"), self.place(other, name)

    def contained(self, document, it):
        if it["type"] == "ref":
            return self.referred(document, it["ref"])[1]
        return self.add(lambda: self.schema(document, it))

    def schema(self, document, it):
        if "default" in it:
            inner = self.add(lambda: self.without_default(document, it))
            return f"Default {value(it['default'])} {inner}"
        return self.without_default(document, it)

    def without_default(self, document, it):
        kind = it["type"]
        def sizes(least, most, write=natural):
            return f"{option(it.get(least), write)} {option(it.get(most), write)}"
        if kind in ("string", "integer", "boolean"):
            choices = [it["const"]] if "const" in it else it.get("enum")
            if "const" in it and "enum" in it and it["const"] not in it["enum"]:
                return "Never"
            if choices is not None:
                return f"OneOf {listed([value(choice) for choice in choices])}" if choices else "Never"
        if kind == "string":
            return f"Text (record {{ min_length = {option(it.get('minLength'), natural)}; max_length = {option(it.get('maxLength'), natural)}; " \
                f"min_graphemes = {option(it.get('minGraphemes'), natural)}; max_graphemes = {option(it.get('maxGraphemes'), natural)}; " \
                f"format = {option(it.get('format'), FORMATS.__getitem__)} }})"
        if kind == "integer":
            return "Integer " + sizes("minimum", "maximum", integer)
        if kind == "bytes":
            return "Bytes " + sizes("minLength", "maxLength")
        if kind == "blob":
            return f"Blob {option(it.get('accept'), lambda them: listed([named(one) for one in them]))} {option(it.get('maxSize'), integer)}"
        if kind == "array":
            return f"Array {self.contained(document, it['items'])} " + sizes("minLength", "maxLength")
        if kind == "object":
            return f"Object none {self.properties(document, it)}"
        if kind == "union":
            choices = [self.referred(document, reference) for reference in it["refs"]]
            if not choices and it.get("closed"):
                return "Never"
            return f"Union {listed([f'({named(name)}, {place})' for name, place in choices])} {boolean(it.get('closed'))}"
        return {"boolean": "Boolean", "cid-link": "Link", "unknown": "Unknown"}[kind]

    def properties(self, document, it):
        required, nullable = it.get("required", []), it.get("nullable", [])
        # In JavaScript's order, but for names that are numbers, of which there are none.
        return listed([f"record {{ name = {named(name)}; schema = {self.contained(document, schema)}; "
                       f"is_required = {boolean(name in required)}; is_nullable = {boolean(name in nullable)} }}"
                       for name, schema in it.get("properties", {}).items()])

def lines(name):
    return [line.split("\t") for line in (root / "vectors/data" / name).read_text().split("\n") if line and re.search(pattern, line)]

def spread(rows, count):
    step = max(1, len(rows) / count)
    return [rows[int(i * step)] for i in range(min(count, len(rows)))]

tests, schemas, skipped = {"records": [], "queries": [], "bodies": [], "graphemes": []}, {}, 0

def schemas_of(name):
    if name not in schemas:
        schemas[name] = f"schemas_{len(schemas)}", Schemas(name).term()
    return schemas[name][0]

def add(kind, row, make):
    global skipped
    if max(map(len, row)) > LONGEST:
        skipped += 1
    else:
        tests[kind].append(make())

for row in spread(lines("lexicon-records.tsv"), sample):
    collection, rkey, place, source, verdict = row
    add("records", row, lambda: f"records {schemas_of(collection)} {named(collection)} {in_hex(json.loads(rkey))} {named(place)} {in_hex(source)} {in_hex(json.loads(verdict))}")
for row in spread(lines("lexicon-params.tsv"), sample):
    method, query, verdict, result = row
    pairs = listed([f"(unhex {in_hex(name)}, unhex {in_hex(text)})" for name, text in json.loads(query)])
    expected = result if verdict == "ok" else json.loads(result)
    add("queries", row, lambda: f"queries {schemas_of(method)} {named(method)} {pairs} {boolean(verdict == 'ok')} {in_hex(expected)}")
for row in spread(lines("lexicon-inputs.tsv"), sample):
    method, source, verdict, result = row
    expected = result if verdict == "ok" else json.loads(result)
    add("bodies", row, lambda: f"bodies {schemas_of(method)} {named(method)} {in_hex(source)} {boolean(verdict == 'ok')} {in_hex(expected)}")
for row in spread(lines("graphemes.tsv"), sample):
    add("graphemes", row, lambda: f"graphemes {in_hex(json.loads(row[0]))} {row[1]}")
if "GRAPHEME_BREAK_TEST" in os.environ:
    for line in pathlib.Path(os.environ["GRAPHEME_BREAK_TEST"]).read_text().splitlines():
        if line := line.partition("#")[0].strip():
            text = "".join(chr(int(it, 16)) for it in re.findall("[0-9A-F]+", line))
            tests["graphemes"].append(f"graphemes {in_hex(text)} {line.count('÷') - 1}")

folder = cache.parent / "specs-projects/run-lexicon"
(folder / "src").mkdir(parents=True, exist_ok=True)
project = json.loads((folder.parent / "lexicon/antt-project.json").read_text())
project["name"] = "Run"
project["mounts"]["Rattle.lexicon.specs"] = str(folder.parent / "lexicon")
(folder / "antt-project.json").write_text(json.dumps(project))
batches, source = {}, HEAD
for name, term in schemas.values():
    source += f"\nabbrev pub {name} : Schemas\n{name} = {term}\n"
for name, terms in tests.items():
    for start in range(0, len(terms), BATCH):
        batches[f"{name}_{start}"] = (name, terms[start:start + BATCH])
for batch, (name, terms) in batches.items():
    source += f"\nabbrev pub {batch} : List Truth\n{batch} = [ " + ",\n      ".join(terms) + " ]\n"
(folder / "src/Lib.antt").write_text(source)

def run(command, *more):
    return subprocess.run([*paths.GENTLY, str(antt), command, *more], cwd=folder, capture_output=True, text=True)

checked = run("check", "src")
if checked.returncode:
    sys.exit(f"antt check: exit {checked.returncode}\n" + "\n".join(line[:300] for line in checked.stdout.splitlines()[:20]))

def answers(batch):
    ran = run("nf", "--whole", "src/Lib.antt", batch)
    return ran.returncode, [word == "true" for word in re.findall(r"\b(true|false)\b", ran.stdout)], ran.stdout + ran.stderr

wrong, counts = [], dict.fromkeys(tests, 0)
with concurrent.futures.ThreadPoolExecutor(4) as pool:
    for (batch, (name, terms)), (status, found, output) in zip(batches.items(), pool.map(answers, batches)):
        if status or len(found) != len(terms):
            sys.exit(f"{batch}: exit {status}, {len(found)} answers for {len(terms)} questions\n{output[:2000]}")
        counts[name] += len(found)
        wrong += [it for it, is_right in zip(terms, found) if not is_right]
print(", ".join(f"{name}: {count}" for name, count in counts.items()), f"; {len(wrong)} wrong; left out as too long: {skipped}")
for it in wrong[:12]:
    print("wrong:", re.sub(r'bytes "([0-9a-f]{2,})"', lambda it: '"' + bytes.fromhex(it[1]).decode("utf-8", "replace") + '"', it[:3000])[:900])
sys.exit(len(wrong) > 0)
