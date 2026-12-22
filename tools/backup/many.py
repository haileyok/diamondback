#!/usr/bin/env python3
"""A server that may not remove anything leaves a small piece of the log in its bucket every few seconds, and a busy one has millions of them after some months. This puts the names of so many into a bucket, inside of larger pieces that have the
same, and looks how long the commands and a start take then, and how much memory: a list has to be read as it comes, whatever its length is.

    tools/backup/many.py --binary $RIG/../plants/aged-rattle [--names 2000000]        # plants.py --rattle COMPILER aged: its log's files last a minute, and not six hours

The exit status is 0 if everything works, with no more than --most MB.
"""

import argparse
import asyncio
import bisect
import hashlib
import hmac
import json
import os
import pathlib
import random
import re
import secrets
import shutil
import signal
import subprocess
import sys
import threading
import time

HERE = pathlib.Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent / "rig/crash"), str(HERE.parent)]

import bucket  # noqa: E402
from after import RIG, check, checks  # noqa: E402
from kills import Outside  # noqa: E402
from server import Server, free_port  # noqa: E402
from wire import Client  # noqa: E402

FOLDER = pathlib.Path(os.environ.get("TMPDIR", RIG.parent / "tmp")) / f"backup-many-{os.getpid()}"


class Handler(bucket.Handler):
    """Its lists have names that stand for no object, and it finds a page of them without looking at all."""

    def list(self, query):
        prefix, after = query.get("prefix", [""])[0], query.get("start-after", [""])[0]
        store, many = self.server.bucket, self.server.many
        with store.lock:
            ours = sorted(name for name in store.objects if name.startswith(prefix) and name > after)[:1001]
            place = bisect.bisect_right(many, max(after, prefix))
            more = [name for name in many[place : place + 1001] if name.startswith(prefix)]
            found = sorted({*ours, *more})
            some = {name: store.objects.get(name, (None, 900, "x", self.server.began)) for name in found[:1001]}
        self.server.pages += 1
        real, store.objects = store.objects, some
        try:
            return super().list(query)
        finally:
            store.objects = real


async def run(args):
    shutil.rmtree(FOLDER, ignore_errors=True)
    FOLDER.mkdir(parents=True)
    port, key = free_port(), secrets.token_hex(32)
    there = bucket.serve(argparse.Namespace(unix=None, port=port, folder=None, plain=False, refuse_conditions=False, no_deletes=True, skew=0, slow="", stall_seconds=400, **dict.fromkeys(bucket.FAULTS, 0)))
    there.RequestHandlerClass, there.many, there.pages, there.began = Handler, [], 0, time.time() - 3 * 86400
    threading.Thread(target=there.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{port}"
    world = Outside(random.Random(1))
    world.store = url
    egress = await world.start()
    settings = {"BUCKET": f"{url}/bucket", "ACCESS_KEY": "key", "SECRET_KEY": "secret", "REGION": "local", "KEY": key, "DELETES": "false", "EVERY": 1}
    settings = {f"DIAMONDBACK_BACKUP_{name}": str(value) for name, value in settings.items()}
    server = Server(args.binary, FOLDER, free_port(), egress, more=settings)
    assert await server.start(), server.said()
    client = Client(server.port, "10.4.0.1")
    account = (await client.post("com.atproto.server.createAccount", {"handle": "somebody.pds.test", "email": "somebody@mail.test", "password": "a password"})).json()

    def pieces():
        return [name for name in there.bucket.objects if name.startswith("log/")]

    def spans():
        return [tuple(int(part, 16) for part in name.split("/")[2].split("-")[:4]) for name in pieces()]

    # Until some small ones have gone into a larger one.
    end = time.monotonic() + 300
    while time.monotonic() < end:
        for _ in range(8):
            record = {"$type": "app.bsky.feed.post", "text": "x" * 250, "createdAt": "2026-01-01T00:00:00Z"}
            await client.post("com.atproto.repo.createRecord", {"repo": account["did"], "collection": "app.bsky.feed.post", "record": record}, account["accessJwt"])
        its = spans()
        large = [one for one in its if sum(one[0] <= other[0] and other[1] <= one[1] for other in its) > 10]
        if large:
            break
        await asyncio.sleep(0.2)
    client.close()
    server.signal(signal.SIGTERM)
    await server.end()
    check(bool(large), f"small pieces go into larger ones and stay: {len(pieces())} pieces")

    # What the program calls them (crates/backup/src/seal.rt, names.rt).
    tags = hmac.new(bytes.fromhex(key), b"diamondback backup, tags", hashlib.sha256).digest()
    many, dice = set(), random.Random(2)
    began = time.monotonic()
    while len(many) < args.names:
        start, stop, at, sure = dice.choice(large)
        a = dice.randrange(start, stop - 1)
        name = f"log/00000001/{a:016x}-{dice.randrange(a + 1, stop):016x}-{at:012x}-{sure:012x}"
        many.add(f"{name}-{hmac.new(tags, name.encode(), hashlib.sha256).hexdigest()[:16]}")
    with there.bucket.lock:
        there.many = sorted(many)
    print(f"      {len(many)} more names after {time.monotonic() - began:.0f} s", flush=True)
    del many

    environment = settings | {"DIAMONDBACK_EGRESS": f"127.0.0.1:{egress}"} | {name: value for name, value in server.environment.items() if name.endswith(("ROTATION_KEY", "SESSION_SECRET", "ADMIN_PASSWORD"))}
    for words, wanted in ((["check-backup"], "all that is needed is there"), (["restore", "--no-wait", str(FOLDER / "back")], "IS THERE")):
        there.pages, began = 0, time.monotonic()
        with open(FOLDER / "said", "wb") as file:
            process = await asyncio.create_subprocess_exec(*args.around, args.binary, *words, env=environment, stdout=file, stderr=subprocess.STDOUT)
            most = 0
            while process.returncode is None:
                most = max(most, memory(process.pid))
                try:
                    await asyncio.wait_for(process.wait(), 0.2)
                except TimeoutError:
                    pass
        said = (FOLDER / "said").read_text()
        freed = re.search(r"(\d+) objects with", said)
        check(process.returncode == 0 and wanted in said and most < args.most, f"{words[0]}: {time.monotonic() - began:.0f} s, {there.pages} pages of names, {most} MB of memory{f', {freed[1]} objects could go' if freed else ''}: {said.strip().splitlines()[-1][:200]}")
    there.pages, began = 0, time.monotonic()
    took = await server.start()
    client = Client(server.port, "10.4.0.1")
    state = {}
    while state.get("state") != "well" and time.monotonic() - began < 300:
        await asyncio.sleep(0.5)
        state = (await client.ask("GET", "/operator/backup", token=server.admin)).json()["backups"][0]
    check(state["state"] == "well", f"a start: it answers after {took:.1f} s, and its backup is well after {time.monotonic() - began:.0f} s, with {there.pages} pages of names and {memory(server.process.pid)} MB: {json.dumps(state)[:200]}")
    client.close()
    server.signal(signal.SIGTERM)
    await server.end()
    there.shutdown()


def memory(pid):
    """The most that it has had, in MB."""
    try:
        return int(re.search(r"VmHWM:\s+(\d+)", pathlib.Path(f"/proc/{pid}/status").read_text())[1]) >> 10
    except (OSError, TypeError):
        return 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=pathlib.Path, default=RIG.parent / "plants/aged-rattle")
    parser.add_argument("--names", type=int, default=2_000_000)
    parser.add_argument("--most", type=int, default=400, help="MB")
    args = parser.parse_args()
    args.around = []
    asyncio.run(run(args))
    print(f"{checks[0]} as expected, {checks[1]} not")
    sys.exit(1 if checks[1] else 0)
