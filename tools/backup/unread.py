#!/usr/bin/env python3
"""Something that the server's own disk doesn't give any more: a blob, one of an account's two files, the newest checkpoint. That thing alone isn't in the backup then, and everybody is told which it is: the operator, the log, check-backup
and whoever restores. It must hold up neither the first backup, nor the log, nor anybody's later writes. Once it can be read again it gets there by itself.

    tools/rig/build.py --real store build && tools/rig/crash/plants.py small
    tools/backup/unread.py --binary $RIG/../plants/small        # small limits, or no account has two files so soon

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
import sys
import time

HERE = pathlib.Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent / "rig/crash"), str(HERE.parent)]

import after  # noqa: E402
from after import RIG, Directory, Tests, check, checks  # noqa: E402
from wire import Client  # noqa: E402

FOLDER = after.FOLDER = after.FOLDER.with_name(f"backup-unread-{os.getpid()}")


class Unread(Tests):
    def files(self, kind):
        """Those of the accounts, and the newest first."""
        if kind == "blob":
            found = [path for path in (FOLDER / "first/data/blobs").rglob("*") if path.is_file()]
        elif kind == "checkpoint":
            found = list((FOLDER / "first/data/store/index").glob("*.index"))
        else:
            found = [path for path in (FOLDER / "first/data/store/accounts").rglob(f"*.{kind}") if not path.name.startswith("00000000-")]
        return sorted(found, key=lambda path: path.stat().st_mtime, reverse=True)

    async def run_command(self, *words, **more):
        # The first server had no backup yet.
        return await super().run_command(*words, **({"DIAMONDBACK_BACKUP_FOLDER": str(FOLDER / "target"), "DIAMONDBACK_BACKUP_KEY": self.key} | more))

    async def write(self, accounts, count):
        for number in range(count):
            for account in accounts:
                # A small store says now and then that it has to catch up.
                record = {"$type": "app.bsky.feed.post", "text": f"post {number} " + "x" * 200, "createdAt": "2026-01-01T00:00:00Z"}
                body = {"repo": account["did"], "collection": "app.bsky.feed.post", "record": record}
                while (answer := await self.client.post("com.atproto.repo.createRecord", body, account["accessJwt"])).status == 503:
                    await asyncio.sleep(0.05)
                assert answer.status == 200, answer.body

    def server(self, data, **more):
        server = super().server(data, **more)
        # What was said in the scenes before.
        server.read = server.log.stat().st_size if server.log.exists() else 0
        return server

    async def scene(self, kind, is_running):
        how = f"{kind}, {'while the server runs' if is_running else 'from its start on'}"
        shutil.rmtree(FOLDER / "target", ignore_errors=True)
        (FOLDER / "target").mkdir()
        # A first backup, of a server that has been there for a while.
        self.client.close()
        if is_running:
            os.rename(FOLDER / "target", FOLDER / "away")
            old = self.files(kind)[:1]
            server = self.server("first")
            assert await server.start()
            # A store that was killed writes a checkpoint soon after its start. The one before that may be open already, to be sent, and then its bytes come all the same.
            end = time.monotonic() + 30
            while kind == "checkpoint" and self.files(kind)[:1] == old and time.monotonic() < end:
                await asyncio.sleep(0.01)
        path = self.files(kind)[0]
        path.chmod(0)
        if is_running:
            os.rename(FOLDER / "away", FOLDER / "target")
        else:
            server = self.server("first")
            assert await server.start()
        name = path.name if kind == "blob" else str(path.relative_to(FOLDER / "first/data/store"))
        account = None if kind == "checkpoint" else int(path.parent.name if kind == "blob" else path.name.split("-")[0], 10 if kind == "blob" else 16)
        others = [one for number, one in self.numbers.items() if number != account]
        began = time.monotonic()
        # The store throws away a checkpoint that it can't read at its start, and nobody lacks it.
        wanted = "well" if kind == "checkpoint" and not is_running else "lacking"
        state = await self.until(f"{how}: the rest is there", lambda it: it["backups"][0]["state"] == wanted and it["backups"][0]["bytesAtRisk"] == 0, 60)
        lacks = state["backups"][0].get("lacks", [])
        count = len(lacks)
        # Without one of its files nobody can read the account's rows either, unless the store has it open.
        lacks = [one for one in lacks if "rows" not in one]
        check(wanted == "well" or [one.get(kind if kind in ("blob", "checkpoint") else "file") for one in lacks] == [name] and lacks[0].get("account") == account and state["backups"][0]["lacking"] == count <= (1 if kind in ("blob", "checkpoint") else 2), f"{how}: after {time.monotonic() - began:.0f} s all else is there, and GET /operator/backup names it: {lacks}")
        if kind == "checkpoint" and is_running:
            # The next one takes its place as soon as there is enough to write, and then nobody lacks it any more. So the log is asked before that.
            while time.monotonic() - began < 60 and not any(b"CAN'T" in line and name.encode() in line for line in server.log.read_bytes()[server.read:].splitlines()):
                await asyncio.sleep(0.05)
        or_well = ["well"] if kind == "checkpoint" else []
        begun = time.monotonic()
        await self.write(others, 5)
        await self.until(f"{how}: what others write is there", lambda it: it["backups"][0]["state"] in (wanted, *or_well) and it["backups"][0]["bytesAtRisk"] == 0 and it["backups"][0]["secondsAtRisk"] <= 2, 30)
        check(time.monotonic() - begun < 20, f"{how}: what others write gets there as before, after {time.monotonic() - begun:.0f} s")
        lines = [line for line in server.said() if "CAN'T" in line]
        check(wanted == "well" or any(name in line and "did:" not in line for line in lines) and len([line for line in lines if name in line]) <= 4, f"{how}: the log says it, and not again and again: {len(lines)} lines")
        roots = {number: await self.repository(one["did"]) for number, one in self.numbers.items() if one in others}
        await asyncio.sleep(7)
        server.signal(signal.SIGKILL)
        await server.end()
        said, status = await self.run_command("check-backup", "--all")
        if or_well and status == 0 and name not in said:
            wanted = "well"
        check(status == (0 if wanted == "well" else 1) and (wanted == "well" or name in said and f"CAN'T READ {count} OF ITS OWN" in said) and "IS MISSING" not in said and "DAMAGED" not in said, f"{how}: check-backup names it, and nothing else is wrong")
        shutil.rmtree(FOLDER / "back", ignore_errors=True)
        said, status = await self.run_command("restore", str(FOLDER / "back/data"))
        named = re.findall(r"THE BACKUP LACKS (.*)|ACCOUNT \d+ .* the backup lacks (\S+),", said)
        named = [blob or path for blob, path in named]
        # The store needs that checkpoint no more than an older one. Without anything else not all is there.
        words = {"blob": "THE POSTS ARE ALL THERE, 1 PICTURE OR VIDEO IS NOT.", "checkpoint": ""}.get(kind, "ALL IS THERE BUT FOR 1 ACCOUNTS")
        check(status == (0 if kind == "checkpoint" else 4) and words in said.strip().splitlines()[-1] and "CAN'T BE RESTORED" not in said and (not named if kind == "checkpoint" else len(named) == 1 and name in named[0]), f"{how}: a restore brings the newest moment, and names what is lacking: {named}")
        back = await self.to_look_at("back")
        self.client.close()
        assert await back.start()
        same = {number: (await self.repository(one["did"]))[1] for number, one in self.numbers.items() if one in others}
        check(same == {number: root for number, (_, root) in roots.items()}, f"{how}: everybody else has all of theirs")
        back.signal(signal.SIGKILL)
        await back.end()
        self.client.close()
        # It can be read again, and nobody has to start anything.
        assert await server.start()
        if path.exists():
            path.chmod(0o600)
        state = await self.until(f"{how}: it is there too", lambda it: it["backups"][0]["state"] == "well" and it["backups"][0]["bytesAtRisk"] == 0, 100)
        check("lacks" not in state["backups"][0], f"{how}: once it can be read it gets there by itself")
        # The next sign says so, within five seconds.
        await asyncio.sleep(7)
        server.signal(signal.SIGTERM)
        await server.end()
        said, status = await self.run_command("check-backup", "--all")
        shutil.rmtree(FOLDER / "back", ignore_errors=True)
        more, restored = await self.run_command("restore", str(FOLDER / "back/data"))
        is_right = status == restored == 0 and "LACKS" not in more and "ACCOUNT " not in more
        check(is_right, f"{how}: and then nothing is lacking" + ("" if is_right else f": {status} {restored} {said[-900:]} {more[-900:]}"))

    async def run(self):
        shutil.rmtree(FOLDER, ignore_errors=True)
        FOLDER.mkdir(parents=True)
        self.world = Directory(random.Random(1))
        self.egress = await self.world.start()
        self.client = Client(self.port, "10.4.0.1")
        server = self.server("first", backup=False)
        assert await server.start()
        self.numbers = {}
        for number in range(1, 7):
            answer = await self.client.post("com.atproto.server.createAccount", {"handle": f"user{number}.pds.test", "email": f"user{number}@mail.test", "password": "a password"})
            assert answer.status == 200, answer.body
            self.numbers[number] = answer.json()
        for account in self.numbers.values():
            picture = b"\x89PNG\r\n\x1a\n" + random.randbytes(20_000)
            blob = (await self.client.ask("POST", "/xrpc/com.atproto.repo.uploadBlob", picture, account["accessJwt"], "image/png")).json()["blob"]
            record = {"$type": "app.bsky.feed.post", "text": "a picture", "createdAt": "2026-01-01T00:00:00Z", "embed": {"$type": "app.bsky.embed.images", "images": [{"alt": "", "image": blob}]}}
            answer = await self.client.post("com.atproto.repo.createRecord", {"repo": account["did"], "collection": "app.bsky.feed.post", "record": record}, account["accessJwt"])
            assert answer.status == 200, answer.body
        while not self.files("base") or not self.files("top") or not self.files("checkpoint"):
            await self.write(self.numbers.values(), 40)
        print(f"      {[len(self.files(kind)) for kind in ('blob', 'base', 'top', 'checkpoint')]} blobs, bases, tops and checkpoints", flush=True)
        server.signal(signal.SIGTERM)
        await server.end()
        for kind in self.kinds:
            for is_running in (False, True):
                await self.scene(kind, is_running)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=pathlib.Path, default=RIG.parent / "plants/small")
    parser.add_argument("--only", action="append", choices=["blob", "base", "top", "checkpoint"])
    args = parser.parse_args()
    test = Unread(args.binary)
    test.kinds = args.only or ["blob", "base", "top", "checkpoint"]
    asyncio.run(test.run())
    print(f"{checks[0]} as expected, {checks[1]} not")
    sys.exit(1 if checks[1] else 0)
