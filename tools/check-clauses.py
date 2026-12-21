#!/usr/bin/env python3
"""Type-checks every contract of a crate with antt alone, without the rattle compiler.

    tools/check-clauses.py CRATE|FOLDER... [--planted] [--verbose] [--root CHECKOUT]

Each clause, ghost field, ghost member and model of src/ becomes a definition whose parameters are what it sees, in a module with
Rattle's prelude and the source's own `ghost` imports. So a name that a clause can't see is an error, and so is a wrong type.
`types` and `models` are generated from the crate's source by the rules in compiler/proving/statements/README.md, and where this
had to guess, it says so.

What a macro writes is checked too, by the rules in rattle's docs/MACROS.md, and with the compiler's words where it has some: a `$name` in a
clause is a variable, given a number, `true`, `false` or a whole path such as `specs::Names::is_did`. clauses/test_macros.py has the cases.

So are four rules of the compiler that antt alone doesn't know, with clauses/test_names.py for the cases:

    - a crate that specs/ or a contract names has to be in BUILD.bazel's `deps`, unless the library has it
    - `specs.Module.name` needs `pub use Rattle.CRATE.specs.Module as Module` in specs/Lib.antt, as `pub mod` alone gives others no name. What a
      macro is given is another matter: `specs::Module::name` goes by the file, and no alias counts
    - a name that ends like a variant with several named fields, as `specs.Record` does beside `Step::Record { key, value }`, is taken for the
      variant, and has to list those fields in order, unless specs/Lib.antt declares it itself
    - an impl owes each ghost member that its trait leaves open, in the impl or in an Impls.antt

`--planted` then breaks a copy of each clause in several ways, and says how many of the copies antt refuses.

Passing means "the contracts are well formed", and never "proved": nothing here looks at a function's body.

The last line is for scripts, as is one like it after each crate if there are several:

    verdict: WORD crate=NAME clauses=N well_formed=N not_checked=N wrong=N wrong_below=N unread=N [planted=REFUSED/ALL]

    ok       all is well formed                                                                                    status 0
    partly   nothing is wrong, but `not_checked` isn't 0: the lines above say why, such as an error in a crate below  status 0
    wrong    places in the crate's src/ or specs/ that antt or the compiler's rules refuse                         status 1
    broken   this tool can't tell: it couldn't read something, or lay it out, or antt admitted a planted error     status 2

`wrong_below` is errors in the specs of the crates below, which are for those crates' own runs to fail on.
"""

import os
import pathlib
import sys
import traceback

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent / "clauses"))
import paths  # noqa: E402
from project import Tool  # noqa: E402


def main():
    arguments, options, root = [], set(), pathlib.Path(__file__).resolve().parents[1]
    rest = sys.argv[1:]
    while rest:
        it = rest.pop(0)
        if it == "--root" and rest:
            root = pathlib.Path(rest.pop(0)).resolve()
        elif it in ("--planted", "--verbose"):
            options.add(it)
        elif it.startswith("-"):
            usage(__doc__)
        else:
            arguments.append(it)
    if not arguments:
        usage(__doc__)
    cache = os.environ.get("ANTT_CACHE_DIR")
    if not cache or not os.path.isabs(cache):
        usage("set ANTT_CACHE_DIR to an absolute folder of your own (docs/WORKING.md)")
    rattle = paths.RATTLE_REPO / "rattle"
    said = []
    for it in arguments:
        folder = pathlib.Path(it).resolve() if "/" in it else root / "crates" / it
        try:
            said.append(Tool(rattle, root, folder, pathlib.Path(cache).parent / "clauses-projects", options).run())
        except Exception:
            traceback.print_exc(file=sys.stdout)
            said.append(dict.fromkeys(COUNTS, 0) | {"word": "broken", "crate": folder.name})
        verdict(said[-1])
    if len(said) > 1:
        total = {key: sum(one.get(key, 0) for one in said) for key in [*COUNTS, *(["refused", "planted"] if "--planted" in options else [])]}
        verdict({"word": max((one["word"] for one in said), key=WORDS.index), "crate": "all", **total})
    sys.exit(max(STATUS[one["word"]] for one in said))


WORDS = ["ok", "partly", "wrong", "broken"]
COUNTS = ["clauses", "well_formed", "not_checked", "wrong", "wrong_below", "unread"]
STATUS = {"ok": 0, "partly": 0, "wrong": 1, "broken": 2}


def usage(text):
    print(text, file=sys.stderr)
    sys.exit(2)


def verdict(said):
    planted = f" planted={said['refused']}/{said['planted']}" if "planted" in said else ""
    print(f"verdict: {said['word']} " + " ".join(f"{key}={said[key]}" for key in ["crate", *COUNTS]) + planted, flush=True)


main()
