#!/usr/bin/env python3
"""Runs crates/token/specs on vectors/token/reference.txt, inside antt.

usage: ANTT_CACHE_DIR=.. tools/token/run-specs.py [TOKENS [WORD]]     so many of each kind, from all over the file, whose labels have the word

The specs are functions, so this tests the statements themselves and not the code: whether they take the tokens that the
reference takes, and no others, but for those that our rules in crates/token/NOTES.md refuse. A token that isn't three parts in canonical base64url
is no token at all by the lemmas, so those are only counted. Run tools/check-specs.py token first: this uses the project that it lays out.
"""
import base64, collections, concurrent.futures, json, os, pathlib, re, subprocess, sys
from cryptography.hazmat.primitives.asymmetric import ec

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import paths  # noqa: E402

root = pathlib.Path(__file__).resolve().parent.parent.parent
sample = int(sys.argv[1]) if len(sys.argv) > 1 else 10 ** 9
word = sys.argv[2] if len(sys.argv) > 2 else ""
cache = pathlib.Path(os.environ["ANTT_CACHE_DIR"])
antt = paths.RATTLE_REPO / "rattle/build/cargo/release/antt"
LONGEST, BATCH = 4000, 50

HEAD = """from Prim.Native.Nat use ℕ, ◌*◌, ◌+◌, ◌-◌
from Rattle.curve.specs.Curves use at
from Rattle.curve.specs.Keys use K256, P256, Public, verifies_either_way
from Rattle.hash.specs.Hmac use hmac
from Rattle.hash.specs.Sha256 use sha256
from Rattle.json.specs.Data use Json
from Rattle.syntax.specs.Characters use is_same
from Rattle.token.specs use es256, has_other_type, has_service_claims, hs256, named, read_claims, read_header, signed, token
from native.Bool use ltb
from std.Bool use Bool as Truth, cond, false, not, true, ◌&&◌
from std.List use List, [], ◌∷◌
from std.Option use Option, none, some
from text.TextBytes use bytes

abbrev pub digit : ℕ → ℕ
digit c = cond (ltb c 58) (c - 48) (c - 87)

abbrev pub unhex : List ℕ → List ℕ
unhex (a ∷ b ∷ rest) = (digit a * 16 + digit b) ∷ unhex rest
unhex _ = []

abbrev pub is_the : (algorithm : List ℕ) → Option (List ℕ) → Truth
is_the algorithm (some it) = is_same it algorithm
is_the _ none = false

abbrev pub passes : (Json → Truth) → Option Json → Truth
passes test (some it) = test it
passes _ none = false

-- `Takes` and `Passes` as tests
abbrev pub session : (text key header claims signature : List ℕ) → Truth
session text key header claims signature =
    is_same text (token header claims signature)
    && is_same signature (hmac key (signed header claims))
    && is_the (hs256 key).algorithm (named header)
    && passes (λ _. true) (read_claims claims)

abbrev pub service : (text : List ℕ) (key : Public) (header claims signature : List ℕ) → Truth
service text key header claims signature =
    is_same text (token header claims signature)
    && is_the (es256 key).algorithm (named header)
    && passes (λ it. not (has_other_type it)) (read_header header)
    && passes has_service_claims (read_claims claims)
    && verifies_either_way key (sha256 (signed header claims)) signature
"""

def term(data):
    return f'(unhex (bytes "{data.hex()}"))' if data else "[]"

def part(text):
    """What a part spells, or None if this is no canonical base64url."""
    try:
        data = base64.b64decode(text + b"=" * (-len(text) % 4), b"-_", validate=True)
    except ValueError:
        return None
    return data if base64.urlsafe_b64encode(data).rstrip(b"=") == text else None

BASE58 = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"

def point(did_key):
    number = 0
    for c in did_key.removeprefix("did:key:z"):
        number = number * 58 + BASE58.index(c)
    data = number.to_bytes(35, "big")
    name, curve = {b"\xe7\x01": ("K256", ec.SECP256K1()), b"\x80\x24": ("P256", ec.SECP256R1())}[data[:2]]
    found = ec.EllipticCurvePublicKey.from_encoded_point(curve, data[2:]).public_numbers()
    return f"(record {{ curve = {name}; point = at {found.x} {found.y} }})"

def spread(rows):
    return rows if len(rows) <= sample else [rows[int(i * len(rows) / sample)] for i in range(sample)]

rows, counts, questions = collections.defaultdict(list), collections.Counter(), []
for line in (root / "vectors/token/reference.txt").read_text().splitlines():
    kind, *fields = line.split()
    if kind in ("verify-hs", "verify-service") and word in fields[-1]:
        key, text = (bytes.fromhex(it.replace("-", "")) for it in fields[:2])
        rows[kind, fields[2] == "ok" and fields[3] == "-"].append((key, text, *fields[2:4], fields[-1]))
for (kind, is_taken), found in rows.items():
    for key, text, verdict, stricter, label in spread(found):
        parts = [part(it) for it in text.split(b".")]
        if len(parts) != 3 or None in parts:
            if is_taken:
                sys.exit(f"taken, and yet no token: {label}")
            counts["no token"] += 1
        elif len(text) > LONGEST:
            counts["too long to compute"] += 1
        elif verdict == "BadJwtIss":
            counts["issuers that are no DIDs, which is for the caller to say"] += 1
        else:
            name, holder = ("session", term(key)) if kind == "verify-hs" else ("service", point(key.decode()))
            questions.append((is_taken, f"{name} {term(text)} {holder} {' '.join(map(term, parts))}", f"{kind} {verdict} {stricter} {label}"))
            counts["taken" if is_taken else "refused"] += 1

folder = cache.parent / "specs-projects/run-token"
(folder / "src").mkdir(parents=True, exist_ok=True)
project = json.loads((folder.parent / "token/antt-project.json").read_text())
project["name"] = "Run"
project["mounts"]["Rattle.token.specs"] = str(folder.parent / "token")
(folder / "antt-project.json").write_text(json.dumps(project))
batches = [questions[start:start + BATCH] for start in range(0, len(questions), BATCH)]
for old in (folder / "src").glob("*.antt"):
    old.unlink()
for i, batch in enumerate(batches):
    (folder / f"src/Batch{i}.antt").write_text(HEAD + "\nanswers : List Truth\nanswers =\n    [ " + ",\n      ".join(it for _, it, _ in batch) + " ]\n")
(folder / "src/Lib.antt").write_text("".join(f"pub mod Batch{i}\n" for i in range(len(batches))))

def answers(i):
    # antt counts its steps, and a signature takes millions of them.
    command = [*paths.GENTLY, str(antt), "nf", "--whole", "-j", "1", "--step-limit", "10000000000", f"src/Batch{i}.antt", "answers"]
    ran = subprocess.run(command, cwd=folder, capture_output=True, text=True)
    found = [word == "true" for word in re.findall(r"\b(true|false)\b", ran.stdout)]
    if ran.returncode or len(found) != len(batches[i]):
        sys.exit(f"batch {i}: exit {ran.returncode}, {len(found)} answers for {len(batches[i])} questions\n{(ran.stdout + ran.stderr)[:2000]}")
    return found

wrong = []
with concurrent.futures.ThreadPoolExecutor(4) as pool:
    for batch, found in zip(batches, pool.map(answers, range(len(batches)))):
        wrong += [label for (is_taken, _, label), says in zip(batch, found) if says != is_taken]
print(dict(counts), f"{len(wrong)} wrong")
for label in wrong[:20]:
    print("wrong:", label[:300])
sys.exit(len(wrong) > 0)
