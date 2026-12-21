#!/usr/bin/env python3
"""What the operator does with an account, against what others do with it at the same moment.

    tools/surface/races.py [--rounds N] [--seed N] [--control] BINARY

In each round and scene the operator does one thing to an account of its own, and at some moment of that somebody with a session, or a newcomer, does others. Then it
looks at what is left, which has to be what some order of these would leave. Take tools/rig/races.sh's `pauses` as BINARY, whose store waits before it looks at a batch:
with the usual program these things hardly ever meet. With its control, `pauses-unchecked`, every scene should find something, or it says nothing. `--control` turns
the exit status round for that: it is 0 if each scene did.
"""

import argparse
import asyncio
import collections
import os
import pathlib
import random
import shutil
import signal
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "tools/rig/crash"), str(ROOT / "tools")]

import paths  # noqa: E402
from server import Server, free_port  # noqa: E402
from wire import Client, Frame, World, consume  # noqa: E402

SCRATCH = pathlib.Path(os.environ.get("TMPDIR", paths.WORK / "rig/tmp")) / "races"
A, I, R, S, Y = "com.atproto.admin.", "com.atproto.identity.", "com.atproto.repo.", "com.atproto.server.", "com.atproto.sync."
NOTE = "com.example.race.note"


class Person:
    def __init__(self, name, session):
        self.name, self.did, self.token, self.refresh = name, session["did"], session["accessJwt"], session["refreshJwt"]
        self.email, self.password = f"{name}@mail.test", f"the password of {name}"


class Races:
    def __init__(self, args):
        self.random, self.count = random.Random(args.seed), 0
        self.wrong, self.met = collections.Counter(), collections.Counter()
        shutil.rmtree(SCRATCH, ignore_errors=True)
        SCRATCH.mkdir(parents=True)
        self.binary, self.deleted = args.binary, []

    async def begin(self):
        self.world = World(random.Random(1))
        self.server = Server(self.binary, SCRATCH, free_port(), await self.world.start())
        self.server.environment["DIAMONDBACK_INVITE_REQUIRED"] = "true"
        if await self.server.start() is None:
            sys.exit(f"the server doesn't start: {self.server.said()[-3:]}")
        self.admin = self.server.admin
        self.client = Client(self.server.port, "10.1.0.1")
        self.door = (await self.good(self.client.post(S + "createInviteCode", {"useCount": 1_000_000}, self.admin)))["code"]

    async def good(self, asked):
        answer = await asked
        assert answer.status == 200, (answer.status, answer.body)
        return answer.json() if answer.body else {}

    def name(self, what="somebody"):
        self.count += 1
        return f"{what}{self.count}"

    def new(self, name, code=None, **more):
        return {"handle": f"{name}.pds.test", "email": f"{name}@mail.test", "password": f"the password of {name}", "inviteCode": code or self.door} | more

    async def person(self):
        name = self.name()
        return Person(name, await self.good(self.client.post(S + "createAccount", self.new(name))))

    async def info(self, person):
        answer = await self.client.get(A + "getAccountInfo", self.admin, did=person.did)
        return answer.json() if answer.status == 200 else None

    def bad(self, scene, what):
        self.wrong[scene] += 1
        if self.wrong[scene] <= 3:
            print(f"  {scene}: {what}")

    async def together(self, scene, operators, others, late=0.09):
        """All of them at once, each on a connection of its own. The others come within 90 ms, and the operator within `late`. Gives the answers in the same order."""

        async def one(number, asked, wait):
            client = Client(self.server.port, f"10.2.0.{number + 1}")
            await asyncio.sleep(wait)
            answer = await client.post(*asked[:3], **(asked[3] if len(asked) > 3 else {}))
            client.close()
            return answer

        waits = [self.random.random() * late] + [self.random.random() * 0.09 for _ in others]
        answers = await asyncio.gather(*(one(number, asked, wait) for number, (asked, wait) in enumerate(zip([operators, *others], waits))))
        self.met[scene] += any(answer.status == 200 for answer in answers[1:])
        for answer in answers:
            if answer.status >= 500:
                self.bad(scene, f"{answer.status} {answer.body[:200]}")
        return answers

    # ---- The scenes

    async def password(self, scene):
        """Nothing that whoever knew the old password can get opens anything afterwards."""
        x = await self.person()
        phone = (await self.good(self.client.post(S + "createAppPassword", {"name": "phone"}, x.token)))["password"]
        first = await self.good(self.client.post(S + "createSession", {"identifier": x.did, "password": phone}))
        own = {"identifier": x.did, "password": x.password}
        answers = await self.together(scene, (A + "updateAccountPassword", {"did": x.did, "password": "from the operator"}, self.admin), [
            (S + "createAppPassword", {"name": "late"}, x.token),
            (S + "createSession", own, None),
            (S + "createSession", {"identifier": x.did, "password": phone}, None),
            (S + "refreshSession", None, x.refresh),
            (S + "refreshSession", None, first["refreshJwt"]),
            (S + "updateEmail", {"email": f"thief{x.name}@mail.test"}, x.token),
        ])  # fmt: skip
        if answers[0].status != 200:
            return self.bad(scene, f"the operator hears {answers[0].status} {answers[0].error}")
        sessions = [first, {"accessJwt": x.token, "refreshJwt": x.refresh}] + [answer.json() for answer in answers[2:6] if answer.status == 200]
        for session in sessions:
            for asked in (self.client.get(S + "getSession", session["accessJwt"]), self.client.post(S + "refreshSession", None, session["refreshJwt"])):
                if (answer := await asked).status == 200:
                    self.bad(scene, f"a session from before is good: {answer.body[:80]}")
        words = [x.password, phone] + ([answers[1].json()["password"]] if answers[1].status == 200 else [])
        for number, word in enumerate(words):
            if (await self.client.post(S + "createSession", {"identifier": x.did, "password": word})).status != 401:
                self.bad(scene, f"{('the old password', 'the app password', 'the new app password')[number]} is good")
        if (await self.client.post(S + "createSession", {"identifier": x.did, "password": "from the operator"})).status != 200:
            self.bad(scene, "the operator's password isn't good")

    async def deletion(self, scene):
        """All of it goes, whatever comes at the same moment, and nobody hears of it after its end."""
        x, late = await self.person(), self.name("late")
        content = f"the picture of {x.name}".encode()
        record = {"repo": x.did, "collection": NOTE, "record": {"$type": NOTE}}
        answers = await self.together(scene, (A + "deleteAccount", {"did": x.did}, self.admin), [
            (R + "createRecord", record, x.token),
            (R + "uploadBlob", content, x.token, {"kind": "text/plain"}),
            (S + "createAppPassword", {"name": "late"}, x.token),
            (S + "createSession", {"identifier": x.did, "password": x.password}, None),
            (S + "updateEmail", {"email": f"{late}@mail.test"}, x.token),
            (S + "requestPasswordReset", {"email": x.email}, None),
            (I + "updateHandle", {"handle": f"{late}.pds.test"}, x.token),
        ])  # fmt: skip
        if answers[0].status != 200:
            return self.bad(scene, f"the operator hears {answers[0].status} {answers[0].error}")
        if await self.info(x):
            self.bad(scene, "it is still there")
        self.deleted.append((x.did, content))
        # Whoever wants its names gets them, both the old and the new.
        for name in (x.name, late):
            if (answer := await self.client.post(S + "createAccount", self.new(name))).status != 200:
                self.bad(scene, f"{name} isn't free: {answer.error}")

    async def address(self, scene):
        """One of three has the address, and no code from before confirms another one."""
        x, y, name = await self.person(), await self.person(), self.name("wanted")
        email = f"{name}@mail.test"
        await self.good(self.client.post(S + "requestEmailConfirmation", None, x.token))
        answers = await self.together(scene, (A + "updateAccountEmail", {"account": x.did, "email": email}, self.admin), [
            (S + "createAccount", self.new(self.name(), email=email), None),
            (S + "updateEmail", {"email": email}, y.token),
            (S + "confirmEmail", {"email": x.email, "token": self.world.mails[x.email]}, x.token),
            (A + "disableAccountInvites", {"account": x.did}, self.admin),
        ])  # fmt: skip
        got = [answer.status == 200 for answer in answers[:3]]
        if sum(got) != 1:
            self.bad(scene, f"{sum(got)} hear that they have the address: {got}")
        info = await self.info(x)
        if got[0] and (info["email"] != email or "emailConfirmedAt" in info):
            self.bad(scene, f"the operator's address isn't there, or counts as confirmed: {info}")
        if not got[0] and info["email"] != x.email:
            self.bad(scene, f"it has another address than its own: {info}")
        if not info["invitesDisabled"]:
            self.bad(scene, "what somebody else changed at the same time is lost")

    async def handle(self, scene):
        """One of three has the handle, and the directory says of each account what the server says. If the first gives it up for another, a second may have it after that."""
        x, y, name = await self.person(), await self.person(), self.name("wanted")
        handle = f"{name}.pds.test"
        answers = await self.together(scene, (A + "updateAccountHandle", {"did": x.did, "handle": handle}, self.admin), [
            (S + "createAccount", self.new(name), None),
            (I + "updateHandle", {"handle": handle}, y.token),
            (I + "updateHandle", {"handle": f"{self.name('other')}.pds.test"}, x.token),
            (A + "disableAccountInvites", {"account": x.did}, self.admin),
        ])  # fmt: skip
        dids = [x.did, answers[1].json()["did"] if answers[1].status == 200 else None, y.did]
        got = [did for did, answer in zip(dids, answers) if answer.status == 200]
        has_left = x.did in got and (await self.info(x))["handle"] != handle
        if has_left:
            got.remove(x.did)
        resolved = await self.client.get(I + "resolveHandle", handle=handle)
        owner = resolved.json()["did"] if resolved.status == 200 else None
        if len(got) > 1 or owner != next(iter(got), None) or has_left and answers[3].status != 200:
            self.bad(scene, f"{owner} has it, and {got} heard so")
        for person in (x, y):
            info, names = await self.info(person), self.world.operations[person.did]["alsoKnownAs"]
            if names != [f"at://{info['handle']}"]:
                self.bad(scene, f"the directory says {names}, and the server {info['handle']}")
        if not (await self.info(x))["invitesDisabled"]:
            self.bad(scene, "what somebody else changed at the same time is lost")

    async def codes(self, scene):
        """A code that is turned off keeps count of all who came with it, and stays off."""
        x = await self.person()
        code = (await self.good(self.client.post(S + "createInviteCode", {"useCount": 5, "forAccount": x.did}, self.admin)))["code"]
        answers = await self.together(scene, (A + "disableInviteCodes", {"accounts": [x.did]}, self.admin), [(S + "createAccount", self.new(self.name(), code), None) for _ in range(3)], 0.3)
        if answers[0].status != 200:
            return self.bad(scene, f"the operator hears {answers[0].status} {answers[0].error}")
        came = sum(answer.status == 200 for answer in answers[1:])
        found = next(found for found in (await self.info(x))["invites"] if found["code"] == code)
        if (found["disabled"], found["available"], len(found["uses"])) != (True, 5, came):
            self.bad(scene, f"{came} came with it, and it says {found}")

    async def marks(self, scene):
        """Two things that change the same row are both there."""
        x = await self.person()
        subject = {"$type": A + "defs#repoRef", "did": x.did}
        answers = await self.together(scene, (A + "disableAccountInvites", {"account": x.did}, self.admin), [
            (S + "deactivateAccount", {}, x.token),
            (A + "updateSubjectStatus", {"subject": subject, "takedown": {"applied": True, "ref": "x"}}, self.admin),
        ])  # fmt: skip
        info = await self.info(x)
        status = await self.good(self.client.get(A + "getSubjectStatus", self.admin, did=x.did))
        found = info["invitesDisabled"], "deactivatedAt" in info, status["takedown"]["applied"]
        if found != tuple(answer.status == 200 for answer in answers):
            self.bad(scene, f"they heard {[answer.status for answer in answers]}, and there is {found}")

    async def ends(self):
        """What of the deleted accounts can only be seen at the end: their files, and their events."""
        for _ in range(500):
            files = [path for path in (SCRATCH / "data").rglob("*") if path.is_file() and path.read_bytes() in {content for _, content in self.deleted}]
            if not files:
                break
            await asyncio.sleep(0.02)
        if files:
            self.bad("deletion", f"{len(files)} files are left")
        last, dids = {}, {did for did, _ in self.deleted}

        def saw(payload):
            frame = Frame(payload)
            if frame.did in dids:
                last[frame.did] = frame.kind, frame.status

        try:
            await asyncio.wait_for(consume(self.server.port, 0, saw), 5)
        except TimeoutError:
            pass
        for did in dids:
            if last.get(did) != ("#account", "deleted"):
                self.bad("deletion", f"the last event of {did} is {last.get(did)}")


SCENES = ("password", "deletion", "address", "handle", "codes", "marks")


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("binary", type=pathlib.Path)
    parser.add_argument("--rounds", type=int, default=40)
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--control", action="store_true")
    args = parser.parse_args()
    races = Races(args)
    await races.begin()
    try:
        for _ in range(args.rounds):
            for scene in SCENES:
                await getattr(races, scene)(scene)
        await races.ends()
        for line in races.server.said():
            # The last two are of sign-ups that others were faster than.
            if not any(usual in line for usual in ("there is no AppView", "a sign-up failed after its DID was published", "that DID has ended")):
                print(f"  the server says: {line[:300]}")
    finally:
        races.server.signal(signal.SIGKILL)
    for scene in SCENES:
        print(f"{scene}: {args.rounds} rounds, in {races.met[scene]} of them somebody else got something done, {races.wrong[scene]} wrong")
    if args.control:
        sys.exit(1 if any(races.wrong[scene] == 0 for scene in SCENES) else 0)
    sys.exit(1 if races.wrong else 0)


asyncio.run(main())
