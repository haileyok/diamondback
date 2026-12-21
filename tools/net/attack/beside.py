#!/usr/bin/env python3
"""How long does /xrpc/_health take beside 900 other connections, in one build and in another?

    CPUS=0-3 TIME=1800 tools/net/attack/boxed.sh ONE OTHER tools/net/attack/beside.py tools/net/attack/twins.py -- python3 ./beside.py ONE OTHER [ROUNDS]

A round is what twins.py does once at its end: 900 connections come, one after the other, and then somebody asks for /_health, `first` right after them and five
times more (`later`) once they have been there for 0.2 s. The builds take turns, so whatever else the machine does hits both. The 900 do nothing (idle), send half
of a head, start an upload and stop, ask for a repository and read nothing of it, or a quarter does each (mixed, the only one that has ROUNDS rounds, 200; the
others have a fifth of that). `nobody` is without the 900. At last each build is started afresh a few times, for the first crowd of its life: the kernel's table of
its descriptors grows then, 64 to 1024 in some steps, and with several threads each step takes the kernel some 10 ms or more, inside of accept4 (288).

For each it prints the median, the 99th percentile and the longest, in ms, and the CPU time that the server took from the first of the 900 up to the first answer.
For the slowest three it says what each of the server's threads did in the meantime: how long it ran, how long it was ready but had no CPU, and in which system
calls it was seen (their numbers, `run` for none), about once in a ms, from the request on up to its answer."""

import collections
import glob
import itertools
import os
import shutil
import socket
import struct
import sys
import threading
import time

import twins

KINDS = ["mixed", "nobody", "idle", "half a head", "uploads", "repositories"]


def threads(twin):
    """Of each thread: its name, and the ms that it ran and that it waited for a CPU."""
    found = {}
    for task in glob.glob(f"/proc/{twin.process.pid}/task/*"):
        try:
            ran, waited, _ = open(task + "/schedstat").read().split()
            found[task.rsplit("/", 1)[1]] = (open(task + "/comm").read().strip(), int(ran) / 1e6, int(waited) / 1e6)
        except OSError:
            pass
    return found


def between(before, after, seen={}):
    out = {}
    for number, (name, ran, waited) in after.items():
        _, ran_before, waited_before = before.get(number, (name, 0, 0))
        if ran - ran_before > 0.05 or waited - waited_before > 0.05:
            out[f"{name}/{number}"] = (round(ran - ran_before, 1), round(waited - waited_before, 1), seen.get(number, ""))
    return out


class Watch(threading.Thread):
    """Notes what each thread is at, until it is told to stop."""

    def __init__(self, twin):
        super().__init__(daemon=True)
        self.tasks, self.seen, self.stops = glob.glob(f"/proc/{twin.process.pid}/task/*"), collections.defaultdict(list), False
        self.start()

    def run(self):
        while not self.stops:
            for task in self.tasks:
                try:
                    what = open(task + "/syscall").read().split()[0]
                except OSError as error:
                    what = str(error.errno)
                self.seen[task.rsplit("/", 1)[1]].append("run" if what == "running" else what)
            time.sleep(0.0005)

    def says(self):
        """Of threads that weren't in one and the same call all the time."""
        self.stops = True
        self.join()
        return {number: " ".join(f"{len(list(them))}x{what}" for what, them in itertools.groupby(seen)) for number, seen in self.seen.items() if len(set(seen)) > 1}


def ask(twin):
    begin = time.monotonic()
    twin.call("GET", "_health")
    return (time.monotonic() - begin) * 1000


def one_round(twin, kind):
    did, token = twin.did.encode(), twin.token.encode()
    sent = [b"", b"GET /xrpc/_hea",
        b"POST /xrpc/com.atproto.repo.uploadBlob HTTP/1.1\r\nHost: a\r\nContent-Length: 900000\r\nAuthorization: Bearer " + token + b"\r\n\r\nabc",
        b"GET /xrpc/com.atproto.sync.getRepo?did=" + did + b" HTTP/1.1\r\nHost: a\r\n\r\n"]  # fmt: skip
    descriptors, start, kept = twin.descriptors(), threads(twin), []
    for number in range(0 if kind == "nobody" else 900):
        stream = twin.connect()
        stream.sendall(sent[number % 4 if kind == "mixed" else KINDS.index(kind) - 2])
        kept.append(stream)
    before, watch = threads(twin), Watch(twin)
    first = ask(twin)
    after, seen = threads(twin), watch.says()
    time.sleep(0.2)
    later = [ask(twin) for _ in range(5)]
    for number, stream in enumerate(kept):
        if number % 3 == 0:
            stream.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
        stream.close()
    for _ in range(2000):
        if twin.descriptors() <= descriptors:
            break
        time.sleep(0.005)
    return first, later, sum(it[0] for it in between(start, after).values()), between(before, after, seen)


def table(twin):
    """How many descriptors the kernel has room for now."""
    with open(f"/proc/{twin.process.pid}/status") as file:
        return next(int(line.split()[1]) for line in file if line.startswith("FDSize"))


def fresh(name, port, egress):
    """A server's first crowd, and its second: ms up to the first answer, and the table's size before and after."""
    shutil.rmtree(f"/box/{name}-data", ignore_errors=True)
    for path in glob.glob(f"/box/{name}-*[YDT]"):
        os.unlink(path)
    twin = twins.Twin(name, port, egress)
    twin.fill()
    out = []
    for _ in range(2):
        size = table(twin)
        out.append(f"{one_round(twin, 'mixed')[0]:.1f} ms ({size} -> {table(twin)})")
    twin.process.terminate()
    twin.process.wait()
    return ", then ".join(out)


def spread(them):
    them = sorted(them)
    return f"{them[len(them) // 2]:7.2f} {them[min(len(them) * 99 // 100, len(them) - 1)]:8.2f} {them[-1]:8.2f}"


def main():
    names, rounds = sys.argv[1:3], int((sys.argv + ["200"])[3])
    listener = socket.create_server(("127.0.0.1", 0), backlog=512)
    threading.Thread(target=twins.outside, args=(listener,), daemon=True).start()
    both = [twins.Twin(name, 25831 + number, listener.getsockname()[1]) for number, name in enumerate(names)]
    for twin in both:
        twin.fill()
    print(f"{'':32}first: median, 99 %, longest | later: median, 99 %, longest | CPU ms up to the first answer: median, longest")
    for kind in KINDS:
        seen = {twin.name: [] for twin in both}
        for _ in range(rounds if kind == "mixed" else max(rounds // 5, 1)):
            for twin in both:
                seen[twin.name].append(one_round(twin, kind))
        for name, them in seen.items():
            spent = sorted(it[2] for it in them)
            print(f"{kind:14}{name:10}{len(them):6}  {spread([it[0] for it in them])}  | {spread([ms for it in them for ms in it[1]])}  | {spent[len(spent) // 2]:7.1f} {spent[-1]:7.1f}")
            for number in sorted(range(len(them)), key=lambda it: -them[it][0])[:3] if kind == "mixed" else []:
                first, _, _, by_thread = them[number]
                print(f"    {first:7.2f} ms in round {number}: " + "; ".join(f"{thread} ran {ran}, waited {waited}: {seen}" for thread, (ran, waited, seen) in by_thread.items())[:1500])
        sys.stdout.flush()
    if not all(twin.is_there() for twin in both):
        sys.exit("a server is gone")
    for twin in both:
        twin.process.terminate()
        if twin.process.wait() != 0:
            sys.exit(f"{twin.name} ended with {twin.process.returncode}")
    for number in range(max(rounds // 50, 1)):
        for name in names:
            print(f"started afresh  {name:10}{fresh(name, 25841 + number, listener.getsockname()[1])}", flush=True)


if __name__ == "__main__":
    main()
