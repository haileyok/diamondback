"""Whether the server has kept what it promised."""

import asyncio
import collections
import hashlib
import time

from accounts import COLLECTIONS, NOTE, Change, Record, Said, token_id
from apps import AppChecks
from data import Bad, cid_text, decode, read_car, walk
from grants import GrantChecks
from states import StateChecks
from taken import TakenChecks
from wire import Client, Frame, NoAnswer, consume


DAY = 86400


class Report:
    """What went wrong, by kind."""

    def __init__(self):
        self.all = collections.Counter()

    def bad(self, kind, text):
        self.all[kind] += 1
        if self.all[kind] <= 8:
            print(f"  BAD {kind}: {text}", flush=True)
        elif self.all[kind] == 9:
            print(f"  BAD {kind}: and more", flush=True)


# ---- The firehose


class Repo:
    """One account, as the firehose tells it."""

    def __init__(self):
        self.rev = self.data = None
        self.records = {}
        self.commits = {}
        self.kinds = []
        # The seq of its last event, and whether its first ones were gone before anybody got them.
        self.seq, self.has_no_start = 0, False
        # The keys that were told of since nobody got some of its commits, or None if every commit was seen. What the others hold isn't known then.
        self.since_gap = None


def time_of(rev):
    """When this rev was made, in seconds. It's in its first 53 bits, in microseconds."""
    number = 0
    for letter in rev:
        number = number * 32 + "234567abcdefghijklmnopqrstuvwxyz".index(letter)
    return (number >> 10) / 1e6


class Story:
    """Every event that anybody ever saw.

    The server keeps events for `keeps` seconds. When a replay comes late, because the machine is busy, some of what consumers saw is gone by then, and so may be
    events that nobody saw. So each missing event is asked for its age: one that consumers saw has its time, that of a commit is in its rev, and an event
    without one isn't younger than the answer that said so. Whatever wasn't old enough is lost, and so is whatever lies in a stretch that one consumer had
    without a break, or behind an event that is still there."""

    def __init__(self, report, keeps):
        self.report = report
        # For so many seconds the server has to keep events. After that they may be gone, oldest first.
        self.keeps = keeps
        self.frames = {}
        self.hashes = {}
        # The seqs of the last whole replay, and the accounts as they were at its end.
        self.order = []
        self.repos = {}
        # What of `hashes` and `gone` the accounts have heard of.
        self.followed = set()
        # (after, last) of each stretch of events that somebody had without a break. They don't overlap.
        self.stretches = []
        # When the first event of the last replay came. Whether there may be events before its last one that nobody saw, and since when. How many commits.
        self.began, self.has_gap, self.unseen = 0, False, 0
        # When the last process ended.
        self.ended = 0
        # What it has let go of. A kill can bring some of these back: they stay in the files for a while after nobody gets them any more.
        self.gone = {}
        self.told = 0
        self.returned = 0
        # How many consumers were told that events may be missing.
        self.outdated = 0
        # The accounts that are deleted, and the seq of the event that says so. Nobody gets what stands before that.
        self.deleted, self.hidden = {}, set()
        # What the last replay had besides commits that the one before hadn't, by account.
        self.news = collections.defaultdict(list)
        # Of each consumer that didn't get the oldest ones of the next replay: how many, and how old the last of them was when its first event came.
        self.late = []

    def meet(self, payload):
        hash_ = hashlib.sha256(payload).digest()
        frame = self.frames.get(hash_)
        if frame is None:
            frame = self.frames[hash_] = Frame(payload)
            if frame.seq is not None:
                if frame.seq in self.hashes or frame.seq in self.gone:
                    self.hashes.setdefault(frame.seq, hash_)
                    self.report.bad("seq", f"{frame.seq} is the number of two events: {self.of(frame.seq)} and {describe(frame)}")
                self.hashes[frame.seq] = hash_
        elif frame.seq is not None and self.gone.pop(frame.seq, None):
            self.hashes[frame.seq] = hash_
            if frame.seq in self.hidden:
                self.report.bad("back", f"somebody got {self.of(frame.seq)}, and the account was deleted before the last start")
        return frame

    def of(self, seq):
        return describe(self.frames[self.hashes[seq]])

    def time(self, seq):
        return self.frames[self.hashes[seq]].time

    def had(self, after, last):
        """Somebody had everything from `after` on up to `last`."""
        for stretch in [stretch for stretch in self.stretches if stretch[0] <= last and after <= stretch[1]]:
            self.stretches.remove(stretch)
            after, last = min(after, stretch[0]), max(last, stretch[1])
        self.stretches.append((after, last))

    def had_all(self, after, last):
        return any(start <= after and last <= end for start, end in self.stretches)

    def tell(self, order, began):
        """`order`: what a replay from the start has given, whose first event came at this time. Gives the new commits by account."""
        self.began = began
        self.has_gap = self.keeps < DAY and bool(order) and not self.had_all(self.told, order[-1])
        there = set(order)
        missing = sorted(self.hashes.keys() - there)
        for seq in [*missing, *order]:
            frame = self.frames[self.hashes[seq]]
            if frame.kind == "#account" and frame.status == "deleted":
                self.deleted[frame.did] = seq
        if back := [seq for seq in order if self.is_hidden(seq)]:
            self.report.bad("back", f"the firehose has {len(back)} events of accounts that were deleted later, first {self.of(back[0])}")
        order = [seq for seq in order if not self.is_hidden(seq)]
        for seq in [seq for seq in self.hashes if self.is_hidden(seq)]:
            self.hidden.add(seq)
            self.gone[seq] = self.hashes.pop(seq)
        old, missing = [seq for seq in self.order if seq in self.hashes], [seq for seq in missing if seq in self.hashes]
        gone = {seq for seq in missing if self.may_be_gone(seq, order, began)}
        old = [seq for seq in old if seq not in gone]
        returned = [seq for seq in order if seq <= self.told and (not old or seq < old[0])]
        for seq in returned:
            if not self.is_old(seq, began):
                self.report.bad("replay", f"{self.of(seq)} is back, and wasn't there the last time")
        self.returned += len(returned)
        order, all_ = order[len(returned) :], order
        if order[: len(old)] != old:
            at = next((i for i, seq in enumerate(old) if i >= len(order) or order[i] != seq), len(old))
            self.report.bad("replay", f"the replay differs from the one before at event {at} of {len(old)}, {self.of(old[at])}")
        for seq in missing:
            if seq not in gone:
                self.report.bad("event lost", f"a consumer had {self.of(seq)}, {began - self.time(seq):.3f} s old, and the replay hasn't")
        commits = collections.defaultdict(list)
        # What consumers saw and what is gone since happened too.
        for seq in sorted({*missing, *order} - self.followed):
            frame = self.frames[self.hashes[seq]]
            repo = self.repos.setdefault(frame.did, Repo())
            repo.kinds.append(frame.kind)
            if frame.kind == "#commit":
                self.follow(repo, frame)
                commits[frame.did].append(frame)
            else:
                self.news[frame.did].append(Said(f"#account {frame.status}" if frame.kind == "#account" else frame.kind, frame.time))
            repo.seq = seq
            self.followed.add(seq)
        for seq in missing:
            self.gone[seq] = self.hashes.pop(seq)
        self.order = all_
        self.told = max([*all_[-1:], *missing[-1:], self.told])
        return commits

    def may_be_gone(self, seq, order, began):
        return bool(order) and seq < order[0] and self.is_old(seq, began)

    def was_old(self, time_, spare=0):
        """Whether the last replay didn't have to give an event of this time."""
        return time_ < self.began - self.keeps + 1 + spare

    def may_lack(self, found, told):
        """Whether what an account has to have told, and nobody saw, may have been gone when the last replay began. `found` then lacks one stretch of `told`."""
        if not self.has_gap or len(found) > len(told):
            return False
        # An answer comes a little after its event.
        lacks = len(told) - len(found)
        return any(found == told[:at] + told[at + lacks :] and all(self.was_old(said.at, 3) for said in told[at : at + lacks]) for at in range(len(found) + 1))

    def is_hidden(self, seq):
        return seq < self.deleted.get(self.frames[self.hashes[seq]].did, 0)

    def is_old(self, seq, when):
        """Whether the server didn't have to give anybody this event at this time. The log lets go of all up to the last one that is too old, and
        writes that came at once don't stand in it by their times, so a few go a little early."""
        return self.time(seq) < when - self.keeps + 1

    def follow(self, repo, frame):
        """Each commit goes on where the last one ended."""
        if frame.since and (repo.rev or "") < frame.since < frame.rev and self.keeps < DAY and self.was_old(time_of(frame.since)) and not self.had_all(repo.seq, frame.seq):
            # Nobody saw the one before.
            repo.since_gap = set()
            self.unseen += 1
        elif frame.since != repo.rev or repo.rev and (repo.data and frame.before != repo.data or frame.rev <= repo.rev):
            self.report.bad("chain", f"{describe(frame)} is since {frame.since} {frame.before}, and the one before was {repo.rev} {repo.data}")
        for key, (action, cid, before) in frame.ops.items():
            old = repo.records.pop(key, None)
            if repo.since_gap is not None and key not in repo.since_gap:
                repo.since_gap.add(key)
                old = before
            if before != old or (action == "create") != (old is None) or (action == "delete") != (cid is None):
                self.report.bad("op", f"{describe(frame)}: {action} {key} from {before} to {cid}, and it was {old}")
            if cid:
                repo.records[key] = cid
        repo.rev, repo.data = frame.rev, frame.data
        repo.commits[frame.rev] = frame


def describe(frame):
    ops = f" {', '.join(list(frame.ops)[:3])}" if frame.kind == "#commit" else ""
    return f"{frame.kind} {frame.seq} of {frame.did}{ops}"


class Consumer:
    """One connection to the firehose. `cursor` None: from now on."""

    def __init__(self, story, name, cursor, pause=0):
        self.story, self.name, self.cursor, self.pause = story, name, cursor, pause
        self.seen = []
        self.began = 0
        self.until = None
        self.was_too_slow = self.was_outdated = False
        # When the server let it in.
        self.opened = 0

    @property
    def last(self):
        return self.seen[-1] if self.seen else self.cursor

    def open(self):
        self.opened = time.time()

    def asked(self):
        """When the server decided what is still there for it. If the first event came much later, there was none until then."""
        return min(self.began or self.opened, self.opened + 5)

    def saw(self, payload):
        frame = self.story.meet(payload)
        self.began = self.began or time.time()
        self.was_outdated |= frame.kind == "#info"
        if frame.error and self.story.keeps < DAY and frame.error.get("error", frame.error.get("name")) in ("ConsumerTooSlow", "OutdatedCursor"):
            # What it wanted next has just gone, and it was told so.
            self.was_too_slow = frame.kind != "#info"
            return self.was_too_slow
        if frame.kind == "#info" and frame.error.get("name") == "OutdatedCursor":
            # That happens when the account of the first event is deleted just then. `compare` finds out whether anything is missing.
            self.story.outdated += 1
            return False
        if frame.error:
            self.story.report.bad("consumer", f"{self.name}, from {self.cursor} on, got {frame.kind} {frame.error}")
            return False
        if self.seen and frame.seq <= self.seen[-1]:
            self.story.report.bad("order", f"{self.name} got {frame.seq} after {self.seen[-1]}")
        self.seen.append(frame.seq)
        return self.until is not None and frame.rev == self.until

    async def run(self, port):
        try:
            await consume(port, self.cursor, self.saw, self.pause, self.open)
        except Bad as error:
            self.story.report.bad("consumer", f"{self.name}: {error}")
        finally:
            if self.seen:
                self.story.had(self.seen[0] - 1 if self.cursor is None or self.was_outdated else self.cursor, self.seen[-1])

    def compare(self):
        """It had everything from its cursor on, up to where it stopped."""
        order = self.story.order
        # Of what the log has let go of since, nobody can say any more.
        self.seen = [seq for seq in self.seen if seq in self.story.hashes]
        if not self.seen:
            return
        after = self.cursor if self.cursor is not None else self.seen[0] - 1
        start = next((i for i, seq in enumerate(order) if seq > after), len(order))
        while start < len(order) and order[start] < self.seen[0] and self.story.is_old(order[start], self.began):
            start += 1
        if skipped := [seq for seq in order[:start] if seq > after]:
            self.story.late.append((len(skipped), round(self.began - self.story.time(skipped[-1]), 3)))
        there = order[start : start + len(self.seen)]
        if there != self.seen:
            missed = sorted(set(there) - set(self.seen))
            at = "before its first event" if missed and missed[0] < self.seen[0] else "between its events" if missed and missed[-1] < self.seen[-1] else "at its end"
            what = f"missed {len(missed)} {at}, first {self.story.of(missed[0])}, {self.began - self.story.time(missed[0]):.3f} s old then" if missed else "had others than the replay"
            self.story.report.bad("consumer", f"{self.name}, from {self.cursor} on, {what}")


# ---- Accounts


class Checker(StateChecks, AppChecks, TakenChecks, GrantChecks):
    def __init__(self, load, story, world, random, folder):
        self.load, self.story, self.world, self.random, self.folder = load, story, world, random, folder
        self.report = load.report
        self.counts = collections.Counter()
        # Uploads that ended with their password, and how long it took at most until nothing was left of any.
        self.gone, self.longest_sweep = set(), 0
        # The program that ran before this one, which is another one in upgrade.py.
        self.before = None
        # The changes of each account that had no answer and happened.
        self.exports, self.happened = [], {}

    def bad(self, kind, account, text):
        self.report.bad(kind, f"{account.handle} {text}")

    async def run(self, is_all):
        """Looks at all accounts that something was asked of since the last time, and at some of the others."""
        self.exports, self.happened = [], {}
        await self.settle_signups()
        await self.settle_states()
        accounts = self.load.everyone()
        queue = collections.deque(enumerate(accounts))

        async def work():
            while queue:
                number, account = queue.popleft()
                client = Client(self.load.port, f"10.2.{number // 250}.{number % 250 + 1}")
                account.locked.clear()
                is_unsure = any(app.may_be_over or not app.password and not app.is_known for app in account.apps) or any(grant.is_open or grant.may_be_over for grant in account.grants)
                is_busy = is_unsure or account.unsure_blobs or account.odd_blobs or account.told or account.touched or account.acknowledged or account.unanswered or account.doubtful or account.head is None
                try:
                    if is_all or is_busy or self.random.random() < 0.2:
                        await self.look(client, account, is_all)
                    else:
                        await self.glance(client, account)
                except NoAnswer as error:
                    self.bad("cut", account, f"can't be looked at, as an answer broke off: {error}")
                client.close()

        await asyncio.gather(*(work() for _ in range(8)))
        for mover in self.load.movers.all:
            if mover.account:
                client = Client(self.load.port, f"10.2.200.{mover.number + 1}")
                await self.load.movers.look(self, client, mover, self.before)
                client.close()
        await self.count_accounts()
        await self.look_at_deleted()
        client = Client(self.load.port, "10.3.0.5")
        await self.look_at_files(client)
        client.close()

    async def settle_signups(self):
        """Of a sign-up without an answer either everything is there or nothing."""
        client = Client(self.load.port, "10.3.0.1")
        for number, account in enumerate(self.load.unanswered_signups):
            client.address = f"10.3.1.{number % 250 + 1}"
            answer = await client.get("com.atproto.identity.resolveHandle", handle=account.handle)
            by_email = await client.post("com.atproto.server.createSession", {"identifier": account.email, "password": account.password})
            if (answer.status == 200) != (by_email.status == 200):
                self.bad("half", account, f"has a handle: {answer.status}. Has an email and a password: {by_email.status}")
            if answer.status == 200 == by_email.status:
                self.counts["sign-ups without an answer that happened"] += 1
                account.join(by_email.json(), self.story.ended)
                self.load.accounts.append(account)
                if by_email.json()["did"] != answer.json()["did"]:
                    self.bad("half", account, "has another DID by its email")
                continue
            self.counts["sign-ups without an answer that didn't"] += 1
            # So its names have to be free.
            again = await client.post(
                "com.atproto.server.createAccount", {"handle": account.handle, "email": account.email, "password": account.password}
            )
            if again.status != 200:
                self.bad("half", account, f"isn't there, and can't be made: {again.error}")
                continue
            account.join(again.json())
            self.load.accounts.append(account)
        self.load.unanswered_signups = []
        client.close()

    async def count_accounts(self):
        """There is nobody else."""
        client, cursor, found = Client(self.load.port, "10.3.0.1"), {}, {}
        while cursor is not None:
            page = (await client.get("com.atproto.sync.listRepos", limit=1000, **cursor)).json()
            found |= {repo["did"]: (repo["head"], repo["rev"], repo["active"], repo.get("status")) for repo in page["repos"]}
            cursor = {"cursor": page["cursor"]} if page.get("cursor") else None
        client.close()
        everyone = self.load.everyone() + self.load.movers.accounts()
        expected = {account.did: (*account.head, not account.status(), account.status()) for account in everyone if account.head}
        for did in found.keys() - expected.keys():
            self.report.bad("nobody asked", f"listRepos has {did}, whose handle is {self.world.operations.get(did, {}).get('alsoKnownAs')}")
        for account in everyone:
            if self.world.operations[account.did]["type"] != "plc_operation":
                self.bad("ended", account, f"is there, and its DID was ended: {self.world.operations[account.did]}")
        for did in expected.keys() - found.keys():
            self.report.bad("account lost", f"listRepos doesn't have {did}")
        for did in expected.keys() & found.keys():
            if found[did] != expected[did]:
                self.report.bad("head", f"listRepos has {found[did]} for {did}, and getLatestCommit {expected[did]}")

    async def head(self, client, account):
        answer = await client.get("com.atproto.sync.getLatestCommit", self.token_for(account), did=account.did)
        if answer.status != 200:
            self.bad("account lost", account, f"{account.did} has no commit: {answer.error}")
            return None
        return answer.json()["cid"], answer.json()["rev"]

    async def glance(self, client, account):
        """Nobody asked anything of it."""
        head = await self.head(client, account)
        if head != account.head:
            self.bad("head", account, f"is at {head}, and was at {account.head}")

    async def look(self, client, account, is_all):
        await self.settle_taken(client, account)
        await self.look_at_state(client, account)
        head = await self.head(client, account)
        if head is None:
            return
        if head[1] < account.last_rev:
            self.bad("lost", account, f"is at rev {head[1]}, and {account.last_rev} was acknowledged")
        account.head = head
        exported = await self.export(client, account, head)
        if account.status():
            # Its records are shown to nobody, but whoever may still export them.
            self.settle(account, exported or {})
        else:
            found = await self.records(client, account)
            self.settle(account, {key: cid for key, (cid, _) in found.items()})
            for key, (cid, value) in found.items():
                if key in account.records and account.records[key].cid == cid and account.records[key].json != value:
                    self.bad("value", account, f"{key} has the right CID and says {str(value)[:200]}")
        if exported is not None and exported != {key: record.cid for key, record in account.records.items()}:
            self.bad("export", account, "getRepo has other records than listRecords")
        if not account.status():
            await self.settle_apps(client, account)
            await self.look_at_apps(client, account)
            if self.load.lets_apps_in():
                await self.settle_grants(client, account)
                await self.look_at_grants(client, account)
            await self.look_at_records(client, account, is_all)
            await self.look_at_blobs(client, account, is_all)
        await self.look_at_taken(client, account, is_all)
        if not account.ref:
            await self.look_at_sessions(client, account)

    async def records(self, client, account):
        found = {}
        for collection in COLLECTIONS:
            cursor = {}
            while cursor is not None:
                answer = await client.get("com.atproto.repo.listRecords", repo=account.did, collection=collection, limit=100, **cursor)
                if answer.status != 200:
                    self.bad("read", account, f"listRecords {collection}: {answer.error}")
                    break
                page = answer.json()
                for record in page["records"]:
                    found[record["uri"].removeprefix(f"at://{account.did}/")] = record["cid"], record["value"]
                cursor = {"cursor": page["cursor"]} if page.get("cursor") else None
        self.counts["records read"] += len(found)
        return found

    def settle(self, account, found):
        """Finds out what became of the requests without an answer, and compares."""
        happened = self.happened[account.did] = []
        for change in account.unanswered:
            if change.loose:
                known = account.records.keys() | {key for other in account.unanswered for key in other.effects}
                keys = [key for key, cid in found.items() if cid == change.loose.cid and key not in known]
                if keys:
                    change.effects = {**change.effects, keys[0]: change.loose}
            sides = {}
            for key, record in change.effects.items():
                before, after = account.records.get(key), record
                before, after = before and before.cid, after and after.cid
                if before != after:
                    sides[key] = {after: "done", before: "not done"}.get(found.get(key), f"{found.get(key)}, neither {before} nor {after}")
            if change.loose and not keys:
                sides["the new record"] = "not done"
            ways = set(sides.values())
            if len(ways) > 1 or ways - {"done", "not done"}:
                self.bad("half", account, f"{change}, without an answer, is {list(sides.items())[:6]}")
            if "done" in ways:
                self.counts["writes without an answer that happened"] += 1
                happened.append(change)
                account.apply(change.effects, self.load.was_forgetful)
            else:
                self.counts["writes without an answer that didn't"] += 1
        expected = {key: record.cid for key, record in account.records.items()}
        whose = {key: change for change in account.acknowledged for key in change.effects}
        for key in expected.keys() - found.keys():
            self.bad("lost", account, f"{key} is gone. The last who wrote it: {whose.get(key, 'somebody before this round')}")
        for key in found.keys() - expected.keys():
            kind = "back" if key in whose else "nobody asked"
            self.bad(kind, account, f"{key} is there, {found[key]}. The last who wrote it: {whose.get(key)}")
        for key in expected.keys() & found.keys():
            if expected[key] != found[key]:
                self.bad("lost", account, f"{key} is {found[key]}, and has to be {expected[key]}, from {whose.get(key)}")

    async def export(self, client, account, head):
        """The records that getRepo has."""
        answer = await client.get("com.atproto.sync.getRepo", self.token_for(account), did=account.did)
        if answer.status != 200:
            self.bad("export", account, f"getRepo: {answer.error}")
            return None
        try:
            roots, blocks = read_car(answer.body)
            commit = decode(blocks[roots[0]])
            found = walk(blocks, bytes(commit["data"]))
        except (Bad, KeyError, IndexError) as error:
            self.bad("export", account, f"getRepo gives a CAR that can't be read: {error!r}")
            return None
        if [cid_text(root) for root in roots] != [head[0]] or commit["rev"] != head[1]:
            self.bad("export", account, f"getRepo has the commit {[cid_text(root) for root in roots]}, and getLatestCommit {head}")
        path = self.folder / f"{account.handle}.car"
        path.write_bytes(answer.body)
        self.exports.append((path, account, head, found))
        self.counts["exports read"] += 1
        return found

    async def look_at_records(self, client, account, is_all):
        others = list(account.records.keys() - account.touched)
        keys = account.touched | set(others if is_all else self.random.sample(others, min(20, len(others))))
        for key in keys:
            collection, rkey = key.split("/")
            answer = await client.get("com.atproto.repo.getRecord", repo=account.did, collection=collection, rkey=rkey)
            expected = account.records.get(key)
            if expected is None:
                if answer.status != 400 or answer.json()["error"] != "RecordNotFound":
                    self.bad("back", account, f"getRecord has {key}, which was deleted: {answer.status}")
            elif answer.status != 200 or answer.json()["cid"] != expected.cid or answer.json()["value"] != expected.json:
                self.bad("lost", account, f"getRecord {key}: {answer.status} {answer.body[:200]}")

    async def look_at_blobs(self, client, account, is_all):
        for blob in account.doubtful:
            # Nobody knows whether it is there. If a record may name it, it is.
            if await self.use(client, account, blob, True):
                self.counts["uploads without an answer that happened"] += 1
            else:
                self.counts["uploads without an answer that didn't"] += 1
        account.doubtful = []
        spare = [blob for blob in account.blobs.values() if not account.uses[blob.cid] and blob.cid not in account.taken]
        for blob in self.random.sample(spare, min(2, len(spare))):
            await self.use(client, account, blob, False)
        used = [blob for blob in account.blobs.values() if account.uses[blob.cid]]
        new = {cid for key in account.touched if key in account.records for cid in account.records[key].blobs}
        for blob in used:
            if (is_all or blob.cid in new or self.random.random() < 0.1) and blob.cid not in account.taken:
                answer = await client.get("com.atproto.sync.getBlob", did=account.did, cid=blob.cid)
                self.counts["blobs read"] += 1
                if answer.status != 200 or answer.body != blob.bytes or answer.headers.get("content-type") != blob.mime:
                    self.bad("blob", account, f"{blob.cid}, {len(blob.bytes)} bytes, which a record names: {answer.status} {answer.error[:100]}")
        for cid in self.random.sample(sorted(account.gone_blobs), min(5, len(account.gone_blobs))):
            answer = await client.get("com.atproto.sync.getBlob", did=account.did, cid=cid)
            if answer.status != 400:
                self.bad("back", account, f"the blob {cid} is there, and no record names it: {answer.status}")
        listed, cursor = set(), {}
        while cursor is not None:
            page = (await client.get("com.atproto.sync.listBlobs", did=account.did, limit=1000, **cursor)).json()
            listed |= set(page["cids"])
            cursor = {"cursor": page["cursor"]} if page.get("cursor") else None
        if listed != {blob.cid for blob in used}:
            self.bad("blob", account, f"listBlobs has {len(listed)} and the records name {len(used)}")

    async def use(self, client, account, blob, may_fail):
        """Makes a record that names an uploaded blob."""
        record = Record({"$type": NOTE, "n": self.load.number(), "file": blob.json()})
        body = {"repo": account.did, "collection": NOTE, "record": record.json}
        answer = await client.post("com.atproto.repo.createRecord", body, account.token)
        if answer.status != 200:
            if not may_fail or not answer.error.startswith("BlobNotFound"):
                self.bad("blob", account, f"{blob.cid} was uploaded, and no record can name it: {answer.error}")
                account.blobs.pop(blob.cid, None)
            return False
        self.wrote(account, Change("createRecord (check)", {}, record), answer.json())
        account.has_blob(blob)
        return True

    def wrote(self, account, change, answer):
        key = answer["uri"].removeprefix(f"at://{account.did}/")
        change.effects, change.loose = {key: change.loose}, None
        change.commit, change.rev = answer["commit"]["cid"], answer["commit"]["rev"]
        account.last_rev, account.head = change.rev, (change.commit, change.rev)
        account.acknowledged.append(change)
        account.apply(change.effects)

    async def look_at_sessions(self, client, account):
        if not account.status():
            answer = await client.get("com.atproto.identity.resolveHandle", handle=account.handle)
            if answer.status != 200 or answer.json()["did"] != account.did:
                self.bad("account lost", account, f"resolveHandle: {answer.error}")
        for session in account.sessions:
            answer = await client.post("com.atproto.server.refreshSession", token=session.refresh)
            if session.is_over:
                if answer.status != 400 or answer.json()["error"] != "ExpiredToken":
                    self.bad("back", account, f"has a session that was ended: {answer.status}")
            elif answer.status != 200:
                if not session.may_be_over:
                    self.bad("session", account, f"has lost a session: {answer.error}")
                session.is_over = True
            else:
                session.may_be_over = False
                self.counts["sessions used"] += 1
                old, new = session.refresh, token_id(answer.json()["refreshJwt"])
                session.take(answer.json())
                for token, successor in [*session.used[-2:], (old, new)]:
                    again = await client.post("com.atproto.server.refreshSession", token=token)
                    if again.status != 200 or token_id(again.json()["refreshJwt"]) != successor:
                        self.bad("session", account, f"has a used token with another successor than before: {again.status}")
                session.used = [(old, new)]
        account.sessions = [session for session in account.sessions if not session.is_over] or account.sessions[:1]
        if account.has_session():
            answer = await client.get("com.atproto.server.getSession", token=account.token)
            said = answer.json()
            if answer.status != 200 or (said["did"], said["handle"], said["email"], said.get("status")) != (account.did, account.handle, account.email, account.status()):
                self.bad("session", account, f"getSession: {answer.status} {said}")
        if self.random.random() < 0.1:
            answer = await client.post("com.atproto.server.createSession", {"identifier": account.handle, "password": account.password})
            if answer.status != 200:
                self.bad("session", account, f"can't sign in: {answer.error}")

    # ---- What the firehose said of it

    async def probe(self):
        """A commit that nobody else waits for: whoever has seen it has seen everything before it."""
        client = Client(self.load.port, "10.3.0.2")
        account = self.load.accounts[0]
        record = Record({"$type": NOTE, "n": self.load.number(), "text": "probe"})
        answer = await client.post("com.atproto.repo.createRecord", {"repo": account.did, "collection": NOTE, "record": record.json}, account.token)
        client.close()
        if answer.status != 200:
            self.bad("error", account, f"can't write: {answer.error}")
            return None
        self.wrote(account, Change("createRecord (probe)", {}, record), answer.json())
        return account.last_rev

    def compare_events(self, commits):
        """Every change has its event, and every event its change."""
        self.compare_states()
        story = self.story

        def may_lack(time_, spare=0):
            """Whether an event of this time may be gone without that anybody has seen it."""
            return story.has_gap and story.was_old(time_, spare)

        for account in self.load.everyone():
            repo = self.story.repos.setdefault(account.did, Repo())
            if repo.kinds[:4] != ["#identity", "#account", "#commit", "#sync"] and not repo.has_no_start:
                repo.has_no_start = may_lack(account.born, 3)
                if not repo.has_no_start:
                    self.bad("event lost", account, f"begins with {repo.kinds[:4]}")
            new = {frame.rev: frame for frame in commits.pop(account.did, [])}
            doubtful = [change for change in self.happened.get(account.did, []) if not change.rev]
            for change in account.acknowledged:
                if change.rev is None:
                    # Of the same request twice, the one with the commit had no answer.
                    if change.what != "putRecord unchanged":
                        doubtful.append(change)
                    continue
                frame = new.pop(change.rev, None)
                if frame is None and may_lack(time_of(change.rev)):
                    continue
                if frame is None or frame.commit != change.commit:
                    self.bad("event lost", account, f"{change} was acknowledged as {change.commit} {change.rev}, and the firehose has {frame and frame.commit}")
                elif {key: op[1] for key, op in frame.ops.items()} != change.summary():
                    self.bad("event", account, f"{change} has the event {frame.ops}")
            for frame in list(new.values()):
                ops = {key: op[1] for key, op in frame.ops.items()}
                change = next((change for change in doubtful if change.summary() == ops), None)
                if change:
                    doubtful.remove(change)
                elif frame.since is not None or ops:
                    self.bad("nobody asked", account, f"{describe(frame)}, rev {frame.rev}")
            for change in doubtful:
                if not may_lack(story.ended, 3):
                    self.bad("event lost", account, f"{change} happened, and has no event")
            records = {key: record.cid for key, record in account.records.items()}
            if account.head and repo.rev != account.head[1] and (repo.rev or "") < account.head[1] and may_lack(time_of(account.head[1])):
                # Its last commits are gone, and nobody saw them.
                repo.rev, repo.data, repo.records, repo.since_gap = account.head[1], None, records, None
            if account.head and repo.rev == account.head[1] and repo.since_gap is not None:
                # What wasn't told of since the gap is taken as it is.
                repo.records = {key: cid for key, cid in records.items() if key not in repo.since_gap} | {key: cid for key, cid in repo.records.items() if key in repo.since_gap}
                repo.since_gap = None
            if account.head and (repo.rev != account.head[1] or repo.records != records):
                self.bad("event", account, f"the firehose ends at {repo.rev} with {len(repo.records)} records, the account is at {account.head[1]} with {len(account.records)}")
            account.forget_round()
        self.load.movers.compare(self, commits)
        # Of an account whose deletion nobody saw, the commits before that may have been seen.
        deleted = {account.did for account in self.load.deleted} if story.has_gap else set()
        for did in commits.keys() - deleted:
            self.report.bad("nobody asked", f"the firehose has commits of {did}")
