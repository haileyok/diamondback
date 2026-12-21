#!/usr/bin/env python3
"""Says whether the server's sandbox lets a program of Rattle's compiler make every system call that it can reach.

    tools/rattle/check-calls.py PROGRAM           compares them with our filter
    tools/rattle/check-calls.py --list PROGRAM    only lists them, for tools/rattle/try-calls.c, which tries them behind Docker's filter too

The compiler's theorem about a program's machine code assumes that no seccomp filter refuses such a call (`is_unfiltered` in Rattle's
compiler/backend/refinement/linux/specs/Executable.antt). A program may well go on after a refusal, but then the theorem says nothing of it any more, so
docs/MEMORY-SAFETY.md needs this.

A verdict links a wrapper for each call that `main` can reach, and only for those. The compiler's runtime makes some more, which RUNTIME has. They are compared with the
rules in deploy/confine/filter.go that hold for the server, and where one of those looks at arguments, with the arguments that the theorem asks for. The status is 0 if none
is refused.
"""

import pathlib
import re
import subprocess
import sys

FILTER = pathlib.Path(__file__).resolve().parents[2] / "deploy/confine/filter.go"
NUMBERS = [pathlib.Path("/usr/include") / it / "asm/unistd_64.h" for it in ("x86_64-linux-gnu", ".")]

# What a wrapper of the runtime's calls. `None` is what always goes on.
RUNTIME = {
    None: "sysinfo getrlimit rt_sigprocmask rt_sigaction exit_group restart_syscall", "map_pages": "mmap madvise", "unmap_pages": "munmap madvise", "remap_pages": "mremap",
    "spawn": "mmap clone munmap exit", "wait": "futex sched_yield", "wake": "futex", "report": "pwritev2", "ignore_action": "rt_sigaction", "start": "", "overflow": "", "panic": "",
}

# The arguments that each may have, by `is_usual_use` in the same file, with None for any. It has to have all that a rule of ours looks at.
# The theorem names more sockets than a program of ours makes: unix ones, IPv6 and UDP. A filter may refuse those, since only calls that a process makes count (L14 in Rattle's
# x86-model/x86-user/docs/CLAIM.md). Ours takes the family from the addresses in its settings, and always asks for `SOCK_STREAM`, protocol 0 (crates/http/src/sys.rt, std::net).
USES = {
    "clone": [(0x50F00,)],
    "mmap": [(None, None, 3, 0x22), (None, None, 3, 0x20022)],
    "ioctl_fionbio": [(None, 0x5421)],
    "prlimit64": [(0, None, 0)],
    "socket": [(2, 1 | 0x80800, 0), (2, 1 | 0x80000, 0)],
}


def wrappers(program):
    listed = subprocess.run(["nm", program], capture_output=True, text=True, check=True).stdout
    names = [it for it in re.findall(r"^\S+ T _([a-z]\w*)$", listed, re.M) if not it.startswith("table_")]
    if len(names) < 10 or "start" not in names:
        sys.exit(f"{program} doesn't have the symbols that Rattle's compiler gives a program")
    return names


def reached(names):
    """What it can make: `ioctl_fionbio` for a call with commands, or the call's name."""
    found = set(RUNTIME[None].split())
    for name in names:
        found |= set(RUNTIME[name].split()) if name in RUNTIME else {name}
    return found


def call_of(name, numbers):
    call = name
    while call not in numbers and "_" in call:
        call = call.rpartition("_")[0]
    return call if call in numbers else sys.exit(f"which system call does {name} make?")


def rules(text):
    """Our filter's rules for the server: for each number, lists of (argument, is the upper half, mask, wanted)."""
    known = {name: int(value, 0) for name, value in re.findall(r"^\t(\w+)\s+= (0x[0-9a-f]+|\d+)$", text, re.M)}

    def value(words):
        inverse = re.fullmatch(r"\^uint32\((\d+)\)", words)
        return ~int(inverse[1]) & 0xFFFF_FFFF if inverse else known[words] if words in known else int(words, 0)

    found = {}
    for start, end in (("var common", "var filters"), ('"server":', "// The relay and the egress proxy.")):
        part = re.sub(r"//.*", "", text[text.index(start) : text.index(end)])
        for block in re.findall(r"plain\((.*?)\n\t?\)", part, re.S):
            for number in re.findall(r"\b\d+\b", block):
                found.setdefault(int(number), []).append([])
        for number, tests in re.findall(r"^\s*\{(\d+), \[\]test\{(.*)\}\},", part, re.M):
            each = [(int(a), high == "true", value(mask), value(want)) for a, high, mask, want in re.findall(r"\{(\d), (true|false), ([^,{}]+), ([^,{}]+)\}", tests)]
            if len(each) != tests.count("{") or not each:
                sys.exit(f"{FILTER} has a rule for {number} that this script can't read")
            found.setdefault(int(number), []).append(each)
    if not {0, 1, 3, 9, 41, 56, 231} <= set(found) or [] in found[9] or [] in found[41]:
        sys.exit(f"{FILTER} isn't written as this script expects")
    return found


def passes(tests, arguments):
    """Whether a rule lets a call with these arguments through. What nobody knows of an argument may be the wrong thing."""
    for index, high, mask, wanted in tests:
        it = arguments[index] if index < len(arguments) else None
        if it is None or (it >> 32 if high else it) & mask != wanted:
            return False
    return True


def main():
    lists, words = "--list" in sys.argv, [it for it in sys.argv[1:] if it != "--list"]
    if len(words) != 1:
        sys.exit(__doc__)
    numbers = {name: int(number) for name, number in re.findall(r"#define __NR_(\w+)\s+(\d+)", next(it for it in NUMBERS if it.exists()).read_text())}
    names = sorted(reached(wrappers(words[0])))
    calls = {it: call_of(it, numbers) for it in names}
    if lists:
        print(*names)
        return 0
    allowed, refused = rules(FILTER.read_text()), []
    for name in names:
        of_number = allowed.get(numbers[calls[name]], [])
        uses = USES.get(name, [()])
        bad = [use for use in uses if not any(passes(tests, use) for tests in of_number)]
        if bad:
            refused.append(f"{name} ({numbers[calls[name]]})" + (f" with {bad[0]}" if of_number else ""))
    looks_at = sorted(it for it in names if [] not in allowed.get(numbers[calls[it]], [[]]))
    print(f"allowed for some arguments only, which were compared: {', '.join(it for it in looks_at if it in USES)}")
    print(f"refused: {', '.join(refused) or 'none'}")
    print(f"\nverdict: {'refused' if refused else 'allowed'} calls={len(set(calls.values()))} refused={len(refused)}")
    return bool(refused)


sys.exit(main())
