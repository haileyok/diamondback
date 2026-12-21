#!/usr/bin/env python3
"""Says where the CPU time of a program went that sampler/stops.c watched, for each kind of request. Made for what Rattle's compiler makes.

    stops.py SAMPLES PROGRAM RAW.json [--server rattle] [--of KIND] [--top 25]

A sample stands for the same time as every other, so the shares are what it measures, and the times are the shares of the process's own clock.
The first table counts a sample once, for the function that was running, or for the system call that it waited in. The second counts it for every function
that had called that one, so its lines contain each other. The callers come from the stack: how deep a function's frame is at each place stands in its instructions. Where
that leads to something that no call left there, such as behind the helpers of Rattle's runtime that are called _table_N, the callers end, and how often that was is
said. So the second table's numbers are at least what it says.
"""

import argparse
import bisect
import collections
import json
import re
import struct
import subprocess

CALLS = {0: "read", 1: "write", 7: "poll", 9: "mmap", 10: "mprotect", 11: "munmap", 17: "pread", 18: "pwrite", 28: "madvise", 35: "nanosleep", 44: "sendto", 45: "recvfrom", 46: "sendmsg", 47: "recvmsg"}
CALLS |= {74: "fsync", 75: "fdatasync", 202: "futex", 219: "restart", 228: "clock_gettime", 230: "clock_nanosleep", 232: "epoll_wait", 233: "epoll_ctl", 257: "openat", 281: "epoll_pwait", 288: "accept4", 318: "getrandom"}


def read(path):
    with open(path, "rb") as file:
        data = file.read()
    place = 0
    while place + 32 <= len(data):
        when, thread, words, call, at = struct.unpack_from("<QIIqQ", data, place)
        place += 32
        if place + 8 * words > len(data):
            return
        yield when, thread, call, at, [struct.unpack_from("<II", data, place + 8 * i) for i in range(words)]
        place += 8 * words


CHANGE = re.compile(r"^(?:(push)|(pop)|(sub|add)\s+\$0x([0-9a-f]+),%rsp|lea\s+(-?)0x([0-9a-f]+)\(%rsp\),%rsp)")


class Program:
    def __init__(self, path):
        """Finds how many words each function has on the stack at each of its instructions, by following its jumps from its first one."""
        name = re.compile(r"^([0-9a-f]+) <(.*)>:$")
        line = re.compile(r"^\s*([0-9a-f]+):\t(\S+)\s*(.*)$")
        self.starts, self.names, self.returns, self.depths = [], [], set(), {}
        out = subprocess.run(["objdump", "-d", "--no-show-raw-insn", path], capture_output=True, text=True, check=True).stdout
        code, was_call = [], False
        for text in out.splitlines():
            if found := name.match(text):
                self.measure(code)
                code = []
                self.starts.append(int(found[1], 16))
                self.names.append(found[2])
            elif found := line.match(text):
                code.append((int(found[1], 16), found[2], found[3]))
                if was_call:
                    self.returns.add(code[-1][0])
                was_call = found[2].startswith("call")
        self.measure(code)
        self.end = code[-1][0] + 16

    def measure(self, code):
        place = {address: i for i, (address, _, _) in enumerate(code)}
        depths = [None] * len(code)
        todo = [(0, 0)] if code else []
        while todo:
            i, depth = todo.pop()
            while i < len(code) and depths[i] is None:
                depths[i] = depth
                _, word, rest = code[i]
                if found := CHANGE.match(f"{word} {rest}"):
                    words = 1 if found[1] or found[2] else int(found[4] or found[6], 16) // 8
                    depth += words if found[1] or found[3] == "sub" or found[5] else -words
                if word.startswith("j"):
                    target = re.match(r"([0-9a-f]+) <", rest)
                    if target and int(target[1], 16) in place:
                        todo.append((place[int(target[1], 16)], depth))
                if word.startswith(("ret", "jmp", "ud2", "int3")):
                    break
                i += 1
        # Where only a table leads, it has what most of the function has.
        most = collections.Counter(depth for depth in depths if depth is not None).most_common(1)
        for (address, _, _), depth in zip(code, depths):
            self.depths[address] = most[0][0] if depth is None else depth

    def function(self, address):
        return bisect.bisect_right(self.starts, address) - 1 if address < self.end else -1

    def depth(self, address):
        while address not in self.depths and address >= self.starts[0]:
            address -= 1
        return self.depths.get(address, 0)

    def chain(self, at, stack):
        """The functions from the innermost out."""
        known = {place: value for place, value in stack if value in self.returns}
        out, top, address = [self.function(at)], 0, at
        while out[-1] >= 0 and len(out) < 60:
            place = top + self.depth(address)
            if place not in known:
                break
            # The call is before the address where it goes on.
            address, top = known[place] - 1, place + 1
            out.append(self.function(address))
        return out

    def name(self, which):
        return re.sub(r"#[0-9a-f]{16}|\.thunk$", "", self.names[which]) if which >= 0 else "outside the program, such as a libc or the vdso"


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("samples")
    parser.add_argument("program")
    parser.add_argument("raw", nargs="?")
    parser.add_argument("--server", default="rattle")
    parser.add_argument("--of", action="append", default=[])
    parser.add_argument("--top", type=int, default=25)
    args = parser.parse_args()
    program = Program(args.program)
    windows = [{"kind": "everything", "from_ns": 0, "until_ns": 1 << 63, "requests": 1, "cpu_us": 100}]
    if args.raw:
        windows = [s for s in json.load(open(args.raw))["samples"] if s["server"] == args.server and s["round"] > 0 and (not args.of or s["kind"] in args.of)]
    found = collections.defaultdict(list)
    for when, _, call, at, stack in read(args.samples):
        kind = next((w["kind"] for w in windows if w["from_ns"] <= when <= w["until_ns"]), None)
        if kind:
            found[kind].append((call, at, stack))
    for kind, samples in found.items():
        mine = [w for w in windows if w["kind"] == kind]
        requests = sum(w["requests"] for w in mine)
        cpu = sum(w["requests"] * w["cpu_us"] for w in mine) / requests
        each = cpu / len(samples)
        alone, within, callers = collections.Counter(), collections.Counter(), collections.defaultdict(collections.Counter)
        ended = 0
        for call, at, stack in samples:
            chain = [program.name(which) for which in program.chain(at, stack)]
            ended += not re.search(r"^_start$|^_spawn$|^__clone3$|^std::thread::run$|start_main", chain[-1])
            first = f"kernel: {CALLS.get(call, call)}" if call >= 0 else chain[0]
            alone[first] += 1
            callers[first][" < ".join(dict.fromkeys(chain[0 if call >= 0 else 1 :][:4]))] += 1
            within.update(set(chain))
        print(f"\n{kind}: {len(samples)} samples of {requests} requests, {cpu:,.1f} us each by the process's clock; for {100 * ended / len(samples):.0f}% the callers aren't known to the end\n")
        for name, count in alone.most_common(args.top):
            print(f"  {count * each:10.1f} us  {100 * count / len(samples):5.1f}%  {name}")
            for path, part in callers[name].most_common(2):
                if part * 25 > len(samples):
                    print(f"  {'':18}{part * each:10.1f} us  from {path[:170]}")
        print("\n  with everything they call:")
        for name, count in within.most_common(args.top):
            print(f"  {count * each:10.1f} us  {100 * count / len(samples):5.1f}%  {name[:150]}")


main()
