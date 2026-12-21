#!/usr/bin/env python3
"""Readers of the firehose that the end of the log catches up with. None may miss an event without being told.

    tools/rig/build.py --real store build
    tools/rig/crash/plants.py short               # gives consumers the events of 10 seconds
    tools/rig/crash/behind.py [--binary PATH]     # takes 80 seconds
    tools/rig/crash/behind.py --binary .../plants/small --keeps 60 --seconds 200

One account writes big records all the time, and one reader gets every event as it comes. The others read too slowly, or read everything and then stop
for longer than events are kept, but for the short ones not as long as http lets a WebSocket take nothing, which is 30 s. A stream may end with ConsumerTooSlow, or with nothing. What it may not do is go on behind events that it didn't have.
Then the server is killed and started again, and a reader from cursor 0 shows whether old events that were gone are back. That is no fault, but
crash.py has to know. The exit status is 1 if a stream had a gap in it.
"""

import argparse
import asyncio
import os
import pathlib
import random
import shutil
import signal
import sys
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2]))
import paths  # noqa: E402
from server import Server, free_port
from wire import Client, Frame, World, consume

RIG = pathlib.Path(os.environ.get("RIG", paths.WORK / "rig/build"))
SCRATCH = pathlib.Path(os.environ.get("TMPDIR", RIG.parent / "tmp")) / "behind"


class Reader:
    def __init__(self, name, cursor=0, pause=0):
        self.name, self.cursor, self.pause = name, cursor, pause
        self.seen, self.times, self.errors = [], [], []
        self.began = self.ended = None

    def saw(self, payload):
        frame = Frame(payload)
        self.began = self.began or time.time()
        if frame.seq is None:
            self.errors.append(frame.error.get("error") or frame.error.get("name"))
        else:
            self.seen.append(frame.seq)
            self.times.append(frame.time)

    async def run(self, port, after=0):
        await asyncio.sleep(after)
        await consume(port, self.cursor, self.saw, self.pause)
        self.ended = time.time()

    def gaps(self, all_):
        """After which event of its own, and how many it didn't get."""
        places = {seq: i for i, seq in enumerate(all_)}
        return [(i, places[b] - places[a] - 1) for i, (a, b) in enumerate(zip(self.seen, self.seen[1:])) if places[b] - places[a] > 1]


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", default=str(RIG.parent / "plants/short"))
    parser.add_argument("--keeps", type=float, default=10, help="the events of how many seconds this build gives to consumers")
    parser.add_argument("--seconds", type=float, default=75)
    parser.add_argument("--size", type=int, default=200_000)
    parser.add_argument("--per-second", type=float, default=5)
    args = parser.parse_args()
    shutil.rmtree(SCRATCH, ignore_errors=True)
    SCRATCH.mkdir(parents=True)
    world = World(random.Random(1))
    server = Server(args.binary, SCRATCH, free_port(), await world.start())
    if await server.start() is None:
        sys.exit(f"the server doesn't start: {server.said()}")
    client = Client(server.port, "10.0.0.1")
    me = (await client.post("com.atproto.server.createAccount", {"handle": "alice.pds.test", "email": "a@mail.test", "password": "pw"})).json()

    async def write():
        number = 0
        while True:
            # The same keys again and again, so that the account stays small.
            record = {"n": number, "text": random.randbytes(args.size // 2).hex()}
            answer = await client.post("com.atproto.repo.putRecord", {"repo": me["did"], "collection": "com.example.crash.note", "rkey": f"k{number % 20}", "record": record}, me["accessJwt"])
            assert answer.status == 200, answer.body
            number += 1
            await asyncio.sleep(random.expovariate(args.per_second))

    def stops(when, how_long):
        """Reads at once, and doesn't for a while from this time on."""
        began, is_over = time.monotonic(), False

        def pause():
            nonlocal is_over
            if is_over or time.monotonic() - began < when:
                return 0
            is_over = True
            return how_long

        return pause

    everything = Reader("everything")
    slow = [(args.keeps * after, pause) for after, pause in ((0.5, 0.3), (0.8, 0.4), (0.9, 0.7), (0.95, 1.5))]
    # Events are forgotten a sixth of that later than consumers may ask for them.
    stopping = [(args.keeps * when, args.keeps / 6 * 7 + more) for when, more in ((0.2, 5), (0.5, 7), (1, 9), (1.5, 11), (2, 13), (2.5, 15))]
    readers = [Reader(f"from 0 after {after:.0f} s, {1 / pause:.1f} events a second", 0, pause) for after, pause in slow]
    readers += [Reader(f"stops after {when:.0f} s for {long:.0f} s", 0, stops(when, long)) for when, long in stopping]
    starts = [after for after, _ in slow] + [0] * len(stopping)
    tasks = [asyncio.create_task(write()), asyncio.create_task(everything.run(server.port))]
    tasks += [asyncio.create_task(reader.run(server.port, after)) for reader, after in zip(readers, starts)]
    await asyncio.sleep(args.seconds)
    tasks[0].cancel()
    await asyncio.sleep(1)

    late = Reader("from 0 just before the kill")
    task = asyncio.create_task(late.run(server.port))
    await asyncio.sleep(2)
    server.signal(signal.SIGKILL)
    await server.end()
    assert await server.start() is not None, server.said()
    again = Reader("from 0 after the restart")
    tasks.append(asyncio.create_task(again.run(server.port)))
    await asyncio.sleep(1)
    for one in [task, *tasks]:
        one.cancel()
    is_bad = False
    for reader in readers + [late]:
        gaps = reader.gaps(everything.seen)
        first = everything.seen.index(reader.seen[0]) if reader.seen else "none"
        end = "at the kill" if reader.ended is None or reader.ended > late.began else f"{reader.ended - reader.began:.0f} s after its first event"
        print(f"{reader.name}: {len(reader.seen)} of {len(everything.seen)} events from number {first} on, told {reader.errors}, ended {end}, gaps (after which, how many): {gaps}")
        is_bad |= bool(gaps)

    old, new = everything.seen.index(late.seen[0]), everything.seen.index(again.seen[0])
    print(f"before the kill the oldest event for cursor 0 was number {old}, {late.began - late.times[0]:.3f} s old, and after the restart number {new}, {again.began - again.times[0]:.3f} s old")
    if new < old:
        print(f"so {old - new} were back. When the reader before the kill began, the last of them was {late.began - again.times[old - new - 1]:.3f} s old")
    print(f"the events after the restart are those from before: {again.seen == everything.seen[new:]}")
    server.signal(signal.SIGKILL)
    await server.end()
    sys.exit(1 if is_bad else 0)


if __name__ == "__main__":
    asyncio.run(main())
