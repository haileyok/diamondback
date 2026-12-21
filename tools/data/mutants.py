#!/usr/bin/env python3
"""Breaks a crate in one place at a time and shows whether its tests notice.

    mutants.py [NAME..]      all, or those whose name has one of these in it
    mutants.py --planted CRATE TABLE.. [--sample COUNT] [--seed NUMBER]
                             the bugs of tools/rattle/plant.py's tables, all or that many picked by chance

Each variant is a copy of the crates in DATA_WORK/mutants, built and run by build.sh and test.sh. It exits with 1 if one isn't
noticed, or if a text to replace isn't there any more. A run that takes too long or too much memory was ended by tools/limited and
says so: that is counted apart.
"""

import argparse
import os
import pathlib
import random
import re
import shutil
import subprocess
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import paths  # noqa: E402

ROOT = pathlib.Path(__file__).resolve().parents[2]
WORK = pathlib.Path(os.environ.get("DATA_WORK", paths.WORK / ROOT.name)) / "mutants"

# name, crate, file, what is there, what is there instead
MUTANTS = [
    ("a percent sign at the end reads on", "syntax", "at_uri.rt", "text.len() - at < 3", "text.len() - at < 2"),
    ("only neighbouring variants are compared", "syntax", "language.rt", "numbers.sort_unstable();", ""),
    ("a variant's case counts", "syntax", "language.rt", "number << 8 | text[at].to_ascii_lowercase() as u64", "number << 8 | text[at] as u64"),
    ("singletons may repeat", "syntax", "language.rt", "if seen & bit != 0 {", "if false {"),
    ("a clock passes the last TID", "syntax", "clock.rt", "if tid.micros() >= TOO_LATE {", "if false {"),
    ("a language with quadratic time", "syntax", "language.rt", "numbers.push(number_of(text, one));",
     "let new = number_of(text, one);\n        if numbers.as_slice().contains(&new) {\n            return false;\n        }\n        numbers.push(new);"),
    ("a repeat among many members", "json", "members.rt", "if sorted[i - 1].0 == sorted[i].0 {", "if false {"),
    ("CBOR one level less", "json", "from_cbor.rt", "const DEPTH: usize = 260;", "const DEPTH: usize = 259;"),
    ("CBOR many levels more", "json", "from_cbor.rt", "const DEPTH: usize = 260;", "const DEPTH: usize = 2600;"),
    ("too many members", "json", "special.rt", "if members.len() > MOST_ITEMS {", "if members.len() > MOST_ITEMS + 1000 {"),
    ("numbers that aren't shortest", "json", "from_cbor.rt", "if number < least && first / 32 != 7 {", "if number < least && first == 0 {"),
    ("eight bytes that aren't shortest", "json", "from_cbor.rt", "27 => (8, 1 << 32),", "27 => (8, 0),"),
    ("a fraction is an integer", "json", "number.rt", "if value.trunc() != value {", "if false {"),
    ("2^53 is safe", "json", "number.rt", "value <= 9007199254740991.0", "value <= 9007199254740992.0"),
    ("-2^53 is safe", "json", "number.rt", "value >= -9007199254740991.0", "value >= -9007199254740992.0"),
    ("a record is never checked", "lexicon", "lexicons.rt", "match self.schemas.check(record, place, Mode::Check, MOST_STEPS) {",
     "return Validity::Valid;\n        #[allow(unreachable_code)]\n        match self.schemas.check(record, place, Mode::Check, MOST_STEPS) {"),
    ("a closed union is open", "lexicon", "check.rt", "if *is_closed {", "if false {"),
    ("null is right everywhere", "lexicon", "check.rt", "if property.is_nullable && matches!(value, Json::Null)", "if matches!(value, Json::Null)"),
    ("a blob of the largest size is too big", "lexicon", "check.rt", "&& size > max_size", "&& size >= max_size"),
    ("no Indic conjuncts", "lexicon", "graphemes.rt", "Class::Consonant => before.is_linked,", "Class::Consonant => false,"),
    ("defaults in records", "lexicon", "lexicons.rt", "self.schemas.check(record, place, Mode::Check, MOST_STEPS)", "self.schemas.check(record, place, Mode::Read, MOST_STEPS)"),
    ("no defaults in input", "lexicon", "lexicons.rt", "self.schemas.check(&body, input, Mode::Read, MOST_STEPS)", "self.schemas.check(&body, input, Mode::Check, MOST_STEPS)"),
    ("no defaults in parameters", "lexicon", "params.rt", "if let Some(value) = schemas.default_of(property.schema) {", "if let Some(value) = schemas.default_of(usize::MAX) {"),
    ("an empty parameter counts", "lexicon", "params.rt", "if text.len() == 0 {", "if false {"),
    ("a type is never compared", "lexicon", "check.rt", "&& !is_text(kind, name.as_str())", "&& false"),
    ("half of a pair is a text", "lexicon", "check.rt", 'Json::Surrogates(_) => Err(Issue::other("String contains a lone surrogate")),', "Json::Surrogates(_) => Ok(None),"),
    ("a wrong blob type", "lexicon", "check.rt", "&& !accepts(accept.as_slice(), mime)", "&& false"),
    ("the forbidden key in input", "lexicon", "lexicons.rt", "if has_forbidden_key(&body, MOST_STEPS) {", "if false {"),
    ("a length in characters", "lexicon", "check.rt", 'check_size("string", text.len(),', 'check_size("string", text.chars().count(),'),
    ("a required property may be missing", "lexicon", "check.rt", "} else if property.is_required {", "} else if false {"),
    ("a record key is never checked", "lexicon", "lexicons.rt", "if let Err(issue) = check_key(rkey, key) {", "if let Err(issue) = check_key(rkey, &KeyRule::Any) {"),
    ("a message cuts a text one unit later", "lexicon", "issue.rt", "const MOST_UNITS: usize = 255;", "const MOST_UNITS: usize = 256;"),
    ("a dollar sign anywhere in a path's name", "lexicon", "issue.rt", "if !(key[at].is_ascii_alphanumeric() || key[at] == b'_') {",
     "if !(key[at].is_ascii_alphanumeric() || key[at] == b'_' || key[at] == b'$') {"),
    ("a language with quadratic time in a record", "lexicon", "../../syntax/src/language.rt", "numbers.push(number_of(text, one));",
     "let new = number_of(text, one);\n        if numbers.as_slice().contains(&new) {\n            return false;\n        }\n        numbers.push(new);"),
    ("flags are counted from the first one each time", "lexicon", "graphemes.rt",
     "    for character in text.chars() {\n        let class = class_of(character as u32);",
     "    for (at, character) in text.char_indices() {\n        let class = class_of(character as u32);\n"
     "        let flags = text[..at].chars().rev().take_while(|it| class_of(*it as u32) == Class::Regional).count();\n"
     "        before.is_half_flag = flags % 2 == 1;"),
    ("a byte is found one later among sixteen", "syntax", "characters.rt", "return at + place;", "return at + place + 1;"),
    ("sixteen bytes that aren't ASCII are taken as they are", "json", "scan.rt", "            | part.simd_ge(u8x16::splat(0x80))\n", ""),
    ("half of a pair isn't seen among sixteen bytes", "json", "scan.rt", "            | part.simd_eq(u8x16::splat(other));", "            ;"),
    ("what is behind a text counts", "json", "scan.rt", "return at + place >= end;", "return true;"),
    ("keys in the order of their letters", "json", "to_cbor.rt", "match one.len().cmp(&other.len()) {", "match Ordering::Equal {"),
    ("a wrong record leaves a part of itself", "json", "to_cbor.rt", "    out.truncate(start);\n", ""),
    ("a key twice in what is stored", "json", "to_cbor.rt", "if i > 0 && members[places[start + i - 1]].0 == *key {", "if false {"),
    ("CBOR with keys of one length in any order", "json", "from_cbor.rt", "previous.cmp(key) == Ordering::Less", "previous != key"),
    ("digits of a number go missing", "json", "from_cbor.rt", "(at == 20 || left > 0)", "(at == 20 || left > 9)"),
    ("pairs are one unit among sixteen bytes", "lexicon", "../../json/src/text.rt", "let pairs = part.simd_ge(u8x16::splat(0xf0));", "let pairs = part.simd_ge(u8x16::splat(0xf8));"),
    ("the last run of a block is missed", "lexicon", "graphemes.rt", "FIRST_RUNS[block + 1] as usize + 1", "FIRST_RUNS[block + 1] as usize"),
    ("texts with too few bytes for graphemes", "lexicon", "check.rt", "rules.min_graphemes.is_some() || text.len() > most", "rules.min_graphemes.is_some() || text.len() / 2 > most"),
    ("fractions in unknown objects", "lexicon", "check.rt", "if is_whole(number.as_str()) { Ok(()) }", "if true { Ok(()) }"),
]
TESTS = {"syntax": ["syntax"], "json": ["json", "json_gaps", "json_equal", "json_memory"], "lexicon": ["lexicon"]}
NEEDED = {"syntax": "syntax", "json": "encoding hash cbor syntax json", "lexicon": "encoding hash cbor syntax json lexicon"}


def planted(crate, tables, sample, seed):
    """Whether the tests notice the bugs that were planted for the proofs. Only the crate itself is built again for each."""
    bugs = []
    for table in tables:
        names = {}
        exec(pathlib.Path(table).read_text(), names)
        bugs += [(f"{pathlib.Path(table).stem}.{i}", name, *bug) for i, it in enumerate(names["ROUNDS"]) for name, bug in it.items()]
    if sample:
        bugs = random.Random(seed).sample(bugs, sample)
    work = WORK.parent / "planted"
    shutil.rmtree(work, ignore_errors=True)
    copy = work / "tree"
    for folder in ("crates", "tools", "vectors"):
        shutil.copytree(ROOT / folder, copy / folder)
    environment = os.environ | {"DATA_WORK": str(work), "DATA_CRATES": NEEDED[crate]}
    subprocess.run([copy / "tools/data/build.sh", "debug"], env=environment, check=True, capture_output=True)
    environment["DATA_BUILT"] = " ".join(it for it in NEEDED[crate].split() if it != crate)
    counts = {}
    for where, name, file, before, after, *which in bugs:
        path = copy / "crates" / crate / "src" / file
        text = path.read_text()
        parts = text.split(before)
        at = which[0] if which else 0
        if len(parts) < at + 2 or not which and len(parts) != 2:
            sys.exit(f"{where} {name}: {before!r} is in {file} {len(parts) - 1} times")
        path.write_text(before.join(parts[: at + 1]) + after + before.join(parts[at + 1 :]))
        command = [ROOT / "tools/limited", "-m", "8", "-t", "300", copy / "tools/data/test.sh", "debug", *TESTS[crate]]
        ran = subprocess.run(command, env=environment, capture_output=True, text=True)
        path.write_text(text)
        failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", ran.stdout, re.M)) | set(re.findall(r"^    (\w+)$", ran.stdout, re.M)))
        word = {0: "MISSED", 124: "too slow", 137: "too large"}.get(ran.returncode, "noticed" if failed else "BROKEN")
        counts[word] = counts.get(word, 0) + 1
        why = ", ".join(failed[:3]) or ran.stderr.strip()[-600:]
        print(f"{word:9} {where} {name}: `{' '.join(before.split())[:60]}` -> `{' '.join(after.split())[:60]}`: {why}", flush=True)
    print(", ".join(f"{count} {word}" for word, count in sorted(counts.items())))
    shutil.rmtree(work, ignore_errors=True)
    return 0 if set(counts) <= {"noticed"} else 1


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("names", nargs="*")
    parser.add_argument("--planted", metavar="CRATE")
    parser.add_argument("--sample", type=int)
    parser.add_argument("--seed", type=int, default=20261219)
    options = parser.parse_args()
    if options.planted:
        return planted(options.planted, options.names, options.sample, options.seed)
    wanted = options.names
    missed = 0
    for name, crate, file, before, after in MUTANTS:
        if wanted and not any(it in name or it == crate for it in wanted):
            continue
        shutil.rmtree(WORK, ignore_errors=True)
        copy = WORK / "tree"
        for folder in ("crates", "tools", "vectors"):
            shutil.copytree(ROOT / folder, copy / folder)
        path = copy / "crates" / crate / "src" / file
        text = path.read_text()
        if text.count(before) != 1:
            print(f"GONE    {crate}: {name}")
            missed += 1
            continue
        path.write_text(text.replace(before, after))
        environment = os.environ | {"DATA_WORK": str(WORK), "DATA_CRATES": NEEDED[crate]}
        built = subprocess.run([copy / "tools/data/build.sh", "debug"], env=environment, capture_output=True, text=True)
        if built.returncode != 0:
            print(f"BROKEN  {crate}: {name}\n{built.stderr[-1500:]}")
            missed += 1
            continue
        try:
            ran = subprocess.run([copy / "tools/data/test.sh", "debug", *TESTS[crate]], env=environment, capture_output=True, text=True, timeout=300)
            is_noticed = ran.returncode != 0 and "FAILED" in ran.stdout
        except subprocess.TimeoutExpired:
            is_noticed = True
        print(f"{'noticed' if is_noticed else 'MISSED '} {crate}: {name}", flush=True)
        missed += not is_noticed
    shutil.rmtree(WORK, ignore_errors=True)
    return 1 if missed else 0


sys.exit(main())
