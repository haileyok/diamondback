#!/usr/bin/env python3
"""How much of the disk one account takes in an hour and in a day, if it writes all that its limits allow.

    tools/rig/build.py --real store build
    tools/rig/fill.py [--binary FILE] [--days N] [--renew] [CASE...]

Each case has a server of its own, with limits, whose clock goes ahead by an hour whenever the account is over one. So a day takes a minute or so. What is
counted is the store's files up to their last byte that isn't zero, as it takes room for its log before it needs it. The cases:

    text        updates of one record with the longest text that a request has room for
    numbers     the same with numbers that take the most as CBOR for what they take as JSON
    creates     new records like that
    middle      updates of one record that is as long as costs nothing more
    posts       new posts with 300 letters
    node        updates of a tiny record in a tree whose other keys were picked so that all are in one node, which is written again each time
    edge        as `middle`, in a tree whose one node is as long as costs nothing more either: the most that an update can give
    deletes     one by one, of 36,000 tiny records that came with one import, in a tree whose root is that long: the most that a point can give
    preferences putPreferences, with other ones of 299 KB each time
    imports     importRepo, with files of 30 MB that each bring new records and leave the old ones
    moves       importRepo into an account that isn't active, which has other points: files of up to 270 MB that leave the old records and each bring new ones. It may have
                2 GB in the end (DIAMONDBACK_ACCOUNT_DATA), as with deploy/
    replaces    the same, but nothing of the last file is in the next one
    turns       in each hour the account is turned off, `moves`, and it is turned on again, and `creates`: the most that anybody can have here that stays
    uploads     blobs of 5 MiB, first those that no record names, with the owner's password and with three app passwords, and then each with a record. This is one day
                without a bound for the account (DIAMONDBACK_ACCOUNT_BLOBS), and counts the blobs' files
    keys        reserveSigningKey and reserveKemKey, until all strangers together have no points left. That takes no account
    methods     every method that route.rt has, with small requests, and those that have points of their own (pay.rt) until they have none. This is one hour, and
                says what each takes
    most        as `deletes`, and then every method that has points of its own, with the owner's password and with three app passwords, and all of it again with
                each new password. Those points begin anew then, and the ones for writing once more. That is the most that anybody with one account can write

The last two need a way to call every POST that route.rt lists, so a new one ends them until it gets one here, or a reason why it doesn't count. They come from
another /64 for every 2,000 requests, and whenever an address is over a limit of its own. `most` takes an hour, and most of that for its 27,000 sign-ins.
"""

import argparse
import asyncio
import collections
import functools
import hashlib
import json
import os
import pathlib
import random
import re
import string
import struct
import subprocess
import sys

from ends import HERE, NOTE, RIG, Site

from data import CBOR, cid_bytes, cid_of, cid_text, encode, layer, piece, tree  # noqa: E402
from wire import Client  # noqa: E402

HOUR = 3600
MB = 1_000_000
POST = "app.bsky.feed.post"


def used(folder):
    """Bytes in all files of the store, without the zeros at each one's end."""
    total = 0
    for path in folder.rglob("*"):
        if path.is_file():
            with open(path, "rb") as file:
                end = file.seek(0, 2)
                while end > 0:
                    begin = max(0, end - MB)
                    file.seek(begin)
                    if piece := file.read(end - begin).rstrip(b"\0"):
                        total += begin + len(piece)
                        break
                    end = begin
    return total


def set_ahead(file, seconds):
    """Puts the server's clock so far ahead (crash/ahead.c). It has the file in its memory, so that must never be shorter: a SIGBUS would end it."""
    if not file.exists():
        file.write_bytes(bytes(8))
    with open(file, "r+b") as inside:
        inside.write(struct.pack("q", int(seconds)))


class Quick:
    """In place of the dice by which the proxy waits before it answers."""

    def random(self):
        return 0


class Writer:
    """Of each case a function that makes the next request, with how many points it should cost."""

    def __init__(self, site):
        self.site, self.account, self.random = site, site.accounts[0], random.Random(1)
        self.count = 0
        # Of `node`: how many writes the next request has, while the tree still grows.
        self.many, self.is_sent = 200, None
        # Of `imports`: the record's CID by its key, and the keys that the last file brought.
        self.known, self.brought = {}, []
        # Of `moves`: how many records the next file brings. Whoever has no points for it tries a smaller one.
        self.sizes, self.size, self.stays = [140, 30, 5], 0, True
        # Of `large` ones: how many times 9,000 bytes. An event may have 2 MB.
        self.rows = 220
        # Of `deletes`: the keys that are left, and whether the last request was the import that brings them.
        self.left, self.is_import = [], False

    def body(self, method, collection, rkey, record):
        self.count += 1
        body = {"repo": self.account.did, "collection": collection, "record": {"$type": collection} | record}
        return f"com.atproto.repo.{method}", body | ({"rkey": rkey} if rkey else {})

    def letters(self, count):
        return "".join(self.random.choices(string.ascii_lowercase, k=count))

    def numbers(self):
        # JSON has no numbers like this one in Python, so they are put into the text.
        rows = [",".join(f"{self.random.randrange(5, 10)}e9" for _ in range(1000)) for _ in range(self.rows)]
        return "[" + ",".join(f"[{row}]" for row in rows) + "]"

    def text(self):
        return self.body("putRecord", NOTE, "self", {"x": self.letters(999_700)})

    def middle(self):
        return self.body("putRecord", NOTE, "self", {"x": self.letters(19_900)})

    def posts(self):
        return self.body("createRecord", POST, None, {"text": self.letters(300), "createdAt": "2026-01-01T00:00:00.000Z"})

    def large(self, method, rkey):
        method, body = self.body(method, NOTE, rkey, {"x": self.count, "y": "@"})
        return method, json.dumps(body).replace('"@"', self.numbers()).encode()

    def creates(self):
        return self.large("createRecord", None)

    def node(self):
        if self.is_sent == 400:
            # The event has no room for so many more.
            self.many //= 4
        if not self.many:
            return self.body("putRecord", "a.b.c", "3", {"x": self.count})
        return self.picked(self.many)

    def edge(self):
        # Each takes some 880 bytes of the node.
        self.count += 1
        return self.picked(54) if self.count == 1 else self.body("putRecord", "a.b.c", "3", {"x": self.letters(19_900)})

    def picked(self, count):
        writes = []
        while len(writes) < count:
            collection, rkey = ".".join(self.letters(62) for _ in range(5)), self.letters(512)
            # The first two bits say that a key is in the lowest nodes, and with none above them there is one.
            if hashlib.sha256(f"{collection}/{rkey}".encode()).digest()[0] >= 64:
                writes.append({"$type": "com.atproto.repo.applyWrites#create", "collection": collection, "rkey": rkey, "value": {"$type": collection}})
        return "com.atproto.repo.applyWrites", {"repo": self.account.did, "validate": False, "writes": writes}

    def preferences(self):
        return "app.bsky.actor.putPreferences", {"preferences": [{"$type": "app.bsky.actor.defs#x", "x": self.letters(299_000)}]}

    def imports(self):
        self.end_file(self.is_sent)
        return self.bring(15, True)

    def moves(self):
        return self.bring(self.sizes[self.size], self.stays)

    def replaces(self):
        self.stays = False
        return self.moves()

    def turns(self):
        # The keys that `bring` makes are all in one node, which has some 10 KB more with each file, and is in the event too.
        self.rows = 200
        return self.creates()

    def goes_on(self, method, answer):
        """What came of the last request of `moves`, `replaces` or `turns`, and whether another one is worth it."""
        if method != IMPORT:
            if answer.status == 200:
                # No import brought it. The next one leaves it where it is.
                said = answer.json()
                self.known[said["uri"].split("/", 3)[3]] = cid_bytes(said["cid"])
            return answer.status != 429
        self.end_file(answer.status)
        # Too many points, or more than an account may have by an import.
        if answer.status in (429, 413):
            self.size = (self.size + 1) % len(self.sizes)
            return self.size > 0
        return True

    def end_file(self, status):
        """The account has what the last file brought, or not."""
        for key in self.brought if status in (429, 413) else []:
            del self.known[key]
        self.brought = []

    def bring(self, count, stays):
        if not stays:
            self.known = {}
        new = []
        while len(new) < count:
            key = f"{NOTE}/{os.urandom(8).hex()}"
            if hashlib.sha256(key.encode()).digest()[0] >= 64:
                block = encode({"$type": NOTE, "x": os.urandom(1_990_000)})
                self.known[key] = cid_of(CBOR, block)
                self.brought.append(key)
                new.append(block)
        return self.file(sorted(self.known.items()), new)

    def file(self, records, more):
        """An import of these records by their keys. `more`: the blocks of those that are new."""
        nodes = []
        data = tree(records, max(layer(key) for key, _ in records), nodes)
        commit = encode({"did": self.account.did, "version": 3, "data": data, "rev": "3kaaaaaaaaa2b", "prev": None, "sig": bytes(64)})
        file = piece(encode({"version": 1, "roots": [{"$link": cid_text(cid_of(CBOR, commit))}]}))
        return IMPORT, file + b"".join(piece(cid_of(CBOR, block) + block) for block in [commit, *nodes, *more])

    def deletes(self):
        # The account may have had no points for it.
        if self.is_import and self.is_sent == 429:
            self.left = []
        self.is_import = not self.left
        if self.is_import:
            block = encode({"$type": "a.b.c"})
            self.left = [f"{self.letters(2)}.b.c/{self.letters(8)}" for _ in range(36_000)]
            high, count = [], 0
            collection, rkey = ".".join(self.letters(62) for _ in range(5)), self.letters(500)
            while len(high) < 50:
                # Each takes some 880 bytes of the root, as they all begin with other letters.
                count += 1
                key = f"{string.ascii_lowercase[count % 26]}{string.ascii_lowercase[count // 26 % 26]}{collection[2:]}/{rkey}{count}"
                if layer(key) == 9:
                    high.append(key)
            return self.file(sorted((key, cid_of(CBOR, block)) for key in {*self.left, *high} if layer(key) <= 9), [block])
        collection, rkey = self.left.pop().split("/")
        return "com.atproto.repo.deleteRecord", {"repo": self.account.did, "collection": collection, "rkey": rkey}


IMPORT = "com.atproto.repo.importRepo"


# Why a method's requests aren't what one account writes.
OTHERS = {
    "com.atproto.admin.deleteAccount": "the operator's",
    "com.atproto.admin.disableAccountInvites": "the operator's",
    "com.atproto.admin.disableInviteCodes": "the operator's",
    "com.atproto.admin.enableAccountInvites": "the operator's",
    "com.atproto.admin.sendEmail": "the operator's",
    "com.atproto.admin.updateAccountEmail": "the operator's",
    "com.atproto.admin.updateAccountHandle": "the operator's",
    "com.atproto.admin.updateAccountPassword": "the operator's",
    "com.atproto.admin.updateSubjectStatus": "the operator's",
    "com.atproto.server.createInviteCode": "the operator's",
    "com.atproto.server.createInviteCodes": "the operator's",
    "com.atproto.server.createAccount": "that is another account, which pays for itself",
    "com.atproto.server.reserveSigningKey": "`keys`",
    "com.atproto.server.reserveKemKey": "`keys`",
    "com.atproto.moderation.createReport": "it goes to a moderation service, and nothing of it is written here",
    "app.bsky.notification.registerPush": "it goes to the AppView, and nothing of it is written here",
    "app.bsky.notification.unregisterPush": "it goes to the AppView, and nothing of it is written here",
}
KEYS = ["com.atproto.server.reserveSigningKey", "com.atproto.server.reserveKemKey"]
# It isn't there unless somebody turns it on (DIAMONDBACK_OAUTH). Whoever makes that the default has to add these.
OAUTH = ["/oauth/par", "/oauth/authorize", "/oauth/token", "/oauth/revoke"]
# The clock goes on by so much whenever all are over their limits.
STEP = 120
# So many requests at once, where they don't have to come one after the other.
WIDTH = 12
# How often there is a new password: five in the first hour, which are all that it has, and the other five of the day so that there are four hours for each.
RESETS = {0: 5, 4: 1, 8: 1, 12: 1, 16: 1, 20: 1}
# In `methods`, of each that has no points of its own, as they all have the same.
FEW = 200
# No method has points for so many in an hour. One that goes on has no end.
MOST = 6000


def methods():
    """Every method that isn't a GET, by crates/server/src/route.rt."""
    sources = HERE.parents[1] / "crates/server/src"
    text = (sources / "route.rt").read_text()
    text = text[text.index("const AUTHORIZE"):text.index("pub static ELSEWHERE")]
    names = []
    for name in re.findall(r"\b(?:post|endpoint)\(\s*([^\s,]+),", text):
        if not name.startswith('"'):
            module, _, constant = name.rpartition("::")
            # Two of them are in a folder.
            source = next(path for path in [sources / f"{module}.rt", sources / f"oauth/{module}.rt"] if path.exists()).read_text() if module else text
            name = re.search(rf"\bconst {constant}: &str = (\"[^\"]+\");", source)[1]
        names.append(name.strip('"'))
    if len(names) != len(re.findall(r"\bpost\(|\bendpoint\(|Verb::(?:Post|Either)", text)) or len(names) != len(set(names)):
        sys.exit(f"route.rt isn't as this script reads it: {names}")
    return names


class Login:
    """Somebody's sessions with one password: the owner's, or one of an app."""

    def __init__(self, password):
        self.password = password
        # Refresh tokens: of sessions that go on, and of others that can be ended.
        self.living, self.others = [], []
        self.tried = 0


class Methods:
    """Everything that whoever has an account can write, with a request of each kind."""

    def __init__(self, site, sizes):
        self.site, self.account, self.world = site, site.accounts[0], site.world
        self.random = random.Random(2)
        self.count = self.networks = self.names = 0
        self.is_off = False
        # Each with how much more it may ask from where it is.
        self.clients = []
        self.access, self.operation = None, None
        # By the server's clock, from its start.
        self.now = self.entered = 0
        self.address = self.account.email
        self.resets = 0
        self.begin()
        # What the store takes for the first request of each, if they come alone.
        self.used, self.sizes = sizes, {}
        self.good = collections.Counter()
        # By each hour.
        self.done = collections.Counter()
        # Those that end before their points do.
        self.few = set()
        self.calls = {
            "app.bsky.actor.putPreferences": self.preferences, "com.atproto.repo.importRepo": self.repository,
            "com.atproto.repo.createRecord": lambda: self.write("createRecord", record={"$type": NOTE}, rkey=None),
            "com.atproto.repo.putRecord": lambda: self.write("putRecord", record={"$type": NOTE, "x": self.count}, rkey="self"),
            "com.atproto.repo.applyWrites": lambda: self.post("com.atproto.repo.applyWrites", {"repo": self.account.did, "writes": []}),
            # The one that has just been put.
            "com.atproto.repo.deleteRecord": lambda: self.write("deleteRecord", rkey="self"),
            "com.atproto.repo.uploadBlob": self.upload,
            "com.atproto.identity.updateHandle": self.rename,
            "com.atproto.server.deactivateAccount": self.turn_off,
            "com.atproto.server.activateAccount": self.turn_on,
            "com.atproto.identity.requestPlcOperationSignature": self.mailed("com.atproto.identity.requestPlcOperationSignature", self.sign),
            "com.atproto.identity.signPlcOperation": self.sign,
            "com.atproto.identity.submitPlcOperation": self.submit,
            "com.atproto.server.requestAccountDelete": self.mailed("com.atproto.server.requestAccountDelete", self.finish),
            # It is only once, so `finish` does it.
            "com.atproto.server.deleteAccount": self.nothing,
            "com.atproto.server.requestEmailConfirmation": self.mailed("com.atproto.server.requestEmailConfirmation", self.confirm),
            "com.atproto.server.confirmEmail": self.confirm,
            "com.atproto.server.requestEmailUpdate": self.mailed("com.atproto.server.requestEmailUpdate", self.readdress),
            "com.atproto.server.updateEmail": self.readdress,
            "com.atproto.server.requestPasswordReset": self.mailed("com.atproto.server.requestPasswordReset", self.reset),
            # After all others, as it ends what they have (`hour`).
            "com.atproto.server.resetPassword": self.nothing,
            "com.atproto.server.createAppPassword": self.make_app,
            "com.atproto.server.revokeAppPassword": self.end_app,
            "com.atproto.server.createSession": self.sign_in,
            "com.atproto.server.refreshSession": self.refresh,
            "com.atproto.server.deleteSession": self.sign_out,
        }  # fmt: skip
        known = {*self.calls, *OTHERS, *OAUTH}
        if known != set(methods()):
            sys.exit(f"not in route.rt, or not known here: {', '.join(sorted(known ^ set(methods())))}")

    def begin(self):
        """What there is under a new password: nothing. The owner has it, and three apps have others, which is as many as can use up what all of them have together."""
        self.logins = [Login(self.account.password)]
        # From mails, by the method that takes each, and the names of app passwords.
        self.codes, self.apps = {}, []

    async def post(self, method, body=None, kind="application/json", token="", costs=1):
        """The answer, or None if this is over the account's limit, and not only over an address's. `costs`: of the 2,000 that come from one network."""
        self.count += 1
        for _ in range(2):
            client, left = self.clients.pop() if self.clients else (None, 0)
            if left < costs:
                if client:
                    client.close()
                self.networks += 1
                client, left = Client(self.site.port, f"2001:db8:{self.networks >> 16:x}:{self.networks & 0xffff:x}::1"), 2000
            is_first = method not in self.sizes
            before = self.used() if is_first else 0
            path = method if method.startswith("/") else f"/xrpc/{method}"
            answer = await client.ask("POST", path, body, self.access if token == "" else token, kind=kind)
            if answer.status == 429:
                client.close()
                continue
            self.clients.append((client, left - costs))
            if answer.status != 200:
                sys.exit(f"{method}: {answer.status} {answer.error}")
            if is_first:
                self.sizes[method] = self.used() - before
            self.good[method] += 1
            self.done[method] += 1
            if self.done[method] > MOST:
                sys.exit(f"{method} has no end")
            return answer
        return None

    # ---- One request of each kind. False: no more of them for now.

    def write(self, method, **more):
        return self.post(f"com.atproto.repo.{method}", {"repo": self.account.did, "collection": NOTE} | {name: value for name, value in more.items() if value})

    def preferences(self):
        return self.post("app.bsky.actor.putPreferences", {"preferences": [{"$type": "app.bsky.actor.defs#x", "x": self.count}]})

    def repository(self):
        block = encode({"$type": NOTE, "x": self.count})
        method, file = Writer(self.site).file([(f"{NOTE}/a", cid_of(CBOR, block))], [block])
        return self.post(method, file, kind="application/vnd.ipld.car")

    def upload(self):
        return self.post("com.atproto.repo.uploadBlob", self.random.randbytes(16), kind="application/octet-stream")

    def rename(self):
        self.names += 1
        return self.post("com.atproto.identity.updateHandle", {"handle": f"name{self.names}.pds.test"})

    def mailed(self, method, taker):
        """Asks for a code, and keeps it for this one."""

        async def ask():
            is_reset = taker == self.reset
            mails = self.world.resets if is_reset else self.world.mails
            mails.pop(self.address, None)
            answer = await self.post(method, *([{"email": self.address}] if is_reset else []), **({"token": None} if is_reset else {}))
            code = mails.pop(self.address, None)
            if answer and code:
                self.codes[taker] = code
            # A code for a new password goes out once in two minutes, or once the last one was used.
            return answer and (code or not is_reset)

        return ask

    async def with_code(self, taker, method, body, **more):
        code = self.codes.pop(taker, None)
        return code and await self.post(method, body | {"token": code}, **more)

    async def sign(self):
        answer = await self.with_code(self.sign, "com.atproto.identity.signPlcOperation", {})
        self.operation = answer and answer.json()["operation"]
        return answer

    async def submit(self):
        return self.operation and await self.post("com.atproto.identity.submitPlcOperation", {"operation": self.operation})

    async def confirm(self):
        return await self.with_code(self.confirm, "com.atproto.server.confirmEmail", {"email": self.address})

    async def readdress(self):
        address = f"other{self.count}@mail.test"
        answer = await self.with_code(self.readdress, "com.atproto.server.updateEmail", {"email": address})
        if answer:
            # All codes went to the one before.
            self.address, self.codes = address, {}
        return answer

    async def reset(self):
        """A new password, and with it all that begins anew. It is the same one, as nobody minds."""
        if not await self.with_code(self.reset, "com.atproto.server.resetPassword", {"password": self.account.password}, token=None):
            sys.exit("no new password")
        self.begin()
        await self.enter()

    async def session(self, login):
        """A new one. An address may only try 30 passwords at a name in five minutes."""
        body = {"identifier": self.account.did, "password": login.password}
        login.tried += 1
        answer = await self.post("com.atproto.server.createSession", body, token=None, costs=2000 // 28)
        return answer and answer.json()

    async def enter(self):
        """A session for all the others. The one before goes on for two hours, if there are no more sign-ins for now."""
        if session := await self.session(self.logins[0]):
            self.access, self.entered = session["accessJwt"], self.now
            self.logins[0].living.append(session["refreshJwt"])
        elif self.now > self.entered + 2 * HOUR - STEP:
            sys.exit("no sign-in is left")

    async def sign_in(self):
        # Some of the owner's are left for the next hour, or there would be no session in the rest of the day.
        for login in self.logins:
            if login is self.logins[0] and login.tried >= 1900:
                continue
            if session := await self.session(login):
                # An app's points for renewals are the same for all its sessions, and the owner's are each one's.
                (login.others if len(login.living) >= (3 if login is self.logins[0] else 1) else login.living).append(session["refreshJwt"])
                return True
        return None

    async def refresh(self):
        for login in self.logins:
            for _ in range(len(login.living)):
                # Nobody else has it meanwhile.
                token = login.living.pop(0)
                if answer := await self.post("com.atproto.server.refreshSession", token=token):
                    login.others.append(token)
                    login.living.append(answer.json()["refreshJwt"])
                    return True
                login.living.append(token)
        return None

    async def sign_out(self):
        for login in self.logins:
            if login.others:
                return await self.post("com.atproto.server.deleteSession", token=login.others.pop())
        return None

    async def make_app(self):
        self.names += 1
        name = f"app {self.names}"
        answer = await self.post("com.atproto.server.createAppPassword", {"name": name})
        if answer and len(self.logins) < 4:
            self.logins.append(Login(answer.json()["password"]))
        elif answer:
            self.apps.append(name)
        return answer

    async def end_app(self):
        return self.apps and await self.post("com.atproto.server.revokeAppPassword", {"name": self.apps.pop()})

    async def turn_off(self):
        # Once more would write nothing, and so there would be no end to it. And it has to be on again for the others, for which there are 100 points.
        answer = not self.is_off and self.done["com.atproto.server.activateAccount"] < 99 and await self.post("com.atproto.server.deactivateAccount", {})
        self.is_off = self.is_off or answer
        return answer

    async def turn_on(self):
        answer = self.is_off and await self.post("com.atproto.server.activateAccount")
        self.is_off = self.is_off and not answer
        return answer

    async def nothing(self):
        return None

    async def finish(self):
        await self.mailed("com.atproto.server.requestAccountDelete", self.finish)()
        await self.with_code(self.finish, "com.atproto.server.deleteAccount", {"did": self.account.did, "password": self.account.password}, token=None)

    async def all_of(self, name):
        """Until there are no more, or no more for now."""
        together = ["createSession", "refreshSession", "deleteSession", "createAppPassword", "revokeAppPassword", "uploadBlob", "createRecord"]

        async def one_by_one():
            while (name not in self.few or self.done[name] < FEW) and await self.calls[name]():
                pass

        # The first comes alone, to be measured.
        if await self.calls[name]():
            await asyncio.gather(*(one_by_one() for _ in range(WIDTH if name.rsplit(".", 1)[1] in together else 1)))

    async def hour(self, names, set_clock, resets=0, again=None):
        """All that these can do in an hour, with so many new passwords, after each of which `again` is called. The sum of what that gives back."""
        more = 0
        self.done.clear()
        self.operation = None
        for at in range(0, HOUR - STEP, STEP):
            self.now = set_clock(at)
            await self.enter()
            if self.is_off:
                await self.turn_on()
            for name in self.calls:
                if name in names:
                    await self.all_of(name)
            if resets and self.reset in self.codes:
                resets -= 1
                self.resets += 1
                self.done.clear()
                await self.reset()
                more += await again()
        if resets:
            sys.exit("no codes for new passwords")
        return more


    async def renew(self):
        """A new password, for whoever only writes."""
        await self.mailed("com.atproto.server.requestPasswordReset", self.reset)()
        self.resets += 1
        await self.reset()


def apart():
    """Methods that have points of their own, by pay.rt."""
    text = (HERE.parents[1] / "crates/server/src/pay.rt").read_text()
    names = re.findall(r'(?:owners\(|name: )(?:"([^"]+[./][^"]+)"|[A-Z]+,)', text)
    if len(names) != int(re.search(r"static APART: \[Purse; (\d+)\]", text)[1]):
        sys.exit("pay.rt isn't as this script reads it")
    # The constants are OAuth's.
    return [name for name in names if name]


async def uploads(binary):
    """What the files of one account's blobs take."""
    site = Site("fill-uploads", binary)
    await site.begin(1, DIAMONDBACK_RATE_LIMITS="true")
    every, account, folder = Methods(site, lambda: 0), site.accounts[0], site.folder / "data/blobs"
    site.world.random = Quick()

    def taken():
        return sum(path.stat().st_size for path in folder.rglob("*") if path.is_file()) / MB

    async def fill(token, has_record):
        """Until one is refused, and why."""
        client, count = site.client(), 0
        while (answer := await client.post("com.atproto.repo.uploadBlob", os.urandom(5 << 20), token, kind="video/mp4")).status == 200:
            count += 1
            if has_record:
                body = {"repo": account.did, "collection": NOTE, "record": {"$type": NOTE, "file": answer.json()["blob"]}}
                if (made := await client.post("com.atproto.repo.createRecord", body, token)).status != 200:
                    sys.exit(f"uploads: {made.status} {made.error}")
            if count % 100 == 0:
                client.close()
                client = site.client()
        client.close()
        return count, answer.error.split(":")[0]

    await every.enter()
    tokens = [every.access]
    for number in range(3):
        answer = await site.client().post("com.atproto.server.createAppPassword", {"name": f"app {number}"}, every.access)
        session = await site.client().post("com.atproto.server.createSession", {"identifier": account.did, "password": answer.json()["password"]})
        tokens.append(session.json()["accessJwt"])
    counts = [await fill(token, False) for token in tokens]
    print(f"  without a record, by the owner and three programs: {counts}, {taken():.0f} MB", flush=True)
    for _ in range(3):
        await every.renew()
        # What the last password had left waiting goes right after the answer.
        await asyncio.sleep(2)
        print(f"  a new password: {taken():.0f} MB", flush=True)
        print(f"  each with a record: {await fill(every.access, True)}, {taken():.0f} MB", flush=True)
    print(f"uploads     {taken():8.1f} MB at the end of the day", flush=True)
    await site.finish()
    return site.bad


async def run(name, binary, days, renews):
    site = Site(f"fill-{name}", binary)
    ahead, library = site.folder / "ahead", site.folder / "ahead.so"
    set_ahead(ahead, 0)
    subprocess.run(["cc", "-shared", "-fPIC", "-O1", "-o", library, HERE / "crash/ahead.c", "-ldl"], check=True)
    view = "did:web:view.test#bsky_appview"
    await site.begin(1, DIAMONDBACK_RATE_LIMITS="true", DIAMONDBACK_APPVIEW=view, DIAMONDBACK_ACCOUNT_DATA=str(2000 * MB), LD_PRELOAD=str(library), CLOCK_AHEAD=str(ahead))
    writer, store = Writer(site), site.folder / "data/store"
    make = {"numbers": lambda: writer.large("putRecord", "self"), "most": writer.deletes}.get(name) or getattr(writer, name, None)
    # What the account does, and what becomes of it before that.
    steps = {
        "moves": [("deactivateAccount", make)], "replaces": [("deactivateAccount", make)], "turns": [("deactivateAccount", writer.moves), ("activateAccount", make)],
    }.get(name, [(None, make)] if make else [])  # fmt: skip
    has_methods = name in ("keys", "methods", "most")
    every = Methods(site, lambda: used(store)) if has_methods or renews else None
    site.world.random = Quick()
    at_first, by_hour, writes = used(store), [], []

    async def fill():
        """All that there are points for. How many were taken."""
        client = site.client()
        token = every.access if name == "most" else None
        if not token:
            answer = await client.post("com.atproto.server.createSession", {"identifier": writer.account.did, "password": writer.account.password})
            token = answer.json()["accessJwt"]
        count = 0
        for turn, make in steps:
            if turn and (answer := await client.post(f"com.atproto.server.{turn}", {} if turn == "deactivateAccount" else None, token)).status != 200:
                # `turns` has none left for this hour or day.
                if answer.status == 429:
                    break
                sys.exit(f"{turn}: {answer.status} {answer.error}")
            while True:
                method, body = make()
                answer = await client.post(method, body, token, kind="application/vnd.ipld.car" if method == IMPORT else "application/json")
                writer.is_sent = answer.status
                if not writer.goes_on(method, answer) if turn else answer.status == 429:
                    break
                if answer.status == 200:
                    count += 1
                elif (name != "node" or answer.status != 400) and answer.status != 429 and not (turn and answer.status == 413):
                    sys.exit(f"{name}: {answer.status} {answer.error}")
                if count % 100 == 0 or turn and method == IMPORT:
                    # That is another limit, of an address.
                    client.close()
                    client = site.client()
        client.close()
        return count

    for hour in range(1 if name in ("keys", "methods") else 24 * days):
        set_ahead(ahead, hour * HOUR)
        # Two in a day, each of which has all that it may write: from the first hour on, and as soon as that one has no more.
        if renews and hour and hour % 24 == 0:
            await every.renew()
        count = await fill()
        if renews and hour % 24 == 6:
            await every.renew()
            count += await fill()

        def clock(at):
            set_ahead(ahead, hour * HOUR + at)  # noqa: B023
            return hour * HOUR + at  # noqa: B023

        if name == "most":
            count += await every.hour(apart(), clock, RESETS.get(hour % 24, 0), fill)
        elif name == "methods":
            every.few = set(every.calls) - set(apart())
            await every.hour(every.calls, clock)
        elif name == "keys":
            every.calls = {key: functools.partial(every.post, key, {}, token=None, costs=2000 // 50) for key in KEYS}
            for key in KEYS:
                await every.all_of(key)
        by_hour.append(used(store) - at_first)
        if name == "most":
            # This one takes long.
            print(f"  after hour {hour + 1}: {by_hour[-1] / MB:.1f} MB", file=sys.stderr, flush=True)
        writes.append(count)
    in_an_hour = max(now - before for before, now in zip([0, *by_hour], by_hour))
    if has_methods:
        for path in OAUTH:
            if (status := (await site.client().ask("POST", path)).status) != 404:
                sys.exit(f"{path} is there ({status}), and nobody counts it")
        if every.access:
            await every.finish()
        for method, count in sorted(every.good.items(), key=lambda it: -it[1]):
            print(f"  {method:52} {count:6} times, {every.sizes[method]:6} bytes for the first", flush=True)
    good = sum(writes) + (sum(every.good.values()) if has_methods else 0)
    if every and every.resets:
        print(f"  {every.resets} new passwords", flush=True)
    if days > 1:
        ends = ", ".join(f"{by_hour[24 * day + 23] / MB:.0f}" for day in range(days))
        print(f"  {days} days: {max(by_hour) / MB:.0f} MB at once at the most, and at each day's end {ends} MB", flush=True)
    print(f"{name:11} an hour {in_an_hour / MB:8.1f} MB, {'a day' if days == 1 else 'all'} {by_hour[-1] / MB:8.1f} MB, {good} requests that were answered with a 200, by hour {[count for count in writes if count]}", flush=True)
    # The events of that day go, and what nobody needs with them. They are kept for 25 hours.
    set_ahead(ahead, (24 * days + 26) * HOUR)
    left = by_hour[-1]
    for _ in range(12):
        await asyncio.sleep(5)
        left = used(store) - at_first
    print(f"            a day later {left / MB:8.1f} MB are left", flush=True)
    await site.finish()
    return site.bad


def main():
    cases = ["text", "numbers", "creates", "middle", "posts", "node", "edge", "deletes", "preferences", "imports", "uploads", "moves", "replaces", "turns", "keys", "methods", "most"]
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=pathlib.Path, default=RIG / "target/debug/diamondback")
    parser.add_argument("--days", type=int, default=1)
    parser.add_argument("--renew", action="store_true", help="two new passwords in each day, each of which writes all that it may")
    parser.add_argument("cases", nargs="*", metavar="CASE", help=", ".join(cases))
    args = parser.parse_args()
    if unknown := set(args.cases) - set(cases):
        parser.error(f"no case {', '.join(unknown)}")
    sys.exit(any([asyncio.run(uploads(args.binary) if name == "uploads" else run(name, args.binary, args.days, args.renew)) for name in args.cases or cases]))


if __name__ == "__main__":
    main()
