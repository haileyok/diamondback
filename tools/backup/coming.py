#!/usr/bin/env python3
"""One account brings a large repository, and its files take their time to the backup. Nobody else's writes may wait for that: if the machine is lost meanwhile, a restore has all that others have written until a moment before, and that account is
off. The restore says at which moment it was whole, and that is the one before the import. `safeAt` stays in front of the import until its files are there, and then a restore has all of it.

    tools/rig/build.py --real store build && go build -C tools/import -o TOOL .
    tools/backup/coming.py --binary $RIG/target/debug/diamondback --import TOOL [--records 250000] [--rate 1000000]

Each check prints a line. The exit status is 0 if all went as expected.
"""

import argparse
import asyncio
import os
import pathlib
import random
import re
import shutil
import signal
import subprocess
import sys
import time

HERE = pathlib.Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent / "rig/crash"), str(HERE.parent)]

import after  # noqa: E402
from after import RIG, Directory, Tests, check, checks, posts_of  # noqa: E402
from wire import Client  # noqa: E402

FOLDER = after.FOLDER = after.FOLDER.with_name(f"backup-coming-{os.getpid()}")


class Coming(Tests):
    async def writes(self, account, done):
        """Somebody else, who writes five times in a second and notes when each was answered."""
        client = Client(self.port, "10.4.0.7")
        while not self.is_over:
            record = {"$type": "app.bsky.feed.post", "text": str(len(done)), "createdAt": "2026-01-01T00:00:00Z"}
            answer = await client.post("com.atproto.repo.createRecord", {"repo": account["did"], "collection": "app.bsky.feed.post", "record": record}, account["accessJwt"])
            assert answer.status == 200, answer.body
            done.append(time.time())
            await asyncio.sleep(0.2)
        client.close()

    async def look(self, data, moved, other, turns_on=False):
        """What a restored server has of both."""
        server = await self.to_look_at(data)
        assert await server.start(), server.said()
        if turns_on:
            # An older point ends all sessions.
            session = (await self.client.post("com.atproto.server.createSession", {"identifier": moved["did"], "password": "a password"})).json()
            assert (await self.client.post("com.atproto.server.activateAccount", None, session["accessJwt"])).status == 200
        _, root = await self.repository(moved["did"])
        posts, cursor = set(), None
        while True:
            answer = await self.client.get("com.atproto.repo.listRecords", repo=other["did"], collection="app.bsky.feed.post", limit=100, **({"cursor": cursor} if cursor else {}))
            posts |= {int(text) for text in posts_of(answer)}
            cursor = answer.json().get("cursor")
            if not cursor:
                break
        server.signal(signal.SIGTERM)
        await server.end()
        self.client.close()
        return root, posts

    async def run(self, tool, records, rate):
        shutil.rmtree(FOLDER, ignore_errors=True)
        (FOLDER / "target").mkdir(parents=True)
        self.world = Directory(random.Random(1))
        self.egress = await self.world.start()
        self.client = Client(self.port, "10.4.0.1")
        server = self.server("first", BACKUP_RATE=rate)
        assert await server.start()
        accounts = {}
        for name in ("moved", "somebody"):
            answer = await self.client.post("com.atproto.server.createAccount", {"handle": f"{name}.pds.test", "email": f"{name}@mail.test", "password": "a password"})
            assert answer.status == 200, answer.body
            accounts[name] = answer.json()
        moved, other = accounts["moved"], accounts["somebody"]
        assert await self.post(moved, "before the import") == 200
        _, before = await self.repository(moved["did"])
        assert (await self.client.post("com.atproto.server.deactivateAccount", {}, moved["accessJwt"])).status == 200
        await self.until("the backup is whole", lambda it: it["backups"][0]["state"] == "well" and it["backups"][0]["bytesAtRisk"] == 0)

        car = FOLDER / "import.car"
        subprocess.run([tool, "make", "-did", moved["did"], "-records", str(records), "-file", car], check=True, stdout=subprocess.DEVNULL)
        size = car.stat().st_size
        self.is_over, done = False, []
        writing = asyncio.create_task(self.writes(other, done))
        began = time.monotonic()
        process = await asyncio.create_subprocess_exec("curl", "-s", "-S", "-o", FOLDER / "said", "-w", "%{http_code}", "-T", car, "-X", "POST", "-H", "Expect:", "-H", "X-Forwarded-For: 10.4.0.8", "-H", f"Authorization: Bearer {moved['accessJwt']}", "-H", "Content-Type: application/vnd.ipld.car", f"http://127.0.0.1:{self.port}/xrpc/com.atproto.repo.importRepo", stdout=subprocess.PIPE)
        status = (await process.communicate())[0].decode()
        took = time.monotonic() - began
        check(status == "200", f"an import of {size >> 20} MB is done after {took:.0f} s: {status} {(FOLDER / 'said').read_text()[:200]}")
        assert (await self.client.post("com.atproto.server.activateAccount", None, moved["accessJwt"])).status == 200
        _, imported = await self.repository(moved["did"])
        # Longer than any piece of the log takes, and not as long as the files do.
        await asyncio.sleep(6)
        state = (await self.report())["backups"][0]
        account = state.get("waitsForAccount")
        check("waitsForAccount" in state, f"its files are still on their way to the backup, and GET /operator/backup says so: account {state.get('waitsForAccount')}, {state['secondsAtRisk']} s at risk, {state['state']}")
        said, status = await self.run_command("check-backup")
        check(status == 0 and "is still on its way" in said, f"check-backup too, and nothing else is missing: {[line for line in said.splitlines() if 'on its way' in line or 'MISSING' in line]}")
        server.signal(signal.SIGKILL)
        killed = time.time()
        self.is_over = True
        await asyncio.gather(writing, return_exceptions=True)
        await server.end()
        self.client.close()

        said, status = await self.run_command("restore", str(FOLDER / "lost/data"))
        named = re.findall(r"ACCOUNT \d+ \((\S+)\) ISN'T WHOLE: .*--before (\S+) ANOTHER_FOLDER", said)
        check(status == 4 and [one[0] for one in named] == [moved["did"]] and "ALL IS THERE BUT FOR 1 ACCOUNTS" in said.splitlines()[-1], f"the machine is lost, and a restore names this one account: {status} {named}")
        root, posts = await self.look("lost", moved, other)
        check(root == 400, f"that is off: {root}")
        said, status = await self.run_command("restore", "--before", named[0][1], str(FOLDER / "then/data"))
        root, _ = await self.look("then", moved, other, turns_on=True)
        check(status == 0 and root == before, f"and at that moment it is as it was before the import: {status}")
        # One a second goes out.
        lost = [killed - at for number, at in enumerate(done) if number not in posts]
        # The log waits two seconds for the files, and a busy machine takes its time too.
        check(max(lost, default=0) < 6, f"and of what others have written meanwhile {len(posts)} of {len(done)} are there, up to {max(lost, default=0):.1f} s before the end")
        check(max(killed - at for at in done) > took, "that was longer than the import took")

        # The server wasn't lost after all. It starts again, and the files get there.
        assert await server.start()
        state = await self.until("all is there", lambda it: it["backups"][0]["state"] == "well" and it["backups"][0]["bytesAtRisk"] == 0 and it["backups"][0]["secondsAtRisk"] <= 2, 60 + 3 * size / rate)
        day = state["backups"][0]["lastDay"]
        check(day["most"][0]["account"] == account and day["most"][0]["bytes"] > day["sent"] // 2 > size // 4, f"GET /operator/backup says who brought the most of it: {day}")
        server.signal(signal.SIGTERM)
        await server.end()
        self.client.close()
        said, status = await self.run_command("restore", str(FOLDER / "whole/data"))
        root, posts = await self.look("whole", moved, other)
        check(status == 0 and root == imported and len(posts) >= len(done), f"once they are there it is as after the import, and nobody has lost anything: {status}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=pathlib.Path, default=RIG / "target/debug/diamondback")
    parser.add_argument("--import", dest="tool", type=pathlib.Path, required=True)
    # Fewer fit into one batch, which goes through the log.
    parser.add_argument("--records", type=int, default=250_000)
    parser.add_argument("--rate", type=int, default=1_000_000)
    args = parser.parse_args()
    asyncio.run(Coming(args.binary).run(args.tool, args.records, args.rate))
    print(f"{checks[0]} as expected, {checks[1]} not")
    sys.exit(1 if checks[1] else 0)
