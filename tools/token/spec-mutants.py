#!/usr/bin/env python3
"""Breaks crates/token/specs in one place at a time. antt has to refuse each one, by a vector or by a lemma.

usage: ANTT_CACHE_DIR=.. tools/token/spec-mutants.py [WORD]       WORD: only those whose name has it
"""
import os, pathlib, re, shutil, subprocess, sys

root = pathlib.Path(__file__).resolve().parent.parent.parent
cache = pathlib.Path(os.environ["ANTT_CACHE_DIR"])
work = cache.parent / "spec-mutants"
word = sys.argv[1] if len(sys.argv) > 1 else ""

MUTANTS = [
    ("as it is", None, "", ""),
    ("dot: a comma", "Keys", 'dot = bytes "."', 'dot = bytes ","'),
    ("dot: none", "Keys", 'dot = bytes "."', 'dot = bytes ""'),
    ("signed: the claims alone", "Keys", "signed header claims = base64url header ++ dot ++ base64url claims", "signed header claims = base64url claims"),
    ("signed: the claims first", "Keys", "signed header claims = base64url header ++ dot ++ base64url claims", "signed header claims = base64url claims ++ dot ++ base64url header"),
    ("token: the signature as it is", "Keys", "signed header claims ++ dot ++ base64url signature", "signed header claims ++ dot ++ signature"),
    ("hs256: named HS384", "Keys", 'algorithm = bytes "HS256"', 'algorithm = bytes "HS384"'),
    ("hs256: any signature", "Keys", "signature ≡ hmac secret message }", "signature ≡ signature }"),
    ("hs256: key and message swapped", "Keys", "token header claims (hmac secret (signed header claims))", "token header claims (hmac (signed header claims) secret)"),
    ("accepts: any algorithm", "Keys", "(named header ≡ some key.algorithm)", "(named header ≡ named header)"),
    ("signed: parts that aren't bytes", "Keys", "pub are_bytes : AreBytes header × AreBytes claims × AreBytes signature", "pub are_bytes : Unit {0} × Unit {0} × Unit {0}"),
    ("header: crit doesn't matter", "Service", "[ some _ ↦ none | none ↦ some header ]", "[ some _ ↦ some header | none ↦ some header ]"),
    ("header: a list will do", "Service", "if_object _ = none", "if_object it = it"),
    ("header: the algorithm is in typ", "Service", 'if_text (member (bytes "alg") header)', 'if_text (member (bytes "typ") header)'),
    ("typ: capitals matter", "Service", "cond (is_upper c) (c + 32) c", "c"),
    ("typ: application/ has to be there", "Service", "(drop 12 (lowered name)) (lowered name)", "(drop 12 (lowered name)) (map (λ c. c) (drop 12 (lowered name)))"),
    ("typ: anything in front", "Service", 'cond (starts_with (bytes "application/") (lowered name))', 'cond (starts_with (bytes "application") (lowered name))'),
    ("claims: no iss", "Service", 'is_whole_text (member (bytes "iss") claims)\n    && ', ""),
    ("claims: no aud", "Service", '    && is_text (member (bytes "aud") claims)\n', ""),
    ("claims: no exp", "Service", '    && is_number (member (bytes "exp") claims)\n', ""),
    ("claims: any lxm", "Service", '    && is_text_or_nothing (member (bytes "lxm") claims)\n', ""),
    ("claims: any nonce", "Service", '    && is_text_or_nothing (member (bytes "nonce") claims)\n', "\n"),
    ("claims: null is no nothing", "Service", "is_text_or_nothing (some Null) = true", "is_text_or_nothing (some Null) = false"),
    ("claims: 0 is no nothing", "Service", "some (pos zero) ↦ true", "some (pos zero) ↦ false"),
    ("es256: named HS256", "Service", "algorithm = jwt_algorithm key.curve;", 'algorithm = bytes "HS256";'),
    ("es256: the message without its hash", "Service", "verifies_either_way key (sha256 message) signature", "verifies_either_way key message signature"),
    ("parsed: the digest of something else", "Service", "it.digest ≡ sha256 (signed header_part claims_part)", "it.digest ≡ sha256 claims_part"),
    ("passes: any algorithm", "Service", 'pub names_it : if_text (member (bytes "alg") it.header) ≡ some (jwt_algorithm key.curve)', "pub names_it : it.header ≡ it.header"),
    ("passes: any signature", "Service", "verifies_either_way key it.digest it.signature ≡ true", "true ≡ true"),
]

wrong = tried = 0
for name, file, old, new in MUTANTS:
    if word not in name:
        continue
    tried += 1
    tree = work / "tree"
    shutil.rmtree(tree, ignore_errors=True)
    shutil.copytree(root / "crates", tree / "crates", ignore=lambda folder, names: [it for it in names if it in ("src", "proofs")])
    (tree / "tools").mkdir()
    for file_needed in ("check-specs.py", "paths.py"):
        shutil.copy(root / "tools" / file_needed, tree / "tools")
    if file:
        path = tree / f"crates/token/specs/{file}.antt"
        text = path.read_text()
        if text.count(old) != 1:
            print(f"{name}: BROKEN, {text.count(old)} places for this mutant")
            wrong += 1
            continue
        path.write_text(text.replace(old, new))
    ran = subprocess.run([tree / "tools/check-specs.py", "token"], env=os.environ | {"ANTT_CACHE_DIR": str(work / "antt-cache")}, capture_output=True, text=True)
    # A mutant that doesn't even parse, or that names nothing, says nothing about the vectors and lemmas.
    empty = re.findall(r"^\S+: (?:Scope|Parse|Syntax)\b.*", ran.stdout, re.M)
    refused = re.findall(r"^src/(\S+?)\.antt:\S+ (?!DependsOnUnadmitted)[A-Z]\w+: in `([^`]+)`", ran.stdout, re.M)
    if file is None:
        ok, how = ran.returncode == 0, "accepted" if ran.returncode == 0 else "REFUSED"
    elif empty:
        ok, how = False, "BROKEN: " + empty[0][:200]
    else:
        ok = ran.returncode == 1 and len(refused) > 0
        how = "refused in " + ", ".join(sorted({f"{a}.{b}" for a, b in refused})) if ok else f"NOT CAUGHT (exit {ran.returncode})"
    wrong += not ok
    print(f"{name}: {how}"[:300], flush=True)
print(f"{tried} tried, {wrong} to look at")
sys.exit(wrong > 0)
