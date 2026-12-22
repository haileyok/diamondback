#!/usr/bin/env python3
"""What sampler/steps.c counted, for each request: how many instructions each function ran, alone and with what it calls, and which system calls were made.

    steps.py FOLDER                                 all kinds, a line for each
    steps.py FOLDER KIND [--top N]                  one of them, by function
    steps.py FOLDER KIND --tree FUNCTION            what it calls, and what that calls, down to --deep, without what is below --least per cent
    steps.py FOLDER KIND --callers FUNCTION         the other way round
    steps.py FOLDER KIND --than OTHER               what is more or less than in OTHER, by function

steps.sh makes FOLDER. The numbers are the same in each run but for what depends on time, as nothing here goes by a clock. They say nothing of what the kernel does, nor how long an instruction takes: one that
has to wait for memory takes as long as hundreds of others. **A system call that would have waited is counted again each time that the tracer interrupted it**, so for those strace is better.
"""

import argparse
import collections
import glob
import os
import re

CALLS = {0: "read", 1: "write", 3: "close", 9: "mmap", 11: "munmap", 17: "pread", 18: "pwrite", 28: "madvise", 41: "socket", 42: "connect", 44: "sendto", 45: "recvfrom", 46: "sendmsg", 54: "setsockopt"}
CALLS |= {74: "fsync", 75: "fdatasync", 82: "rename", 87: "unlink", 138: "fstatfs", 202: "futex", 228: "clock_gettime", 232: "epoll_wait", 233: "epoll_ctl", 257: "openat", 281: "epoll_pwait"}
CALLS |= {288: "accept4", 318: "getrandom", 327: "preadv2", 332: "statx"}


class Counted:
    def __init__(self, folder, kind):
        names = ["outside"]
        for line in open(f"{folder}/names"):
            words = line.split()
            if len(words) >= 4:
                names.append(re.sub(r"#[0-9a-f]{16}|\.thunk$", "", words[3]))
        paths = {kind_of(path): path for path in glob.glob(f"{folder}/out.*.*")}
        wanted = kind.replace(" ", "_")
        path = paths.get(wanted) or next(path for name, path in sorted(paths.items()) if name.startswith(wanted))
        self.path, self.requests = path, int(path.rsplit(".", 1)[1])
        self.own, self.whole, self.times = collections.Counter(), collections.Counter(), collections.Counter()
        self.edges, self.crossed, self.calls = collections.defaultdict(collections.Counter), collections.Counter(), collections.defaultdict(collections.Counter)
        for line in open(path):
            word, *numbers = line.split()
            if word == "a":
                break
            numbers = [int(number) for number in numbers]
            if word == "f":
                which, own, whole, times = numbers
                self.own[names[which]] += own
                self.whole[names[which]] += whole
                self.times[names[which]] += times
            elif word == "e":
                caller, callee, whole, times = numbers
                self.edges[names[caller]][names[callee]] += whole
                self.crossed[names[caller], names[callee]] += times
            else:
                number, function, times = numbers
                self.calls[CALLS.get(number, str(number))][names[function]] += times
        self.all = sum(self.own.values())


def kind_of(path):
    return os.path.basename(path).removeprefix("out.").rsplit(".", 1)[0]


def show(it, options, wanted, is_up):
    below, times = it.edges, it.crossed
    if is_up:
        below, times = collections.defaultdict(collections.Counter), collections.Counter()
        for caller, callees in it.edges.items():
            for callee, whole in callees.items():
                below[callee][caller] += whole
                times[callee, caller] += it.crossed[caller, callee]

    def branch(name, whole, count, depth, above):
        print(f"{'  ' * depth}{whole / it.requests:12,.0f} {100 * whole / it.all:5.1f}%  x{count / it.requests:<8.1f} own {it.own[name] / it.requests:,.0f}  {name[:130]}")
        if depth < options.deep and name not in above:
            for other, part in below[name].most_common():
                if 100 * part >= options.least * it.all:
                    branch(other, part, times[name, other], depth + 1, above | {name})

    for name in [name for name in it.whole if name == wanted] or [name for name in it.whole if wanted in name][:6]:
        branch(name, it.whole[name], it.times[name], 0, set())


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("folder")
    parser.add_argument("kind", nargs="?")
    parser.add_argument("--top", type=int, default=30)
    parser.add_argument("--tree")
    parser.add_argument("--callers")
    parser.add_argument("--than")
    parser.add_argument("--deep", type=int, default=4)
    parser.add_argument("--least", type=float, default=1)
    options = parser.parse_args()
    if not options.kind:
        for path in sorted(glob.glob(f"{options.folder}/out.*.*")):
            it = Counted(options.folder, kind_of(path))
            print(f"{kind_of(path):50}{it.all / it.requests:14,.0f} instructions")
        return
    it = Counted(options.folder, options.kind)
    print(f"{it.path}: {it.requests} requests, {it.all / it.requests:,.0f} instructions each")
    if options.tree or options.callers:
        return show(it, options, options.tree or options.callers, bool(options.callers))
    if options.than:
        other = Counted(options.than, options.kind)
        print(f"{other.path}: {other.all / other.requests:,.0f}")
        change = {name: it.own[name] / it.requests - other.own[name] / other.requests for name in it.own.keys() | other.own.keys()}
        for name in sorted(change, key=lambda name: -abs(change[name]))[: options.top]:
            print(f"  {other.own[name] / other.requests:10,.0f}{it.own[name] / it.requests:10,.0f}{change[name]:+10,.0f}  {name[:150]}")
        return
    for title, counts in (("alone", it.own), ("with what they call", it.whole)):
        print(f"  {title}:")
        for name, count in counts.most_common(options.top):
            print(f"  {count / it.requests:12,.0f} {100 * count / it.all:5.1f}%  x{it.times[name] / it.requests:<8.1f} {name[:150]}")
    print("  system calls:")
    for name, by in sorted(it.calls.items(), key=lambda item: -sum(item[1].values())):
        print(f"  {sum(by.values()) / it.requests:12.2f}  {name}: " + ", ".join(f"{function[:70]} {count / it.requests:.1f}" for function, count in by.most_common(3)))


main()
