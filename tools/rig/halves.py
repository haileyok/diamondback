#!/usr/bin/env python3
"""What becomes of accounts whose import an older program began and didn't end.

    tools/rig/halves.py OLD NEW

OLD is one that brought a large repository in parts, and left a part of the way if it was killed (up to the commit "Take records of 256 levels as the reference does"). It is killed in
the middle of an import into each of seven accounts: five get a large repository and had none, and two have 130,000 records and get 9,000 that would fit into one batch alone, so that it had
only removed some. Then NEW runs on the data, and each account is treated in another way. Then the older one again, as if an operator went back, and at last NEW once more. It says what each
answers, and WRONG if an account isn't what it was left as, if an export isn't a whole repository or checkAccountStatus counts something else, or if somebody can't get out of it.
Each account also has uploads that no record names yet, by its own password and by an app password, and each program takes one more. What is written names one of them.
Both have to refuse to activate such an account. upgrade.py with --movers has such accounts too, among all else, but there nobody activates one with the other program.
"""

import argparse
import asyncio
import random
import signal
import sys

from ends import Site

from data import decode, read_car, walk  # noqa: E402
from movers import IMPORT, KNOWS, NOTE, is_between, knows, shapes  # noqa: E402
from wire import NoAnswer  # noqa: E402

ACTIVATE, DEACTIVATE = "com.atproto.server.activateAccount", "com.atproto.server.deactivateAccount"
# What becomes of each while the newer program runs, and whether it had a large repository before.
WAYS = [
    ("left alone", False), ("activated", False), ("a small file", False), ("the same file", False), ("deleted", False),
    ("activated", True), ("the same file", True),
]  # fmt: skip


class Half:
    def __init__(self, site, account, way, was_large, kinds):
        self.site, self.account, self.way = site, account, way
        self.old, self.new = (kinds["many"], kinds["full"]) if was_large else (kinds["empty"], kinds["one"])
        self.small, self.records, self.is_active = kinds["small"], self.old.records, True
        self.app, self.blobs = None, []
        self.name = f"{way}, {len(self.old.records)} and then {len(self.new.records)} records"

    async def ask(self, method, body=None, **more):
        client = self.site.client()
        try:
            return await client.post(method, body, self.account.token, **more)
        finally:
            client.close()

    async def send(self, shape):
        answer = await self.ask(IMPORT, shape.file(self.account.did), kind="application/vnd.ipld.car")
        if answer.status == 200:
            self.records = shape.records
        return answer

    async def upload(self, token):
        """One more that no record names. The row of the account that counts them is another one in each program."""
        what = self.site.random.randbytes(200)
        client = self.site.client()
        answer = await client.post("com.atproto.repo.uploadBlob", what, token, kind="application/octet-stream")
        client.close()
        if answer.status == 200:
            self.blobs.append((what, answer.json()["blob"]))
        else:
            self.site.wrong(f"{self.name}: uploadBlob says {answer.status} {answer.error}")

    async def uploads(self):
        """With both kinds of passwords, as the newer one counts them apart."""
        if not self.app:
            password = (await self.ask("com.atproto.server.createAppPassword", {"name": "app"})).json()["password"]
            client = self.site.client()
            self.app = (await client.post("com.atproto.server.createSession", {"identifier": self.account.did, "password": password})).json()["accessJwt"]
            client.close()
        for token in (self.account.token, self.app):
            await self.upload(token)

    async def turn(self, method):
        answer = await self.ask(method, {} if method == DEACTIVATE else None)
        if answer.status == 200:
            self.is_active = method == ACTIVATE
        return answer

    async def status(self):
        client = self.site.client()
        answer = await client.get("com.atproto.server.checkAccountStatus", self.account.token)
        client.close()
        # An older program may not have this method.
        return None if answer.status == 501 else answer.json() if answer.status == 200 else {}

    async def head(self):
        client = self.site.client()
        answer = await client.get("com.atproto.sync.getLatestCommit", self.account.token, did=self.account.did)
        client.close()
        return answer.json()["cid"]

    async def begin(self):
        """Until the server was killed in the middle of the import. That has to be after one part is on disk and before the last one is, so it takes some tries."""
        await self.turn(DEACTIVATE)
        for tries in range(30):
            if self.records is not self.old.records or not tries:
                if (answer := await self.send(self.old)).status != 200:
                    sys.exit(f"{self.name}: {answer.status} {answer.error}")
            before = await self.head()
            sent = asyncio.create_task(self.send(self.new))
            while await self.head() == before and not sent.done():
                await asyncio.sleep(0.002)
            await asyncio.sleep(0.01 * (tries % 10))
            self.site.server.signal(signal.SIGKILL)
            await self.site.server.end()
            try:
                await sent
            except (NoAnswer, OSError):
                pass
            await self.site.start()
            found = await self.export()
            if found not in (self.old.records, self.new.records):
                if not is_between(self.old.records, self.new.records, found):
                    self.site.wrong(f"{self.name}: {len(found)} records after the kill")
                self.records = found
                return
        sys.exit(f"{self.name}: no kill came between two parts")

    async def export(self):
        client = self.site.client()
        answer = await client.get("com.atproto.sync.getRepo", self.account.token, did=self.account.did)
        client.close()
        if answer.status != 200:
            self.site.wrong(f"{self.name}: getRepo says {answer.status} {answer.error}")
            return {}
        roots, blocks = read_car(answer.body)
        return walk(blocks, bytes(decode(blocks[roots[0]])["data"]))

    async def look(self):
        """Whether it is what it was left as."""
        found = await self.export()
        if found != self.records:
            self.site.wrong(f"{self.name}: has {len(found)} records, and was left with {len(self.records)}")
        said = await self.status()
        if said is not None and (said.get("indexedRecords"), said.get("activated")) != (len(found), self.is_active):
            self.site.wrong(f"{self.name}: has {len(found)} records, and checkAccountStatus says {said}")

    async def write(self):
        what, blob = self.blobs.pop(0)
        body = {"repo": self.account.did, "collection": NOTE, "rkey": "written", "record": {"$type": NOTE, "file": blob}}
        answer = await self.ask("com.atproto.repo.createRecord", body)
        if answer.status == 200:
            self.records = {**self.records, f"{NOTE}/written": answer.json()["cid"]}
            client = self.site.client()
            found = await client.get("com.atproto.sync.getBlob", self.account.token, did=self.account.did, cid=blob["ref"]["$link"])
            client.close()
            if found.status != 200 or found.body != what:
                self.site.wrong(f"{self.name}: getBlob says {found.status} {found.error}")
        return answer


def short(answer):
    return "200" if answer.status == 200 else f"{answer.status} {answer.error[:90]}"


async def is_answered(half, what, answer, *wanted):
    answer = await answer
    print(f"    {what}: {short(answer)}", flush=True)
    if answer.status not in wanted:
        half.site.wrong(f"{half.name}: {what}: {short(answer)}")
    return answer


async def treated(site, half):
    if half.way.startswith("activated"):
        answer = await is_answered(half, "activateAccount", half.turn(ACTIVATE), 400)
        # So this account is as it was.
        half.way = f"not {half.way}"
        if KNOWS.decode() not in answer.error:
            site.wrong(f"{half.name}: that isn't why")
    elif half.way.endswith("file"):
        await is_answered(half, "importRepo", half.send(half.small if half.way == "a small file" else half.new), 200)
    elif half.way == "deleted":
        await is_answered(half, "requestAccountDelete", half.ask("com.atproto.server.requestAccountDelete"), 200)
        body = {"did": half.account.did, "password": half.account.password, "token": site.world.mails[half.account.email]}
        await is_answered(half, "deleteAccount", half.ask("com.atproto.server.deleteAccount", body), 200)


async def ended(half):
    """It ends with an account that is active, and has all of a file and what was written since."""
    is_half = half.records not in (half.new.records, half.small.records)
    answer = await is_answered(half, "activateAccount", half.turn(ACTIVATE), 400 if is_half else 200)
    if answer.status == 400 and KNOWS.decode() not in answer.error:
        half.site.wrong(f"{half.name}: that isn't why")
    if half.is_active and answer.status == 400:
        # Nobody has to send the file again if they are content with what there is.
        await is_answered(half, "createRecord", half.write(), 200)
        await is_answered(half, "activateAccount", half.turn(ACTIVATE), 200)
        await half.look()
    if is_half:
        await is_answered(half, "deactivateAccount", half.turn(DEACTIVATE), 200)
        await is_answered(half, "importRepo", half.send(half.new), 200)
        await is_answered(half, "activateAccount", half.turn(ACTIVATE), 200)
    await half.look()


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("old")
    parser.add_argument("new")
    args = parser.parse_args()
    for binary in (args.old, args.new):
        if not knows(binary):
            sys.exit(f"{binary} knows nothing of imports that haven't come to their end")
    site = Site("halves", args.old)
    await site.begin(len(WAYS))
    kinds = {shape.name: shape for shape in shapes(random.Random("halves"))}
    halves = [Half(site, account, way, was_large, kinds) for account, (way, was_large) in zip(site.accounts, WAYS)]
    try:
        for half in halves:
            await half.begin()
            await half.uploads()
        print(f"{args.old} was killed in each import. They have {[len(half.records) for half in halves]} records")
        for binary, act in ((args.new, lambda half: treated(site, half)), (args.old, ended), (args.new, None)):
            await stop(site)
            site.server.binary = binary
            await site.start()
            print(f"{binary}", flush=True)
            for half in list(halves):
                print(f"  {half.name}")
                await half.look()
                await half.uploads()
                if act is None:
                    # All of them are whole by now, whoever made them so, and take what comes.
                    await is_answered(half, "createRecord", half.write(), 200)
                    await is_answered(half, "importRepo", half.send(half.small), 200)
                else:
                    await act(half)
                if half.way == "deleted":
                    halves.remove(half)
                else:
                    await half.look()
        await stop(site)
    finally:
        site.server.signal(signal.SIGKILL)
    print(f"BAD: {len(site.bad)}" if site.bad else "nothing was wrong")
    sys.exit(bool(site.bad))


async def stop(site):
    site.server.signal(signal.SIGTERM)
    await site.server.end()


asyncio.run(main())
