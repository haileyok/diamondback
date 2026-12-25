#!/usr/bin/env python3
"""How long a relay stays away that we have lost, and how often it is asked. In real time, so it takes as many minutes as it says.

    tools/rig/build.py --real store build
    tools/surface/relays.py [--binary PROGRAM] [--other PROGRAM] [--minutes 45] [SCENE..]

Runs the whole program on loopback, once for each scene and all at once, with a way out that ends here. Behind it is a relay that does as indigo's does (cmd/relay): it comes at once when it is asked, and
when the connection has ended it tries for 200 s. While it tries it takes a request and does nothing, and after that it comes only if somebody asks it.
--other: another program, such as the one from before an update, goes through the same scenes. What it does is shown beside, and nothing of it is checked.
"""

import argparse
import asyncio
import base64
import json
import os
import pathlib
import random
import shutil
import signal
import sys
import time

HERE = pathlib.Path(__file__).resolve().parent
sys.path[:0] = [str(HERE.parent / "rig/crash"), str(HERE.parent)]

import paths  # noqa: E402
from crawl import PATH, Person, Proxy  # noqa: E402
from server import Server, free_port  # noqa: E402

RIG = pathlib.Path(os.environ.get("RIG", paths.WORK / "rig/build"))
SCRATCH = pathlib.Path(os.environ.get("TMPDIR", RIG.parent / "tmp")) / "relays"
# What the program says of itself (crawlers.rt): so many minutes after it may have lost a relay, each with half of it on top at most. A bit more, as this machine may be slow.
WAITS = [1, 5, 10, 20, 40]
SLACK = 0.2


class Reader:
    """Somebody who has the firehose open."""

    def __init__(self, port, address):
        self.port, self.address = port, address
        self.writer = self.task = None

    async def open(self):
        try:
            reader, self.writer = await asyncio.open_connection("127.0.0.1", self.port)
            self.writer.write(
                f"GET /xrpc/com.atproto.sync.subscribeRepos HTTP/1.1\r\nHost: pds.test\r\nX-Forwarded-For: {self.address}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n"
                f"Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {base64.b64encode(os.urandom(16)).decode()}\r\n\r\n".encode()
            )
            head = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), 10)
        except (OSError, EOFError, TimeoutError):
            self.close()
            return False
        if b" 101 " not in head.split(b"\r\n")[0]:
            self.close()
            return False
        self.task = asyncio.create_task(self.read(reader))
        return True

    async def read(self, reader):
        """Until the connection ends. Answers pings, and throws the rest away."""
        try:
            while True:
                first, length = await reader.readexactly(2)
                if length > 125:
                    length = int.from_bytes(await reader.readexactly(2 if length == 126 else 8))
                data = await reader.readexactly(length)
                if first & 15 == 9:
                    self.writer.write(bytes([0x8A, 0x80 | len(data), 0, 0, 0, 0]) + data)
                elif first & 15 == 8:
                    return
        except (OSError, EOFError):
            pass
        finally:
            self.writer.close()

    def close(self):
        if self.writer:
            self.writer.close()


class Relay(Proxy):
    """The relay of one scene, behind the egress proxy that all of the server's questions go to."""

    def __init__(self, port, does):
        super().__init__()
        self.port, self.does = port, does
        self.began = time.monotonic()
        self.times, self.came = [], []
        self.reader = None
        self.gives_up = 0.0
        self.is_down = False

    def minutes(self):
        return (time.monotonic() - self.began) / 60

    async def serve(self, reader, writer):
        try:
            while True:
                start, *lines = (await reader.readuntil(b"\r\n\r\n")).decode("latin-1").split("\r\n")
                method, target, _ = start.split(" ")
                headers = {name.lower(): value.strip() for name, _, value in (line.partition(":") for line in lines if line)}
                body = await reader.readexactly(int(headers.get("content-length", 0)))
                head, text = "200 OK", b""
                if target.endswith(PATH):
                    self.times.append(self.minutes())
                    if self.is_down:
                        head = "502 Bad Gateway\r\nEgress-Error: connect-failure"
                    elif self.does == "refuses":
                        head = "400 Bad Request"
                    elif self.does != "promises" and not self.reads() and time.monotonic() >= self.gives_up:
                        asyncio.get_running_loop().create_task(self.come())
                else:
                    status, answer, more = self.answer(method, target, body)
                    head, text = f"{status} X\r\n{more}Content-Type: application/json", json.dumps(answer).encode()
                writer.write(f"HTTP/1.1 {head}\r\nContent-Length: {len(text)}\r\n\r\n".encode() + text)
        except (OSError, EOFError):
            pass
        finally:
            writer.close()

    def reads(self):
        return self.reader is not None and not self.reader.task.done()

    async def come(self):
        reader = Reader(self.port, "10.7.0.1")
        if not await reader.open():
            return False
        self.reader = reader
        self.came.append(self.minutes())
        if self.does == "leaves":
            await asyncio.sleep(5)
            reader.close()
            await reader.task
        return True

    def tries(self, seconds):
        """It takes requests and does nothing until then. Nobody can reach us before that, so its tries are in vain."""
        self.gives_up = time.monotonic() + seconds


class Scene:
    def __init__(self, binary, folder, does):
        self.port = free_port()
        self.folder = folder
        self.relay = Relay(self.port, does)
        self.binary = binary
        self.person = Person(self.port, 0)
        self.writing = None

    async def begin(self, before=None):
        """Somebody signs up, and that is the first event."""
        shutil.rmtree(self.folder, ignore_errors=True)
        self.folder.mkdir(parents=True)
        self.server = Server(self.binary, self.folder, self.port, await self.relay.start())
        self.server.environment["DIAMONDBACK_CRAWLERS"] = "https://relay.test"
        await self.start()
        if before:
            await before()
        self.relay.began = time.monotonic()
        await self.person.sign_up()

    async def start(self):
        assert await self.server.start() is not None, self.server.said()

    async def stop(self):
        self.person.client.close()
        self.server.signal(signal.SIGTERM)
        began = time.monotonic()
        code = await self.server.end()
        assert code == 0 and time.monotonic() - began < 5, (code, time.monotonic() - began)

    def writes(self, seconds=30):
        """From here on somebody writes that often."""

        async def work():
            while True:
                await asyncio.sleep(seconds)
                await self.person.write()

        self.writing = asyncio.create_task(work())

    async def until(self, minutes):
        await asyncio.sleep(max(0, minutes - self.relay.minutes()) * 60)

    async def end(self):
        if self.writing:
            self.writing.cancel()
        self.server.signal(signal.SIGKILL)
        await self.server.end()


def back(relay, since):
    """After how many minutes it came back."""
    return next((came - since for came in relay.came if came > since), None)


# Each scene gives when the relay was lost, or None if only the requests count, and in how many minutes it has to be back.


async def lost(scene, minutes, round_of_tries=21, writes=True):
    """(a) It takes the request and does nothing, as it is still trying. Then it gives up."""
    scene.relay.tries(round_of_tries)
    await scene.begin()
    if writes:
        scene.writes()
    await scene.until(minutes)
    return 0, 1.5


async def lost_quietly(scene, minutes):
    """The same, and nobody writes any more."""
    return await lost(scene, minutes, writes=False)


async def lost_early(scene, minutes):
    """The same, but it is asked at the beginning of its tries: 200 s are left."""
    await lost(scene, minutes, round_of_tries=200)
    return 0, 7.5


async def away(scene, minutes):
    """(b) It leaves in the first hour, is away for six minutes, and has forgotten us then."""
    await scene.begin()
    scene.writes()
    await scene.until(2)
    scene.relay.is_down = True
    scene.relay.reader.close()
    await scene.until(8)
    scene.relay.is_down = False
    await scene.until(minutes)
    # Asked 10 minutes after the beginning, and half as long again at most
    return 2, 13


async def leaves_late(scene, minutes):
    """The same, but it was here for longer than an hour, so the requests of the beginning are over. Nobody writes. Takes 75 minutes, whatever else is said."""
    await scene.begin()
    await scene.until(63)
    scene.relay.is_down = True
    scene.relay.reader.close()
    await scene.until(66)
    scene.relay.is_down = False
    await scene.until(75)
    return 63, 7.5


async def we_were_away(scene, minutes):
    """We are away for four minutes, it has given up, and nobody writes."""
    await scene.begin()
    await scene.until(2)
    await scene.stop()
    await scene.until(6)
    await scene.start()
    began = scene.relay.minutes()
    await scene.until(minutes)
    return began, 1.5


async def refuses(scene, minutes):
    """(c) It says no each time."""
    await scene.begin()
    scene.writes()
    await scene.until(minutes)


async def comes_and_leaves(scene, minutes):
    """(d) It stays for five seconds each time."""
    await scene.begin()
    scene.writes()
    await scene.until(minutes)


async def stranger_stays(scene, minutes):
    """(e) As (a), and somebody else has had the firehose open since before."""
    scene.relay.tries(21)
    stranger = Reader(scene.port, "10.8.0.1")

    async def first():
        assert await stranger.open()

    await scene.begin(first)
    scene.writes()
    await scene.until(minutes)
    assert not stranger.task.done()
    stranger.close()
    return 0, 1.5


async def strangers_come_and_leave(scene, minutes):
    """(f) Others connect and leave all the time, from 50 addresses. The relay says yes and never comes."""
    await scene.begin()
    scene.writes()
    count = 0
    while scene.relay.minutes() < minutes:
        stranger = Reader(scene.port, f"10.8.1.{count % 50}")
        if await stranger.open():
            count += 1
        await asyncio.sleep(0.1)
        stranger.close()
    assert count > minutes * 60, count


async def all_is_well(scene, minutes):
    """(g) It reads, and comes back by itself after each start. There is always something to read."""
    await scene.begin()
    scene.writes(5)
    for restart in (5, 9):
        await scene.until(restart)
        scene.writing.cancel()
        await scene.stop()
        await scene.start()
        await asyncio.sleep(10)
        assert await scene.relay.come()
        scene.writes(5)
    await scene.until(minutes)
    assert scene.relay.reads()


SCENES = {scene.__name__: scene for scene in (lost, lost_quietly, lost_early, away, leaves_late, we_were_away, refuses, comes_and_leaves, stranger_stays, strangers_come_and_leave, all_is_well)}
DOES = {"refuses": "refuses", "comes_and_leaves": "leaves", "strangers_come_and_leave": "promises"}


async def play(name, binary, folder, minutes):
    scene = Scene(binary, folder, DOES.get(name, "comes"))
    try:
        found = await SCENES[name](scene, minutes)
        back_after = back(scene.relay, found[0]) if found else None
        await scene.stop()
        return scene.relay.times, back_after, found[1] if found else None
    finally:
        await scene.end()


def expected_most(minutes):
    """So many requests at most without a start: the first, those that need no event, and one for an event in 20 minutes."""
    return 1 + sum(wait <= minutes for wait in WAITS) + int(minutes // 20)


async def main(args):
    names = args.scenes or list(SCENES)
    programs = [("this", args.binary)] + ([("other", args.other)] if args.other else [])
    print(f"{args.minutes} minutes from {time.strftime('%H:%M')} on", flush=True)
    found = await asyncio.gather(*(play(name, binary.resolve(), SCRATCH / label / name, args.minutes) for name in names for label, binary in programs), return_exceptions=True)
    found = dict(zip([(name, label) for name in names for label, _ in programs], found, strict=True))
    problems = []
    for name in names:
        print(f"\n{SCENES[name].__doc__}")
        for label, _ in programs:
            result = found[name, label]
            if isinstance(result, BaseException):
                print(f"  {label}: {result!r}")
                problems.append((name, label))
                continue
            times, after, most = result
            word = "" if most is None else "back after %.1f minutes, " % after if after is not None else f"not back in {args.minutes} minutes, "
            print(f"  {label}: {word}asked {len(times)} times: {' '.join('%.1f' % when for when in times)}")
            if label != "this":
                continue
            is_right = most is None or (after is not None and after <= most + SLACK)
            is_right &= all(later - one >= 0.99 for one, later in zip(times, times[1:], strict=False))
            is_right &= all(sum(one <= when < one + 60 for when in times) <= 8 for one in times)
            is_right &= len(times) <= expected_most(args.minutes) + 4 * (name in ("leaves_late", "we_were_away", "all_is_well"))
            print("  ok" if is_right else "  FAIL")
            if not is_right:
                problems.append((name, label))
    if problems:
        sys.exit(f"{len(problems)} failed: {problems}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=pathlib.Path, default=RIG / "target/debug/diamondback", help="the server (default: the rig's build)")
    parser.add_argument("--other", type=pathlib.Path)
    parser.add_argument("--minutes", type=float, default=45)
    parser.add_argument("scenes", nargs="*", metavar="SCENE", help=", ".join(SCENES))
    random.seed()
    asyncio.run(main(parser.parse_args()))
