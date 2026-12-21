#!/usr/bin/env python3
"""Says where our server's CPU time went, for each kind of request.

    profile.py SAMPLES MAPS BINARY RAW.json [--of KIND] [--top 40]

SAMPLES is what sampler/sampler.c wrote, MAPS the process's /proc/PID/maps, RAW.json the driver's output of the same run, which says when each kind ran.
Each sample stands for 1 ms of CPU time; how well that fits the process's clock is said for each kind. The first table counts a sample once, for the innermost thing that has a name of its own: a system call,
malloc or free, a function of libc, or a crate of ours. A call of `linux_shim` is counted as the system call it makes. The second counts it for every function of ours that was running, so its lines contain each other.
"""

import argparse
import collections
import json
import mmap
import re
import struct
import subprocess

RECORD = 512
CRATES = "encoding hash cbor syntax json mst car curve password token store repo http_wire http lexicon server diamondback linux_shim".split()


OURS = re.compile(rf"<*(&mut |&|dyn )*({'|'.join(CRATES)})::")


def read(path):
    with open(path, "rb") as file:
        data = mmap.mmap(file.fileno(), 0, prot=mmap.PROT_READ)
        for start in range(0, len(data), RECORD):
            when, thread, depth = struct.unpack_from("<QII", data, start)
            if depth == 0:
                return
            yield when, thread, struct.unpack_from(f"<{depth}Q", data, start + 16)


class Names:
    """What an address is: its functions from the innermost out, inlined ones too."""

    def __init__(self, maps, binary):
        self.areas, self.binary, self.names = [], binary, {}
        self.base = {}
        for line in open(maps):
            words = line.split()
            low, high = (int(word, 16) for word in words[0].split("-"))
            path = words[5] if len(words) > 5 else ""
            self.base.setdefault(path, low - int(words[2], 16))
            self.areas.append((low, high, path))

    def place(self, address):
        return next(((path, address - self.base[path]) for low, high, path in self.areas if low <= address < high), ("", address))

    def load(self, addresses):
        ours = collections.defaultdict(list)
        for address in addresses:
            path, offset = self.place(address)
            ours[path].append((address, offset))
        for path, places in ours.items():
            if path.endswith("diamondback"):
                self.inlined(places)
            elif path.startswith("/") and "sampler" not in path:
                self.exported(path, places)
            else:
                self.names |= {address: [f"[{path or 'nowhere'}]"] for address, _ in places}

    def inlined(self, places):
        text = "".join(f"{offset:#x}\n" for _, offset in places)
        out = subprocess.run(["addr2line", "-a", "-f", "-i", "-C", "-e", self.binary], input=text, capture_output=True, text=True, check=True).stdout
        found, last = {}, None
        lines = iter(out.splitlines())
        for line in lines:
            if line.startswith("0x"):
                last = found.setdefault(int(line, 16), [])
            else:
                next(lines)
                last.append(re.sub(r"::h[0-9a-f]{16}$", "", line))
        self.names |= {address: found[offset] for address, offset in places}

    def exported(self, path, places):
        out = subprocess.run(["nm", "-D", "--defined-only", path], capture_output=True, text=True).stdout
        table = sorted((int(words[0], 16), words[2].split("@")[0]) for words in map(str.split, out.splitlines()) if len(words) == 3)
        for address, offset in places:
            before = [name for at, name in table if at <= offset]
            self.names[address] = [f"libc {before[-1] if before else '?'}"]


def short(name):
    return re.sub(r"<([^<>]|<[^<>]*>)*>::", lambda match: match[0][1:-3].split(" as ")[0] + "::" if "::" in match[0] else "", name)


# Functions of Rust's library that are a system call, or malloc and free. libc's own functions are mostly without a name in its table.
KERNEL = [("write_vectored", "writev"), ("os_datasync", "fdatasync"), ("write_at", "pwrite"), ("read_at", "pread"), ("Condvar", "futex"), ("futex", "futex"), ("::notify_", "futex")]
MEMORY = re.compile(r"alloc::alloc::|drop_glue|raw_vec|__rust_(de|re)?alloc|__rdl_|::shrink|malloc|free$|calloc|realloc")


def group(stack):
    """The innermost thing that is worth a line."""
    is_libc = stack[0].startswith("libc ")
    ours = [frame for frame in stack if not frame.startswith("libc ")] or ["?"]
    for part, call in KERNEL:
        if part in ours[0]:
            return f"kernel: {call}"
    if ours[0].startswith(("linux_shim::", "<linux_shim::")):
        return f"kernel: {short(ours[0]).split('::')[-1]}"
    if MEMORY.search(ours[0]) or MEMORY.search(stack[0]):
        return "malloc and free"
    if is_libc:
        return "libc: mostly copying and comparing bytes"
    for frame in ours:
        found = OURS.match(frame)
        if found:
            return f"our crate {found[2]}"
    return "the rest"


def caller(stack):
    """Our own innermost function, with the one that called it: what one would look at."""
    ours = [short(frame) for frame in stack if OURS.match(frame) and not frame.startswith(("linux_shim::", "<linux_shim::"))]
    # Closures and generic parameters say little here.
    ours = [re.sub(r"::\{closure#\d+\}|::<.*>|<store::linux::Linux(File)?>|<server::drive::Pds>", "", frame) for frame in ours]
    ours = [frame for i, frame in enumerate(ours) if i == 0 or frame != ours[i - 1]]
    return " < ".join(ours[:3]) or short(next((frame for frame in stack if not frame.startswith("libc ")), "?"))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("samples")
    parser.add_argument("maps")
    parser.add_argument("binary")
    parser.add_argument("raw")
    parser.add_argument("--of", action="append", default=[])
    parser.add_argument("--top", type=int, default=40)
    parser.add_argument("--callers", type=int, default=5)
    args = parser.parse_args()
    windows = [s for s in json.load(open(args.raw))["samples"] if s["server"] == "diamondback" and s["round"] > 0 and (not args.of or s["kind"] in args.of)]
    windows.sort(key=lambda window: window["from_ns"])
    found = collections.defaultdict(list)
    for when, thread, stack in read(args.samples):
        kind = next((w["kind"] for w in windows if w["from_ns"] <= when <= w["until_ns"]), None)
        if kind:
            # A caller's address is where it goes on, so the call is the byte before.
            found[kind].append((stack[0], *(address - 1 for address in stack[1:])))
    names = Names(args.maps, args.binary)
    names.load({address for stacks in found.values() for stack in stacks for address in stack})
    for kind, stacks in found.items():
        mine = [w for w in windows if w["kind"] == kind]
        requests, cpu = sum(w["requests"] for w in mine), sum(w["requests"] * w["cpu_us"] for w in mine)
        each = 1000 / requests
        print(f"\n{kind}: {len(stacks)} samples are {len(stacks) * each:.1f} us for each of {requests} requests; by the process's clock it was {cpu / requests:.1f}\n")
        alone, within, callers = collections.Counter(), collections.Counter(), collections.defaultdict(collections.Counter)
        for stack in stacks:
            frames = [name for address in stack for name in names.names[address]]
            alone[group(frames)] += 1
            callers[group(frames)][caller(frames)] += 1
            within.update({frame for frame in frames if OURS.match(frame)})
        for name, count in alone.most_common():
            print(f"  {count * each:8.1f} us  {100 * count / len(stacks):5.1f}%  {name}")
            for path, part in callers[name].most_common(args.callers):
                if part * 50 > len(stacks):
                    print(f"  {'':17}{part * each:8.1f} us  {path[:150]}")
        print("\n  with everything they call:")
        for name, count in within.most_common(args.top):
            print(f"  {count * each:8.1f} us  {100 * count / len(stacks):5.1f}%  {name[:170]}")


main()
