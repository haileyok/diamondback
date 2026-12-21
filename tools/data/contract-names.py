#!/usr/bin/env python3
"""Finds the names in contracts that no spec has.

    tools/data/contract-names.py [CRATE..]

Without the compiler nothing else notices one. `specs.name` has to be public in specs/Lib.antt or specs/Types.antt.later, and
`specs.some_file.name` in specs/SomeFile.antt. It looks at names only, so a contract that passes can still be ill-typed.
"""
import pathlib, re, sys

root = pathlib.Path(__file__).resolve().parent.parent.parent / "crates"
wrong = seen = 0


def public(specs, file, above=()):
    """The names that a file defines or passes on, and None among them if it passes on a whole module that isn't ours."""
    path = specs / file
    if not path.is_file() or path in above:
        return set()
    text = re.sub(r"--.*", "", path.read_text())
    names = set(re.findall(r"^\s*(?:abbrev )?pub (?:data |record |abbrev )?([^\s:()]+) ", text, re.M)) - {"from", "mod", "abbrev"}
    # Constructors, which are as public as their type
    names |= set(re.findall(r"^  ([A-Za-z_-]+) : ", text, re.M))
    for source, used in re.findall(r"^pub from (\S+) use\s+((?:.+?)(?:,\s+.+?)*)$", text, re.M):
        crate, _, module = source.removeprefix("Rattle.").partition(".specs")
        if used.strip() == "*":
            names |= public(root / crate / "specs", module.lstrip(".").replace(".", "/") + ".antt", (*above, path)) if (root / crate).is_dir() else {None}
        else:
            names |= {name.split(" as ")[-1].strip() for name in used.split(",")}
    return names


for crate in sys.argv[1:] or ["syntax", "json", "lexicon"]:
    specs = root / crate / "specs"
    known = {"": public(specs, "Lib.antt") | public(specs, "Types.antt.later")}
    for path in sorted((root / crate / "src").rglob("*.rt")):
        text = re.sub(r"//.*", "", path.read_text())
        for module, name in re.findall(r"\bspecs\.((?:[a-z][a-z0-9_]*\.)?)\$?([A-Za-z_][A-Za-z0-9_-]*)", text):
            module = module.rstrip(".")
            if name == "grammar" and module == "names":  # a macro's parameter
                continue
            if module not in known:
                known[module] = public(specs, "".join(word.capitalize() for word in module.split("_")) + ".antt")
            seen += 1
            if name not in known[module] and None not in known[module]:
                print(f"{path.relative_to(root)}: no specs.{module + '.' if module else ''}{name}")
                wrong += 1
print(f"{seen} names in contracts, {wrong} that no spec has")
sys.exit(wrong > 0)
