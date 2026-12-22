"""Accounts that move in again and again while the server is killed (`--movers`): each is turned off, gets another repository in one file, and is turned on again.

An older program writes a file of the larger kinds in several parts, so a kill leaves an account between two repositories. A newer one never does. What has to be so after the next start,
whichever of the two programs of upgrade.py ran before it or runs now:

- after a 200 the repository is the file's, and as long as nothing was sent it is what it was
- a file without an answer leaves the old repository, the new one, or, by an older program alone, what `is_between` says. It is a whole one each time: the tree, the signature, and checkAccountStatus
  counts what is there
- an account between two repositories can't be activated, and one whose file had a 200 can
- once it is active the last #sync that the firehose has of it is of its head

They are in none of Load's lists, as their records come by the thousand and nobody else writes them.
"""

import functools
import pathlib

from accounts import Account
from data import CBOR, cid_of, cid_text, encode, layer, piece, tree
from load import Worker
from wire import NoAnswer

NOTE = "com.example.crash.note"
IMPORT = "com.atproto.repo.importRepo"
# By this a program says that it knows accounts between two repositories.
KNOWS = b"an import of it has begun and hasn't come to its end"
# And by this that it leaves none.
ENTIRELY = b"This repository is too large to be imported into an account that is active: its file may have"
# What crash.py and upgrade.py call an import of which only the first parts are there.
CUT = "imports that were cut off between two parts"


@functools.cache
def knows(binary):
    return KNOWS in pathlib.Path(binary).read_bytes()


@functools.cache
def is_entire(binary):
    return ENTIRELY in pathlib.Path(binary).read_bytes()


class Shape:
    """A repository that any account may get, but for its commit."""

    def __init__(self, name, records):
        self.name = name
        blocks = {key: encode(record) for key, record in records.items()}
        links = {key: cid_of(CBOR, block) for key, block in blocks.items()}
        self.records = {key: cid_text(links[key]) for key in sorted(links)}
        nodes = []
        self.data = tree(sorted(links.items()), max(map(layer, links), default=0), nodes)
        self.blocks = b"".join(piece(cid_of(CBOR, block) + block) for block in {**dict.fromkeys(nodes), **dict.fromkeys(blocks.values())})

    def file(self, did):
        commit = encode({"did": did, "version": 3, "data": self.data, "rev": "3kaaaaaaaaa2b", "prev": None, "sig": bytes(64)})
        return piece(encode({"version": 1, "roots": [{"$link": cid_text(cid_of(CBOR, commit))}]})) + piece(cid_of(CBOR, commit) + commit) + self.blocks


def shapes(random):
    """`one` and `other` don't fit into one batch, and share half of their keys. `full` does, but not if `many` has to go in it too."""

    def records(numbers, size, step=1):
        return {f"{NOTE}/{number * step:07}": {"$type": NOTE, "n": number, "text": random.randbytes(size // 2).hex()} for number in range(numbers)}

    return [
        Shape("one", records(18_000, 3_200)), Shape("other", records(9_000, 6_000, 2)), Shape("small", records(3_000, 1_000)),
        Shape("full", records(9_000, 3_200)), Shape("many", records(130_000, 0)), Shape("empty", {}),
    ]  # fmt: skip


class Mover:
    def __init__(self, number):
        self.number, self.account = number, None
        self.records = {}
        # The file that had no answer yet, and what the program couldn't take.
        self.file, self.refused = None, set()
        # Whether its repository is one that a kill has left between two others, and whether a program left that which says so to the next.
        self.is_between = self.is_marked = False


class Movers:
    def __init__(self, count, random):
        self.all = [Mover(number) for number in range(count)]
        self.random = random
        self.shapes = shapes(random) if count else []
        # The program that runs, or ran last.
        self.binary = None

    def accounts(self):
        return [mover.account for mover in self.all if mover.account]

    # ---- What they do

    def work(self, load):
        """What each does until the server ends."""
        return [self.move(load, mover) for mover in self.all]

    async def move(self, load, mover):
        worker = Worker(load, self.random, 24_000 + mover.number)
        mover.refused = set()
        try:
            while not load.is_stopping:
                if mover.account is None:
                    await self.sign_up(load, mover, worker)
                elif not mover.account.is_off:
                    await worker.turn(mover.account, "deactivate")
                elif not await self.send(load, mover, worker):
                    if len(mover.refused) == len(self.shapes):
                        break
                elif self.random.random() < 0.7 and not await worker.turn(mover.account, "activate") and worker.refused != 503 and not load.is_stopping:
                    load.report.bad("mover", f"{mover.account.handle} has all of its file and can't be activated: {worker.refused} {worker.why}")
        except (NoAnswer, OSError):
            pass
        finally:
            worker.client.close()
            worker.other.close()

    async def sign_up(self, load, mover, worker):
        account = Account(f"mover{load.number()}", load.number())
        try:
            answer = await worker.send(worker.client, "createAccount", "com.atproto.server.createAccount", {"handle": account.handle, "email": account.email, "password": account.password})
        except NoAnswer:
            # It's an account like any other then, if it's there.
            load.unanswered_signups.append(account)
            raise
        if answer:
            account.join(answer)
            mover.account, mover.records = account, {}

    async def send(self, load, mover, worker):
        """Whether the account has all of a file."""
        if mover.file is None or mover.file.name in mover.refused or self.random.random() < 0.2:
            choice = [shape for shape in self.shapes if shape.name not in mover.refused]
            mover.file = self.random.choices(choice, [{"empty": 1, "small": 2}.get(shape.name, 4) for shape in choice])[0]
        what, file, is_new = f"importRepo of {mover.file.name}", mover.file.file(mover.account.did), not knows(self.binary)
        answer = await worker.send(worker.client, what, IMPORT, file, mover.account.token, is_new, kind="application/vnd.ipld.car")
        if answer is not None:
            mover.records, mover.file, mover.is_between = mover.file.records, None, False
        elif worker.refused == 413:
            # It isn't one batch, and this program takes no other. That changes nothing.
            mover.refused.add(mover.file.name)
            mover.file = None
        elif worker.refused == 501:
            mover.refused, mover.file = {shape.name for shape in self.shapes}, None
        return answer is not None

    # ---- What is there after the next start

    async def look(self, checker, client, mover, before):
        """`before`: the program that ran before this one."""
        account = mover.account
        await checker.look_at_state(client, account)
        account.head = await checker.head(client, account)
        if account.head is None:
            return
        found = await checker.export(client, account, account.head)
        if found is None:
            return
        old, sent = mover.records, mover.file
        if found != old:
            mover.is_between, new = False, sent.records if sent else {}
            if sent and found == new:
                checker.counts["imports without an answer that happened"] += 1
                mover.file = None
            elif sent and not is_entire(before) and is_between(old, new, found):
                checker.counts[CUT] += 1
                mover.is_between, mover.is_marked = True, knows(before)
            else:
                what = f"{sent.name} of {len(new)} was sent" if sent else "nothing was sent"
                checker.bad("mover", account, f"has {len(found)} records, which are neither the {len(old)} from before nor any that an import leaves: {what}")
            mover.records = found
        elif sent:
            checker.counts["imports without an answer that didn't happen"] += 1
        said = await client.get("com.atproto.server.checkAccountStatus", account.token)
        if said.status == 200:
            said = said.json()
            wanted = {"activated": not account.is_off, "repoCommit": account.head[0], "repoRev": account.head[1], "indexedRecords": len(found)}
            if any(said[name] != value for name, value in wanted.items()):
                checker.bad("mover", account, f"has {wanted}, and checkAccountStatus says {said}")
        elif b"NotImplemented" not in said.body:
            checker.bad("mover", account, f"checkAccountStatus: {said.status} {said.error}")
        if mover.is_between and mover.is_marked and knows(self.binary):
            answer = await client.post("com.atproto.server.activateAccount", token=account.token)
            checker.counts["accounts between two repositories that nobody could activate"] += 1
            if answer.status != 400 or KNOWS.decode() not in answer.error:
                checker.bad("mover", account, f"has half of a file, and activateAccount says {answer.status} {answer.error}")
        await checker.look_at_sessions(client, account)

    def compare(self, checker, commits):
        """What the firehose has of them, besides the changes of their state."""
        for account in self.accounts():
            commits.pop(account.did, None)
            story = checker.story
            syncs = [frame for seq in sorted(story.hashes) if (frame := story.frames[story.hashes[seq]]).did == account.did and frame.kind == "#sync"]
            if account.head and not account.status() and syncs and syncs[-1].rev != account.head[1]:
                checker.bad("mover", account, f"is at {account.head[1]}, and its last #sync at {syncs[-1].rev}")
            account.forget_round()


def is_between(old, new, found):
    """Whether a part of an import leaves these records. They are the new ones up to some key and the old ones behind it, or, where the old ones have to make room for one last
    batch, the old ones without the last."""
    there, coming, before = sorted(found.items()), sorted(new.items()), sorted(old.items())
    if there == before[: len(there)]:
        return True
    done = 0
    while done < min(len(there), len(coming)) and there[done] == coming[done]:
        done += 1
    rest = there[done:]
    # Behind the last new record old ones go too, the first of them first.
    left = before[len(before) - len(rest) :]
    gone = [key for key, _ in before[: len(before) - len(rest)]]
    return rest == left and (done == len(coming) or not gone or gone[-1] < coming[done][0])
