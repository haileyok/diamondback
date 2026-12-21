#!/usr/bin/env python3
"""Whether invite codes that are for accounts to give to others go on, whichever of two programs made them, and are turned off together.

    tools/rig/invites.py OLD NEW [--term]

A program with com.atproto.admin.getInviteCodes also writes a row for each code of an account that says so (`v/`), and notes with each new account which code it came with. A program from before
that writes neither, and drops that note when it writes the account's row. So after a way back a code of the older one may be missing where an account's codes are shown, and nowhere else.

The two take turns on the same data, each ended with a SIGKILL. Everybody needs a code there. In each turn an operator makes codes for two accounts and for nobody, and somebody signs up with one of
the program's own and one of the other's. The newer one is asked each time for every code, whom it is for and who came with it. At last it turns the codes of both accounts off, and then no program takes one.
"""

import argparse
import asyncio
import collections
import signal
import sys

from ends import Site  # First, as it says where the others are

from accounts import Account, Session
from grants import why


class Code:
    def __init__(self, text, account, uses, is_new):
        self.text, self.account, self.uses, self.is_new = text, account, uses, is_new
        self.is_off, self.guests = False, []

    def __repr__(self):
        return f"{self.text}, which the {'newer' if self.is_new else 'older'} one made for {self.account.name if self.account else 'nobody'}"


class Story:
    def __init__(self, site):
        self.site, self.codes, self.owners = site, [], []
        self.is_new, self.lists, self.counts = False, False, collections.Counter()

    async def ask(self, method, body=None, token=None, wanted=200, **params):
        client = self.site.client()
        answer = await (client.post(method, body, token) if body is not None else client.get(method, token, **params))
        client.close()
        if answer.status != wanted:
            self.site.wrong(f"{method}: {why(answer)}, and it had to be {wanted}")
        return answer

    async def can_list(self):
        client = self.site.client()
        answer = await client.get("com.atproto.admin.getInviteCodes", self.site.server.admin)
        client.close()
        return answer.status == 200

    async def make(self, accounts, uses):
        """One for each of these, or one for nobody."""
        body = {"codeCount": 1, "useCount": uses} | ({"forAccounts": [account.did for account in accounts]} if accounts else {})
        answer = await self.ask("com.atproto.server.createInviteCodes", body, self.site.server.admin)
        for account, page in zip(accounts or [None], answer.json()["codes"]):
            self.codes += [Code(text, account, uses, self.is_new) for text in page["codes"]]

    async def sign_up(self, code, wanted=200):
        account = Account(f"guest{len(self.site.accounts)}{'' if wanted == 200 else 'x'}", len(self.site.accounts))
        body = {"handle": account.handle, "email": account.email, "password": account.password, "inviteCode": code.text}
        answer = await self.ask("com.atproto.server.createAccount", body, wanted=wanted)
        self.counts["sign-ups" if wanted == 200 else "sign-ups refused"] += 1
        if answer.status != 200:
            if wanted == 200 or answer.json().get("error") != "InvalidInviteCode":
                self.site.wrong(f"a sign-up with {code}: {why(answer)}")
            return None
        account.did, account.code = answer.json()["did"], code
        account.sessions.append(Session(answer.json()))
        # Whether the newer one can say which code it came with: it noted that, and the older one hasn't written the account's row since.
        account.is_noted = self.is_new and self.lists
        code.guests.append(account)
        self.site.accounts.append(account)
        return account

    def left(self, code):
        return 0 if code.is_off else code.uses - len(code.guests)

    async def turn(self):
        """What happens while a program runs."""
        await self.make(self.owners, 3)
        await self.make([], 4)
        await self.make(self.owners[:1], 1)
        # One of each account's by each program, if there is one with uses left, and one that has none.
        for account in [*self.owners, None]:
            for is_new in (False, True):
                usable = [code for code in self.codes if code.account is account and code.is_new == is_new and self.left(code)]
                if usable:
                    await self.sign_up(self.site.random.choice(usable))
        for code in [code for code in self.codes if not self.left(code)][-3:]:
            await self.sign_up(code, 400)
        if not self.lists:
            # It writes these accounts' rows. The others stay as they are.
            for account in self.site.accounts[::2]:
                name = f"{account.name}-{len(self.codes)}"
                await self.ask("com.atproto.identity.updateHandle", {"handle": f"{name}.pds.test"}, account.token)
                account.name, account.handle, account.is_noted = name, f"{name}.pds.test", False

    def compare(self, what, found, code):
        """What an answer says of a code, and what it has to say."""
        wanted = (code.uses, code.is_off, code.account.did if code.account else "admin", sorted(guest.did for guest in code.guests))
        got = (found["available"], found["disabled"], found["forAccount"], sorted(use["usedBy"] for use in found["uses"]))
        self.counts["codes looked at"] += 1
        if got != wanted:
            self.site.wrong(f"{what} says of {code}: {got}, and not {wanted}")

    async def look(self):
        """What the newer one says of all codes and accounts."""
        found, cursor = {}, {}
        while True:
            page = (await self.ask("com.atproto.admin.getInviteCodes", token=self.site.server.admin, limit=7, **cursor)).json()
            found |= {code["code"]: code for code in page["codes"]}
            if not page.get("cursor") or not page["codes"]:
                break
            cursor = {"cursor": page["cursor"]}
        for code in self.codes:
            if code.text in found:
                self.compare("getInviteCodes", found.pop(code.text), code)
            else:
                self.site.wrong(f"getInviteCodes doesn't say {code}")
        if found:
            self.site.wrong(f"getInviteCodes says {len(found)} that nobody made: {list(found)[:3]}")
        for account in self.owners:
            own = {code.text: code for code in self.codes if code.account is account}
            shown = (await self.ask("com.atproto.admin.getAccountInfo", token=self.site.server.admin, did=account.did)).json()["invites"]
            listed = (await self.ask("com.atproto.server.getAccountInviteCodes", token=account.token)).json()["codes"]
            # Those that are off are missing in its own list.
            for what, codes, wants in (("getAccountInfo", shown, lambda code: True), ("getAccountInviteCodes", listed, lambda code: not code.is_off)):
                texts = {code["code"] for code in codes}
                for code in codes:
                    self.compare(what, code, own[code["code"]]) if code["code"] in own else self.site.wrong(f"{what} says {code['code']} for {account.name}, whom it isn't for")
                for code in own.values():
                    if code.text not in texts and wants(code):
                        self.counts[f"codes of the {'newer' if code.is_new else 'older'} one that {what} leaves out"] += 1
                        if code.is_new:
                            self.site.wrong(f"{what} leaves out {code}")
        for account in self.site.accounts:
            said = (await self.ask("com.atproto.admin.getAccountInfo", token=self.site.server.admin, did=account.did)).json().get("invitedBy")
            self.counts["accounts that say which code they came with" if said else "accounts that don't"] += 1
            if said:
                self.compare("invitedBy", said, account.code)
            elif account.is_noted:
                self.site.wrong(f"{account.name} came with {account.code}, and the server doesn't know")

    async def turn_off(self):
        await self.ask("com.atproto.admin.disableInviteCodes", {"accounts": [account.did for account in self.owners]}, self.site.server.admin)
        for code in self.codes:
            code.is_off = code.is_off or code.account in self.owners

    async def refused(self):
        """No program takes a code that is off, and each takes one that isn't."""
        for account in self.owners:
            for is_new in (False, True):
                await self.sign_up(next(code for code in self.codes if code.account is account and code.is_new == is_new and code.uses > len(code.guests)), 400)
        await self.sign_up(next(code for code in self.codes if code.account is None and self.left(code)))


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("old")
    parser.add_argument("new")
    parser.add_argument("--term", action="store_true", help="each program ends with a SIGTERM, and not with a SIGKILL")
    args = parser.parse_args()
    site = Site("invites", args.old)
    story = Story(site)

    async def change(is_new):
        site.server.signal(signal.SIGTERM if args.term else signal.SIGKILL)
        await site.server.end()
        site.server.binary = args.new if is_new else args.old
        print(f"the {'newer' if is_new else 'older'} one: started in {await site.start():.2f} s", flush=True)
        story.is_new, story.lists = is_new, await story.can_list()
        if is_new and not story.lists:
            sys.exit(f"{args.new} has no getInviteCodes")

    try:
        await site.begin(0, DIAMONDBACK_INVITE_REQUIRED="true")
        story.lists = await story.can_list()
        await story.make([], 2)
        story.owners = [await story.sign_up(story.codes[0]) for _ in range(2)]
        await story.turn()
        for is_new in (True, False, True, False, True):
            await change(is_new)
            if story.lists:
                await story.look()
            await story.turn()
            if story.lists:
                await story.look()
        await story.turn_off()
        for is_new in (True, False, True):
            await story.refused()
            if story.lists:
                await story.look()
            await change(is_new)
        await story.refused()
        await story.look()
    finally:
        site.server.signal(signal.SIGKILL)
    print(f"{len(story.codes)} codes; " + ", ".join(f"{count} {what}" for what, count in sorted(story.counts.items())))
    print(f"BAD: {len(site.bad)}" if site.bad else "nothing was wrong")
    sys.exit(bool(site.bad))


asyncio.run(main())
