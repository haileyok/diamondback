#!/usr/bin/env python3
"""Somebody sets the server's clock, back and forth, while it is backed up, and while the backup is away. And a restored server has another clock than the one before.

    tools/rig/build.py --real store build
    tools/backup/clocks.py [--binary FILE]         # one of rustc's; some 8 minutes, as the operator hears only after 5 that the backup is behind

Each check prints a line. The exit status is 0 if all went as expected.
"""

import argparse
import asyncio
import json
import os
import pathlib
import random
import shutil
import signal
import struct
import subprocess
import sys
import time

HERE = pathlib.Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent / "rig/crash"), str(HERE.parent)]

import after  # noqa: E402
from after import RIG, Directory, Tests, check, checks  # noqa: E402
from wire import Client, Frame, consume  # noqa: E402

MINUTE, HOUR, DAY = 60, 3600, 86400
FOLDER = after.FOLDER = after.FOLDER.with_name("backup-clocks")


class Clocks(Tests):
    def server(self, data, ahead=0, **more):
        """Its clock is so many seconds ahead."""
        server = super().server(data, **more)
        server.clock = FOLDER / f"{data}.clock"
        self.set(server, ahead)
        server.environment |= {"LD_PRELOAD": str(self.shim), "CLOCK_FILE": str(server.clock)}
        return server

    def set(self, server, ahead):
        # In its place, as the process has the file in its memory.
        with open(server.clock, "r+b" if server.clock.exists() else "w+b") as file:
            file.write(struct.pack("<q", ahead))

    def signed(self):
        """How long ago the last sign was given, by the clock of the folder."""
        return time.time() - max(path.stat().st_mtime for path in (FOLDER / "target/alive").iterdir())

    async def post(self, account, text):
        # A session has an end, by the same clock.
        answer = await self.client.post("com.atproto.server.createSession", {"identifier": account["did"], "password": "a password"})
        return await super().post(account | answer.json(), text)

    async def state(self):
        return (await self.report())["backups"][0]

    async def follows(self, account, what):
        """Whether something that is written now is there a moment later."""
        assert await self.post(account, what) == 200
        # Not at once, as the first piece may take a second.
        await asyncio.sleep(3)
        state = await self.state()
        check(state["state"] == "well" and state["bytesAtRisk"] == 0 and state["secondsAtRisk"] <= 5, f"{what}: what is written is there after some seconds: {state['state']}, {state['secondsAtRisk']} s at risk")

    async def run(self):
        shutil.rmtree(FOLDER, ignore_errors=True)
        (FOLDER / "target").mkdir(parents=True)
        self.shim = FOLDER / "clock.so"
        subprocess.run(["cc", "-shared", "-fPIC", "-O1", "-o", self.shim, HERE / "clock.c", "-ldl"], check=True)
        self.world = Directory(random.Random(1))
        self.egress = await self.world.start()
        self.client = Client(self.port, "10.4.0.1")
        first = self.server("first")
        await first.start()
        accounts = {}
        for name in ("one", "two", "three"):
            answer = await self.client.post("com.atproto.server.createAccount", {"handle": f"some{name}.pds.test", "email": f"{name}@mail.test", "password": "a password"})
            accounts[name] = answer.json()
        one = accounts["one"]
        await self.until("the backup is whole", lambda it: it["backups"][0]["state"] == "well" and it["backups"][0]["bytesAtRisk"] == 0)
        if not self.is_short:
            await self.while_it_runs(first, one)
            await self.while_it_is_away(first, one)
        await self.after_a_restore(first, accounts)

    async def while_it_runs(self, first, one):
        for ahead, what in ((-3 * HOUR, "three hours back"), (3 * DAY, "three days ahead"), (0, "right again")):
            self.set(first, ahead)
            await self.follows(one, what)
            await asyncio.sleep(MINUTE + 8)
            check(self.signed() < MINUTE + 8, f"{what}: the signs of life go on, the last one {self.signed():.0f} s ago")
            await self.follows(one, f"{what}, a minute later")
        lines = first.said()
        check(not any("BEHIND" in line for line in lines), "nobody is told of anything")

    async def while_it_is_away(self, first, one):
        """For more than five minutes, and meanwhile the clock is set back, and then ahead."""
        os.rename(FOLDER / "target", FOLDER / "away")
        began = time.monotonic()
        assert await self.post(one, "while it is away") == 200
        await asyncio.sleep(20)
        self.set(first, -2 * HOUR)
        await asyncio.sleep(20)
        check(first.process.returncode is None and await self.post(one, "set back") == 200, "the server is still there after its clock was set back while the backup is away")
        check((await self.state())["state"] == "failing", "GET /operator/backup says that it is failing")
        self.set(first, 9 * HOUR)
        while time.monotonic() - began < 5 * MINUTE - 20:
            await asyncio.sleep(1)
        check(not any("BEHIND" in line for line in first.said()), "and nobody is woken before five minutes, whatever the clock says")
        while time.monotonic() - began < 5 * MINUTE + 15:
            await asyncio.sleep(1)
        lines, state = first.said(), await self.state()
        check(any("IT IS 5 MINUTES BEHIND" in line and "there is no folder" in line for line in lines), f"then it says so, while the backup is away: {[line for line in lines if 'BEHIND' in line]}")
        check(state["state"] == "failing" and 5 * MINUTE - 5 <= state["secondsAtRisk"] <= 5 * MINUTE + 40 and state["bytesAtRisk"] > 0 and "trouble" in state, f"and GET /operator/backup how long: {json.dumps(state)}")
        os.rename(FOLDER / "away", FOLDER / "target")
        self.set(first, 0)
        await self.until("the backup is whole again", lambda it: it["backups"][0]["state"] == "well" and it["backups"][0]["bytesAtRisk"] == 0, 90)
        await asyncio.sleep(8)
        check(any("it has caught up" in line for line in first.said()), "and when it is over")

    async def after_a_restore(self, first, accounts):
        """Its clock is an hour ahead when the machine is lost, and what it wrote last isn't in the backup."""
        one = accounts["one"]
        self.set(first, HOUR)
        first.signal(signal.SIGTERM)
        await first.end()
        self.client.close()
        await first.start()
        heard = []
        reading = asyncio.create_task(consume(self.port, 0, lambda payload: heard.append(Frame(payload)) and False))
        assert await self.post(one, "ahead") == 200
        await self.until("all is there", lambda it: it["backups"][0]["bytesAtRisk"] == 0 and it["backups"][0]["state"] == "well")
        # A sign that says it.
        while self.signed() > 5:
            await asyncio.sleep(0.5)
        os.rename(FOLDER / "target", FOLDER / "away")
        assert await self.post(one, "lost") == 200
        await asyncio.sleep(0.5)
        first.signal(signal.SIGKILL)
        await first.end()
        await reading
        os.rename(FOLDER / "away", FOLDER / "target")
        last = {account["did"]: max((frame.rev for frame in heard if frame.kind == "#commit" and frame.did == account["did"]), default="") for account in accounts.values()}
        ahead = time.time() + HOUR - 5 * MINUTE
        # A repository whose revs are ahead of every clock goes on microsecond by microsecond, in the old server and in this one. This one leaves out some for those that are lost, when others hear of the account.
        async def goes_on(account, what):
            until = time.monotonic() + 30
            while (its := (await self.repository(account["did"]))[0]) <= last[account["did"]] and time.monotonic() < until:
                await asyncio.sleep(0.5)
            at = 0
            for letter in its:
                at = at * 32 + "234567abcdefghijklmnopqrstuvwxyz".index(letter)
            check(its > last[account["did"]] and (at >> 10) / 1e6 > ahead, f"{what}: {last[account['did']]}, {its}")

        for path in (FOLDER / "target/alive").iterdir():
            its = path.stat().st_mtime - 3 * MINUTE
            os.utime(path, (its, its))
        said, status = await self.run_command("restore", str(FOLDER / "second/data"))
        check(status == 0, f"it is restored: {said[-300:] if status else 'fine'}")
        second = self.server("second", BACKUP_ANNOUNCE=100_000)
        assert await second.start(), second.said()
        said = [line for line in second.said() if "numbers" in line or "firehose" in line]
        check(any("goes on at" in line for line in said), "the first start says where the numbers go on")
        assert await self.post(one, "with another clock") == 200
        await goes_on(one, "its revs go on above those that the old server gave out, though its clock is an hour behind")
        second.signal(signal.SIGTERM)
        await second.end()
        self.client.close()
        await second.start()
        assert await self.post(accounts["two"], "and after another start") == 200
        await goes_on(accounts["two"], "also after another start, and for others")
        # Somebody sets it ahead, and right again. Then the revs begin anew, as those of all accounts would be from tomorrow otherwise, but not in front of where they have to.
        self.set(second, 5 * HOUR)
        assert await self.post(accounts["two"], "far ahead") == 200
        self.set(second, 0)
        assert await self.post(accounts["three"], "and right again") == 200
        await goes_on(accounts["three"], "and after its clock was far ahead for a moment")
        second.signal(signal.SIGTERM)
        await second.end()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=pathlib.Path, default=RIG / "target/debug/diamondback")
    parser.add_argument("--short", action="store_true", help="only what comes after a restore")
    args = parser.parse_args()
    test = Clocks(args.binary)
    test.is_short = args.short
    asyncio.run(test.run())
    print(f"{checks[0]} as expected, {checks[1]} not")
    sys.exit(1 if checks[1] else 0)
