#!/usr/bin/env python3
"""Whom the program asks to crawl it, when, and that nothing waits for the answers.

    tools/rig/build.py --real store build
    tools/surface/crawl.py [--binary PROGRAM]

Runs the whole program on loopback, with a way out that ends here: this plays the egress proxy, and behind it the PLC directory and the relays, whose names can't exist.
One refuses the request, one can't be found, one never says a word, neither while people write nor at the end of the program, and one takes it. How long a relay stays away that we have lost says
relays.py.
"""

import argparse
import asyncio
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
from server import Server, free_port  # noqa: E402
from wire import Client, World  # noqa: E402

RIG = pathlib.Path(os.environ.get("RIG", paths.WORK / "rig/build"))
SCRATCH = pathlib.Path(os.environ.get("TMPDIR", RIG.parent / "tmp")) / "crawl"
RELAYS = [f"https://{name}.test" for name in ("refuses", "missing", "silent", "takes")]
PATH = "/xrpc/com.atproto.sync.requestCrawl"
# How long the server waits for a relay, in seconds.
PATIENCE = 30
WHY = {
    "takes": None,
    "refuses": 'it answered 400: "{\\"error\\":\\"HostBanned\\"}"',
    "missing": "the egress proxy says no-such-name",
    "silent": "no answer came (Timeout)",
}
problems = []


def check(what, found, expected):
    print("ok  " if found == expected else "FAIL", what, "" if found == expected else f"{found!r} instead of {expected!r}")
    if found != expected:
        problems.append(what)


class Proxy(World):
    """Keeps each request to a relay, with its fields and when it came. All others go to World's directory."""

    def __init__(self):
        super().__init__(random.Random("crawl"))
        self.asked = []

    async def serve(self, reader, writer):
        try:
            while True:
                start, *lines = (await reader.readuntil(b"\r\n\r\n")).decode("latin-1").split("\r\n")
                method, target, _ = start.split(" ")
                headers = {name.lower(): value.strip() for name, _, value in (line.partition(":") for line in lines if line)}
                body = await reader.readexactly(int(headers.get("content-length", 0)))
                if target.endswith(PATH):
                    self.asked.append((time.monotonic(), method, target, headers, body))
                    name = target.removeprefix("https://").split(".")[0]
                    if name == "silent":
                        # Until the server goes
                        await reader.read()
                        return
                    head, text = {
                        "takes": ("200 OK", b""),
                        "refuses": ("400 Bad Request", b'{"error":"HostBanned"}'),
                        "missing": ("502 Bad Gateway\r\nEgress-Error: no-such-name", b"it doesn't exist"),
                    }[name]
                else:
                    status, answer, more = self.answer(method, target, body)
                    head, text = f"{status} X\r\n{more}Content-Type: application/json", json.dumps(answer).encode()
                writer.write(f"HTTP/1.1 {head}\r\nContent-Length: {len(text)}\r\n\r\n".encode() + text)
        except (OSError, EOFError):
            pass
        finally:
            writer.close()

    def relays(self):
        """Who was asked since the last call."""
        found, self.asked = [target for _, _, target, _, _ in self.asked], []
        return sorted(found)


class Person:
    def __init__(self, port, number):
        self.client, self.name, self.token = Client(port, f"10.6.0.{number + 1}"), f"user{number}", None

    async def sign_up(self):
        body = {"handle": f"{self.name}.pds.test", "email": f"{self.name}@example.com", "password": "a password"}
        answer = await self.client.post("com.atproto.server.createAccount", body)
        assert answer.status == 200, (answer.status, answer.body)
        self.did, self.token = answer.json()["did"], answer.json()["accessJwt"]

    async def write(self):
        """Seconds until the answer."""
        began = time.monotonic()
        record = {"repo": self.did, "collection": "com.example.a", "record": {"$type": "com.example.a"}}
        answer = await self.client.post("com.atproto.repo.createRecord", record, self.token)
        assert answer.status == 200, (answer.status, answer.body)
        return time.monotonic() - began

    async def writes(self, seconds):
        took, end = [], time.monotonic() + seconds
        while time.monotonic() < end:
            took.append(await self.write())
        return took


async def until(what, is_so, seconds=20):
    end = time.monotonic() + seconds
    while not is_so():
        if time.monotonic() > end:
            return check(what, "never", "soon")
        await asyncio.sleep(0.02)
    check(what, True, True)


def why(line):
    """The relay's name and what the log says of it."""
    who, _, rest = line.partition(" didn't take our request to crawl us: ")
    return who, rest


async def main(binary):
    shutil.rmtree(SCRATCH, ignore_errors=True)
    SCRATCH.mkdir(parents=True)
    proxy = Proxy()
    server = Server(binary, SCRATCH, free_port(), await proxy.start())
    people = [Person(server.port, number) for number in range(4)]
    log = []

    def said():
        log.extend(line for line in server.said() if "there is no AppView" not in line)
        return log

    async def start():
        log.clear()
        assert await server.start() is not None, server.said()

    async def end():
        for person in people:
            person.client.close()
        server.signal(signal.SIGTERM)
        began = time.monotonic()
        code = await server.end()
        return code, time.monotonic() - began

    try:
        # Without the setting. The accounts' events are some, and the records' too.
        await start()
        for person in people:
            await person.sign_up()
        await asyncio.gather(*(person.writes(1) for person in people))
        await asyncio.sleep(1)
        check("without the setting nobody is asked", (proxy.relays(), dict(proxy.others)), ([], {}))
        check("and the log says nothing", said(), [])
        check("and it ends well", (await end())[0], 0)

        server.environment["DIAMONDBACK_CRAWLERS"] = ",".join(RELAYS)
        await start()
        await asyncio.sleep(1)
        check("a start alone asks nobody", proxy.relays(), [])
        check("and the log says who will be asked", said(), [f"diamondback: relays are asked to crawl pds.test: {', '.join(RELAYS)} (DIAMONDBACK_CRAWLERS)"])
        log.clear()

        took = await people[0].write()
        await until("a write has the relays asked", lambda: len(proxy.asked) == 4)
        check("a write waits for nobody", took < 5, True)
        times = [when for when, *_ in proxy.asked]
        check("all are asked at once", times[3] - times[0] < 2, True)
        fields = {"content-type": "application/json", "egress-timeout-ms": str(PATIENCE * 1000), "egress-max-body": "65536", "egress-redirects": "0"}
        for _, method, target, headers, body in proxy.asked:
            found = method, {name: headers.get(name) for name in fields}, "authorization" in headers, body
            check(f"what {target} gets", found, ("POST", fields, False, b'{"hostname":"pds.test"}'))
        check("who is asked", proxy.relays(), sorted(relay + PATH for relay in RELAYS))
        answered = times[3]

        # Many events while one of them is silent, and after the others have said no
        took = [one for some in await asyncio.gather(*(person.writes(3) for person in people)) for one in some]
        check("many write while a relay is silent", len(took) > 40 and max(took) < 5, True)
        print(f"     {len(took)} writes, {sum(took) / len(took) * 1000:.1f} ms each, the longest {max(took) * 1000:.0f} ms")
        failed = {relay: WHY[relay.removeprefix("https://").split(".")[0]] for relay in RELAYS}
        del failed["https://takes.test"]
        at_once = {relay: text for relay, text in failed.items() if "silent" not in relay}
        check("one line in the log for each failure", (len(said()), dict(map(why, log))), (2, at_once))
        await until("the silent one is given up", lambda: len(said()) > 2, PATIENCE + 10)
        # The proxy keeps the time, and the server waits 2 s more, as this proxy doesn't.
        check("after its time", PATIENCE <= time.monotonic() - answered < PATIENCE + 6, True)
        check("with its own line", (len(log), dict(map(why, log))), (3, failed))
        await asyncio.gather(*(person.writes(1) for person in people))
        await asyncio.sleep(1)
        check("nobody is asked again soon", (proxy.relays(), len(said())), ([], 3))
        check("it ends well", (await end())[0], 0)

        # The next process knows when they were asked.
        await start()
        await asyncio.gather(*(person.writes(1) for person in people))
        check("the first event after a start has nobody asked who was asked just before", (proxy.relays(), len(said())), ([], 1))
        check("it ends well", (await end())[0], 0)

        # Another server with these relays. It ends while one of them is silent.
        server.folder = SCRATCH / "another"
        server.folder.mkdir()
        server.environment["DIAMONDBACK_DATA"] = str(server.folder / "data")
        await start()
        await Person(server.port, 9).sign_up()
        await until("a new server has them asked", lambda: len(proxy.asked) == 4)
        await until("and two say no", lambda: len(said()) == 3)
        code, seconds = await end()
        check("the end waits for no relay", (code, seconds < 3), (0, True))
        print(f"     {seconds:.2f} s")
        check("and says so", said()[3:], ["https://silent.test didn't take our request to crawl us: no answer came (Stopped)"])
        proxy.relays()

        # Nobody at all behind the way out
        server.folder, others = SCRATCH, [f"https://{name}.test" for name in ("one", "two", "three", "four")]
        server.environment |= {"DIAMONDBACK_DATA": str(SCRATCH / "data"), "DIAMONDBACK_EGRESS": f"127.0.0.1:{free_port()}", "DIAMONDBACK_CRAWLERS": ",".join(others)}
        await start()
        took = await asyncio.gather(*(person.write() for person in people[1:]))
        check("writes go on without an egress proxy", max(took) < 5, True)
        await until("and the log says that there is none", lambda: len(said()) == 5)
        check("once for each relay", dict(map(why, log[1:])), dict.fromkeys(others, "the egress proxy can't be reached"))
        check("nobody was asked", proxy.relays(), [])
        check("it ends well once more", (await end())[0], 0)
    finally:
        server.signal(signal.SIGKILL)
        await server.end()
    if problems:
        sys.exit(f"{len(problems)} of the checks failed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=pathlib.Path, default=RIG / "target/debug/diamondback", help="the server (default: the rig's build)")
    asyncio.run(main(parser.parse_args().binary.resolve()))
