#!/usr/bin/env python3
"""One account's whole life, with the real program and the real store, and a restart or a kill between the scenes.

    tools/rig/build.py --real store build
    tools/surface/life.py [--binary PATH]

The admin makes an invite code, somebody signs up with it, writes, signs in again, is turned off and on, is taken down, loses a session to a thief who
changes the address, gets the account back, writes in spaces, and deletes it. Then somebody else has the name, and a thief of their own. The operator gives that account other
names, while the PLC directory is slow, fails, or never says that it has the operation. At last the operator deletes some accounts, and each time the process
is killed while that goes on.
Between the scenes the process is killed or stopped, and the next one has to know all that this one said. The PLC directory, the mail server and all
others are the proxy in tools/rig/crash/wire.py, on loopback. It takes a minute, as nobody waits less than twelve seconds for the directory. The exit status is 1 if something was wrong, or if there were
more or fewer checks than CHECKS, so that a scene that is left out can't pass.
"""

import argparse
import asyncio
import base64
import json
import os
import pathlib
import random
import re
import shutil
import signal
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "tools/rig/crash"), str(ROOT / "tools")]

import paths  # noqa: E402
from server import Server, free_port  # noqa: E402
from wire import Client, Frame, World, consume  # noqa: E402

RIG = pathlib.Path(os.environ.get("RIG", paths.WORK / "rig/build"))
SCRATCH = pathlib.Path(os.environ.get("TMPDIR", RIG.parent / "tmp")) / "life"
PNG = b"\x89PNG\r\n\x1a\n" + bytes(range(200))
NOTE = "com.example.life.note"
CHECKS = 260
KILLS = 8

A = "com.atproto.admin."
I = "com.atproto.identity."
M = "com.atproto.memberspace."
P = "com.atproto.space."
R = "com.atproto.repo."
S = "com.atproto.server."
Y = "com.atproto.sync."


class Directory(World):
    """Notes each operation that it gets."""

    def __init__(self):
        super().__init__(random.Random(1))
        self.sent = []
        # What syncers and hosts of spaces were told, and whether they answer. If they don't, the server waits until it is killed.
        self.told, self.are_there = [], asyncio.Event()
        self.are_there.set()
        # By `GET` and `POST`: an answer instead of its own, before it has looked at the question, and what it waits for with its own answer.
        self.instead, self.until = {}, {}

    def answer(self, method, target, body):
        if "/xrpc/com.atproto.space." in target:
            said = json.loads(body)
            if target.endswith(".confirmRegistration"):
                return 200, {"challenge": said["challenge"]}, ""
            self.told.append((target.removeprefix("https://").replace("/xrpc/com.atproto.space.", " "), said))
            return 200, {}, ""
        if not target.startswith("https://plc.test/"):
            return super().answer(method, target, body)
        if method in self.instead:
            return self.instead[method], {"message": "not now"}, ""
        if method == "POST":
            self.sent.append((json.loads(body)["type"], target.removeprefix("https://plc.test/").replace("%3A", ":")))
        return super().answer(method, target, body)

    async def arrive(self, method, target, body):
        await super().arrive(method, target, body)
        if "/xrpc/com.atproto.space.notify" in target:
            if not self.are_there.is_set():
                # Whoever asked has gone by the time that this one is back.
                await self.are_there.wait()
                raise EOFError

    async def leave(self, method, target, body):
        if target.startswith("https://plc.test/") and method in self.until:
            await self.until[method].wait()


class Life:
    def __init__(self, binary):
        shutil.rmtree(SCRATCH, ignore_errors=True)
        SCRATCH.mkdir(parents=True)
        self.binary, self.bad, self.steps = binary, 0, 0

    async def begin(self):
        self.world = Directory()
        self.server = Server(self.binary, SCRATCH, free_port(), await self.world.start())
        self.server.environment |= {"DIAMONDBACK_INVITE_REQUIRED": "true", "DIAMONDBACK_SPACES": "true"}
        await self.start()

    async def start(self):
        if await self.server.start() is None:
            sys.exit(f"the server doesn't start: see {self.server.log}")
        self.client = Client(self.server.port, "10.1.0.1")

    async def next_life(self, which):
        """The process ends, by a kill or in good order, and another one begins."""
        self.client.close()
        self.server.signal(which)
        code = await self.server.end()
        self.check("the process ends", code, -signal.SIGKILL if which == signal.SIGKILL else 0)
        await self.start()

    def check(self, what, found, expected):
        self.steps += 1
        if found != expected:
            self.bad += 1
            print(f"WRONG  {what}\n         expected {expected!r}\n         found    {found!r}")

    async def post(self, what, method, body, token, expected=200):
        """`expected`: 200, or the status, name and message of an error."""
        return self.look(what, await self.client.post(method, body, token), expected)

    async def get(self, what, method, token, expected=200, **params):
        return self.look(what, await self.client.get(method, token, **params), expected)

    def look(self, what, answer, expected):
        found = 200 if answer.status == 200 else (answer.status, answer.error)
        self.check(what, found, expected)
        return answer.json() if answer.status == 200 and answer.body else {}

    async def news(self, count):
        """The kinds of the first so many events, by a reader who starts at the oldest."""
        frames = []

        def saw(payload):
            frame = Frame(payload)
            frames.append(f"{frame.kind} {frame.did}" + (f" {frame.status}" if frame.kind == "#account" else ""))
            return len(frames) == count

        try:
            await asyncio.wait_for(consume(self.server.port, 0, saw), 5)
        except TimeoutError:
            pass
        return frames


def note(did, text):
    return {"repo": did, "collection": NOTE, "rkey": text, "record": {"$type": NOTE, "text": text}}


def new(handle, code):
    named = {"inviteCode": code} if code else {}
    return {"handle": f"{handle}.pds.test", "email": f"{handle}@mail.test", "password": f"the password of {handle}"} | named


def token_id(pair):
    """What a client can't guess about a refresh token. The times in it are those of the answer."""
    claims = pair["refreshJwt"].split(".")[1]
    return json.loads(base64.urlsafe_b64decode(claims + "=" * (-len(claims) % 4)))["jti"]


def files_of(content):
    return [str(path) for path in (SCRATCH / "data").rglob("*") if path.is_file() and path.read_bytes() == content]


async def spaces(life, did, token):
    """A space of the account's own with a syncer, and one that somebody hosts at another server. What was said to be done is there after each kill, and those who have to hear of it hear it."""
    world = life.world
    # A key of P-256. Nobody uses it here.
    key = "did:key:zDnaekfHE95zH9zNZVQESc5UqrAWXn3ZzLie47tGTWosqZGo7"
    host = "did:web:host.test"
    world.documents["https://host.test/.well-known/did.json"] = {"id": host, "service": [{"id": "#atproto_pds", "type": "AtprotoPersonalDataServer", "serviceEndpoint": "https://host.test"}]}

    async def heard(count):
        """What the others have been told by now, once it is so much."""
        for _ in range(1500):
            if len(world.told) >= count:
                break
            await asyncio.sleep(0.01)
        told, world.told = world.told, []
        return [(target, said.get("update", said).get("$type", "").rpartition("#")[2] or said.get("repo")) for target, said in told]

    policy = {"$type": "com.atproto.memberspace.policy", "publicRead": True}
    space = (await life.post("a space", P + "createSpace", {"spaceType": "com.example.life.space", "skey": "main", "policy": policy}, token)).get("space")
    life.check("its name", space, f"at:space/{did}/com.example.life.space/main")
    blob = life.look("a file for it", await life.client.post(R + "uploadBlob", b"only for some", token, kind="text/plain"), 200)["blob"]
    record = {"space": space, "repo": did, "collection": NOTE, "rkey": "in-space", "record": {"$type": NOTE, "text": "one", "file": blob}}
    made = await life.post("a record in it", P + "createRecord", record, token)
    await life.post("a member", M + "putMembers", {"space": space, "members": [{"did": host, "read": True, "write": True}]}, token)
    sync = {"space": space, "credentialKey": key, "notify": {"endpoint": "https://syncer.test", "token": "t"}}
    life.check("a syncer gets a credential", "credential" in await life.post("a syncer", P + "authorizeSpaceSync", sync, None), True)
    await life.next_life(signal.SIGKILL)

    # ---- What was said to be there is there, for whom it is
    mine = {"space": space, "repo": did}
    found = await life.get("the record", P + "getRecord", token, **mine, collection=NOTE, rkey="in-space")
    life.check("the record's CID", (found.get("cid"), found.get("value")), (made["cid"], record["record"]))
    cid = blob["ref"]["$link"]
    got = await life.client.get(P + "getBlob", token, **mine, cid=cid)
    life.check("the file", (got.status, got.body), (200, b"only for some"))
    await life.get("the file, in public", Y + "getBlob", None, (400, "BlobNotFound: Blob not found"), did=did, cid=cid)
    await life.get("the record, in public", R + "getRecord", None, (400, f"RecordNotFound: Could not locate record: at://{did}/{NOTE}/in-space"), repo=did, collection=NOTE, rkey="in-space")
    await life.get("the record, by nobody", P + "getRecord", None, (401, "AuthMissing: Authentication Required"), **mine, collection=NOTE, rkey="in-space")
    members = await life.get("the members", M + "listMembers", token, space=space)
    life.check("the member", members.get("members"), [{"did": host, "read": True, "write": True}])

    # ---- Nobody answers, and the process is killed while it waits. The next one tells them.
    world.are_there.clear()
    there = {"space": f"at:space/{host}/com.example.life.space/main", "repo": did, "collection": NOTE, "rkey": "two", "record": {"$type": NOTE, "text": "two"}}
    await life.post("a record in somebody else's", P + "createRecord", there, token)
    await asyncio.sleep(0.3)
    life.check("nobody has heard anything", world.told, [])
    await life.next_life(signal.SIGKILL)
    world.are_there.set()
    life.check("the host hears of it", await heard(1), [("host.test notifyRepoUpdate", did)])
    await life.post("another record", P + "createRecord", record | {"rkey": "three", "record": {"$type": NOTE, "text": "three"}}, token)
    life.check("the syncer hears of it", await heard(1), [("syncer.test notifySpaceUpdate", "repoWrite")])

    # ---- Out as files, and in again
    files = [(await life.client.get(P + name, token, **params)) for name, params in (("exportSpaceMeta", {"space": space}), ("getRepo", mine))]
    life.check("the files", [(file.status, file.body[:2]) for file in files], [(200, b"*l")] * 2)
    before = await life.get("the commit", P + "getLatestCommit", token, **mine)
    await life.post("clears its repository", P + "clearRecords", mine, token)
    life.check("the syncer hears of that", await heard(1), [("syncer.test notifySpaceUpdate", "repoWrite")])
    await life.next_life(signal.SIGKILL)
    listed = await life.get("the records", P + "listRecords", token, **mine)
    life.check("there are none", listed.get("records"), [])
    for name, file in zip(("importSpaceMeta", "importRepo"), files):
        life.look(name, await life.client.post(P + name, file.body, token, kind="application/vnd.dasl.star"), 200)
    await life.next_life(signal.SIGKILL)
    after = await life.get("the commit after that", P + "getLatestCommit", token, **mine)
    life.check("the same records", after.get("commit", {}).get("data"), before.get("commit", {}).get("data"))
    # The file went with the last record that named it.
    life.look("the file once more", await life.client.post(R + "uploadBlob", b"only for some", token, kind="text/plain"), 200)
    got = await life.client.get(P + "getBlob", token, **mine, cid=cid)
    life.check("the file is there again", (got.status, got.body), (200, b"only for some"))

    # ---- The space goes, and whoever is told of its writes has to hear that
    world.are_there.clear()
    await life.post("deletes the space", P + "deleteSpace", {"space": space}, token)
    await asyncio.sleep(0.3)
    await life.next_life(signal.SIGKILL)
    world.are_there.set()
    life.check("the syncer hears that too", await heard(1), [("syncer.test notifySpaceUpdate", "spaceDeleted")])
    await life.post("the syncer asks once more", P + "authorizeSpaceSync", sync, None, (400, "SpaceDeleted: Space has been deleted"))
    left = await life.get("the spaces that are left", P + "listSpaces", token)
    life.check("that of the other one", [one["space"] for one in left.get("spaces", [])], [there["space"]])
    for _ in range(1000):
        if not files_of(b"only for some"):
            break
        await asyncio.sleep(0.01)
    life.check("its file goes", files_of(b"only for some"), [])


async def live(life):
    admin, sent = life.server.admin, life.world.sent
    unavailable = (400, "InvalidInviteCode: Provided invite code not available")
    taken_down = (401, "AccountTakedown: Account has been taken down")

    # ---- A code, and who may make one
    one = {"useCount": 1}
    refused = (401, "AuthenticationRequired: Authentication Required")
    await life.post("a code without the admin's password", S + "createInviteCode", one, None, refused)
    await life.post("a code with another password", S + "createInviteCode", one, "Basic YWRtaW46eA==", refused)
    code = (await life.post("a code", S + "createInviteCode", one, admin))["code"]
    await life.next_life(signal.SIGKILL)

    # ---- The sign-up
    await life.post("a sign-up without a code", S + "createAccount", new("alice", None), None, (400, "InvalidInviteCode: No invite code provided"))
    await life.post("a sign-up with another code", S + "createAccount", new("alice", "pds-test-aaaaa-bbbbb"), None, unavailable)
    life.check("nothing goes to the directory for those", sent, [])
    alice = await life.post("the sign-up", S + "createAccount", new("alice", code), None)
    did = alice["did"]
    life.check("one new DID", sent, [("plc_operation", did)])
    await life.post("the code once more", S + "createAccount", new("bob", code), None, unavailable)
    await life.next_life(signal.SIGKILL)
    await life.post("the code after a kill", S + "createAccount", new("bob", code), None, unavailable)
    await life.post("a code with the user's token", S + "createInviteCode", one, alice["accessJwt"], refused)
    life.check("still one DID", sent, [("plc_operation", did)])
    found = await life.get("whose the handle is", I + "resolveHandle", None, handle="alice.pds.test")
    life.check("the handle's DID", found.get("did"), did)

    # ---- Sessions
    wrong = (401, "AuthenticationRequired: Invalid identifier or password")
    await life.post("another password", S + "createSession", {"identifier": "alice.pds.test", "password": "x"}, None, wrong)
    for name in ("alice.pds.test", "ALICE@mail.test", did):
        session = await life.post(f"signs in as {name}", S + "createSession", {"identifier": name, "password": "the password of alice"}, None)
        life.check("their DID", session.get("did"), did)
    first = await life.post("the first session goes on", S + "refreshSession", None, alice["refreshJwt"])
    await life.next_life(signal.SIGKILL)
    again = await life.post("the same after a kill", S + "refreshSession", None, alice["refreshJwt"])
    life.check("has the same successor", token_id(again), token_id(first))
    await life.post("the successor", S + "refreshSession", None, first["refreshJwt"])
    await life.post("signs out", S + "deleteSession", None, session["refreshJwt"])
    await life.next_life(signal.SIGKILL)
    revoked = (400, "ExpiredToken: Token has been revoked")
    await life.post("a session that was ended", S + "refreshSession", None, session["refreshJwt"], revoked)

    # ---- Records and a blob
    token = first["accessJwt"]
    made = await life.post("a record", R + "createRecord", note(did, "one"), token)
    blob = life.look("a blob", await life.client.post(R + "uploadBlob", PNG, token, kind="image/png"), 200)["blob"]
    picture = note(did, "two")
    picture["record"]["picture"] = blob
    await life.post("a record with the blob", R + "createRecord", picture, token)
    await life.post("somebody else's repository", R + "createRecord", note("did:plc:" + "a" * 24, "x"), token, (403, "AccountNotFound: Account not found"))
    await life.next_life(signal.SIGKILL)
    found = await life.get("the record", R + "getRecord", None, repo="alice.pds.test", collection=NOTE, rkey="one")
    life.check("the record's CID", (found.get("cid"), found.get("value")), (made["cid"], note(did, "one")["record"]))
    got = await life.client.get(Y + "getBlob", did=did, cid=blob["ref"]["$link"])
    life.check("the blob", (got.status, got.body, len(files_of(PNG))), (200, PNG, 1))
    begun = [f"#identity {did}", f"#account {did} active", f"#commit {did}", f"#sync {did}", f"#commit {did}", f"#commit {did}"]
    life.check("the firehose from its start", await life.news(6), begun)

    # ---- Off and on
    await life.post("turns the account off", S + "deactivateAccount", {}, token)
    await life.next_life(signal.SIGKILL)
    off = (401, "AccountDeactivated: Account is deactivated")
    await life.post("a record when it is off", R + "createRecord", note(did, "off"), token, off)
    gone = (400, f"RepoDeactivated: Repo has been deactivated: {did}")
    await life.get("a stranger asks for the repository", Y + "getLatestCommit", None, gone, did=did)
    await life.get("a stranger asks for the handle", I + "resolveHandle", None, (400, "HandleNotFound: Unable to resolve handle"), handle="alice.pds.test")
    session = await life.post("signs in all the same", S + "createSession", {"identifier": did, "password": "the password of alice"}, None)
    life.check("is told that it is off", (session.get("active"), session.get("status")), (False, "deactivated"))
    await life.post("turns it on", S + "activateAccount", None, session["accessJwt"])
    await life.next_life(signal.SIGTERM)
    await life.post("a record when it is on", R + "createRecord", note(did, "on"), token)

    # ---- A takedown
    subject = {"$type": "com.atproto.admin.defs#repoRef", "did": did}
    await life.post("a takedown by the user", A + "updateSubjectStatus", {"subject": subject, "takedown": {"applied": True}}, token, (401, "UntrustedIss: Untrusted issuer"))
    await life.post("a takedown", A + "updateSubjectStatus", {"subject": subject, "takedown": {"applied": True, "ref": "7"}}, admin)
    await life.next_life(signal.SIGKILL)
    sign_in = {"identifier": did, "password": "the password of alice"}
    await life.post("signs in when it is down", S + "createSession", sign_in, None, taken_down)
    await life.post("the session when it is down", S + "refreshSession", None, session["refreshJwt"], taken_down)
    await life.post("a record when it is down", R + "createRecord", note(did, "down"), token, taken_down)
    status = await life.get("what the admin sees", A + "getSubjectStatus", admin, did=did)
    life.check("the takedown's text", status.get("takedown"), {"applied": True, "ref": "7"})
    await life.post("the takedown ends", A + "updateSubjectStatus", {"subject": subject, "takedown": {"applied": False}}, admin)
    await life.next_life(signal.SIGKILL)
    await life.post("the old session is over", S + "refreshSession", None, session["refreshJwt"], revoked)
    session = await life.post("signs in again", S + "createSession", sign_in, None)

    # ---- Another address, by somebody who only has a session, and the way back
    thief = session["accessJwt"]
    mails = life.world.mails
    before = len(mails)
    made = await life.post("an app password for later", S + "createAppPassword", {"name": "thief"}, thief)
    later = {"identifier": did, "password": made.get("password")}
    await life.post("another address", S + "updateEmail", {"email": "thief@mail.test"}, thief)
    # Whoever takes over sends the warning, if this process didn't.
    await life.next_life(signal.SIGKILL)
    for _ in range(1000):
        if "alice@mail.test" in mails:
            break
        await asyncio.sleep(0.01)
    life.check("only the old address hears of it", (len(mails) - before, "alice@mail.test" in mails), (1, True))
    warning = {"email": "alice@mail.test", "token": mails.pop("alice@mail.test", "")}
    held = "InvalidRequest: The email address of this account was changed lately, without a code from the one before."
    for name in ("alice@mail.test", "thief@mail.test"):
        answer = await life.client.post(S + "requestPasswordReset", {"email": name}, None)
        life.check(f"a new password by {name}", (answer.status, answer.error.startswith(held)), (400, True))
    answer = await life.client.post(S + "requestAccountDelete", None, thief)
    life.check("a code to delete it", (answer.status, answer.error.startswith(held)), (400, True))
    life.check("no mail for any of these", (len(mails), life.world.resets), (before, {}))
    await life.next_life(signal.SIGKILL)
    session = await life.post("signs in with the old address", S + "createSession", sign_in | {"identifier": "alice@mail.test"}, None)
    asked = await life.post("asks to change it", S + "requestEmailUpdate", None, session["accessJwt"])
    life.check("is told to enter a code", (asked.get("tokenRequired"), mails.pop("thief@mail.test", None) is not None), (True, True))
    elsewhere = (400, "InvalidRequest: This code only puts back the email address that it was sent to")
    await life.post("the code for another address", S + "updateEmail", warning | {"email": "x@mail.test"}, session["accessJwt"], elsewhere)
    await life.post("puts it back", S + "updateEmail", warning, session["accessJwt"])
    await life.next_life(signal.SIGKILL)
    await life.post("the app password still works", S + "createSession", later, None)
    await life.post("puts it back once more", S + "updateEmail", warning, session["accessJwt"], (400, "InvalidToken: Token is invalid"))
    found = await life.get("the session says so", S + "getSession", session["accessJwt"])
    life.check("it is confirmed", (found.get("email"), found.get("emailConfirmed")), ("alice@mail.test", True))
    await life.post("asks for a new password", S + "requestPasswordReset", {"email": "alice@mail.test"}, None)
    # The same as before, so the rest of this can use it.
    await life.post("a new password", S + "resetPassword", {"token": life.world.resets.pop("alice@mail.test", ""), "password": sign_in["password"]}, None)
    await life.next_life(signal.SIGKILL)
    await life.post("the thief's session is over", S + "refreshSession", None, session["refreshJwt"], revoked)
    await life.post("so is the app password", S + "createSession", later, None, (401, "AuthenticationRequired: Invalid identifier or password"))
    await life.post("and they make no other", S + "createAppPassword", {"name": "more"}, thief, revoked)
    await life.post("and changes no address", S + "updateEmail", {"email": "thief@mail.test"}, thief, revoked)
    session = await life.post("signs in after that", S + "createSession", sign_in, None)

    await spaces(life, did, session["accessJwt"])

    # ---- The end
    await life.post("asks for a code to delete the account", S + "requestAccountDelete", None, session["accessJwt"])
    await life.next_life(signal.SIGKILL)
    mailed = life.world.mails.get("alice@mail.test", "")
    end = {"did": did, "password": "the password of alice", "token": mailed}
    await life.post("another code", S + "deleteAccount", end | {"token": "AAAAA-BBBBB"}, None, (400, "InvalidToken: Token is invalid"))
    await life.post("another password", S + "deleteAccount", end | {"password": "x"}, None, (401, "AuthenticationRequired: Invalid did or password"))
    await life.post("deletes the account", S + "deleteAccount", end, None)
    # The file goes after the answer. The next start would find it too.
    for _ in range(500):
        if not files_of(PNG):
            break
        await asyncio.sleep(0.01)
    life.check("the blob's file goes", files_of(PNG), [])
    await life.next_life(signal.SIGKILL)
    await life.post("signs in when it is gone", S + "createSession", sign_in, None, wrong)
    await life.post("a record when it is gone", R + "createRecord", note(did, "gone"), session["accessJwt"], (403, "AccountNotFound: Account not found"))
    await life.get("the repository", Y + "getLatestCommit", None, (400, f"RepoNotFound: Could not find repo for DID: {did}"), did=did)
    got = await life.client.get(Y + "getBlob", did=did, cid=blob["ref"]["$link"])
    life.check("the blob is gone", got.status, 400)
    news = await life.news(100)
    life.check("the firehose tells of the end", news[-1:], [f"#account {did} deleted"])
    life.check("nobody ends the DID", sent, [("plc_operation", did)])

    # The name is free, for another account.
    code = (await life.post("a second code", S + "createInviteCode", one, admin))["code"]
    second_code = (await life.post("a third, for nobody", S + "createInviteCode", one, admin))["code"]
    second = await life.post("a new account with the old name", S + "createAccount", new("alice", code), None)
    life.check("another DID", (second.get("did") != did, [kind for kind, _ in sent]), (True, ["plc_operation"] * 2))
    await life.get("has none of the records", R + "getRecord", None, (400, "RecordNotFound: Could not locate record: " + f"at://{second.get('did')}/{NOTE}/one"), repo="alice.pds.test", collection=NOTE, rkey="one")

    # ---- Somebody with a session of that one keeps sending the address that it has, while the owner asks for a new password
    await life.post("asks for a new password", S + "requestPasswordReset", {"email": "alice@mail.test"}, None)
    mailed = life.world.resets.pop("alice@mail.test", "")
    for _ in range(3):
        await life.post("the same address", S + "updateEmail", {"email": "Alice@mail.test"}, second["accessJwt"])
    await life.next_life(signal.SIGKILL)
    await life.post("the same address after a kill", S + "updateEmail", {"email": "alice@mail.test"}, second["accessJwt"])
    await life.post("another password for the new account", S + "resetPassword", {"token": mailed, "password": "nobody knows"}, None)
    await life.post("ends that session", S + "refreshSession", None, second["refreshJwt"], revoked)
    await life.post("signs in with it", S + "createSession", {"identifier": "alice@mail.test", "password": "nobody knows"}, None)

    # ---- The operator gives an account another name, while the directory is slow, fails or says nothing
    his, world = second["did"], life.world
    owners = await life.post("the owner's session", S + "createSession", {"identifier": his, "password": "nobody knows"}, None)

    async def name(name):
        """On a connection of its own, as others ask meanwhile."""
        client = Client(life.server.port, "10.1.0.3")
        try:
            return await client.post(A + "updateAccountHandle", {"did": his, "handle": f"{name}.pds.test"}, admin)
        finally:
            client.close()

    async def is_called(what, now, count):
        """By our rows, for whoever asks, and how many operations the directory has got since."""
        account = await life.get(f"{what}: the account", A + "getAccountInfo", admin, did=his)
        whose = await life.client.get(I + "resolveHandle", handle=f"{now}.pds.test")
        found = (account.get("handle"), whose.status == 200 and whose.json()["did"], len(sent) - operations)
        life.check(f"{what}: the name", found, (f"{now}.pds.test", his, count))

    async def has_got(count):
        while len(sent) - operations < count:
            await asyncio.sleep(0.01)

    operations = len(sent)
    # The directory has the operation, and takes its time to say so.
    world.until["POST"] = asyncio.Event()
    slow = asyncio.create_task(name("slow"))
    await has_got(1)
    await is_called("while it takes its time", "alice", 1)
    other = Client(life.server.port, "10.1.0.2")
    busy = (400, "InvalidRequest: Another request is changing the identity of this account")
    life.look("the owner at that moment", await other.post(I + "updateHandle", {"handle": "quick.pds.test"}, owners["accessJwt"]), busy)
    life.look("a record at that moment", await other.post(R + "createRecord", note(his, "slow"), owners["accessJwt"]), 200)
    life.look("somebody else who wants it", await other.post(S + "createAccount", new("slow", second_code), None), (400, "InvalidRequest: Handle already taken: slow.pds.test"))
    other.close()
    world.until.pop("POST").set()
    life.look("a slow directory", await slow, 200)
    await is_called("a slow directory", "slow", 1)

    # It has the operation, and never says so. When it is asked again it says what it has.
    world.until["POST"] = asyncio.Event()
    life.look("a directory that says nothing", await name("silent"), 200)
    world.until.pop("POST").set()
    await is_called("a directory that says nothing", "silent", 2)

    # The same, and then it fails. So nobody knows, and the next request finds the name there.
    world.until["POST"] = asyncio.Event()
    lost = asyncio.create_task(name("lost"))
    await has_got(3)
    world.instead["GET"] = 500
    life.look("a directory that goes away", await lost, (500, "InternalServerError: Internal Server Error"))
    world.until.pop("POST").set()
    world.instead.clear()
    await is_called("a directory that goes away", "silent", 3)
    life.look("once it is back", await name("lost"), 200)
    await is_called("once it is back", "lost", 3)

    # It doesn't take the operation, or says nothing of the last one.
    for what, status, said in [("POST", 400, (400, "InvalidRequest: not now")), ("POST", 500, (502, "UpstreamFailure: not now")), ("GET", 500, (502, "UpstreamFailure: not now"))]:
        world.instead[what] = status
        life.look(f"{status} to a {what}", await name("never"), said)
        world.instead.clear()
        await is_called(f"{status} to a {what}", "lost", 3)

    # We are killed when it has the operation.
    world.until["POST"] = asyncio.Event()
    asked = asyncio.create_task(name("killed"))
    await has_got(4)
    await life.next_life(signal.SIGKILL)
    await asyncio.gather(asked, return_exceptions=True)
    world.until.pop("POST").set()
    # The next process finds out by itself what the directory has, and says so.
    for _ in range(600):
        if (await life.client.get(I + "resolveHandle", handle="killed.pds.test")).status == 200:
            break
        await asyncio.sleep(0.05)
    await is_called("after a kill", "killed", 4)
    life.look("the same once more", await name("killed"), 200)
    await is_called("the same once more", "killed", 4)

    # ---- The operator deletes accounts, and each time the process is killed at another moment of that
    left, late = [], 0
    for number in range(KILLS):
        name, bytes_ = f"gone{number}", PNG + bytes([number])
        code = (await life.post("a code for one that goes", S + "createInviteCode", one, admin))["code"]
        made = await life.post("one that goes", S + "createAccount", new(name, code), None)
        its, token = made["did"], made["accessJwt"]
        blob = life.look("its blob", await life.client.post(R + "uploadBlob", bytes_, token, kind="image/png"), 200)["blob"]
        picture = note(its, "two")
        picture["record"]["picture"] = blob
        await life.post("its record", R + "createRecord", picture, token)
        asked = asyncio.ensure_future(life.client.post(A + "deleteAccount", {"did": its}, admin))
        await asyncio.sleep(number * 0.0001)
        life.server.signal(signal.SIGKILL)
        await life.server.end()
        has_file = files_of(bytes_) != []
        await life.next_life(signal.SIGKILL)
        await asyncio.gather(asked, return_exceptions=True)
        client, keys = life.client, new(name, None)
        answers = [
            await client.get(A + "getAccountInfo", admin, did=its),
            await client.get(I + "resolveHandle", handle=keys["handle"]),
            await client.post(S + "createSession", {"identifier": keys["email"], "password": keys["password"]}),
            await client.post(S + "refreshSession", None, made["refreshJwt"]),
            await client.get(R + "getRecord", repo=its, collection=NOTE, rkey="two"),
            await client.get(Y + "getBlob", did=its, cid=blob["ref"]["$link"]),
        ]
        found = {answer.status == 200 for answer in answers}
        life.check(f"all of {name} is there after the kill, or nothing", len(found), 1)
        left.append((its, bytes_, True in found))
        late += has_file and True not in found
    news = await life.news(1000)
    life.check("the firehose has the end of those that are gone", [f"#account {its} deleted" not in news for its, _, _ in left], [is_left for _, _, is_left in left])
    print(f"{KILLS} kills while an account was deleted: {sum(is_left for _, _, is_left in left)} are still there, and {late} are gone but had their files yet")
    for its, _, _ in left:
        await life.post("the operator deletes it once more", A + "deleteAccount", {"did": its}, admin)
        await life.get("nobody has it", A + "getAccountInfo", admin, (400, "NotFound: Account not found"), did=its)
    for _ in range(500):
        if not any(files_of(bytes_) for _, bytes_, _ in left):
            break
        await asyncio.sleep(0.01)
    life.check("their files go", [files_of(bytes_) for _, bytes_, _ in left], [[]] * KILLS)

    life.client.close()
    life.server.signal(signal.SIGTERM)
    life.check("the end in good order", await life.server.end(), 0)
    # Each start says that no AppView is set. The rest is about the directory when it said nothing, or 500.
    said = {re.sub(r"\d+ \(", "N (", line) for line in life.server.said() if "there is no AppView" not in line}
    directory = {
        "requests refused since the last such line: N (an answer from another server, or from the egress proxy, took too long)",
        "internal error: the PLC directory can't be reached, or didn't answer",
        'the PLC directory answered 500: "not now"',
        f"the DID of {his} was changed, and this server hadn't heard of it yet. Now it has",
    }
    life.check("the log says nothing else", said, directory)


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=pathlib.Path, default=RIG / "target/debug/diamondback")
    life = Life(parser.parse_args().binary)
    await life.begin()
    try:
        await live(life)
    finally:
        life.server.signal(signal.SIGKILL)
    print(f"{life.steps} checks of {CHECKS}, {life.bad} wrong")
    sys.exit(1 if life.bad or life.steps != CHECKS else 0)


asyncio.run(main())
