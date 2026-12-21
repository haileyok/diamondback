#!/usr/bin/env python3
"""Finds hash maps and sets with a fixed seed. `HashMap::new()` has one in Rattle's std, so whoever chooses the keys can choose ones that all collide.
Ours are made with `with_hasher(RandomState::new())`. Tests don't count. Usage: tools/check-maps.py [FOLDER]"""
import pathlib, re, sys

# Where nobody outside can aim at a key, with the reason at the field.
MAY = {("crates/store/src/files.rt", "seen")}
MADE = re.compile(r"(?:(\w+)\s*:\s*)?(?:Mutex::new\()?\bHash(?:Map|Set)(?:::<[^()]*>)?::(?:new|with_capacity|default|from|from_iter)\(")
INTO = re.compile(r"collect::<Hash(?:Map|Set)<(?![^()]*RandomState)")

root = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else pathlib.Path(__file__).parent.parent)
files, bad = 0, []
for path in sorted(root.glob("crates/*/src/**/*.rt")):
    files += 1
    name = str(path.relative_to(root))
    for number, line in enumerate(path.read_text().splitlines(), 1):
        if line.startswith("mod tests {"):
            break
        code = line.split("//")[0]
        for found in MADE.finditer(code):
            if (name, found[1]) not in MAY:
                bad.append(f"{name}:{number}: {line.strip()[:140]}")
        if INTO.search(code):
            bad.append(f"{name}:{number}: {line.strip()[:140]}")
for one in dict.fromkeys(bad):
    print(one)
print(f"{files} files, {len(dict.fromkeys(bad))} lines make a map with a fixed seed")
sys.exit(1 if bad or not files else 0)
