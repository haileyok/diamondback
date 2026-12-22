#!/usr/bin/env python3
"""What is small on its way and large once it is unpacked, with an operator who allows blobs of 300 MB, the real program and the real store.

    tools/rig/build.py --real store build
    tools/surface/packed.py [--binary PATH] [--folder PATH] [--only WORD..]

Whoever has an account, and every server that this one asks, can send a few hundred KB that become hundreds of MB. http counts what has come and not what becomes of it, so each place that unpacks something
needs a bound of its own that no setting raises, and few at a time. Each case sends the worst of that kind from several accounts at once, and says what the server took for it and what it answered.
The exit status is 1 if something was wrong, or if there were more or fewer checks than CHECKS.
"""

import argparse
import asyncio
import collections
import gzip
import pathlib
import sys
import time
import zlib

import move
from large_blobs import Films, film
from move import CAR, NOTE, RIG, SCRATCH, STAR, R, S, Y, cid_of, cid_text, encode, file_of
from server import Server, free_port

CHECKS = 90
LIMIT = 300_000_000
# What comes into memory as it is: a blob, and a repository.
BLOB, REPOSITORY = 8 << 20, 32 << 20
ACCOUNTS, EACH = 4, 12
OLD = "https://old.test"


async def ask(port, method, token, data, client, more=(), kind="application/x-thing"):
    """The status and the body of the answer, or (None, what went wrong)."""
    try:
        reader, writer = await asyncio.open_connection("127.0.0.1", port, limit=1 << 22)
    except OSError as error:
        return None, repr(error).encode()
    try:
        verb = "GET" if data is None else "POST"
        lines = [f"{verb} /xrpc/{method} HTTP/1.1", "Host: new.test", f"X-Forwarded-For: {client}", "Connection: close", f"Authorization: Bearer {token}", *more]
        lines += [] if data is None else [f"Content-Type: {kind}", f"Content-Length: {len(data)}"]
        writer.write("\r\n".join(lines).encode() + b"\r\n\r\n" + (data or b""))
        head = await reader.readuntil(b"\r\n\r\n")
        rest = await reader.read(-1)
        return int(head.split(b" ")[1]), rest
    except (OSError, EOFError) as error:
        return None, repr(error).encode()
    finally:
        writer.close()


class Elsewhere(move.Directory):
    """All other servers. What they send is packed, and says so."""

    def __init__(self):
        super().__init__()
        self.files, self.asked = {}, collections.Counter()

    async def serve(self, reader, writer):
        try:
            while True:
                head = (await reader.readuntil(b"\r\n\r\n")).decode("latin-1")
                method, target, _ = head.split("\r\n")[0].split(" ")
                headers = {name.lower(): value.strip() for name, _, value in (line.partition(":") for line in head.split("\r\n")[1:] if line)}
                body = await reader.readexactly(int(headers.get("content-length", 0)))
                start = next((start for start in self.files if target.startswith(start)), None)
                status, answer, more = (200, *self.files[start]) if start else self.answer(method, target, body)
                self.asked[start] += 1
                text = answer if isinstance(answer, bytes) else move.json.dumps(answer).encode() if status != 204 else b""
                writer.write(f"HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {len(text)}\r\n{more}\r\n".encode() + text)
        except (OSError, EOFError):
            pass
        finally:
            writer.close()


class Packed(Films):
    async def begin(self):
        self.world = Elsewhere()
        self.egress = await self.world.start()
        self.new = move.Place(self, "new", self.egress)
        more = {"HOSTNAME": "new.test", "APPVIEW": "did:web:view.test", "BLOB_LIMIT": LIMIT, "PASS_LIMIT": LIMIT, "PULL": "true", "SPACES": "true", "OAUTH": "true"}
        self.new.server = Server(self.binary, self.folder / "new", free_port(), self.egress, more={f"DIAMONDBACK_{name}": str(value) for name, value in more.items()})
        await self.new.start()
        self.people = [await self.sign_up(f"alice{number}") for number in range(ACCOUNTS)]

    async def at_once(self, what, method, data, wanted, most, more=("Content-Encoding: gzip",), kind="application/x-thing", each=EACH, people=None):
        """All send this at the same time. `wanted`: the statuses that may come. `most`: MB beside those of a process that has done nothing yet."""
        await self.new.kill()
        before, began = self.memory(is_new=True), time.monotonic()
        people = people or self.people
        bodies = data if isinstance(data, list) else [data] * each
        answers = await asyncio.gather(*(ask(self.port, method, token, body, f"10.5.{number}.1", more, kind) for number, (_, token) in enumerate(people) for body in bodies))
        await self.took(what, answers, wanted, most, before, began, f"{len(answers)} of {len(bodies[0]) >> 10} KB")
        return answers

    async def took(self, what, answers, wanted, most, before, began, sent):
        lives = self.new.server.process.returncode is None
        took = round(self.memory() - before) if lives else None
        said = collections.Counter(status for status, _ in answers)
        self.check(f"{what}: it lives", lives, True)
        self.check(f"{what}: what it answers", set(said) <= set(wanted), True)
        self.check(f"{what}: memory", took is not None and took <= most, True)
        print(f"{what}: {sent}, answered {dict(said)} in {time.monotonic() - began:.1f} s, {took} MB beside the {before:.0f} of a new process", flush=True)


def packed(size, times=1):
    data = gzip.compress(bytes(size), 9)
    for _ in range(times - 1):
        data = gzip.compress(data, 9)
    return data


async def blobs(run):
    upload = R + "uploadBlob"
    await run.at_once("blobs that become 300 MB", upload, packed(LIMIT - 1000), {413}, 200)
    await run.at_once("the same by deflate", upload, zlib.compress(bytes(LIMIT - 1000), 9), {413}, 200, more=("Content-Encoding: deflate",))
    await run.at_once("packed twice", upload, packed(LIMIT - 1000, 2), {413}, 200, more=("Content-Encoding: gzip, gzip",))
    await run.at_once("blobs that become 8 MiB", upload, [gzip.compress(film(100, seed) + bytes(BLOB - 100), 9) for seed in range(EACH)], {200, 503}, 300)
    await run.at_once("one byte more", upload, packed(BLOB + 1), {413}, 200)
    await run.at_once("8 MiB as they are", upload, [film(BLOB, seed) for seed in range(EACH)], {200, 429, 503}, 600, more=())


async def repositories(run):
    people = [await run.sign_up(f"mover{number}") for number in range(8)]
    for _, token in people:
        await run.new.post("off", S + "deactivateAccount", {}, token)
    run.steps -= len(people)
    for what, method, kind in (("repositories", R + "importRepo", CAR), ("repositories of spaces", "com.atproto.space.importRepo", STAR), ("the rest of spaces", "com.atproto.space.importSpaceMeta", STAR)):
        await run.at_once(f"{what} that become 300 MB", method, packed(LIMIT), {413, 503}, 400, kind=kind, people=people, each=3)
        await run.at_once(f"{what} that become 32 MiB", method, packed(REPOSITORY), {400, 413, 503}, 700, kind=kind, people=people, each=3)
    await run.at_once("a piece that is packed", R + "importRepo", packed(LIMIT), {413, 415}, 100, more=("Content-Encoding: gzip", "Upload-Complete: ?0"), kind=CAR, people=people, each=3)


async def json(run):
    body = gzip.compress(b'{"repo":"' + bytes([97]) * LIMIT + b'"}', 9)
    await run.at_once("JSON that becomes 300 MB", R + "createRecord", body, {413}, 100, kind="application/json")


async def fetched(run):
    """The old server has a repository that names many blobs, and sends something else for each of these. If that is packed nobody unpacks it, as a blob is what its CID says, and what is short enough for memory is
    there for a few at a time."""
    sent = f"{OLD}/xrpc/{Y}getBlob"
    names = [cid_text(cid_of(move.RAW, f"film {number}".encode())) for number in range(40)]
    for round_, (what, data, more, most) in enumerate((("fetched blobs that would become 300 MB", packed(LIMIT - 1000), "Content-Encoding: gzip\r\n", 50), ("fetched blobs of 8 MiB", film(BLOB, 1), "", 300))):
        people = [await run.sign_up(f"fetcher{round_}{number}") for number in range(4)]
        for did, token in people:
            await run.new.post("off", S + "deactivateAccount", {}, token)
            run.steps -= 1
            # The DID still says that it lives elsewhere.
            run.world.operations[did]["services"]["atproto_pds"]["endpoint"] = OLD
            film_of = lambda name: {"$type": "blob", "ref": {"$link": name}, "mimeType": "video/mp4", "size": 1000}  # noqa: E731
            records = {f"{NOTE}/{number:05}": encode({"$type": NOTE, "text": "a film", "film": film_of(name)}) for number, name in enumerate(names)}
            run.world.files[f"{OLD}/xrpc/{Y}getRepo?did={did}"] = (file_of(did, records)[0], "")
        run.world.files[sent] = (data, more)
        await run.new.kill()
        run.world.asked.clear()
        before, began = run.memory(is_new=True), time.monotonic()
        answers = [await ask(run.port, "at.hailey.diamondback.startPull", token, b"", "10.6.0.1") for _, token in people]
        for _, token in people:
            for _ in range(600):
                state = (await run.new.client.get("at.hailey.diamondback.getPull", token)).json()
                if state["state"] != "running":
                    break
                await asyncio.sleep(0.1)
            run.check(f"{what}: what is said of them", (state["state"], state["blobs"]["fetched"], state["blobs"]["missing"]), ("done", 0, len(names)))
        await run.took(what, answers, {200}, most, before, began, f"{run.world.asked[sent]} of {len(data) >> 10} KB")


async def passed_on(run):
    """What goes on to another server and what comes from there is here only in pieces, also if the operator lets much through (PASS_LIMIT)."""
    method, data = "app.bsky.video.example", film(100_000_000, 1)
    run.world.files[f"https://view.test/xrpc/{method}"] = (data, "")
    await run.at_once("100 MB that go on, and as much that comes back", method, data, {200, 503}, 200, more=(), each=2)


async def answers(run):
    """What the AppView answers is read here, and not only passed on, if the account has written something that it may lack."""
    feed = b'{"feed":[' + b",".join([b"{}"] * 100_000) + b'],"cursor":"' + bytes([97]) * (LIMIT // 100) + b'"}'
    long = feed[:-2] + bytes([97]) * (6 << 20) + b'"}'
    post = {"$type": "app.bsky.feed.post", "text": "new", "createdAt": "2026-01-01T00:00:00.000Z"}
    for what, data in (("answers that become 300 MB", packed(LIMIT)), ("answers that become 4 MB", gzip.compress(feed, 9)), ("answers of 10 MB", long)):
        more = "Content-Encoding: gzip\r\n" if data[:2] == b"\x1f\x8b" else ""
        await run.new.kill()
        rev = (await run.new.client.get(Y + "getLatestCommit", did=run.people[-1][0])).json()["rev"]
        run.world.files["https://view.test/xrpc/app.bsky.feed.getTimeline"] = (data, f"atproto-repo-rev: {rev}\r\n{more}")
        for did, token in run.people:
            await run.new.client.post(R + "createRecord", {"repo": did, "collection": post["$type"], "record": post}, token)
        before, began = run.memory(is_new=True), time.monotonic()
        said = await asyncio.gather(*(ask(run.port, "app.bsky.feed.getTimeline", token, None, f"10.5.{number}.1", ("Accept-Encoding: gzip",)) for number, (_, token) in enumerate(run.people) for _ in range(EACH)))
        await run.took(what, said, {200}, 500, before, began, f"{len(said)} of {len(data) >> 10} KB")
        # A longer answer than 4 MB goes on as it came. So the second one shows that such answers are read at all.
        if what == "answers that become 4 MB":
            run.check(f"{what}: they are read", run.memory() - before > 10, True)


SCENES = {"blobs": blobs, "repositories": repositories, "json": json, "fetched": fetched, "answers": answers, "passed_on": passed_on}


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=pathlib.Path, default=RIG / "target/debug/diamondback")
    parser.add_argument("--folder", type=pathlib.Path, default=SCRATCH.with_name("packed"), help="for the server's state and its log")
    parser.add_argument("--only", nargs="*", choices=SCENES)
    options = parser.parse_args()
    run = Packed(options.binary.resolve(), options.folder.resolve())
    await run.begin()
    try:
        for name, scene in SCENES.items():
            if not options.only or name in options.only:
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
