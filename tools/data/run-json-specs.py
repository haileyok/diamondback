#!/usr/bin/env python3
"""Runs crates/json/specs on the vectors in vectors/data, inside antt.

usage: ANTT_CACHE_DIR=.. tools/data/run-json-specs.py [DOCUMENTS_PER_FILE]

The specs are functions, so this tests the statements themselves, not the code: what JSON.parse takes and JSON.stringify gives
back, what body-parser takes, what the reference's strict pass refuses and with which words, also at its limit of depth, the CBOR
that it stores, and the JSON that it sends for CBOR. Run tools/check-specs.py json first: this uses the project that it lays out.
"""
import concurrent.futures, json, os, pathlib, re, subprocess, sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import paths  # noqa: E402

root = pathlib.Path(__file__).resolve().parent.parent.parent
sample = int(sys.argv[1]) if len(sys.argv) > 1 else 300
cache = pathlib.Path(os.environ["ANTT_CACHE_DIR"])
antt = paths.RATTLE_REPO / "rattle/build/cargo/release/antt"
# A document of 4 KB takes long to read, and so does a power of ten with a million digits.
LONGEST, BATCH = 3000, 60

HEAD = """from Prim.Native.Nat use ℕ, ◌*◌, ◌+◌, ◌-◌
from Rattle.cbor.specs.Data use Bool, Bytes, Cid, DagCbor, Int, Link, Null, Raw, Text, Value, encode
use Rattle.json.specs as json
from Rattle.json.specs.Data use Json
from Rattle.json.specs.Strict use Refusal, Says, TooDeep
from Rattle.json.specs.Written use
    Array, Double, Map, Scalar, Stored, named_then, no_more, no_named, stored_then
from Rattle.syntax.specs.Characters use is_same
from RattleIntegers.Integer use negsuc, pos
from native.Bool use ltb
from std.Bool use Bool as Truth, cond, false, true, ◌&&◌
from std.List use List, [], ◌∷◌
from std.Option use Option, none, some
from text.TextBytes use bytes

abbrev pub digit : ℕ → ℕ
digit c = cond (ltb c 58) (c - 48) (c - 87)

abbrev pub unhex : List ℕ → List ℕ
unhex (a ∷ b ∷ rest) = (digit a * 16 + digit b) ∷ unhex rest
unhex _ = []

abbrev pub gives : Option (List ℕ) → Option (List ℕ) → Truth
gives (some one) (some other) = is_same one other
gives none none = true
gives _ _ = false

-- What `parse` makes should be sound, since `write` promises something only for that.
abbrev pub written : Option Json → Option (List ℕ)
written (some it) = some (cond (json.is_sound it) (json.written it) (bytes "unsound"))
written none = none

abbrev pub parse : List ℕ → Option Json
parse = json.parsed 1000 1048576

abbrev pub reads : (source : List ℕ) → Option (List ℕ) → Truth
reads source answer = gives (written (parse (unhex source))) answer

abbrev pub reads_body : (source : List ℕ) → Option (List ℕ) → Truth
reads_body source answer = gives (written (json.parsed_body 1000 1048576 (unhex source))) answer

abbrev pub words : Refusal → List ℕ
words TooDeep = bytes "Input is too deeply nested"
words (Says it) = it

abbrev pub stores : Option Value → (expected : List ℕ) → Truth
stores (some it) expected = is_same (encode it) expected
stores none _ = false

abbrev pub strictly : (is_taken : Truth) (expected : List ℕ) → Json → Option Refusal → Truth
strictly false expected _ (some it) = is_same (words it) expected
strictly true expected it none = stores (json.converted it) expected
strictly _ _ _ _ = false

abbrev pub takes : (depth : ℕ) (is_taken : Truth) (expected : List ℕ) → Option Json → Truth
takes depth is_taken expected (some it) = strictly is_taken expected it (json.refusal depth it)
takes _ _ _ none = false

abbrev pub words_of : Option Refusal → Option (List ℕ)
words_of (some it) = some (words it)
words_of none = none

-- A body with a record in it, at the limits for one. These are JSON, so it is only the depth that they are refused for.
abbrev pub at_limits : (depth : ℕ) → Option Json → Option (List ℕ)
at_limits depth (some it) = words_of (json.refusal depth it)
at_limits _ none = some (words TooDeep)

abbrev pub limits : (depth : ℕ) (source : List ℕ) (refused : Option (List ℕ)) → Truth
limits depth source refused = gives refused (at_limits depth (json.parsed_body 260 524288 source))

abbrev pub sends : (cbor text : List ℕ) → Stored → Truth
sends cbor text it = is_same (json.stored_bytes it) (unhex cbor) && is_same (json.stored_written it) (unhex text)
"""

def text(hexadecimal):
    return f'(bytes "{hexadecimal}")' if hexadecimal else "[]"

def answer(verdict, hexadecimal):
    return f"(some (unhex {text(with_our_keys(bytes.fromhex(hexadecimal)).hex())}))" if verdict == "ok" else "none"

def is_light(source):
    return len(source) <= LONGEST and not re.search(rb"[eE][+-]?[0-9]{6}", source)

def merges(source):
    """Whether an object has keys that are the same only once U+FFFD replaces each half of a pair. We merge those, so what
    the vectors have for them isn't what we do."""
    found = []
    def look(pairs):
        keys = {key for key, _ in pairs}
        found.append(len({re.sub("[\ud800-\udfff]", "\ufffd", key) for key in keys}) < len(keys))
    try:
        json.loads(source.decode("utf-8", "replace"), object_pairs_hook=look)
    except (ValueError, RecursionError):
        return False
    return any(found)

def with_our_keys(text):
    """JSON.stringify's text with U+FFFD for each half of a pair in a key, since that is how we read one."""
    def replaced(found):
        return re.sub(rb"(\\[^u]|\\u(?!d)....)|\\ud...", lambda it: it[1] or "\ufffd".encode(), found[0])
    return re.sub(rb'"(?:[^"\\]|\\.)*":', replaced, text)

def term(data, at):
    """The item at a place as a term, and the place after it."""
    first = data[at]
    kind, low = first >> 5, first & 31
    at += 1
    if kind == 7:
        if first == 0xfb:
            return f"Double {int.from_bytes(data[at:at + 8], 'big')}", at + 8
        return "Scalar " + {0xf4: "(Bool false)", 0xf5: "(Bool true)", 0xf6: "Null"}[first], at
    if low >= 24:
        size = 1 << low - 24
        low, at = int.from_bytes(data[at:at + size], "big"), at + size
    if kind == 0:
        return f"Scalar (Int (pos {low}))", at
    if kind == 1:
        return f"Scalar (Int (negsuc {low}))", at
    if kind in (2, 3):
        content = data[at:at + low]
        return f"Scalar ({'Text' if kind == 3 else 'Bytes'} (unhex {text(content.hex())}))", at + low
    if kind == 6:
        cid = data[at + 3:at + 39]
        codec = {0x71: "DagCbor", 0x55: "Raw"}[cid[1]]
        return f"Scalar (Link (record {{ codec = {codec}; digest = unhex {text(cid[4:].hex())} }}))", at + 39
    parts = []
    for _ in range(low):
        if kind == 5:
            key, at = term(data, at)
            key = key.removeprefix("Scalar (Text ").removesuffix(")")
        value, at = term(data, at)
        parts.append(f"named_then {key} ({value})" if kind == 5 else f"stored_then ({value})")
    ending = "no_named" if kind == 5 else "no_more"
    return f"{'Map' if kind == 5 else 'Array'} ({' ('.join([*parts, ending])}{')' * (len(parts) + 1)}", at

def lines(name):
    return [line.split("\t") for line in (root / "vectors/data" / name).read_text().splitlines()]

def spread(rows, count):
    """As many of the rows, from all over the file. Those by hand come first there, so half are from the start."""
    if len(rows) <= count:
        return rows
    front = count // 2
    step = (len(rows) - front) / (count - front)
    return rows[:front] + [rows[front + int(i * step)] for i in range(count - front)]

tests = {"parse": [], "body": [], "strict": [], "limits": [], "cbor": [], "gaps": []}
skipped = {"heavy": 0, "merged keys": 0, "refused by the reference": 0}

def is_usual(source):
    source = bytes.fromhex(source)
    skipped["heavy"] += not is_light(source)
    skipped["merged keys"] += is_light(source) and merges(source)
    return is_light(source) and not merges(source)

for name, source, verdict, result, body_verdict, body in spread(lines("json-parse.tsv"), sample):
    if is_usual(source):
        tests["parse"].append(f"reads {text(source)} {answer(verdict, result)}")
        tests["body"].append(f"reads_body {text(source)} {answer(body_verdict, body)}")
for source, *results in spread(lines("json-strict.tsv"), sample):
    if source.startswith("zeros"):
        skipped["heavy"] += 1
    elif is_usual(source):
        for depth, verdict, result in zip((0, 3, 256), results[::2], results[1::2]):
            is_taken = "true" if verdict == "ok" else "false"
            tests["strict"].append(f"takes {depth} {is_taken} (unhex {text(result)}) (parse (unhex {text(source)}))")
for _, records, source, verdict, result in lines("json-bodies.tsv"):
    if source and len(source) <= 2 * LONGEST:
        refused = "none" if verdict == "ok" else f"(some (unhex {text(result)}))"
        tests["limits"].append(f"limits {256 + int(records)} (unhex {text(source)}) {refused}")
    else:
        skipped["heavy"] += 1
for name in ("json-cbor.tsv", "cbor-atmos.tsv"):
    for cbor, verdict, result in spread(lines(name), sample):
        if verdict != "ok":
            skipped["refused by the reference"] += 1
        elif len(cbor) > 2 * LONGEST:
            skipped["heavy"] += 1
        else:
            tests["cbor"].append(f"sends {text(cbor)} {text(result)} ({term(bytes.fromhex(cbor), 0)[0]})")
for _, source, cbor, _, _, _, right in lines("json-gaps.tsv"):
    # `right` is the JSON that the CBOR stands for.
    if is_usual(source):
        tests["gaps"].append(f"takes 257 true (unhex {text(cbor)}) (parse (unhex {text(source)}))")
        tests["gaps"].append(f"sends {text(cbor)} {text(right)} ({term(bytes.fromhex(cbor), 0)[0]})")

folder = cache.parent / "specs-projects/run-json"
(folder / "src").mkdir(parents=True, exist_ok=True)
project = json.loads((folder.parent / "json/antt-project.json").read_text())
project["name"] = "Run"
project["mounts"]["Rattle.json.specs"] = str(folder.parent / "json")
(folder / "antt-project.json").write_text(json.dumps(project))
batches, source = {}, HEAD
for name, terms in tests.items():
    for start in range(0, len(terms), BATCH):
        batches[f"{name}_{start}"] = (name, terms[start:start + BATCH])
for batch, (name, terms) in batches.items():
    items = "".join(f"\n    ∷ {term}" for term in terms).replace("∷", "[", 1).replace("\n    ∷", ",\n     ")
    source += f"\nabbrev pub {batch} : List Truth\n{batch} ={items} ]\n"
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
print(", ".join(f"{name}: {count}" for name, count in counts.items()), f"; {len(wrong)} wrong; left out:", skipped)
for it in wrong[:12]:
    print("wrong:", it[:600])
sys.exit(len(wrong) > 0)
