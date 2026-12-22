#!/usr/bin/env python3
"""Spaces, and a program from before there were any: what it leaves of them, and that the newer one goes on afterwards.

    tools/surface/older.py OLD NEW

NEW makes accounts with spaces, records and files in them. Then OLD runs on the same data, which knows nothing of all that: people write and delete in public, and one of them deletes their
account. Then NEW comes back. Once each program ends with a SIGTERM, and once with a SIGKILL. All others are the proxy in tools/rig/crash/wire.py, on loopback. The exit status is 1 if
something was wrong, or if there were more or fewer checks than CHECKS.
"""

import argparse
import asyncio
import os
import pathlib
import random
import shutil
import signal
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "tools/rig/crash"), str(ROOT / "tools")]

import paths  # noqa: E402
from server import Server, free_port  # noqa: E402
from wire import Client, World  # noqa: E402

SCRATCH = pathlib.Path(os.environ.get("TMPDIR", paths.WORK / "tmp")) / "older"
NOTE = "com.example.older.note"
CHECKS = 2 * 33

M = "com.atproto.memberspace."
P = "com.atproto.space."
R = "com.atproto.repo."
S = "com.atproto.server."
Y = "com.atproto.sync."


class Older:
    def __init__(self, old, new, signal_):
        self.old, self.new, self.signal = old, new, signal_
        self.steps = self.bad = 0

    async def begin(self):
        shutil.rmtree(SCRATCH, ignore_errors=True)
        SCRATCH.mkdir(parents=True)
        # With the same secrets for both programs
        self.server = Server(self.new, SCRATCH, free_port(), await World(random.Random(1)).start())
        await self.start(self.new)

    async def start(self, binary):
        self.server.binary = binary
        # The older one doesn't start with a setting that it doesn't know.
        self.server.environment.pop("DIAMONDBACK_SPACES", None)
        if binary == self.new:
            self.server.environment["DIAMONDBACK_SPACES"] = "true"
        if await self.server.start() is None:
            sys.exit(f"{binary} doesn't start: see {self.server.log}")
        self.client = Client(self.server.port, "10.1.0.1")

    async def next(self, binary):
        self.client.close()
        self.server.signal(self.signal)
        self.check("the process ends", await self.server.end(), -signal.SIGKILL if self.signal == signal.SIGKILL else 0)
        await self.start(binary)

    def check(self, what, found, expected):
        self.steps += 1
        if found != expected:
            self.bad += 1
            print(f"WRONG  {what}\n         expected {expected!r}\n         found    {found!r}")

    def look(self, what, answer, expected=200):
        self.check(what, 200 if answer.status == 200 else (answer.status, answer.error), expected)
        return answer.json() if answer.status == 200 and answer.headers.get("content-type", "").startswith("application/json") else {}

    async def post(self, what, method, body, token, expected=200, **more):
        return self.look(what, await self.client.post(method, body, token, **more), expected)

    async def file(self, what, method, token, expected, **params):
        answer = await self.client.get(method, token, **params)
        self.check(what, answer.body if answer.status == 200 else (answer.status, answer.error), expected)

    async def all_of(self, token, did, space):
        """What there is of a space, as its owner sees it."""
        mine = {"space": space, "repo": did}
        found = [await self.client.get(P + "listRecords", token, **mine), await self.client.get(P + "getLatestCommit", token, **mine), await self.client.get(P + "listRepoOps", token, **mine)]
        found += [await self.client.get(M + "listMembers", token, space=space), await self.client.get(P + "exportSpaceMeta", token, space=space), await self.client.get(P + "listBlobs", token, **mine)]
        return [(one.status, one.body) for one in found]

    async def go(self):
        # ---- The newer one
        people = []
        for name in ("alice", "bob"):
            made = await self.post(f"{name} signs up", S + "createAccount", {"handle": f"{name}.pds.test", "email": f"{name}@mail.test", "password": f"the password of {name}"}, None)
            people.append((made["did"], made["accessJwt"]))
        (did, token), (his, his_token) = people
        policy = {"$type": "com.atproto.memberspace.policy", "publicWrite": True, "publishMembers": True}
        space = (await self.post("a space", P + "createSpace", {"spaceType": "com.example.older.space", "skey": "main", "policy": policy}, token))["space"]
        await self.post("a member", M + "putMembers", {"space": space, "members": [{"did": his, "read": True, "write": True}]}, token)
        blobs = {}
        for name in ("only in the space", "in public too"):
            blobs[name] = (await self.post(name, R + "uploadBlob", name.encode(), token, kind="text/plain"))["blob"]
            await self.post("a record", P + "createRecord", {"space": space, "repo": did, "collection": NOTE, "rkey": name.replace(" ", "-"), "record": {"$type": NOTE, "file": blobs[name]}}, token)
        await self.post("a public record", R + "createRecord", {"repo": did, "collection": NOTE, "rkey": "public", "record": {"$type": NOTE, "file": blobs["in public too"]}}, token)
        await self.post("one of his", P + "createRecord", {"space": space, "repo": his, "collection": NOTE, "rkey": "his", "record": {"$type": NOTE}}, his_token)
        his_space = (await self.post("a space of his", P + "createSpace", {"spaceType": "com.example.older.space", "skey": "his", "policy": policy}, his_token))["space"]
        await self.post("a record there", P + "createRecord", {"space": his_space, "repo": did, "collection": NOTE, "rkey": "x", "record": {"$type": NOTE}}, token)
        before = await self.all_of(token, did, space)
        self.check("all of it can be read", [status for status, _ in before], [200] * 6)

        # ---- The older one
        await self.next(self.old)
        await self.file("the public file", Y + "getBlob", None, b"in public too", did=did, cid=blobs["in public too"]["ref"]["$link"])
        await self.post("nothing about spaces", P + "createSpace", {"spaceType": "com.example.older.space", "policy": policy}, token, (501, "MethodNotImplemented: Method Not Implemented"))
        session = await self.post("signs in", S + "createSession", {"identifier": "alice.pds.test", "password": "the password of alice"}, None)
        await self.post("writes", R + "createRecord", {"repo": did, "collection": NOTE, "rkey": "later", "record": {"$type": NOTE}}, session["accessJwt"])
        await self.post("deletes the public record", R + "deleteRecord", {"repo": did, "collection": NOTE, "rkey": "public"}, session["accessJwt"])
        await self.post("the operator deletes the other account", "com.atproto.admin.deleteAccount", {"did": his}, self.server.admin)

        # ---- The newer one again
        await self.next(self.new)
        self.check("the space is as it was", await self.all_of(token, did, space), before)
        mine = {"space": space, "repo": did}
        await self.file("the file that only the space has", P + "getBlob", token, b"only in the space", **mine, cid=blobs["only in the space"]["ref"]["$link"])
        lost = blobs["in public too"]["ref"]["$link"]
        # docs/PUBLIC.md says so.
        await self.file("the other one went with the public record", P + "getBlob", token, (400, "BlobNotFound: Blob not found"), **mine, cid=lost)
        said = [line for line in self.server.said() if "names a file which isn't here" in line]
        self.check("the log says so, and not whose", (len(said), did in "".join(said)), (1, False))
        await self.post("brings it once more", R + "uploadBlob", b"in public too", token, kind="text/plain")
        await self.file("it's there again", P + "getBlob", token, b"in public too", **mine, cid=lost)
        await self.post("writes in the space", P + "createRecord", {"space": space, "repo": did, "collection": NOTE, "rkey": "new", "record": {"$type": NOTE}}, token)
        answer = await self.client.get(P + "listRecords", token, **mine)
        # Two of theirs, the new one, and the member's
        self.check("all records", len(answer.json()["records"]), 4)
        await self.post("his space is gone with him", P + "authorizeSpaceSync", {"space": his_space, "credentialKey": "did:key:zDnaekfHE95zH9zNZVQESc5UqrAWXn3ZzLie47tGTWosqZGo7"}, None, (400, "SpaceNotFound: Space not found"))
        await self.post("deletes the space", P + "deleteSpace", {"space": space}, token)
        for _ in range(1000):
            if not list(SCRATCH.rglob(lost)):
                break
            await asyncio.sleep(0.01)
        self.check("its files go", [list(SCRATCH.rglob(blob["ref"]["$link"])) for blob in blobs.values()], [[], []])
        self.client.close()
        self.server.signal(signal.SIGTERM)
        self.check("the end in good order", await self.server.end(), 0)


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("old", type=pathlib.Path)
    parser.add_argument("new", type=pathlib.Path)
    arguments = parser.parse_args()
    steps = bad = 0
    for which in (signal.SIGTERM, signal.SIGKILL):
        run = Older(arguments.old.resolve(), arguments.new.resolve(), which)
        await run.begin()
        try:
            await run.go()
        finally:
            run.server.signal(signal.SIGKILL)
        steps, bad = steps + run.steps, bad + run.bad
    print(f"{steps} checks of {CHECKS}, {bad} wrong")
    sys.exit(1 if bad or steps != CHECKS else 0)


asyncio.run(main())
