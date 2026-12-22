#!/usr/bin/env python3
"""DIDs, handles and keys, with the whole program, the real store, and the PLC directory's own server, which refuses what the real one would.

    git clone https://github.com/did-method-plc/did-method-plc && (cd did-method-plc && pnpm install && pnpm run build)
    tools/rig/build.py --real store build
    tools/surface/dids.py --directory did-method-plc [--binary PATH] [--folder PATH]

People sign up, change their handles, get keys of their own into their DIDs and take them out again. The owner's key undoes what the server's has done. The directory has enough of one of them. Accounts get
other signing keys, one from the operator, one by its owner, and all of them at once, with the server killed while the directory answers. Somebody comes with a did:web, and changes its document. Then the
server gets another name and another rotation key, of the other curve, and the operator has all DIDs say so, while the server is killed again and again. In the end the log of each DID is
read as anybody can read it, and has to have each operation once, with nothing new in it but what was wanted. A reader of the firehose looks at each commit with the key that the directory names at
that moment.

All of it is on loopback. The exit status is 1 if something was wrong, or if there were more or fewer checks than CHECKS, so that a scene that is left out can't pass. What the server said stays in the folder.
"""

import argparse
import asyncio
import base64
import collections
import contextlib
import hashlib
import json
import os
import pathlib
import random
import re
import secrets
import shutil
import signal
import sys
import time

ROOT = pathlib.Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "tools/rig/crash"), str(ROOT / "tools")]

import paths  # noqa: E402
from data import CBOR, cid_of, cid_text, decode, decode_at, encode, read_car  # noqa: E402
from server import Server, free_port  # noqa: E402
from wire import Client, NoAnswer, World, consume  # noqa: E402

RIG = pathlib.Path(os.environ.get("RIG", paths.WORK / "rig/build"))
SCRATCH = pathlib.Path(os.environ.get("TMPDIR", RIG.parent / "tmp")) / "dids"
NOTE = "com.example.dids.note"
CHECKS = 198
# How often the server is killed while it goes through all accounts, and how many of them there are besides those with a story.
KILLS = 6
CROWD = 8
LONG = 60

A = "com.atproto.admin."
I = "com.atproto.identity."
R = "com.atproto.repo."
S = "com.atproto.server."
Y = "com.atproto.sync."


# ---- Keys of both curves, as far as somebody needs them who has their own

BASE58 = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"


class Curve:
    def __init__(self, name, p, a, b, n, g, public, private):
        self.name, self.p, self.a, self.b, self.n, self.g, self.public, self.private = name, p, a, b, n, g, public, private

    def add(self, one, two):
        if one is None or two is None:
            return one or two
        if one[0] == two[0] and (one[1] + two[1]) % self.p == 0:
            return None
        slope = (3 * one[0] ** 2 + self.a) * pow(2 * one[1], -1, self.p) if one == two else (two[1] - one[1]) * pow(two[0] - one[0], -1, self.p)
        x = (slope * slope - one[0] - two[0]) % self.p
        return x, (slope * (one[0] - x) - one[1]) % self.p

    def times(self, count, point):
        total = None
        while count:
            if count & 1:
                total = self.add(total, point)
            point, count = self.add(point, point), count >> 1
        return total


K256 = Curve(
    "k256", 2**256 - 2**32 - 977, 0, 7, 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEBAAEDCE6AF48A03BBFD25E8CD0364141,
    (0x79BE667EF9DCBBAC55A06295CE870B07029BFCDB2DCE28D959F2815B16F81798, 0x483ADA7726A3C4655DA4FBFC0E1108A8FD17B448A68554199C47D08FFB10D4B8), b"\xe7\x01", b"\x81\x26",
)  # fmt: skip
P256 = Curve(
    "p256", 2**256 - 2**224 + 2**192 + 2**96 - 1, -3, 0x5AC635D8AA3A93E7B3EBBD55769886BC651D06B0CC53B0F63BCE3C3E27D2604B, 0xFFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551,
    (0x6B17D1F2E12C4247F8BCE6E563A440F277037D812DEB33A0F4A13945D898C296, 0x4FE342E2FE1A7F9B8EE7EB4A7C0F9E162BCE33576B315ECECBB6406837BF51F5), b"\x80\x24", b"\x86\x26",
)  # fmt: skip


def base58(data):
    number, text = int.from_bytes(data, "big"), ""
    while number:
        number, rest = divmod(number, 58)
        text = BASE58[rest] + text
    return "1" * (len(data) - len(data.lstrip(b"\0"))) + text


def unbase58(text, length):
    number = 0
    for letter in text:
        number = number * 58 + BASE58.index(letter)
    return number.to_bytes(length, "big")


class Key:
    """A key that somebody keeps for themselves."""

    def __init__(self, curve):
        self.curve, self.secret = curve, secrets.randbelow(curve.n - 1) + 1
        x, y = curve.times(self.secret, curve.g)
        self.did = "did:key:z" + base58(curve.public + bytes([2 + y % 2]) + x.to_bytes(32, "big"))

    def multikey(self):
        """As goat writes a secret key."""
        return "z" + base58(self.curve.private + self.secret.to_bytes(32, "big"))

    def sign(self, what):
        n, digest = self.curve.n, int.from_bytes(hashlib.sha256(what).digest(), "big")
        nonce = secrets.randbelow(n - 1) + 1
        r = self.curve.times(nonce, self.curve.g)[0] % n
        s = pow(nonce, -1, n) * (digest + r * self.secret) % n
        return r.to_bytes(32, "big") + min(s, n - s).to_bytes(32, "big")

    def operation(self, last, **changes):
        """The next operation after this one, signed with this key."""
        unsigned = {name: value for name, value in last.items() if name != "sig"} | {"prev": cid_text(cid_of(CBOR, encode(last)))} | changes
        return unsigned | {"sig": base64.urlsafe_b64encode(self.sign(encode(unsigned))).decode().rstrip("=")}


def is_signed(what, signature, key):
    """Whether this did:key signed these bytes, with a low S."""
    known = unbase58(key.removeprefix("did:key:z"), 35)
    curve = {K256.public: K256, P256.public: P256}[known[:2]]
    x = int.from_bytes(known[3:], "big")
    y = pow(x**3 + curve.a * x + curve.b, (curve.p + 1) // 4, curve.p)
    point = (x, y if y % 2 == known[2] % 2 else curve.p - y)
    r, s = int.from_bytes(signature[:32], "big"), int.from_bytes(signature[32:], "big")
    if not (len(signature) == 64 and 0 < r < curve.n and 0 < s <= curve.n // 2):
        return False
    digest, inverse = int.from_bytes(hashlib.sha256(what).digest(), "big"), pow(s, -1, curve.n)
    found = curve.add(curve.times(digest * inverse % curve.n, curve.g), curve.times(r * inverse % curve.n, point))
    return found is not None and found[0] % curve.n == r


def signer_of(operation, keys):
    unsigned = encode({name: value for name, value in operation.items() if name != "sig"})
    signature = base64.urlsafe_b64decode(operation["sig"] + "==")
    return next((key for key in keys if is_signed(unsigned, signature, key)), None)


# ---- Whom the server asks


class Outside(World):
    """The proxy that the server sends everything to. What is for the directory goes on to its own server on loopback."""

    def __init__(self, port):
        super().__init__(random.Random(1))
        self.port = port
        self.directory = Client(port, "10.5.0.1")
        self.lock = asyncio.Lock()
        # What the directory took, by DID, and how often it was asked.
        self.sent, self.asked = [], collections.Counter()
        # Called with each operation that the directory has taken, before anybody has its answer. What it gives takes the place of the answer.
        self.taken = None
        # DNS, and the documents of did:webs.
        self.records, self.pages = {}, {}
        # What the server is told of a DID's last operation, if that isn't the last.
        self.stale = {}

    async def ask(self, method, path, body=None, more=()):
        async with self.lock:
            return await self.directory.ask(method, path, body, more=more)

    async def serve(self, reader, writer):
        try:
            while True:
                start, *lines = (await reader.readuntil(b"\r\n\r\n")).decode("latin-1").split("\r\n")
                method, target, _ = start.split(" ")
                headers = {name.lower(): value.strip() for name, _, value in (line.partition(":") for line in lines if line)}
                body = await reader.readexactly(int(headers.get("content-length", 0)))
                status, text, more = await self.reply(method, target, headers, body)
                writer.write(f"HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {len(text)}\r\n{more}\r\n".encode() + text)
        except (OSError, EOFError):
            pass
        finally:
            writer.close()

    async def reply(self, method, target, headers, body):
        if target.startswith("https://plc.test/"):
            path = target.removeprefix("https://plc.test")
            did = path[1:].split("/")[0].replace("%3A", ":")
            self.asked[method, did] += 1
            if method == "GET" and path.endswith("/log/last") and did in self.stale:
                last = self.stale[did]
                return 200, json.dumps(last).encode(), f'ETag: "{cid_text(cid_of(CBOR, encode(last)))}"\r\n'
            more = [f"If-Match: {headers['if-match']}"] if "if-match" in headers else []
            answer = await self.ask(method, path, body if method == "POST" else None, more)
            if method == "POST" and answer.status == 200:
                self.sent.append(did)
                if self.taken and (instead := self.taken(did)):
                    return instead
            tag = answer.headers.get("etag")
            return answer.status, answer.body, f"ETag: {tag}\r\n" if tag else ""
        if target.startswith("http://egress/dns/txt?name="):
            return 200, json.dumps({"records": self.records.get(target.split("=", 1)[1], [])}).encode(), ""
        if target in self.pages:
            return 200, json.dumps(self.pages[target]).encode() if isinstance(self.pages[target], dict) else self.pages[target], ""
        status, answer, more = self.answer(method, target, body)
        return status, b"" if status == 204 else json.dumps(answer).encode(), more

    # What a tool of somebody's own asks the directory, without the server.

    async def log(self, did):
        return (await self.ask("GET", f"/{did}/log")).json()

    async def audit(self, did):
        return (await self.ask("GET", f"/{did}/log/audit")).json()

    async def last(self, did):
        return (await self.ask("GET", f"/{did}/log/last")).json()

    async def post(self, did, operation):
        return await self.ask("POST", f"/{did}", operation)

    async def later(self, hours):
        await self.ask("POST", "/test/clock", {"forward": int(hours * 3_600_000)})


class Town:
    """The server through all its lives, and those who use it."""

    def __init__(self, binary, folder, outside, egress):
        self.outside, self.wrong, self.steps = outside, [], 0
        self.server = Server(binary, folder, free_port(), egress)
        self.folder = folder
        self.name = "pds.test"

    def check(self, what, found, expected):
        self.steps += 1
        if found != expected:
            self.wrong.append(what)
            print(f"WRONG  {what}\n         expected {str(expected)[:600]}\n         found    {str(found)[:600]}")

    async def start(self):
        if await self.server.start() is None:
            sys.exit(f"the server doesn't start: see {self.server.log}")
        self.client = Client(self.server.port, "10.1.0.1")

    async def again(self, how=signal.SIGKILL, **settings):
        """The server ends, and begins again with these settings changed."""
        self.server.signal(how)
        await self.server.end()
        self.client.close()
        self.server.environment |= {f"DIAMONDBACK_{name}": str(value) for name, value in settings.items()}
        await self.start()

    async def post(self, what, method, body, token=None, expected=200):
        return self.look(what, await self.client.post(method, body, token), expected)

    async def get(self, what, method, token=None, expected=200, **params):
        return self.look(what, await self.client.get(method, token, **params), expected)

    def look(self, what, answer, expected):
        self.check(what, 200 if answer.status == 200 else (answer.status, answer.error), expected)
        return answer.json() if answer.status == 200 and answer.headers.get("content-type", "").startswith("application/json") else {}

    async def operator(self, what, path, body=None, expected=200):
        answer = await self.client.ask("GET" if body is None else "POST", path, body, self.server.admin)
        return self.look(what, answer, expected)

    async def sign_up(self, name, **more):
        body = {"handle": f"{name}.{self.name}", "email": f"{name}@mail.test", "password": f"the password of {name}"} | more
        answer = await self.client.post(S + "createAccount", body)
        if answer.status != 200:
            sys.exit(f"{name} can't sign up: {answer.error}")
        return Person(self, name, answer.json())

    async def round(self, what, **body):
        """A whole round through all accounts. Gives its state at the end."""
        await self.operator(what, "/operator/identities", {"pause": 0} | body)
        return await self.over(what)

    async def over(self, what):
        for _ in range(int(LONG / 0.02)):
            answer = (await self.client.ask("GET", "/operator/identities?limit=500", token=self.server.admin)).json()
            if answer["round"]["state"] in ("over", "stands"):
                return answer
            await asyncio.sleep(0.02)
        self.check(f"{what} comes to an end", answer["round"], "over")
        return answer


class Person:
    def __init__(self, town, name, made):
        self.town, self.name, self.did, self.token = town, name, made["did"], made["accessJwt"]

    async def write(self, count=1):
        for _ in range(count):
            record = {"$type": NOTE, "text": self.name}
            answer = await self.town.client.post(R + "createRecord", {"repo": self.did, "collection": NOTE, "record": record}, self.token)
            if answer.status != 200:
                sys.exit(f"{self.name} can't write: {answer.error}")

    async def code(self):
        await self.town.client.post(I + "requestPlcOperationSignature", None, self.token)
        return self.town.outside.mails[f"{self.name}@mail.test"]

    async def sign(self, what, **edits):
        answer = await self.town.post(what, I + "signPlcOperation", {"token": await self.code()} | edits, self.token)
        return answer.get("operation")

    async def rename(self, what, handle, expected=200):
        await self.town.post(what, I + "updateHandle", {"handle": handle}, self.token, expected)

    async def status(self):
        return (await self.town.client.get(S + "checkAccountStatus", self.token)).json()["validDid"]

    async def handle(self):
        return (await self.town.client.get(A + "getAccountInfo", self.town.server.admin, did=self.did)).json()["handle"]

    async def is_whole(self):
        """Whether the export has a commit that the key in the directory has signed, and how many records are in it."""
        car = (await self.town.client.get(Y + "getRepo", None, did=self.did)).body
        roots, blocks = read_car(car)
        commit = decode(blocks[roots[0]])
        signature = commit.pop("sig")
        unsigned = encode({name: {"$link": cid_text(value)} if name == "data" else value for name, value in commit.items()})
        key = (await self.town.outside.last(self.did))["verificationMethods"]["atproto"]
        listed = (await self.town.client.get(R + "listRecords", None, repo=self.did, collection=NOTE, limit=100)).json()["records"]
        return is_signed(unsigned, bytes(signature), key), len(listed)


class Listener:
    """Reads the firehose from its beginning."""

    def __init__(self, town):
        # `commits`: by DID, each commit's kind, event, what was signed, and the signature.
        self.town, self.lines, self.commits = town, [], {}

    async def read(self):
        """All events up to now, each as a line."""
        self.lines, self.commits, frames = [], {}, []

        def saw(payload):
            header, at = decode_at(payload, 0)
            body, _ = decode_at(payload, at)
            frames.append((header.get("t"), body))
            return body.get("did") == last or body.get("repo") == last

        name = f"last{secrets.token_hex(4)}"
        # When this one's are here all before them are.
        made = await self.town.client.post(S + "createAccount", {"handle": f"{name}.{self.town.name}", "email": f"{name}@mail.test"})
        last = made.json()["did"]
        await asyncio.wait_for(consume(self.town.server.port, 0, saw), LONG)
        for kind, body in frames[:-1]:
            did = body.get("did") or body.get("repo")
            more = {"#identity": body.get("handle") or "", "#account": "active" if body.get("active") else body.get("status")}.get(kind, "")
            self.lines.append((did, f"{kind} {more}".strip()))
            if kind in ("#commit", "#sync"):
                roots, blocks = read_car(body["blocks"])
                commit = decode(blocks[roots[0]])
                signature = commit.pop("sig")
                unsigned = encode({name: {"$link": cid_text(value)} if name == "data" else value for name, value in commit.items()})
                self.commits.setdefault(did, []).append((kind, body, unsigned, bytes(signature)))
        return self.lines


def said(operation):
    """What an operation says, without what every operation has anew."""
    return {name: value for name, value in operation.items() if name not in ("prev", "sig")}


async def live(town):  # noqa: PLR0915
    outside, check = town.outside, town.check
    ours = (await town.client.get(S + "describeServer")).json()["did"]
    check("the server's name", ours, "did:web:pds.test")

    # ---- Signing up, with and without a key of one's own
    owned = Key(P256)
    alice, bob = await town.sign_up("alice"), await town.sign_up("bob", recoveryKey=owned.did)
    carol, dave = await town.sign_up("carol"), await town.sign_up("dave")
    server_key = (await outside.last(alice.did))["rotationKeys"][0]
    check("who may change a DID", (await outside.last(bob.did))["rotationKeys"], [owned.did, server_key])
    for person in (alice, bob, carol, dave):
        await person.write(2)
    check("a repository", await alice.is_whole(), (True, 2))

    # ---- Handles
    await alice.rename("another handle", "alicia.pds.test")
    outside.records["_atproto.bob.zz"] = [f"did={bob.did}"]
    await bob.rename("a domain of one's own", "bob.zz")
    await carol.rename("one that leads to somebody else", "bob.zz", (400, "HandleNotAvailable: Handle already taken: bob.zz"))
    outside.records["_atproto.carol.zz"] = [f"did={carol.did}", f"did={bob.did}"]
    await carol.rename("two records that don't agree", "carol.zz", (400, "InvalidRequest: External handle did not resolve to DID"))
    check("what the directory has", [(await outside.last(one.did))["alsoKnownAs"] for one in (alice, bob, carol)], [["at://alicia.pds.test"], ["at://bob.zz"], ["at://carol.pds.test"]])
    found = await town.get("who bob is", I + "resolveIdentity", identifier="bob.zz")
    check("checked both ways", (found.get("did"), found.get("handle")), (bob.did, "bob.zz"))
    outside.records["_atproto.bob.zz"] = []
    found = await town.post("bob looks again", I + "refreshIdentity", {"identifier": bob.did}, bob.token)
    check("his domain doesn't lead to him any more", found.get("handle"), "handle.invalid")
    outside.records["_atproto.bob.zz"] = [f"did={bob.did}"]
    found = await town.post("and again", I + "refreshIdentity", {"identifier": bob.did}, bob.token)
    check("it does again", found.get("handle"), "bob.zz")

    # ---- A key of the owner's own, later: added before the server's, and taken out again
    kept = Key(K256)
    operation = await alice.sign("a signature for another key", rotationKeys=[kept.did, server_key])
    await town.post("it is sent", I + "submitPlcOperation", {"operation": operation}, alice.token)
    check("both are there", (await outside.last(alice.did))["rotationKeys"], [kept.did, server_key])
    # The server does something that the owner didn't want, and the owner undoes it: with the operation before that as the one that theirs follows on.
    before = await outside.last(alice.did)
    await alice.rename("the server's key has changed the handle", "mallory.pds.test")
    undone = kept.operation(before, alsoKnownAs=["at://alicia.pds.test", "https://alice.zz"])
    check("the owner's key undoes it", (await outside.post(alice.did, undone)).status, 200)
    check("in the log it is one that was", [one["nullified"] for one in await outside.audit(alice.did)], [False, False, False, True, False])
    look = await town.operator("the operator sees that the two don't agree", "/operator/identity", {"did": alice.did})
    check("about the handle", (look["is"], look["differs"]), ("differs", [{"what": "handle", "from": "alicia.pds.test", "to": "mallory.pds.test"}]))
    await alice.rename("the server goes on from there", "alicia.pds.test")
    check("and has nothing to send", len(await outside.log(alice.did)), 4)
    await alice.rename("the next one follows on the owner's", "alice.pds.test")
    check("and keeps what the owner wrote", (await outside.last(alice.did))["alsoKnownAs"], ["at://alice.pds.test", "https://alice.zz"])
    await town.post("a list with nobody on it isn't signed", I + "signPlcOperation", {"token": await alice.code(), "rotationKeys": []}, alice.token, (400, "InvalidRequest: rotationKeys has to have one to ten different keys, each a did:key of secp256k1 or P-256. With none nobody could ever change this DID again"))  # fmt: skip
    # Three days later nobody undoes anything any more.
    before = await outside.last(alice.did)
    operation = await alice.sign("a signature to take the key out", rotationKeys=[server_key])
    await town.post("it goes", I + "submitPlcOperation", {"operation": operation}, alice.token)
    await outside.later(73)
    late = await outside.post(alice.did, kept.operation(before))
    check("too late", (late.status, "72 hr recovery window" in late.json()["message"]), (400, True))
    check("only the server's is left", (await outside.last(alice.did))["rotationKeys"], [server_key])

    # ---- The directory has enough of one
    count = 0
    while (answer := await town.client.post(I + "updateHandle", {"handle": f"dave{count}.pds.test"}, dave.token)).status == 200:
        count += 1
    check("ten in an hour", (count, answer.error), (10, "InvalidRequest: To many operations within last hour (max 10)"))
    check("nothing has changed here either", (await dave.handle(), (await outside.last(dave.did))["alsoKnownAs"]), ("dave9.pds.test", ["at://dave9.pds.test"]))
    await outside.later(1.1)
    await dave.rename("an hour later", "dave.pds.test")

    # ---- Another signing key from the operator
    next_key = (await town.post("a key is reserved", S + "reserveSigningKey", {"did": carol.did}))["signingKey"]
    log = len(await outside.log(carol.did))
    await town.post("the operator changes it", A + "updateAccountSigningKey", {"did": carol.did, "signingKey": next_key}, town.server.admin)
    check("one operation", len(await outside.log(carol.did)) - log, 1)
    check("the repository is signed with it", ((await outside.last(carol.did))["verificationMethods"]["atproto"], await carol.is_whole(), await carol.status()), (next_key, (True, 2), True))
    await carol.write()
    check("and so is what comes next", await carol.is_whole(), (True, 3))

    # ---- By the owner, with the server killed when the directory has it and nobody else knows
    next_key = (await town.post("a key for bob", S + "reserveSigningKey", {"did": bob.did}))["signingKey"]
    last = await outside.last(bob.did)
    operation = await bob.sign("bob's operation", verificationMethods=last["verificationMethods"] | {"atproto": next_key})
    outside.taken = lambda did: town.server.signal(signal.SIGKILL)
    try:
        answer = await town.client.post(I + "submitPlcOperation", {"operation": operation}, bob.token)
    except (NoAnswer, OSError):
        answer = None
    outside.taken = None
    check("no answer", answer, None)
    await town.again()
    for _ in range(200):
        if await bob.status():
            break
        await asyncio.sleep(0.05)
    check("the next life of the server has taken the key over", (await bob.status(), await bob.is_whole()), (True, (True, 2)))
    await bob.write()
    check("bob writes on", await bob.is_whole(), (True, 3))
    # His own key signs one that the server never sees.
    next_key = (await town.post("another one", S + "reserveSigningKey", {"did": bob.did}))["signingKey"]
    last = await outside.last(bob.did)
    check("the owner sends it alone", (await outside.post(bob.did, owned.operation(last, verificationMethods=last["verificationMethods"] | {"atproto": next_key}))).status, 200)
    check("the server doesn't know", await bob.status(), False)
    await town.post("until bob says so", S + "activateAccount", None, bob.token)
    check("now it does", (await bob.status(), await bob.is_whole()), (True, (True, 3)))

    # ---- A did:web
    web = Key(P256)

    def document(key, home, handle):
        did = "did:web:erin.zz"
        method = {"id": f"{did}#atproto", "type": "Multikey", "controller": did, "publicKeyMultibase": key.removeprefix("did:key:")}
        service = {"id": "#atproto_pds", "type": "AtprotoPersonalDataServer", "serviceEndpoint": home}
        outside.pages["https://erin.zz/.well-known/did.json"] = {"id": did, "alsoKnownAs": [f"at://{handle}"], "verificationMethod": [method], "service": [service]}

    def proof(did, key, algorithm):
        def part(value):
            return base64.urlsafe_b64encode(json.dumps(value).encode()).decode().rstrip("=")

        claims = {"iss": did, "aud": "did:web:pds.test", "lxm": S + "createAccount", "exp": int(time.time()) + 60, "iat": int(time.time()), "jti": "x"}
        text = f"{part({'alg': algorithm, 'typ': 'JWT'})}.{part(claims)}"
        return f"{text}.{base64.urlsafe_b64encode(key.sign(text.encode())).decode().rstrip('=')}"

    document(web.did, "https://nowhere.zz", "erin.zz")
    body = {"handle": "erin.pds.test", "email": "erin@mail.test", "password": "the password of erin", "did": "did:web:erin.zz"}
    wrong = body | {"did": "did:web:erin.zz%3A443"}
    refused = "An account can't have this DID: did:web:erin.zz%3A443. It has to be a did:plc, or a did:web that is a host's name in small letters, without a port or a path"
    await town.post("one with a port", S + "createAccount", wrong, proof("did:web:erin.zz%3A443", web, "ES256"), (400, f"InvalidRequest: {refused}"))
    made = await town.post("somebody brings a did:web", S + "createAccount", body, proof("did:web:erin.zz", web, "ES256"))
    erin = Person(town, "erin", made)
    wrong = (400, "InvalidRequest: DID document atproto_pds service endpoint does not match PDS public url")
    await town.post("before the document says so", S + "activateAccount", None, erin.token, wrong)
    wanted = await town.get("what it has to say", I + "getRecommendedDidCredentials", erin.token)
    document(wanted["verificationMethods"]["atproto"], "https://pds.test", "erin.zz")
    await town.post("afterwards", S + "activateAccount", None, erin.token)
    await erin.rename("a handle that isn't in it", "erin2.pds.test", (400, "InvalidRequest: DID is not properly configured for handle"))
    outside.records["_atproto.erin.zz"] = ["did=did:web:erin.zz"]
    await erin.rename("the one that is", "erin.zz")
    next_key = (await town.post("a key for erin", S + "reserveSigningKey", {"did": erin.did}))["signingKey"]
    document(next_key, "https://pds.test", "erin.zz")
    await town.post("the document has it", S + "activateAccount", None, erin.token)
    check("erin's key", await erin.status(), True)

    # ---- New keys for everybody, with a kill
    crowd = [await town.sign_up(f"user{number}") for number in range(CROWD)]
    for person in crowd:
        await person.write()
    everybody = [alice, bob, carol, dave, *crowd]
    logs = {one.did: await outside.log(one.did) for one in everybody}
    # The one who left before: the DID says another server.
    gone = await town.sign_up("frank", recoveryKey=owned.did)
    last = await outside.last(gone.did)
    away = {"atproto_pds": {"type": "AtprotoPersonalDataServer", "endpoint": "https://other.zz"}}
    check("frank moves", (await outside.post(gone.did, owned.operation(last, services=away))).status, 200)
    logs[gone.did] = await outside.log(gone.did)
    kills = iter([3, 5])

    def kill_at(number):
        left = [number]

        def taken(_):
            left[0] -= 1
            if left[0] == 0:
                town.server.signal(signal.SIGKILL)

        return taken

    outside.taken = kill_at(next(kills))
    await town.operator("everybody gets new keys", "/operator/identities", {"do": "rekey", "send": True, "pause": 0})
    for number in kills:
        await asyncio.wait_for(town.server.process.wait(), LONG)
        outside.taken = kill_at(number)
        await town.again()
        state = (await town.operator("after a kill", "/operator/identities"))["round"]
        check("it waits for the operator's word", (state["state"], state.get("why")), ("stands", "the server was started again"))
        await town.operator("which comes", "/operator/identities/go-on", {})
    await asyncio.wait_for(town.server.process.wait(), LONG)
    outside.taken = None
    await town.again()
    await town.operator("and once more", "/operator/identities/go-on", {})
    state = await town.over("new keys")
    # Erin's document is not ours to change, and right.
    check("all of them", state["round"]["counts"], {"right": 1, "changed": len(everybody), "elsewhere": 1})
    for person in everybody:
        log = await outside.log(person.did)
        check(f"one operation for {person.name}", len(log) - len(logs[person.did]), 1)
        check("with other keys and nothing else", [name for name in said(log[-1]) if said(log[-1])[name] != said(logs[person.did][-1])[name]], ["verificationMethods"])
        check("which the account has", (await person.status(), (await person.is_whole())[0]), (True, True))
        logs[person.did] = log
    check("frank's DID is his new server's", await outside.log(gone.did), logs[gone.did])

    # ---- Another name and another rotation key
    listener = Listener(town)
    await listener.read()
    count = len(listener.lines)
    old_secret, new_secret = town.server.environment["DIAMONDBACK_ROTATION_KEY"], Key(P256)
    await town.again(
        signal.SIGTERM,
        HOSTNAME="new.test", HOSTNAMES_BEFORE="pds.test", ROTATION_KEY=new_secret.multikey(), ROTATION_KEYS_BEFORE=old_secret,
    )  # fmt: skip
    town.name = "new.test"
    session = await town.client.get(S + "getSession", alice.token)
    check("a session from before", session.status, 200)
    # As if these data were a copy, and the server that they are from still ran
    outside.pages["https://pds.test/xrpc/com.atproto.server.describeServer"] = {"did": "did:web:pds.test"}
    message = ("A server that calls itself did:web:pds.test still answers at https://pds.test. If these data are a copy of its data, this would take its accounts away from it. "
               'End that server first, or say `"anyway": true`')  # fmt: skip
    await town.operator("nobody is taken away from a server that is still there", "/operator/identities", {"send": True}, (409, f"ServerStillThere: {message}"))
    found = await town.operator("a look says so", "/operator/identities", {"pause": 0})
    check("who is there", found["addressesBefore"], [{"address": "https://pds.test", "answers": "another server"}])
    await town.over("that look")
    del outside.pages["https://pds.test/xrpc/com.atproto.server.describeServer"]
    state = await town.round("a look")
    check("what it says", {one["handle"].split(".")[0]: one["is"] for one in state["found"] if not one["handle"].startswith("last")},
          {one.name: "would change" for one in everybody} | {"frank": "elsewhere", "erin": "its owner's"})  # fmt: skip
    check("nothing was sent", [await outside.log(one.did) for one in everybody], [logs[one.did] for one in everybody])
    # From here on it is killed again and again, when the directory has the next one, or some milliseconds later.
    chance, killed = random.Random(7), 0
    outside.taken = kill_at(chance.randrange(1, 4))
    await town.operator("now it does it", "/operator/identities", {"send": True, "pause": 0})
    while killed < KILLS:
        try:
            await asyncio.wait_for(town.server.process.wait(), 20)
        except TimeoutError:
            break
        killed += 1
        outside.taken = kill_at(chance.randrange(1, 4)) if killed < KILLS else None
        await town.again()
    state = await town.over("the move")
    check("killed on the way", killed > 2, True)
    check("the end", state["round"]["state"], "over")
    names = {one.name: one.name for one in everybody} | {"bob": None}
    for person in everybody:
        log = await outside.log(person.did)
        check(f"one operation for {person.name} too", len(log) - len(logs[person.did]), 1)
        before, after = said(logs[person.did][-1]), said(log[-1])
        check("signed with the key from before", signer_of(log[-1], before["rotationKeys"]), server_key)
        handle = f"{names[person.name]}.new.test" if names[person.name] else "bob.zz"
        expected = before | {
            "services": {"atproto_pds": {"type": "AtprotoPersonalDataServer", "endpoint": "https://new.test"}},
            "alsoKnownAs": [f"at://{handle}", *before["alsoKnownAs"][1:]],
            "rotationKeys": [new_secret.did if key == server_key else key for key in before["rotationKeys"]],
        }
        check("that says what is new and nothing else", after, expected)
        check("and the server says the same", (await person.handle(), await person.status()), (handle, True))
    check("frank's still is", await outside.log(gone.did), logs[gone.did])
    await listener.read()
    news = listener.lines[count:]
    for person in everybody:
        lines = [line for did, line in news if did == person.did]
        handle = await person.handle()
        # More than once if a kill came in between, but never less.
        check(f"others have heard of {person.name}", lines[:3], [f"#identity {handle}", "#account active", "#sync"])
    check("nobody says a word about frank", [line for did, line in news if did == gone.did], [])
    state = await town.round("once more", send=True)
    check("nothing is left to do", {one["is"] for one in state["found"]}, {"elsewhere", "its owner's"})
    await alice.rename("the new key signs from now on", "alicia.new.test")
    check("by itself", signer_of((await outside.log(alice.did))[-1], [new_secret.did]), new_secret.did)
    newcomer = await town.sign_up("grace")
    check("and for whoever comes", (await outside.last(newcomer.did))["rotationKeys"], [new_secret.did])

    # ---- The directory is behind, as a copy of it could be, and doesn't know yet that somebody has moved away
    harry = await town.sign_up("harry")
    behind = Key(K256)
    ours = (await outside.last(harry.did))["rotationKeys"]
    signed = await harry.sign("a key of the owner's, behind ours", rotationKeys=[*ours, behind.did])
    await town.post("which is sent", I + "submitPlcOperation", {"operation": signed}, harry.token)
    before = await outside.last(harry.did)
    check("harry moves", (await outside.post(harry.did, behind.operation(before, services=away))).status, 200)
    outside.stale[harry.did] = before
    found = await town.operator("the server knows nothing of that", "/operator/identity", {"did": harry.did, "do": "rekey", "send": True})
    log = await outside.audit(harry.did)
    check("and the directory takes nothing from it", (found["is"], [one["nullified"] for one in log], log[-1]["operation"]["services"]), ("overtaken", [False] * 3, away))
    # Without the header that names the operation before it would, as our key stands before the one that signed.
    check("though it could", (await outside.post(harry.did, new_secret.operation(before, alsoKnownAs=["at://harry.zz"]))).status, 200)
    check("harry's move would be undone", [one["nullified"] for one in await outside.audit(harry.did)], [False, False, True, False])
    del outside.stale[harry.did]

    # The owner of a did:web does it alone, and tells the server.
    document(next_key, "https://new.test", "erin.zz")
    found = await town.operator("erin's document says so too", "/operator/identity", {"did": erin.did, "send": True})
    check("all is right", found["is"], "right")

    # ---- What the firehose has said: each commit was signed with a key that the directory had for the DID
    wrong, seen = [], 0
    await listener.read()
    for person in [*everybody, newcomer]:
        keys = {one["operation"]["verificationMethods"]["atproto"] for one in await outside.audit(person.did)}
        for kind, body, unsigned, signature in listener.commits.get(person.did, []):
            seen += 1
            if not any(is_signed(unsigned, signature, key) for key in keys):
                wrong.append((person.name, kind, body["seq"]))
    check("each commit is signed by a key of the DID", (wrong, seen > 40), ([], True))

    # ---- An end
    await town.operator("dave's account goes", f"/xrpc/{A}deleteAccount", {"did": dave.did})
    check("his DID stays, for whoever has a key", (await outside.last(dave.did))["type"], "plc_operation")
    end = {"type": "plc_tombstone", "prev": cid_text(cid_of(CBOR, encode(await outside.last(bob.did))))}
    end["sig"] = base64.urlsafe_b64encode(owned.sign(encode(end))).decode().rstrip("=")
    check("bob ends his", (await outside.post(bob.did, end)).status, 200)
    await asyncio.sleep(0.1)
    found = await town.post("whoever asks hears it", I + "refreshIdentity", {"identifier": bob.did}, alice.token, (400, f"DidDeactivated: The DID has ended: {bob.did}"))
    await bob.rename("nothing can follow", "bobby.new.test", (400, "InvalidRequest: Did is tombstoned"))
    found = await town.operator("and the operator sees it", "/operator/identity", {"did": bob.did, "send": True})
    check("it stays so", (found["is"], (await outside.last(bob.did))["type"]), ("ended", "plc_tombstone"))


async def ends(town):
    """A sign-up is killed when the directory has its DID, and the operator has that ended. The server gives a sign-up ten minutes, and so does this."""
    check, outside, lost = town.check, town.outside, []

    def taken(did):
        lost.append(did)
        town.server.signal(signal.SIGKILL)

    outside.taken = taken
    body = {"handle": f"lost.{town.name}", "email": "lost@mail.test", "password": "the password of lost"}
    with contextlib.suppress(NoAnswer, OSError):
        await town.client.post(S + "createAccount", body)
    outside.taken = None
    await town.server.end()
    check("the directory has the DID", (await outside.last(lost[0]))["type"], "plc_operation")
    await town.again(signal.SIGKILL)
    await town.get("and nobody has the account", A + "getAccountInfo", town.server.admin, (400, "NotFound: Account not found"), did=lost[0])
    check("the log says so", [line for line in town.server.said() if f"DIAMONDBACK_END_DIDS={lost[0]}" in line] != [], True)
    again = await town.sign_up("lost")
    check("the handle is free for another DID", again.did != lost[0], True)
    await town.again(signal.SIGTERM, END_DIDS=lost[0])
    for _ in range(12 * 60):
        if (await outside.audit(lost[0]))[-1]["operation"]["type"] == "plc_tombstone":
            break
        await asyncio.sleep(1)
    log = await outside.audit(lost[0])
    check("the DID ends, by an operation that the directory takes", ([one["operation"]["type"] for one in log], log[-1]["operation"]["prev"]), (["plc_operation", "plc_tombstone"], log[0]["cid"]))
    gone = await outside.ask("GET", f"/{lost[0]}")
    check("nobody has a document of it any more", (gone.status, "not available" in gone.body.decode()), (404, True))
    await town.get("whoever asks us hears that", I + "resolveDid", again.token, (400, f"DidDeactivated: The DID has ended: {lost[0]}"), did=lost[0])
    check("and the other account has its own", (await outside.last(again.did))["type"], "plc_operation")


def arguments_of(doc):
    parser = argparse.ArgumentParser(description=doc, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=pathlib.Path, default=RIG / "target/debug/diamondback")
    parser.add_argument("--folder", type=pathlib.Path, default=SCRATCH, help="for the state and the log of the server")
    parser.add_argument("--directory", type=pathlib.Path, default=os.environ.get("DIRECTORY"), help="a checkout of did-method-plc, built. $DIRECTORY")
    parser.add_argument("--slow", action="store_true", help="only this, and it takes ten minutes: a DID that no account came of is ended")
    arguments = parser.parse_args()
    if arguments.directory is None:
        sys.exit("where is did-method-plc? --directory or $DIRECTORY")
    return arguments


async def main(doc, live, checks):
    arguments = arguments_of(doc)
    if arguments.slow:
        live, checks = ends, 9
    if arguments.folder.exists():
        shutil.rmtree(arguments.folder)
    arguments.folder.mkdir(parents=True)
    directory = await asyncio.create_subprocess_exec("node", ROOT / "tools/surface/directory.mjs", arguments.directory, stdout=asyncio.subprocess.PIPE)
    try:
        line = (await asyncio.wait_for(directory.stdout.readline(), LONG)).decode()
        port = int(re.fullmatch(r"directory: (\d+)\n", line)[1])
        outside = Outside(port)
        town = Town(arguments.binary, arguments.folder, outside, await outside.start())
        await town.start()
        try:
            await live(town)
            town.server.signal(signal.SIGTERM)
            town.check("it stops in good order", await town.server.end(), 0)
        finally:
            if town.server.process.returncode is None:
                town.server.signal(signal.SIGKILL)
    finally:
        directory.terminate()
    print(f"{town.steps} checks of {checks or 'as many as there were'}, {len(town.wrong)} wrong")
    if town.wrong or checks is not None and town.steps != checks:
        print(f"wrong: {'; '.join(town.wrong) or 'how many there were'}. See {town.folder}")
        sys.exit(1)


if __name__ == "__main__":
    asyncio.run(main(__doc__, live, CHECKS))
