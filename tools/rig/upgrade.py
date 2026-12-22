#!/usr/bin/env python3
"""Whether a newer program takes over what an older one has left, and what becomes of the data if somebody goes back.

    tools/rig/upgrade.py OLD NEW [--seed N] [--seconds S] [--keeps-events 60]

OLD and NEW are two programs with the same options. Take both kinds: as they come, and as crash/plants.py builds `small`, so that there are checkpoints
and accounts' files too. That one keeps events for 60 seconds.

It does all of this twice. The older program's last life ends with a SIGTERM the first time and with a SIGKILL the second time.

1. The older one runs three times, with crash.py's clients: accounts, records, blobs, takedowns, deactivations and deletions. It also leaves codes that it
   has mailed, uploads that no record names, invite codes, and a handle that was changed, as far as it can do these.
2. The data are copied. The older program starts on one copy and the newer on another, and both are asked the same: exports, records, lists, blobs,
   sessions, sign-ins, states, and the firehose from its start and from an old cursor. The answers have to be the same, byte for byte, but for
   the order of the blocks in an export: that changes when the store writes the account's file. It says how many such exports there were. It also says
   how many accounts have to refresh their session with the other program, and that nobody has to sign in again is one of its conditions. Apps
   that signed in with an app password are counted apart, on a copy where the first program made them right before.
3. The newer one goes on with the data themselves. crash/check.py looks at everything that the older one ever acknowledged, and at each event that anybody
   saw. Then clients write on, and it is ended and started again, once with each signal.
4. The way back: step 2 with the programs the other way round. If the older one refuses, it has to say why, no file may be another one afterwards, and the newer
   one still has to give the same answers on that copy. If it takes the data, it has to do as well as the newer one, clients write with it, and then
   the newer one goes on once more.

The exit status is 0 if nothing was wrong. An older one that refuses is nothing wrong."""

import argparse
import asyncio
import collections
import copy
import hashlib
import json
import pathlib
import shutil
import signal
import sys
import time
import urllib.parse

HERE = pathlib.Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE / "crash")]

import crash  # noqa: E402
import movers  # noqa: E402
from accounts import COLLECTIONS, Said, Session, token_id  # noqa: E402
from data import read_car  # noqa: E402
from server import free_port  # noqa: E402
from wire import Client, Frame, consume  # noqa: E402

SCRATCH = crash.SCRATCH.parent / "upgrade"
QUIET = 2  # seconds without an event are the end of the firehose


def files_of(folder):
    return {str(path.relative_to(folder)): hashlib.sha256(path.read_bytes()).hexdigest() for path in folder.rglob("*") if path.is_file()}


def says_all_of(older, newer):
    """Whether everything that the older answer says is in the newer one."""
    if isinstance(older, dict) and isinstance(newer, dict):
        return all(name in newer and says_all_of(value, newer[name]) for name, value in older.items())
    return older == newer


def same_blocks(one, other):
    """The store writes the blocks of an account that has a file in another order than those of one that has none yet, and that comes at some moment."""
    (roots, blocks), (roots2, blocks2) = read_car(one), read_car(other)
    return len(one) == len(other) and roots == roots2 and blocks == blocks2


def without_what_is_said_again(frames, since):
    """A server says a minute after an activation once more that the account is active, in three events. A copy that has just started does that too, and one of an older program may not. `since`: when it was made."""
    left, at = [], 0
    while at < len(frames):
        three = [Frame(frame) for frame in frames[at : at + 3]]
        if [frame.kind for frame in three] == ["#account", "#identity", "#sync"] and three[0].status == "active" and len({frame.did for frame in three}) == 1 and three[0].time >= since:
            at += 3
        else:
            left.append(frames[at])
            at += 1
    return left


class Picture:
    """What one program answers about everything that we know of. It runs on a copy of the data."""

    def __init__(self, server, load, cursors):
        self.server, self.load, self.cursors = server, load, cursors
        self.said = {}
        self.events, self.began, self.again = {}, {}, 0

    async def ask(self, client, name, method, token=None, body=None, only=None, **params):
        path = f"/xrpc/{method}?{urllib.parse.urlencode(params)}"
        answer = await (client.ask("GET", path, token=token) if body is None else client.ask("POST", path, body or None, token))
        said = answer.body
        if only and answer.status == 200:
            said = json.dumps({member: answer.json().get(member) for member in only}).encode()
        self.said[method, name] = answer.status, answer.headers.get("content-type"), said
        return answer

    async def pages(self, client, name, method, token=None, **params):
        cursor, number = {}, 0
        while cursor is not None:
            answer = await self.ask(client, f"{name}, page {number}", method, token, **params, **cursor)
            page = answer.json() if answer.status == 200 else {}
            cursor, number = {"cursor": page["cursor"]} if page.get("cursor") else None, number + 1

    async def one(self, client, account):
        load, did, admin = self.load, account.did, self.load.admin
        name = f"{account.handle} {did}"
        for token in (None, admin):
            who = f"{name}{' to the admin' if token else ''}"
            for method in ("getRepo", "getLatestCommit", "getHead", "getCheckout"):
                await self.ask(client, who, f"com.atproto.sync.{method}", token, did=did)
            await self.pages(client, who, "com.atproto.sync.listBlobs", token, did=did, limit=9)
        await self.ask(client, name, "com.atproto.sync.getRepoStatus", did=did)
        await self.ask(client, name, "com.atproto.repo.describeRepo", repo=did)
        await self.ask(client, name, "com.atproto.identity.resolveHandle", handle=account.handle)
        await self.ask(client, name, "com.atproto.admin.getSubjectStatus", admin, did=did)
        for rev in account.revs:
            await self.ask(client, f"{name} since {rev}", "com.atproto.sync.getRepo", admin, did=did, since=rev)
        for collection in COLLECTIONS:
            await self.pages(client, f"{name} {collection}", "com.atproto.repo.listRecords", repo=did, collection=collection, limit=50)
            await self.ask(client, f"{name} {collection}, from the other end", "com.atproto.repo.listRecords", repo=did, collection=collection, limit=7, reverse="true")
        for number, key in enumerate(sorted(account.records)[:80]):
            collection, rkey = key.split("/")
            await self.ask(client, f"{name} {key}", "com.atproto.repo.getRecord", repo=did, collection=collection, rkey=rkey)
            if number < 5:
                await self.ask(client, f"{name} {key}", "com.atproto.sync.getRecord", did=did, collection=collection, rkey=rkey)
        for cid in [*account.blobs, *account.gone_blobs]:
            await self.ask(client, f"{name} {cid}", "com.atproto.sync.getBlob", did=did, cid=cid)
        for cid in account.taken:
            await self.ask(client, f"{name} {cid}", "com.atproto.admin.getSubjectStatus", admin, did=did, blob=cid)
        for number, session in enumerate(account.sessions):
            await self.ask(client, f"{name}, session {number}", "com.atproto.server.getSession", session.access)
            for token, successor in [*session.used[-1:], (session.refresh, None)]:
                answer = await self.ask(client, f"{name}, session {number}{', used' if successor else ''}", "com.atproto.server.refreshSession", token, body=b"", only=("did", "handle"))
                if answer.status == 200 and successor and token_id(answer.json()["refreshJwt"]) != successor:
                    self.load.report.bad("session", f"{self.server.binary}: a used token of {name} has another successor than before")
        for who in (account.handle, account.email, did):
            await self.ask(client, who, "com.atproto.server.createSession", body={"identifier": who, "password": account.password}, only=("did", "handle", "email", "emailConfirmed", "active", "status"))

    async def take(self):
        load, port = self.load, self.server.port
        client = Client(port, "10.5.0.1")
        await self.ask(client, "", "com.atproto.server.describeServer")
        await self.pages(client, "", "com.atproto.sync.listRepos", limit=7)
        waiting = [*load.everyone(), *load.movers.accounts(), *(account for account in load.deleted[-20:])]

        async def work(number):
            mine = Client(port, f"10.5.1.{number + 1}")
            while waiting:
                await self.one(mine, waiting.pop())
            mine.close()

        await asyncio.gather(*(work(number) for number in range(4)), *(self.listen(cursor) for cursor in self.cursors))
        client.close()

    async def listen(self, cursor):
        """The firehose from there on, until nothing comes any more."""
        loop = asyncio.get_running_loop()
        for _ in range(20):
            got, last, error = [], loop.time(), None

            def saw(frame):
                nonlocal last, error
                # The server has chosen the oldest by now. How long that takes after the connection is anybody's guess on a busy machine.
                if not got:
                    self.began[cursor] = time.time()
                got.append(frame)
                last, error = loop.time(), Frame(frame).error

            reading = asyncio.create_task(consume(self.server.port, cursor, saw))
            while not reading.done() and loop.time() < last + QUIET:
                await asyncio.sleep(0.1)
            reading.cancel()
            if not error or error.get("error") != "ConsumerTooSlow":
                break
            # Who begins with the oldest event is right at the limit, and the server may forget what comes next before it has read that. Then it says so, and one begins again.
            self.again += 1
        self.began.setdefault(cursor, time.time())
        self.events[cursor] = got


class Upgrade:
    def __init__(self, args, ending):
        self.args, self.ending = args, ending
        self.run = crash.Run(crash.options().parse_args(["--seed", str(args.seed), "--seconds", str(args.seconds), "--start-kills", "0", "--keeps-events", str(args.keeps_events), "--accounts", str(args.accounts), "--late", str(args.late), "--movers", str(args.movers), *(["--no-oauth"] if args.no_oauth else [])]))
        self.report = self.run.report
        self.folder = SCRATCH / f"{args.seed}-{ending}"
        self.copies = 0

    def copy(self, binary):
        """A server that isn't started yet, on a copy of the data as they are now."""
        self.copies += 1
        server = copy.copy(self.server)
        server.binary, server.port, server.read, server.process = binary, free_port(), 0, None
        server.folder = self.folder / f"copy{self.copies}"
        shutil.copytree(self.folder / "data", server.folder / "data")
        server.log = server.folder / "server.log"
        server.environment = self.server.environment | {"DIAMONDBACK_DATA": str(server.folder / "data"), "DIAMONDBACK_LISTEN": f"127.0.0.1:{server.port}"}
        return server

    async def compare(self, first, second):
        """Both programs on copies of the same data, at the same time. Gives what the second one says if it doesn't start."""
        copied = time.time()
        one, two = self.copy(first), self.copy(second)
        if await one.start() is None:
            self.report.bad("start", f"{first} doesn't start on a copy of its own data: {one.said()[-3:]}")
            return None
        before = files_of(two.folder / "data")
        sent = copy.deepcopy(self.world.operations)
        if await two.start() is None:
            said = two.said()[-4:]
            after = files_of(two.folder / "data")
            changed = sorted(name for name in before.keys() | after.keys() if before.get(name) != after.get(name))
            print(f"  it ends with {two.process.returncode} and says {said}. Files that are another one now, or gone, or new: {changed or 'none'}")
            two.binary = first
            if await two.start() is None:
                self.report.bad("damaged", f"after that {first} doesn't start on that copy any more: {two.said()[-3:]}")
            else:
                await self.look(one, two, copied)
            await self.stop(one, two)
            return said
        await self.look(one, two, copied)
        if self.world.operations != sent:
            self.report.bad("directory", "a start sent something to the PLC directory")
        for text in two.said():
            print(f"  it says: {text[:300]}")
        await self.stop(one, two)
        return None

    async def stop(self, *servers):
        for server in servers:
            server.signal(signal.SIGTERM)
            if status := await server.end():
                self.report.bad("exit", f"{server.binary} ends with {status} after a SIGTERM")
            shutil.rmtree(server.folder / "data")

    async def look(self, one, two, copied):
        load = self.load
        # A few revisions of each account that exports can start from.
        for account in [*load.everyone(), *load.movers.accounts(), *load.deleted]:
            commits = sorted(self.run.checker.story.repos[account.did].commits) if account.did in self.run.checker.story.repos else []
            account.revs = [rev for rev in commits[len(commits) // 2 :][:1] if isinstance(rev, str)]
        cursors = [0] + ([self.run.last_seen] if self.run.last_seen else [])
        first, second = Picture(one, load, cursors), Picture(two, load, cursors)
        await asyncio.gather(first.take(), second.take())
        kinds, more, moved = {}, set(), 0
        # An access token goes on for a while when its session has ended, and a version may be stricter there than another. Who has a session that goes on may
        # have to refresh it: `refreshes` looks at that.
        sessions = {}
        for account in [*load.everyone(), *load.movers.accounts(), *load.deleted]:
            for number, session in enumerate(account.sessions):
                # A takedown that has no answer yet may have happened.
                state = "has ended" if session.is_over else "may have ended" if session.may_be_over or account.unsure else "goes on"
                sessions[f"{account.handle} {account.did}, session {number}"] = state, account
        refused = collections.Counter()
        for key in first.said.keys() | second.said.keys():
            a, b = first.said.get(key), second.said.get(key)
            if a == b:
                continue
            method, name = key
            if a and a[0] in (401, 404, 501) and b"NotImplemented" in a[2] or b and b[0] in (401, 404, 501) and b"NotImplemented" in b[2]:
                continue
            if a and b and a[:2] == b[:2] and (a[1] or "").endswith("ipld.car") and same_blocks(a[2], b[2]):
                moved += 1
                continue
            if a and b and a[:2] == b[:2] and (a[1] or "").startswith("application/json") and says_all_of(json.loads(a[2]), json.loads(b[2])):
                more.add(method)
                continue
            if a and b and method.endswith("getSession"):
                state, account = sessions[name]
                newer, older = (a, b) if one.binary == self.args.new else (b, a)
                said = tuple((answer[0], json.loads(answer[2]).get("error")) for answer in (older, newer))
                # Only these two. Any other pair is a difference, also if both refuse the token.
                if (
                    said == ((200, None), (400, "ExpiredToken")) and (state != "goes on" or account.epoch)
                    or said == ((400, "InvalidRequest"), (401, "AccountTakedown")) and (account.ref or account.unsure)
                ):  # fmt: skip
                    refused[said, state] += 1
                    continue
            kinds.setdefault(method, []).append((name, a and (a[0], a[2][:200]), b and (b[0], b[2][:200])))
        for method, found in sorted(kinds.items()):
            for name, a, b in found[:3]:
                self.report.bad("answer", f"{method} {name}: {a} by {one.binary.name}, {b} by {two.binary.name}")
            print(f"  {len(found)} answers of {method} aren't the same")
        if more:
            print(f"  these say more, and all that was there: {sorted(more)}")
        if moved:
            print(f"  {moved} exports have the same blocks in another order")
        for ((older, newer), state), count in sorted(refused.items(), key=str):
            print(f"  getSession for {count} access tokens whose session {state}: the older one says {older[0]} {older[1] or ''}, and the newer one {newer[0]} {newer[1] or ''}")
        for cursor in cursors:
            # The first frame says perhaps that older ones are gone.
            a, b = (without_what_is_said_again([frame for frame in picture.events[cursor] if b"e#info" not in frame[:20]], copied) for picture in (first, second))
            # Between the two, the oldest may have gone: a whole file of the log at once, if all in it are old enough.
            shorter, longer = sorted((a, b), key=len)
            missing, late = longer[: len(longer) - len(shorter)], max(first.began[cursor], second.began[cursor])
            is_old = self.args.keeps_events < crash.DAY and all(Frame(frame).time < late - self.args.keeps_events + 1 for frame in missing)
            if longer[len(missing) :] != shorter or missing and not is_old or cursor == 0 and not shorter:
                ages = [late - Frame(frame).time for frame in missing]
                same = "the others are the same" if longer[len(missing) :] == shorter else "the others aren't the same"
                self.report.bad("events", f"from cursor {cursor} there are {len(a)} and {len(b)}. The {len(ages)} that only one has are {min(ages, default=0):.1f} to {max(ages, default=0):.1f} s old, and {same}")
        print(f"  asked both for {len(first.said)} answers, {sum(status == 200 for status, _, _ in first.said.values())} of them 200, and for {[len(first.events[cursor]) for cursor in cursors]} events from cursors {cursors}")
        if again := first.again + second.again:
            print(f"  {again} times a consumer that began with the oldest event was told ConsumerTooSlow, and began again")

    async def extras(self):
        """What crash.py's clients don't do."""
        load, client, done = self.load, Client(self.server.port, "10.5.0.2"), []
        accounts = [account for account in load.accounts if account.has_session()]
        if not accounts:
            return done
        code = await client.post("com.atproto.server.createInviteCodes", {"codeCount": 2, "useCount": 3}, load.admin)
        if code.status == 200:
            self.codes += [text for page in code.json()["codes"] for text in page["codes"]]
            done.append("invite codes")
        # Also one that a moderator took down and gave back, which ended the sessions it had.
        for account in {account.did: account for account in accounts[:1] + [account for account in accounts if account.epoch][:1]}.values():
            if (await client.post("com.atproto.server.requestAccountDelete", token=account.token)).status == 200:
                self.mailed[account.did] = account, self.world.mails[account.email]
                done.append("a mailed code")
        # Not one whose token a later program may refuse, see `ask_owner`.
        account = next((account for account in reversed(accounts) if not account.epoch), accounts[-1])
        name = f"renamed{load.number()}"
        answer = await client.post("com.atproto.identity.updateHandle", {"handle": f"{name}.pds.test"}, account.token)
        if answer.status == 200:
            account.name, account.handle = name, f"{name}.pds.test"
            account.told.append(Said("#identity"))
            done.append("another handle")
        elif b"NotImplemented" not in answer.body:
            self.report.bad("extra", f"updateHandle: {answer.status} {answer.error}")
        client.close()
        return done

    async def refreshes(self, client):
        """Who has to refresh their session after the update, and whether they can. That they have to is no fault, but an update after which everybody has to
        should be noticed, and one after which somebody has to sign in again is worse."""
        found = [account for account in self.load.everyone() if not account.is_deleted and not account.status() and account.has_session()]
        # A kill may have cut off the answer to a takedown. Then nobody knows if it happened, and a refresh that is refused is no fault.
        everyone = [account for account in found if not account.unsure]
        some, ended, why = {"everything": 0, "what only the owner may do": 0}, 0, collections.Counter()
        for number, account in enumerate(everyone):
            client.address = f"10.5.1.{number % 250 + 1}"

            async def tried(token):
                usual = await client.get("com.atproto.server.getSession", token)
                # Of the owner's methods the one that changes nothing for an active account.
                return usual, await client.post("com.atproto.server.activateAccount", token=token)

            session = next(session for session in account.sessions if not session.is_over and not session.may_be_over)
            answers = await tried(session.access)
            if all(answer.status == 200 for answer in answers):
                continue
            some["everything" if answers[0].status != 200 else "what only the owner may do"] += 1
            ended += account.epoch > 0
            why.update({f"{answer.status} {answer.error}" for answer in answers if answer.status != 200})
            fresh = await client.post("com.atproto.server.refreshSession", token=session.refresh)
            if fresh.status != 200:
                self.report.bad("sign in", f"{account.did} has to sign in again: refreshSession says {fresh.status} {fresh.error}")
                continue
            for answer in await tried(fresh.json()["accessJwt"]):
                if answer.status != 200:
                    self.report.bad("sign in", f"{account.did}: also a refreshed session gets {answer.status} {answer.error}")
        print(f"  {sum(some.values())} of {len(everyone)} accounts have to refresh their session" + (f": {some}, {dict(why)}" if why else "") + (f"; left out {len(found) - len(everyone)}, whose state nobody knows" if len(found) > len(everyone) else ""))
        print(f"  {sum(account.epoch > 0 for account in everyone)} of all, and {ended} of those, had had all their sessions ended before they signed in again")

    async def apps(self, client):
        """The apps that are signed in, and for some accounts another one that has never done anything."""
        sessions = [(account, app.session) for account in self.load.accounts if not account.unsure for app in account.apps if app.is_usable()]
        for account in [account for account in self.load.accounts if not account.status() and account.has_session()][:12]:
            app = await client.post("com.atproto.server.createAppPassword", {"name": "another phone"}, account.token)
            if app.status == 200:
                session = await client.post("com.atproto.server.createSession", {"identifier": account.did, "password": app.json()["password"]})
                sessions.append((account, Session(session.json())))
        return sessions

    async def refreshes_apps(self, client, sessions):
        """The same for sessions that began with an app password. The tokens of old programs don't say so, and later programs refuse these."""
        some = 0
        for account, session in sessions:
            answer = await client.get("com.atproto.server.getSession", session.access)
            if answer.status == 200:
                continue
            some += 1
            fresh = await client.post("com.atproto.server.refreshSession", token=session.refresh)
            again = await client.get("com.atproto.server.getSession", fresh.json()["accessJwt"]) if fresh.status == 200 else fresh
            if again.status != 200:
                self.report.bad("sign in", f"an app of {account.did} has to sign in again: {answer.error}, {fresh.status} {fresh.error}, {again.status} {again.error}")
        print(f"  {some} of {len(sessions)} sessions of app passwords have to be refreshed, once")

    async def renew(self):
        """What apps do when they hear ExpiredToken. The clients of crash.py don't, since only another program says it."""
        client, count = Client(self.server.port, "10.5.0.4"), 0
        for account in self.load.everyone() + self.load.movers.accounts():
            # Also of an app that may have been revoked, or whose account may be turned on again by now: that is found out later, and then the token has to be good.
            apps = [app.session for app in account.apps if app.session]
            for session in account.sessions + apps if not account.ref else []:
                if session.is_over or session.may_be_over:
                    continue
                answer = await client.get("com.atproto.server.getSession", session.access)
                if answer.status != 400 or "ExpiredToken" not in answer.error:
                    continue
                fresh = await client.post("com.atproto.server.refreshSession", token=session.refresh)
                if fresh.status == 200:
                    session.used.append((session.refresh, token_id(fresh.json()["refreshJwt"])))
                    session.take(fresh.json())
                    count += 1
        client.close()
        return count

    async def ask_owner(self, client, account):
        """Asks for a code, and as an app does it: if the session's token isn't taken any more, with a new one.

        The tokens of the oldest programs don't say how many times all of the account's sessions had ended. Later programs take that for "never", and refuse such a token
        for what only the owner may do, if it had happened before."""
        session = next(session for session in account.sessions if not session.is_over and not session.may_be_over)
        asked = await client.post("com.atproto.server.requestAccountDelete", token=session.access)
        if asked.status == 400 and "ExpiredToken" in asked.error and account.epoch:
            fresh = await client.post("com.atproto.server.refreshSession", token=session.refresh)
            print(f"  its sessions had ended {account.epoch} times: an older token isn't taken for that, and refreshSession says {fresh.status}")
            if fresh.status != 200:
                return fresh
            asked = await client.post("com.atproto.server.requestAccountDelete", token=fresh.json()["accessJwt"])
        return asked

    async def pending(self, earlier, binary):
        """On a copy: what an earlier program has mailed or given out."""
        server = self.copy(earlier)
        if await server.start() is None:
            self.report.bad("start", f"{earlier} doesn't start once more: {server.said()[-3:]}")
            return
        client = Client(server.port, "10.5.0.3")
        apps = await self.apps(client)
        client.close()
        server.signal(signal.SIGTERM)
        await server.end()
        server.binary = binary
        server.environment |= {"DIAMONDBACK_INVITE_REQUIRED": "true"}
        if await server.start() is None:
            self.report.bad("start", f"{binary} doesn't start if invite codes are needed: {server.said()[-3:]}")
            return
        client = Client(server.port, "10.5.0.3")
        await self.refreshes(client)
        client.address = "10.5.0.3"
        await self.refreshes_apps(client, apps)
        for number, code in enumerate(self.codes[-2:]):
            body = {"handle": f"invited{number}.pds.test", "email": f"invited{number}@mail.test", "password": "a password of 16", "inviteCode": code}
            answer = await client.post("com.atproto.server.createAccount", body)
            if answer.status != 200:
                self.report.bad("invite", f"the code {code} isn't good any more: {answer.status} {answer.error}")
        for account, code in self.mailed.values():
            # A request without an answer may have deleted it.
            if account.is_deleted or account.unsure or account.status() or not account.has_session():
                continue
            body = {"did": account.did, "password": account.password, "token": code}
            answer = await client.post("com.atproto.server.deleteAccount", body)
            print(f"  a code that was mailed before is answered {answer.status} {answer.error if answer.status != 200 else ''}")
            if answer.status != 200:
                asked = await self.ask_owner(client, account)
                again = await client.post("com.atproto.server.deleteAccount", body | {"token": self.world.mails[account.email]})
                if (asked.status, again.status) != (200, 200):
                    self.report.bad("code", f"another code can't be had or isn't good: {asked.status} {asked.error}, {again.status} {again.error}")
        client.close()
        await self.stop(server)

    async def live(self, binary, how, extras=False):
        """One life of a program on the data themselves: everything is looked at, and then clients work until it ends."""
        run, server = self.run, self.server
        server.binary = binary
        if not await run.start(server):
            return False
        line = f"started in {run.starts[-1]:.2f} s"
        if count := await self.renew():
            line += f", {count} sessions refreshed as it didn't take their access tokens"
        if self.load.everyone():
            line += ", " + await run.check(server, True)
        if extras and self.load.accounts:
            line += f", {', '.join(await self.extras()) or 'nothing'} besides"
        self.number += 1
        what = await run.load(server, self.number, how)
        print(f"{binary.name}: {line}; {what}", flush=True)
        return not self.report.all

    async def all(self):
        old, new = self.args.old, self.args.new
        self.server, self.load = await self.run.set_up(self.folder, old)
        self.world, self.number, self.codes, self.mailed = self.load.world, 0, [], {}
        print(f"--- {old} and then {new}, seed {self.args.seed}, the older one ends with a SIG{self.ending.upper()}", flush=True)
        try:
            for how, extras in (("kill", False), ("term", True), (self.ending, True)):
                if not await self.live(old, how, extras):
                    return
            print(f"files of the store: {self.kinds()}")
            print("the newer one on a copy, beside the older one", flush=True)
            if (said := await self.compare(old, new)) is not None:
                self.report.bad("upgrade", f"the newer program doesn't take the older one's data: {said}")
            if self.report.all:
                return
            await self.pending(old, new)
            for how in ("term", "kill") if self.ending == "kill" else ("kill", "term"):
                if not await self.live(new, how, True):
                    return
            print("the way back: the older one on a copy, beside the newer one", flush=True)
            refusal = await self.compare(new, old)
            if self.report.all:
                return
            if refusal is None:
                await self.pending(new, old)
                if not await self.live(old, "kill", True) or not await self.live(new, "term"):
                    print("BAD, and that only on the way back")
                    return
            if await self.live(new, "term"):
                print("nothing was wrong" + ("" if refusal is None else ", and the older one refuses the newer one's data"))
        finally:
            self.server.signal(signal.SIGKILL)
            counts = self.run.checker.counts
            if self.args.movers:
                # If there is none, this run says nothing about them.
                counts[movers.CUT] += 0
            print("found: " + ", ".join(f"{count} {what}" for what, count in counts.items()))

    def kinds(self):
        """How many files of each kind there are."""
        store = self.folder / "data/store"
        return {str(folder.relative_to(store)): len(list(folder.rglob("*.*"))) for folder in sorted(store.iterdir()) if folder.is_dir()}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("old", type=lambda text: pathlib.Path(text).resolve())
    parser.add_argument("new", type=lambda text: pathlib.Path(text).resolve())
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--seconds", type=float, default=4, help="the longest that a life under load lasts")
    parser.add_argument("--accounts", type=int, default=25)
    parser.add_argument("--movers", type=int, default=0, metavar="N", help="as in crash.py: accounts that move in, with files under way at each end. Not for `small`, but for programs.sh's `roomy`")
    parser.add_argument("--keeps-events", type=float, default=crash.DAY, metavar="SECONDS", help="how long these builds keep them")
    parser.add_argument("--no-oauth", action="store_true", help="as in crash.py")
    parser.add_argument("--late", type=float, default=0, metavar="SECONDS", help="as in crash.py")
    args = parser.parse_args()
    wrong = False
    for ending in ("term", "kill"):
        upgrade = Upgrade(args, ending)
        asyncio.run(upgrade.all())
        if upgrade.report.all:
            print("BAD: " + ", ".join(f"{count} {kind}" for kind, count in upgrade.report.all.items()))
        wrong |= bool(upgrade.report.all)
    sys.exit(wrong)


if __name__ == "__main__":
    main()
