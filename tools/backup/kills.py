#!/usr/bin/env python3
"""Kills a server under load, again and again, makes a new one of its backup each time, and says whether anything is missing or wrong in it.

    tools/rig/build.py --real store build && tools/rig/crash/plants.py small
    tools/backup/kills.py --binary $RIG/../plants/small [--rounds N] [--seconds S] [--seed N] [--store URL]

Each round starts the server, lets clients write to their accounts, and ends the server at a random moment, mostly by a SIGKILL. Then `diamondback restore` makes a data folder of the backup, a server without
a backup starts on it, and each account's repository is read. The point that was restored has a time. For each account

- every write that was answered before that time, or before the time up to which the server itself said that all was safe, has to be there, and so has every blob. The restore may name blobs that it lacks: these mustn't be older than --blobs seconds, unless they went just after it;
- the repository has to be just what some number of that account's writes in their order make, with nothing half done and nothing that nobody asked for;
- the commit's signature has the key of the DID, and each block its digest.

A consumer follows the firehose all the while, as a relay does. The time since the first write that is lost is what a lost disk would have cost. After that the old server goes on in some rounds, and in others the
restored one takes its place, as after a real loss: then the old one must be refused, whatever it has. The consumer comes back to the restored one with a number of the old one. If the point is in front of that it
has to hear OutdatedCursor, and in the end it has to have the same repositories as somebody who reads them now. In some rounds an older copy of the old folder is put back too, and has to be refused as well, until `diamondback renumber` has given it other numbers.

With --import an account's whole repository comes again and again, with --records records (tools/import makes them). The store writes such a one straight into files, and the log only names these, so a point of the backup
is good only if both files are there.

That takes files that no batch has room for, so 100,000 records at least: `small` has no room in its log for what is one batch elsewhere.

With --binary of the usual limits the server hardly writes accounts' files or checkpoints within minutes, so take `small`. --store names a bucket, as http://HOST:PORT/BUCKET (bucket.py starts one), instead of a folder.
The exit status is 0 if nothing was wrong.
"""

import argparse
import asyncio
import collections
import datetime
import os
import pathlib
import random
import re
import secrets
import shutil
import signal
import subprocess
import sys
import time
import urllib.parse

HERE = pathlib.Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent / "rig/crash"), str(HERE.parent)]

import paths  # noqa: E402
import bucket  # noqa: E402
from data import CBOR, RAW, cid_of, cid_text, decode, decode_at, encode, read_car, walk  # noqa: E402
from server import Server, free_port  # noqa: E402
from wire import Client, Frame, NoAnswer, World, consume  # noqa: E402

RIG = pathlib.Path(os.environ.get("RIG", paths.WORK / "rig/build"))
SCRATCH = pathlib.Path(os.environ.get("TMPDIR", RIG.parent / "tmp")) / "backup-kills"
NOTE = "com.example.backup.note"
PNG = b"\x89PNG\r\n\x1a\n"


class Outside(World):
    """The proxy that the server sends everything to, with a bucket behind it. What goes there is passed on byte for byte, so whoever keeps the bucket checks the signatures."""

    store = egress = None

    async def serve(self, reader, writer):
        if self.store:
            start = await reader.read(1)
            if not start:
                return writer.close()
            line = start + await reader.readline()
            if line.split(b" ")[1].startswith(self.store.encode()):
                return await self.relay(line, reader, writer)
            # The other reads its own first line.
            reader._buffer[:0] = line
        await super().serve(reader, writer)

    async def relay(self, line, reader, writer):
        url = urllib.parse.urlsplit(self.store)
        try:
            there, back = await asyncio.open_connection(*(("127.0.0.1", self.egress) if self.egress else (url.hostname, url.port or 80)))
        except OSError:
            return writer.close()
        back.write(line)

        async def pass_on(source, sink):
            try:
                while piece := await source.read(1 << 16):
                    sink.write(piece)
                    await sink.drain()
            except OSError:
                pass
            finally:
                sink.close()

        await asyncio.gather(pass_on(reader, back), pass_on(there, writer))


class Write:
    """Something that one account asked for: some keys, and what they have afterwards. `None` is gone."""

    def __init__(self, sent, changes, blob=None):
        self.sent, self.answered, self.changes, self.blob = sent, None, changes, blob


class Account:
    def __init__(self, name, dice, pictures=0.12, longest=400):
        self.name, self.dice, self.pictures, self.longest = name, dice, pictures, longest
        self.did = self.token = None
        self.made = None
        self.writes = []
        self.blobs = {}
        # What it has had to the end of the last round: whatever the server knows of it now has these.
        self.keys = [f"key-{number}" for number in range(30)]

    async def join(self, client):
        sent = time.time()
        answer = await client.post("com.atproto.server.createAccount", {"handle": f"{self.name}.pds.test", "email": f"{self.name}@mail.test", "password": "a password"})
        if answer.status != 200:
            raise SystemExit(f"no account: {answer.status} {answer.error}")
        self.did, self.token = answer.json()["did"], answer.json()["accessJwt"]
        self.made = time.time()

    def now(self):
        """What each key has if all that was asked for has happened."""
        state = {}
        for write in self.writes:
            state |= write.changes
        return {key: cid for key, cid in state.items() if cid}

    async def write(self, client):
        dice, there = self.dice, self.now()
        kind = dice.random()
        blob = None
        if kind < self.pictures:
            blob = PNG + dice.randbytes(int(dice.choice([100, 5_000, 300_000]) * (0.5 + dice.random())))
            cid = cid_text(cid_of(RAW, blob))
            answer = await client.ask("POST", "/xrpc/com.atproto.repo.uploadBlob", blob, self.token, "image/png")
            if answer.status != 200:
                return answer.status
            self.blobs[cid] = (blob, time.time())
        key = dice.choice(self.keys)
        if kind > 0.8 and there:
            key = dice.choice(sorted(there)).split("/")[1]
            body, method, changes = {"repo": self.did, "collection": NOTE, "rkey": key}, "deleteRecord", {f"{NOTE}/{key}": None}
        elif kind > 0.7:
            writes, changes = [], {}
            for key in dice.sample([key for key in self.keys if f"{NOTE}/{key}" not in there], min(5, len(self.keys) - len(there))):
                record = {"$type": NOTE, "text": secrets.token_hex(dice.randrange(200)), "number": len(self.writes)}
                writes.append({"$type": "com.atproto.repo.applyWrites#create", "collection": NOTE, "rkey": key, "value": record})
                changes[f"{NOTE}/{key}"] = cid_text(cid_of(CBOR, encode(record)))
            if not writes:
                return 0
            body, method = {"repo": self.did, "writes": writes, "validate": False}, "applyWrites"
        else:
            record = {"$type": NOTE, "text": secrets.token_hex(dice.randrange(self.longest)), "number": len(self.writes)}
            if blob:
                record["picture"] = {"$type": "blob", "ref": {"$link": cid}, "mimeType": "image/png", "size": len(blob)}
            body, method = {"repo": self.did, "collection": NOTE, "rkey": key, "record": record, "validate": False}, "putRecord"
            changes = {f"{NOTE}/{key}": cid_text(cid_of(CBOR, encode(record)))}
        write = Write(time.time(), changes, blob and cid)
        self.writes.append(write)
        answer = await client.post(f"com.atproto.repo.{method}", body, self.token)
        if answer.status == 200:
            write.answered = time.time()
        else:
            # A 503 is sure to have done nothing.
            self.writes.remove(write)
        return answer.status

    def allowed(self, moment):
        """The states that it may have at a point of this time, each with how many of its writes made it."""
        least = max((number + 1 for number, write in enumerate(self.writes) if write.answered and write.answered < moment), default=0)
        state, states = {}, []
        for number in range(len(self.writes) + 1):
            if number:
                state = state | self.writes[number - 1].changes
            if number >= least:
                states.append((number, {key: cid for key, cid in state.items() if cid}))
        return states


class Mover(Account):
    """An account whose repository comes as a whole, one after another. What it has is known by the sum of its blocks."""

    def __init__(self, run):
        super().__init__("mover", run.dice)
        self.run = run
        self.states, self.files = [], []

    async def tool(self, *words):
        process = await asyncio.create_subprocess_exec(self.run.args.tool, *map(str, words), stdout=subprocess.PIPE)
        said = (await process.communicate())[0].decode()
        if process.returncode:
            raise SystemExit(f"tools/import {words} doesn't work")
        return said

    async def sum_of(self, path):
        said = await self.tool("sum", "-file", path)
        return re.search(r": (\d+) blocks", said)[1], said.split()[-1]

    async def has(self, client):
        """The sum of what the server has, or None if there is no such account."""
        path = self.run.folder / "export.car"
        status = await self.curl(client, "-o", path, f"http://127.0.0.1:{client.port}/xrpc/com.atproto.sync.getRepo?did={self.did}")
        return await self.sum_of(path) if status == 200 else None

    async def curl(self, client, *words):
        """The status. The file may have several GB, so it isn't for this program's memory."""
        command = ["curl", "-s", "-S", "-w", "%{http_code}", "-H", f"X-Forwarded-For: {client.address}", *map(str, words)]
        process = await asyncio.create_subprocess_exec(*command, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        said = (await process.communicate())[0].decode()
        if process.returncode:
            raise NoAnswer("curl had no answer")
        return int(said[-3:])

    async def write(self, client):
        if not self.did:
            await self.join(client)
            self.states.append(Write(self.made, await self.has(client)))
            self.states[0].answered = self.made
        if not self.files:
            for number in (1, 2):
                path = self.run.folder / f"import-{number}.car"
                await self.tool("make", "-did", self.did, "-records", self.run.args.records, "-seed", number, "-file", path)
                self.files.append((path, await self.sum_of(path)))
        path, its = next(one for one in self.files if one[1] != self.states[-1].changes)
        state = Write(time.time(), its)
        self.states.append(state)
        began, said = time.time(), self.run.folder / "import.said"
        status = await self.curl(client, "-o", said, "-T", path, "-X", "POST", "-H", f"Authorization: Bearer {self.token}", "-H", "Content-Type: application/vnd.ipld.car", "-H", "Expect:", f"http://127.0.0.1:{client.port}/xrpc/com.atproto.repo.importRepo")
        if status == 200:
            state.answered = time.time()
            self.run.slowest = max(self.run.slowest, state.answered - began)
        else:
            self.states.remove(state)
            print(f"  an import ends with {status} {said.read_text()[:200]}", flush=True)
        self.run.counts[f"imports {status}"] += 1

    async def which(self, client, moment, after="the restored server"):
        """How many of its states have happened, after all that was answered before `moment`."""
        found = await self.has(client)
        least = max((number for number, state in enumerate(self.states) if state.answered and state.answered < moment), default=-1)
        if found is None:
            if least >= 0:
                self.run.bad(f"{after} doesn't have the account of the imports")
            return 0
        for number in range(len(self.states) - 1, max(least, 0) - 1, -1):
            if self.states[number].changes == found:
                return number + 1
        self.run.bad(f"{after} has {found[0]} blocks of the account of the imports, and that is none of the states from {least} on: {[state.changes[0] for state in self.states]}")
        return least + 1


class Relay:
    """A consumer of the firehose that keeps every account's records by what it hears, as a relay or an AppView does: a commit that doesn't fit on what it has, or a #sync with another root, makes it fetch the
    whole repository, and whatever isn't newer than what it has is passed over."""

    def __init__(self, run):
        self.run, self.last, self.seen, self.said = run, None, [], []
        self.repositories, self.unsure = {}, set()

    def saw(self, payload):
        frame = Frame(payload)
        if frame.error is not None:
            self.said.append(frame.error.get("name") or frame.error.get("error"))
            return False
        if self.last is not None and frame.seq <= self.last:
            self.run.bad(f"the event {frame.seq} came after {self.last}")
        self.last = frame.seq
        # Its own time, by which it is forgotten. A consumer that was away hears it later.
        self.seen.append((frame.seq, min(frame.time or time.time(), time.time())))
        rev, data, records = self.repositories.get(frame.did, ("", None, {}))
        if frame.kind == "#commit" and frame.rev > rev:
            if frame.before != data or frame.did in self.unsure:
                self.unsure.add(frame.did)
            else:
                records = {key: cid for key, cid in (records | {key: op[1] for key, op in frame.ops.items()}).items() if cid}
                self.repositories[frame.did] = (frame.rev, frame.data, records)
        elif frame.kind == "#sync":
            body = decode_at(payload, decode_at(payload, 0)[1])[0]
            roots, blocks = read_car(body["blocks"])
            root = cid_text(decode(blocks[roots[0]])["data"])
            if body["rev"] > rev:
                if root != data:
                    self.unsure.add(frame.did)
                else:
                    self.repositories[frame.did] = (body["rev"], data, records)
        return False

    async def settle(self, client):
        """Fetches the repositories that it isn't sure of."""
        while self.unsure:
            did = self.unsure.pop()
            if self.run.mover and did == self.run.mover.did:
                continue
            answer = await client.get("com.atproto.sync.getRepo", did=did)
            if answer.status == 200:
                roots, blocks = read_car(answer.body)
                commit = decode(blocks[roots[0]])
                self.repositories[did] = (commit["rev"], cid_text(commit["data"]), walk(blocks, bytes(commit["data"])))


class Run:
    def __init__(self, args):
        self.args, self.dice = args, random.Random(args.seed)
        self.wrong = []
        self.accounts, self.names = [], 0
        self.risks, self.took, self.counts = [], [], collections.Counter()
        self.folder = SCRATCH / str(args.seed)
        # A bucket may have something of a run before.
        self.prefix = f"seed-{args.seed}-{secrets.token_hex(3)}"
        # Whether the next restore is from the bucket, if it mustn't be by chance.
        self.is_bucket, self.takes = False, None
        # Blobs that a server which goes on has lacked from its first moment, and has said so.
        self.gone = set()
        # From when until when servers ran, and since when the last one has.
        self.ups, self.taken_over = [], 0
        self.relay = Relay(self)
        # The copy that goes on has written things of its own, and from when to when each old server went on beside such a copy.
        self.is_apart, self.parted = False, []
        self.settled = []
        # Of the folder and of the bucket, what `watch` has heard.
        self.safe = [0, 0]
        self.mover, self.slowest = Mover(self) if args.tool else None, 0

    def bad(self, what):
        self.wrong.append(what)
        print(f"WRONG: {what}", flush=True)

    def settings(self, restores=False):
        target = {}
        # With both, a restore takes one or the other. Neither knows how far the other one is.
        if restores or not self.args.both:
            self.is_bucket = bool(self.args.store) and (not self.args.both or (self.dice.random() < 0.5 if self.takes is None else self.takes))
        if not self.args.store or self.args.both and not (restores and self.is_bucket):
            target = {"FOLDER": self.folder / "target"}
        if self.args.store and not (restores and not self.is_bucket):
            access, secret, region = self.args.keys.split(":")
            target |= {"BUCKET": self.args.store, "ACCESS_KEY": access, "SECRET_KEY": secret, "REGION": region, "PREFIX": self.prefix}
        # Without the right to remove anything all small pieces of the log stay beside the larger ones.
        target |= {"DELETES": "false", "EVERY": 1} if self.args.keeps else {}
        return {f"DIAMONDBACK_BACKUP_{name}": str(value) for name, value in (target | {"KEY": self.key}).items()}

    def server(self, data, with_backup=True):
        """A server on this folder. All have one name, and the same secrets."""
        folder = self.folder / data
        folder.mkdir(parents=True, exist_ok=True)
        server = Server(self.args.binary, folder, self.port, self.egress, more=self.settings() if with_backup else {})
        # A copy has the log of the other one too.
        server.read = server.log.stat().st_size if server.log.exists() else 0
        server.environment |= {name: value for name, value in self.first.environment.items() if "BACKUP" not in name and not name.endswith("_DATA")} if self.first else {}
        self.first = self.first or server
        return server

    def restore(self, to, *more):
        environment = self.settings(restores=True) | {"DIAMONDBACK_EGRESS": f"127.0.0.1:{self.egress}"} | {name: value for name, value in self.first.environment.items() if name.endswith(("ROTATION_KEY", "SESSION_SECRET"))}
        shutil.rmtree(self.folder / to, ignore_errors=True)
        (self.folder / to).mkdir(parents=True)
        return asyncio.create_subprocess_exec(self.args.binary, "restore", "--no-wait", *more, str(self.folder / to / "data"), env=environment, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)

    def objects(self, kind, in_bucket):
        """The names of what there is of this kind, each as its life and its numbers, without the tag."""
        if in_bucket:
            names = bucket.names(self.args.store, self.args.keys, f"{self.prefix}/{kind}/")
        else:
            names = [str(path) for path in (self.folder / "target" / kind).glob("*/*")]
        found = [re.search(rf"/{kind}/([0-9a-f]{{8}})/([0-9a-f-]+)-[0-9a-f]{{16}}$", name) for name in names]
        return [(int(one[1], 16), [int(number, 16) for number in one[2].split("-")]) for one in found if one]

    def reach(self, in_bucket):
        """How far a restore can come with what is there, as (life, position), and in how many places no piece begins where the one before ends, but one goes on that begins in front of that. Reckoned from the names alone,
        and in another way than the program does it: as a walk over the bytes that some piece has. None if there is no checkpoint and no beginning whose log is there."""
        pieces, parts = collections.defaultdict(list), collections.Counter()
        for life, (start, end, *_) in self.objects("log", in_bucket):
            pieces[life].append((start, end))
        for life, (from_, end, oldest, _, count) in self.objects("index", in_bucket):
            parts[life, end, oldest, from_, count] += 1
        for life, its in pieces.items():
            its.sort(key=lambda piece: (piece[0], -piece[1]))
            # Those that a larger one has as a whole are of no use.
            far, pieces[life] = 0, []
            for start, end in its:
                if end > far:
                    far = end
                    pieces[life].append((start, end))
        first = {life: its[0][0] for life, its in pieces.items()}
        went_on, jumps = dict((to, from_) for from_, to in self.ranges), dict(self.ranges)

        def line(life):
            """This life and those before it, each with the position up to which it counts."""
            all_, until = [], float("inf")
            while life:
                all_.append((life, until))
                until = went_on.get(first[life])
                life = until and max((other for other in first if other < life and first[other] <= until), default=None)
            return all_[::-1]

        def walk(life, at):
            inside, began = 0, False
            for number, until in line(life):
                if at >= until:
                    continue
                if began:
                    at = first[number]
                elif at < first[number]:
                    return None
                began, best, since = True, 0, at
                for start, end in [*pieces[number], (float("inf"), 0)]:
                    while start > at and best > at and at < until:
                        at = min(best, until)
                    # A life that goes on from none before it has its server's whole log, and that jumps where the others end.
                    if start == jumps.get(at):
                        at = start
                    if start > at or at >= until:
                        break
                    best = max(best, end)
                begins = {start for start, _ in pieces[number]}
                inside += sum(1 for one, next_ in zip(pieces[number], pieces[number][1:]) if next_[0] < one[1] and since < one[1] <= at and one[1] not in begins)
                if at < until:
                    return (number, at, inside) if number == life else None
            return None

        for life in sorted(pieces, reverse=True):
            begins = [(oldest, end) for (its, end, oldest, _, count), there in parts.items() if its == life and there == count]
            has_checkpoint = bool(begins)
            # Another one than the first needs a checkpoint, as no replay goes over a jump.
            if life == 1:
                begins.append((first[life], first[life]))
            ends = [found for oldest, least in begins if (found := walk(life, oldest)) and found[1] >= least and found[1] > oldest]
            if ends:
                number, at, inside = max(ends)
                # What a server had written behind the point that another one went on from was given up then.
                return number, min([at, *(from_ for from_, to in self.ranges if from_ < at < to)]), inside, has_checkpoint
        return None

    async def restored(self, to, *more):
        """Makes a folder of the backup. Gives the time of its point and the blobs that it lacks, or what it said if there is none."""
        reaches = {} if more else {in_bucket: self.reach(in_bucket) for in_bucket in ([False, True] if self.args.both else [bool(self.args.store)])}
        process = await self.restore(to, *more)
        said = (await process.communicate())[0].decode()
        (self.folder / f"{to}.said").write_text(said)
        points = re.findall(r"it has all that was done before (\S+?)Z,", said)
        if not more and (reach := reaches[self.is_bucket]):
            # What comes back has to be the last that can. That it says so itself isn't enough.
            ends = re.findall(r"IS THERE, as", said) and re.findall(r"the state at (\d+) of life (\d+)", said)
            if not ends and not reach[3]:
                # Whether the first piece begins where the server did stands in the claim, which nobody can read here. If the backup began later it is of no use without a checkpoint.
                self.counts["logs that may not begin at the beginning"] += 1
            elif not ends or (int(ends[-1][1]), int(ends[-1][0])) < reach[:2]:
                self.bad(f"what is there goes on to {reach[1]} in life {reach[0]}, and the restore ended at {ends[-1:]}: {said[-300:]}")
            self.counts["restores of all that the names say"] += 1
            self.counts["restores whose log goes on inside of a piece only"] += reach[2] > 0
        # 4: it is there, and the last line says that something isn't as the old server had it.
        if process.returncode not in (0, 4) or not points:
            return None, said
        # Nobody may read that all is there while something isn't, nor the other way round.
        last = said.strip().splitlines()[-1]
        is_short = [words in said for words in ("LACKS THE BLOB", "ISN'T WHOLE", "BUT NOT THE NEWEST", "DAMAGED ALREADY")]
        if (process.returncode == 4) != any(is_short) or any(is_short) and not any(words in last for words in ("BUT FOR", "ARE NOT.", "IS NOT.", "BUT NOT THE NEWEST", "NOT ALL IS AS")):
            self.bad(f"a restore ended with {process.returncode}, and what it lacks is {is_short}: {last}")
        self.counts["restores that said that something is missing"] += any(is_short)
        # An account whose new files were still on their way is off, and nobody else waits for that. What the server said to be safe has to be in front of it.
        self.off = {did: datetime.datetime.fromisoformat(time_ + "+00:00").timestamp() for did, time_ in re.findall(r"ACCOUNT \d+ \((\S+)\) ISN'T WHOLE: .* isn't in the backup.*--before (\S+?)Z ANOTHER", said)}
        for did in re.findall(r"ACCOUNT \d+ \((\S+)\) ISN'T WHOLE", said):
            if did not in self.off or not more and self.off[did] < self.safe[self.is_bucket] - 1:
                self.bad(f"{did} isn't whole, and it was at {self.off.get(did)}. Up to {self.safe[self.is_bucket]} all was said to be safe")
        self.counts["accounts that were off"] += len(self.off)
        # One that is killed before its first checkpoint is there leaves a log that nobody can begin. Until then it doesn't say that anything is safe.
        self.counts["servers that ended before their first checkpoint was there"] += (is_early := "Either it ended within seconds" in said or "began the backup anew" in said)
        lived = sum(max(0, end - max(begin, self.taken_over)) for begin, end in self.ups)
        # With a slow bucket the log isn't there yet up to where the checkpoint counts.
        if is_early and lived > max(20, self.args.lost):
            self.bad(f"a server that took over ran for {lived:.0f} s, and no checkpoint of it is there")
        # And one that couldn't send its log in time has said so. Behind that the next point comes with the next list.
        has_gap = any("THE LOG HAS LOST" in path.read_text(errors="replace") for path in self.folder.glob("*/server.log"))
        self.counts["restores to a point in front of what the bucket never got"] += has_gap and "BUT NOT THE NEWEST" in said
        # In the first seconds of a life there is no checkpoint yet, and a moment from there comes back as the one before. How near a restore can come to a moment is for the tests of crates/backup/src/history.rt.
        is_between = bool(more) and "was wanted, and that can't be made" in said
        self.counts["moments that came back as an earlier one"] += is_between
        for what in re.findall(r"CAN'T BE USED.*|HAS LOST SOMETHING.*" if is_early or has_gap or is_between else r"BUT NOT THE NEWEST.*|CAN'T BE USED.*|HAS LOST SOMETHING.*", said):
            self.bad(what)
        moment = datetime.datetime.fromisoformat(points[-1] + "+00:00").timestamp()
        # With a slow bucket an account may have newer files before the older ones were sent. Then points from in between can't be restored, and `safeAt` doesn't say that they could.
        self.counts["points without all files"] += len(re.findall(r"THIS POINT CAN'T BE RESTORED: \d+ files", said))
        for what in re.findall(r"DAMAGED.*|THIS POINT CAN'T BE RESTORED: (?!\d+ files).*|this doesn't open.*|ISN'T THE ONE.*", said):
            if self.args.rounds:
                self.bad(what)
        return (moment, set(re.findall(r"LACKS THE BLOB (\w+)", said))), said

    def is_lost(self, said):
        """Whether what a restore made is from the end of a server that another one has taken the place of, without that end."""
        # The positions of a server that has parted from the one before it say nothing of that one's. What that one wrote behind the copy is known by its time.
        times = [datetime.datetime.fromisoformat(time_ + "+00:00").timestamp() for time_ in re.findall(r"it has all that was done before (\S+?)Z,", said)]
        if any(begin < time_ < end for time_ in times for begin, end in self.parted):
            return True
        return "WHAT COMES BACK IS FROM THE SERVER BEFORE" in said or any(lost_from < int(at) < lost_to for at, _ in re.findall(r"the state at (\d+) of life (\d+)", said)[-1:] for lost_from, lost_to in self.ranges)

    async def go_back(self, data, newest):
        """Asks for some earlier moment, as after a mistake that somebody has made."""
        times = [write.answered for account in self.accounts for write in account.writes if write.answered and write.answered < newest - 1]
        if not times or self.dice.random() < 0.5:
            return
        # It has whole seconds.
        wanted = int(self.dice.choice(times[-3000:])) + 1
        point, said = await self.restored(data, "--before", datetime.datetime.fromtimestamp(wanted, datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"))
        if point is None:
            # Its first pieces of the log don't say up to when they have all.
            if "nobody knows up to when it has all" not in said and "has nothing from before" not in said and "nothing can be restored" not in said and "the log up to" not in said:
                self.bad(f"nothing comes back of {wanted}: {said[-400:]}")
            self.counts["earlier moments that aren't there"] += 1
            return
        # If nobody has written since, it is the newest one.
        if "ALL SESSIONS" not in said and point[0] < newest and not self.args.both:
            self.bad("an older point keeps its sessions")
        if point[0] > wanted:
            self.bad(f"asked for {wanted}, and got {point[0]}")
        if self.is_lost(said):
            # As it was then: a server that was killed had written this, and the one that went on had it not. The accounts here have forgotten it too.
            self.counts["earlier moments of a server whose end is lost"] += 1
            return
        await self.check(data, *point, wanted)
        self.counts["earlier moments"] += 1

    async def check(self, data, moment, lacking, wanted=None):
        """Reads all that a restored server has, and compares it with what was asked for. `wanted`: nothing from long after that may be there. Without it this is the newest point, and has to have all that the
        server said to be safe."""
        safe = self.safe[self.is_bucket] if wanted is None else 0
        moment = max(moment, safe)
        server = await self.drill(data)
        if await server.start() is None:
            return self.bad(f"the restored server ends: {server.said()[-3:]}")
        client = Client(self.port, "10.4.0.9")
        behind = 0
        self.lost = None
        for account in self.accounts:
            answer = await client.get("com.atproto.sync.getRepo", did=account.did)
            if account.did in self.off:
                if answer.status == 200:
                    self.bad(f"{account.name} isn't whole, and is given out")
                continue
            if answer.status != 200:
                if account.made < moment:
                    self.bad(f"{account.name} was made {moment - account.made:.2f} s before the point, and isn't there: {answer.status} {answer.error}")
                continue
            roots, blocks = read_car(answer.body)
            commit = decode(blocks[roots[0]])
            found = walk(blocks, bytes(commit["data"]))
            states = account.allowed(moment)
            its = [number for number, state in states if state == found]
            if not its:
                earlier = [number for number, state in account.allowed(0) if state == found]
                late = f". The first {earlier[-1]} do, and the next was answered {moment - account.writes[earlier[-1]].answered:.3f} s before the point" if earlier else ""
                near, state = min(account.allowed(0), key=lambda one: len(found.items() ^ one[1].items()))
                late = late or f". {near} of them come nearest: it has {dict(found.items() - state.items())}, and should have {dict(state.items() - found.items())}"
                self.bad(f"{account.name} has {len(found)} records, and no number of its writes from {states[0][0]} to {len(account.writes)} makes these{late}")
                continue
            if wanted and (late := [write for write in account.writes[: its[0]] if write.sent > wanted + 1.5]):
                self.bad(f"{account.name} has {len(late)} writes of {late[-1].sent - wanted:.2f} s after the time that was asked for")
            if wanted and its[-1] < len(account.writes):
                self.counts["repositories that went back"] += 1
            behind += len(account.writes) - its[-1]
            lost = [write.answered for write in account.writes[its[-1] :] if write.answered]
            self.lost = min([*lost[:1], *([self.lost] if self.lost else [])], default=None)
            self.counts["records"] += len(found)
            for number, write in enumerate(account.writes[: its[-1]]):
                if write.blob and found.get(next(iter(write.changes))) == next(iter(write.changes.values())):
                    bytes_, since = account.blobs[write.blob]
                    answer = await client.get("com.atproto.sync.getBlob", did=account.did, cid=write.blob)
                    self.counts["blobs"] += 1
                    if answer.status == 200 and answer.body == bytes_:
                        continue
                    # As long as no server runs nothing gets there. The next one looks what the one before hadn't sent yet, and that takes a moment too.
                    age = sum(max(0, min(end, moment) - max(begin, since)) for begin, end in self.ups)
                    if write.blob in self.gone:
                        continue
                    if write.blob not in lacking:
                        self.bad(f"the blob {write.blob} of {account.name} is {answer.status} {answer.error}, and the restore didn't say so. It came {age:.2f} s before the point")
                    elif since < safe and self.unnamed(account, number) > safe:
                        self.bad(f"the blob {write.blob} of {account.name} is missing, and the server said {safe - since:.2f} s after it came that all was safe")
                    # What came to a copy without a backup all has to be sent at once when it has one again.
                    elif age > self.args.blobs + 5 * bool(self.parted) and not (after := self.unnamed(account, number)) < moment + self.args.blobs:
                        self.bad(f"the blob {write.blob} of {account.name} is missing, and it was there {age:.2f} s before the point, and for {after - moment:.2f} s after it")
                    else:
                        self.counts["blobs of the last moment that are missing"] += 1
            self.counts["repositories"] += 1
        if self.mover and self.mover.states:
            count = await self.mover.which(client, moment)
            lost = [state.answered for state in self.mover.states[count:] if state.answered]
            self.lost = min([*lost[:1], *([self.lost] if self.lost else [])], default=None)
            self.counts["whole repositories that came back"] += count > 1
        await self.listen(server)
        client.close()
        for line in server.said():
            if "wrong" in line or "damaged" in line or "can't be read" in line:
                self.bad(f"the restored server says: {line}")
        server.signal(signal.SIGKILL)
        await server.end()
        return behind

    @staticmethod
    def unnamed(account, number):
        """When somebody asked for the record that names this write's blob to go. A blob that goes a moment after a restart may never have been sent, and points from in between lack it."""
        key = next(iter(account.writes[number].changes))
        return next((write.sent for write in account.writes[number + 1 :] if key in write.changes), float("inf"))

    async def listen(self, server):
        """Reads all events that the restored server still has. None may be from behind the point, and each has to be whole."""
        client = Client(self.port, "10.4.0.9")
        restored = (await client.ask("GET", "/operator/backup", token=self.first.admin)).json()["restored"]
        client.close()
        frames = []
        reading = asyncio.create_task(consume(self.port, 0, lambda payload: frames.append(Frame(payload)) and False))
        count = -1
        while len(frames) > count:
            count = len(frames)
            await asyncio.sleep(0.3)
        reading.cancel()
        await asyncio.gather(reading, return_exceptions=True)
        for frame in frames:
            if frame.error is None and restored["lostFrom"] < frame.seq < restored["lostTo"]:
                self.bad(f"the restored server gives out the event {frame.seq} from behind the point at {restored['lostFrom']}")
        self.counts["events of restored servers"] += len(frames)

    async def every(self):
        """Goes back to moments that have a piece of the log of their own, one after the other. Those just behind a checkpoint come first: it may have something that the log had only a moment later."""
        life = sorted((self.folder / "target/log").iterdir())[-1]
        names = [path.name.split("-") for path in life.iterdir()]
        pieces = sorted((int(name[1], 16), int(name[2], 16)) for name in names if len(name) == 4 and "." not in name[3])
        begins = [int(path.name.split("-")[0], 16) for path in (self.folder / "target/index" / life.name).glob("*-*-*-*-*")]
        near = {time_ms for begin in begins for _, time_ms in [piece for piece in pieces if piece[0] >= begin][:3]}
        times = [time_ms for _, time_ms in pieces]
        for time_ms in sorted(near | set(times[:: max(1, len(times) // self.args.every)])):
            moment = datetime.datetime.fromtimestamp(time_ms / 1000, datetime.timezone.utc)
            point, said = await self.restored("every", "--before", moment.strftime("%Y-%m-%dT%H:%M:%S.") + f"{time_ms % 1000:03}Z")
            if point is None:
                self.counts["pieces from before the first backup"] += 1
                continue
            await self.check("every", *point, time_ms / 1000)
            self.counts["points one after the other"] += 1

    async def load(self, server, seconds):
        """Has all accounts write until the server is ended. Gives when that was."""
        is_over, began = False, time.time()

        async def one(account):
            client = Client(self.port, "10.4.0.1")
            while not is_over:
                try:
                    status = await account.write(client)
                    self.counts[f"answers {status}"] += 1
                    if status in (400, 401):
                        # A restore to another point than the newest one has ended all sessions.
                        answer = await client.post("com.atproto.server.createSession", {"identifier": account.did, "password": "a password"})
                        account.token = answer.json().get("accessJwt", account.token)
                        self.counts["sign-ins"] += 1
                except (NoAnswer, OSError):
                    return
                if self.args.pause:
                    await asyncio.sleep(self.args.pause * account.dice.random())

        async def more():
            """Accounts that come while others write."""
            client = Client(self.port, "10.4.0.2")
            while not is_over and len(self.accounts) < self.args.accounts:
                # A name is used once, as the server may have made the account and not said so.
                account = Account(f"user{self.names}", random.Random(f"{self.args.seed}/{self.names}"), self.args.pictures, self.args.longest)
                self.names += 1
                try:
                    await account.join(client)
                except (NoAnswer, OSError):
                    return
                self.accounts.append(account)
                tasks.append(asyncio.create_task(one(account)))
                await asyncio.sleep(0.05)

        async def watch():
            """Remembers up to when the server said that all was safe, for each of its backups."""
            client = Client(self.port, "10.4.0.5")
            while not is_over:
                try:
                    answer = await client.ask("GET", "/operator/backup", token=self.first.admin)
                except (NoAnswer, OSError):
                    return
                for one in answer.json()["backups"]:
                    if "safeAt" in one:
                        which = one["to"].startswith("http")
                        self.safe[which] = max(self.safe[which], datetime.datetime.fromisoformat(one["safeAt"]).timestamp())
                await asyncio.sleep(0.05)

        async def whole():
            client = Client(self.port, "10.4.0.3")
            try:
                while not is_over:
                    await self.mover.write(client)
                    await asyncio.sleep(self.dice.random() * 3)
            except (NoAnswer, OSError):
                return

        # `small` forgets events after a minute, and a restore may have taken longer.
        is_late = self.relay.seen and time.time() - self.relay.seen[-1][1] > 50
        said = len(self.relay.said)
        missed = [account.name for account in self.accounts if self.relay.repositories.get(account.did, (None, None, None))[2] != account.now()]
        came = self.relay.last, time.time() - self.relay.seen[-1][1] if self.relay.seen else 0, missed
        reading = asyncio.create_task(consume(self.port, self.relay.last, self.relay.saw))
        tasks = [asyncio.create_task(one(account)) for account in self.accounts]
        tasks += [asyncio.create_task(more()), asyncio.create_task(watch())]
        if self.mover:
            tasks.append(asyncio.create_task(whole()))
        try:
            await asyncio.wait_for(asyncio.shield(server.process.wait()), seconds)
            self.bad(f"the server ended by itself with {server.process.returncode}: {server.said()[-3:]}")
        except TimeoutError:
            pass
        self.ups.append((began, time.time()))
        how = self.dice.choices(["kill", "term", "term and kill"], [6, 1, 1])[0]
        server.signal(signal.SIGKILL if how == "kill" else signal.SIGTERM)
        if how == "term and kill":
            await asyncio.sleep(self.dice.random() * 0.5)
            server.signal(signal.SIGKILL)
        ended = time.time()
        await server.end()
        is_over = True
        await asyncio.gather(*tasks)
        await reading
        if is_late and missed and self.relay.said[said:] == ["OutdatedCursor"]:
            # What it has missed it finds out by looking.
            self.relay.unsure |= {account.did for account in self.accounts}
        elif self.relay.said[said:] == ["OutdatedCursor"] and any(begin < came[0] < end for begin, end in self.ranges):
            # The restored server had no account yet and so nothing to tell. So this consumer still has a number of the old one, and hears once more that it knows things that aren't here.
            self.counts["consumers that heard it twice, as there was no event yet"] += 1
        elif self.relay.said[said:]:
            self.bad(f"a consumer that comes back with {came[0]} to a server which has lost nothing hears {self.relay.said[said:]}. Its last event was {came[1]:.0f} s old, and it lacked something of {came[2]}")
        self.counts[how] += 1
        return how, ended

    def quiet(self):
        """Lets the old server's last sign be from long ago, or takes it away, as if somebody had waited."""
        if self.args.store:
            bucket.empty(self.args.store, self.args.keys, f"{self.prefix}/alive/")
        if self.args.store and not self.args.both:
            return
        for path in (self.folder / "target/alive").iterdir():
            os.utime(path, (time.time() - 1000, time.time() - 1000))

    def newest_piece(self):
        """Where the last piece of the log ends that the backup has."""
        if self.args.store and not self.args.both:
            names = bucket.names(self.args.store, self.args.keys, f"{self.prefix}/log/")
        else:
            names = [str(path) for path in (self.folder / "target/log").glob("*/*")]
        # What a kill has left half written has another name.
        found = [re.search(r"/[0-9a-f]{16}-([0-9a-f]{16})-[0-9a-f]{12}-[0-9a-f]{12}-[0-9a-f]{16}$", name) for name in names]
        return max((int(one[1], 16) for one in found if one), default=0)

    async def drill(self, data):
        """A server without a backup, to look at what a restore has made. Whoever wants one has to say so."""
        if (self.folder / data / "data/store/RESTORED").exists():
            process = await asyncio.create_subprocess_exec(self.args.binary, "renumber", str(self.folder / data / "data"), env={}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            said = (await process.communicate())[0].decode()
            if process.returncode:
                self.bad(f"what was restored can't be looked at: {said[-300:]}")
        return self.server(data, with_backup=False)

    def files_of(self, data):
        """The names of the store's files, but for those that a start only gets ready, or removes: they are empty, or nothing needs them."""
        store = self.folder / data / "data/store"
        return {str(path.relative_to(store)) for path in store.rglob("*") if path.is_file() and path.name not in ("next", "spare", "again") and path.suffix != ".new"}

    async def refuses(self, data, why, word="NOTHING IS BACKED UP"):
        before = self.files_of(data)
        server = self.server(data)
        has_started = await server.start() is not None
        said = server.said()
        if has_started and any("nobody knows yet" in line for line in said):
            # The bucket hasn't answered in time, so the server is on. It has to find out later.
            client, end = Client(self.port, "10.4.0.9"), time.monotonic() + 120
            while (state := (await client.ask("GET", "/operator/backup", token=self.first.admin)).json()["backups"][0]["state"]) != "refused" and time.monotonic() < end:
                await asyncio.sleep(0.2)
            if state != "refused":
                self.bad(f"{why} is taken, after the bucket has answered")
            server.signal(signal.SIGKILL)
            client.close()
            self.counts["refused only after the start"] += 1
        elif has_started:
            self.bad(f"{why} is taken")
            server.signal(signal.SIGKILL)
        elif not any(re.search(word, line) for line in said):
            self.bad(f"{why} ends, but not for that: {said[-3:]}")
        await server.end()
        # Whoever means these data says `renumber`, and that begins where they end.
        if not has_started and (changed := before ^ self.files_of(data)):
            self.bad(f"{why} was refused, and isn't as it was: {sorted(changed)[:3]}")
        self.counts[f"{why} was refused"] += 1

    async def waits(self, data):
        """The old server was there a moment ago, and nobody can know yet that it has ended."""
        server = self.server(data)
        await server.begin()
        end, said, word = time.monotonic() + 30, [], "so this waits until then|THE BACKUP HAS MORE"
        while time.monotonic() < end and not any(re.search(word, line, re.IGNORECASE) for line in said) and server.process.returncode is None:
            await asyncio.sleep(0.1)
            said += server.said()
        if not any(re.search(word, line, re.IGNORECASE) for line in said):
            self.bad(f"a restored server doesn't wait for the old one: {said[-3:]}")
        server.signal(signal.SIGKILL)
        await server.end()
        self.counts["a restored server waited for the old one"] += 1

    async def renumber(self, data):
        environment = self.settings() | {"DIAMONDBACK_EGRESS": f"127.0.0.1:{self.egress}"}
        process = await asyncio.create_subprocess_exec(self.args.binary, "renumber", str(self.folder / data / "data"), env=environment, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        said = (await process.communicate())[0].decode()
        if process.returncode:
            self.bad(f"{data} can't be renumbered: {said[-300:]}")

    async def is_as_in_the_copy(self):
        """The accounts forget what it doesn't have. A copy of it says that, as a server that looks changes it."""
        shutil.rmtree(self.folder / "look", ignore_errors=True)
        shutil.copytree(self.folder / "copy", self.folder / "look")
        await self.forget("look", 0)

    async def goes_on_alone(self):
        """The copy is served without its backup for a while, as when the bucket is away, and people write to it. So its log has something else than the old server's at the same positions."""
        await self.is_as_in_the_copy()
        server, client = self.server("copy", with_backup=False), Client(self.port, "10.4.0.1")
        await server.start()
        for _ in range(self.dice.randrange(1, 80)):
            account = self.dice.choice(self.accounts)
            if await account.write(client) in (400, 401):
                answer = await client.post("com.atproto.server.createSession", {"identifier": account.did, "password": "a password"})
                account.token = answer.json().get("accessJwt", account.token)
        client.close()
        server.signal(self.dice.choice([signal.SIGTERM, signal.SIGKILL]))
        await server.end()
        self.counts["copies that went on alone"] += 1

    async def go_on_with_the_copy(self, old, data):
        """Whoever means it says `renumber`. Then it is as after a restore to the moment of the copy."""
        await self.is_as_in_the_copy()
        await self.renumber("copy")
        shutil.move(self.folder / "copy", self.folder / data)
        server = self.server(data)
        if await server.start() is None:
            return self.bad(f"the copy with other numbers doesn't take over: {server.said()[-3:]}")
        await self.follow(server)
        server.signal(signal.SIGKILL)
        await server.end()
        await self.refuses(old, "the old server")
        shutil.rmtree(self.folder / old)
        self.counts["copies that went on with other numbers"] += 1
        return data

    async def run(self):
        args = self.args
        shutil.rmtree(self.folder, ignore_errors=True)
        (self.folder / "target").mkdir(parents=True)
        world = Outside(random.Random(f"{args.seed}/world"))
        world.store = args.store
        if args.egress:
            # Our own proxy, which is told that this is where backups go. It has no other way out.
            world.egress = free_port()
            proxy = await asyncio.create_subprocess_exec(args.egress, "-listen", f"127.0.0.1:{world.egress}", env={"EGRESS_STORAGE_URL": args.store}, stderr=open(self.folder / "egress.log", "w"))
        self.key, self.first, self.off = secrets.token_hex(32), None, {}
        # The numbers that restores have passed over.
        self.ranges = []
        # For whoever wants to look at what is left.
        (self.folder / "key").write_text(self.key)
        self.egress, self.port = await world.start(), free_port()
        print(f"seed {args.seed}, {args.binary}, {self.folder}", flush=True)
        data = "life-1"
        # What the backup had when somebody tried a restore, whose folder is still there.
        trial = None
        for number in range(args.rounds):
            if self.wrong and not args.go_on:
                break
            server = self.server(data)
            took = await server.start()
            if took is None:
                self.bad(f"the server doesn't start: {server.said()[-5:]}")
                break
            await self.settle()
            how, ended = await self.load(server, 0.3 + self.dice.random() * args.seconds)
            for line in server.said():
                if re.search("DAMAGED|LOST|REFUSED|can't|wrong", line) and "BEHIND" not in line:
                    print(f"  the server says: {line}")
            to = f"back-{number}"
            began = time.monotonic()
            point, said = await self.restored(to)
            its = self.is_bucket
            took = time.monotonic() - began
            is_quiet = False
            if trial and self.newest_piece() > trial and not self.args.both:
                # Somebody has tried a restore some time ago, and the old server went on. That folder must not take over now.
                self.quiet()
                is_quiet = True
                await self.refuses("trial", "a folder from an old trial", "THE BACKUP HAS MORE")
                trial = None
            if point is not None and not trial and self.dice.random() < 0.4:
                shutil.rmtree(self.folder / "trial", ignore_errors=True)
                shutil.copytree(self.folder / to, self.folder / "trial")
                trial = self.newest_piece()
            if point is None:
                # A server that has just begun has no whole backup yet.
                # Or it had just begun anew, and all that is there is the state that it began with.
                if number > 0 and "nothing can be restored" not in said and "nobody knows up to when it has all" not in said and self.safe[its]:
                    self.bad(f"nothing comes back: {said[-600:]}")
                print(f"round {number}: {how}, and nothing to restore yet")
                shutil.rmtree(self.folder / to, ignore_errors=True)
                continue
            if self.is_lost(said):
                # The one that went on from an older copy ended before its first checkpoint was there. So the last state that there is comes from the one before, whose end the accounts here have forgotten.
                self.counts["restores to the end of a server that an older copy took the place of"] += 1
                print(f"round {number}: {how}, and what comes back is from the server before")
                shutil.rmtree(self.folder / to, ignore_errors=True)
                continue
            moment, lacking = point
            behind = await self.check(to, moment, lacking)
            # What a lost disk costs: the time since the first write that somebody was told is done, and that isn't in the backup.
            risk = ended - self.lost if self.lost else 0
            self.risks.append(risk)
            if risk > args.lost:
                self.bad(f"what somebody was told {risk:.2f} s before the end isn't in the backup")
            self.took.append(took)
            await self.go_back("earlier", moment)
            line = f"round {number}: {how}, {risk:.2f} s are lost, {behind} writes of {sum(len(account.writes) for account in self.accounts)}, {len(lacking)} blobs; restored in {took:.2f} s"
            if self.dice.random() < 0.35 and behind is not None and not self.off:
                # The disk is lost, and the restored server takes over. Its accounts have forgotten what came after the point.
                old, data = data, f"life-{number + 2}"
                await self.forget(to, moment)
                self.gone |= lacking
                # It was looked at with a server of its own, which has written into it. So it is made once more.
                self.takes = its
                await self.restored(data)
                self.takes = None
                await self.waits(data) if how == "kill" and not is_quiet and self.dice.random() < 0.3 and time.time() - ended < 120 else None
                self.quiet()
                line += f"; the restored one goes on"
                server = self.server(data)
                if self.args.both:
                    if await server.start() is None:
                        # It was made of the one that was behind, as whoever restores had only that one. Then the other one has more, and somebody has to say that this is meant.
                        if not any("THE BACKUP HAS MORE" in line for line in server.said()):
                            self.bad("the restored server doesn't start with both backups")
                        await self.renumber(data)
                        self.counts["restores of the one that was behind"] += 1
                    server.signal(signal.SIGKILL)
                    await server.end()
                    self.quiet()
                while self.dice.random() < 0.5:
                    # Its first start does more than others, and may be cut off anywhere.
                    await server.begin()
                    await asyncio.sleep(self.dice.random() ** 3 * 0.6)
                    server.signal(signal.SIGKILL)
                    await server.end()
                    self.quiet()
                    self.counts["first starts that were cut off"] += 1
                trial = None
                if await server.start() is None:
                    self.bad(f"the restored server doesn't take over: {server.said()[-3:]}")
                    break
                await self.follow(server)
                server.signal(signal.SIGKILL)
                await server.end()
                await self.refuses(old, "the old server")
                shutil.rmtree(self.folder / old)
            elif self.dice.random() < args.copies:
                # An older copy, by somebody who doesn't know of `restore`.
                copy = self.folder / "copy"
                shutil.rmtree(copy, ignore_errors=True)
                shutil.copytree(self.folder / data, copy)
                # The consumer may not have had all yet when the server was killed, so not all that is new to it came after this.
                count, copied = len(self.relay.seen), time.time()
                server = self.server(data)
                await server.start()
                await self.settle()
                await self.load(server, 1.5)
                self.quiet()
                # With a slow bucket the last moment may have brought it nothing, and then nobody can know that there was more.
                since = next((seq for seq, moment in self.relay.seen[count:] if moment > copied), float("inf"))
                if self.newest_piece() > since:
                    await self.refuses("copy", "an older copy")
                    line += "; an older copy was put back"
                    if self.dice.random() < 0.6:
                        # Then nobody can say which numbers only the old one has given out.
                        self.is_apart = self.dice.random() < 0.5 and bool(self.accounts)
                        if self.is_apart:
                            await self.goes_on_alone()
                            await self.refuses("copy", "a copy that went on alone")
                            self.parted.append((copied, time.time()))
                            line += ", goes on alone"
                        data = await self.go_on_with_the_copy(data, f"life-{number + 2}")
                        self.is_apart = False
                        line += ", and goes on with other numbers"
                        if data is None:
                            break
            if self.args.store:
                line += f"; {ended - self.safe[self.is_bucket]:.1f} s were at risk by its own word" if self.safe[self.is_bucket] else "; it never said that anything is safe"
            print(line, flush=True)
            if not self.wrong:
                shutil.rmtree(self.folder / to, ignore_errors=True)
        if args.every:
            await self.every()
        if args.egress:
            proxy.terminate()
            await proxy.wait()
        self.sum_up()

    async def follow(self, server):
        """The consumer of the old server comes to the one that was restored. What it had from after the point is lost, so it has to hear that, and in the end it has to have what a new reader has."""
        client, began = Client(self.port, "10.4.0.9"), time.time()

        async def report():
            return (await client.ask("GET", "/operator/backup", token=self.first.admin)).json()["restored"]

        restored = await report()
        if any("DIAMONDBACK_END_DIDS" in line for line in server.said()):
            self.bad("the operator of a restored server is told how to end DIDs that the old one may have made accounts of")
        relay, before = self.relay, len(self.relay.said)
        lost_from, lost_to = restored["lostFrom"], restored["lostTo"]
        self.ranges.append((lost_from, lost_to))
        self.taken_over = began
        if relay.last and relay.last >= lost_to:
            self.bad(f"the old server has given out {relay.last}, and the restored one goes on at {lost_to}")
        had = relay.last or 0
        # Of these it doesn't know what this server has. The old one was killed before it could send the last events, which came before the point.
        missed = [account.name for account in self.accounts if relay.repositories.get(account.did, (None, None, None))[2] != account.now()]
        age = began - relay.seen[-1][1] if relay.seen else 0
        # Another one saw nothing that is lost, and has no need to hear anything. It has to come within the time for which events are kept.
        safe = [seq for seq, moment in relay.seen if seq <= lost_from and moment > time.time() - 40 and not self.is_apart]
        other = []
        reading = [asyncio.create_task(consume(self.port, relay.last, relay.saw))]
        if safe:
            reading.append(asyncio.create_task(consume(self.port, safe[-1], lambda payload: other.append(Frame(payload)) and False)))
        async with asyncio.timeout(120):
            while (await report())["accountsLeft"]:
                await asyncio.sleep(0.1)
        await asyncio.sleep(0.5)
        for task in reading:
            task.cancel()
        await asyncio.gather(*reading, return_exceptions=True)
        said = relay.said[before:]
        if said == ["OutdatedCursor"] and had <= lost_from and missed and age > 40:
            # `small` forgets events after a minute, and with a slow bucket all of this takes longer. So these it can't get any more, and it is right that it hears that. By looking it finds out what they said.
            print(f"  a consumer with the cursor {had}, {lost_from - had} in front of the point, is told that something is missing: its last event is {age:.0f} s old, and it doesn't know what {', '.join(missed)} wrote after that")
            relay.unsure |= {account.did for account in self.accounts}
            self.counts["consumers that had missed events which are forgotten by now"] += 1
        elif said != (["OutdatedCursor"] if had > lost_from else []):
            self.bad(f"the consumer came back with {had}, the point was at {lost_from}, and it hears {said}. Its last event is {age:.0f} s old, and it lacks something of {missed}")
        self.counts["consumers with lost events that heard of it" if had > lost_from else "consumers without lost events"] += 1
        if [frame.error for frame in other if frame.error is not None]:
            said = [(frame.error.get("name") or frame.error.get("error"), frame.error.get("message")) for frame in other if frame.error is not None]
            self.bad(f"a consumer with the cursor {safe[-1]} has seen nothing of what is lost from {lost_from} on, and hears {said[:3]} after {sum(frame.error is None for frame in other)} events. The ranges that are lost: {self.ranges}")
        await relay.settle(client)
        for account in self.accounts:
            answer = await client.get("com.atproto.sync.getRepo", did=account.did)
            roots, blocks = read_car(answer.body)
            commit = decode(blocks[roots[0]])
            its = relay.repositories.get(account.did, (None, None, None))
            if its[2] != walk(blocks, bytes(commit["data"])):
                self.bad(f"{account.name}: whoever followed the old server has {len(its[2] or [])} records of rev {its[0]}, and that isn't what the restored one has with {commit['rev']}")
            self.counts["repositories of consumers"] += 1
        if self.args.both:
            # The one that this server wasn't restored from may lack much of what came before. It may also have pictures that the other one lacked, and then it says that only it has them.
            def is_well(one):
                damages = one.get("damages", [])
                return one["state"] == "well" or one["state"] == "damaged" and "lacks" not in one and all(damage.get("blob") in self.gone for damage in damages)

            while not all(map(is_well, backups := (await client.ask("GET", "/operator/backup", token=self.first.admin)).json()["backups"])) and time.time() < began + 120:
                await asyncio.sleep(0.1)
            if not all(map(is_well, backups)):
                self.bad(f"after two minutes the backups are {backups}")
            self.counts["pictures that only the other backup has"] += sum(len(one.get("damages", [])) for one in backups)
            self.settled.append(time.time() - began)
        # A server that starts while the bucket doesn't answer claims its life later, and until then nothing tells the old one.
        async with asyncio.timeout(120):
            while any(one["state"] == "starting" for one in (await client.ask("GET", "/operator/backup", token=self.first.admin)).json()["backups"]):
                await asyncio.sleep(0.1)
        found = (await report())["found"]
        if found:
            self.bad(f"the restored server has found {found}")
        self.ups.append((began, time.time()))
        client.close()

    async def settle(self):
        """What became of the writes that the last kill left without an answer: the server that goes on knows."""
        client = Client(self.port, "10.4.0.9")
        for account in self.accounts:
            if account.writes and not account.writes[-1].answered:
                answer = await client.get("com.atproto.sync.getRepo", did=account.did)
                roots, blocks = read_car(answer.body)
                found = walk(blocks, bytes(decode(blocks[roots[0]])["data"]))
                if found != account.now():
                    account.writes.pop()
                    if found != account.now():
                        self.bad(f"the server that goes on has something else of {account.name}")
        if self.mover and self.mover.states and not self.mover.states[-1].answered:
            del self.mover.states[await self.mover.which(client, time.time(), "the server that goes on") :]
        client.close()

    async def forget(self, data, moment):
        """Which of its writes each account still has in the restored server that `check` has just read."""
        server = await self.drill(data)
        await server.start()
        client = Client(self.port, "10.4.0.9")
        for account in list(self.accounts):
            answer = await client.get("com.atproto.sync.getRepo", did=account.did)
            if answer.status != 200:
                self.accounts.remove(account)
                continue
            roots, blocks = read_car(answer.body)
            found = walk(blocks, bytes(decode(blocks[roots[0]])["data"]))
            count = next(number for number, state in reversed(account.allowed(moment)) if state == found)
            del account.writes[count:]
        if self.mover and self.mover.states:
            count = await self.mover.which(client, moment)
            del self.mover.states[count:]
            if not count:
                self.mover = Mover(self)
        client.close()
        server.signal(signal.SIGKILL)
        await server.end()

    def sum_up(self):
        if self.args.tool:
            if not self.counts["imports 200"] or not self.counts["whole repositories that came back"]:
                self.bad("no import came to its end, or none was in a restored server, so this says nothing about them")
            print(f"the slowest import took {self.slowest:.1f} s")
        print(f"\nseed {self.args.seed}: {len(self.risks)} restores, {dict(self.counts)}")
        if self.risks:
            risks = sorted(self.risks)
            print(f"how much time was lost: {risks[len(risks) // 2]:.2f} s in the middle, {risks[-1]:.2f} s at most. A restore took {sorted(self.took)[len(self.took) // 2]:.2f} s in the middle, {max(self.took):.2f} s at most")
        if self.settled:
            print(f"after a restore both backups were well again within {max(self.settled):.2f} s")
        print("NOTHING WAS WRONG" if not self.wrong else f"{len(self.wrong)} THINGS WERE WRONG")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=pathlib.Path, required=True)
    parser.add_argument("--seed", type=int, default=random.randrange(1_000_000))
    parser.add_argument("--rounds", type=int, default=20)
    parser.add_argument("--seconds", type=float, default=4, help="how long the server lives at most")
    parser.add_argument("--accounts", type=int, default=16)
    parser.add_argument("--pause", type=float, default=0.02, help="seconds that a client waits between two writes at most")
    parser.add_argument("--blobs", type=float, default=2, help="how many seconds before the point a blob may be missing, of those in which a server ran")
    parser.add_argument("--lost", type=float, default=5, help="how many seconds of writes may be lost at the most")
    parser.add_argument("--store", help="a bucket's URL")
    parser.add_argument("--keys", default="key:secret:us-east-1", help="ACCESS_KEY:SECRET_KEY:REGION for it")
    parser.add_argument("--egress", help="the egress proxy as a program, to go through that one to the bucket")
    parser.add_argument("--pictures", type=float, default=0.12, help="the part of the writes that comes with a blob. With 0 nothing but accounts' files keeps a point from being safe")
    parser.add_argument("--import", dest="tool", help="tools/import as a program (go build), to have whole repositories come as well")
    parser.add_argument("--records", type=int, default=1_000_000, help="how many records each of those has")
    parser.add_argument("--every", type=int, default=0, help="go back to so many of the last life's points in the end. With a folder only")
    parser.add_argument("--copies", type=float, default=0.2, help="how often an older copy is put back, of the rounds in which nothing was restored to go on")
    parser.add_argument("--both", action="store_true", help="to the bucket and to a folder at once")
    parser.add_argument("--keeps", action="store_true", help="with DIAMONDBACK_BACKUP_DELETES=false")
    parser.add_argument("--longest", type=int, default=400, help="how many bytes the text of a record has at most. With 120000 and the `short-log` of plants.py each file of the log becomes several larger pieces")
    parser.add_argument("--go-on", action="store_true")
    args = parser.parse_args()
    run = Run(args)
    asyncio.run(run.run())
    sys.exit(1 if run.wrong else 0)


if __name__ == "__main__":
    main()
