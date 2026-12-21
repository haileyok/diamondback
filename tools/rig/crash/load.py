"""What clients do to the server, and what they may count on afterwards.

A client never has two requests under way that touch the same record, blob or session, though many that touch the same account. So it knows
what each record has to be, whatever the order in which the server took the requests: what the last answer said, or what the one request without
an answer would have made of it.
"""

import asyncio
import collections
import datetime
import json

from accounts import FOLLOW, NOTE, PNG, POST, Account, Blob, Change, Record, Session, token_id
from apps import NOTES, AppSteps, says
from grants import OAUTH, GrantSteps
from states import StateSteps
from taken import TakenSteps
from wire import Client, NoAnswer


class Load:
    """Everything that the clients of one run share."""

    def __init__(self, port, report, sizes, without, world, admin, movers):
        self.port, self.report, self.without, self.world, self.admin = port, report, without, world, admin
        self.most_accounts, self.big_share = sizes
        # Those of movers.py, which are in no list here.
        self.movers = movers
        self.accounts, self.unanswered_signups = [], []
        # Those that are turned off, those whose last change of state had no answer, and those that are gone, whose names are free again.
        self.away, self.unsettled, self.deleted, self.names = [], [], [], []
        self.answers = collections.Counter()
        self.refusals = collections.Counter()
        self.count = self.signing_up = 0
        self.is_stopping = False
        # The program that runs, and how many others did before it.
        self.binary, self.others = None, 0
        # Whether its server has OAuth switched on, if it has that at all.
        self.has_oauth = False
        # Whether the one before it forgot takedowns, see taken.py.
        self.was_forgetful = False
        # Is told of each answer at the moment it is there.
        self.on_answer = lambda what: None

    def number(self):
        self.count += 1
        return self.count

    def run_by(self, binary):
        if self.binary and self.binary != binary:
            self.others += 1
        self.was_forgetful, self.binary = not says(self.binary or binary, NOTES), binary
        if not says(binary, NOTES):
            for account in self.everyone():
                account.forget_senders()

    def lets_apps_in(self):
        """Whether an app gets in by OAuth, and may do something then."""
        return self.has_oauth and says(self.binary, OAUTH)

    def everyone(self):
        return self.accounts + self.away + self.unsettled

    def file(self, account):
        """Puts it into the list where it belongs. The others write with its first session, so that one has to be good."""
        account.sessions.sort(key=lambda session: session.is_over or session.may_be_over)
        if account.unsure:
            self.unsettled.append(account)
        elif account.is_deleted:
            self.deleted.append(account)
            self.names.append(account.name)
        elif account.status() or not account.has_session():
            self.away.append(account)
        else:
            self.accounts.append(account)

    def has_room(self):
        return len(self.everyone()) + self.signing_up < self.most_accounts


class Worker(StateSteps, AppSteps, TakenSteps, GrantSteps):
    """One client."""

    def __init__(self, load, random, number):
        self.load, self.random = load, random
        self.client = Client(load.port, f"10.1.{number // 250}.{number % 250 + 1}")
        self.other = Client(load.port, self.client.address)
        # The last refusal: its status, and what it said.
        self.refused, self.why = None, None

    async def run(self):
        steps = [
            (24, self.create), (10, self.create_at), (12, self.put), (12, self.delete), (12, self.apply_writes), (6, self.follow), (8, self.upload),
            (5, self.twice), (4, self.refresh), (1, self.sign_in), (1, self.sign_out), (5, self.read), (2, self.sign_up),
            (1.5, self.turn_off), (5, self.turn_on), (0.6, self.leave), (1.5, self.new_app), (0.8, self.revoke), (0.5, self.burst), (0.3, self.new_password),
            (1.2, self.take_blob), (0.6, self.give_back_blob),
            (1.5, self.let_in), (0.6, self.end_grant),
        ]  # fmt: skip
        weights, steps = zip(*(step for step in steps if step[1].__name__ not in self.load.without))
        try:
            while not self.load.is_stopping:
                if len(self.load.accounts) + self.load.signing_up < 6 and self.load.has_room():
                    await self.sign_up()
                elif not self.load.accounts:
                    await asyncio.sleep(0.01)
                else:
                    # Some accounts are busier than others, so that many clients meet in one.
                    account = self.load.accounts[int(len(self.load.accounts) * self.random.random() ** 2)]
                    await self.random.choices(steps, weights)[0](account)
        except (NoAnswer, OSError):
            pass
        finally:
            self.client.close()
            self.other.close()

    # ---- One request

    async def send(self, client, what, method, body=None, token=None, is_new=False, **more):
        """The answer if it is a 200, and None if it was refused. NoAnswer if there is none. `is_new`: a program may be too old for the method."""
        answer = await client.post(method, body, token, **more)
        self.load.on_answer(what)
        if answer.status == 200:
            self.load.answers[what] += 1
            return answer.json() if answer.body else {}
        self.load.refusals[f"{what}: {answer.status} {answer.error}"[:160]] += 1
        self.refused, self.why = answer.status, answer.error
        # The store is closing, and says so.
        if answer.status >= 500 and answer.status != 503 and not (is_new and answer.status == 501) and not self.load.is_stopping:
            self.load.report.bad("error", f"{what} was answered {answer.status} {answer.error}")
        return None

    async def change(self, account, change, method, body, is_twice=False):
        """Sends a request that changes records, and notes what came of it."""
        locks = set(change.effects)
        for record in [*change.effects.values(), *(account.records.get(key) for key in change.effects), change.loose]:
            locks |= record.locks() if record else set()
        account.locked |= locks
        account.touched |= change.effects.keys()
        body = {"repo": account.did, **body}
        clients = [self.client, self.other] if is_twice else [self.client]
        grant, epoch = self.grant_of(account) if self.random.random() < 0.3 else None, account.epoch
        access = grant and grant.access
        results = await asyncio.gather(
            *(self.send(client, change.what, method, body, grant or account.token) for client in clients), return_exceptions=True
        )
        if grant:
            self.load.answers["of these to apps by OAuth"] += sum(isinstance(result, dict) for result in results)
            if None in results and not is_twice:
                self.heard_no(account, grant, access, epoch)
        answers = [result for result in results if isinstance(result, dict)]
        lost = [result for result in results if isinstance(result, NoAnswer)]
        for result in results:
            if isinstance(result, Exception) and not isinstance(result, (NoAnswer, OSError)):
                raise result
        for answer in answers:
            if change.loose:
                key = answer["uri"].removeprefix(f"at://{account.did}/")
                change.effects[key], change.loose = change.loose, None
            if commit := answer.get("commit"):
                change.commit, change.rev = commit["cid"], commit["rev"]
                account.last_rev = max(account.last_rev, change.rev)
        if answers:
            account.apply(change.effects, not says(self.load.binary, NOTES))
            account.acknowledged.append(change)
        elif lost:
            account.unanswered.append(change)
        if answers or not lost:
            # Otherwise nobody knows what they are now, and nobody touches them until that is known.
            account.locked -= locks
        if any(isinstance(result, Exception) for result in results):
            raise NoAnswer
        return answers

    # ---- What to write

    def note(self, account, blob=None):
        load, random = self.load, self.random
        size = random.randrange(20_000, 450_000) if random.random() < load.big_share else int(random.random() ** 3 * 1000)
        json_ = {"$type": NOTE, "n": load.number(), "text": random.randbytes(size).hex(), "list": [1, -2, {"a": None, "bb": True}]}
        if blob:
            json_["file"] = blob.json()
        return Record(json_)

    def post(self, blob=None):
        json_ = {"$type": POST, "text": f"post {self.load.number()}", "createdAt": now()}
        if blob:
            json_["embed"] = {"$type": "app.bsky.embed.images", "images": [{"alt": "", "image": blob.json()}]}
        return Record(json_)

    def record(self, account, is_note=False):
        """A new one, sometimes with a blob that the account has."""
        blob = None
        free = [blob for blob in account.blobs.values() if f"blob {blob.cid}" not in account.locked and not blob.is_left and blob.cid not in account.taken]
        if free and self.random.random() < 0.3:
            blob = self.random.choice(free)
        if is_note or self.random.random() < 0.5 or blob and blob.mime != "image/png":
            return self.note(account, blob)
        return self.post(blob)

    def free_key(self, account, is_there, but=()):
        """A key of a note, which has a record or hasn't. There are only a few keys, so records come and go under the same one."""
        for _ in range(20):
            if is_there:
                keys = [key for key in account.records if key not in account.locked]
                key = self.random.choice(keys) if keys else None
            else:
                key = f"{NOTE}/k{self.random.randrange(300)}"
            if key is None or key in but or key in account.locked or (key in account.records) != is_there:
                continue
            old = account.records.get(key)
            if not old or not old.locks() & account.locked:
                return key
        return None

    # ---- Records

    async def create(self, account):
        record = self.record(account)
        await self.change(account, Change("createRecord", {}, record), "com.atproto.repo.createRecord", {"collection": record.collection, "record": record.json})

    async def create_at(self, account):
        if key := self.free_key(account, False):
            record = self.record(account, True)
            body = {"collection": NOTE, "rkey": key.split("/")[1], "record": record.json}
            await self.change(account, Change("createRecord", {key: record}), "com.atproto.repo.createRecord", body)

    async def put(self, account, is_twice=False):
        is_there = self.random.random() < 0.7
        key = self.free_key(account, is_there)
        if key is None or not key.startswith(NOTE):
            return
        record, old = self.record(account, True), account.records.get(key)
        body = {"collection": NOTE, "rkey": key.split("/")[1], "record": record.json}
        if not is_twice and self.random.random() < 0.5:
            body["swapRecord"] = old and old.cid
        what = "putRecord twice" if is_twice else "putRecord"
        answers = await self.change(account, Change(what, {key: record}), "com.atproto.repo.putRecord", body, is_twice)
        if answers and self.random.random() < 0.1:
            # Nothing changes, so there is no commit.
            body["swapRecord"] = record.cid
            for answer in await self.change(account, Change("putRecord unchanged", {key: record}), "com.atproto.repo.putRecord", body):
                if "commit" in answer:
                    self.load.report.bad("commit", f"putRecord of what was there made the commit {answer['commit']}")

    async def delete(self, account, is_twice=False):
        if key := self.free_key(account, True):
            collection, rkey = key.split("/")
            change = Change("deleteRecord twice" if is_twice else "deleteRecord", {key: None})
            await self.change(account, change, "com.atproto.repo.deleteRecord", {"collection": collection, "rkey": rkey}, is_twice)

    async def twice(self, account):
        """The same request on two connections at once, as by a client that doesn't want to wait. One of them finds the work done."""
        await self.random.choice([self.put, self.put, self.delete, self.delete, self.sign_out, self.revoke, self.end_grant, self.refresh_twice])(account, True)

    async def apply_writes(self, account):
        effects, writes, locks, room = {}, [], set(), 900_000
        for _ in range(self.random.choice([2, 3, 5, 10, 30])):
            is_there = self.random.random() < 0.5
            key = self.free_key(account, is_there, effects)
            if key is None or (is_there and account.records[key].locks() & locks):
                continue
            collection, rkey = key.split("/")
            if is_there and (collection != NOTE or self.random.random() < 0.5):
                effects[key] = None
                writes.append({"$type": "com.atproto.repo.applyWrites#delete", "collection": collection, "rkey": rkey})
                locks |= account.records[key].locks()
                continue
            record = self.record(account, True)
            size = len(json.dumps(record.json)) + 200
            if size > room or record.locks() & locks:
                continue
            room -= size
            locks |= record.locks() | (account.records[key].locks() if is_there else set())
            effects[key] = record
            kind = "update" if is_there else "create"
            writes.append({"$type": f"com.atproto.repo.applyWrites#{kind}", "collection": NOTE, "rkey": rkey, "value": record.json})
        if not writes:
            return
        await self.change(account, Change("applyWrites", effects), "com.atproto.repo.applyWrites", {"writes": writes})

    async def follow(self, account):
        """Whoever follows somebody a second time has the older record deleted in the same commit."""
        subject = f"did:plc:{'abcdefghijklmnopqrstuvwxyz'[self.random.randrange(26)] * 24}"
        old = account.follows.get(subject)
        if f"subject {subject}" in account.locked or old in account.locked:
            return
        record = Record({"$type": FOLLOW, "subject": subject, "createdAt": now(self.load.number())})
        change = Change("createRecord (follow)", {old: None} if old else {}, record)
        await self.change(account, change, "com.atproto.repo.createRecord", {"collection": FOLLOW, "record": record.json})

    async def read(self, account):
        """What was acknowledged is what everybody reads."""
        key = self.free_key(account, self.random.random() < 0.7)
        if key is None:
            return
        account.locked.add(key)
        expected, turns = account.records.get(key), account.turns
        collection, rkey = key.split("/")
        try:
            answer = await self.client.get("com.atproto.repo.getRecord", repo=account.did, collection=collection, rkey=rkey)
        finally:
            account.locked.discard(key)
        self.load.answers["getRecord"] += 1
        if account.turns != turns:
            return
        found = answer.json().get("cid") if answer.status == 200 else None
        if found != (expected and expected.cid):
            self.load.report.bad("read", f"{account.handle} {key} is {found or answer.error}, and has to be {expected and expected.cid}")

    # ---- Blobs

    async def upload(self, account, app=None, size=None):
        """By its owner or an app, and whether the account has it now. With `size` it is one of many that nobody means to write a record for."""
        random, is_left = self.random, size is not None
        if not is_left:
            size = random.randrange(300_000, 2_000_000) if random.random() < 0.05 else int(random.random() ** 3 * 60_000)
            app = self.sender_of(account) if random.random() < 0.4 else None
        is_png = random.random() < 0.5
        # No two accounts have the same one, so a file of a deleted account can be told from others.
        bytes_ = (PNG if is_png else b"file ") + self.load.number().to_bytes(4) + random.randbytes(size)
        blob = Blob(bytes_, "image/png" if is_png else "application/x-crash")
        blob.is_left = is_left or random.random() < 0.3
        known = [*account.gone_blobs.values(), *account.ended_blobs.values(), *(blob for blob in account.blobs.values() if not account.uses[blob.cid])]
        if known and not is_left and random.random() < 0.3:
            # The server may still be removing its file. Or it waits already, perhaps for another password.
            blob = random.choice(known)
        name = f"blob {blob.cid}"
        if name in account.locked:
            return False
        account.locked.add(name)
        account.all_blobs.add(blob.cid)
        is_grant = app in account.grants
        access = app and (app.access if is_grant else app.session.access)
        epoch, token = account.epoch, app if is_grant else access or account.token
        try:
            answer = await self.send(self.client, "uploadBlob (OAuth)" if is_grant else "uploadBlob (app)" if app else "uploadBlob", "com.atproto.repo.uploadBlob", blob.bytes, token, kind=blob.mime)
        except NoAnswer:
            account.doubtful.append(blob)
            raise
        finally:
            account.locked.discard(name)
        if answer and blob.cid in account.taken:
            self.load.report.bad("taken", f"{account.handle} could upload {blob.cid}, which is taken down")
        if answer:
            if answer["blob"] != blob.json():
                self.load.report.bad("blob", f"uploadBlob answered {answer['blob']} for {blob.json()}")
            if account.epoch == epoch and (app is None or app in [*account.apps, *account.grants] and not app.may_be_over):
                account.has_blob(blob, app, says(self.load.binary, NOTES))
                return True
            # It may be from before the end of the password that came meanwhile, and gone with it.
            account.doubtful.append(blob)
        elif is_grant:
            self.heard_no(account, app, access, epoch)
        elif app and "ExpiredToken" in self.why and app in account.apps and app.is_usable() and account.epoch == epoch and not account.unsure:
            if not self.load.others:
                self.load.report.bad("app", f"{account.handle} has {app}, and its token isn't taken: {self.why}")
            elif f"app {app}" not in account.locked:
                # Another program may have given it out. Apps refresh then.
                await self.refresh_app(account, app)
        return False

    # ---- Accounts and sessions

    async def sign_up(self, _=None):
        if not self.load.has_room():
            return
        # The name of somebody who was deleted is free from the moment that they heard of it.
        is_used = self.load.names and self.random.random() < 0.7
        account = Account(self.load.names.pop() if is_used else f"user{self.load.number()}", self.load.number())
        body = {"handle": account.handle, "email": account.email, "password": account.password}
        self.load.signing_up += 1
        try:
            answer = await self.send(self.client, "createAccount", "com.atproto.server.createAccount", body)
        except NoAnswer:
            self.load.unanswered_signups.append(account)
            raise
        finally:
            self.load.signing_up -= 1
        if answer:
            account.join(answer)
            self.load.accounts.append(account)
        elif is_used and self.refused != 503 and not (self.refused == 500 and self.load.is_stopping):
            self.load.report.bad("half", f"{account.handle} was deleted, and nobody can have its name: {self.refused} {self.why}")

    async def sign_in(self, account):
        body = {"identifier": self.random.choice([account.handle, account.did, account.email]), "password": account.password}
        epoch = account.epoch
        if answer := await self.send(self.client, "createSession", "com.atproto.server.createSession", body):
            account.sessions.append(Session(answer))
            # It may be from before a takedown that came meanwhile.
            account.sessions[-1].may_be_over = account.epoch != epoch

    async def refresh(self, account):
        if (app := self.sender_of(account)) and self.random.random() < 0.6:
            await (self.refresh_grant if app in account.grants else self.refresh_app)(account, app)
            return
        session = self.random.choice(account.sessions)
        name = f"session {session.id}"
        if session.is_over or session.may_be_over or name in account.locked:
            return
        account.locked.add(name)
        try:
            answer = await self.send(self.client, "refreshSession", "com.atproto.server.refreshSession", token=session.refresh)
        finally:
            account.locked.discard(name)
        if answer:
            session.used.append((session.refresh, token_id(answer["refreshJwt"])))
            session.take(answer)

    async def sign_out(self, account, is_twice=False):
        # The first one is what everybody writes with.
        session = self.random.choice(account.sessions)
        name = f"session {session.id}"
        if session is account.sessions[0] or session.is_over or session.may_be_over or name in account.locked:
            return
        account.locked.add(name)
        session.may_be_over = True
        clients, what = ([self.client, self.other], "deleteSession twice") if is_twice else ([self.client], "deleteSession")
        results = await asyncio.gather(
            *(self.send(client, what, "com.atproto.server.deleteSession", token=session.refresh) for client in clients), return_exceptions=True
        )
        session.is_over = any(isinstance(result, dict) for result in results)
        if any(isinstance(result, Exception) for result in results):
            raise NoAnswer
        account.locked.discard(name)
        session.may_be_over = False


def now(number=0):
    """`number` makes it another time, for records that would be the same otherwise."""
    time = datetime.datetime.now(datetime.timezone.utc)
    return time.strftime("%Y-%m-%dT%H:%M:%S.") + f"{number:09}Z"
