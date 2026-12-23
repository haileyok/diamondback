#!/usr/bin/env python3
"""What the server can't read any more is what a backup is for. From one day on it can't read one account's base, another one's top, a picture, a part of a fourth account's rows, and one post of a fifth. Days pass, more of them than the backup keeps, and it
cleans up each day, by itself and with `clean-backup`. After that everything of these accounts still has to be there: a restore brings all others as they were at the end, has these off, and says at which moment each was whole, and that moment comes back.

    tools/rig/build.py --real store build && tools/backup/plants.py hasty
    tools/backup/kept.py --binary $RIG/../plants/hasty        # small limits, or no account has two files so soon, and it gives up what it can't read after 20 seconds

Also: `diamondback refetch` brings all of it back on the first day, later the accounts can be carried over from the older moment to the server that goes on, and old things go again once every account can be read, or once the operator has let go of one.
Each check prints a line. The exit status is 0 if all went as expected.
"""

import argparse
import asyncio
import contextlib
import json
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
import clocks  # noqa: E402
from after import RIG, Directory, check, checks  # noqa: E402
from clocks import DAY, HOUR, Clocks  # noqa: E402
from data import CBOR, cid_of, cid_text, encode  # noqa: E402
from wire import Client, Frame, consume  # noqa: E402

FOLDER = after.FOLDER = clocks.FOLDER = after.FOLDER.with_name(f"backup-kept-{os.getpid()}")
KEEP = 2
BASE, TOP, BLOB, ROWS = 2, 3, 4, 5
# One of these.
POSTS = range(7, 11)


class Tagged(Directory):
    """It says which operation is the last one, and looks at If-Match, as the real one does. Otherwise nothing is sent there without the operator's word."""

    def answer(self, method, target, body):
        status, answer, more = super().answer(method, target, body)
        if status == 200 and target.endswith("/log/last"):
            more += f'ETag: "{cid_text(cid_of(CBOR, encode(answer)))}"\r\n'
        return status, answer, more


class Kept(Clocks):
    ahead = 0

    def server(self, data, **more):
        server = super().server(data, self.ahead, **more)
        server.environment["CLOCK_FILES"] = "1"
        # What was said before.
        server.read = server.log.stat().st_size if server.log.exists() else 0
        return server

    async def run_command(self, *words, **more):
        """With the server's clock."""
        clock = FOLDER / "command.clock"
        clock.write_bytes(self.ahead.to_bytes(8, "little"))
        settings = {"LD_PRELOAD": str(self.shim), "CLOCK_FILE": str(clock), "CLOCK_FILES": "1", "DIAMONDBACK_BACKUP_KEEP": str(KEEP)}
        return await super().run_command(*words, **settings | more)

    def lists(self):
        """Those that are there, the oldest first: how many accounts couldn't be read."""
        found = sorted(path.name for path in (FOLDER / "target/lists").rglob("*-*") if path.is_file())
        return [int(name.split("-")[3], 16) for name in found]

    def has_post(self, path):
        try:
            return b"x" * 100 in path.read_bytes()
        except FileNotFoundError:
            # Another one has taken its place.
            return False

    def files(self, data, number, kind):
        return sorted((FOLDER / data / "data/store/accounts").rglob(f"{number:08x}-*.{kind}"))

    async def another_day(self, data="first", **more):
        """The server was stopped for a day, so it makes a list when it starts."""
        self.ahead += DAY + HOUR
        names = lambda: {path.name for path in (FOLDER / "target/lists").rglob("*-*")}  # noqa: E731
        before = names()
        server = self.server(data, BACKUP_KEEP=KEEP, **more)
        assert await server.start(), server.said()
        end = time.monotonic() + 60
        while names() <= before and time.monotonic() < end:
            await asyncio.sleep(0.1)
        await self.until("all is there", lambda it: it["backups"][0]["bytesAtRisk"] == 0 and it["backups"][0]["state"] in ("well", "damaged", "lacking"))
        return server

    async def stop(self, server):
        server.signal(signal.SIGTERM)
        await server.end()
        self.client.close()

    async def sign_in(self, number):
        """Once a day, as each session is a row. An account with many of them never has a post in its top."""
        if self.tokens.get(number, (None, ""))[0] != self.ahead:
            answer = await self.client.post("com.atproto.server.createSession", {"identifier": self.accounts[number]["did"], "password": "a password"})
            self.tokens[number] = self.ahead, answer.json().get("accessJwt")
        return self.tokens[number][1]

    async def write(self, number, text, count=1):
        """How many of these an account could write."""
        token, done = await self.sign_in(number), 0
        for _ in range(count):
            record = {"$type": "app.bsky.feed.post", "text": text + " " + "x" * 200, "createdAt": "2026-01-01T00:00:00Z"}
            body = {"repo": self.accounts[number]["did"], "collection": "app.bsky.feed.post", "record": record}
            # A small store says now and then that it has to catch up.
            while (answer := await self.client.post("com.atproto.repo.createRecord", body, token)).status == 503:
                await asyncio.sleep(0.05)
            done += answer.status == 200
        return done

    async def as_it_is(self):
        """Each repository, and whether its first picture is given out."""
        found = {}
        for number, account in self.accounts.items():
            _, root = await self.repository(account["did"])
            answer = await self.client.get("com.atproto.sync.getBlob", did=account["did"], cid=account["picture"])
            found[number] = (root, answer.status == 200 and len(answer.body))
        return found

    async def looked_at(self, data):
        """What a server says that has these data, without a backup."""
        said, status = await self.run_command("renumber", "--without-looking", str(FOLDER / data / "data"))
        assert status == 0, said
        server = self.server(data, backup=False)
        assert await server.start(), server.said()
        found = await self.as_it_is()
        return server, found

    async def run(self):
        shutil.rmtree(FOLDER, ignore_errors=True)
        (FOLDER / "target").mkdir(parents=True)
        self.shim = FOLDER / "clock.so"
        subprocess.run(["cc", "-shared", "-fPIC", "-O1", "-o", self.shim, HERE / "clock.c", "-ldl"], check=True)
        self.world = Tagged(random.Random(1))
        self.egress = await self.world.start()
        self.client = Client(self.port, "10.4.0.1")
        server = self.server("first", BACKUP_KEEP=KEEP)
        assert await server.start()
        self.accounts, self.tokens = {}, {}
        for number in range(1, POSTS.stop):
            answer = await self.client.post("com.atproto.server.createAccount", {"handle": f"user{number}.pds.test", "email": f"user{number}@mail.test", "password": "a password"})
            assert answer.status == 200, answer.body
            self.accounts[number] = account = answer.json()
            blob = (await self.client.ask("POST", "/xrpc/com.atproto.repo.uploadBlob", b"\x89PNG\r\n\x1a\n" + random.randbytes(20_000 + number), account["accessJwt"], "image/png")).json()["blob"]
            record = {"$type": "app.bsky.feed.post", "text": "a picture", "createdAt": "2026-01-01T00:00:00Z", "embed": {"$type": "app.bsky.embed.images", "images": [{"alt": "", "image": blob}]}}
            answer = await self.client.post("com.atproto.repo.createRecord", {"repo": account["did"], "collection": "app.bsky.feed.post", "record": record}, account["accessJwt"])
            assert answer.status == 200, answer.body
            account |= {"picture": blob["ref"]["$link"], "post": answer.json()["uri"].split("/")[-1]}
        while not all(self.files("first", number, kind) for number in self.accounts for kind in ("base", "top")):
            for number in self.accounts:
                await self.write(number, "before", 20)
        # With a small base each new top is a new base too, and then no top has a post.
        while small := [number for number in POSTS if self.files("first", number, "base")[-1].stat().st_size < 300_000]:
            for number in small:
                await self.write(number, "before", 60)
        await self.until("the backup is whole", lambda it: it["backups"][0]["state"] == "well" and it["backups"][0]["bytesAtRisk"] == 0)
        await self.stop(server)

        # A day on which all is well.
        server = await self.another_day()
        check(self.lists() == [0, 0], f"two lists, both of all accounts: {self.lists()}")
        for number in self.accounts:
            await self.write(number, "on the last good day", 3)
        # Not every top has a post, as a new base takes them all, and the store writes one after the other. So this stops at a moment at which one has.
        for _ in range(100):
            for number in POSTS:
                await self.write(number, "one more")
            await asyncio.sleep(1)
            whole = await self.as_it_is()
            await self.until("that is there", lambda it: it["backups"][0]["state"] == "well" and it["backups"][0]["bytesAtRisk"] == 0)
            await asyncio.sleep(1.2)
            await self.stop(server)
            self.post_of = next((number for number in POSTS if self.has_post(self.files("first", number, "top")[-1])), None)
            if self.post_of:
                break
            server = self.server("first", BACKUP_KEEP=KEEP)
            assert await server.start(), server.said()

        if self.post_of is None:
            sys.exit("VOID: no account has a top with a post in it, so this run says nothing")

        # And then the disk.
        base, top, rows = self.files("first", BASE, "base")[-1], self.files("first", TOP, "top")[-1], self.files("first", ROWS, "top")[-1]
        picture = FOLDER / "first/data/blobs" / str(BLOB) / self.accounts[BLOB]["picture"]
        base.chmod(0)
        top.chmod(0)
        picture.unlink()
        bytes_ = bytearray(rows.read_bytes())
        # Behind the header, and in front of what is read when it is opened. So it opens as before, and what stands in it is wrong.
        for at in range(512, len(bytes_) * 3 // 4, 512):
            bytes_[at] ^= 1
        rows.write_bytes(bytes_)
        # Nobody notices this one before the store wants to write the account anew.
        post = self.files("first", self.post_of, "top")[-1]
        bytes_ = post.read_bytes()
        post.write_bytes(bytes_.replace(b"x" * 100, b"x" * 99 + b"y", 1))
        await self.brought_back(whole)

        # Days on which nobody does anything about it. The store gives up on the second, and writes four of them without what it can't read.
        server = await self.another_day()
        await asyncio.sleep(6)
        said = server.said()
        lines = [line for line in said if "CAN'T BE READ HERE ANY MORE" in line or "HAS LOST SOMETHING HERE" in line]
        state = await self.state()
        named = {one["account"] for one in state.get("damages", [])}
        check(state["state"] == "damaged" and named - {self.post_of} == {BASE, TOP, BLOB, ROWS} and "lacks" not in state, f"GET /operator/backup says whose things only the backup has: {state['state']}, {sorted(named)}")
        check(all(any(f"ACCOUNT {number} " in line and "THE BACKUP HAS" in line and "To get it back" in line for line in lines) for number in {BASE, TOP, BLOB, ROWS}), f"and so does the log, with what to do: {len(lines)} lines")
        check(self.lists() == [0, 0, 3], f"the list says that three accounts couldn't be read as a whole: {self.lists()}")
        # Somebody else deletes a picture. Nobody needs it any more, but the accounts that can't be read might, for all that anybody knows.
        token = await self.sign_in(1)
        answer = await self.client.post("com.atproto.repo.deleteRecord", {"repo": self.accounts[1]["did"], "collection": "app.bsky.feed.post", "rkey": self.accounts[1]["post"]}, token)
        assert answer.status == 200, answer.body
        for number in (1, 6):
            check(await self.write(number, "a day later", 3) == 3, f"account {number} goes on as before")
        end = time.monotonic() + 100
        while len(as_is := {int(number) for number in re.findall(r"account (\d+) is written as it is", "\n".join(said))}) < 4 and time.monotonic() < end:
            await asyncio.sleep(1)
            said += server.said()
        check(as_is == {BASE, TOP, ROWS, self.post_of}, f"a day later the store writes these accounts without what it can't read: {sorted(as_is)}")
        state = await self.until("that is known", lambda it: len([one for one in it["backups"][0].get("damages", []) if one.get("lost")]) == 4)
        moments = {one["account"]: one.get("wholeAt") for one in state["backups"][0]["damages"] if one.get("lost")}
        check(all(moments.values()), f"and it is known when each was whole last: {moments}")
        # The next sign says it to whoever restores.
        await asyncio.sleep(6)
        await self.stop(server)
        for day in range(3, 7):
            server = await self.another_day(BACKUP_DELETES="false" if day == 4 else "true")
            for number in (1, 6):
                await self.write(number, f"on day {day}", 3)
            await self.until("that is there", lambda it: it["backups"][0]["bytesAtRisk"] == 0)
            last = await self.as_it_is()
            await asyncio.sleep(1.2)
            await self.stop(server)
            if day == 4:
                said, status = await self.run_command("clean-backup")
                check(status == 0 and "SO NOTHING GOES" in said and "4 of its accounts" in said, f"clean-backup says why hardly anything goes: {said.strip()[:300]}")
        check(self.lists() == [0, 3] + [4] * 4, f"{self.ahead // DAY} days have passed, and the backup keeps {KEEP}: {self.lists()}")

        said, status = await self.run_command("check-backup", "--all")
        told = [line for line in said.splitlines() if "OWN THINGS" in line or "MISSING" in line or "DAMAGED" in line]
        check(status == 1 and "AND THIS BACKUP HAS WHAT IT LOST" in said and "MISSING" not in said and "DAMAGED" not in said, f"check-backup says that all of it is there: {told}")

        broken = {BASE, TOP, ROWS, self.post_of}
        said, status = await self.run_command("restore", str(FOLDER / "whole/data"))
        moments = {int(number): moment for number, moment in re.findall(r"ACCOUNT (\d+) \(did:plc:\w+\) ISN'T WHOLE: .*--before (\S+) ANOTHER_FOLDER", said)}
        print("\n".join(f"      {line}" for line in said.splitlines()[-6:]), flush=True)
        check(status == 4 and "CAN'T BE RESTORED" not in said and "LACKS" not in said and set(moments) == broken and "BUT FOR 4 ACCOUNTS" in said.splitlines()[-1], f"a restore brings the newest moment, and its last lines name those that aren't whole, with the moment at which each was: {moments}")
        shutil.copytree(FOLDER / "whole", FOLDER / "look")
        look, found = await self.looked_at("look")
        check(all(found[number] == last[number] for number in self.accounts if number not in broken | {BLOB}), "everybody else has all that they have written since")
        check(found[BLOB][0] == last[BLOB][0] and found[BLOB][1], "with the picture that the server had lost")
        check(all(found[number] == (400, False) for number in broken), f"those that aren't whole are off: {[found[number] for number in broken]}")
        check(sum("IS OFF" in line for line in look.said()) == 4, "and the server says so when it starts")
        for number in broken:
            answer = await self.client.post("com.atproto.server.createSession", {"identifier": self.accounts[number]["did"], "password": "a password"})
            check(answer.status in (400, 401, 500), f"nobody can sign in to {number}: {answer.status}")
        # Whoever wants to be rid of it says so twice.
        async with self.listening() as heard:
            first = await self.delete(BASE)
            await asyncio.sleep(1)
            silent = not heard
            second = await self.delete(BASE)
        told = [(frame.kind, frame.did, frame.status) for frame in heard]
        check(first.status == second.status == 200 and "no other server was told so" in first.json()["message"] and silent, f"the operator deletes one of them, nobody else hears of it, and the answer says so: {first.body}, {silent}")
        check(told == [("#account", self.accounts[BASE]["did"], "deleted")], f"and once more, and then all hear that it was deleted: {told}")
        await self.stop(look)
        everybody = re.findall(r"AT (\S+) EVERYBODY WAS WHOLE", said) + re.findall(r"another folder: diamondback restore --before (\S+) ANOTHER_FOLDER", said)
        check(everybody == [min(moments.values())] * 2, f"it also says when everybody was whole, and the command for that: {everybody}")
        for number, moment in enumerate(sorted(set(moments.values()))):
            said, status = await self.run_command("restore", "--before", moment, str(FOLDER / f"then-{number}/data"))
            its = [account for account in moments if moments[account] == moment]
            wrong = [line for line in said.splitlines() if any(f"ACCOUNT {account} " in line for account in its) or "LACKS" in line or "CAN'T BE RESTORED" in line]
            check(status in (0, 4) and not wrong, f"that moment comes back into another folder, and nothing is wrong with {its}: {status} {wrong}")
            check(number > 0 or status == 0 and "ISN'T WHOLE" not in said, f"and with nobody at the first of them: {status}")
            then, found = await self.looked_at(f"then-{number}")
            check(all(found[account] == whole[account] for account in its), f"they have all that they had: {[account for account in its if found[account] != whole[account]]}")
            await self.stop(then)

        # The new server goes on. As long as nobody has done anything about those accounts, everything stays that they had. Somebody carries them over, as docs/BACKUPS.md says it, and then old things go again.
        things = lambda: sum(1 for path in (FOLDER / "target").rglob("*") if path.is_file())  # noqa: E731
        server = await self.another_day("whole")
        state = await self.report()
        check({one["account"]: one.get("wholeAt", "")[:19] for one in state["restored"]["notWhole"]} == {number: moment[:19] for number, moment in moments.items()}, f"GET /operator/backup names them too: {state['restored']['notWhole']}")
        async with self.listening() as heard:
            for number in sorted(broken):
                await self.carry_over(server, number, moments[number], whole[number])
        # An AppView forgets things of an account that it hears is deleted, and they don't come back with the records.
        for number in sorted(broken):
            told = [(frame.kind, frame.status) for frame in heard if frame.did == self.accounts[number]["did"]]
            check(set(told) == {("#identity", None), ("#account", "active"), ("#sync", None)}, f"others hear of {number}'s new key, that it is active and which records it has, and nothing else: {told}")
        others = {(frame.kind, frame.status) for frame in heard if frame.did not in {self.accounts[number]["did"] for number in broken}}
        check(not others, f"and of nobody else: {others}")
        check(not (await self.report())["restored"]["notWhole"], "and then nobody is named any more")
        await self.until("that is there", lambda it: it["backups"][0]["bytesAtRisk"] == 0)
        await self.stop(server)
        before = things()
        for day in range(4):
            server = await self.another_day("whole")
            state = await self.state()
            for number in self.accounts:
                assert (count := await self.write(number, f"after the restore, day {day}", 3)) == 3, (number, count)
            await self.until("that is there", lambda it: it["backups"][0]["bytesAtRisk"] == 0)
            last = await self.as_it_is()
            await asyncio.sleep(1.2)
            await self.stop(server)
        check(state["state"] == "well" and "damages" not in state, f"the restored server is well: {state['state']}")
        check(self.lists() == [0, 0, 0] and things() < before, f"its lists have all accounts, and old things go again: {self.lists()}, {before} objects before and {things()} now")
        said, status = await self.run_command("check-backup", "--all")
        check(status == 0, f"check-backup: {said.strip().splitlines()[-1]}")
        said, status = await self.run_command("restore", str(FOLDER / "last/data"))
        check(status == 0 and "ACCOUNT " not in said and "LACKS" not in said, "and it can be restored")
        look, found = await self.looked_at("last")
        check(found == last, f"with all that everybody has: {[number for number in found if found[number] != last[number]]}")
        await self.stop(look)

        # Once more, and this time the operator says that it may stay as it is.
        self.files("whole", 6, "top")[-1].chmod(0)
        server = await self.another_day("whole")
        await self.until("the store gives up", lambda it: any(one.get("lost") for one in it["backups"][0].get("damages", [])), 100)
        await self.stop(server)
        server = await self.another_day("whole", BACKUP_LET_GO=6)
        state = await self.state()
        check(state["state"] == "well" and [one.get("letGo") for one in state.get("damages", []) + state.get("lacks", [])] == [True], f"nobody is told any more of one that may be let go: {state['state']}, {state.get('damages')}, {state.get('lacks')}")
        check(self.lists()[-2:] == [1, 0], f"and nothing stays for it: {self.lists()}")
        await self.stop(server)

    async def carry_over(self, server, number, moment, whole):
        """From the moment at which the account was whole to the server that runs, where it is off: with the commands of docs/BACKUPS.md as they stand there, but for the three values that somebody has to put in."""
        its, home = self.accounts[number], FOLDER / "home"
        shutil.rmtree(home, ignore_errors=True)
        (home / "bin").mkdir(parents=True)
        clock = FOLDER / "command.clock"
        clock.write_bytes(self.ahead.to_bytes(8, "little"))
        # The program with the server's clock, and curl as if a proxy were in between.
        (home / "bin/diamondback").write_text(f"#!/bin/sh\nLD_PRELOAD={self.shim} CLOCK_FILE={clock} CLOCK_FILES=1 exec {self.binary} \"$@\"\n")
        (home / "bin/diamondback").chmod(0o755)
        (home / ".curlrc").write_text('header = "X-Forwarded-For: 10.4.0.3"\n')
        words = (HERE.parents[1] / "docs/BACKUPS.md").read_text().split("### An account that isn't whole\n")[1].split("```bash\n")[1].split("```")[0]
        for name, value in {"DID": its["did"], "WAS": moment, "HOST": f"http://127.0.0.1:{self.port}"}.items():
            words, count = re.subn(rf"(?m)^{name}=\S+", f"{name}={value}", words)
            assert count == 1, name
        environment = {"PATH": f"{home}/bin:/usr/bin:/bin", "HOME": str(home)} | {name: value for name, value in server.environment.items() if name.startswith("DIAMONDBACK_")}
        with open(home / "said", "wb") as log:
            process = await asyncio.create_subprocess_exec("bash", "-c", words + "\nkill $(jobs -p); wait", cwd=home, env=environment, stdout=log, stderr=log, start_new_session=True)
        try:
            await asyncio.wait_for(process.wait(), 60)
        except TimeoutError:
            print("      the commands of the page don't come to an end")
            os.killpg(process.pid, signal.SIGKILL)
        said = (home / "said").read_text(errors="replace")
        self.tokens.pop(number, None)
        _, root = await self.repository(its["did"])
        picture = await self.client.get("com.atproto.sync.getBlob", did=its["did"], cid=its["picture"])
        if not check(root == whole[0] and len(picture.body) == whole[1] and "no other server was told so" in said, f"account {number} is carried over with the commands of the page, and has all that it had"):
            print(said[-6000:])
        # Its owner takes the old one again.
        body = json.dumps({"did": its["did"], "password": "a password"}).encode()
        answer = await self.client.ask("POST", "/xrpc/com.atproto.admin.updateAccountPassword", body, self.first.admin, "application/json")
        assert answer.status == 200, answer.body

    async def delete(self, number):
        body = json.dumps({"did": self.accounts[number]["did"]}).encode()
        return await self.client.ask("POST", "/xrpc/com.atproto.admin.deleteAccount", body, self.first.admin, "application/json")

    @contextlib.asynccontextmanager
    async def listening(self):
        """Somebody who hears everything."""
        heard = []
        reading = asyncio.create_task(consume(self.port, None, lambda payload: heard.append(Frame(payload)) and False))
        await asyncio.sleep(0.5)
        try:
            yield heard
        finally:
            await asyncio.sleep(0.5)
            reading.cancel()
            await asyncio.gather(reading, return_exceptions=True)

    async def brought_back(self, whole):
        """The same data, and somebody who reads the log on the first day."""
        data = FOLDER / "mended/data"
        data.parent.mkdir()
        # Nobody may read two of them, so `cp` makes empty ones, as a disk with bad spots would.
        subprocess.run(["cp", "-a", FOLDER / "first/data", data], check=False, stderr=subprocess.DEVNULL)
        said, status = await self.run_command("refetch", str(data), "6")
        check(status == 0 and "IT IS BACK" not in said, f"refetch looks only at the accounts that somebody names: {said.strip().splitlines()[-1]}")
        said, status = await self.run_command("refetch", str(data))
        back = [int(number) for number in re.findall(r"IT IS BACK: .* of account (\d+) ", said)]
        check(status == 0 and sorted(back) == [BASE, TOP, BLOB, ROWS, self.post_of] and "HASN'T GOT" not in said, f"refetch brings back what can't be read, and nothing else: {back}")
        server, found = await self.looked_at("mended")
        check(found == whole, f"and then each repository and each picture is as it was: {[number for number in found if found[number] != whole[number]]}")
        said, status = await self.run_command("refetch", str(data))
        check(status == 1 and "stop it" in said, f"while a server runs it does nothing: {said.strip()[-200:]}")
        await self.stop(server)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=pathlib.Path, default=RIG.parent / "plants/hasty")
    args = parser.parse_args()
    asyncio.run(Kept(args.binary).run())
    print(f"{checks[0]} as expected, {checks[1]} not")
    sys.exit(1 if checks[1] else 0)
