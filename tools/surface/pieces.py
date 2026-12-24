#!/usr/bin/env python3
"""A repository whose file comes in several requests, past a proxy that lets no large one through, with the real program and the real store, and kills all along.

    tools/rig/build.py --real store build
    tools/surface/pieces.py [--binary PATH] [--folder PATH]

Alice's file is larger than what the proxy in front of the server takes at once, so importRepo has to come in pieces (draft-ietf-httpbis-resumable-upload). The server is killed again and again while they come,
and then while the file is imported. What it once said is here has to be here after each kill, and never more than was sent. Until the last piece is here there is the old repository, which is empty, and
after a kill during the import there is that or the new one, whole and signed. The client only asks how much is here and goes on from there. Bob's line breaks off again and again. Carol gives a
request up that still hangs, and the next one ends it. And a server that is told to end doesn't wait for a piece.
The exit status is 1 if something was wrong, or if there were more or fewer checks than CHECKS.
"""

import argparse
import asyncio
import pathlib
import random
import signal
import sys
import time

import move
from move import CAR, NOTE, RIG, SCRATCH, I, Move, Place, R, S, Y, encode, file_of, note, verify

CHECKS = 81
PIECE = "application/partial-upload"
KILLS, LATE_KILLS, BREAKS = 16, 10, 20
# The proxy takes no body that is longer.
MOST = 8_000_000


class Proxy:
    """In front of the server. One request for each connection."""

    def __init__(self):
        self.to, self.pace = None, 60_000_000
        # After so many bytes of the next body the line breaks. And how many bytes went through in all.
        self.breaks, self.passed = None, 0

    async def start(self):
        server = await asyncio.start_server(self.serve, "127.0.0.1", 0, limit=1 << 20)
        self.port = server.sockets[0].getsockname()[1]
        return server

    async def serve(self, reader, writer):
        back = None
        try:
            head = await reader.readuntil(b"\r\n\r\n")
            lines = [line.partition(":") for line in head.decode("latin-1").split("\r\n")[1:]]
            left = next((int(value) for name, _, value in lines if name.lower() == "content-length"), 0)
            if left > MOST:
                while left and (piece := await reader.read(min(left, 1 << 20))):
                    left -= len(piece)
                writer.write(b"HTTP/1.1 413 X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                await writer.drain()
                return
            there, back = await asyncio.open_connection("127.0.0.1", self.to, limit=1 << 20)
            back.write(head)
            answer = asyncio.create_task(self.answers(there, writer))
            most, self.breaks = left if self.breaks is None else min(left, self.breaks), None
            broken = most < left
            left = most
            while left and (piece := await reader.read(min(left, 100_000))):
                back.write(piece)
                await back.drain()
                left -= len(piece)
                self.passed += len(piece)
                await asyncio.sleep(len(piece) / self.pace)
            if broken:
                answer.cancel()
                return
            await answer
        except (OSError, EOFError):
            pass
        finally:
            writer.close()
            if back:
                back.close()

    async def answers(self, there, writer):
        try:
            while piece := await there.read(100_000):
                writer.write(piece)
                await writer.drain()
        except OSError:
            pass


class Answer:
    def __init__(self, head):
        start, *lines = head.decode("latin-1").split("\r\n")
        self.status = int(start.split(" ")[1])
        self.headers = {name.lower(): value.strip() for name, _, value in (line.partition(":") for line in lines if line)}


async def ask(port, method, path, token, headers, body=b"", wait=None):
    """None if there is no answer. `wait`: an event before which the second half of the body isn't sent."""
    try:
        reader, writer = await asyncio.open_connection("127.0.0.1", port, limit=1 << 20)
    except OSError:
        return None
    try:
        lines = [f"{method} {path} HTTP/1.1", "Host: new.test", "X-Forwarded-For: 10.1.0.2", "Connection: close", f"Authorization: Bearer {token}", *(f"{name}: {value}" for name, value in headers.items())]
        writer.write("\r\n".join(lines).encode() + b"\r\n\r\n")
        for at in range(0, len(body), 200_000):
            if wait and at >= len(body) // 2 and not reader.at_eof():
                await asyncio.wait([asyncio.create_task(wait.wait())], timeout=30)
                break
            writer.write(body[at : at + 200_000])
            await writer.drain()
        answer = Answer(await reader.readuntil(b"\r\n\r\n"))
        answer.body = b"" if method == "HEAD" else await reader.readexactly(int(answer.headers.get("content-length", 0)))
        return answer
    except (OSError, EOFError):
        return None
    finally:
        writer.close()


class Upload:
    """What a client does that wants its file to be here, whatever happens."""

    def __init__(self, run, token, file, is_long=True):
        self.run, self.token, self.file, self.place = run, token, file, None
        # The offset that the server has told last, and the end of what was sent.
        self.told = self.sent = 0

    async def begin(self):
        headers = {"Content-Type": CAR, "Content-Length": 0, "Upload-Complete": "?0", "Upload-Length": len(self.file), "Upload-Draft-Interop-Version": 11}
        answer = await ask(self.run.proxy.port, "POST", f"/xrpc/{R}importRepo", self.token, headers)
        self.run.check("it has a place", (answer.status, answer.headers.get("upload-complete"), answer.headers.get("upload-offset"), "location" in answer.headers), (201, "?0", "0", True))
        self.place = answer.headers["location"]

    async def look(self):
        """How much is here, and whether that is all."""
        answer = await ask(self.run.proxy.port, "HEAD", self.place, self.token, {})
        if answer.status != 204:
            self.run.check("HEAD", answer.status, 204)
            return None, False
        self.told = int(answer.headers["upload-offset"])
        return self.told, answer.headers["upload-complete"] == "?1"

    async def piece(self, size, wait=None):
        """The next one. Says that it is the last if it is."""
        body = self.file[self.told : self.told + size]
        self.sent = max(self.sent, self.told + len(body))
        is_last = self.told + len(body) == len(self.file)
        headers = {"Content-Type": PIECE, "Content-Length": len(body), "Upload-Offset": self.told, "Upload-Complete": "?1" if is_last else "?0"}
        answer = await ask(self.run.proxy.port, "PATCH", self.place, self.token, headers, body, wait)
        if answer and answer.status == 204:
            self.told = int(answer.headers["upload-offset"])
        return answer


class Pieces(Move):
    async def begin(self):
        self.world = move.Directory()
        egress = await self.world.start()
        self.new, self.proxy = Place(self, "new", egress), Proxy()
        await self.new.start()
        await self.proxy.start()
        self.proxy.to = self.new.server.port

    async def comes(self, name, large, count=200):
        """An account that has nothing yet, and its file. `large`: so many records of 900 KB."""
        new = self.new
        made = await new.post(f"{name}'s sign-up", S + "createAccount", {"handle": f"{name}.new.test", "email": f"{name}@mail.test", "password": f"the password of {name}"}, None)
        did, token = made["did"], made["accessJwt"]
        await new.post("off", S + "deactivateAccount", {}, token)
        source = random.Random(name)
        records = {f"{NOTE}/{i:05}": encode(note(i)) for i in range(count)}
        records |= {f"{NOTE}/large{i:03}": encode({"$type": NOTE, "text": source.randbytes(450_000).hex()}) for i in range(large)}
        return did, token, records, file_of(did, records)[0]

    async def is_here(self, did, token, records):
        """`all`, whole and signed, or `none`."""
        key = (await self.new.get("the account's key", I + "getRecommendedDidCredentials", token))["verificationMethods"]["atproto"]
        self.steps -= 1
        found, wrong = verify((await self.new.client.get(Y + "getRepo", token, did=did)).body, did, key)
        status = await self.new.status(token)
        if wrong or status["indexedRecords"] != len(found):
            return wrong or f"{len(found)} records, and a status of {status}"
        wanted = {name: move.cid_of(move.CBOR, block) for name, block in records.items()}
        return "all" if found == wanted else "none" if not found else f"another one of {len(found)}"

    async def uploads(self, count):
        """The files of uploads that there are, once there are so many. They go right after the answer."""
        for _ in range(200):
            found = sorted(path.name for path in (self.new.server.folder / "data/blobs").glob("*/upload-*"))
            if len(found) == count:
                break
            await asyncio.sleep(0.05)
        return found


async def with_kills(run):
    did, token, records, file = await run.comes("alice", 45)
    chance = random.Random(3)
    answer = await ask(run.proxy.port, "POST", f"/xrpc/{R}importRepo", token, {"Content-Type": CAR, "Content-Length": len(file)}, file)
    run.check("the proxy takes no file as large", answer and answer.status, 413)
    upload = Upload(run, token, file)
    await upload.begin()
    # Slowly, so that most kills come in the middle of a piece
    run.proxy.pace = 12_000_000
    in_pieces, offsets = 0, [0]

    async def goes_on():
        nonlocal in_pieces
        while upload.told < len(file) - MOST:
            in_pieces += 1
            answer = await upload.piece(chance.randrange(1, 7_000_000))
            if answer is None:
                return
            in_pieces -= 1
            if answer.status != 204:
                run.check("a piece", (answer.status, answer.body), 204)
                return

    for number in range(KILLS):
        client = asyncio.create_task(goes_on())
        await asyncio.sleep(chance.random() * 0.5)
        await run.new.kill()
        await client
        told, sent = upload.told, upload.sent
        here, is_all = await upload.look()
        if here is None or not told <= here <= sent or is_all:
            run.check(f"kill {number}", (here, is_all), f"from {told} to {sent}, and not all")
        offsets.append(here)
        if (now := await run.is_here(did, token, records)) != "none":
            run.check(f"what is here after kill {number}", now, "none")
    run.check("most kills came in the middle of a piece", in_pieces > KILLS // 2, True)
    run.proxy.pace = 200_000_000
    said = {204}
    while upload.told < len(file) - MOST and said == {204}:
        said.add((await upload.piece(7_000_000)).status)
    run.check("the rest", said, {204})
    # Now the end, which is killed before it is here, and while it is imported.
    found = set()
    for number in range(LATE_KILLS):
        client = asyncio.create_task(upload.piece(MOST))
        await asyncio.sleep(chance.random() * 0.12 * (number + 1))
        await run.new.kill()
        answer = await client
        now, (here, is_all) = await run.is_here(did, token, records), await upload.look()
        found.add((now, is_all))
        if now not in ("all", "none") or is_all != (now == "all") or answer and answer.status == 200 and now != "all":
            run.check(f"late kill {number}", (now, here, is_all), "all of it, and complete, or none, and not")
    answer = await upload.piece(MOST)
    run.check("the last piece, or its answer once more", (answer.status, answer.headers.get("upload-complete")), (200, "?1"))
    run.check("it was killed while there was nothing of it yet", ("none", False) in found, True)
    run.check("all of it is here", await run.is_here(did, token, records), "all")
    # Whoever hasn't heard the answer asks with an empty piece.
    commit = (await run.new.status(token))["repoCommit"]
    upload.told = len(file)
    answer = await upload.piece(0)
    run.check("the answer once more", (answer.status, answer.headers.get("upload-complete")), (200, "?1"))
    run.check("which changes nothing", ((await run.new.status(token))["repoCommit"], await upload.look()), (commit, (len(file), True)))
    run.check("no file is left", await run.uploads(0), [])
    print(f"alice: {len(file) / 1e6:.0f} MB came through {KILLS + LATE_KILLS} kills, {in_pieces} of them in the middle of a piece, and the client sent {run.proxy.passed / 1e6:.0f} MB")


async def with_breaks(run):
    did, token, records, file = await run.comes("bob", 12)
    chance, passed = random.Random(4), run.proxy.passed
    upload = Upload(run, token, file)
    await upload.begin()
    lost = 0
    for number in range(BREAKS):
        before = upload.told
        run.proxy.breaks = chance.choice([0, 1, chance.randrange(1, 900_000)])
        most = run.proxy.breaks
        if await upload.piece(1_000_000) is not None:
            run.check(f"break {number}", "an answer", "none")
        here, _ = await upload.look()
        # What was on its way may be lost, if the line was gone before anybody asked for it. On a machine that has other work that can be some hundred KB once.
        lost += before + most - here
        if not before <= here <= before + most:
            run.check(f"how much is here after break {number}", here, f"from {before} to {before + most}")
    while upload.told < len(file):
        answer = await upload.piece(5_000_000)
        if answer.status != 204:
            break
    run.check("the end of it", (answer.status, answer.headers.get("upload-complete")), (200, "?1"))
    run.check("bob has all", await run.is_here(did, token, records), "all")
    run.check("nothing was sent twice but what was lost", (run.proxy.passed - passed, lost < 1_000_000), (len(file) + lost, True))
    print(f"bob: {lost} bytes were lost in {BREAKS} breaks")


async def with_one_that_hangs(run):
    did, token, records, file = await run.comes("carol", 12)
    upload = Upload(run, token, file)
    await upload.begin()
    never = asyncio.Event()
    hangs = asyncio.create_task(upload.piece(4_000_000, never))
    await asyncio.sleep(1)
    began = time.monotonic()
    here, _ = await upload.look()
    run.check("another request ends it", (time.monotonic() - began < 5, here), (True, 2_000_000))
    never.set()
    answer = await hangs
    run.check("which it hears", answer is None or answer.status == 400, True)
    # A server that is told to end doesn't wait for a piece.
    run.proxy.pace = 200_000
    slow = asyncio.create_task(upload.piece(4_000_000))
    await asyncio.sleep(2)
    began = time.monotonic()
    run.new.server.signal(signal.SIGTERM)
    run.check("the server ends", await run.new.server.end(), 0)
    run.check("and soon", time.monotonic() - began < 12, True)
    print(f"a server with a slow piece ends in {time.monotonic() - began:.1f} s")
    run.new.client.close()
    await slow
    await run.new.start()
    run.proxy.pace = 200_000_000
    told = upload.told
    here, _ = await upload.look()
    run.check("what came stays", told <= here <= upload.sent and here > 0, True)
    while (answer := await upload.piece(MOST)).status == 204:
        pass
    run.check("carol's is here", (answer.status, await run.is_here(did, token, records)), (200, "all"))
    # One that nobody ends takes no room once its owner says so.
    upload = Upload(run, token, file)
    await upload.begin()
    await upload.piece(1_000_000)
    run.check("a file", len(await run.uploads(1)), 1)
    answer = await ask(run.proxy.port, "DELETE", upload.place, token, {})
    run.check("it is ended", (answer.status, await run.uploads(0)), (204, []))
    answer = await ask(run.proxy.port, "HEAD", upload.place, token, {})
    run.check("and unknown", answer.status, 404)


async def torn(port, place, token, at, body, length, cut):
    """A piece whose line breaks after `cut` bytes, right after the last of them."""
    try:
        _, writer = await asyncio.open_connection("127.0.0.1", port)
    except OSError:
        return
    lines = [f"PATCH {place} HTTP/1.1", "Host: new.test", "X-Forwarded-For: 10.1.0.2", f"Authorization: Bearer {token}", f"Content-Type: {PIECE}", f"Content-Length: {length}", f"Upload-Offset: {at}", "Upload-Complete: ?0"]
    writer.write("\r\n".join(lines).encode() + b"\r\n\r\n" + body[:cut])
    try:
        await writer.drain()
        await asyncio.sleep(random.random() * 0.01)
    except OSError:
        pass
    writer.transport.abort()


async def with_a_crowd(run):
    """Five accounts at one address, each with several lines at once that all break, and new uploads in between. Never has an account two files, nor a file more than was sent, and nobody loses their place for good."""
    port, sources = run.new.server.port, random.Random(5)
    people = [await run.comes(f"crowd{number}", 6) for number in range(5)]
    uploads = [Upload(run, token, file) for _, token, _, file in people]
    for upload in uploads:
        await upload.begin()
    is_over, most, others = asyncio.Event(), 0, []

    async def looks():
        nonlocal most
        while not is_over.is_set():
            files = list((run.new.server.folder / "data/blobs").glob("*/upload-*"))
            most = max(most, len(files))
            await asyncio.sleep(0)

    async def tears(upload):
        for _ in range(120):
            answer = await ask(port, "HEAD", upload.place, upload.token, {})
            if answer is None or answer.status != 204:
                others.append(answer and answer.status)
                continue
            at = int(answer.headers["upload-offset"])
            body = upload.file[at : at + 60_000]
            if at + len(body) >= len(upload.file):
                break
            await asyncio.gather(*(torn(port, upload.place, upload.token, at, body, len(body), sources.randrange(1, len(body))) for _ in range(3)))

    looking = asyncio.create_task(looks())
    await asyncio.gather(*(tears(upload) for upload in uploads))
    is_over.set()
    await looking
    run.check("one file for each account", most, 5)
    run.check("whoever asks how much is here hears it, or that another one is at it", sorted({status for status in others} - {429, 503}), [])
    for (did, token, records, _), upload in zip(people, uploads, strict=True):
        length, _ = await upload.look()
        while (answer := await upload.piece(MOST)) is not None and answer.status == 204:
            pass
        run.check("what the torn lines have brought and the rest are the file", (length > 0, answer and answer.status, await run.is_here(did, token, records)), (True, 200, "all"))
    run.check("no file is left", await run.uploads(0), [])


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=pathlib.Path, default=RIG / "target/debug/diamondback")
    parser.add_argument("--folder", type=pathlib.Path, default=SCRATCH.with_name("pieces"), help="for the server's state and its log")
    parser.add_argument("--only", choices=["kills", "breaks", "hangs", "crowd"])
    options = parser.parse_args()
    run = Pieces(options.binary.resolve(), options.folder.resolve())
    await run.begin()
    try:
        for name, scene in (("kills", with_kills), ("breaks", with_breaks), ("hangs", with_one_that_hangs), ("crowd", with_a_crowd)):
            if options.only in (None, name):
                await scene(run)
        said = [line for line in run.new.server.said() if "panicked" in line or "internal error" in line or "the process ends" in line]
        run.check("it says nothing bad", said, [])
    finally:
        run.new.stop()
    if run.steps != CHECKS and not options.only:
        run.wrong.append("how many there were")
    print(f"{run.steps} checks of {CHECKS}, {len(run.wrong)} wrong")
    if run.wrong:
        sys.exit(f"wrong: {', '.join(run.wrong)}. See {run.folder}")
    (run.folder / move.CLEAN).touch()


if __name__ == "__main__":
    asyncio.run(main())
