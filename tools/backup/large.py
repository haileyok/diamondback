#!/usr/bin/env python3
"""A server with 1,000,000 records and 5,000 blobs: what the first backup of it costs, what others notice, and how long a restore takes.

    tools/backup/large.py --binary FILE [--accounts 100] [--records 10000] [--blobs 5000] [--store URL --keys A:S:R --egress PROGRAM]

It fills a server without a backup, which stays in $TMPDIR/backup-large/full for the next run (--again fills it anew). Then, each time on a copy of that:

- a client writes and reads for some seconds without a backup, and then with one that is whole: CPU time for 1,000 writes, times of answers, and the bytes that were sent for each byte of the log
- the backup is turned on, and the same client goes on while the first one is made: how long that takes, the most memory, and the times of answers
- check-backup and restore: time and memory. The restored server has to have the same head for each account.
"""

import argparse
import asyncio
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

HERE = pathlib.Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent / "rig/crash"), str(HERE.parent)]

import paths  # noqa: E402
from data import decode, read_car  # noqa: E402
from movers import NOTE, Shape  # noqa: E402
from server import Server, free_port  # noqa: E402
from wire import Client, World  # noqa: E402

FOLDER = pathlib.Path(os.environ.get("TMPDIR", paths.WORK / "tmp")) / "backup-large"
TICKS = os.sysconf("SC_CLK_TCK")


def used(pid):
    """CPU seconds of a process so far, and the most memory that it had, in MB."""
    fields = pathlib.Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    peak = re.search(r"VmHWM:\s+(\d+)", pathlib.Path(f"/proc/{pid}/status").read_text())[1]
    return (int(fields[11]) + int(fields[12])) / TICKS, int(peak) / 1024


def forget_peak(pid):
    pathlib.Path(f"/proc/{pid}/clear_refs").write_text("5")


def spread(times):
    times = sorted(times)
    return " ".join(f"{times[min(len(times) - 1, int(len(times) * part))] * 1000:.1f}" for part in (0.5, 0.99, 1)) + " ms"


class Large:
    def __init__(self, args):
        self.args, self.port, self.first = args, free_port(), None
        self.key = secrets.token_hex(32)

    def server(self, data, backup):
        folder = FOLDER / data
        folder.mkdir(parents=True, exist_ok=True)
        server = Server(self.args.binary, folder, self.port, self.egress, more=self.settings() if backup else {})
        secret = FOLDER / "secrets"
        names = ("ADMIN_PASSWORD", "SESSION_SECRET", "ROTATION_KEY")
        if secret.exists():
            server.environment |= dict(line.split("=", 1) for line in secret.read_text().splitlines())
        else:
            secret.write_text("".join(f"DIAMONDBACK_{name}={server.environment[f'DIAMONDBACK_{name}']}\n" for name in names))
        self.first = self.first or server
        return server

    def settings(self):
        if self.args.store:
            access, secret, region = self.args.keys.split(":")
            target = {"BUCKET": self.args.store, "ACCESS_KEY": access, "SECRET_KEY": secret, "REGION": region, "PREFIX": f"large-{self.key[:8]}"}
        else:
            target = {"FOLDER": FOLDER / "target"}
        return {f"DIAMONDBACK_BACKUP_{name}": str(value) for name, value in (target | {"KEY": self.key}).items()}

    async def fill(self):
        args, dice = self.args, random.Random(1)
        shutil.rmtree(FOLDER, ignore_errors=True)
        FOLDER.mkdir(parents=True)
        server = self.server("full", False)
        await server.start()
        began = time.monotonic()
        words = [dice.randbytes(3).hex() for _ in range(5000)]
        shapes = [
            Shape(f"{number}", {f"{NOTE}/{key:07}": {"$type": NOTE, "n": key, "text": " ".join(dice.choices(words, k=25)), "createdAt": "2026-01-01T00:00:00.000Z"} for key in range(args.records)})
            for number in range(min(10, args.accounts))
        ]
        print(f"made {len(shapes)} repositories of {len(shapes[0].blocks) >> 20} MB in {time.monotonic() - began:.0f} s", flush=True)
        client = Client(self.port, "10.4.0.1")
        self.accounts = []
        for number in range(args.accounts):
            answer = (await client.post("com.atproto.server.createAccount", {"handle": f"user{number}.pds.test", "email": f"user{number}@mail.test", "password": "a password"})).json()
            self.accounts.append((answer["did"], answer["accessJwt"]))
            answer = await client.ask("POST", "/xrpc/com.atproto.repo.importRepo", shapes[number % len(shapes)].file(answer["did"]), answer["accessJwt"], "application/vnd.ipld.car")
            if answer.status != 200:
                raise SystemExit(f"no import: {answer.status} {answer.error}")

        async def upload(which):
            client = Client(self.port, f"10.4.1.{which}")
            for number in range(which, args.blobs, 8):
                did, token = self.accounts[number % len(self.accounts)]
                blob = b"\x89PNG\r\n\x1a\n" + dice.randbytes(dice.randrange(20_000, 200_000))
                cid = (await client.ask("POST", "/xrpc/com.atproto.repo.uploadBlob", blob, token, "image/png")).json()["blob"]
                record = {"$type": NOTE, "picture": cid}
                answer = await client.post("com.atproto.repo.createRecord", {"repo": did, "collection": NOTE, "record": record, "validate": False}, token)
                if answer.status != 200:
                    raise SystemExit(f"no record: {answer.status} {answer.error}")

        await asyncio.gather(*(upload(which) for which in range(8)))
        (FOLDER / "accounts").write_text("".join(f"{did} {token}\n" for did, token in self.accounts))
        server.signal(signal.SIGTERM)
        await server.end()
        print(f"filled in {time.monotonic() - began:.0f} s", flush=True)

    async def use(self, server, until, clients=4):
        """Clients that write and read. Gives how many writes there were and how long the answers took."""
        writes, reads = [], []

        async def one(which):
            client = Client(self.port, f"10.4.2.{which}")
            number = 0
            while not until():
                did, token = self.accounts[(which * 7 + number) % len(self.accounts)]
                began = time.monotonic()
                answer = await client.post("com.atproto.repo.createRecord", {"repo": did, "collection": NOTE, "record": {"$type": NOTE, "text": "x" * 200, "n": number}, "validate": False}, token)
                writes.append(time.monotonic() - began)
                if answer.status != 200:
                    raise SystemExit(f"no record: {answer.status} {answer.error}")
                began = time.monotonic()
                await client.get("com.atproto.repo.getRecord", repo=did, collection=NOTE, rkey=f"{number * 37 % self.args.records:07}")
                reads.append(time.monotonic() - began)
                number += 1

        await asyncio.gather(*(one(which) for which in range(clients)))
        return writes, reads

    async def report(self, client):
        return (await client.ask("GET", "/operator/backup", token="Basic " + self.first_admin())).json()

    def first_admin(self):
        import base64

        return base64.b64encode(f"admin:{self.first.environment['DIAMONDBACK_ADMIN_PASSWORD']}".encode()).decode()

    def copy(self, name):
        shutil.rmtree(FOLDER / name, ignore_errors=True)
        subprocess.run(["cp", "-a", "--reflink=auto", FOLDER / "full", FOLDER / name], check=True)

    async def steady(self, server, what, status=None):
        """Some seconds of writes, and their cost."""
        pid = server.process.pid
        before = await status() if status else None
        cpu, _ = used(pid)
        end = time.monotonic() + self.args.seconds
        writes, reads = await self.use(server, lambda: time.monotonic() > end)
        if status:
            await asyncio.sleep(1.5)
        after = await status() if status else None
        spent = used(pid)[0] - cpu
        line = f"{what}: {len(writes)} writes and as many reads, {spent / len(writes) * 1000:.3f} s of CPU for 1,000; a write took {spread(writes)}, a read {spread(reads)}"
        if status:
            line += f"; {(after['bytesSent'] - before['bytesSent']) / (after['bytesLogged'] - before['bytesLogged']):.2f} bytes sent for each byte of log, in {after['objectsSent'] - before['objectsSent']} objects"
        print(line, flush=True)

    async def run(self):
        args = self.args
        world = World(random.Random(1))
        if args.store:
            from kills import Outside

            world = Outside(random.Random(1))
            world.store, world.egress = args.store, free_port()
        self.egress = await world.start()
        if args.again or not (FOLDER / "accounts").exists():
            await self.fill()
        self.accounts = [tuple(line.split()) for line in (FOLDER / "accounts").read_text().splitlines()]
        if args.store:
            proxy = await asyncio.create_subprocess_exec(args.egress, "-listen", f"127.0.0.1:{world.egress}", env={"EGRESS_STORAGE_URL": args.store}, stderr=subprocess.DEVNULL)
        shutil.rmtree(FOLDER / "target", ignore_errors=True)
        (FOLDER / "target").mkdir()
        size = int(subprocess.run(["du", "-sm", FOLDER / "full"], capture_output=True, text=True).stdout.split()[0])
        print(f"{args.binary.name}: {len(self.accounts)} accounts, {args.records * len(self.accounts):,} records, {args.blobs:,} blobs, {size} MB on the disk", flush=True)
        client = Client(self.port, "10.4.0.9")

        self.copy("work")
        server = self.server("work", False)
        await server.start()
        await self.steady(server, "without a backup")
        print(f"  the most memory: {used(server.process.pid)[1]:.0f} MB", flush=True)
        server.signal(signal.SIGTERM)
        await server.end()
        client.close()

        server = self.server("work", True)
        print(f"started in {await server.start():.2f} s", flush=True)
        pid = server.process.pid
        forget_peak(pid)
        cpu, began, state = used(pid)[0], time.monotonic(), {}

        async def watch():
            while not state.get("is_whole"):
                backup = (await self.report(client))["backups"][0]
                state["is_whole"] = backup["state"] == "well"
                state["last"] = backup
                await asyncio.sleep(0.1)

        watching = asyncio.create_task(watch())
        writes, reads = await self.use(server, lambda: state.get("is_whole"))
        await watching
        took, (now, peak) = time.monotonic() - began, used(pid)
        last = state["last"]
        print(f"the first backup: {took:.1f} s, {last['bytesSent'] >> 20} MB in {last['objectsSent']} objects, {now - cpu:.1f} s of CPU with {len(writes)} writes and reads beside it, {peak:.0f} MB of memory at the most; a write took {spread(writes)}, a read {spread(reads)}", flush=True)

        async def status():
            return (await self.report(client))["backups"][0]

        await self.steady(server, "with a backup", status)
        await self.steady(server, "and once more", status)

        async def root_of(did):
            """The root of its tree. The commit isn't the same for long, as a restored server signs a new one."""
            cid = (await client.get("com.atproto.sync.getLatestCommit", did=did)).json().get("cid")
            if cid is None:
                return None
            _, blocks = read_car((await client.get("com.atproto.sync.getBlocks", did=did, cids=cid)).body)
            return decode(next(iter(blocks.values())))["data"]

        roots = {did: await root_of(did) for did, _ in self.accounts}
        while (await status())["bytesAtRisk"]:
            await asyncio.sleep(0.1)
        server.signal(signal.SIGKILL)
        await server.end()

        environment = self.settings() | {"DIAMONDBACK_EGRESS": f"127.0.0.1:{self.egress}"} | {name: value for name, value in self.first.environment.items() if name.endswith(("ROTATION_KEY", "SESSION_SECRET"))}
        shutil.rmtree(FOLDER / "back", ignore_errors=True)
        (FOLDER / "back").mkdir()
        # The last does what the first start of a restored server does.
        for words in (["check-backup"], ["restore", "--no-wait", str(FOLDER / "back/data")], ["renumber", "--old-has-ended", str(FOLDER / "back/data")]):
            began = time.monotonic()
            process = await asyncio.create_subprocess_exec("/usr/bin/time", "-f", "%e s, %U s user, %S s system, %M KB", args.binary, *words, env=environment, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            said = (await process.communicate())[0].decode().strip().splitlines()
            print(f"{words[0]}: {said[-1]}")
            for line in said:
                if re.search("MISSING|LACKS|DAMAGED|CAN'T|NEEDS|it took|needs ", line):
                    print(f"  {line}")
        client.close()
        server = self.server("back", False)
        await server.start()
        wrong = [did for did, root in roots.items() if await root_of(did) != root]
        print(f"{len(roots) - len(wrong)} of {len(roots)} accounts have the same records")
        server.signal(signal.SIGKILL)
        await server.end()
        if args.store:
            proxy.terminate()
        sys.exit(1 if wrong else 0)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=pathlib.Path, required=True)
    parser.add_argument("--accounts", type=int, default=100)
    parser.add_argument("--records", type=int, default=10_000, help="of each account")
    parser.add_argument("--blobs", type=int, default=5000)
    parser.add_argument("--seconds", type=float, default=15)
    parser.add_argument("--again", action="store_true")
    parser.add_argument("--store")
    parser.add_argument("--keys", default="key:secret:us-east-1")
    parser.add_argument("--egress")
    asyncio.run(Large(parser.parse_args()).run())


main()
