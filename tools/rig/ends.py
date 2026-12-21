#!/usr/bin/env python3
"""What clients see, and what is there afterwards, when the whole server has to stop or can't go on.

    tools/rig/build.py --real store build
    tools/rig/ends.py term       # a SIGTERM in the middle of 100 uploads and 100 sign-ins
    tools/rig/ends.py sync       # a disk that fails a sync in the middle of writes
    tools/rig/ends.py full       # a disk with no room left, in a container without a network
    tools/rig/ends.py leave      # clients that leave while their request is under way. This one ends nothing
    tools/rig/ends.py blind      # a sandbox that doesn't let it ask how much of the disk is free. Nor does this one
    tools/rig/ends.py quota      # DIAMONDBACK_ACCOUNT_BLOBS, with uploads at once, over a kill, and when records go. Nor does this one
    tools/rig/ends.py size       # a file that has got as large as the process may make one, with the signal for that ignored and not
    tools/rig/ends.py lives      # a host that lost its data and begins anew under its name, and consumers that still have a cursor from before
    tools/rig/crash/plants.py keeps && tools/rig/ends.py lost         # events that a disk has damaged, and relays that come back at once whenever their stream ends there. Six minutes, and it ends nothing
    tools/rig/crash/plants.py panics && tools/rig/ends.py panic      # a request that panics, on an event loop and in a lane
    tools/rig/ends.py log        # a standard error that can't be written, or that nobody reads, or that is closed. With `--binary` and the
                                 # program that `plants.py panics` makes, each of these servers panics at last, else each gets a SIGTERM

After each of them the server starts again on the same folder, and everything that was answered with a 200 has to be there. crash.py is the
one that does this again and again, at moments of its own. The exit status is 0 if nothing was wrong.
"""

import argparse
import asyncio
import collections
import errno
import json
import os
import pathlib
import random
import resource
import shutil
import signal
import subprocess
import sys
import time

HERE = pathlib.Path(__file__).resolve().parent
sys.path[:0] = [str(HERE / "crash"), str(HERE.parent)]

import paths  # noqa: E402
from accounts import NOTE, Account, Blob, Session  # noqa: E402
from server import Server, free_port, is_static  # noqa: E402
from wire import Client, Frame, NoAnswer, World, consume  # noqa: E402

RIG = pathlib.Path(os.environ.get("RIG", paths.WORK / "rig/build"))
SCRATCH = pathlib.Path(os.environ.get("TMPDIR", RIG.parent / "tmp")) / "ends"
MB = 1 << 20
# What needs a program of plants.py.
PLANTED = {"panic": "panics", "lost": "keeps"}
# main.rt's GRACE_MS and REST_MS, and what a busy machine may add.
LONGEST_END = 5 + 2 + 3


class Site:
    """A server and what clients know of it."""

    def __init__(self, name, binary, folder=None):
        self.folder = folder or SCRATCH / name
        shutil.rmtree(self.folder, ignore_errors=True)
        self.folder.mkdir(parents=True, exist_ok=True)
        self.random = random.Random(name)
        self.binary, self.bad = binary, []
        self.accounts, self.addresses = [], 0
        # What was answered with a 200: uploads that no record names, records, and sessions.
        self.uploads, self.records, self.sessions = [], [], []

    async def begin(self, accounts, **settings):
        self.world = World(random.Random("the world"))
        self.port = free_port()
        self.server = Server(self.binary, self.folder, self.port, await self.world.start(), more=settings)
        await self.start()
        for number in range(accounts):
            await self.sign_up(number)

    async def sign_up(self, number):
        account = Account(f"user{number}", number)
        answer = await self.client().post("com.atproto.server.createAccount", {"handle": account.handle, "email": account.email, "password": account.password})
        if answer.status != 200:
            sys.exit(f"no account: {answer.status} {answer.error}")
        account.did = answer.json()["did"]
        account.sessions.append(Session(answer.json()))
        self.accounts.append(account)

    async def start(self):
        took = await self.server.start()
        if took is None:
            sys.exit(f"the server ends with {self.server.process.returncode}: {self.server.said()[-3:]}")
        return took

    def client(self):
        """One at an address of its own."""
        self.addresses += 1
        return Client(self.port, f"10.7.{self.addresses // 250}.{self.addresses % 250 + 1}")

    def wrong(self, what):
        self.bad.append(what)
        print(f"  WRONG: {what}")

    # ---- What clients do. Each gives the status, or why there is none.

    async def upload(self, account, size, seconds=0.0):
        """Sends a blob in small pieces, over so many seconds."""
        # One in 2,000 that begins at random looks like an MP3, and then the server says so.
        blob = Blob(b"rig " + self.random.randbytes(size - 4), "application/octet-stream")
        client = self.client()
        try:
            client.reader, client.writer = await asyncio.open_connection("127.0.0.1", self.port, limit=MB)
            head = ["POST /xrpc/com.atproto.repo.uploadBlob HTTP/1.1", "Host: pds.test", f"X-Forwarded-For: {client.address}"]
            head += [f"Authorization: Bearer {account.token}", f"Content-Type: {blob.mime}", f"Content-Length: {size}"]
            client.writer.write("\r\n".join(head).encode() + b"\r\n\r\n")
            pieces = max(1, int(seconds * 20))
            for i in range(pieces):
                client.writer.write(blob.bytes[size * i // pieces : size * (i + 1) // pieces])
                await client.writer.drain()
                if seconds:
                    await asyncio.sleep(seconds / pieces)
            answer = await client.read()
        except (OSError, EOFError):
            return "closed without an answer"
        finally:
            client.close()
        if answer.status == 200:
            self.uploads.append((account, blob))
            return 200
        return f"{answer.status} {answer.error}"

    async def sign_in(self, account):
        client = self.client()
        try:
            answer = await client.post("com.atproto.server.createSession", {"identifier": account.handle, "password": account.password})
        except (OSError, NoAnswer):
            return "closed without an answer"
        finally:
            client.close()
        if answer.status == 200:
            self.sessions.append((account, Session(answer.json())))
            return 200
        return f"{answer.status} {answer.error}"

    async def create(self, account, client, text="x", blob=None):
        record = {"$type": NOTE, "text": text}
        if blob:
            record["file"] = blob.json()
        try:
            answer = await client.post("com.atproto.repo.createRecord", {"repo": account.did, "collection": NOTE, "record": record}, account.token)
        except (OSError, NoAnswer):
            return "closed without an answer"
        if answer.status == 200:
            self.records.append((account, answer.json()["uri"].rsplit("/", 1)[1], record, blob))
            return 200
        return f"{answer.status} {answer.error}"

    # ---- What has to be there

    async def look(self):
        """Whether everything that was answered with a 200 is there."""
        client = self.client()
        missing = collections.Counter()
        for account, session in self.sessions:
            # The new session of an answer to refreshSession doesn't count: the next look asks with the old one, within its hours of grace.
            for method, verb, token in (("getSession", client.get, session.access), ("refreshSession", client.post, session.refresh)):
                answer = await verb(f"com.atproto.server.{method}", token=token)
                missing[f"session, says {method}"] += answer.status != 200
        # A record can only name a blob that is there. From then on it has a getBlob.
        for account, blob in self.uploads:
            status = await self.create(account, client, blob=blob)
            missing[f"upload, says createRecord with {status}," if status != 200 else "upload"] += status != 200
        self.uploads = []
        for account, key, record, blob in self.records:
            answer = await client.get("com.atproto.repo.getRecord", repo=account.did, collection=NOTE, rkey=key)
            missing["record"] += answer.status != 200 or answer.json()["value"] != record
            if blob:
                answer = await client.get("com.atproto.sync.getBlob", did=account.did, cid=blob.cid)
                missing["blob"] += answer.status != 200 or answer.body != blob.bytes
        client.close()
        for what, count in missing.items():
            if count:
                self.wrong(f"{count} times a {what} that was answered with a 200 isn't there")
        print(f"  there after a start: {len(self.sessions)} sessions, {len(self.records)} records, {sum(blob is not None for *_, blob in self.records)} blobs")

    def seconds_used(self):
        """By the server, of any CPU."""
        user, system = pathlib.Path(f"/proc/{self.server.process.pid}/stat").read_text().rpartition(")")[2].split()[11:13]
        return (int(user) + int(system)) / os.sysconf("SC_CLK_TCK")

    async def finish(self):
        """A quiet end."""
        self.server.signal(signal.SIGTERM)
        if status := await self.server.end():
            self.wrong(f"the last exit status is {status}")
        for line in self.server.said():
            print(f"  the server says: {line[:300]}")


def tell(what, answers):
    for answer, count in collections.Counter(answers).most_common():
        print(f"  {count:4} {what}: {answer}")


async def term(args):
    site = Site("term", args.binary)
    await site.begin(20)
    dice = random.Random(1)
    print("SIGTERM one second after 100 uploads of 0.5 to 5 MB began, which take from 0.5 to 9 s, and 0.2 s after 100 sign-ins")
    uploads = [asyncio.create_task(site.upload(dice.choice(site.accounts), dice.randrange(MB // 2, 5 * MB), dice.uniform(0.5, 9))) for _ in range(100)]
    await asyncio.sleep(0.8)
    sign_ins = [asyncio.create_task(site.sign_in(dice.choice(site.accounts))) for _ in range(100)]
    await asyncio.sleep(0.2)
    before = sum(task.done() for task in uploads), sum(task.done() for task in sign_ins)
    began = time.monotonic()
    site.server.signal(signal.SIGTERM)

    async def knock():
        """How long somebody new still gets in."""
        while True:
            try:
                await site.client().ask("GET", "/xrpc/_health")
            except OSError:
                return time.monotonic() - began
            except NoAnswer:
                pass
            await asyncio.sleep(0.02)

    knocking = asyncio.create_task(knock())
    status = await site.server.end()
    took = time.monotonic() - began
    print(f"  {before[0]} uploads and {before[1]} sign-ins had their answer before it. Nobody new got in after {await knocking:.2f} s")
    print(f"  the process ended after {took:.2f} s with {status}")
    if status != 0 or took > LONGEST_END:
        site.wrong("that isn't how it should end")
    done, waiting = await asyncio.wait([*uploads, *sign_ins], timeout=5)
    if waiting:
        site.wrong(f"{len(waiting)} clients still wait")
    tell("uploads", [task.result() for task in uploads if task in done])
    tell("sign-ins", [task.result() for task in sign_ins if task in done])
    for task in done:
        answer = task.result()
        if answer not in (200, "closed without an answer") and not str(answer).startswith("503"):
            site.wrong(f"an answer that isn't about the end: {answer}")
    await site.start()
    await site.look()
    await site.finish()
    return site


async def sync(args):
    site = Site("sync", args.binary)
    library, switch, static = site.folder / "fail.so", site.folder / "disk is broken", is_static(args.binary)
    if not static:
        subprocess.run(["cc", "-shared", "-fPIC", "-O1", "-o", library, HERE / "crash/fail.c", "-ldl"], check=True)
    await site.begin(20)
    if not static:
        site.server.environment |= {"LD_PRELOAD": str(library), "FAILS_WHEN": str(switch)}
    for _ in range(4):
        site.server.signal(signal.SIGTERM)
        await site.server.end()
        if static:
            # It has no loader that takes another fdatasync, so strace has the kernel fail each one after so many of a thread.
            inject = f"inject=fsync,fdatasync:error=EIO:when={site.random.randrange(100, 500)}+"
            site.server.before = ["strace", "-D", "-f", "-q", "--seccomp-bpf", "-e", "trace=fsync,fdatasync", "-e", inject, "-e", "signal=none", "-o", site.folder / "strace"]
        await site.start()
        known = len(site.records)

        async def write(client):
            """Until there is no answer."""
            while (answer := await site.create(site.random.choice(site.accounts), client)) == 200:
                answered[0] = time.monotonic()
            return answer

        answered = [0.0]

        tasks = [asyncio.create_task(write(site.client())) for _ in range(30)]
        if not static:
            await asyncio.sleep(0.5 + site.random.random())
            switch.touch()
        done, waiting = await asyncio.wait(tasks, timeout=20)
        if waiting:
            site.wrong(f"{len(waiting)} clients still wait or get a 200")
            site.server.signal(signal.SIGKILL)
        status = await site.server.end()
        switch.unlink(missing_ok=True)
        print(f"every sync fails, after {len(site.records) - known} records in the middle of others: the process ended with {status}, {(time.monotonic() - answered[0]) * 1000:.0f} ms after the last answer")
        if status != 1:
            site.wrong("a sync that failed should end it with 1")
        tell("writers", [task.result() for task in done])
        for line in site.server.said():
            print(f"  the server says: {line[:200]}")
        if static:
            print(f"  strace made {(site.folder / 'strace').read_text().count('INJECTED')} syncs fail")
        site.server.before = []
        await site.start()
        await site.look()
    await site.finish()
    return site


async def leave(args):
    site = Site("leave", args.binary)
    await site.begin(4)
    files = pathlib.Path(f"/proc/{site.server.process.pid}/fd")
    account, before = site.accounts[0], len(list(files.iterdir()))
    # All from one address, which has 32 places for the disk and 4 for passwords. A place that isn't given back is missed below.
    address = "10.9.9.9"

    async def send(path, body, kind, wait):
        reader, writer = await asyncio.open_connection("127.0.0.1", site.port)
        head = f"POST /xrpc/{path} HTTP/1.1\r\nHost: pds.test\r\nX-Forwarded-For: {address}\r\nContent-Type: {kind}\r\n"
        writer.write(f"{head}Authorization: Bearer {account.token}\r\nContent-Length: {len(body)}\r\n\r\n".encode() + body)
        await writer.drain()
        await asyncio.sleep(wait)
        writer.transport.abort()

    sign_in = json.dumps({"identifier": account.handle, "password": account.password}).encode()
    for number in range(40):
        waits = [site.random.random() * 0.1 for _ in range(12)]
        await asyncio.gather(*(send("com.atproto.server.createSession", sign_in, "application/json", wait) for wait in waits[:4]))
        await asyncio.gather(*(send("com.atproto.repo.uploadBlob", site.random.randbytes(MB), "application/octet-stream", wait) for wait in waits))
    print("160 sign-ins and 480 uploads of 1 MB from one address, whose client leaves within 0.1 s after it has sent the request")
    await asyncio.sleep(3)
    client = Client(site.port, address)
    answers = await asyncio.gather(*(Client(site.port, address).post("com.atproto.server.createSession", json.loads(sign_in)) for _ in range(4)))
    tell("sign-ins at once from there afterwards", [answer.status for answer in answers])
    if any(answer.status != 200 for answer in answers):
        site.wrong("its places aren't all back")
    # What was sent as a whole is done, though nobody waits for the answer: 1 MB each, up to the most that wait for a record.
    refused = await client.ask("POST", "/xrpc/com.atproto.repo.uploadBlob", b"one more" * (MB // 8), account.token, kind="application/octet-stream")
    print(f"  one more upload: {refused.status} {refused.error if refused.status != 200 else ''}")
    folder = next((site.folder / "data/blobs").iterdir())
    print(f"  files of uploads: {sum(1 for _ in folder.iterdir())}")
    client.close()
    await asyncio.sleep(0.5)
    left = len(list(files.iterdir()))
    if left > before + 4:
        site.wrong(f"{left} files are open, and {before} were at first")
    await site.finish()
    return site


class Listener:
    """Somebody at the firehose, who stays until the server ends it."""

    def __init__(self, site, cursor):
        self.cursor, self.heard = cursor, []
        self.task = asyncio.create_task(consume(site.port, cursor, self.hear))

    def hear(self, payload):
        frame = Frame(payload)
        self.heard.append(frame.seq if frame.error is None else frame.error.get("error") or frame.error["name"])


async def lives(args):
    site = Site("lives", args.binary)
    await site.begin(1)
    client = site.client()

    async def write(count):
        for _ in range(count):
            if (answer := await site.create(site.accounts[-1], client)) != 200:
                site.wrong(f"a record is answered {answer}")

    async def expect(what, cases):
        """Each with what it has to have heard by now, and whether it is still there."""
        await asyncio.sleep(1)
        right = 0
        for listener, heard, stays in cases:
            if listener.heard == heard and listener.task.done() != stays:
                right += 1
            else:
                site.wrong(f"{what}, one with the cursor {listener.cursor} has heard {listener.heard} and {'left' if listener.task.done() else 'stays'}, and it should be {heard}")
        print(f"  {what}: {right} of {len(cases)} consumers have heard what they should")

    await write(20)
    first = Listener(site, 0)
    await asyncio.sleep(1)
    old = first.heard
    if len(old) < 21 or old != sorted(old):
        site.wrong(f"the first life's events: {old}")
    print(f"a first life with {len(old)} events, {old[0]} to {old[-1]}. It ends, its data go, and a second one begins")
    site.server.signal(signal.SIGTERM)
    await site.server.end()
    client.close()
    shutil.rmtree(site.folder / "data")
    site.accounts, site.records, site.sessions = [], [], []
    await site.start()
    outdated, future = "OutdatedCursor", (1 << 53) - 1
    known = [Listener(site, cursor) for cursor in (old[0], old[10], old[-1])]
    new, now = Listener(site, 0), Listener(site, None)
    refused = Listener(site, future), ["FutureCursor"], False
    await expect("before the first event", [refused, (new, [], True), (now, [], True), *((it, [outdated], True) for it in known)])
    await site.sign_up(1)
    await write(5)
    await asyncio.sleep(1)
    events = list(new.heard)
    if len(events) < 6 or events[0] <= old[-1]:
        site.wrong(f"the second life's events: {events}")
    late = [Listener(site, cursor) for cursor in (old[0], old[-1])]
    refused = Listener(site, future), ["FutureCursor"], False
    own = [(Listener(site, events[at]), events[at + 1 :], True) for at in (0, 3, len(events) - 1)]
    everybody = [(it, [outdated, *events], True) for it in [*known, *late]]
    await expect(f"with {len(events)} events, {events[0]} to {events[-1]}", [refused, (new, events, True), (now, events, True), *own, *everybody])
    print("a kill, and a start")
    site.server.signal(signal.SIGKILL)
    await site.server.end()
    client.close()
    await site.start()
    late = [(Listener(site, cursor), [outdated, *events], True) for cursor in (old[0], old[-1])]
    own = [(Listener(site, events[at]), events[at + 1 :], True) for at in (0, len(events) - 1)]
    await expect("after it", [(Listener(site, 0), events, True), *own, *late])
    await site.look()
    await site.finish()
    return site


class Relay:
    """Somebody at the firehose who comes back at once whenever the stream ends, from the last event that it has, as a relay may after an error."""

    def __init__(self, site, cursor):
        self.cursor, self.heard, self.dials = cursor, [], 0
        self.task = asyncio.create_task(self.stay(site, cursor))

    async def stay(self, site, cursor):
        while True:
            self.dials += 1
            self.now = Listener(site, cursor)
            await self.now.task
            if self.now.heard[-1:] != ["InternalServerError"]:
                site.wrong(f"the stream of one that had come up to {cursor} ended with {self.now.heard[-1:]}")
                return
            self.heard += self.now.heard[:-1]
            cursor = max(it for it in [cursor, *self.heard] if it != "OutdatedCursor")

    def all(self):
        return self.heard + self.now.heard


async def lost(args):
    """The events of a place that a disk has damaged, with those times of the store that a server has: it takes six minutes."""
    site = Site("lost", args.binary)
    await site.begin(3)
    dice = random.Random(1)

    async def write(count):
        client = site.client()
        for _ in range(count):
            if (answer := await site.create(dice.choice(site.accounts), client, "x" * 900)) != 200:
                site.wrong(f"a record is answered {answer}")
        client.close()

    async def measure(what, seconds):
        """What writes take meanwhile, and what the server needs for all."""
        client, took, began, used = site.client(), [], time.monotonic(), site.seconds_used()
        dials = sum(relay.dials for relay in relays)
        while time.monotonic() - began < seconds:
            before = time.monotonic()
            await site.create(site.accounts[0], client)
            took.append(1000 * (time.monotonic() - before))
            await asyncio.sleep(0.02)
        client.close()
        took.sort()
        dials, share = sum(relay.dials for relay in relays) - dials, (site.seconds_used() - used) / seconds
        print(f"  {what}: a write takes {took[len(took) // 2]:.1f} ms, one in a hundred {took[len(took) * 99 // 100]:.1f}. {dials / seconds:.0f} streams a second end, the server has {share:.2f} CPUs")

    async def expect(what, listeners):
        # This script needs its time to read them.
        began = time.monotonic()
        while time.monotonic() - began < 60 and any(heard()[-1:] != live.heard[-1:] for _, heard in listeners):
            await asyncio.sleep(1)
        events, right = [it for it in live.heard if it not in gone], 0
        for listener, heard in listeners:
            wanted, is_told = [], False
            for position in sorted([*events, *gone]):
                if position > listener.cursor and position not in gone:
                    wanted.append(position)
                elif position > listener.cursor and wanted[-1:] != ["OutdatedCursor"]:
                    wanted.append("OutdatedCursor")
            if heard() == wanted and not listener.task.done():
                right += 1
            else:
                at = next((at for at, (a, b) in enumerate(zip(heard(), wanted)) if a != b), min(len(heard()), len(wanted)))
                site.wrong(f"{what}, one with the cursor {listener.cursor} {'has left' if listener.task.done() else 'stays'}, and has {heard()[at : at + 3]} where {wanted[at : at + 3]} should be")
        print(f"  {what}: {right} of {len(listeners)} consumers have heard what they should")

    live, relays, gone = Listener(site, 0), [], []
    await asyncio.gather(*(write(500) for _ in range(8)))
    # The next file, and a checkpoint behind it: a start doesn't read what is damaged.
    await asyncio.sleep(12)
    await write(20)
    await asyncio.sleep(12)
    events = list(live.heard)
    if len(events) < 4000 or events != sorted(events):
        site.wrong(f"{len(events)} events before anything is damaged")
    await measure("with nothing damaged", 10)
    at = len(events) // 4
    gone += [events[at], events[at + 2], *events[at + 5 : at + 25]]
    files = {int(path.stem, 16): path for path in site.folder.glob("data/**/log/*.log")}
    first = max(it for it in files if it <= gone[0])
    if any(gone[0] < it <= gone[-1] for it in files):
        sys.exit("VOID: these events are in two files")
    with open(files[first], "r+b") as file:
        for position in gone:
            file.seek(4096 + position - first + 100)
            byte = file.read(1)[0]
            file.seek(-1, os.SEEK_CUR)
            file.write(bytes([byte ^ 1]))
    print(f"{len(events)} events, and {len(gone)} of them are damaged, {gone[0]} to {gone[-1]}. Six relays come back whenever their stream ends")
    began = time.monotonic()
    relays += [Relay(site, cursor) for cursor in (0, 0, events[at - 1], events[at - 1], events[at + 1], events[at + 10])]
    await asyncio.sleep(5)
    if early := [relay.cursor for relay in relays if relay.now.heard and relay.now.heard[-1] == events[-1]]:
        site.wrong(f"those with the cursors {early} came past the place at once")
    await measure("while the store still tries", 60)
    while time.monotonic() - began < 400 and any(len(relay.now.heard) < 1000 for relay in relays):
        await asyncio.sleep(0.05)
    took = time.monotonic() - began
    print(f"  {took:.0f} s after the first came there, all go on. They came {', '.join(str(relay.dials) for relay in relays)} times")
    if not 299 < took < 315:
        site.wrong(f"it took {took:.0f} s")
    await write(20)
    late = [Listener(site, cursor) for cursor in (0, events[at - 1], events[at], events[at + 1], events[at + 2], events[at + 10], events[at + 24], events[-1])]
    await expect("then", [*((it, it.all) for it in relays), *((it, lambda it=it: it.heard) for it in late)])
    if live.task.done() or live.heard[: len(events)] != events or "OutdatedCursor" in live.heard:
        site.wrong(f"one that was there all the time {'has left' if live.task.done() else 'stays'}, and has heard {live.heard[-1:]} last")
    await measure("with the place given up", 10)
    said = [line for line in site.server.said() if line.startswith("store: ")]
    for line in said:
        print(f"  the server says: {line[:300]}")
    given_up = [line for line in said if "any more" in line]
    if len(given_up) != 1 or f"{len(gone)} events, the first at {gone[0]} and the last at {gone[-1]}," not in given_up[0]:
        site.wrong("that isn't one line that says what was lost")
    for relay in relays:
        relay.task.cancel()
    site.server.signal(signal.SIGTERM)
    await site.server.end()
    await site.start()
    again = Listener(site, 0)
    await asyncio.sleep(2)
    if again.heard != [*events[:at], "InternalServerError"]:
        site.wrong(f"after a start one with the cursor 0 hears {len(again.heard)} events, and at last {again.heard[-1:]}")
    await site.look()
    await site.finish()
    return site


async def blind(args):
    site = Site("blind", args.binary)
    wrapper = site.folder / "blind"
    subprocess.run(["cc", "-O1", "-o", wrapper, HERE / "crash/blind.c"], check=True)
    # More than any disk has: whoever can ask refuses every upload.
    await site.begin(1, DIAMONDBACK_KEEP_FREE=str(1 << 62))
    for before, wanted, lines in (([], "503 NotEnoughResources: Not Enough Resources", 0), ([wrapper], 200, 1)):
        site.server.signal(signal.SIGTERM)
        await site.server.end()
        site.server.said()
        site.server.before = before
        await site.start()
        answers = [await site.upload(site.accounts[0], 1000) for _ in range(3)]
        said = [line for line in site.server.said() if "how much of the disk is free" in line]
        print(f"{'can' if not before else 'may not'} ask for the free space: {answers}, and the log says {said}")
        if [str(answer) for answer in answers] != [str(wanted)] * 3 or len(said) != lines:
            site.wrong(f"that should be {wanted}, and {lines} lines")
    await site.look()
    await site.finish()
    return site


async def quota(args):
    """What an account's blobs may take. It is far below what may wait for a record, so no other limit is seen."""
    fit, size = 10, 1_000_000
    full = "400 AccountBlobsFull"
    site = Site("quota", args.binary)
    await site.begin(8, DIAMONDBACK_ACCOUNT_BLOBS=str(fit * size + size // 2), DIAMONDBACK_RATE_LIMITS="true")
    accounts, others = site.accounts[:4], site.accounts[4:]

    def short(answer):
        return full if str(answer).startswith(full) else answer

    async def at_once(room, why):
        """20 uploads to each account, each of which would fit if it were alone, or none would. Their last bytes come at about the same time."""
        for account in accounts:
            answers = [short(answer) for answer in await asyncio.gather(*(site.upload(account, size, 0.5) for _ in range(20)))]
            tell(f"of 20 uploads at once {why}", answers)
            if collections.Counter(answers) != collections.Counter({200: room, full: 20 - room}):
                site.wrong(f"there is room for {room} {why}")

    async def kill():
        site.server.signal(signal.SIGKILL)
        await site.server.end()
        await site.start()

    async def on_disk(*expected):
        """The files are what this is about. One that isn't kept is there for a moment."""
        await asyncio.sleep(0.5)
        taken = sorted(sum(file.stat().st_size for file in folder.iterdir()) for folder in (site.folder / "data/blobs").iterdir())
        print(f"  MB in the files of each account: {[bytes_ / size for bytes_ in taken]}")
        if taken != sorted(many * size for many in expected):
            site.wrong(f"that should be {expected}")

    print(f"accounts that may have {fit}.5 MB of blobs each")
    await at_once(fit, "to an account without any")
    await on_disk(*[fit] * 4)
    print("a kill, and a start")
    await kill()
    await at_once(0, "after a kill")
    # That writes a record for each.
    await site.look()
    await at_once(0, "when records name them all")
    print("another kill, and a start")
    await kill()
    await at_once(0, "after another kill")

    client = site.client()
    for account in accounts:
        blobs = [blob for owner, _, _, blob in site.records if owner is account]
        again = await client.ask("POST", "/xrpc/com.atproto.repo.uploadBlob", blobs[0].bytes, account.token, kind=blobs[0].mime)
        if again.status != 200:
            site.wrong(f"a blob that the account has is answered {again.status} {again.error}")
        # The first has two records, and stays while there is one.
        if await site.create(account, client, blob=blobs[0]) != 200:
            site.wrong("a second record for a blob isn't taken")
        for blob in blobs[:4]:
            place = next(i for i, (owner, _, _, its) in enumerate(site.records) if owner is account and its is blob)
            answer = await client.post("com.atproto.repo.deleteRecord", {"repo": account.did, "collection": NOTE, "rkey": site.records.pop(place)[1]}, account.token)
            if answer.status != 200:
                site.wrong(f"a deleteRecord is answered {answer.status} {answer.error}")
    client.close()
    print("four records of each account go. One of their blobs has another record")
    await on_disk(*[fit - 3] * 4)
    await at_once(3, "after that")
    print("a third kill, and a start")
    await kill()
    await at_once(0, "after a third kill")
    await on_disk(*[fit] * 4)

    print("a kill in the middle of 20 uploads to each of four others, a start, and 20 more to each")
    tasks = [asyncio.create_task(site.upload(account, size, 0.5)) for account in others for _ in range(20)]
    await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
    await kill()
    tell("uploads before it", [short(await task) for task in tasks])
    # Some were kept and never answered, so nobody knows here how many more there is room for. But then it is full.
    tell("uploads after it", [short(answer) for answer in await asyncio.gather(*(site.upload(account, size, 0.5) for account in others for _ in range(20)))])
    await on_disk(*[fit] * 8)
    await site.look()
    await site.finish()
    return site


async def panic(args):
    site = Site("panic", args.binary)
    await site.begin(20)
    dice = random.Random(2)
    ends = []
    for where in ["on an event loop", "in the lane for passwords", "index", "overflow", "unwrap", "again"]:
        print(f"a request that panics, {where}")
        clients = [site.client() for _ in range(20)]
        tasks = [asyncio.create_task(site.upload(dice.choice(site.accounts), MB, dice.uniform(0.1, 2))) for _ in range(20)]
        tasks += [asyncio.create_task(site.sign_in(dice.choice(site.accounts))) for _ in range(10)]
        for client in clients:
            for number in range(3):
                tasks.append(asyncio.create_task(site.create(dice.choice(site.accounts), site.client(), str(number))))
        await asyncio.sleep(0.5)
        began = time.monotonic()
        attacker = site.client()
        try:
            if where.startswith("in the"):
                answer = await attacker.post("com.atproto.server.createSession", {"identifier": site.accounts[0].handle, "password": "panic"})
            else:
                answer = await attacker.ask("GET", f"/xrpc/com.atproto.server.describeServer?panic={where.split()[0]}")
            site.wrong(f"it was answered {answer.status}. Was plants.py run?")
            site.server.signal(signal.SIGKILL)
        except NoAnswer:
            print("  whoever sent it gets no answer")
        status = await site.server.end()
        ends.append(status)
        print(f"  the process ends after {(time.monotonic() - began) * 1000:.0f} ms with {status}")
        # rustc's panic ends in a SIGABRT, and Rattle's in a SIGILL.
        if status not in (-signal.SIGABRT, -signal.SIGILL):
            site.wrong("a panic should end the process")
        done, waiting = await asyncio.wait(tasks, timeout=5)
        if waiting:
            site.wrong(f"{len(waiting)} clients still wait")
        tell("others", [task.result() for task in done])
        for line in site.server.said():
            print(f"  the server says: {line[:200]}")
        began = time.monotonic()
        await site.start()
        print(f"  the next one answers after {(time.monotonic() - began) * 1000:.0f} ms")
    await site.look()
    await site.finish()
    return site


def unread():
    """A pipe that is full already, and its other end."""
    reader, writer = os.pipe()
    os.set_blocking(writer, False)
    try:
        while True:
            os.write(writer, b"x")
    except BlockingIOError:
        os.set_blocking(writer, True)
    return os.fdopen(reader, "rb"), os.fdopen(writer, "wb")


async def log(args):
    site = Site("log", args.binary)
    await site.begin(1)
    account, server = site.accounts[0], site.server
    server.signal(signal.SIGTERM)
    await server.end()
    kinds = ["a file", "/dev/full", "a pipe whose reader has gone", "a pipe that nobody reads"]
    for kind in [*kinds, "input is closed", "output is closed", "standard error is closed", "all three are closed"]:
        server.errors = server.prepare = kept = None
        shut = {"input": [0], "output": [1], "standard": [2], "all": [0, 1, 2]}.get(kind.split()[0], [])
        if shut:
            server.prepare = lambda shut=shut: [os.close(number) for number in shut]
        elif kind == "/dev/full":
            server.errors = open(kind, "wb")
        elif kind.startswith("a pipe"):
            kept, server.errors = unread()
            if kind.endswith("gone"):
                kept.close()
        print(kind if shut else f"standard error is {kind}")
        try:
            took = await asyncio.wait_for(server.start(), 10)
        except TimeoutError:
            took = None
        if took is None:
            site.wrong(f"it doesn't answer: {server.process.returncode}")
            server.signal(signal.SIGKILL)
            await server.end()
            continue
        # Nothing of the store's may have one of these numbers.
        files = [os.readlink(f"/proc/{server.process.pid}/fd/{number}") for number in range(3)]
        expected = [str(server.log)] * 3 if kind == "a file" else ["/dev/null"] * 3
        if any(files[number] != expected[number] for number in shut) or any("/data/" in file for file in files):
            site.wrong(f"files 0 to 2 are {files}")
        client = site.client()
        answers = [await site.create(account, client, kind), await site.upload(account, 1000), await site.sign_in(account)]
        began, stop = time.monotonic(), "a SIGTERM"
        try:
            await client.ask("GET", "/xrpc/com.atproto.server.describeServer?panic=index")
            server.signal(signal.SIGTERM)
            right = [0]
        except NoAnswer:
            stop, right = "a panic", [-signal.SIGABRT, -signal.SIGILL]
        client.close()
        status = await server.end()
        said = [line for line in server.said() if "panicked at" in line]
        print(f"  starts in {took * 1000:.0f} ms, a record, an upload and a sign-in: {answers}; ends after {stop} with {status}, {(time.monotonic() - began) * 1000:.0f} ms")
        for line in said:
            print(f"  the server says: {line[:200]}")
        if answers != [200] * 3 or status not in right:
            site.wrong("that isn't as it should be")
        if stop == "a panic" and not said and not (server.errors or 2 in shut):
            site.wrong("the log doesn't say that it panicked")
        for file in (kept, server.errors):
            if file:
                file.close()
    server.errors = server.prepare = None
    await site.start()
    await site.look()
    await site.finish()
    return site


async def full(args):
    """Runs in the container, where /data is a small disk."""
    site = Site("full", args.binary, pathlib.Path("/data/full"))
    await site.begin(4, DIAMONDBACK_KEEP_FREE=str(100 * MB))
    account, client = site.accounts[0], site.client()

    async def reads():
        """What only reads has to go on."""
        record = site.records[0]
        answers = {
            "getRecord": await client.get("com.atproto.repo.getRecord", repo=record[0].did, collection=NOTE, rkey=record[1]),
            "listRecords": await client.get("com.atproto.repo.listRecords", repo=account.did, collection=NOTE, limit=10),
            "getRepo": await client.get("com.atproto.sync.getRepo", did=account.did),
            "getSession": await client.get("com.atproto.server.getSession", token=account.token),
            "describeServer": await client.get("com.atproto.server.describeServer"),
        }
        for what, answer in answers.items():
            if answer.status != 200:
                site.wrong(f"{what} is answered {answer.status} {answer.error}")
        print(f"  reads: {', '.join(f'{what} {answer.status}' for what, answer in answers.items())}")

    def free():
        there = os.statvfs("/data")
        return there.f_bavail * there.f_frsize

    async def until(what, status, ask, most):
        for number in range(most):
            answer = await ask()
            if status(answer):
                print(f"  {what}: number {number + 1} is answered {answer}, with {free() / MB:.1f} MB free")
                return answer
        site.wrong(f"{what}: none of {most} was")

    await site.create(account, client)
    # Three files of 64 MB: the log's, the next one, and what a start writes into.
    log = site.folder / "data"
    for _ in range(100):
        if names := sorted(str(path.relative_to(log)) for path in log.rglob("*") if path.is_file() and path.stat().st_size == 64 * MB):
            if len(names) == 3:
                break
        await asyncio.sleep(0.1)
    print(f"the store's large files: {names}")
    print(f"a disk with {free() / MB:.0f} MB free. Something else takes all but 130 MB of them, and uploads have to leave 100 MB")
    ballast = pathlib.Path("/data/ballast")
    with open(ballast, "wb") as file:
        os.posix_fallocate(file.fileno(), 0, free() - 130 * MB)
    print("uploads until one is refused")
    await until("uploads", lambda answer: answer != 200, lambda: site.upload(account, 4 * MB), 40)
    if free() < 95 * MB:
        site.wrong("uploads took more than they may")
    print("a kill, and a start")
    site.server.signal(signal.SIGKILL)
    await site.server.end()
    client.close()
    await site.start()
    await reads()
    print("records until one is refused")
    refused = await until("records of 0.9 MB", lambda answer: answer != 200, lambda: site.create(account, client, "x" * 900_000), 400)
    if refused and not str(refused).startswith("503"):
        site.wrong("it should be a 503")
    await reads()
    print(f"  a sign-in: {await site.sign_in(account)}")
    # They are kept room for.
    key = site.records.pop()
    answer = await client.post("com.atproto.repo.deleteRecord", {"repo": account.did, "collection": NOTE, "rkey": key[1]}, account.token)
    print(f"  a deleteRecord: {answer.status} {answer.error if answer.status != 200 else ''}")
    if answer.status == 200:
        gone = await client.get("com.atproto.repo.getRecord", repo=account.did, collection=NOTE, rkey=key[1])
        if gone.status == 200:
            site.wrong("a record that was deleted is there")
    else:
        site.records.append(key)
    if site.server.process.returncode is not None:
        site.wrong(f"the process has ended with {site.server.process.returncode}")
    site.server.signal(signal.SIGKILL)
    await site.server.end()
    client.close()
    # The store tries again and again to make its next file. What the kill left of that would be room for the start, so something else gets it.
    left = log / "store/log/next"
    if left.exists():
        print(f"  the kill left {left.stat().st_size / MB:.0f} MB of the store's next file")
        left.unlink()
    with open(ballast, "ab", buffering=0) as file:
        try:
            while True:
                file.write(bytes(4096))
        except OSError as error:
            if error.errno != errno.ENOSPC:
                raise
    print(f"a kill, and a start with {free()} bytes free")
    if (took := await site.server.start()) is None:
        site.wrong(f"it doesn't start: {site.server.said()[-2:]}")
    else:
        print(f"  it answers after {took * 1000:.0f} ms")
        await reads()
        print(f"  a record: {await site.create(account, client)}, with {free() / MB:.0f} MB free")
        # The room of the file that a start replaces is all there is for the next start's, and it takes a moment to make that.
        for _ in range(8):
            site.server.signal(signal.SIGKILL)
            await site.server.end()
            client.close()
            if await site.server.start() is None:
                site.wrong(f"it doesn't start after a kill that came soon: {site.server.said()[-2:]}")
                break
            await asyncio.sleep(site.random.random() * 0.3)
        else:
            print("  eight kills within 0.3 s after a start: it starts each time")
    print("the ballast goes")
    ballast.unlink()
    if site.server.process.returncode is not None:
        await site.start()
    began = time.monotonic()
    while (answer := await site.create(account, client)) != 200 and time.monotonic() - began < 60:
        await asyncio.sleep(0.2)
    print(f"  after {time.monotonic() - began:.1f} s a record is answered {answer}, and an upload {await site.upload(account, 4 * MB)}, with {free() / MB:.0f} MB free")
    if answer != 200:
        site.wrong("it doesn't recover")
    if site.server.process.returncode is not None:
        site.wrong(f"the process has ended with {site.server.process.returncode}")
        for line in site.server.said()[-20:]:
            print(f"  the server says: {line[:300]}")
        await site.start()
    await site.look()
    await site.finish()
    return site


def in_a_box(args):
    """The same script in a container that has this machine's programs to read, no network and a small disk."""
    command = ["docker", "run", "--rm", "--name", f"rig-ends-{os.getpid()}", "--network", "none", "--memory", "3g", "--read-only"]
    command += ["--tmpfs", "/data:size=500m,mode=700", "--tmpfs", "/tmp:size=16m", "--workdir", "/tmp"]
    command += ["-v", "/usr/lib:/lib:ro", "-v", "/usr/lib64:/lib64:ro"]
    for path in ("/usr", "/etc/alternatives", "/etc/ld.so.cache", "/etc/ld.so.conf", "/etc/ld.so.conf.d", str(HERE), paths.__file__, str(pathlib.Path(args.binary).resolve().parent)):
        command += ["-v", f"{path}:{path}:ro"]
    command += ["-e", "PYTHONDONTWRITEBYTECODE=1", "-e", "HOME=/tmp", "alpine:latest"]
    # What starts us has no say in there, so the CPUs are named again.
    return command + ["/usr/bin/taskset", "-c", paths.processors(), "/usr/bin/nice", "-n", "19", "/usr/bin/python3", "-u", str(HERE / "ends.py"), "full", "--inside", "--binary", str(pathlib.Path(args.binary).resolve())]


async def size(args):
    """The limit for one file (`--ulimit fsize`), which confine has the server take as an error: it ignores the signal that comes with it."""
    for what, limit in (("a blob of 5 MB", 3 * MB), ("the log, in the middle of its file", 0), ("the log's next file", 63 * MB)):
        for ignored in (True, False):
            site = Site(f"size-{limit}-{ignored}", args.binary)

            def prepare(ignored=ignored):
                signal.signal(signal.SIGXFSZ, signal.SIG_IGN if ignored else signal.SIG_DFL)

            await site.begin(2)
            site.server.signal(signal.SIGTERM)
            await site.server.end()
            site.server.prepare = prepare
            await site.start()
            account, client = site.accounts[0], site.client()
            for _ in range(8):
                await site.create(account, client, "x" * 100_000)
            await site.upload(account, MB)
            await asyncio.sleep(1)  # the store has its next file
            at = limit or 2 * MB
            resource.prlimit(site.server.process.pid, resource.RLIMIT_FSIZE, (at, resource.RLIM_INFINITY))
            print(f"{what}, with a limit of {at // MB} MB, and the signal {'ignored' if ignored else 'as it is'}")
            if limit == 3 * MB:
                print(f"  an upload of 5 MB: {await site.upload(account, 5 * MB)}")
                print(f"  one of 1 MB: {await site.upload(account, MB)}, a record: {await site.create(account, client)}")
            else:
                answers = []
                for _ in range(400):
                    answers.append(await site.create(account, client, "x" * 900_000 if limit else "x" * 200_000))
                    if answers[-1] != 200:
                        break
                tell("records", answers)
                if answers[-1] == 200:
                    site.wrong("none was refused")
                await asyncio.sleep(0.5)
                print(f"  then a small record: {await site.create(account, client) if site.server.process.returncode is None else 'nobody is there'}")
            await asyncio.sleep(0.2)
            status = site.server.process.returncode
            print(f"  the process {'goes on' if status is None else f'has ended with {status}'}")
            if ignored and status not in (None, 1):
                site.wrong("the limit ended it")
            for line in site.server.said()[-4:]:
                print(f"  the server says: {line[:300]}")
            client.close()
            site.server.signal(signal.SIGKILL)
            await site.server.end()
            site.server.prepare = None
            await site.start()
            await site.look()
            await site.finish()
            if site.bad:
                return site
    return site


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("what", choices=["term", "sync", "full", "leave", "blind", "quota", "panic", "log", "size", "lives", "lost"])
    parser.add_argument("--binary")
    parser.add_argument("--inside", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    args.binary = args.binary or (RIG.parent / f"plants/{PLANTED[args.what]}" if args.what in PLANTED else RIG / "target/debug/diamondback")
    if args.what == "full" and not args.inside:
        sys.exit(subprocess.run(in_a_box(args)).returncode)
    site = asyncio.run({"term": term, "sync": sync, "full": full, "leave": leave, "blind": blind, "quota": quota, "panic": panic, "log": log, "size": size, "lives": lives, "lost": lost}[args.what](args))
    print(json.dumps({"wrong": site.bad}) if site.bad else "nothing was wrong")
    sys.exit(bool(site.bad))


if __name__ == "__main__":
    main()
