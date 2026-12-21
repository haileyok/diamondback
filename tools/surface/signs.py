#!/usr/bin/env python3
"""How honest people sign in while strangers send wrong passwords, with the real program and the real store.

    tools/rig/build.py --real store build --release
    tools/surface/signs.py [--binary PROGRAM] [--rows 16x4,60x8,100x4+real] [--seconds 20]

`16x4` is 16 addresses with four sign-ins at a time each: the next one as soon as the last is refused, a new connection for each, and no name twice, so no
limit for a name is reached. After a `+`: `net`, all addresses are in one IPv6 network of 48 bits. `real`, the names are those of accounts that there are.
`fresh`, each sign-in comes from an address that nobody has had before, which is what a large botnet can do.

Beside them there are honest ones, two at a time of each kind, with the right password and a second's pause. `new` come from another network each time, and
`known` from the one where they have signed in before. It says how many went through, and how long those took. An answer to a sign-in never comes sooner than
after 0.35 s. DESIGN.md of crates/server, "The lanes", has what came out.

The exit status is 1 if one of the `known` was refused, whatever the strangers did: there are places that only those get, and they have half of the turns. It takes
a hash of more than a second to make one of them wait too long. In `0x0`, where nobody else is there, the `new` ones have to get in too. In all other rows it
only says how many of those did, as it's right to refuse some of them where there are more strangers than places.

deploy/load-sign-ins measures the same in the whole sandbox, with its memory and what others notice. This one takes two minutes and one program, so it's for
whoever changes the lanes. With a program of Rattle's compiler it goes into the box (tools/rig/box.sh) with a copy of rows.py and crash/ beside it. Nothing
leaves the machine: it listens on loopback, and the way out is a listener here.
"""

import argparse
import asyncio
import collections
import itertools
import json
import os
import pathlib
import random
import shutil
import statistics
import sys
import time
import types

sys.path.append(str(pathlib.Path(__file__).resolve().parents[1] / "rig"))

import rows  # noqa: E402  It says where paths.py is
import paths  # noqa: E402

RIG = pathlib.Path(os.environ.get("RIG", paths.WORK / "rig/build"))
SIGN_IN = "/xrpc/com.atproto.server.createSession"
# Half of them for `new` and half for `known`. A password is good for 200 sign-ins an hour, and an address may try a name 30 times in 5 minutes. With so many
# nobody comes near that, in nine rows of 20 seconds.
ACCOUNTS = 48
PASSWORD = "a password"


class Signs:
    def __init__(self, args):
        self.args = args
        self.numbers = itertools.count(1)
        # So that each account has as many turns as the others.
        self.turns = {kind: itertools.count() for kind in ("new", "known")}
        self.wrong = []
        self.accounts = []

    async def sign_in(self, address, name, password):
        begun = time.monotonic()
        body = json.dumps({"identifier": name, "password": password}).encode()
        status, _, _ = await rows.ask(self.server.port, address, SIGN_IN, body)
        return status, time.monotonic() - begun

    def home(self, number):
        return f"203.0.200.{number + 1}"

    def elsewhere(self):
        """In a network where nobody has ever signed in."""
        number = next(self.numbers)
        return f"203.{number // 250 % 250 + 1}.{number % 250}.1"

    def stranger(self, number, how):
        """The address of one of them."""
        if "net" in how:
            return f"2001:db8:1:{number + 1:x}::1"
        if "fresh" in how:
            number = next(self.numbers)
        return f"198.{18 + number // 62500 % 2}.{number // 250 % 250}.{number % 250 + 1}"

    async def flood(self, number, how, until, answers):
        while time.monotonic() < until:
            name = random.choice(self.accounts)["handle"] if "real" in how else f"nobody{next(self.numbers)}.pds.test"
            status, _ = await self.sign_in(self.stranger(number, how), name, "no")
            answers[status] += 1

    async def honest(self, kind, delay, until, seen):
        await asyncio.sleep(delay)
        while time.monotonic() < until:
            number = next(self.turns[kind]) % (ACCOUNTS // 2) + (ACCOUNTS // 2 if kind == "known" else 0)
            address = self.home(number) if kind == "known" else self.elsewhere()
            seen[kind].append(await self.sign_in(address, self.accounts[number]["handle"], PASSWORD))
            await asyncio.sleep(1)

    async def row(self, row):
        what, *how = row.split("+")
        addresses, each = map(int, what.split("x"))
        answers, seen = collections.Counter(), collections.defaultdict(list)
        begun = time.monotonic()
        until = begun + self.args.seconds
        floods = [self.flood(number, how, until, answers) for number in range(addresses) for _ in range(each)]
        await asyncio.gather(*floods, *(self.honest(kind, delay, until, seen) for kind in ("new", "known") for delay in (1, 1.5)))
        rate = answers.total() / (time.monotonic() - begun)
        print(f"{row}: strangers {dict(answers.most_common())}, {rate:.0f} a second", flush=True)
        for kind in ("new", "known"):
            found = seen[kind]
            took = [time for status, time in found if status == 200]
            others = dict(collections.Counter(status for status, _ in found if status != 200))
            times = f", {statistics.median(took):.2f} s in the median, {max(took):.2f} s at the most" if took else ""
            print(f"    {kind}: {len(took)} of {len(found)} went through{times}{f', the others got {others}' if others else ''}", flush=True)
            if (others or not found) and (kind == "known" or not addresses):
                self.wrong.append(f"{row}: {len(took)} of {len(found)} {kind} ones went through")

    async def run(self):
        helper = rows.Rows(types.SimpleNamespace(rows="writes"))
        shutil.rmtree(rows.SCRATCH, ignore_errors=True)
        rows.SCRATCH.mkdir(parents=True)
        proxy = await rows.World(random.Random(1)).start()
        self.server = helper.server = rows.Server(self.args.binary, rows.SCRATCH, rows.free_port(), proxy)
        self.server.environment |= {
            "DIAMONDBACK_LOOPS": "2",
            "DIAMONDBACK_INVITE_REQUIRED": "true",
            "DIAMONDBACK_RATE_LIMITS": "true",
            "DIAMONDBACK_PLC_WRITES": "true",
            "DIAMONDBACK_CLIENT_CONNECTIONS": "40",
        }
        try:
            assert await self.server.start() is not None, self.server.log.read_text()
            self.accounts = [await helper.account() for _ in range(ACCOUNTS)]
            for number in range(ACCOUNTS // 2, ACCOUNTS):
                status, _ = await self.sign_in(self.home(number), self.accounts[number]["handle"], PASSWORD)
                assert status == 200, status
            for row in self.args.rows.split(","):
                await self.row(row)
                await asyncio.sleep(2)
        finally:
            self.server.signal(9)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", default=str(RIG / "target/release/diamondback"))
    parser.add_argument("--rows", default="0x0,12x4,16x4,24x4,60x8,100x4,60x8+net,60x8+real,60x8+fresh")
    parser.add_argument("--seconds", type=float, default=20)
    signs = Signs(parser.parse_args())
    asyncio.run(signs.run())
    print("\n".join(["", "WRONG:", *signs.wrong]) if signs.wrong else "\nevery known one went through")
    sys.exit(bool(signs.wrong))


main()
