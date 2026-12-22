#!/usr/bin/env python3
"""An account that a server of ours fetches from another one of ours, with the real program and the real store, and kills all along.

    tools/rig/build.py --real store build
    tools/surface/pull.py [--binary PATH] [--folder PATH]

Alice has a repository at old.test that no batch has room for, and pictures. She makes an account for her DID at new.test, and has that fetch all of it (startPull). The new server is killed again
and again while it does: each time there is the old repository, which is empty, or the new one, whole and signed, and it goes on by itself until the end, when the export is the old server's,
block for block, and each picture is here. Bob's repository comes over a line that breaks off, twice, and from a server that is away for a while. Carol stops hers in the middle. And a server that is
told to end doesn't wait for a pull. All that both servers send to others comes to this program, which passes on what is for old.test, as an egress proxy would.
The exit status is 1 if something was wrong, or if there were more or fewer checks than CHECKS.
"""

import argparse
import asyncio
import os
import pathlib
import random
import signal
import sys
import time

import move
from move import CAR, NOTE, SCRATCH, Directory, Place, I, Move, R, S, Y, contents, note, verify

CHECKS = 84
OURS = "at.hailey.diamondback."
KILLS = 14
# Of Alice's records: so many of 900 KB
LARGE = 45
PICTURES = 60


class Between(Directory):
    """The proxy between the two servers. What is for old.test goes there."""

    def __init__(self):
        super().__init__()
        self.port = None
        # How many bytes of an answer go on in a second, and what becomes of the next answers that are repositories: after so many bytes the line breaks. 0: the server is away.
        self.pace, self.breaks = 60_000_000, []
        # What was asked, and how many bytes went on of each repository.
        self.asked, self.given = [], []

    async def serve(self, reader, writer):
        try:
            while True:
                head = await reader.readuntil(b"\r\n\r\n")
                method, target, _ = head.split(b"\r\n")[0].decode("latin-1").split(" ")
                if target.startswith("https://old.test/"):
                    self.asked.append(target.partition("/xrpc/")[2])
                    if not await self.pass_on(target.removeprefix("https://old.test"), writer):
                        return
                    continue
                lines = head.decode("latin-1").split("\r\n")[1:]
                headers = {name.lower(): value.strip() for name, _, value in (line.partition(":") for line in lines if line)}
                body = await reader.readexactly(int(headers.get("content-length", 0)))
                status, answer, more = self.answer(method, target, body)
                await self.leave(method, target, body)
                text = answer if isinstance(answer, bytes) else move.json.dumps(answer).encode() if status != 204 else b""
                writer.write(f"HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {len(text)}\r\n{more}\r\n".encode() + text)
        except (OSError, EOFError):
            pass
        finally:
            writer.close()

    async def pass_on(self, path, writer):
        """False if the connection is of no more use."""
        is_repository = "sync.getRepo?" in path
        most = self.breaks.pop(0) if is_repository and self.breaks else None
        if most == 0:
            writer.write(b"HTTP/1.1 502 X\r\nEgress-Error: connect-failure\r\nContent-Length: 0\r\n\r\n")
            return True
        there, back = await asyncio.open_connection("127.0.0.1", self.port)
        try:
            back.write(f"GET {path} HTTP/1.1\r\nHost: old.test\r\nX-Forwarded-For: 10.2.0.1\r\nConnection: close\r\n\r\n".encode())
            head = await there.readuntil(b"\r\n\r\n")
            writer.write(head.replace(b"Connection: close\r\n", b"").replace(b"connection: close\r\n", b""))
            count = 0
            if is_repository:
                self.given.append(0)
            while piece := await there.read(200_000):
                if most is not None and count + len(piece) > most:
                    return False
                count += len(piece)
                writer.write(piece)
                await writer.drain()
                if is_repository:
                    self.given[-1] = count
                await asyncio.sleep(len(piece) / self.pace)
            # An answer without a length ends with its chunks, and one with a length is all here.
            return True
        finally:
            back.close()


class Pull(Move):
    async def begin(self):
        self.world = Between()
        egress = await self.world.start()
        self.old, self.new = Place(self, "old", egress), Place(self, "new", egress)
        self.new.server.environment["DIAMONDBACK_PULL"] = "true"
        await self.old.start()
        await self.new.start()
        self.world.port = self.old.server.port


async def moves_in(run, name, large, pictures):
    """An account with a repository at the old server, and one at the new one that has none of it. The DID, the tokens at both, and the pictures."""
    old, new = run.old, run.new
    made = await old.post(f"{name}'s sign-up", S + "createAccount", {"handle": f"{name}.old.test", "email": f"{name}@mail.test", "password": f"the password of {name}"}, None)
    did, token = made["did"], made["accessJwt"]
    writes = [{"$type": R + "applyWrites#create", "collection": NOTE, "rkey": f"{i:05}", "value": note(i)} for i in range(200)]
    await old.post("some notes", R + "applyWrites", {"repo": did, "writes": writes}, token)
    source = random.Random(name)
    for i in range(large):
        record = {"$type": NOTE, "text": source.randbytes(450_000).hex()}
        answer = await old.client.post(R + "createRecord", {"repo": did, "collection": NOTE, "rkey": f"large{i:03}", "record": record}, token)
        if answer.status != 200:
            sys.exit(f"a large record can't be written: {answer.error}")
    files = {}
    for i in range(pictures):
        content = b"\x89PNG\r\n\x1a\n" + source.randbytes(source.randrange(1000, 200_000))
        blob = (await old.client.post(R + "uploadBlob", content, token, kind="image/png")).json()["blob"]
        files[blob["ref"]["$link"]] = content
        answer = await old.client.post(R + "createRecord", {"repo": did, "collection": NOTE, "rkey": f"picture{i:03}", "record": {"$type": NOTE, "picture": blob}}, token)
        if answer.status != 200:
            sys.exit(f"a picture can't be written: {answer.error}")
    proof = (await old.get("a token for the new server", S + "getServiceAuth", token, aud="did:web:new.test", lxm=S + "createAccount"))["token"]
    sign_up = {"handle": f"{name}.new.test", "email": f"{name}@mail.test", "password": f"the password of {name}", "did": did}
    here = (await new.post("a sign-up with the DID", S + "createAccount", sign_up, proof))["accessJwt"]
    return did, token, here, files


async def how(run, here):
    return (await run.new.client.get(OURS + "getPull", here)).json()


async def until(run, here, is_so, what):
    """Asks how the pull is until it is so."""
    for _ in range(3000):
        now = await how(run, here)
        if is_so(now):
            return now
        await asyncio.sleep(0.02)
    run.check(what, now, "that within a minute")
    return now


async def is_whole(run, did, token, here, files):
    """The new server has just what the old one has."""
    old, new = run.old, run.new
    theirs = await old.get("the old server's export", Y + "getRepo", None, did=did)
    ours = await new.get("the new server's", Y + "getRepo", here, did=did)
    wanted = await new.get("the account's key", I + "getRecommendedDidCredentials", here)
    records, problem = verify(ours, did, wanted["verificationMethods"]["atproto"])
    run.check("it is whole and signed", problem, None)
    run.check("the same records", contents(ours)[1] == contents(theirs)[1] and len(records) > 0, True)
    status = await new.status(here)
    run.check("all pictures", (status["expectedBlobs"], status["importedBlobs"]), (len(files), len(files)))
    wrong = [cid for cid, content in files.items() if (await new.client.get(Y + "getBlob", here, did=did, cid=cid)).body != content]
    run.check("each as it was", wrong, [])
    return len(records)


async def with_kills(run):
    did, token, here, files = await moves_in(run, "alice", LARGE, PICTURES)
    old, new, world = run.old, run.new, run.world
    count = len(contents(await old.get("the export", Y + "getRepo", None, did=did))[1])
    run.check("none yet", await how(run, here), {"state": "none"})
    begun = await new.post("alice begins", OURS + "startPull", None, here)
    run.check("it runs", (begun.get("state"), begun.get("step"), begun.get("source")), ("running", "repository", "https://old.test"))
    chance, found, at = random.Random(5), set(), set()
    for number in range(KILLS):
        # Longer and longer, as each has to get the whole repository.
        await asyncio.sleep(chance.random() * 0.3 * (number + 1))
        before = await how(run, here)
        await new.kill()
        now, status = await how(run, here), await new.status(here)
        at.add(before["step"])
        whole = {0: "none", count: "all"}.get(status["indexedRecords"], f"some: {status}")
        found.add(whole)
        # Whatever the last process has said is so.
        if before["repository"]["isHere"] and not now["repository"]["isHere"] or now["repository"]["isHere"] and whole != "all" or now["state"] not in ("running", "done"):
            run.check(f"kill {number}", (before, now, status), "that it goes on where it was")
        if before["step"] == "repository" and number > 2:
            # So that some come while pictures do
            world.pace = 400_000_000
        if before["step"] == "blobs":
            world.pace = 3_000_000
    run.check("after a kill there is nothing or all", found, {"none", "all"})
    run.check("kills in both steps", at, {"repository", "blobs"})
    world.pace = 400_000_000
    end = await until(run, here, lambda now: now["state"] != "running", "it comes to its end")
    run.check("it is done", (end["state"], end.get("problem"), end["blobs"]["missing"]), ("done", None, 0))
    await is_whole(run, did, token, here, files)
    print(f"alice: {count} records and {len(files)} pictures came through {KILLS} kills, with {sum('getRepo' in one for one in world.asked)} times the repository, {sum(world.given) / 1e6:.0f} MB in all")
    # Once more: nothing has changed, so no picture is asked for.
    world.asked.clear()
    await new.post("alice begins again", OURS + "startPull", None, here)
    end = await until(run, here, lambda now: now["state"] != "running", "the second comes to its end")
    run.check("nothing to do", (end["state"], end["blobs"]["fetched"], [one.partition("?")[0] for one in world.asked]), ("done", 0, [Y + "getRepo"]))
    # What the owner writes at the old server meanwhile comes with the next one.
    await old.post("something new there", R + "createRecord", {"repo": did, "collection": NOTE, "rkey": "new", "record": note(-1)}, token)
    await new.post("alice begins a third time", OURS + "startPull", None, here)
    await until(run, here, lambda now: now["state"] != "running", "the third comes to its end")
    run.check("one record more", await is_whole(run, did, token, here, files), count + 1)


async def with_breaks(run):
    did, token, here, files = await moves_in(run, "bob", 5, 5)
    # The line breaks early, and late, and then nobody is there for a moment.
    run.world.breaks = [300_000, 4_000_000, 0]
    # It waits 10 s, and then a minute, and then ten.
    await run.new.post("bob begins", OURS + "startPull", None, here)
    now = await until(run, here, lambda now: "problem" in now, "it hears of the first")
    run.check("why it waits", now["problem"], "What the server sends that has the account ends too early, or comes too slowly")
    run.check("nothing of it is here", (await run.new.status(here))["indexedRecords"], 0)
    # A restart is as good as a new beginning.
    await run.new.kill()
    now = await until(run, here, lambda now: len(run.world.breaks) == 1, "it tries again after a restart")
    await run.new.kill()
    now = await until(run, here, lambda now: not run.world.breaks and "problem" in now and "reached" in now["problem"], "it hears of the third")
    await run.new.kill()
    end = await until(run, here, lambda now: now["state"] != "running", "bob's comes to its end")
    run.check("bob's is done", (end["state"], "problem" in end), ("done", False))
    await is_whole(run, did, token, here, files)


async def with_a_stop(run):
    did, token, here, files = await moves_in(run, "carol", 20, 3)
    new, world = run.new, run.world
    world.pace = 5_000_000
    await new.post("carol begins", OURS + "startPull", None, here)
    now = await until(run, here, lambda now: now["repository"]["receivedBytes"] > 1_000_000, "some of it comes")
    given = len(world.given)
    end = await new.post("carol stops it", OURS + "stopPull", None, here)
    run.check("it is stopped", end.get("state"), "stopped")
    await asyncio.sleep(3)
    before = world.given[-1]
    await asyncio.sleep(1)
    run.check("nothing more is sent", (world.given[-1], len(world.given)), (before, given))
    run.check("and nothing is here", (await new.status(here))["indexedRecords"], 0)
    await new.post("carol begins again", OURS + "startPull", None, here)
    now = await until(run, here, lambda now: now["repository"]["receivedBytes"] > 1_000_000, "some of it comes again")
    # A server that is told to end doesn't wait for this, and the next one goes on.
    began = time.monotonic()
    new.server.signal(signal.SIGTERM)
    run.check("it ends", await new.server.end(), 0)
    run.check("and soon", time.monotonic() - began < 9, True)
    new.client.close()
    await new.start()
    world.pace = 400_000_000
    end = await until(run, here, lambda now: now["state"] != "running", "carol's comes to its end")
    run.check("carol's is done", (end["state"], "problem" in end), ("done", False))
    await is_whole(run, did, token, here, files)


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=pathlib.Path, default=move.RIG / "target/debug/diamondback")
    parser.add_argument("--folder", type=pathlib.Path, default=SCRATCH.with_name("pull"), help="for the state and the logs of both servers")
    options = parser.parse_args()
    run = Pull(options.binary.resolve(), options.folder.resolve())
    await run.begin()
    try:
        await with_kills(run)
        await with_breaks(run)
        await with_a_stop(run)
        for place in (run.old, run.new):
            said = [line for line in place.server.said() if "panicked" in line or "internal error" in line or "the process ends" in line]
            run.check(f"{place.name}.test says nothing bad", said, [])
    finally:
        for place in (run.old, run.new):
            place.stop()
    if run.steps != CHECKS:
        run.wrong.append("how many there were")
    print(f"{run.steps} checks of {CHECKS}, {len(run.wrong)} wrong")
    if run.wrong:
        sys.exit(f"wrong: {', '.join(run.wrong)}. See {run.folder}")
    (run.folder / move.CLEAN).touch()


if __name__ == "__main__":
    asyncio.run(main())
