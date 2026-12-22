#!/usr/bin/env python3
"""A bucket whose answers are a stranger's: empty, cut, far too long, not HTTP, with dates, sizes and names that nobody would write (bucket.py, --wild). A mistake in a thread of the backup would end the whole server,
so this asks again and again whether it is still there, and whether the commands end with a reason. When the bucket is itself again, the backup has to become whole by itself, and a restore has to have everything.

    tools/rig/build.py --real store build
    tools/backup/stranger.py [--binary FILE] [--wild 0.5] [--rounds 4] [--seconds 15]
"""

import argparse
import asyncio
import json
import os
import pathlib
import random
import secrets
import shutil
import signal
import subprocess
import sys
import threading
import time
import urllib.request

HERE = pathlib.Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent / "rig/crash"), str(HERE.parent)]

import bucket  # noqa: E402
from after import RIG  # noqa: E402
from data import decode, read_car  # noqa: E402
from kills import Outside  # noqa: E402
from server import Server, free_port  # noqa: E402
from wire import Client, NoAnswer  # noqa: E402

FOLDER = pathlib.Path(os.environ.get("TMPDIR", RIG.parent / "tmp")) / "backup-stranger"
NAMES = [f"somebody{number}" for number in range(6)]


class Stranger:
    def __init__(self, args):
        self.args, self.key, self.first = args, secrets.token_hex(32), None
        self.port, self.bad = free_port(), []

    def wrong(self, what):
        self.bad.append(what)
        print(f"WRONG {what}", flush=True)

    def server(self, data):
        (FOLDER / data).mkdir(parents=True, exist_ok=True)
        server = Server(self.args.binary, FOLDER / data, self.port, self.egress, more=self.settings())
        if self.first:
            server.environment |= {name: value for name, value in self.first.environment.items() if "BACKUP" not in name and not name.endswith("_DATA")}
        self.first = self.first or server
        return server

    def settings(self):
        its = {"BUCKET": f"{self.url}/bucket", "ACCESS_KEY": "key", "SECRET_KEY": "secret", "REGION": "local", "PREFIX": "", "KEY": self.key, "KEEP": 1}
        return {f"DIAMONDBACK_BACKUP_{name}": str(value) for name, value in its.items()}

    def wild(self, part):
        urllib.request.urlopen(urllib.request.Request(f"{self.url}/_/faults", json.dumps({"wild": part}).encode())).read()

    async def command(self, *words):
        names = ("ROTATION_KEY", "SESSION_SECRET", "ADMIN_PASSWORD", "EGRESS")
        environment = self.settings() | {name: value for name, value in self.first.environment.items() if name.endswith(names)}
        process = await asyncio.create_subprocess_exec(self.args.binary, *words, env=environment, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        try:
            said = (await asyncio.wait_for(process.communicate(), self.args.seconds * 2))[0].decode(errors="replace")
        except TimeoutError:
            # It may ask for hours, as it is told to be patient. That is no mistake.
            process.kill()
            await process.wait()
            return None, ""
        if process.returncode not in (0, 1, 2, 3) or "panicked" in said:
            self.wrong(f"{' '.join(words)} ended with {process.returncode}: {said[-500:]}")
        return process.returncode, said

    def is_there(self, server, when):
        if server.process.returncode is None:
            return True
        self.wrong(f"THE SERVER ISN'T THERE ANY MORE, {when}: {server.process.returncode}. {server.log.read_bytes()[-800:].decode(errors='replace')}")
        return False

    async def write(self, account, stop):
        """Posts, and now and then a picture, for as long as it goes."""
        client = Client(self.port, "10.4.0.2")
        while not stop.is_set():
            try:
                record = {"$type": "app.bsky.feed.post", "text": secrets.token_hex(20), "createdAt": "2026-01-01T00:00:00Z"}
                if random.random() < 0.05:
                    picture = b"\x89PNG\r\n\x1a\n" + random.randbytes(random.choice([1000, 5 << 20]))
                    answer = await client.ask("POST", "/xrpc/com.atproto.repo.uploadBlob", picture, account["accessJwt"], "image/png")
                    record["embed"] = {"$type": "app.bsky.embed.images", "images": [{"alt": "", "image": answer.json()["blob"]}]}
                await client.post("com.atproto.repo.createRecord", {"repo": account["did"], "collection": "app.bsky.feed.post", "record": record}, account["accessJwt"])
            except (OSError, NoAnswer, KeyError, asyncio.IncompleteReadError):
                client.close()
                client = Client(self.port, "10.4.0.2")
                await asyncio.sleep(0.1)
            await asyncio.sleep(0.02)
        client.close()

    async def report(self):
        client = Client(self.port, "10.4.0.1")
        try:
            return (await client.ask("GET", "/operator/backup", token=self.first.admin)).json()["backups"][0]
        finally:
            client.close()

    async def well(self, server, seconds=150):
        end, last = time.monotonic() + seconds, None
        while time.monotonic() < end and server.process.returncode is None:
            last = await self.report()
            # Names that it has made up are remembered for a day.
            if last["state"] in ("well", "strangers") and last["bytesAtRisk"] == 0:
                return True
            await asyncio.sleep(0.2)
        self.wrong(f"the backup isn't whole after {seconds} s: {last}")
        return False

    async def roots(self):
        client, its = Client(self.port, "10.4.0.1"), {}
        for name, account in self.accounts.items():
            answer = await client.get("com.atproto.sync.getRepo", did=account["did"])
            roots, blocks = read_car(answer.body)
            its[name] = bytes(decode(blocks[roots[0]])["data"])
        client.close()
        return its

    async def run(self):
        shutil.rmtree(FOLDER, ignore_errors=True)
        FOLDER.mkdir(parents=True)
        kept = bucket.serve(bucket.arguments().parse_args(["--port", "0"]))
        self.url = f"http://127.0.0.1:{kept.server_address[1]}"
        threading.Thread(target=kept.serve_forever, daemon=True).start()
        world = Outside(random.Random(1))
        world.store = self.url
        self.egress = await world.start()
        server = self.server("first")
        await server.start()
        client = Client(self.port, "10.4.0.1")
        self.accounts = {}
        for name in NAMES:
            answer = await client.post("com.atproto.server.createAccount", {"handle": f"{name}.pds.test", "email": f"{name}@mail.test", "password": "a password"})
            self.accounts[name] = answer.json()
            assert answer.status == 200, answer.body
        client.close()
        await self.well(server)
        for number in range(1, self.args.rounds + 1):
            stop = asyncio.Event()
            writers = [asyncio.create_task(self.write(account, stop)) for account in self.accounts.values()]
            self.wild(self.args.wild)
            asked = [asyncio.create_task(self.command("check-backup", "--all")), asyncio.create_task(self.command("restore", "--no-wait", str(FOLDER / f"wild{number}/data")))]
            end = time.monotonic() + self.args.seconds
            while time.monotonic() < end and self.is_there(server, "while it runs"):
                await asyncio.sleep(0.2)
            if number % 2 == 0:
                # Also at the end and at the start it needs the bucket.
                server.signal(signal.SIGTERM if number % 4 else signal.SIGKILL)
                ended = await server.end()
                if ended not in (0, -signal.SIGKILL):
                    self.wrong(f"it ended with {ended}")
                if await server.start() is None:
                    self.is_there(server, "at its start")
                    await server.start()
            await asyncio.gather(*asked)
            if not self.is_there(server, "behind the commands"):
                return
            self.wild(0)
            stop.set()
            await asyncio.gather(*writers)
            await self.well(server)
            its = await self.roots()
            # The store writes something of its own when it closes, and the restored server doesn't begin if that came later.
            server.signal(signal.SIGTERM)
            await server.end()
            status, said = await self.command("check-backup", "--all")
            if status != 0:
                self.wrong(f"check-backup --all: {status} {said[-500:]}")
            back = FOLDER / f"back{number}/data"
            status, said = await self.command("restore", "--no-wait", str(back))
            if status != 0:
                self.wrong(f"restore: {status} {said[-500:]}")
            server = self.server(f"back{number}")
            if await server.start() is None:
                self.is_there(server, "as the restored one")
                return
            if (now := await self.roots()) != its:
                self.wrong(f"the restored server has other repositories: {[name for name in its if its[name] != now[name]]}")
            await self.well(server)
            text = server.log.read_bytes() + b"".join(path.read_bytes() for path in FOLDER.glob("*/server.log"))
            if b"panicked" in text:
                self.wrong(f"a thread has ended: {text[text.index(b'panicked') - 200:][:800].decode(errors='replace')}")
            print(f"round {number}: {kept.counts['wild']} strange answers so far, {kept.counts['lists of one thing']} lists of one thing, {len(kept.bucket.objects)} objects", flush=True)
            shutil.rmtree(FOLDER / f"wild{number}", ignore_errors=True)
        server.signal(signal.SIGTERM)
        await server.end()


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", default=str(RIG / "target/debug/diamondback"))
    parser.add_argument("--wild", type=float, default=0.5, help="a part of the answers")
    parser.add_argument("--rounds", type=int, default=4)
    parser.add_argument("--seconds", type=int, default=15)
    test = Stranger(parser.parse_args())
    await test.run()
    print("nothing wrong" if not test.bad else f"{len(test.bad)} WRONG")
    sys.exit(1 if test.bad else 0)


if __name__ == "__main__":
    asyncio.run(main())
