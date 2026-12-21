#!/usr/bin/env python3
"""Whether the networks from which people have signed in, the rows `j/`, outlive an older program that knows nothing of them.

    tools/rig/known.py OLD NEW [--at-once 480] [--kill]

The newer one runs first and gets to know where the owners of some accounts sign in from. Then the older one runs on the data, and each kind of account is treated in another way. Then
the newer one runs again, with so many strangers at a time who sign in with wrong passwords, each from an address that nobody has had. Whoever is known goes before them, and all others need luck. So
each kind of account signs in once, and it says how many got through at that first try. Then all those that did try again, as they are known now.

With NEW as OLD too, it's the control: whatever is done "there" is noted then, so all kinds but the last have to get through.
"""

import argparse
import asyncio
import collections
import itertools
import json
import signal
import sys
import time

import rows
from ends import Site

EACH = 12
SIGN_IN = "/xrpc/com.atproto.server.createSession"
# What happens to each kind while the older program runs, and whether its owner is known after that if that program notes nothing.
KINDS = {
    "left alone": True,
    "signs in there, from the same network": True,
    "writes there": True,
    "refreshes its session there": True,
    "signs in there, and then from that other network": False,
    "gets a new password there": False,
    "signs up there": False,
    "signs in from a network where it never was": False,
}


class Known:
    def __init__(self, args):
        self.args = args
        self.numbers = itertools.count()
        self.site = Site("known", args.new)
        self.kinds = {}

    def home(self, account, number=7):
        """An address of the 256 where its owner lives."""
        return f"203.{account.home // 250}.{account.home % 250}.{number}"

    def elsewhere(self, account, number=7):
        return f"204.{account.home // 250}.{account.home % 250}.{number}"

    async def sign_in(self, address, name, password):
        begun = time.monotonic()
        status, _, _ = await rows.ask(self.site.port, address, SIGN_IN, json.dumps({"identifier": name, "password": password}).encode())
        return status, time.monotonic() - begun

    async def enter(self, account, address):
        status, _ = await self.sign_in(address, account.handle, account.password)
        if status != 200:
            self.site.wrong(f"{account.name} signs in while nobody else does, and gets {status}")

    async def ask(self, method, body, account, token=None):
        client = self.site.client()
        client.address = self.home(account)
        answer = await client.post(f"com.atproto.server.{method}", body, token)
        client.close()
        if answer.status != 200:
            self.site.wrong(f"{method} for {account.name} says {answer.status} {answer.error}")
        return answer

    async def change(self, turn, binary):
        self.site.server.signal(signal.SIGKILL if self.args.kill else signal.SIGTERM)
        await self.site.server.end()
        self.site.server.binary = binary
        print(f"{turn}: started in {await self.site.start():.2f} s", flush=True)

    async def older(self):
        kinds = self.kinds
        for account in kinds["signs in there, from the same network"]:
            await self.enter(account, self.home(account, 9))
        for account in kinds["signs in there, and then from that other network"]:
            await self.enter(account, self.elsewhere(account))
        for account in kinds["refreshes its session there"]:
            await self.ask("refreshSession", None, account, account.sessions[0].refresh)
        for account in kinds["gets a new password there"]:
            await self.ask("requestPasswordReset", {"email": account.email}, account)
            for _ in range(200):
                if account.email in self.site.world.resets:
                    break
                await asyncio.sleep(0.05)
            account.password += ", another one"
            await self.ask("resetPassword", {"token": self.site.world.resets[account.email], "password": account.password}, account)
        # Enough that its log goes on in other segments, and that what it knows goes into files again.
        written = collections.Counter()

        async def write(account):
            client = self.site.client()
            for _ in range(self.args.records):
                written[await self.site.create(account, client, "x" * 500_000)] += 1
            client.close()

        await asyncio.gather(*(write(account) for account in kinds["writes there"]))
        print(f"  it wrote {dict(written)} records of 500 kB")
        for account in kinds["signs up there"]:
            await self.sign_up(account)

    async def sign_up(self, account):
        answer = await self.ask("createAccount", {"handle": account.handle, "email": account.email, "password": account.password}, account)
        account.did = answer.json()["did"]

    async def flood(self, answers):
        while True:
            number = next(self.numbers)
            status, _ = await self.sign_in(f"198.{18 + number // 62500 % 2}.{number // 250 % 250}.{number % 250 + 1}", f"nobody{number}.pds.test", "no")
            answers[status] += 1

    async def look(self, kinds):
        """Each account signs in once, two at a time of each kind."""
        answers = collections.Counter()
        strangers = [asyncio.create_task(self.flood(answers)) for _ in range(self.args.at_once)]
        await asyncio.sleep(3)
        begun, found = time.monotonic(), {kind: [] for kind in kinds}

        async def some(kind, accounts):
            for account, address in accounts:
                found[kind].append((account, address, *await self.sign_in(address, account.handle, account.password)))
                await asyncio.sleep(0.5)

        await asyncio.gather(*(some(kind, accounts[half::2]) for kind, accounts in kinds.items() for half in range(2)))
        took = time.monotonic() - begun
        for stranger in strangers:
            stranger.cancel()
        await asyncio.gather(*strangers, return_exceptions=True)
        print(f"  {self.args.at_once} strangers at a time for {took:.0f} s: {dict(answers.most_common())}")
        for kind, tries in found.items():
            through = [each[3] for each in tries if each[2] == 200]
            others = dict(collections.Counter(each[2] for each in tries if each[2] != 200))
            longest = f" (at most {max(through):.1f} s)" if through else ""
            print(f"  {len(through):3} of {len(tries)} got through: {kind}{longest}{f', others {others}' if others else ''}", flush=True)
        return found

    async def main(self):
        site, args = self.site, self.args
        await site.begin(EACH * (len(KINDS) - 1), DIAMONDBACK_RATE_LIMITS="true", DIAMONDBACK_LOOPS="2")
        accounts = iter(site.accounts)
        for number, kind in enumerate(KINDS):
            if kind != "signs up there":
                self.kinds[kind] = [next(accounts) for _ in range(EACH)]
            else:
                self.kinds[kind] = [type(site.accounts[0])(f"late{number}", number) for number in range(EACH)]
        for number, account in enumerate(account for kind in self.kinds.values() for account in kind):
            account.home = number + 1
        try:
            for kind, theirs in self.kinds.items():
                if kind != "signs up there":
                    for account in theirs:
                        await self.enter(account, self.home(account))
            await self.change("the older one", args.old)
            await self.older()
            await self.change("the newer one again", args.new)
            tries = {
                kind: [(account, self.elsewhere(account) if kind.startswith(("signs in there, and", "signs in from")) else self.home(account, 11)) for account in theirs]
                for kind, theirs in self.kinds.items()
            }
            found = await self.look(tries)
            is_control = args.old == args.new
            strangers = []
            for kind, is_known in KINDS.items():
                through = sum(each[2] == 200 for each in found[kind])
                if is_known or is_control and not kind.startswith("signs in from"):
                    if through < EACH:
                        site.wrong(f"{EACH - through} known ones didn't get through: {kind}")
                else:
                    strangers += [each[2] == 200 for each in found[kind]]
            print(f"  {sum(strangers)} of {len(strangers)} who aren't known got through")
            if sum(strangers) * 2 > len(strangers):
                site.wrong("so many got through that this says nothing of the others")
            await self.change("the newer one, a third time", args.new)
            again = {kind: [each[:2] for each in tries if each[2] == 200] for kind, tries in found.items()}
            print("  whoever got through tries again")
            for kind, tries in (await self.look({kind: tries for kind, tries in again.items() if tries})).items():
                if missing := sum(each[2] != 200 for each in tries):
                    site.wrong(f"{missing} didn't get through the second time: {kind}")
        finally:
            site.server.signal(signal.SIGKILL)
        print(f"BAD: {len(site.bad)}" if site.bad else "nothing was wrong")
        return bool(site.bad)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("old")
    parser.add_argument("new")
    parser.add_argument("--at-once", type=int, default=480, help="how many strangers sign in at a time")
    parser.add_argument("--records", type=int, default=12, help="how many of 500 kB each of the accounts writes that write there")
    parser.add_argument("--kill", action="store_true", help="end each program with a SIGKILL instead of a SIGTERM")
    sys.exit(asyncio.run(Known(parser.parse_args()).main()))


main()
