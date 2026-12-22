#!/usr/bin/env python3
"""An account moves from one server of ours to another, with the real program and the real store, and a kill between the scenes and inside some.

    tools/rig/build.py --real store build
    tools/surface/move.py [--binary PATH] [--folder PATH]

Alice signs up at old.test and writes. Then she makes an account for her DID at new.test, brings her records, blobs and preferences, has the old server sign
the operation that moves the DID, sends it by way of the new one, and turns one account on and the other off. The new server is killed while it takes the
repository in, again and again, and while the PLC directory answers. Two more servers have an account each for which no batch has room: one is active, and what
goes would be too much, and the other one isn't, and what comes is. Their imports are killed too, wherever they are, left by their clients, and ended by a new
password, and each time the account has the old repository or the new one, and nothing else is left. The directory, the mail server and all others are on loopback, in
this program. The exit status is 1 if something was wrong, or if there were more or fewer checks than CHECKS, CROWD and LETTERS, so that a scene that is left out
can't pass. The names of the wrong ones come last. What all servers had and said stays in the folder, and the next run puts it aside unless this one was clean to
its end.
"""

import argparse
import asyncio
import base64
import hashlib
import json
import os
import pathlib
import random
import shutil
import signal
import sys
import time

ROOT = pathlib.Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "tools/rig/crash"), str(ROOT / "tools")]

import paths  # noqa: E402
from data import CBOR, RAW, Bad, Cid, cid_bytes, cid_of, cid_text, decode, decode_at, encode, head, read_car, walk  # noqa: E402
from server import Server, free_port  # noqa: E402
from wire import Client, Frame, NoAnswer, World, consume  # noqa: E402

RIG = pathlib.Path(os.environ.get("RIG", paths.WORK / "rig/build"))
SCRATCH = pathlib.Path(os.environ.get("TMPDIR", RIG.parent / "tmp")) / "move"
# In the folder of a run in which nothing was wrong
CLEAN = "clean"
# How many seconds something may take that should be there at once. Nothing but a mistake takes so long, however busy the machine is.
LONG = 120
NOTE = "com.example.move.note"
CAR = "application/vnd.ipld.car"
STAR = "application/vnd.dasl.star"
RECORDS = 3000
KILLS = 12
CHECKS = 119
CROWD = 28
LETTERS = 27

I = "com.atproto.identity."
SPACE = "com.atproto.space."
R = "com.atproto.repo."
S = "com.atproto.server."
Y = "com.atproto.sync."


# ---- The PLC directory

P = 2**256 - 2**32 - 977
N = 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEBAAEDCE6AF48A03BBFD25E8CD0364141
G = (0x79BE667EF9DCBBAC55A06295CE870B07029BFCDB2DCE28D959F2815B16F81798, 0x483ADA7726A3C4655DA4FBFC0E1108A8FD17B448A68554199C47D08FFB10D4B8)
BASE58 = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"


def add(a, b):
    """Of two points of secp256k1. None is the one at infinity."""
    if a is None or b is None:
        return a or b
    if a[0] == b[0] and (a[1] + b[1]) % P == 0:
        return None
    slope = (3 * a[0] * a[0] * pow(2 * a[1], -1, P) if a == b else (b[1] - a[1]) * pow(b[0] - a[0], -1, P)) % P
    x = (slope * slope - a[0] - b[0]) % P
    return x, (slope * (a[0] - x) - a[1]) % P


def times(count, point):
    total = None
    while count:
        if count & 1:
            total = add(total, point)
        point, count = add(point, point), count >> 1
    return total


def is_signed(what, signature, key):
    """Whether this did:key of secp256k1 signed these bytes. Any other kind of key has signed nothing."""
    number = 0
    for letter in key.removeprefix("did:key:z"):
        number = number * 58 + BASE58.index(letter)
    known = number.to_bytes(35, "big")
    if known[:2] != b"\xe7\x01":
        return False
    x = int.from_bytes(known[3:], "big")
    y = pow(x**3 + 7, (P + 1) // 4, P)
    point = (x, y if y % 2 == known[2] % 2 else P - y)
    r, s = int.from_bytes(signature[:32], "big"), int.from_bytes(signature[32:], "big")
    digest = int.from_bytes(hashlib.sha256(what).digest(), "big")
    if not (len(signature) == 64 and 0 < r < N and 0 < s <= N // 2):
        return False
    found = add(times(digest * pow(s, -1, N) % N, G), times(r * pow(s, -1, N) % N, point))
    return found is not None and found[0] % N == r


def is_signed_operation(operation, key):
    unsigned = encode({name: value for name, value in operation.items() if name != "sig"})
    return is_signed(unsigned, base64.urlsafe_b64decode(operation["sig"] + "=="), key)


class Directory(World):
    """Takes an operation only if it follows on the last one and a key that this one names has signed it. `afterwards` is called once, when the directory
    has the next operation and nobody has its answer."""

    def __init__(self):
        super().__init__(random.Random(1))
        self.sent, self.afterwards = [], None

    def answer(self, method, target, body):
        if not target.startswith("https://plc.test/"):
            return super().answer(method, target, body)
        did, _, part = target.removeprefix("https://plc.test/").replace("%3A", ":").partition("/")
        last = self.operations.get(did)
        if method == "GET" and part == "log/last":
            return (200, last, "") if last else (404, {"message": f"DID not registered: {did}"}, "")
        if method != "POST":
            return super().answer(method, target, body)
        operation = json.loads(body)
        if last is not None:
            if operation["prev"] != cid_text(cid_of(CBOR, encode(last))):
                return 400, {"message": "Operations not correctly ordered"}, ""
            if not any(is_signed_operation(operation, key) for key in last["rotationKeys"]):
                return 400, {"message": "Invalid signature on op"}, ""
            self.operations[did] = operation
        self.sent.append((operation["type"], did))
        return super().answer(method, target, body) if last is None else (200, {}, "")

    async def leave(self, method, target, body):
        if method == "POST" and target.startswith("https://plc.test/") and self.afterwards:
            then, self.afterwards = self.afterwards, None
            then()


# ---- The two servers


class Place:
    """One of the servers, through all its lives, and a client of it."""

    def __init__(self, move, name, egress):
        folder = move.folder / name
        folder.mkdir(parents=True)
        self.move, self.name = move, name
        # Preferences are the AppView's, so there has to be one. Nobody asks it.
        more = {"DIAMONDBACK_HOSTNAME": f"{name}.test", "DIAMONDBACK_APPVIEW": "did:web:view.test", "DIAMONDBACK_SPACES": "true"}
        self.server = Server(move.binary, folder, free_port(), egress, more=more)

    async def start(self):
        if await self.server.start() is None:
            sys.exit(f"{self.name}.test doesn't start: see {self.server.log}")
        self.client = Client(self.server.port, "10.1.0.1")

    def stop(self):
        if self.server.process:
            self.server.signal(signal.SIGKILL)

    async def again(self):
        """After a kill."""
        self.client.close()
        self.move.check(f"{self.name}.test is killed", await self.server.end(), -signal.SIGKILL)
        await self.start()

    async def kill(self):
        self.stop()
        await self.again()

    async def finds_out(self, did):
        """After a kill between the directory and our own rows the next process asks the directory by itself, and says so."""
        line = f"the DID of {did} was changed, and this server hadn't heard of it yet. Now it has"
        how_often = lambda: pathlib.Path(self.server.log).read_text(errors="replace").count(line)  # noqa: E731
        for _ in range(600):
            if how_often():
                break
            await asyncio.sleep(0.05)
        self.move.check(f"{self.name}.test finds out what the directory has", how_often(), 1)

    async def try_to(self, method, body, token, kind="application/json"):
        """None if no answer comes."""
        try:
            return await self.client.post(method, body, token, kind=kind)
        except (NoAnswer, OSError):
            return None

    async def post(self, what, method, body, token, expected=200, kind="application/json"):
        return self.look(what, await self.client.post(method, body, token, kind=kind), expected)

    async def get(self, what, method, token, expected=200, **params):
        return self.look(what, await self.client.get(method, token, **params), expected)

    def look(self, what, answer, expected):
        self.move.check(what, 200 if answer.status == 200 else (answer.status, answer.error), expected)
        if answer.status != 200 or not answer.body:
            return {}
        return answer.json() if answer.headers["content-type"].startswith("application/json") else answer.body

    async def status(self, token):
        return (await self.client.get(S + "checkAccountStatus", token)).json()

    async def news(self, last):
        """All events up to this one, by a reader who starts at the oldest."""
        frames = []

        def saw(payload):
            frame = Frame(payload)
            frames.append(f"{frame.kind} {frame.did}" + (f" {frame.status}" if frame.kind == "#account" else ""))
            return frames[-1] == last

        try:
            await asyncio.wait_for(consume(self.server.port, 0, saw), LONG)
        except TimeoutError:
            pass
        return frames

    async def is_told(self, did):
        """Whether the last #sync of this account has the commit that getLatestCommit gives, for a reader who starts at the oldest event."""
        latest = (await self.client.get(Y + "getLatestCommit", None, did=did)).json()

        def saw(payload):
            header, at = decode_at(payload, 0)
            body, _ = decode_at(payload, at)
            if header.get("t") != "#sync" or body["did"] != did:
                return False
            roots, blocks = read_car(body["blocks"])
            return (cid_text(roots[0]), body["rev"], decode(blocks[roots[0]])["rev"]) == (latest["cid"], latest["rev"], latest["rev"])

        async def read():
            await consume(self.server.port, 0, lambda payload: saw(payload) and is_there.set() is None)

        is_there = asyncio.Event()
        try:
            await asyncio.wait_for(read(), LONG)
        except TimeoutError:
            pass
        return is_there.is_set()

    async def told(self, did):
        """All events of this account so far, once somebody else has been told of."""
        name = f"other{os.urandom(4).hex()}"
        other = {"handle": f"{name}.{self.name}.test", "email": f"{name}@mail.test", "password": "a password of somebody else"}
        other = await self.client.post(S + "createAccount", other)
        frames = await self.news(f"#commit {other.json()['did']}")
        return [frame.replace(f" {did}", "") for frame in frames if did in frame]


class Move:
    def __init__(self, binary, folder):
        if (folder / CLEAN).exists():
            shutil.rmtree(folder)
        elif folder.exists():
            aside = folder.with_name(f"{folder.name}-{time.strftime('%m%d-%H%M%S', time.localtime(folder.stat().st_mtime))}")
            folder.rename(aside)
            print(f"what the last run left, which wasn't clean to its end, is in {aside}")
        folder.mkdir(parents=True)
        self.binary, self.folder, self.wrong, self.steps = binary, folder, [], 0

    async def begin(self):
        self.world = Directory()
        egress = await self.world.start()
        self.old, self.new = Place(self, "old", egress), Place(self, "new", egress)
        self.full, self.wide = Place(self, "full", egress), Place(self, "wide", egress)
        await self.old.start()
        await self.new.start()

    def check(self, what, found, expected):
        self.steps += 1
        if found != expected:
            self.wrong.append(what)
            print(f"WRONG  {what}\n         expected {str(expected)[:400]}\n         found    {str(found)[:400]}")

    def code(self):
        return self.world.mails.get("alice@mail.test", "")


def note(number):
    return {"$type": NOTE, "text": f"number {number}"}


def contents(car):
    """The commit of an export, and its records by key."""
    roots, blocks = read_car(car)
    commit = decode(blocks[roots[0]])
    return commit, {key: decode(blocks[cid_bytes(cid)]) for key, cid in walk(blocks, bytes(commit["data"])).items()}


def link(cid):
    return encode(None) if cid is None else b"\xd8\x2a" + head(2, len(cid) + 1) + b"\0" + cid


def layer(key):
    """How many pairs of zeros the bits of its hash begin with."""
    return (256 - int.from_bytes(hashlib.sha256(key).digest(), "big").bit_length()) // 2


def grow(rows, level, blocks):
    """The node over these records, (key, CID) in order, none of which belongs higher. Puts it and those under it into `blocks`."""
    under, entries = [[]], []
    for key, cid in rows:
        if layer(key) == level:
            entries.append((key, cid))
            under.append([])
        else:
            under[-1].append((key, cid))
    under = [grow(part, level - 1, blocks) if part else None for part in under]
    node, last = head(5, 2) + encode("e") + head(4, len(entries)), b""
    for (key, cid), right in zip(entries, under[1:], strict=True):
        shared = len(os.path.commonprefix([last, key]))
        node += head(5, 4) + encode("k") + head(2, len(key) - shared) + key[shared:] + encode("p") + encode(shared)
        node += encode("t") + link(right) + encode("v") + link(cid)
        last = key
    node += encode("l") + link(under[0])
    cid = cid_of(CBOR, node)
    blocks[cid] = node
    return cid


def tree_of(records, blocks):
    """The root of the tree with these records, {key: CID}. No order of writes gives another one."""
    rows = sorted((key.encode(), cid) for key, cid in records.items())
    return grow(rows, max((layer(key) for key, _ in rows), default=0), blocks)


def file_of(did, records, known=None):
    """A repository of this DID with these records, {key: block}. Nobody looks who signed it. Also gives the root of its tree. Of the blocks in `known`
    none are in it, and those that are in it are added there."""
    nodes, cids = {}, {key: cid_of(CBOR, block) for key, block in records.items()}
    data = tree_of(cids, nodes)
    commit = head(5, 6) + encode("did") + encode(did) + encode("rev") + encode("2222222222222") + encode("sig") + head(2, 64) + bytes(64)
    commit += encode("data") + link(data) + encode("prev") + encode(None) + encode("version") + encode(3)
    root = cid_of(CBOR, commit)
    car = bytearray()
    blocks = [encode({"roots": [{"$link": cid_text(root)}], "version": 1}), root + commit]
    others = nodes | {cids[key]: block for key, block in records.items()}
    blocks += [cid + block for cid, block in others.items() if known is None or cid not in known]
    if known is not None:
        known.update(others)
    for block in blocks:
        size = len(block)
        while size >= 128:
            car.append(size % 128 + 128)
            size //= 128
        car.append(size)
        car += block
    return bytes(car), data


def verify(car, did, key):
    """The records of an export, {key: CID}, and what is wrong with it: a block that isn't there or has another CID, a tree that isn't the one of these
    records, or a commit that this key hasn't signed."""
    try:
        roots, blocks = read_car(car)
        commit = decode(blocks[roots[0]])
        records = {name: cid_bytes(cid) for name, cid in walk(blocks, bytes(commit["data"])).items()}
    except (Bad, KeyError) as error:
        return {}, f"{error}"
    signature = commit.pop("sig")
    unsigned = encode({name: {"$link": cid_text(value)} if isinstance(value, Cid) else value for name, value in commit.items()})
    if commit["did"] != did or tree_of(records, {}) != commit["data"]:
        return records, "the tree isn't the one of its records"
    return records, None if is_signed(unsigned, signature, key) else "nobody signed it"


async def import_with_kills(move, token, car, count):
    """Has the new server killed at some moment of an import, from an empty repository on, ever later. Gives what was there after each kill."""
    new, empty, took = move.new, file_of(move.did, {})[0], 1
    for _ in range(3):
        began = time.monotonic()
        answer = await new.client.post(R + "importRepo", car, token, kind=CAR)
        # The quickest, as a slow one would put most kills behind the end.
        took = min(took, time.monotonic() - began)
        move.check("an import", answer.status, 200)
        await new.client.post(R + "importRepo", empty, token, kind=CAR)
    found, late, kills = set(), 0, 0
    # On a busy machine all may take longer than those did. Then the kills go on, ever later, until one comes after the end.
    while kills < KILLS or "new" not in found and kills < 5 * KILLS:
        number, kills = kills, kills + 1
        answer = await new.client.post(R + "importRepo", empty, token, kind=CAR)
        if answer.status != 200:
            sys.exit(f"an empty repository can't be imported: {answer.error}")
        before = await new.status(token)
        asked = asyncio.create_task(new.try_to(R + "importRepo", car, token, kind=CAR))
        await asyncio.sleep(took * 1.4 * number / KILLS)
        new.stop()
        answer = await asked
        await new.server.end()
        new.client.close()
        await new.start()
        now = await new.status(token)
        counts = (now["indexedRecords"], now["repoCommit"] == before["repoCommit"])
        state = {(0, True): "old", (count, False): "new"}.get(counts, f"neither: {now}")
        if answer is not None and answer.status == 200:
            # It says that all is on the disk.
            late += 1
            state = "new" if state == "new" else f"lost, after an answer: {now}"
        found.add(state)
    print(f"an import of {count} records takes {took * 1000:.0f} ms, and {late} of {kills} kills came after its answer")
    return found


async def live(move):
    old, new, sent = move.old, move.new, move.world.sent
    password = "the password of alice"
    wrong_code = (400, "InvalidToken: Token is invalid")

    # ---- At the old server
    made = await old.post("the sign-up", S + "createAccount", {"handle": "alice.old.test", "email": "alice@mail.test", "password": password}, None)
    did, token = made["did"], made["accessJwt"]
    move.did = did
    for start in range(0, RECORDS, 200):
        writes = [{"$type": R + "applyWrites#create", "collection": NOTE, "rkey": f"{i:05}", "value": note(i)} for i in range(start, start + 200)]
        answer = await old.client.post(R + "applyWrites", {"repo": did, "writes": writes}, token)
        if answer.status != 200:
            sys.exit(f"the records can't be written: {answer.error}")
    for i in range(3):
        blob = (await old.post("a blob", R + "uploadBlob", b"\x89PNG\r\n\x1a\n" + bytes([i]) * 200, token, kind="image/png"))["blob"]
        record = {"$type": NOTE, "picture": blob}
        await old.post("a record with it", R + "createRecord", {"repo": did, "collection": NOTE, "rkey": f"picture{i}", "record": record}, token)
    preferences = {"preferences": [{"$type": "app.bsky.actor.defs#adultContentPref", "enabled": True}]}
    await old.post("preferences", "app.bsky.actor.putPreferences", preferences, token)
    # Something that only some may read
    policy = {"$type": "com.atproto.memberspace.policy", "publishPolicy": True}
    space = (await old.post("a space", SPACE + "createSpace", {"spaceType": "com.example.move.space", "skey": "main", "policy": policy}, token)).get("space")
    member = {"did": "did:web:somebody.test", "read": True, "write": False}
    await old.post("a member of it", "com.atproto.memberspace.putMembers", {"space": space, "members": [member]}, token)
    secret = (await old.post("a file for it", R + "uploadBlob", b"only for some", token, kind="text/plain"))["blob"]
    for i in range(5):
        record = note(i) | ({"file": secret} if i == 3 else {})
        await old.post("a record in it", SPACE + "createRecord", {"space": space, "repo": did, "collection": NOTE, "rkey": f"in-space-{i}", "record": record}, token)
    await old.kill()

    # ---- An account at the new one, for the same DID
    reserved = (await new.post("a key for the DID", S + "reserveSigningKey", {"did": did}, None))["signingKey"]
    await new.kill()
    again = (await new.post("the same after a kill", S + "reserveSigningKey", {"did": did}, None))["signingKey"]
    move.check("the reserved key", again, reserved)
    sign_up = {"handle": "alice.new.test", "email": "alice@mail.test", "password": password, "did": did}
    refused = (401, f"AuthenticationRequired: Missing auth to create account with did: {did}")
    await new.post("a sign-up by somebody else", S + "createAccount", sign_up, None, refused)
    proof = (await old.get("a token for the new server", S + "getServiceAuth", token, aud="did:web:new.test", lxm=S + "createAccount"))["token"]
    moved = await new.post("a sign-up with the DID", S + "createAccount", sign_up, proof)
    move.check("the DID", moved.get("did"), did)
    here = moved["accessJwt"]
    await new.kill()
    wanted = await new.get("what the DID's document should say", I + "getRecommendedDidCredentials", here)
    move.check("the reserved key is the account's", wanted["verificationMethods"]["atproto"], reserved)
    move.check("one DID, once", sent, [("plc_operation", did)])

    # ---- The records, with a kill at any moment
    car = await old.get("the export", Y + "getRepo", None, did=did)
    commit, theirs = contents(car)
    move.check("all records", len(theirs), RECORDS + 3)
    found = await import_with_kills(move, here, car, len(theirs))
    move.check("after a kill it is the old repository or the new one", found, {"old", "new"})
    await new.post("the import", R + "importRepo", car, here, kind=CAR)
    await new.post("the same file again", R + "importRepo", car, here, kind=CAR)
    bob = await new.post("somebody else", S + "createAccount", {"handle": "bob.new.test", "email": "bob@mail.test", "password": password}, None)
    another = (400, "InvalidRequest: this is the repository of another DID")
    await new.post("their import of alice's records", R + "importRepo", car, bob["accessJwt"], another, kind=CAR)
    await new.kill()
    status = await new.status(here)
    names = ("indexedRecords", "expectedBlobs", "importedBlobs", "validDid", "activated")
    move.check("what has come", [status[name] for name in names], [RECORDS + 3, 3, 0, False, False])

    # ---- The blobs, one by one, and what isn't in the repository
    seen = 0
    while missing := (await new.client.get(R + "listMissingBlobs", here, limit=1)).json()["blobs"]:
        cid, seen = missing[0]["cid"], seen + 1
        blob = await old.get("a blob at the old server", Y + "getBlob", None, did=did, cid=cid)
        await new.post("the same at the new one", R + "uploadBlob", blob, here, kind="image/png")
        await new.kill()
        if seen > 5:
            break
    move.check("the missing blobs", seen, 3)
    status = await new.status(here)
    move.check("all blobs", (status["expectedBlobs"], status["importedBlobs"]), (3, 3))
    given = await old.get("the preferences", "app.bsky.actor.getPreferences", token)
    move.check("those that she had", given, preferences)
    await new.post("and at the new server", "app.bsky.actor.putPreferences", given, here)

    # ---- The space, with its policy, its members, the records there and their file. The status says nothing of that file.
    mine = {"space": space, "repo": did}
    listed = await old.get("the spaces to take along", SPACE + "listSpaces", token)
    move.check("the space", [one["space"] for one in listed["spaces"]], [space])
    star = {what: await old.get(what, SPACE + what, token, **params) for what, params in (("exportSpaceMeta", {"space": space}), ("getRepo", mine))}
    await new.post("a repository before its space", SPACE + "importRepo", star["getRepo"], here, (400, "SpaceNotFound: Space not found"), kind=STAR)
    await new.post("the space", SPACE + "importSpaceMeta", star["exportSpaceMeta"], here, kind=STAR)
    await new.kill()
    await new.post("the records in it", SPACE + "importRepo", star["getRepo"], here, kind=STAR)
    for cid in (await old.get("the files in it", SPACE + "listBlobs", token, **mine))["cids"]:
        blob = await old.get("one at the old server", SPACE + "getBlob", token, **mine, cid=cid)
        await new.post("the same at the new one, for the space", R + "uploadBlob", blob, here, kind="text/plain")
    await new.kill()
    move.check("the space is as it was", await new.get("the space's file", SPACE + "exportSpaceMeta", here, space=space), star["exportSpaceMeta"])
    seen = [await place.get("the records there", SPACE + "listRecords", whose, **mine) for place, whose in ((old, token), (new, here))]
    move.check("the same records in it", (len(seen[0]["records"]), seen[0] == seen[1]), (6, True))
    commits = [(await place.get("the commit there", SPACE + "getLatestCommit", whose, **mine))["commit"] for place, whose in ((old, token), (new, here))]
    move.check("the same hash, and a later rev", (commits[0]["data"] == commits[1]["data"], commits[0]["rev"] < commits[1]["rev"]), (True, True))
    got = await new.client.get(SPACE + "getBlob", here, **mine, cid=secret["ref"]["$link"])
    move.check("the file in it", (got.status, got.body), (200, b"only for some"))
    status = await new.status(here)
    move.check("still three blobs", (status["expectedBlobs"], status["importedBlobs"]), (3, 3))

    # ---- The DID
    await old.post("a code for a signature", I + "requestPlcOperationSignature", None, token)
    await old.kill()
    edits = {name: wanted[name] for name in ("rotationKeys", "alsoKnownAs", "verificationMethods", "services")}
    await old.post("a signature with another code", I + "signPlcOperation", {"token": "AAAAA-AAAAA"} | edits, token, wrong_code)
    operation = (await old.post("a signature", I + "signPlcOperation", {"token": move.code()} | edits, token))["operation"]
    await old.kill()
    await old.post("the code after a kill", I + "signPlcOperation", {"token": move.code()} | edits, token, wrong_code)
    # Bob's account is the second.
    move.check("nothing has gone to the directory", [of for _, of in sent], [did, bob["did"]])
    refused = (400, "InvalidRequest: Rotation keys do not include server's rotation key")
    await old.post("the old server doesn't send what takes its key away", I + "submitPlcOperation", {"operation": operation}, token, refused)
    # The new server is killed when the directory has the operation and nobody has heard so.
    move.world.afterwards = new.stop
    move.check("no answer", await new.try_to(I + "submitPlcOperation", {"operation": operation}, here), None)
    await new.again()
    move.check("but the directory has it", (sent[2:], move.world.operations[did]), ([("plc_operation", did)], operation))
    # The next process finds that out by itself, and is at it for a moment. Whoever comes later does the same first, so others hear of the operation once in any case.
    ordered = (400, "InvalidRequest: Operations not correctly ordered")
    for _ in range(600):
        again = await new.client.post(I + "submitPlcOperation", {"operation": operation}, here)
        if "Another request is changing" not in str(again.error):
            break
        await asyncio.sleep(0.05)
    move.check("the same again", (again.status, again.error), ordered)
    move.check("the DID leads here", (await new.status(here))["validDid"], True)

    # ---- On here, and off there
    await new.post("the new account goes on", S + "activateAccount", None, here)
    await old.post("the old one goes off", S + "deactivateAccount", {}, token)
    await new.kill()
    await old.kill()
    mine, ours = contents(await new.get("the new export", Y + "getRepo", None, did=did))
    move.check("the same records under the same tree", (ours == theirs, mine["data"] == commit["data"]), (True, True))
    move.check("with a later commit", (mine["did"], mine["rev"] > commit["rev"]), (did, True))
    gone = (400, f"RepoDeactivated: Repo has been deactivated: {did}")
    await old.get("nothing at the old server", Y + "getRepo", None, gone, did=did)
    await new.post("a new record", R + "createRecord", {"repo": did, "collection": NOTE, "rkey": "new", "record": note(-1)}, here)
    await new.post("a new one in the space", SPACE + "createRecord", {"space": space, "repo": did, "collection": NOTE, "rkey": "new", "record": note(-1)}, here)
    news = [line for line in await new.news(f"#commit {did}") if did in line]
    # The first is for the operation, and came when the next process had found it.
    move.check("the firehose has nothing of its records from before", news, [f"#identity {did}", f"#account {did} active", f"#identity {did}", f"#sync {did}", f"#commit {did}"])

    # ---- Another handle, with a kill when the directory has it and we don't
    rename = {"handle": "carol.new.test"}
    move.world.afterwards = new.stop
    move.check("no answer to another handle", await new.try_to(I + "updateHandle", rename, here), None)
    await new.again()
    move.check("the directory has it", move.world.operations[did]["alsoKnownAs"], ["at://carol.new.test"])
    count = len(sent)
    await new.finds_out(did)
    found = await new.get("and we do by then", I + "resolveHandle", None, handle="carol.new.test")
    move.check("whose it is by then", found.get("did"), did)
    await new.post("once more", I + "updateHandle", rename, here)
    await new.kill()
    found = await new.get("now we do", I + "resolveHandle", None, handle="carol.new.test")
    move.check("whose it is, without another operation", (found.get("did"), len(sent) - count), (did, 0))

    # ---- The end at the old server, which isn't the end of the DID
    await old.post("a code to delete the old account", S + "requestAccountDelete", None, token)
    await old.post("deletes it", S + "deleteAccount", {"did": did, "password": password, "token": move.code()}, None)
    move.check("nobody ends the DID", {kind for kind, _ in sent}, {"plc_operation"})
    for place in (old, new):
        place.client.close()
        place.server.signal(signal.SIGTERM)
        move.check("the end in good order", await place.server.end(), 0)
        # Each start says who the AppView is.
        said = [line for line in place.server.said() if "is passed on to" not in line and "this server hadn't heard of it yet" not in line]
        move.check(f"the log of {place.name}.test says nothing else", said, [])
    move.check("nobody else is asked", dict(move.world.others), {})


# ---- An import that makes room for itself


def album(first, count, text=""):
    """A record that names so many blobs, which nobody has."""
    blobs = [{"$type": "blob", "ref": {"$link": cid_text(cid_of(RAW, b"%d" % i))}, "mimeType": "image/png", "size": 5} for i in range(first, first + count)]
    return encode({"$type": NOTE, "text": text, "blobs": blobs})


async def crowd(move):
    """An account that is active and names so many blobs that no batch could delete them, and a file that has little"""
    place = move.full
    await place.start()
    made = await place.post("a third server", S + "createAccount", {"handle": "carol.full.test", "email": "carol@mail.test", "password": "a password"}, None)
    # As much as one batch may bring, three times
    old, known = {}, set()
    for start in range(0, 390, 130):
        old |= {f"{NOTE}/{i:05}": album(i * 1000, 1000) for i in range(start, start + 130)}
        await place.post("an import into the crowd", R + "importRepo", file_of(made["did"], old, known)[0], made["accessJwt"], kind=CAR)
    # Some of the same, some with another value under the same key that names the same blobs and others, and some new ones
    names = list(old)
    new = {name: old[name] for name in names[:200:10]} | {name: album(i * 1000 + 500, 1000, "another") for i, name in enumerate(names) if i % 10 == 5}
    new |= {f"{NOTE}/{i:05}x": album(i * 1000, 2, "new") for i in range(0, 390, 9)}
    await no_batch(move, place, made, "carol", old, new, True)


def letter(number):
    return encode({"$type": NOTE, "text": hashlib.sha256(b"%d" % number).hexdigest() * 80})


async def letters(move):
    """An account that isn't active, and a file that is too large for a batch"""
    place = move.wide
    await place.start()
    made = await place.post("a fourth server", S + "createAccount", {"handle": "dora.wide.test", "email": "dora@mail.test", "password": "a password"}, None)
    # Some of the same, some with another value, some new ones, and some of hers aren't in it
    old = {f"{NOTE}/{i:05}": encode(note(i)) for i in range(0, 20_000, 4)}
    new = {f"{NOTE}/{i:05}": old[f"{NOTE}/{i:05}"] if i % 16 == 0 else letter(i) for i in range(20_000) if i % 16 != 4}
    await place.post("what she has", R + "importRepo", file_of(made["did"], old)[0], made["accessJwt"], kind=CAR)
    await place.post("off", S + "deactivateAccount", {}, made["accessJwt"])
    await no_batch(move, place, made, "dora", old, new, False)


async def no_batch(move, place, made, name, old, new, is_active):
    """The repository `new` comes in the place of `old`, and either is too much for one batch. So it goes into files of the account that nothing names before its end."""
    did, token = made["did"], made["accessJwt"]
    key = (await place.get(f"{name}'s key", I + "getRecommendedDidCredentials", token))["verificationMethods"]["atproto"]
    (car, _), (before, after) = file_of(did, new), ({name: cid_of(CBOR, block) for name, block in some.items()} for some in (old, new))
    data, saved = place.server.folder / "data", place.server.folder / "saved"

    async def look():
        """Which of the two there is, and whether all that the server says of it agrees."""
        records, wrong = verify((await place.client.get(Y + "getRepo", token, did=did)).body, did, key)
        status = await place.status(token)
        if wrong or status["indexedRecords"] != len(records):
            return wrong or f"a repository of {len(records)} records, and a status of {status['indexedRecords']}"
        if is_active and not await place.is_told(did):
            return f"a repository of {len(records)} records, and the firehose has another"
        return "old" if records == before else "new" if records == after else f"another repository of {len(records)} records"

    async def end():
        """All that the account says of itself, but for what no two runs have in common."""
        status = await place.status(token)
        missing = [blob["cid"] for blob in (await place.client.get(R + "listMissingBlobs", token, limit=1000)).json()["blobs"]]
        return {name: value for name, value in status.items() if name not in ("repoCommit", "repoRev")}, missing

    async def is_the_file():
        """Whether the export has the blocks that the file has, byte for byte, and only its commit is another one."""
        (_, theirs), (roots, ours) = read_car(car), read_car((await place.client.get(Y + "getRepo", token, did=did)).body)
        commits = [cid for cid in theirs if cid not in ours]
        return len(commits) == 1 and commits[0] == read_car(car)[0][0] and {cid: block for cid, block in ours.items() if cid != roots[0]}.items() <= theirs.items()

    def files():
        """The files of accounts, and those that are on their way"""
        passing = data / "blobs/passing"
        return {file.name for file in (data / "store/accounts").glob("*/*")}, list(passing.iterdir()) if passing.exists() else []

    async def again():
        shutil.rmtree(data, ignore_errors=True)
        shutil.copytree(saved, data)
        await place.start()

    async def kill():
        place.stop()
        await place.server.end()
        place.client.close()

    def send():
        return asyncio.create_task(place.try_to(R + "importRepo", car, token, kind=CAR))

    async def begins(asked, kind=".base"):
        """Waits until the import writes into the account's next files, or is over. No other account has any."""
        while not asked.done() and not {file for file in files()[0] - had if file.endswith(kind)}:
            await asyncio.sleep(0.001)

    move.check(f"{name} before", await look(), "old")
    place.server.signal(signal.SIGTERM)
    move.check("it stops", await place.server.end(), 0)
    data.rename(saved)

    await again()
    had, told = files()[0], await place.told(did)
    began = time.monotonic()
    asked = send()
    await begins(asked)
    writes = time.monotonic()
    move.check("an import that no batch has room for", (await asked).status, 200)
    took, writes = time.monotonic() - began, time.monotonic() - writes
    move.check("all of it", (await look(), await is_the_file()), ("new", True))
    move.check("whoever follows it hears of it once, if it is active", (await place.told(did))[len(told) :], ["#sync"] if is_active else [])
    uncut = await end()
    move.check("how many", (uncut[0]["indexedRecords"], uncut[0]["repoBlocks"], uncut[0]["importedBlobs"]), (len(new), len(read_car(car)[1]), 0))
    await kill()

    # ---- Its client leaves in the middle, as behind a proxy that gives up, and it goes on. Meanwhile there is the old repository, which somebody may activate, and nobody can send another file.
    for _ in range(5):
        await again()
        leaver = Client(place.server.port, "10.1.0.3")
        asked = asyncio.create_task(leaver.post(R + "importRepo", car, token, kind=CAR))
        await begins(asked)
        answer = await place.client.post(R + "importRepo", car, token, kind=CAR)
        # If the import was through too early, both may have been taken.
        if answer.status == 503:
            break
        await kill()
    place.look("the same file while it is under way", answer, (503, "NotEnoughResources: Not Enough Resources"))
    asked.cancel()
    leaver.close()
    if not is_active:
        await place.post("activated in the middle", S + "activateAccount", None, token)
    else:
        await place.post("active already", S + "activateAccount", None, token)
    until = time.monotonic() + 20 * took + LONG
    while time.monotonic() < until and (await place.status(token))["indexedRecords"] != len(new):
        await asyncio.sleep(0.1)
    move.check("it goes through without its client", (await look(), await place.is_told(did)), ("new", True))
    await kill()

    # ---- A new password in the middle, because somebody else sent the file. It ends there, and there is what there was.
    mail, second = f"{name}@mail.test", "another password"
    for _ in range(5):
        await again()
        move.world.resets.clear()
        await place.client.post(S + "requestPasswordReset", {"email": mail})
        while mail not in move.world.resets:
            await asyncio.sleep(0.01)
        asked = asyncio.create_task(Client(place.server.port, "10.1.0.3").post(R + "importRepo", car, token, kind=CAR))
        await begins(asked)
        changed = await place.client.post(S + "resetPassword", {"token": move.world.resets[mail], "password": second})
        answer = await asked
        if answer.status != 200:
            break
        await kill()
    move.check("a new password ends an import", (changed.status, answer.status, answer.error.partition(":")[0]), (200, 400, "ExpiredToken"))
    old_token, token = token, (await place.post("a sign-in", S + "createSession", {"identifier": did, "password": second}, None))["accessJwt"]
    move.check("nothing of it is there", (await look(), files()), ("old", (had, [])))
    await place.post("the owner's own", R + "importRepo", car, token, kind=CAR)
    move.check("and that is there", (await look(), await end() == uncut), ("new", True))
    token = old_token
    await kill()

    # ---- A kill at some moment of it, ever later, and the same file again
    found, ends, left, written = set(), [], set(), 0
    # If all take longer than the first one did, no kill comes after the end. Then there are more, until one does.
    while (number := len(ends)) < 2 * KILLS or "new" not in found and number < 6 * KILLS:
        await again()
        asked = send()
        # Each second one while it writes
        if number % 2:
            await begins(asked)
            await asyncio.sleep(writes * 1.2 * number / KILLS / 2)
        else:
            await asyncio.sleep(took * 1.2 * number / KILLS / 2)
        await kill()
        written += bool(files()[0] - had)
        answer = await asked
        await place.start()
        state = await look()
        found.add(state if state == "new" or answer is None else f"{state}, after an answer")
        # What nothing names goes at the start, and before anybody can begin with another one.
        until = time.monotonic() + LONG
        while time.monotonic() < until and (len(files()[0]) > 2 or files()[1]):
            await asyncio.sleep(0.01)
        left.add((len(files()[0]) <= 2, len(files()[1])))
        answer = await place.client.post(R + "importRepo", car, token, kind=CAR)
        ends.append((answer.status, await look(), await is_the_file(), await end() == uncut))
        await kill()
    print(f"{name}'s import of {len(new)} records takes {took:.1f} s, {writes:.1f} of which it writes. {written} of {len(ends)} kills found files of it")
    move.check("each kill leaves one of both", found, {"old", "new"})
    move.check("some came while it wrote", written > KILLS / 2, True)
    move.check("nothing else is left", left, {(True, 0)})
    move.check("and the same end", ends, [(200, "new", True, True)] * len(ends))

    # ---- An orderly end in the middle
    await again()
    asked = send()
    await begins(asked)
    place.server.signal(signal.SIGTERM)
    move.check("it ends", await place.server.end(), 0)
    answer = await asked
    place.client.close()
    await place.start()
    state = await look()
    move.check("whoever has an answer has all of it", state == "new" if answer and answer.status == 200 else state in ("old", "new"), True)
    move.check("no file is left", files()[1], [])
    await place.post("the file once more", R + "importRepo", car, token, kind=CAR)
    move.check("the same end again", (await look(), await is_the_file()), ("new", True))


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=pathlib.Path, default=RIG / "target/debug/diamondback")
    parser.add_argument("--folder", type=pathlib.Path, default=SCRATCH, help="for the state and the logs of all servers")
    parser.add_argument("--large", action="store_true", help="only the imports that no batch has room for")
    arguments = parser.parse_args()
    move = Move(arguments.binary, arguments.folder)
    await move.begin()
    try:
        if not arguments.large:
            await live(move)
        await crowd(move)
        await letters(move)
    finally:
        for place in (move.old, move.new, move.full, move.wide):
            place.stop()
    expected = CROWD + LETTERS + (0 if arguments.large else CHECKS)
    print(f"{move.steps} checks of {expected}, {len(move.wrong)} wrong")
    if move.wrong or move.steps != expected:
        print(f"wrong: {'; '.join(move.wrong) or 'how many there were'}. See {move.folder}")
        sys.exit(1)
    (move.folder / CLEAN).touch()


if __name__ == "__main__":
    asyncio.run(main())
