#!/usr/bin/env python3
"""What a server does with accounts, sessions and the firehose after it was restored, when things have changed elsewhere since the point.

    tools/rig/build.py --real store build
    tools/backup/after.py [--binary FILE]

The PLC directory is a stand-in that this script changes, as people would who moved away after the point. Each check prints a line. The exit status is 0 if all went as expected.
"""

import argparse
import asyncio
import os
import pathlib
import random
import secrets
import shutil
import signal
import subprocess
import sys
import time

HERE = pathlib.Path(__file__).resolve().parent
sys.path[:0] = [str(HERE.parent / "rig/crash"), str(HERE.parent)]

import paths  # noqa: E402
from data import decode, read_car  # noqa: E402
from server import Server, free_port  # noqa: E402
from wire import Client, Frame, World, consume  # noqa: E402

RIG = pathlib.Path(os.environ.get("RIG", paths.WORK / "rig/build"))
FOLDER = pathlib.Path(os.environ.get("TMPDIR", RIG.parent / "tmp")) / "backup-after"
NAMES = ["stays", "writes", "moved", "ended", "rekeyed", "renamed", "waits", "unknown", "off", "late"]
checks = [0, 0]


def check(is_right, what):
    checks[not is_right] += 1
    print(f"{'ok   ' if is_right else 'WRONG'} {what}", flush=True)
    return is_right


def posts_of(answer):
    return [post["value"]["text"] for post in answer.json()["records"]]


class Directory(World):
    """Whose answers this script changes."""

    away = ()

    def answer(self, method, target, body):
        if any(did.replace(":", "%3A") in target for did in self.away):
            return 503, {"message": "away"}, ""
        if any(did.replace(":", "%3A") in target.replace(":", "%3A") for did, operation in self.operations.items() if operation["type"] == "plc_tombstone"):
            return 410, {"message": "DID not available"}, ""
        return super().answer(method, target, body)


class Tests:
    def __init__(self, binary):
        self.binary, self.port, self.first = binary, free_port(), None
        self.key = secrets.token_hex(32)

    def server(self, data, backup=True, **more):
        settings = {"DIAMONDBACK_BACKUP_FOLDER": str(FOLDER / "target"), "DIAMONDBACK_BACKUP_KEY": self.key} | {f"DIAMONDBACK_{name}": str(value) for name, value in more.items()}
        folder = FOLDER / data
        folder.mkdir(parents=True, exist_ok=True)
        # The one to the server before is gone.
        self.client.close()
        server = Server(self.binary, folder, self.port, self.egress, more=settings if backup else {})
        if self.first:
            server.environment |= {name: value for name, value in self.first.environment.items() if "BACKUP" not in name and not name.endswith("_DATA")}
        self.first = self.first or server
        return server

    def command(self, *words, **more):
        environment = {name: value for name, value in self.first.environment.items() if name.endswith(("ROTATION_KEY", "SESSION_SECRET", "ADMIN_PASSWORD", "BACKUP_FOLDER", "BACKUP_KEY"))} | more
        # A restore waits until the old server has surely ended. One test is about that, and the others have no time for it.
        words = [word for word in words if word != "--wait"] if "--wait" in words or words[0] != "restore" else ["restore", "--no-wait", *words[1:]]
        return asyncio.create_subprocess_exec(self.binary, *words, env=environment, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)

    async def run_command(self, *words, **more):
        process = await self.command(*words, **more)
        return (await process.communicate())[0].decode(), process.returncode

    async def to_look_at(self, data):
        """A server on restored data, without a backup of its own. Somebody has to say that this is meant."""
        said, status = await self.run_command("renumber", "--without-looking", str(FOLDER / data / "data"))
        assert status == 0, said
        return self.server(data, backup=False)

    async def report(self):
        return (await self.client.ask("GET", "/operator/backup", token=self.first.admin)).json()

    async def until(self, what, is_so, seconds=60):
        end = time.monotonic() + seconds
        while not is_so(last := await self.report()):
            if time.monotonic() > end:
                raise SystemExit(f"not after {seconds} s: {what}: {last}")
            await asyncio.sleep(0.05)
        return last

    async def post(self, account, text):
        record = {"$type": "app.bsky.feed.post", "text": text, "createdAt": "2026-01-01T00:00:00Z"}
        answer = await self.client.post("com.atproto.repo.createRecord", {"repo": account["did"], "collection": "app.bsky.feed.post", "record": record}, account["accessJwt"])
        return answer.status

    async def repository(self, did):
        answer = await self.client.get("com.atproto.sync.getRepo", did=did)
        if answer.status != 200:
            return None, answer.status
        roots, blocks = read_car(answer.body)
        commit = decode(blocks[roots[0]])
        return commit["rev"], bytes(commit["data"])

    async def run(self):
        shutil.rmtree(FOLDER, ignore_errors=True)
        (FOLDER / "target").mkdir(parents=True)
        self.world = Directory(random.Random(1))
        self.egress = await self.world.start()
        self.client = Client(self.port, "10.4.0.1")
        first = self.server("first")
        await first.start()
        accounts = {}
        for name in NAMES[:-1]:
            answer = await self.client.post("com.atproto.server.createAccount", {"handle": f"{name}.pds.test", "email": f"{name}@mail.test", "password": "a password"})
            accounts[name] = answer.json()
            assert await self.post(accounts[name], "before") == 200
        did = {name: account["did"] for name, account in accounts.items()}
        assert (await self.client.post("com.atproto.server.deactivateAccount", {}, accounts["off"]["accessJwt"])).status == 200
        made = (await self.client.post("com.atproto.server.createAppPassword", {"name": "an app"}, accounts["stays"]["accessJwt"])).json()["password"]

        state = await self.until("the backup is whole", lambda it: it["backups"][0]["state"] == "well" and it["backups"][0]["bytesAtRisk"] == 0)
        # Nothing from before that can be restored. What comes next is two seconds away.
        early = int(time.time()) + 1
        backup = state["backups"][0]
        check(state["restored"] is None and backup["to"] == str(FOLDER / "target") and backup["life"] == 1 and backup["secondsAtRisk"] <= 1, "GET /operator/backup says that all is well")
        check((await self.client.ask("GET", "/operator/backup")).status == 401, "and says it to nobody without the password")
        heard = []
        reading = asyncio.create_task(consume(self.port, 0, lambda payload: heard.append(Frame(payload)) and False))
        await asyncio.sleep(3 - time.time() % 1)
        assert await self.post(accounts["stays"], "after the earlier point") == 200
        await asyncio.sleep(1.5)
        await self.until("all is there", lambda it: it["backups"][0]["bytesAtRisk"] == 0)

        began = time.monotonic()
        said, status = await self.run_command("restore", "--wait", str(FOLDER / "drill/data"))
        check(status == 3 and "THE OLD SERVER STILL RUNS" in said and "IS THERE" in said, f"a drill beside the server that runs says so, after {time.monotonic() - began:.0f} s")

        # These become active once more, and a minute later others hear that again (crates/server/src/again.rt). The server doesn't come to that any more, and the restored one mustn't make up for it.
        for name, ways in (("moved", ("de", "")), ("ended", ("de", "")), ("rekeyed", ("de", "")), ("waits", ("de", "")), ("stays", ("de", "")), ("off", ("", "de"))):
            for way in ways:
                answer = await self.client.post(f"com.atproto.server.{way}activateAccount", {} if way else None, accounts[name]["accessJwt"])
                assert answer.status == 200, answer.body
        activated = time.time()
        await self.until("all of that is there", lambda it: it["backups"][0]["bytesAtRisk"] == 0)

        # The disk is lost. All this comes after the point, so the backup doesn't know of it.
        first.signal(signal.SIGKILL)
        await first.end()
        await reading
        moved = self.world.operations
        moved[did["moved"]] = moved[did["moved"]] | {"services": {"atproto_pds": {"type": "AtprotoPersonalDataServer", "endpoint": "https://elsewhere.test"}}}
        moved[did["ended"]] = {"type": "plc_tombstone", "prev": "x"}
        moved[did["rekeyed"]] = moved[did["rekeyed"]] | {"verificationMethods": {"atproto": "did:key:zQ3shohEB6sBd8nQRog3BWjGpLnhcnAYkMDM6grBEXjqfR9qR"}}
        moved[did["renamed"]] = moved[did["renamed"]] | {"alsoKnownAs": ["at://another.pds.test"]}
        self.world.away = [did["waits"]]
        # As with the address of another directory in the settings. That mustn't turn anybody off.
        known = moved.pop(did["unknown"])

        # Somebody has restored it, and the old server wasn't lost at all. The restored one can't know that at once, so it waits for the next sign, and doesn't begin when it comes.
        said, status = await self.run_command("restore", str(FOLDER / "beside/data"))
        beside, heard_of = self.server("beside"), []
        await beside.begin()
        end = time.monotonic() + 20
        while time.monotonic() < end and not any("So this waits until then" in line for line in heard_of):
            await asyncio.sleep(0.1)
            heard_of += beside.said()
        check(beside.process.returncode is None and any("So this waits until then" in line for line in heard_of) and not any("is served on" in line for line in heard_of), "a restored server waits while the old one was there a moment ago")
        assert await first.start()
        status = await asyncio.wait_for(beside.process.wait(), 60)
        heard_of += beside.said()
        check(status != 0 and any("is still running" in line or "HAS MORE THAN THEY DO" in line for line in heard_of), f"and doesn't start when that one gives another sign: {heard_of[-1][:200]}")
        first.signal(signal.SIGKILL)
        await first.end()
        self.client.close()

        said, status = await self.run_command("check-backup")
        check(status == 0 and "all that is needed is there" in said, "check-backup says that it can be restored")
        said, status = await self.run_command("check-backup", "--within", "0")
        check(status == 1 and "TOO LONG AGO" in said, "and with --within 0 that it is too old")
        said, status = await self.run_command("restore", str(FOLDER / "second/data"), DIAMONDBACK_ROTATION_KEY="11" * 32)
        check(status == 2 and "THE ROTATION KEY ISN'T THE ONE" in said and "the session secret is the one" in said, "a restore says which of the secrets is another one")
        check("sessions go on" in said, "the newest point keeps its sessions")
        said, status = await self.run_command("restore", str(FOLDER / "second/data"))
        check(status == 1 and "is there already" in said, "a folder that is there isn't touched")
        said, status = await self.run_command("restore", str(FOLDER / "x/data"), DIAMONDBACK_BACKUP_KEY="22" * 32)
        check(status == 1 and "nothing there opens with this key" in said, "with another key there is nothing")
        second = self.server("second", BACKUP_ANNOUNCE=100_000)
        for path in (FOLDER / "target/alive").iterdir():
            os.utime(path, (time.time() - 174, time.time() - 174))
        began = time.monotonic()
        said, status = await self.run_command("restore", "--wait", str(FOLDER / "again/data"))
        check(status == 0 and "this waits" in said and 4 < time.monotonic() - began < 60, f"after a loss it waits until the old one has surely ended: {time.monotonic() - began:.0f} s")

        # The restored server takes over.
        assert await second.start()
        assert await self.post(accounts["writes"], "right away") == 200
        news = []
        reading = asyncio.create_task(consume(self.port, heard[-1].seq, lambda payload: news.append(Frame(payload)) and False))
        state = await self.until("all but one were told of", lambda it: it["restored"]["accountsLeft"] == 2)
        restored = state["restored"]
        check(restored["accounts"] == len(did) and state["backups"][0]["life"] == 2, "it says how many accounts there were, and which life this is")
        found = {one["did"]: one["what"] for one in restored["found"]}
        check(found.keys() == {did[name] for name in ("moved", "ended", "rekeyed", "renamed")}, f"it has found those that have changed: {sorted(found.values())}")
        check("https://elsewhere.test" in found.get(did["moved"], "") and "ended" in found.get(did["ended"], "") and "signing key" in found.get(did["rekeyed"], ""), "and says what")
        await asyncio.sleep(max(0.5, activated + 68 - time.time()))
        reading.cancel()
        await asyncio.gather(reading, return_exceptions=True)
        for name in ("moved", "ended", "rekeyed"):
            rev, status = await self.repository(did[name])
            check(rev is None and status == 400, f"{name}: its repository isn't given out")
            check(not [frame for frame in news if frame.did == did[name]], f"{name}: nobody hears of it")
        for name in ("waits", "unknown"):
            check(not [frame for frame in news if frame.did == did[name]], f"{name}: nobody hears of it while its DID's document can't be had")
            check((await self.repository(did[name]))[0] is not None, f"{name}: and it isn't turned off")
        for name in ("stays", "renamed"):
            its = [frame.kind for frame in news if frame.did == did[name]]
            check(its == ["#account", "#sync"], f"{name}: others hear of its status and its repository: {its}")
        its = [(frame.kind, frame.status) for frame in news if frame.did == did["off"]]
        check(its == [("#account", "deactivated")], f"off: others hear that it is off: {its}")
        its = [frame.kind for frame in news if frame.did == did["writes"]]
        check(its in (["#commit"], ["#account", "#sync", "#commit"]), f"writes: its own commit is enough: {its}")
        before = max(frame.rev for frame in heard if frame.did == did["stays"] and frame.kind == "#commit")
        check((await self.repository(did["stays"]))[0] > before, "stays: its rev is later than any before")
        check(await self.post(accounts["stays"], "with the old session") == 200, "a session from before goes on")
        check((await self.client.post("com.atproto.server.createSession", {"identifier": did["stays"], "password": made})).status == 200, "and so does an app password")
        check(await self.post(accounts["moved"], "from one who left") != 200, "who has moved away can't write")

        # The first one comes back.
        second.signal(signal.SIGTERM)
        await second.end()
        self.world.away = []
        moved[did["unknown"]] = known
        again = self.server("first")
        check(await again.start() is None and any("restored elsewhere" in line for line in again.said()), "the old server doesn't start any more")
        self.client.close()
        # The one that had to wait hears of it at the next start.
        await second.start()
        await self.until("the last one was told of", lambda it: it["restored"]["accountsLeft"] == 0)
        for name in ("waits", "unknown"):
            check((await self.repository(did[name]))[0] is not None, f"{name}: it is told of once its document is there")
        second.signal(signal.SIGTERM)
        check(await second.end() == 0, "and it stops in good order")

        # Back to an earlier time, as after a break-in.
        when = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(early))
        said, status = await self.run_command("restore", "--before", when, str(FOLDER / "third/data"))
        check(status == 0 and "ALL SESSIONS AND APP PASSWORDS END WITH THAT" in said, f"a restore to an earlier time ends sessions: {said.strip()}")
        third = self.server("third", backup=False)
        check(await third.start() is None and any("the settings name no backup" in line for line in third.said()), "without the settings of its backup a restored server doesn't begin, as nobody could see whether there is more")
        third = await self.to_look_at("third")
        await third.start()
        posts = posts_of(await self.client.get("com.atproto.repo.listRecords", repo=did["stays"], collection="app.bsky.feed.post"))
        check(posts == ["before"], f"it has what there was then: {posts}")
        check(await self.post(accounts["stays"], "with the old session") in (400, 401), "a session from before has ended")
        refreshed = await self.client.post("com.atproto.server.refreshSession", token=accounts["stays"]["refreshJwt"])
        check(refreshed.status in (400, 401), f"and can't be refreshed: {refreshed.status}")
        check((await self.client.post("com.atproto.server.createSession", {"identifier": did["stays"], "password": made})).status == 401, "an app password has ended")
        check((await self.client.post("com.atproto.server.createSession", {"identifier": did["stays"], "password": "a password"})).status == 200, "the password hasn't")
        third.signal(signal.SIGKILL)
        await third.end()

        # That one goes on, from a point in the middle of the first life, though there was a second one.
        for path in (FOLDER / "target/alive").iterdir():
            os.utime(path, (time.time() - 1000, time.time() - 1000))
        (FOLDER / "other").mkdir()
        third = self.server("third", BACKUP_ANNOUNCE=100_000)
        await third.start()
        token = (await self.client.post("com.atproto.server.createSession", {"identifier": did["stays"], "password": "a password"})).json()
        assert await self.post(token, "in the third life") == 200
        state = await self.until("the third life is whole", lambda it: it["backups"][0]["state"] == "well" and it["backups"][0]["bytesAtRisk"] == 0 and it["restored"]["accountsLeft"] == 0)
        check(state["backups"][0]["life"] == 3, "a server that went back to the first life begins the third")
        head = await self.repository(did["stays"])
        third.signal(signal.SIGTERM)
        await third.end()
        said, status = await self.run_command("restore", str(FOLDER / "fifth/data"))
        check(status == 0 and "of life 3" in said, "and that is what comes back next")
        # And begins a backup somewhere else, where nothing of the lives before is.
        fifth = self.server("fifth", BACKUP_FOLDER=FOLDER / "other", BACKUP_ANNOUNCE=100_000)
        check(await fifth.start() is None and any("not from the backup that the settings name" in line for line in fifth.said()), "with another backup in its settings it doesn't begin by itself")
        said, status = await self.run_command("renumber", "--old-has-ended", str(FOLDER / "fifth/data"))
        check(status == 0 and "The firehose goes on at" in said, "but if somebody says so")
        await fifth.start()
        check(posts_of(await self.client.get("com.atproto.repo.listRecords", repo=did["stays"], collection="app.bsky.feed.post")) == ["in the third life", "before"], "it has what the third life had")
        await self.until("the other backup is whole", lambda it: it["backups"][0]["state"] == "well" and it["backups"][0]["bytesAtRisk"] == 0 and it["restored"]["accountsLeft"] == 0)
        fifth.signal(signal.SIGTERM)
        await fifth.end()
        said, status = await self.run_command("restore", str(FOLDER / "sixth/data"), DIAMONDBACK_BACKUP_FOLDER=str(FOLDER / "other"))
        check(status == 0 and "of life 1" in said, "a restored server can begin a backup in an empty place, and that can be restored")
        sixth = await self.to_look_at("sixth")
        await sixth.start()
        check(posts_of(await self.client.get("com.atproto.repo.listRecords", repo=did["stays"], collection="app.bsky.feed.post")) == ["in the third life", "before"], "with all that there was")
        check((await self.repository(did["stays"]))[1] == head[1], "and the same root")
        sixth.signal(signal.SIGKILL)
        await sixth.end()
        said, status = await self.run_command("restore", "--before", when, "--keep-sessions", str(FOLDER / "fourth/data"))
        check(status == 0 and "sessions go on" in said, "unless --keep-sessions says so")
        await self.spaces()
        print(f"{checks[0]} checks went as expected, {checks[1]} didn't")

    async def spaces(self):
        """What is in a space, and nowhere in public: records are rows, and a blob that only such a record names has a file as any other."""
        shutil.rmtree(FOLDER / "target")
        (FOLDER / "target").mkdir()
        one = self.server("spaces", SPACES="true")
        await one.start()
        answer = await self.client.post("com.atproto.server.createAccount", {"handle": "author.pds.test", "email": "author@mail.test", "password": "a password"})
        author = answer.json()
        did, token = author["did"], author["accessJwt"]
        made = await self.client.post("com.atproto.space.createSpace", {"spaceType": "com.example.forum", "skey": "main", "policy": {"$type": "com.atproto.memberspace.policy"}}, token)
        assert made.status == 200, made.json()
        space = made.json()["space"]
        picture = b"\x89PNG\r\n\x1a\n" + random.Random(5).randbytes(9_000_000 // 20)
        blob = (await self.client.ask("POST", "/xrpc/com.atproto.repo.uploadBlob", picture, token, "image/png")).json()["blob"]
        cid = blob["ref"]["$link"]
        for rkey, record in (("a", {"$type": "com.example.note", "text": "only for members", "picture": blob}), ("b", {"$type": "com.example.note", "text": "and this"})):
            answer = await self.client.post("com.atproto.space.createRecord", {"space": space, "repo": did, "collection": "com.example.note", "rkey": rkey, "record": record}, token)
            assert answer.status == 200, answer.json()
        await self.until("the backup has the space", lambda it: it["backups"][0]["state"] == "well" and it["backups"][0]["bytesAtRisk"] == 0)
        # Everything goes once more by what the rows name, and not because it was uploaded a moment ago.
        one.signal(signal.SIGTERM)
        await one.end()
        shutil.rmtree(FOLDER / "target")
        (FOLDER / "target").mkdir()
        one = self.server("spaces", SPACES="true")
        await one.start()
        await self.until("another backup has it", lambda it: it["backups"][0]["state"] == "well" and it["backups"][0]["bytesAtRisk"] == 0)

        async def read():
            records = await self.client.get("com.atproto.space.listRecords", token=token, space=space, repo=did)
            its = await self.client.get("com.atproto.space.getBlob", token=token, space=space, repo=did, cid=cid)
            commit = await self.client.get("com.atproto.space.getLatestCommit", token=token, space=space, repo=did)
            return records.json().get("records"), its.body, commit.json()["commit"]["data"] if commit.status == 200 else commit.json()

        async def latest():
            return (await self.client.get("com.atproto.space.getLatestCommit", token=token, space=space, repo=did)).json()["commit"]["rev"]

        before = await read()
        check(len(before[0]) == 2 and before[1] == picture, "spaces: the server has two records and a blob in a space")
        # One more that the backup never gets, though whoever syncs the space may have it.
        os.rename(FOLDER / "target", FOLDER / "away")
        answer = await self.client.post("com.atproto.space.createRecord", {"space": space, "repo": did, "collection": "com.example.note", "rkey": "c", "record": {"$type": "com.example.note", "text": "lost"}}, token)
        assert answer.status == 200, answer.json()
        lost = await latest()
        one.signal(signal.SIGKILL)
        await one.end()
        os.rename(FOLDER / "away", FOLDER / "target")
        said, status = await self.run_command("check-backup", "--all")
        check(status == 0, "spaces: check-backup finds all that is needed")
        said, status = await self.run_command("restore", str(FOLDER / "spaces-again/data"))
        check(status == 0 and "LACKS" not in said and " 1 blobs" in said, "spaces: a restore finds the blob that only a space names")
        again = await self.to_look_at("spaces-again")
        again.environment["DIAMONDBACK_SPACES"] = "true"
        await again.start()
        check(await self.post(author, "with the old session") in (400, 401), "spaces: `renumber` has ended the sessions, though the point was the newest")
        author = (await self.client.post("com.atproto.server.createSession", {"identifier": did, "password": "a password"})).json()
        token = author["accessJwt"]
        # Its public repository has said something by itself, and that says nothing of the spaces.
        assert await self.post(author, "right away") == 200
        await self.until("others have heard of all accounts", lambda it: it["restored"]["accountsLeft"] == 0)
        check((rev := await latest()) > lost, f"spaces: after the restore the repository there has a rev above the one that is lost: {lost}, {rev}")
        check(await read() == before, "spaces: and the restored server has the same records, the same blob and the same set hash")
        check((await self.client.get("com.atproto.sync.getBlob", did=did, cid=cid)).status == 400, "spaces: which nobody gets as a public one")
        again.signal(signal.SIGKILL)
        await again.end()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=pathlib.Path, default=RIG / "target/debug/diamondback")
    asyncio.run(Tests(parser.parse_args().binary).run())
    sys.exit(1 if checks[1] else 0)


if __name__ == "__main__":
    main()
