#!/usr/bin/env python3
"""Says how many of the reference's methods are here, by milestone, and which are missing.

    tools/surface/counts.py

The methods and their milestones are in methods.txt, and those that are here are in crates/server/src/route.rt.
"""

import pathlib
import re
import sys

HERE = pathlib.Path(__file__).resolve().parent
SOURCE = HERE.parent.parent / "crates/server/src"
# It is no route, since it takes a WebSocket.
FIREHOSE = "com.atproto.sync.subscribeRepos"


def routes():
    """The names in ROUTES. Some are constants in the file that has the method."""
    text = (SOURCE / "route.rt").read_text()
    [(size, table)] = re.findall(r"^pub static ROUTES: \[Route; (\d+)\] = \[\n(.*?)^\];", text, re.M | re.S)
    names = []
    for name, module, constant in re.findall(r'\b(?:get|post)\(\s*(?:"([\w.]+)"|(\w+)::([A-Z]+))', table):
        if constant:
            source = (SOURCE / f"{module}.rt").read_text()
            # It may have its name from crates/oauth, where scopes name it too.
            if named := re.findall(rf"const {constant}: &str = oauth::(\w+);", source):
                [constant], source = named, (SOURCE.parent.parent / "oauth/src/scope.rt").read_text()
            [name] = re.findall(rf'const {constant}: &str = "([\w.]+)";', source)
        names.append(name)
    assert len(set(names)) == len(names) == int(size), f"{len(names)} names were found for {size} routes"
    return names


def main():
    milestones = {}
    for line in (HERE / "methods.txt").read_text().splitlines():
        if line.startswith("  "):
            milestones[name].append(line.strip())
        elif line and not line.startswith("#"):
            name = line
            milestones[name] = []
    known = [method for methods in milestones.values() for method in methods]
    here = [*routes(), FIREHOSE]
    print(f"{len(known)} methods of the reference, {sum(method in here for method in known)} of them here")
    for name, methods in milestones.items():
        missing = [method for method in methods if method not in here]
        print(f"{name}: {len(methods) - len(missing)} of {len(methods)}")
        for method in missing if len(missing) < len(methods) else []:
            print(f"  not {method}")
    extra = [method for method in here if method not in known]
    if extra:
        sys.exit(f"The reference doesn't have {', '.join(extra)}")


main()
