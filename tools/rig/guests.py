#!/usr/bin/env python3
"""What becomes of apps that people have let in by OAuth, and of their uploads, when an older program runs in between, and when their time is over.

    tools/rig/guests.py OLD NEW [--oauth-there] [--term]

The newer one runs first, with OAuth, and lets in an app for each of some accounts. Each app writes a record with a blob, and leaves another blob waiting. Then the older one runs on the data,
without OAuth (`--oauth-there`: with it), and each account is treated in another way. Then the newer one runs again: whoever may go on has to, with what it had
sent, and all others are out, with what they had left waiting. At last the clock goes on by two weeks, which is as long as an app may go on, with a kill just before that. For rustc's
programs only, as the clock is moved by a library that is loaded before them (crash/ahead.c). crash.py has the same apps among all else, and no other program and no clock.
"""

import argparse
import asyncio
import signal
import subprocess
import sys

from ends import HERE, Site  # First, as it says where the others are

from accounts import NOTE, Blob
from apps import says
from fill import set_ahead
from grants import APPS, DOCUMENTS, OAUTH, Grant, is_over, is_refused, why

HOUR, DAY = 3600, 86400
# What becomes of each before and while the older program runs: whether the app goes on after that, and whether what it left waiting is there.
KINDS = {
    "left alone": (True, True),
    "the owner names there what it left waiting": (True, True),
    "the owner sends there what it left waiting": (True, True),
    "its code waits": (True, None),
    "given back before": (False, False),
    "a new password there": (False, False),
    "taken down there, and given back": (False, False),
    "deleted there": (False, False),
}
SWEPT_AFTER = 20


class Guest:
    """An account, the app that it lets in, and what that has sent."""

    def __init__(self, site, kind, account, app):
        self.site, self.kind, self.account, self.app = site, kind, account, app
        self.grant = self.named = self.waiting = None
        self.sent = 0
        self.goes_on, self.is_kept = KINDS[kind]

    async def ask(self, asking, wanted=200):
        """`asking`: a function that asks with the client that it gets."""
        client = self.site.client()
        answer = await asking(client)
        client.close()
        if answer.status != wanted:
            self.site.wrong(f"{self.kind}: {why(answer)}, and it had to be {wanted}")
        return answer

    async def let_in(self):
        """Up to the code."""
        self.grant = grant = Grant(self.app)
        asked = await self.ask(grant.push, 201)
        grant.is_for(asked, self.account.handle, self.account.password)
        grant.fields["code"] = grant.code_in(await self.ask(grant.say_yes, 303))

    async def take_tokens(self):
        self.grant.take((await self.ask(self.grant.exchange)).json())

    async def send(self, words):
        self.sent += 1
        blob = Blob(f"{self.account.name}, {words}, number {self.sent}".encode(), "text/plain")
        await self.ask(lambda client: client.post("com.atproto.repo.uploadBlob", blob.bytes, self.grant, kind=blob.mime))
        return blob

    async def name(self, blob, token):
        body = {"repo": self.account.did, "collection": NOTE, "record": {"$type": NOTE, "file": blob.json()}}
        await self.ask(lambda client: client.post("com.atproto.repo.createRecord", body, token))

    async def work(self):
        """A record with a blob, and a blob that waits."""
        self.named, self.waiting = await self.send("named"), await self.send("waiting")
        await self.name(self.named, self.grant)

    def has_file(self, blob):
        return any((self.site.folder / "data/blobs").glob(f"*/{blob.cid}"))

    async def hears(self):
        """What the app hears: at a method, and for its refresh token."""
        client = self.site.client()
        session = await self.grant.ask(client, "GET", "/xrpc/com.atproto.server.getSession", access=self.grant.access)
        refreshed = await self.grant.refreshes(client, self.grant.refresh)
        client.close()
        if refreshed.status == 200:
            self.grant.take(refreshed.json())
        return session, refreshed

    async def older(self, has_oauth, lets_in):
        """What happens to it while the older program runs. `lets_in`: that one takes an app's token at the methods."""
        account, post = self.account, lambda method, body, token=None, **more: self.ask(lambda client: client.post(method, body, token, **more))
        if self.kind == "its code waits":
            return
        session, refreshed = await self.hears()
        may = self.kind != "given back before"
        if ((session.status == 200), (refreshed.status == 200)) != (lets_in and may, has_oauth and may):
            self.site.wrong(f"{self.kind}: there the app hears {why(session)}, {why(refreshed)}")
        print(f"  {self.kind}: at a method {why(session)}, for its refresh token {why(refreshed)}")
        if self.kind == "the owner names there what it left waiting":
            await self.name(self.waiting, account.token)
        elif self.kind == "the owner sends there what it left waiting":
            await post("com.atproto.repo.uploadBlob", self.waiting.bytes, account.token, kind=self.waiting.mime)
        elif self.kind == "a new password there":
            account.password = "another one"
            await post("com.atproto.server.requestPasswordReset", {"email": account.email})
            await post("com.atproto.server.resetPassword", {"token": await self.code(self.site.world.resets), "password": account.password})
        elif self.kind == "taken down there, and given back":
            for takedown in ({"applied": True, "ref": "a case"}, {"applied": False}):
                subject = {"$type": "com.atproto.admin.defs#repoRef", "did": account.did}
                await post("com.atproto.admin.updateSubjectStatus", {"subject": subject, "takedown": takedown}, self.site.server.admin)
        elif self.kind == "deleted there":
            await post("com.atproto.server.requestAccountDelete", None, account.token)
            await post("com.atproto.server.deleteAccount", {"did": account.did, "password": account.password, "token": await self.code(self.site.world.mails)})

    async def code(self, mails):
        for _ in range(200):
            if self.account.email in mails:
                break
            await asyncio.sleep(0.05)
        return mails[self.account.email]

    async def look(self):
        """The app goes on or not, as it should, and its files are there or gone."""
        session, refreshed = await self.hears()
        is_right = (session.status, refreshed.status) == (200, 200) if self.goes_on else is_refused(session) and is_over(refreshed)
        if not is_right:
            self.site.wrong(f"{self.kind}: the app {'has to go on' if self.goes_on else 'is out'}, and hears {why(session)}, {why(refreshed)}")
        is_there = {}
        for name, blob, wanted in (("waited", self.waiting, self.is_kept), ("a record names", self.named, self.kind != "deleted there")):
            for _ in range(SWEPT_AFTER * 20):
                if blob is None or wanted or not self.has_file(blob):
                    break
                await asyncio.sleep(0.05)
            is_there[name] = blob and self.has_file(blob)
            if blob and is_there[name] != wanted:
                self.site.wrong(f"{self.kind}: the file of what {name} is {'there' if is_there[name] else 'gone'}")
        print(f"  {self.kind}: at a method {session.status}, a refresh {refreshed.status}, the file of what waited is {'there' if is_there['waited'] else 'not there'}")


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("old")
    parser.add_argument("new")
    parser.add_argument("--oauth-there", action="store_true", help="the older one has OAuth switched on too")
    parser.add_argument("--term", action="store_true", help="each program ends with a SIGTERM, and not with a SIGKILL")
    args = parser.parse_args()
    if not says(args.new, OAUTH):
        sys.exit(f"{args.new} lets no app in")
    site = Site("guests", args.new)
    ahead, library = site.folder / "ahead", site.folder / "ahead.so"
    set_ahead(ahead, 0)
    subprocess.run(["cc", "-shared", "-fPIC", "-O1", "-o", library, HERE / "crash/ahead.c", "-ldl"], check=True)

    async def change(what, binary, seconds=0, is_older=False):
        site.server.signal(signal.SIGTERM if args.term else signal.SIGKILL)
        await site.server.end()
        site.server.binary, Grant.ahead = binary, seconds
        set_ahead(ahead, seconds)
        if is_older and not args.oauth_there:
            site.server.environment.pop("DIAMONDBACK_OAUTH", None)
        else:
            site.server.environment["DIAMONDBACK_OAUTH"] = "true"
        print(f"{what}: started in {await site.start():.2f} s", flush=True)

    try:
        await site.begin(2 * len(KINDS), LD_PRELOAD=str(library), CLOCK_AHEAD=str(ahead), DIAMONDBACK_OAUTH="true")
        site.world.documents = DOCUMENTS
        # One app with a document and one without for each kind.
        guests = [Guest(site, kind, site.accounts[2 * number + second], APPS[1 + 2 * second]) for number, kind in enumerate(KINDS) for second in range(2)]
        for guest in guests:
            await guest.let_in()
            if guest.kind != "its code waits":
                await guest.take_tokens()
                await guest.work()
            if guest.kind == "given back before":
                await guest.ask(lambda client, guest=guest: guest.grant.give_back(client, guest.grant.access))
        await change("the older one", args.old, is_older=True)
        for guest in guests:
            await guest.older(args.oauth_there, args.oauth_there and says(args.old, OAUTH))
        await change("the newer one again", args.new)
        for guest in guests:
            if guest.kind == "its code waits":
                await guest.take_tokens()
            await guest.look()
        # Whoever is out can let an app in again, with the password that there is now.
        again = [guest for guest in guests if not guest.goes_on and guest.kind != "deleted there"]
        for guest in again:
            await guest.let_in()
            await guest.take_tokens()
        guests = [guest for guest in guests if guest.kind != "deleted there"]
        await change("the same, an hour before the two weeks are over", args.new, 14 * DAY - HOUR)
        for guest in guests:
            guest.goes_on = guest.is_kept = True
            guest.grant.ends += 14 * DAY
            answer = await guest.ask(lambda client, guest=guest: guest.grant.refreshes(client, guest.grant.refresh))
            guest.grant.take(answer.json())
            await guest.work()
            await guest.look()
        await change("the older one, when they are", args.old, 14 * DAY + 600, is_older=True)
        await change("the newer one", args.new, 14 * DAY + 600)
        for guest in guests:
            guest.goes_on = guest.is_kept = False
            await guest.look()
            await guest.let_in()
            await guest.take_tokens()
            await guest.work()
            guest.goes_on = guest.is_kept = True
            await guest.look()
        for line in site.server.said()[-10:]:
            print(f"  the server says: {line[:200]}")
    finally:
        site.server.signal(signal.SIGKILL)
    print(f"BAD: {len(site.bad)}" if site.bad else "nothing was wrong")
    sys.exit(bool(site.bad))


asyncio.run(main())
