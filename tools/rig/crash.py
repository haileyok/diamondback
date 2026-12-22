#!/usr/bin/env python3
"""Kills the whole server under load, again and again, and says whether it has kept what it promised.

    tools/rig/build.py --real store build
    tools/rig/crash.py [--seed N] [--rounds N] [--seconds S] [--clients N]

What it can't say: a killed process loses nothing that it has given to the kernel, so this is no test of a power cut. The store's own simulation is
for that. What a kill does show is everything that was answered before it was written at all, whatever recovery makes of the log and the files as
they are at some moment, and whether what was half done is found and undone. With --sync-ms the disk is slow, so that more is under way.

Each round starts the server on the same folder, lets the clients of crash/load.py work while others read the firehose, and ends it at a random
moment: with a SIGKILL, at any time or right after an answer; with a SIGTERM; or with a SIGKILL during what a SIGTERM began. Now and then it is also
killed while it starts. Then crash/check.py compares:

- every write that was acknowledged is there, by getRecord, listRecords, getRepo, getBlob, getLatestCommit and refreshSession
- a request without an answer has happened entirely or not at all
- nothing is there that nobody asked for, and nothing is back that was deleted
- uploads that no record names are gone if their password has ended, and all others are there (crash/apps.py); a blob that is taken down stays so (crash/taken.py)
- the firehose from its start is what it was before, byte for byte, and then goes on; every change has its event, and each event its change;
  each commit goes on where the last one of its account ended; and no consumer has missed anything
- the exports are those records, to our own reader and to atmos, which also checks the signature

After a SIGTERM the exit status has to be 0 as well. The seed decides what the clients do and when the server is killed, but not how the machine shares
out its time, so a second run with one seed is alike and not the same.

With --torn the log gets what a power cut may leave: a part of a further group behind the last whole one, see crash/torn.py. That comes after some of
the SIGKILLs, those during a start too, so with --start-kills 0.7 whole rows of starts are killed, each over a torn end of its own.

The exit status is 0 if nothing was wrong. The last round's folder stays, in $TMPDIR/crash.
"""

import argparse
import asyncio
import collections
import hashlib
import os
import pathlib
import random
import shutil
import signal
import subprocess
import sys
import time

HERE = pathlib.Path(__file__).resolve().parent
sys.path[:0] = [str(HERE / "crash"), str(HERE.parent)]

import paths  # noqa: E402
from check import DAY, Checker, Consumer, Report, Story  # noqa: E402
from grants import DOCUMENTS, OAUTH  # noqa: E402
from load import Load, Worker  # noqa: E402
from movers import Movers  # noqa: E402
from server import Server, free_port  # noqa: E402
from torn import Torn, left_of, moment, stamp, tear  # noqa: E402
from wire import World  # noqa: E402

RIG = pathlib.Path(os.environ.get("RIG", paths.WORK / "rig/build"))
SCRATCH = pathlib.Path(os.environ.get("TMPDIR", RIG.parent / "tmp")) / "crash"
HOWS = ["kill", "kill after an answer", "term", "term and kill"]


class Run:
    def __init__(self, args):
        self.args = args
        self.random = random.Random(args.seed)
        self.report = Report()
        self.said = collections.Counter()
        self.hows = collections.Counter()
        self.last_seen = None
        self.starts = []
        self.torn, self.tears = None, collections.Counter()
        self.moments, self.rows = collections.Counter(), collections.Counter()

    def tear(self, server):
        """After a SIGKILL: sometimes the disk has only a part of what was written last."""
        if self.random.random() < self.args.torn:
            torn = tear(server.folder / "data/store/log", self.random)
            if isinstance(torn, Torn):
                self.torn = torn
                self.tears[torn.kind] += 1
            else:
                self.tears[f"none, {torn}"] += 1

    async def start(self, server, may_kill=True):
        """Starts the server, sometimes only after a few starts that were cut short."""
        if self.starts:
            await asyncio.sleep(self.args.late)
        log, row = server.folder / "data/store/log", 0
        while may_kill and self.random.random() < self.args.start_kills:
            before = stamp(log)
            await server.begin()
            # Any moment of a start as long as the last ones, or just the first ones: that is when a start is so short that it's over otherwise.
            longest = max(self.starts[-3:], default=0.3)
            await asyncio.sleep(self.random.random() * longest if self.random.random() < 0.7 else self.random.random() ** 2 * longest)
            has_ended = server.process.returncode is not None
            server.signal(signal.SIGKILL)
            await server.end()
            if has_ended:
                break
            row += 1
            self.hows["kill during a start"] += 1
            self.moments[moment(log, before)] += 1
            self.tear(server)
        self.rows[row] += 1
        self.checker.load.run_by(server.binary)
        took = await server.start()
        if took is None:
            self.report.bad("start", f"the server ends with {server.process.returncode}: {server.said()[-3:]}{f'. Behind the log: {self.torn}' if self.torn else ''}")
            return False
        self.starts.append(took)
        if self.torn and (wrong := left_of(log, self.torn)):
            self.report.bad("torn", f"{wrong}. Behind the log was {self.torn}")
        self.torn = None
        movers = self.checker.load.movers
        self.checker.before, movers.binary = movers.binary, server.binary
        return True

    async def births(self, server, count):
        """Kills servers during the first start that their folder ever sees. Whatever is there then, the next start has to make a store of it."""
        for number in range(count):
            shutil.rmtree(server.folder / "data", ignore_errors=True)
            for _ in range(self.random.choice([1, 1, 2, 3])):
                await server.begin()
                await asyncio.sleep(self.random.random() * self.args.birth_ms / 1000)
                server.signal(signal.SIGKILL)
                await server.end()
                self.hows["kill during a first start"] += 1
            if await server.start() is None:
                there = sorted(str(path.relative_to(server.folder)) for path in (server.folder / "data").rglob("*") if path.is_file())
                self.report.bad("start", f"birth {number}: the server ends with {server.process.returncode}: {server.said()[-3:]}, and has {there}")
                return False
            server.signal(signal.SIGKILL)
            await server.end()
        shutil.rmtree(server.folder / "data", ignore_errors=True)
        return True

    async def load(self, server, number, how):
        """One life under load. Gives what a line of the output says about it."""
        load, story, dice = self.checker.load, self.checker.story, self.random
        load.is_stopping = False
        workers = [Worker(load, random.Random(f"{self.args.seed}/{number}/{i}"), i) for i in range(self.args.clients)]
        consumers = [
            Consumer(story, "a relay that comes back", self.last_seen),
            Consumer(story, "a new consumer", None),
            Consumer(story, "a slow consumer", self.last_seen, 0.002),
        ]
        tasks = [asyncio.create_task(consumer.run(server.port)) for consumer in consumers]
        tasks += [asyncio.create_task(worker.run()) for worker in workers]
        tasks += [asyncio.create_task(work) for work in load.movers.work(load)]
        before, began = load.answers.total(), time.monotonic()
        seconds = 0.05 + dice.random() * self.args.seconds
        killed = asyncio.Event()

        def kill(what=None):
            server.signal(signal.SIGKILL)
            load.on_answer = lambda what: None
            killed.set()

        async def another(delay):
            await asyncio.sleep(delay)
            consumers.append(Consumer(story, "a consumer from the start", 0))
            await consumers[-1].run(server.port)

        tasks.append(asyncio.create_task(another(seconds * dice.random())))
        ended = asyncio.create_task(server.process.wait())
        await asyncio.wait([ended], timeout=seconds)
        if ended.done():
            self.report.bad("died", f"the server ended by itself with {server.process.returncode}")
        elif how == "kill":
            kill()
        elif how == "kill after an answer":
            # Twins get an answer that rests on somebody else's write, so they are worth waiting for.
            wanted = dice.choice(self.args.after)
            load.on_answer = lambda what: kill() if wanted in what else None
            await asyncio.wait([asyncio.create_task(killed.wait())], timeout=3)
            kill()
        else:
            load.is_stopping = True
            server.signal(signal.SIGTERM)
            if how == "term and kill":
                await asyncio.sleep(dice.random() ** 2 * 0.3)
                kill()
        status = await server.end()
        story.ended = time.time()
        ended_after = time.monotonic() - began - seconds
        await asyncio.gather(*tasks)
        if how == "term" and status != 0:
            self.report.bad("exit", f"after a SIGTERM the exit status is {status}")
        if consumers[0].last is not None:
            self.last_seen = consumers[0].last
        self.consumers = consumers
        self.hows[how] += 1
        unanswered = sum(len(account.unanswered) + len(account.doubtful) for account in load.everyone()) + len(load.unanswered_signups) + len(load.unsettled)
        events = sum(len(consumer.seen) for consumer in consumers)
        note = f", gone after {ended_after:.2f} s" if how == "term" else ""
        left = f", {left} files that ended passwords have left" if (left := self.checker.left_by_kill()) else ""
        return f"{how} after {seconds:.2f} s{note}: {load.answers.total() - before} answers, {unanswered} writes without one, {events} events read{left}"

    async def check(self, server, is_all):
        checker, story = self.checker, self.checker.story
        began, before = time.monotonic(), checker.counts.copy()
        checks = asyncio.create_task(checker.run(is_all))
        if self.args.late:
            await checks
            await asyncio.sleep(self.args.late)
        replay = Consumer(story, "the replay", 0)
        reading = asyncio.create_task(replay.run(server.port))
        await checks
        rev = await checker.probe()
        while rev:
            replay.until = rev
            # It may have read the probe's event before we knew which one that is.
            if any(story.frames[story.hashes[seq]].rev == rev for seq in replay.seen[-100:]):
                reading.cancel()
            await asyncio.wait([reading], timeout=60)
            if not reading.done():
                self.report.bad("replay", f"the replay doesn't get to the last commit, {rev}")
            if not replay.was_too_slow:
                break
            replay = Consumer(story, "the replay", 0)
            reading = asyncio.create_task(replay.run(server.port))
        reading.cancel()
        await asyncio.gather(reading, return_exceptions=True)
        commits = story.tell(replay.seen, replay.asked())
        for consumer in self.consumers:
            consumer.compare()
        checker.compare_events(commits)
        self.atmos()
        happened = sum((checker.counts - before)[what] for what in checker.counts if what.endswith("that happened"))
        return f"{happened} of those happened, {len(replay.seen)} events replayed, checked in {time.monotonic() - began:.1f} s"

    def atmos(self):
        """Has somebody else's code read the exports."""
        exports = self.checker.exports
        lines = "".join(f"{path} {self.checker.world.signer(account.did)}\n" for path, account, _, _ in exports)
        answers = subprocess.run([self.car], input=lines, capture_output=True, text=True, check=True).stdout.splitlines()
        for (path, account, head, found), answer in zip(exports, answers, strict=True):
            sum_ = hashlib.sha256("".join(f"{key} {found[key]}\n" for key in sorted(found, key=str.encode)).encode()).hexdigest()
            if answer != f"{account.did} {head[1]} {head[0]} {len(found)} {sum_}":
                self.report.bad("atmos", f"{path}: {answer}")

    def build_reader(self, folder):
        """The program that reads exports."""
        self.car = folder / "car"
        environment = os.environ | {"GOPROXY": "off", "GOFLAGS": "-mod=readonly", "GOTOOLCHAIN": "local", "GOMAXPROCS": "4"}
        subprocess.run(["go", "build", "-o", self.car, "."], cwd=HERE / "crash/car", env=environment, check=True)

    async def set_up(self, folder, binary):
        """An empty folder, a server for it that doesn't run yet, and everything that has to do with the two."""
        args = self.args
        shutil.rmtree(folder, ignore_errors=True)
        folder.mkdir(parents=True)
        (folder / "exports").mkdir()
        world = World(random.Random(f"{args.seed}/world"))
        port = free_port()
        world.documents = DOCUMENTS
        server = Server(binary, folder, port, await world.start(), args.sync_ms)
        server.oauth = None if args.no_oauth else OAUTH
        self.build_reader(folder)
        movers = Movers(args.movers, random.Random(f"{args.seed}/movers"))
        load = Load(port, self.report, (args.accounts, args.big), args.without, world, server.admin, movers)
        load.has_oauth = not args.no_oauth
        self.checker = Checker(load, Story(self.report, args.keeps_events), world, random.Random(f"{args.seed}/check"), folder / "exports")
        self.consumers = []
        return server, load

    async def run(self):
        args = self.args
        folder = SCRATCH / f"{args.seed}"
        server, load = await self.set_up(folder, args.binary)
        print(f"seed {args.seed}, {args.binary}, folder {folder}", flush=True)
        try:
            if not await self.births(server, args.births):
                return
            for number in range(args.rounds + 1):
                is_last = number == args.rounds
                if not await self.start(server):
                    break
                line = f"started in {self.starts[-1]:.2f} s"
                if load.everyone() or load.unanswered_signups:
                    line += ", " + await self.check(server, is_last)
                if self.report.all and not args.go_on:
                    print(f"round {number}: {line}")
                    break
                if is_last:
                    server.signal(signal.SIGTERM)
                    if status := await server.end():
                        self.report.bad("exit", f"after a SIGTERM without any load the exit status is {status}")
                    print(f"last: {line}")
                    break
                how = self.random.choices(HOWS, args.how)[0]
                what = await self.load(server, number, how)
                for text in server.said():
                    self.said[text] += 1
                    if self.said[text] == 1:
                        print(f"  the server says: {text}")
                print(f"round {number}: {line}; {what}", flush=True)
                if how != "term":
                    self.tear(server)
                if args.cut and self.random.random() < 0.5:
                    print(f"  {cut(server.folder / 'data/store/log', args.cut, args.cut_mark)}")
        finally:
            server.signal(signal.SIGKILL)
        self.sum_up(load, folder)

    def sum_up(self, load, folder):
        story, counts = self.checker.story, self.checker.counts
        print(f"\nseed {self.args.seed}: {dict(self.hows)}")
        print(f"{len(load.accounts)} accounts, {len(load.away)} that are off, {len(load.deleted)} that were deleted, {len(story.order) + len(story.gone)} events of which {len(story.gone)} are gone ({story.returned} times one came back for a while), {size_of(folder / 'data/store/log') >> 20} MB of log, slowest start {max(self.starts, default=0):.2f} s")
        if self.moments:
            print(f"killed starts: {dict(self.moments)}. Rows of them: {', '.join(f'{count} of {length}' for length, count in sorted(self.rows.items()) if length)}")
        if self.tears:
            print(f"behind the log were: {dict(self.tears)}")
        if story.late:
            print(f"after a kill there were older events again than {len(story.late)} consumers got from cursor 0 before it: (how many, age of the last one then) {story.late}")
        if story.unseen:
            print(f"{story.unseen} commits were gone before anybody saw their events")
        if story.outdated:
            print(f"{story.outdated} consumers were told that events may be missing")
        print("answers: " + ", ".join(f"{count} {what}" for what, count in load.answers.most_common()))
        for what, count in load.refusals.most_common():
            print(f"refused {count} times: {what}")
        print("found: " + ", ".join(f"{count} {what}" for what, count in counts.items()))
        files = {path.name for path in (folder / "data/blobs").glob("*/*")}
        known = {cid for account in load.everyone() for cid in [*account.blobs, *(blob.cid for blob in account.doubtful)]}
        print(f"{len(files)} files of blobs, {len(files - known)} of them nobody's, and {len(known - files)} are missing. After a start it took at most {self.checker.longest_sweep:.2f} s until there was nothing else")
        ours = {account.did for account in load.everyone() + load.movers.accounts() + load.deleted}
        print(f"{len(self.checker.world.operations.keys() - ours)} DIDs that the directory was sent and that no account has")
        if self.checker.world.others:
            print(f"the server asked for {dict(self.checker.world.others)}")
        print("BAD: " + ", ".join(f"{count} {kind}" for kind, count in self.report.all.items()) if self.report.all else "nothing was wrong")


def size_of(folder):
    return sum(path.stat().st_size for path in folder.glob("*"))


def cut(log, length, has_no_mark):
    """Writes zeros over the last bytes that were written to the log, as if they had never got to the disk. For seeing this script fail."""
    segment = sorted(log.glob("*.log"))[-1]
    data = segment.read_bytes()
    end = -(-len(data.rstrip(b"\0")) // 4096) * 4096
    start = max(4096, end - length)
    with open(segment, "r+b") as file:
        file.seek(start)
        file.write(bytes(end - start))
    if has_no_mark:
        (log / "mark").unlink()
    return f"CONTROL: the last {end - start} bytes of {segment.name} are zeros now{', and there is no mark' if has_no_mark else ''}"


def options():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--seed", type=int, default=random.SystemRandom().randrange(1 << 31))
    parser.add_argument("--rounds", type=int, default=20)
    parser.add_argument("--seconds", type=float, default=4, help="the longest that a round lasts")
    parser.add_argument("--clients", type=int, default=24)
    parser.add_argument("--accounts", type=int, default=40, help="the most that are made")
    parser.add_argument("--movers", type=int, default=0, metavar="N", help="so many accounts besides that get another repository again and again, most of which no batch has room for")
    parser.add_argument("--big", type=float, default=0.01, help="the share of records that are up to 900 KB")
    parser.add_argument("--sync-ms", type=float, default=0, help="each sync takes up to so much longer")
    parser.add_argument("--start-kills", type=float, default=0.15, help="how often a start is cut short")
    parser.add_argument("--torn", type=float, default=0, help="how often a SIGKILL leaves a part of a further group behind the log")
    parser.add_argument("--births", type=int, default=0, help="first kill so many servers during their folder's first start")
    parser.add_argument("--birth-ms", type=float, default=300, help="how long the first start takes")
    parser.add_argument("--how", type=lambda text: [float(part) for part in text.split(",")], default=[4, 4, 2, 1], help=f"weights of {', '.join(HOWS)}")
    parser.add_argument(
        "--after", type=lambda text: text.split(","), default=["", "", "twice", "uploadBlob", "createRecord", "deleteSession", "account", "account delete", "account takedown", "account password", "revokeAppPassword", "oauth", "oauth token", "oauth revoke"],
        help="after which answers to kill: parts of names, separated by commas",
    )  # fmt: skip
    parser.add_argument("--keeps-events", type=float, default=DAY, metavar="SECONDS", help="how long this build keeps them")
    parser.add_argument(
        "--late", type=float, default=0, metavar="SECONDS",
        help="wait so long before each start, and again before the replay, as on a busy machine: with half of --keeps-events, most events are gone by then",
    )  # fmt: skip
    parser.add_argument("--no-oauth", action="store_true", help="with OAuth switched off. Otherwise it's on, if the program lets apps in at all")
    parser.add_argument("--without", type=lambda text: text.split(","), default=[], help="what clients don't do: names of steps in Worker.run")
    parser.add_argument("--binary", default=str(RIG / "target/debug/diamondback"))
    parser.add_argument("--go-on", action="store_true", help="don't stop at the first round in which something is wrong")
    parser.add_argument("--cut", type=int, default=0, metavar="BYTES", help="a control: the end of the log is lost after half of the kills")
    parser.add_argument("--cut-mark", action="store_true", help="and with it the file that says how long the log was")
    return parser


def main():
    run = Run(options().parse_args())
    asyncio.run(run.run())
    sys.exit(1 if run.report.all else 0)


if __name__ == "__main__":
    main()
