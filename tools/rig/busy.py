#!/usr/bin/env python3
"""Whether anybody who behaves ever hits one of our limits: a day of the busiest honest uses that we could think of, with the real program and the real store.

    tools/rig/build.py --real store build
    tools/rig/busy.py [--binary FILE] [USE...]

Each use has an account of its own, and a server whose clock goes ahead to the next request, so that a day takes seconds. If the day passes, the same is done twice
as often, and so on until there is a 429. So what is said of each is how many times as often it could be, and which limit is the first to say no. Uses that have
so much to do and no day to do it in (`deletes`, `list`, `pictures`) wait for as long as a 429 tells them to, and what is said is how long all of it takes.

    bot         posts once a minute, and signs in each time, always from the same address
    cloud       the same from another address each time, as a program that somebody's cloud runs
    renews      posts once a minute, and renews its session each time instead of signing in
    likes       a tool that likes and unlikes something every 30 seconds, around the clock
    person      Bluesky's app: 60 starts, 200 likes, 60 posts of which half have a picture, 50 follows, and 60 changes of the preferences, in 16 hours
    photos      posts four pictures every ten minutes
    videos      25 videos, which a video service uploads with a token of its own, each with a picture and a post
    programs    ten programs with an app password each, each of which signs in and posts every ten minutes, from the same address
    deletes     somebody deletes 10,000 old posts, one by one
    list        somebody puts 3,000 accounts into a list
    pictures    somebody moves here with a repository of 30 MB and 3,000 pictures
"""

import argparse
import asyncio
import collections
import pathlib
import subprocess
import sys

from ends import HERE, RIG, Site
from fill import MB, NOTE, Writer, set_ahead, used

from accounts import Account, Session  # noqa: E402
from data import CBOR, cid_of, encode  # noqa: E402
from wire import Client, NoAnswer  # noqa: E402

DAY = 24 * 3600
# What the reference has too.
THEIRS = {"3000;w=300", "30;w=300", "300;w=86400", "5000;w=3600", "35000;w=86400", "1000;w=86400"}
VIEW = "did:web:view.test#bsky_appview"


class Over(Exception):
    pass


class Somebody:
    """An account and its owner."""

    def __init__(self, busy, account):
        self.busy, self.account = busy, account
        self.home = busy.site.client()
        self.renewed, self.count = 0, 0
        self.apps = []
        # An upload that no record names yet.
        self.left = None
        self.done = collections.Counter()

    async def post(self, method, body=None, token="", client=None, **more):
        """The answer's JSON. Whoever hears a 429 is over."""
        self.count += 1
        name, token = method[1:] if method[0] == "." else f"com.atproto.{method}", self.account.token if token == "" else token
        for tries in range(50):
            try:
                answer = await (client or self.home).post(name, body, token, **more)
                if answer.status != 503:
                    break
                # Only as we don't wait between the sign-ins of one address: there is no more room for it among the hashes.
                await asyncio.sleep(0.1)
            except NoAnswer:
                # The clock went ahead between the connection and the request, and so the client was too slow.
                if tries > 4:
                    raise
            except ConnectionError:
                sys.exit(f"the server has ended with {self.busy.site.server.process.returncode}")
        if answer.status == 429:
            raise Over(method, answer.headers["ratelimit-policy"], int(answer.headers["retry-after"]))
        if answer.status != 200:
            sys.exit(f"{method}: {answer.status} {answer.error}")
        self.done[method] += 1
        return answer.json() if answer.body else {}

    async def renew(self):
        session = self.account.sessions[0]
        self.account.sessions[0] = Session(await self.post("server.refreshSession", token=session.refresh))

    async def create(self, collection=NOTE, client=None, token="", **record):
        return await self.post("repo.createRecord", {"repo": self.account.did, "collection": collection, "record": {"$type": collection} | record}, client=client, token=token)

    async def delete(self, uri):
        await self.post("repo.deleteRecord", {"repo": self.account.did, "collection": uri.split("/")[3], "rkey": uri.split("/")[4]})

    async def upload(self, size, token=""):
        blob = b"rig " + self.busy.site.random.randbytes(size - 4)
        return (await self.post("repo.uploadBlob", blob, token=token, kind="application/octet-stream"))["blob"]

    # ---- What each use does at a time

    async def bot(self, client=None):
        # Four of them come at once here.
        client = client or Client(self.busy.site.port, self.home.address)
        session = await self.post("server.createSession", {"identifier": self.account.handle, "password": self.account.password}, token=None, client=client)
        await self.create(text=str(self.count), client=client, token=session["accessJwt"])
        client.close()

    async def cloud(self):
        await self.bot(self.busy.site.client())

    async def renews(self):
        await self.renew()
        await self.create(text=str(self.count))

    async def likes(self):
        await self.delete((await self.create("com.example.like", subject=str(self.count)))["uri"])

    async def start(self):
        await self.renew()

    async def like(self):
        await self.create("com.example.like", subject=str(self.count))

    async def follow(self):
        await self.create("com.example.follow", subject=str(self.count))

    async def write(self):
        more = {"picture": await self.upload(2000)} if self.count % 2 else {}
        await self.create(text=str(self.count), **more)

    async def prefer(self):
        await self.post(".app.bsky.actor.putPreferences", {"preferences": [{"$type": "app.bsky.actor.defs#x", "x": self.count}]})

    async def photos(self):
        await self.create(pictures=[await self.upload(2000) for _ in range(4)])

    async def videos(self):
        # It works for an hour, and the service would ask for one for each.
        token = (await self.busy.site.client().get("com.atproto.server.getServiceAuth", self.account.token, aud="did:web:pds.test", lxm="com.atproto.repo.uploadBlob")).json()["token"]
        await self.create(video=await self.upload(2000, token=token), picture=await self.upload(2000))

    async def programs(self):
        if len(self.apps) < 10:
            self.apps.append((await self.post("server.createAppPassword", {"name": f"app {len(self.apps)}"}))["password"])
        password = self.apps[self.done["server.createSession"] % len(self.apps)]
        session = await self.post("server.createSession", {"identifier": self.account.handle, "password": password}, token=None)
        await self.create(text=str(self.count), token=session["accessJwt"])


def often(what, times, hours=24):
    """The times of a day at which this is done, so many times in so many hours."""
    return [(number * hours * 3600 / times, what) for number in range(int(times))]


USES = {
    "bot": lambda factor: often("bot", 1440 * factor),
    "cloud": lambda factor: often("cloud", 1440 * factor),
    "renews": lambda factor: often("renews", 1440 * factor),
    "likes": lambda factor: often("likes", 2880 * factor),
    "person": lambda factor: [it for what, times in [("start", 60), ("like", 200), ("follow", 50), ("write", 60), ("prefer", 60)] for it in often(what, times * factor, 16)],
    "photos": lambda factor: often("photos", 144 * factor),
    "videos": lambda factor: often("videos", 25 * factor),
    "programs": lambda factor: often("programs", 1440 * factor),
}


class Busy:
    def __init__(self, name, binary):
        self.name, self.site, self.at, self.number = name, Site(f"busy-{name}", binary), 0, 0
        self.ahead, self.library = self.site.folder / "ahead", self.site.folder / "ahead.so"

    async def begin(self):
        self.clock(0)
        subprocess.run(["cc", "-shared", "-fPIC", "-O1", "-o", self.library, HERE / "crash/ahead.c", "-ldl"], check=True)
        more = {"DIAMONDBACK_RATE_LIMITS": "true", "DIAMONDBACK_APPVIEW": VIEW, "DIAMONDBACK_ACCOUNT_BLOBS": "2000000000"}
        await self.site.begin(0, **more, LD_PRELOAD=str(self.library), CLOCK_AHEAD=str(self.ahead))

    def clock(self, at):
        set_ahead(self.ahead, at)

    async def somebody(self):
        """Somebody new, two days after all that was before."""
        self.at += 2 * DAY
        self.clock(self.at)
        self.number += 1
        account = Account(f"user{self.number}", self.number)
        answer = await self.site.client().post("com.atproto.server.createAccount", {"handle": account.handle, "email": account.email, "password": account.password})
        account.did = answer.json()["did"]
        account.sessions.append(Session(answer.json()))
        return Somebody(self, account)

    async def day(self, factor):
        """Does it for a day, so many times as often as people do. None if all of it went well, or when it didn't and why."""
        somebody = await self.somebody()
        plan = sorted(USES[self.name](factor), key=lambda it: it[0])
        # Signing in takes a third of a second, so these don't wait for each other. With eight at once some would find no place and get a 503, which counts too.
        together = 4 if self.name in ("bot", "cloud") else 1
        for first in range(0, len(plan), together):
            at = plan[first][0]
            self.clock(self.at + at)
            # By that clock it has said nothing for a while, and the server ends it.
            somebody.home.close()
            try:
                if at - somebody.renewed > 3600:
                    somebody.renewed = at
                    await somebody.renew()
                results = await asyncio.gather(*(getattr(somebody, what)() for _, what in plan[first : first + together]), return_exceptions=True)
                for result in results:
                    if isinstance(result, Exception):
                        raise result
            except Over as over:
                return at, *over.args[:2]
        return None

    async def look(self):
        """How many times as often it could be."""
        store = self.site.folder / "data/store"
        before = used(store)
        factor, good, bad = 1, 0, None
        while factor <= 64:
            over = await self.day(factor)
            if over:
                bad = factor
                at, method, policy = over
                break
            if factor == 1:
                print(f"{self.name:9} a day takes {(used(store) - before) / MB:.1f} MB", flush=True)
            good, factor = factor, 2 * factor
        else:
            return "64 times as often is still fine"
        for _ in range(4 if good else 7):
            factor = (good + bad) / 2
            if over := await self.day(factor):
                bad = factor
                at, method, policy = over
            else:
                good = factor
        whose = "as at the reference" if policy in THEIRS else "OURS ALONE"
        verdict = f"passes. {good:.2f} times as often it still does" if good >= 1 else f"DOESN'T PASS. {good:.2f} times as often it would"
        return f"{verdict}, and {bad:.2f} times is over after {at / 3600:.1f} hours: {method}, {policy}, {whose}"

    async def patiently(self, somebody, steps):
        """All of these, one after the other, and how long that takes with a wait at each 429."""
        now, waits = 0, collections.Counter()
        for step in steps:
            while True:
                if now - somebody.renewed > 3600:
                    somebody.renewed = now
                    await somebody.renew()
                try:
                    await step()
                    break
                except Over as over:
                    method, policy, wait = over.args
                    now += wait + 1
                    self.clock(self.at + now)
                    somebody.home.close()
                    if policy != "3000;w=300":
                        waits[f"{method}, {policy}, {'as at the reference' if policy in THEIRS else 'OURS ALONE'}"] += 1
        said = "; ".join(f"{count} waits for {what}" for what, count in waits.items()) or "no waits but those for an address"
        return f"takes {now / 3600:.1f} hours: {said}"

    async def deletes(self):
        somebody = await self.somebody()
        file, keys = self.repository(somebody, 10_000, 300)
        await somebody.post("repo.importRepo", file, kind="application/vnd.ipld.car")
        return await self.patiently(somebody, [lambda key=key: somebody.delete(f"at://x/{key}") for key in keys])

    async def list(self):
        somebody = await self.somebody()
        return await self.patiently(somebody, [somebody.follow] * 3000)

    async def pictures(self):
        somebody = await self.somebody()
        file, _ = self.repository(somebody, 50_000, 400)
        print(f"    the repository has {len(file) / 1e6:.0f} MB", flush=True)
        steps = [lambda: somebody.post("repo.importRepo", file, kind="application/vnd.ipld.car")]
        # Those of somebody who moves have records already. No more than a thousand may wait for one, so here a note names each, for a few points more.
        return await self.patiently(somebody, steps + [lambda: self.picture(somebody)] * 3000)

    async def picture(self, somebody):
        # If the note has to wait, its picture is there already.
        somebody.left = somebody.left or await somebody.upload(1000)
        await somebody.create(picture=somebody.left)
        somebody.left = None

    def repository(self, somebody, count, length):
        """As an import: so many notes with so many letters each, under names like those of posts."""
        writer = Writer.__new__(Writer)
        writer.account = somebody.account
        records, blocks = [], []
        for number in range(count):
            tid = "".join("234567abcdefghijklmnopqrstuvwxyz"[(1_750_000_000_000_000 + number * 1_000_003) * 1024 >> shift & 31] for shift in range(60, -1, -5))
            block = encode({"$type": NOTE, "text": f"{number}".ljust(length, "x")})
            records.append((f"{NOTE}/{tid}", cid_of(CBOR, block)))
            blocks.append(block)
        return writer.file(records, blocks)[1], [key for key, _ in records]


async def run(name, binary):
    busy = Busy(name, binary)
    await busy.begin()
    said = await (busy.look() if name in USES else getattr(busy, name)())
    print(f"{name:9} {said}", flush=True)
    await busy.site.finish()


def main():
    names = [*USES, "deletes", "list", "pictures"]
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=pathlib.Path, default=RIG / "target/debug/diamondback")
    parser.add_argument("uses", nargs="*", metavar="USE", help=", ".join(names))
    args = parser.parse_args()
    if unknown := set(args.uses) - set(names):
        parser.error(f"no use {', '.join(unknown)}")
    for name in args.uses or names:
        asyncio.run(run(name, args.binary))


if __name__ == "__main__":
    main()
