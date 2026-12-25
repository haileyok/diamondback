#!/usr/bin/env python3
"""What somebody could do to the relays' thread, and what a restart, a kill and another program do to its row. With the whole program and the real store, on loopback.

    tools/surface/relays_attacks.py PROGRAM --older OLD
"""

import argparse
import asyncio
import contextlib
import json
import os
import pathlib
import random
import signal
import subprocess
import sys
import time

from crawl import PATH, Person, Proxy
from relays import RIG, Reader
from server import Server, free_port
from wire import NoAnswer

SCRATCH = pathlib.Path(os.environ.get("TMPDIR", RIG.parent / "tmp")) / "relays-attacks"
# Seconds that a start, a write and a request may take on a busy machine.
SLOW = 10
wrong = []


def held(what, is_so, more=""):
    print("held " if is_so else "WRONG", what, more, flush=True)
    if not is_so:
        wrong.append(what)


class Relays(Proxy):
    """Any number of relays. Each comes if it is asked, but for those that hang or are elsewhere."""

    def __init__(self):
        super().__init__()
        self.times, self.does, self.port, self.readers, self.on = [], {}, 0, {}, None

    async def serve(self, reader, writer):
        try:
            while True:
                start, *lines = (await reader.readuntil(b"\r\n\r\n")).decode("latin-1").split("\r\n")
                method, target, _ = start.split(" ")
                headers = {name.lower(): value.strip() for name, _, value in (line.partition(":") for line in lines if line)}
                body = await reader.readexactly(int(headers.get("content-length", 0)))
                if target.endswith(PATH):
                    name = target.removeprefix("https://").split(".")[0]
                    self.times.append((name, time.monotonic()))
                    if self.on:
                        self.on(name)
                    if self.does.get(name) == "hangs":
                        await reader.read()
                        return
                    text = b""
                    if self.does.get(name) == "comes" and name not in self.readers:
                        self.readers[name] = one = Reader(self.port, f"10.7.0.{ord(name)}")
                        await one.open()
                else:
                    _, answer, _ = self.answer(method, target, body)
                    text = json.dumps(answer).encode()
                writer.write(f"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {len(text)}\r\n\r\n".encode() + text)
        except (OSError, EOFError):
            pass
        finally:
            writer.close()

    def of(self, name, since=0):
        return [when for one, when in self.times if one == name and when >= since]


async def town(name, program, relays):
    proxy = Relays()
    folder = SCRATCH / name
    subprocess.run(["rm", "-rf", folder], check=True)
    folder.mkdir(parents=True)
    server = Server(program, folder, free_port(), await proxy.start())
    proxy.port = server.port
    server.environment["DIAMONDBACK_CRAWLERS"] = ",".join(f"https://{one}.test" for one in relays)
    assert await server.start() is not None, server.said()
    person = Person(server.port, 0)
    return proxy, server, person


async def stops(server, person):
    person.client.close()
    server.signal(signal.SIGTERM)
    began = time.monotonic()
    return await server.end(), time.monotonic() - began


async def several(program, _):
    """Five, of which two hang, one is named twice, and the server is stopped while it waits."""
    proxy, server, person = await town("several", program, ["a", "b", "b", "c", "d", "e"])
    proxy.does = {"a": "hangs", "b": "comes", "c": "comes", "d": "hangs", "e": "comes"}
    began = time.monotonic()
    await person.sign_up()
    await asyncio.sleep(5)
    found = sorted((name, round(when - began)) for name, when in proxy.times)
    held("nobody waits for one that hangs, and nobody is asked twice", found == [(name, 0) for name in "abcde"], found)
    code, took = await stops(server, person)
    held("it stops at once meanwhile", code == 0 and took < 3, (code, round(took, 2)))
    said = [line for line in server.said() if "crawl" in line and "relays are asked" not in line and "(Stopped)" not in line]
    held("and says nothing of a relay that refuses", said == [], said)


async def kills(program, _):
    """It is killed some milliseconds around each request, and starts again at once, with an event."""
    proxy, server, person = await town("kills", program, ["a"])
    chance, began = random.Random(3), time.monotonic()
    loop = asyncio.get_running_loop()
    proxy.on = lambda _: loop.call_later(chance.choice([0, 0.001, 0.005, 0.05]), server.signal, signal.SIGKILL)
    with contextlib.suppress(NoAnswer, OSError):
        await person.sign_up()
    starts = 0
    while time.monotonic() - began < 330:
        if server.process.returncode is not None:
            starts += 1
            person.client.close()
            assert await server.start() is not None
            other = Person(server.port, starts)
            other.name = f"user{starts}"
            with contextlib.suppress(NoAnswer, OSError, AssertionError):
                await other.sign_up()
            other.client.close()
        await asyncio.sleep(0.05)
    times = proxy.of("a")
    gaps = [round(two - one, 1) for one, two in zip(times, times[1:], strict=False)]
    held("never two within a minute, however it is killed", min(gaps, default=99) >= 59.9, (len(times), gaps, f"{starts} starts"))
    server.signal(signal.SIGKILL)
    await server.end()


async def strangers(program, _):
    """1,000 at once hold the firehose open from many addresses, and others come and go as fast as they can. People write meanwhile."""
    proxy, server, person = await town("strangers", program, ["a", "b", "c", "d", "e"])
    proxy.does = {name: "comes" for name in "abc"}
    await person.sign_up()
    await person.writes(2)
    alone = sorted(await person.writes(5))
    crowd = [Reader(server.port, f"10.9.{number // 200}.{number % 200}") for number in range(1000)]
    opened = sum(await asyncio.gather(*(one.open() for one in crowd)))
    beside = sorted(await person.writes(5))
    over, count = time.monotonic() + 60, [0]

    async def churn(place):
        while time.monotonic() < over:
            one = Reader(server.port, f"10.10.{place}.{count[0] % 250}")
            if await one.open():
                count[0] += 1
            one.close()

    began = time.monotonic()
    tasks = [asyncio.create_task(churn(place)) for place in range(16)]
    churned = sorted(await person.writes(20))
    await asyncio.gather(*tasks)

    def ms(times):
        return f"{times[len(times) // 2] * 1000:.1f}/{times[len(times) * 99 // 100] * 1000:.1f}"

    print(f"      a write, middle and 99 of 100, ms: alone {ms(alone)}, beside {opened} readers {ms(beside)}, while {count[0]} came and left in a minute {ms(churned)}")
    most = max(len([when for when in proxy.of(name)]) for name in "abcde")
    held("nobody has us ask more", most <= 3, {name: len(proxy.of(name)) for name in "abcde"})
    memory = int(next(line for line in pathlib.Path(f"/proc/{server.process.pid}/status").read_text().splitlines() if line.startswith("VmRSS")).split()[1]) // 1024
    lines = server.said()
    held("the log says nothing of it", len(lines) < 20, (len(lines), f"{memory} MB, {time.monotonic() - began:.0f} s"))
    for one in crowd:
        one.close()
    code, took = await stops(server, person)
    held("it stops", code == 0 and took < 5, (code, round(took, 1)))


async def trips(program, older):
    """An older program in between, a renumbering, a relay that is taken out and one that is new."""
    proxy, server, person = await town("trips", program, ["a"])
    proxy.does = {"a": "comes", "b": "comes"}
    await person.sign_up()
    await asyncio.sleep(1)

    async def life(what, binary, expected, seconds, **settings):
        one = proxy.readers.pop("a", None)
        code, _ = await stops(server, person)
        assert code == 0, what
        if one:
            one.close()
        server.binary = binary
        server.environment |= {f"DIAMONDBACK_{name}": value for name, value in settings.items()}
        # From before the start: after a restore the server has events of its own, which may have relays asked before anybody writes.
        began = time.monotonic()
        assert await server.start() is not None, server.said()
        await person.write()
        await asyncio.sleep(seconds)
        found = [(name, round(when - began, 1)) for name, when in proxy.times if when > began]
        held(what, expected(found), found)

    def soon(found):
        """At the event of the new process, but a minute after the last time. A second one, if there is time for it, is a minute after that."""
        whens = [when for _, when in found]
        return bool(found) and {name for name, _ in found} == {"a"} and whens[0] <= 60 + SLOW and all(later - one >= 59.8 for one, later in zip(whens, whens[1:], strict=False))

    def at_once(found, name):
        return any(one == name and when <= SLOW for one, when in found)

    await life("a start has it asked when the minute is over", program, soon, 62)
    await life("the older one asks at its first event", older, lambda found: len(found) == 1 and at_once(found, "a"), 3)
    await life("and this one goes on, though it knows nothing of that", program, soon, 62)
    ran = None

    async def renumber():
        nonlocal ran
        await stops(server, person)
        ran = subprocess.run([program, "renumber", "--without-looking", str(server.folder / "data")], env=server.environment, capture_output=True, text=True, timeout=60)  # noqa: ASYNC221
        assert await server.start() is not None

    await renumber()
    held("a renumbering", ran.returncode == 0, ran.stderr[-200:] if ran.returncode else "")
    answer = await person.client.post("com.atproto.server.createSession", {"identifier": person.did, "password": "a password"})
    person.token = answer.json()["accessJwt"]
    await life("after it, too, and with another relay, which is asked at once", program, lambda found: at_once(found, "b") and soon([one for one in found if one[0] == "a"]), 62, CRAWLERS="https://a.test,https://b.test")
    await life("nobody in the settings", program, lambda found: found == [], 5, CRAWLERS="")
    await life("and one again: the row has kept it", program, soon, 62, CRAWLERS="https://a.test")
    said = [line for line in server.said() if "relays were asked" in line]
    held("the row could always be read", said == [], said)
    server.signal(signal.SIGKILL)
    await server.end()


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("program", type=pathlib.Path)
    parser.add_argument("--older", type=pathlib.Path, required=True)
    parser.add_argument("scenes", nargs="*")
    args = parser.parse_args()
    for scene in (several, strangers, trips, kills):
        if not args.scenes or scene.__name__ in args.scenes:
            print(f"---- {scene.__name__}: {scene.__doc__}", flush=True)
            await scene(args.program.resolve(), args.older.resolve())
    print(f"{len(wrong)} wrong")
    sys.exit(1 if wrong else 0)


if __name__ == "__main__":
    asyncio.run(main())
