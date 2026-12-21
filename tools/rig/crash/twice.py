#!/usr/bin/env python3
"""A write that finds its work already done may be answered only once that work is on disk.

    tools/rig/build.py --real store build
    tools/rig/crash/twice.py [--binary PATH] [--tries N] [--sync-ms MS] [--once]

While the disk is busy with another write, one request comes twice at once. The first one that is answered has the server killed. Whatever that answer
said has to be so after the next start. The exit status is 1 if it isn't.
"""

import argparse
import asyncio
import os
import pathlib
import random
import shutil
import signal
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2]))
import paths  # noqa: E402
from server import Server, free_port
from wire import Client, NoAnswer, World

RIG = pathlib.Path(os.environ.get("RIG", paths.WORK / "rig/build"))
SCRATCH = pathlib.Path(os.environ.get("TMPDIR", RIG.parent / "tmp")) / "twice"
NOTE = "com.example.crash.note"
WAYS = ["deleteRecord", "putRecord", "deleteSession"]


async def once(args, way):
    """What the first answer was, and what is wrong after the restart, if anything."""
    shutil.rmtree(SCRATCH, ignore_errors=True)
    SCRATCH.mkdir(parents=True)
    world = World(random.Random(1))
    server = Server(args.binary, SCRATCH, free_port(), await world.start(), args.sync_ms)
    if await server.start() is None:
        sys.exit(f"the server doesn't start: {server.said()}")
    clients = [Client(server.port, f"10.0.0.{number}") for number in range(1, 4)]
    me = (await clients[0].post("com.atproto.server.createAccount", {"handle": "alice.pds.test", "email": "a@mail.test", "password": "pw"})).json()
    key = {"repo": me["did"], "collection": NOTE, "rkey": "k"}
    assert (await clients[0].post("com.atproto.repo.putRecord", {**key, "record": {"n": 1}}, me["accessJwt"])).status == 200
    path, body, token = {
        "deleteRecord": ("com.atproto.repo.deleteRecord", key, me["accessJwt"]),
        "putRecord": ("com.atproto.repo.putRecord", {**key, "record": {"n": 2}}, me["accessJwt"]),
        "deleteSession": ("com.atproto.server.deleteSession", None, me["refreshJwt"]),
    }[way]
    answers = []

    async def ask(client, *request, is_it=True):
        try:
            answer = await client.post(*request)
        except NoAnswer:
            return
        if is_it:
            server.signal(signal.SIGKILL)
            answers.append(answer)

    # So that each has its connection.
    await asyncio.gather(*(client.get("com.atproto.server.describeServer") for client in clients))
    other = {**key, "rkey": "other", "record": {"n": 1}}
    busy = asyncio.create_task(ask(clients[2], "com.atproto.repo.putRecord", other, me["accessJwt"], is_it=False))
    await asyncio.sleep(0.002)
    await asyncio.gather(*(ask(client, path, body, token) for client in clients[: 1 if args.once else 2]))
    await busy
    await server.end()

    assert await server.start() is not None, server.said()
    client = Client(server.port, "10.0.0.1")
    if way == "deleteSession":
        after = await client.post("com.atproto.server.refreshSession", None, me["refreshJwt"])
        is_kept = after.status != 200
    else:
        after = await client.get("com.atproto.repo.getRecord", **key)
        is_kept = after.status == 400 if way == "deleteRecord" else after.status == 200 and after.json()["value"]["n"] == 2
    server.signal(signal.SIGKILL)
    await server.end()
    is_told = any(answer.status == 200 for answer in answers)
    return is_told, is_told and not is_kept, f"answered {answers[0].status} {answers[0].body.decode()[:60]!r}, and after the restart {after.status} {after.body.decode()[:120]}" if answers else ""


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", default=str(RIG / "target/debug/diamondback"))
    parser.add_argument("--tries", type=int, default=6)
    parser.add_argument("--sync-ms", type=float, default=50)
    parser.add_argument("--once", action="store_true", help="a control: the request comes only once, and nothing may be lost")
    args = parser.parse_args()
    lost = 0
    for way in WAYS:
        tries = [await once(args, way) for _ in range(args.tries)]
        bad = [text for _, is_lost, text in tries if is_lost]
        lost += len(bad)
        print(f"{way}: {sum(is_told for is_told, *_ in tries)} of {len(tries)} were acknowledged, {len(bad)} of those were lost" + (f". The first: {bad[0]}" if bad else ""))
    sys.exit(1 if lost else 0)


if __name__ == "__main__":
    asyncio.run(main())
