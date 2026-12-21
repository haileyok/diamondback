#!/usr/bin/env python3
"""One server under mixed load for an hour, with its memory, descriptors and threads watched. Does anything grow?

    tools/rig/soak.py --minutes 60 [--binary PROGRAM]          # crash/load.py's clients, readers, consumers of the firehose, and clients that break off
    tools/rig/soak.py --minutes 15 --visitors                  # with rate limits on, 100 requests a second, each from an address that never came before

What the clients keep is bounded: 40 accounts of at most 300 records each, so what the server needs for them stays about the same, and only events pile
up (it keeps them for 24 hours). For half a minute after the first 5 minutes and again at the end all clients are gone: descriptors and threads have to be the
same then. After the end the server starts again on the same folder, and its memory then is what these data need. Whatever it had above that was not data.
The records, blobs and sessions are looked at too, as crash.py does it.

The machine may have much else to do. When it stands still for seconds, clients and the server miss each other's time limits, and that says nothing about the
server. So this script notes each time that it wasn't let run for 2 seconds or more, and what went wrong within 2 minutes of that counts for itself.

Whether answers take longer with time: at the end there is a table by sixths of the time, with how long clients waited, what the server used of the processors
for a thousand answers, and how busy the machine was. The time that a client waits is mostly the machine's and this script's own. So the same client also asks a
little server that does nothing, every quarter of a second, beside our `_health`. Only what gets slower while that one doesn't is ours.

Samples are in $TMPDIR/soak/samples.csv. The exit status is 0 if every answer was right and no descriptor or thread was left. Of the memory it only tells.
"""

import argparse
import array
import asyncio
import collections
import csv
import os
import pathlib
import random
import shutil
import signal
import sys
import time

HERE = pathlib.Path(__file__).resolve().parent
sys.path[:0] = [str(HERE / "crash"), str(HERE.parent)]

import paths  # noqa: E402
from accounts import NOTE, Blob  # noqa: E402
from check import DAY, Checker, Report, Story  # noqa: E402
from grants import DOCUMENTS, OAUTH  # noqa: E402
from load import Load, Worker  # noqa: E402
from movers import Movers  # noqa: E402
from server import Server, free_port  # noqa: E402
from wire import Client, Frame, NoAnswer, World, consume  # noqa: E402

RIG = pathlib.Path(os.environ.get("RIG", paths.WORK / "rig/build-real"))
SCRATCH = pathlib.Path(os.environ.get("TMPDIR", RIG.parent / "tmp")) / "soak"
MB = 1 << 20
WINDOWS = 6
MOST_RECORDS = 300
WARM_UP, REST = 300, 30


# Answers at once, whatever it is asked, until nobody holds the other end of its standard input any more.
IDLE = """
import asyncio, os
async def serve(reader, writer):
    try:
        while await reader.readuntil(b"\\r\\n\\r\\n"):
            writer.write(b"HTTP/1.1 200 OK\\r\\nContent-Length: 2\\r\\n\\r\\n{}")
    except (OSError, EOFError):
        writer.close()
async def main():
    server = await asyncio.start_server(serve, "127.0.0.1", 0)
    asyncio.get_running_loop().add_reader(0, lambda: os._exit(0))
    print(server.sockets[0].getsockname()[1], flush=True)
    await server.serve_forever()
asyncio.run(main())
"""


class Waits:
    """How long clients waited for answers, by the kind of request and by the part of the time."""

    def __init__(self, minutes):
        self.began, self.length = time.monotonic(), minutes * 60 / WINDOWS
        self.kinds = collections.defaultdict(lambda: [array.array("f") for _ in range(WINDOWS + 1)])

    def add(self, kind, began):
        now = time.monotonic()
        self.kinds[kind][min(WINDOWS, int((now - self.began) / self.length))].append(now - began)

    def show(self):
        def cell(times):
            times = sorted(times)
            return f"{times[len(times) // 2] * 1000:7.1f}{times[int(len(times) * 0.99)] * 1000:6.0f}{times[-1] * 1000:6.0f}" if len(times) >= 20 else " " * 19

        print("ms that a client waited, by sixths of the time: the middle one, the one that 1 of 100 is above, and the longest")
        for kind, windows in sorted(self.kinds.items(), key=lambda pair: -sum(map(len, pair[1]))):
            if sum(map(len, windows)) >= 300:
                print(f"  {kind:28}{''.join(cell(times) for times in windows[:WINDOWS])}   of {sum(map(len, windows))}")
        print("answers of each kind, by the same sixths")
        for kind, windows in sorted(self.kinds.items(), key=lambda pair: -sum(map(len, pair[1]))):
            print(f"  {kind:28}{''.join(f'{len(times):19}' for times in windows[:WINDOWS])}")


class Steady(Worker):
    """One of crash.py's clients that takes its time, and deletes when an account has many records."""

    def __init__(self, load, random, number, pace):
        super().__init__(load, random, number)
        self.pace, self.used = pace, {}

    async def send(self, client, what, method, body=None, token=None, **more):
        await asyncio.sleep(self.random.random() * 2 * self.pace)
        began, idle = time.monotonic(), time.monotonic() - self.used.get(client, time.monotonic())
        if idle > 60:
            # The server closes silent connections after 5 minutes.
            client.close()
        try:
            answer = await super().send(client, what, method, body, token, **more)
            self.load.waits.add(method.rsplit(".", 1)[1], began)
            return answer
        except (NoAnswer, OSError) as error:
            if not self.load.is_stopping:
                self.load.report.bad("cut", f"{what} had no answer after {time.monotonic() - began:.1f} s, on a connection that was silent for {idle:.1f} s: {error!r}")
            raise
        finally:
            self.used[client] = time.monotonic()

    async def create(self, account):
        await (super().create(account) if len(account.records) < MOST_RECORDS else self.delete(account))

    async def create_at(self, account):
        await (super().create_at(account) if len(account.records) < MOST_RECORDS else self.delete(account))

    async def leave(self, account):
        """Fewer do than when crash.py runs: some hundred in an hour."""
        if self.random.random() < 0.05:
            await super().leave(account)


class Timed(Report):
    """What went wrong, with the time, and apart if the machine had stood still."""

    def __init__(self):
        super().__init__()
        self.began, self.stalls, self.excused = time.monotonic(), [], collections.Counter()

    def bad(self, kind, text):
        text = f"at {(time.monotonic() - self.began) / 60:.1f} min: {text}"
        if self.stalls and time.monotonic() - self.stalls[-1][0] < 120:
            self.excused[kind] += 1
            if self.excused[kind] < 4:
                print(f"  after the machine stood still, {kind} {text}", flush=True)
            return
        super().bad(kind, text)

    async def watch(self):
        while True:
            began = time.monotonic()
            await asyncio.sleep(0.5)
            if (late := time.monotonic() - began - 0.5) > 2:
                self.stalls.append((time.monotonic(), late))
                print(f"  at {(time.monotonic() - self.began) / 60:.1f} min: this script wasn't let run for {late:.1f} s", flush=True)


class Soak:
    def __init__(self, args):
        self.args, self.report, self.random = args, Timed(), random.Random(args.seed)
        self.counts, self.addresses, self.samples = collections.Counter(), 0, []

    def client(self):
        """One at an address that nobody had before."""
        self.addresses += 1
        n = self.addresses
        return Client(self.port, f"10.{16 + (n >> 16) % 200}.{n >> 8 & 255}.{n & 255}")

    # ---- Clients besides crash.py's

    async def reader(self):
        """Whoever reads what is there, and asks for what isn't."""
        dice, client = self.random, self.client()
        while not self.is_over():
            account = dice.choice(self.load.accounts) if self.load.accounts else None
            if account is None:
                await asyncio.sleep(0.1)
                continue
            keys = [key for key in account.records if key.startswith(NOTE)]
            blobs = [cid for record in account.records.values() for cid in record.blobs]
            asks = [
                ("sync.getRepo", {"did": account.did}), ("sync.getLatestCommit", {"did": account.did}), ("sync.listRepos", {"limit": 100}),
                ("repo.listRecords", {"repo": account.did, "collection": NOTE, "limit": 100}), ("repo.describeRepo", {"repo": account.handle}),
                ("identity.resolveHandle", {"handle": account.handle}), ("server.describeServer", {}), ("sync.listBlobs", {"did": account.did}),
                ("sync.getRecord", {"did": account.did, "collection": NOTE, "rkey": keys[0].split("/")[1] if keys else "none"}),
                ("sync.getBlob", {"did": account.did, "cid": blobs[0] if blobs else "none"}), ("repo.getRecord", {"repo": "nobody.pds.test"}), ("no.such.method", {}),
            ]  # fmt: skip
            method, params = dice.choice(asks)
            began = time.monotonic()
            answer = await client.get(f"com.atproto.{method}", **params)
            if answer.status == 200:
                self.load.waits.add(method.split(".")[1], began)
            self.counts[f"{method} {answer.status}"] += 1
            if answer.status >= 500 and answer.status not in (501, 503):
                self.report.bad("error", f"{method} was answered {answer.status} {answer.error}")
            await asyncio.sleep(dice.random() * 2 * self.args.pace)
        client.close()

    async def listener(self, stays):
        """A consumer of the firehose: one that stays for the whole time, or one that comes, reads for a while and goes."""
        dice = self.random
        while not self.is_over():
            cursor = None if stays or self.args.no_replays or dice.random() < 0.5 else 0
            seen, last = [0], [b""]

            def saw(payload):
                seen[0], last[0] = seen[0] + 1, payload
                return False

            task = asyncio.create_task(consume(self.port, cursor, saw, 0 if stays or dice.random() < 0.7 else 0.01))
            try:
                await asyncio.wait_for(asyncio.shield(task), None if stays else dice.random() * 6)
                if stays and not self.is_over():
                    self.report.bad("consumer", f"one that reads everything was sent away after {seen[0]} events. The last one said {Frame(last[0]).error if last[0] else 'nothing'}")
            except TimeoutError:
                task.cancel()
                await asyncio.gather(task, return_exceptions=True)
            except asyncio.CancelledError:
                task.cancel()
                await asyncio.gather(task, return_exceptions=True)
                return
            self.counts["events read"] += seen[0]
            self.counts["consumers"] += 1

    async def breaker(self):
        """Clients that break off: in a head, in a body, before the answer; or that only connect and wait."""
        dice = self.random
        while not self.is_over():
            what = dice.choice(["head", "body", "answer", "export", "silence", "nonsense"])
            account = self.load.accounts[0] if self.load.accounts else None
            address, token = self.client().address, account.token if account else "none"
            writer = None
            try:
                _, writer = await asyncio.open_connection("127.0.0.1", self.port)
                head = f"POST /xrpc/com.atproto.repo.uploadBlob HTTP/1.1\r\nHost: pds.test\r\nX-Forwarded-For: {address}\r\nAuthorization: Bearer {token}\r\n"
                if what == "head":
                    writer.write(head[: dice.randrange(len(head))].encode())
                elif what in ("body", "answer"):
                    body = b"brk " + dice.randbytes(dice.randrange(100_000))
                    sent = body if what == "answer" else body[: dice.randrange(len(body))]
                    if account:
                        account.unwatched.add(Blob(body, "application/x-crash").cid)
                    writer.write(f"{head}Content-Type: application/x-crash\r\nContent-Length: {len(body)}\r\n\r\n".encode() + sent)
                elif what == "export" and self.load.accounts:
                    did = dice.choice(self.load.accounts).did
                    writer.write(f"GET /xrpc/com.atproto.sync.getRepo?did={did} HTTP/1.1\r\nHost: pds.test\r\nX-Forwarded-For: {address}\r\n\r\n".encode())
                elif what == "nonsense":
                    writer.write(dice.randbytes(dice.randrange(1, 5000)))
                await asyncio.sleep(dice.random() * (30 if what == "silence" else 0.3))
                if dice.random() < 0.5:
                    writer.transport.abort()
                self.counts[f"broke off in {what}"] += 1
            except OSError:
                pass
            finally:
                if writer:
                    writer.close()
            await asyncio.sleep(dice.random() * self.args.pace)

    async def visitor(self, share):
        """Requests that each come from another address."""
        dice = self.random
        while not self.is_over():
            client = self.client()
            method = dice.choice(["server.describeServer", "sync.listRepos", "server.createSession", "server.createSession", "identity.resolveHandle"])
            began = time.monotonic()
            try:
                if method == "server.createSession":
                    answer = await client.post(f"com.atproto.{method}", {"identifier": f"nobody{dice.randrange(10**9)}.pds.test", "password": "a guess"})
                else:
                    answer = await client.get(f"com.atproto.{method}", **({"handle": f"nobody{dice.randrange(10**9)}.pds.test"} if "resolve" in method else {}))
                self.counts[f"{method} {answer.status}"] += 1
                self.load.waits.add(method.split(".")[1], began)
            except (NoAnswer, OSError) as error:
                self.report.bad("visitor", f"{method} had no answer: {error}")
            client.close()
            await asyncio.sleep(dice.random() * 2 * share / self.args.visits)

    async def yardstick(self):
        """Asks our server and the idle one for next to nothing, in turns."""
        idle, ours = Client(self.idle_port, "10.9.0.1"), Client(self.port, "10.9.0.1")
        while not self.is_over():
            for kind, client in (("(a server that does nothing)", idle), ("_health", ours)):
                began = time.monotonic()
                await client.ask("GET", "/xrpc/_health")
                self.load.waits.add(kind, began)
                await asyncio.sleep(0.125)
        idle.close()
        ours.close()

    async def worker(self, number):
        """crash.py's clients end when an answer is missing. Then there is another."""
        times = 0
        while not self.is_over():
            await Steady(self.load, random.Random(f"{self.args.seed}/{number}/{self.phase}/{times}"), number, self.args.pace).run()
            times += 1

    def is_over(self):
        return self.load.is_stopping

    # ---- What the process has

    def sample(self, note=""):
        proc = pathlib.Path(f"/proc/{self.server.process.pid}")
        status = dict(line.split(":", 1) for line in (proc / "status").read_text().splitlines())
        kinds = collections.Counter()
        for file in (proc / "fd").iterdir():
            try:
                name = os.readlink(file)
            except FileNotFoundError:
                continue
            kinds[name if name.startswith("socket") else "others" if ":" in name.split("/")[0] else "files"] += 1
        # Of the connections, those that clients have here, and those to the egress proxy. A listener has no other end.
        clients = egress = 0
        for line in (proc / "net/tcp").read_text().splitlines()[1:]:
            _, here, there, _, _, _, _, _, _, inode, *_ = line.split()
            if f"socket:[{inode}]" in kinds and not there.endswith(":0000"):
                clients, egress = (clients + 1, egress) if int(here.split(":")[1], 16) == self.port else (clients, egress + 1)
        ticks = (proc / "stat").read_text().rsplit(") ", 1)[1].split()
        everyone = self.load.everyone()
        row = {
            "seconds": round(time.monotonic() - self.began), "note": note,
            "rss_mb": int(status["VmRSS"].split()[0]) / 1024, "anon_mb": int(status["RssAnon"].split()[0]) / 1024, "size_mb": int(status["VmSize"].split()[0]) / 1024,
            "threads": int(status["Threads"]), "clients": clients, "egress": egress, "files": kinds["files"], "others": kinds["others"],
            "cpu_s": (int(ticks[11]) + int(ticks[12])) / os.sysconf("SC_CLK_TCK"), "answers": self.load.answers.total() + self.counts.total() - self.counts["events read"],
            "commits": sum(count for what, count in self.load.answers.items() if "Record" in what and "get" not in what or what == "applyWrites"),
            "accounts": len(everyone), "deleted": len(self.load.deleted), "records": sum(len(account.records) for account in everyone),
            "logs": len(list((self.server.folder / "data/store/log").glob("*.log"))),
            # How many want to run on the whole machine, and for what part of the last 10 seconds somebody had to wait for a processor.
            "load": float(pathlib.Path("/proc/loadavg").read_text().split()[0]), "waiting": float(pathlib.Path("/proc/pressure/cpu").read_text().split("avg10=")[1].split()[0]),
            "log_mb": sum(path.stat().st_size for path in (self.server.folder / "data/store").rglob("*") if path.is_file()) / MB,
        }  # fmt: skip
        self.samples.append(row)
        return row

    def show(self, row):
        print(
            f"{row['seconds'] / 60:5.1f} min: {row['rss_mb']:.0f} MB, {row['anon_mb']:.0f} of them its own; {row['threads']} threads; {row['clients']} clients, {row['egress']} connections to the proxy, {row['files']} files ({row['logs']} of the log), "
            f"{row['others']} others; {row['answers']} answers, {row['commits']} commits, {row['records']} records of {row['accounts']} accounts; store {row['log_mb']:.0f} MB; "
            f"{row['cpu_s']:.0f} s of CPU; the machine's load {row['load']:.0f} {row['note']}",
            flush=True,
        )

    async def load_for(self, seconds, phase):
        self.phase, self.load.is_stopping = phase, False
        jobs = []
        if self.args.visitors:
            jobs += [self.visitor(20) for _ in range(20)]
        else:
            jobs += [self.worker(i) for i in range(self.args.clients)] + [self.reader() for _ in range(6)] + [self.breaker() for _ in range(6)]
            jobs += [self.listener(True) for _ in range(3)] + [self.listener(False) for _ in range(5)]
        jobs.append(self.yardstick())
        tasks = [asyncio.create_task(job) for job in jobs]
        end = time.monotonic() + seconds
        while (left := end - time.monotonic()) > 0:
            await asyncio.sleep(min(left, 10))
            if self.server.process.returncode is not None:
                self.report.bad("died", f"the server ended with {self.server.process.returncode}: {self.server.said()[-3:]}")
                break
            row = self.sample()
            if len(self.samples) % 30 == 0:
                self.show(row)
            for account in self.load.everyone():
                account.acknowledged.clear()
        self.load.is_stopping = True
        _, waiting = await asyncio.wait(tasks, timeout=15)
        for task in waiting:
            task.cancel()
        for result in await asyncio.gather(*tasks, return_exceptions=True):
            if isinstance(result, Exception) and not isinstance(result, NoAnswer):
                raise result

    async def rest(self, note):
        """All clients are gone, and the server has had time to see it."""
        await asyncio.sleep(REST)
        row = self.sample(note)
        self.show(row)
        return row

    async def run(self):
        args = self.args
        shutil.rmtree(SCRATCH, ignore_errors=True)
        (SCRATCH / "exports").mkdir(parents=True)
        world, self.port = World(random.Random(f"{args.seed}/world")), free_port()
        limits = ({"DIAMONDBACK_RATE_LIMITS": "true"} if args.visitors else {}) | dict(args.env)
        self.server = Server(args.binary, SCRATCH, self.port, await world.start(), more=limits)
        world.documents, self.server.oauth = DOCUMENTS, None if args.no_oauth else OAUTH
        self.load = Load(self.port, self.report, (40, 0.01), [], world, self.server.admin, Movers(0, None))
        self.load.has_oauth = not args.no_oauth
        self.load.run_by(args.binary)
        checker = Checker(self.load, Story(self.report, DAY), world, random.Random(f"{args.seed}/check"), SCRATCH / "exports")
        if (took := await self.server.start()) is None:
            sys.exit(f"it doesn't start: {self.server.said()[-3:]}")
        idle = await asyncio.create_subprocess_exec(sys.executable, "-c", IDLE, stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE)
        self.idle_port = int(await idle.stdout.readline())
        self.began = time.monotonic()
        self.load.waits = Waits(args.minutes)
        watch = asyncio.create_task(self.report.watch())
        self.show(self.sample(f"answers after {took:.2f} s"))
        warm_up = min(WARM_UP, args.minutes * 60 / 4)
        await self.load_for(warm_up, 0)
        first = await self.rest("nobody is there")
        await self.load_for(args.minutes * 60 - warm_up, 1)
        last = await self.rest("nobody is there")
        # A look at each of those takes a second, for the password that has to be wrong.
        del self.load.deleted[:-60]
        if not args.visitors:
            await checker.run(True)
            print(f"looked at: {', '.join(f'{count} {what}' for what, count in checker.counts.items())}")
        self.server.signal(signal.SIGTERM)
        if status := await self.server.end():
            self.report.bad("exit", f"after a SIGTERM the exit status is {status}")
        took = await self.server.start()
        await asyncio.sleep(5)
        again = self.sample(f"the same data after a start of {took:.2f} s")
        self.show(again)
        if not args.visitors:
            await checker.run(True)
        if args.again:
            # Whatever a process gathers is gone, and the data are the same: what is slow now is so by the data.
            begins = self.sample("the same load on it")
            for part in range(2):
                await self.load_for(args.again * 30, 1)
                ends = self.sample()
                self.show(ends)
                print(f"after that start, half {part + 1}: {1000 * (ends['cpu_s'] - begins['cpu_s']) / (ends['answers'] - begins['answers']):.2f} ms of CPU for an answer, the machine's load {ends['load']:.0f}")
                begins = ends
        self.server.signal(signal.SIGTERM)
        await self.server.end()
        for line in self.server.said()[-20:]:
            print(f"  the server says: {line[:200]}")
        watch.cancel()
        idle.stdin.close()
        self.tell(first, last, again)

    def tell(self, first, last, again):
        with open(SCRATCH / "samples.csv", "w", newline="") as file:
            table = csv.DictWriter(file, self.samples[0])
            table.writeheader()
            table.writerows(self.samples)
        print("answers: " + ", ".join(f"{count} {what}" for what, count in (self.load.answers + self.counts).most_common()))
        for what, count in self.load.refusals.most_common(12):
            print(f"refused {count} times: {what}")
        # A file or two may be open for a reader or be the store's next one.
        for what, more in (("threads", 0), ("clients", 0), ("egress", 4), ("others", 0), ("files", 3)):
            # The store keeps each file of its log open.
            more += last["logs"] - first["logs"] if what == "files" else 0
            if last[what] > first[what] + more:
                self.report.bad("left", f"{last[what]} {what} are there when nobody is, and {first[what]} were at first")
        # Thirds of the time under load after the warm-up, so that a slope isn't one odd sample.
        under = [row for row in self.samples if first["seconds"] < row["seconds"] < last["seconds"] - REST and not row["note"]]
        thirds = [under[i * len(under) // 3 : (i + 1) * len(under) // 3] for i in range(3)]
        for what in ("rss_mb", "anon_mb", "size_mb", "threads", "clients", "egress", "files", "logs", "records", "log_mb"):
            print(f"{what:8} by thirds: {', '.join(f'{sum(row[what] for row in third) / max(1, len(third)):.1f}' for third in thirds)}; most {max(row[what] for row in under):.1f}")
        self.load.waits.show()
        print("by sixths of the time, on average:")
        length = self.args.minutes * 60 / WINDOWS
        for what, value in (
            ("answers a second", lambda rows: (rows[-1]["answers"] - rows[0]["answers"]) / (rows[-1]["seconds"] - rows[0]["seconds"])),
            ("ms of CPU for an answer", lambda rows: 1000 * (rows[-1]["cpu_s"] - rows[0]["cpu_s"]) / (rows[-1]["answers"] - rows[0]["answers"])),
            ("MB, its own pages", lambda rows: sum(row["anon_mb"] for row in rows) / len(rows)),
            ("the machine's load", lambda rows: sum(row["load"] for row in rows) / len(rows)),
            ("% of the time, one waited", lambda rows: sum(row["waiting"] for row in rows) / len(rows)),
        ):  # fmt: skip
            parts = [[row for row in self.samples if i * length <= row["seconds"] < (i + 1) * length and not row["note"]] for i in range(WINDOWS)]
            print(f"  {what:28}{''.join(f'{value(rows):19.2f}' if len(rows) > 1 else ' ' * 19 for rows in parts)}")
        print(f"at rest: {first['rss_mb']:.0f} MB after the warm-up, {last['rss_mb']:.0f} MB at the end, {again['rss_mb']:.0f} MB after a start on the same data")
        if self.report.stalls:
            lates = [late for _, late in self.report.stalls]
            print(f"the machine stood still {len(lates)} times, for {max(lates):.1f} s at most. Within 2 minutes of that: {dict(self.report.excused) or 'nothing wrong'}")
        print("BAD: " + ", ".join(f"{count} {kind}" for kind, count in self.report.all.items()) if self.report.all else "nothing was wrong")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--minutes", type=float, default=60)
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--clients", type=int, default=24)
    parser.add_argument("--pace", type=float, default=0.1, help="seconds that a client waits before each request, on average")
    parser.add_argument("--no-oauth", action="store_true", help="as in crash.py")
    parser.add_argument("--no-replays", action="store_true", help="no consumer begins with the oldest event. There are more of them to read with each minute, so those that do make the load dearer")
    parser.add_argument("--again", type=float, default=0, metavar="MINUTES", help="the same load for so long after the last start on the same data")
    parser.add_argument("--env", type=lambda text: text.split("=", 1), action="append", default=[], metavar="NAME=VALUE", help="what the server finds besides, such as MALLOC_ARENA_MAX=2")
    parser.add_argument("--visitors", action="store_true")
    parser.add_argument("--visits", type=float, default=100, help="requests a second with --visitors")
    parser.add_argument("--binary", default=str(RIG / "target/debug/diamondback"))
    soak = Soak(parser.parse_args())
    asyncio.run(soak.run())
    sys.exit(bool(soak.report.all))


main()
