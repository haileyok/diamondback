#!/usr/bin/env python3
"""Kills the server while it makes DIDs, and looks at what the PLC directory gets to hear in later lives.

    tools/rig/build.py --real store build
    tools/rig/crash/orphans.py [--binary PATH] [--seed N] [--rounds N]

The directory is one in this script. A tombstone can't be taken back, so what counts most is that no DID that has an account ever gets one, also from a
second server on a copy of the data. A DID that the directory took and that no account has gets one in the end: from the server itself if it had claimed
the DID, else once an operator names it in DIAMONDBACK_END_DIDS. The time in later lives is later by a clock that is ahead (slow.c, so not for a
program without a loader).

First each moment for a kill that matters, one after the other, then many sign-ups and kills at any time. The exit status is 1 if something was wrong.
"""

import argparse
import asyncio
import collections
import json
import os
import pathlib
import random
import re
import shutil
import signal
import sys
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2]))
import paths  # noqa: E402
from data import CBOR, cid_of, cid_text, encode
from server import Server, free_port
from wire import Client, NoAnswer, World

RIG = pathlib.Path(os.environ.get("RIG", paths.WORK / "rig/build"))
SCRATCH = pathlib.Path(os.environ.get("TMPDIR", RIG.parent / "tmp")) / "orphans"
MINUTE, HOUR = 60, 3600


def did_in(target):
    return target.removeprefix("https://plc.test/").replace("%3A", ":")


def named(said):
    """The DIDs that the log leaves to an operator, and how many it says there are."""
    found = re.search(r"^(\d+) DIDs may be in the PLC directory .* DIAMONDBACK_END_DIDS=(\S+)$", said, re.MULTILINE)
    return (found[2].split(","), int(found[1])) if found else ([], 0)


class Directory(World):
    """It answers as the real one does, and notes what it was asked."""

    def __init__(self, random_):
        super().__init__(random_)
        self.asked, self.ended = [], set()
        self.last = 0
        # Called with "genesis", "tombstone" or "get" before the directory has done it, which it then never does if this says True, and after that,
        # before the answer goes out.
        self.before = self.after = lambda what, did: None
        # A coroutine that is awaited before that.
        self.hold = None
        self.pause = 0
        # How often a genesis operation gets a 500, whether it was taken or not.
        self.trouble = 0

    def name(self, method, body):
        return "get" if method == "GET" else {"plc_operation": "genesis", "plc_tombstone": "tombstone"}[json.loads(body)["type"]]

    async def arrive(self, method, target, body):
        self.last = time.monotonic()
        self.asked.append((self.name(method, body), did_in(target), self.last))
        await asyncio.sleep(self.random.random() * self.pause)
        if self.hold:
            await self.hold(self.name(method, body), did_in(target))
        if self.before(self.name(method, body), did_in(target)):
            raise EOFError

    async def leave(self, method, target, body):
        self.after(self.name(method, body), did_in(target))
        await asyncio.sleep(self.random.random() * self.pause)

    def answer(self, method, target, body):
        did, what = did_in(target), self.name(method, body)
        if what == "genesis":
            is_troubled = self.random.random() < self.trouble
            if is_troubled and self.random.random() < 0.5:
                return 500, {"message": "Internal Server Error"}, ""
            answer = super().answer(method, target, body)
            return (500, {"message": "Internal Server Error"}, "") if is_troubled else answer
        if what == "tombstone":
            last = self.operations.get(did)
            if last is None or did in self.ended or json.loads(body)["prev"] != cid_text(cid_of(CBOR, encode(last))):
                return 400, {"message": f"Operations not correctly ordered for {did}"}, ""
            self.ended.add(did)
            return 200, {}, ""
        if did in self.ended:
            return 410, {"message": f"DID not available: {did}"}, ""
        return super().answer(method, target, body)


class Trial:
    """One folder, and the lives on it."""

    def __init__(self, args, name):
        self.args, self.name, self.bad = args, name, []
        self.folder = SCRATCH / name

    async def begin(self, original=None):
        shutil.rmtree(self.folder, ignore_errors=True)
        self.folder.mkdir(parents=True)
        self.gate = self.folder / "gate"
        if original:
            self.world, self.egress = original.world, original.egress
        else:
            self.world = Directory(random.Random(f"{self.args.seed}/{self.name}"))
            self.egress = await self.world.start()
        # So little that it does nothing, but slow.c has to be there.
        self.server = Server(self.args.binary, self.folder, free_port(), self.egress, 0.001)
        self.server.environment["SYNC_GATE"] = str(self.gate)
        self.count = 0

    def check(self, is_so, text):
        if not is_so:
            self.bad.append(text)

    async def live(self, ahead, **more):
        """The next life begins, so many seconds later. Gives the place in the directory's notes."""
        self.gate.unlink(missing_ok=True)
        since, usual = len(self.world.asked), self.server.environment
        self.server.environment = usual | {"CLOCK_AHEAD_S": str(ahead)} | more
        self.check(await self.server.start() is not None or self.server.process.returncode == -signal.SIGKILL, "doesn't start")
        self.server.environment = usual
        self.started = time.monotonic()
        return since

    async def quiet(self):
        """Waits until the first look at the rows is over. What the log says then."""
        await asyncio.sleep(0.5)
        while time.monotonic() - self.world.last < 0.5:
            await asyncio.sleep(0.05)
        return "\n".join(self.server.said())

    async def copy(self, name):
        """Another server on what the folder has at this moment, as a snapshot of the disk would have it. It asks the same directory."""
        other = Trial(self.args, f"{self.name}-{name}")
        other.bad = self.bad
        await other.begin(self)
        process = self.server.process
        process.send_signal(signal.SIGSTOP)
        while process.returncode is None and pathlib.Path(f"/proc/{process.pid}/stat").read_text().rpartition(")")[2].split()[0] not in "TZ":
            await asyncio.sleep(0.0005)
        shutil.copytree(self.folder / "data", other.folder / "data")
        self.server.signal(signal.SIGCONT)
        # The same secrets and settings, but for where it listens.
        where = other.server.environment
        other.server.environment = self.server.environment | {name: where[name] for name in ("DIAMONDBACK_DATA", "DIAMONDBACK_LISTEN", "SYNC_GATE")}
        return other

    def kill(self):
        self.server.signal(signal.SIGKILL)

    async def die(self):
        self.kill()
        await self.server.end()

    async def sign_up(self, handle, password="pw"):
        """The answer, or None."""
        self.count += 1
        client = Client(self.server.port, f"10.0.{self.count // 250}.{self.count % 250 + 1}")
        try:
            return await client.post("com.atproto.server.createAccount", {"handle": handle, "email": f"{handle}@mail.test", "password": password})
        except (NoAnswer, OSError):
            return None
        finally:
            client.close()

    async def is_there(self, did):
        client = Client(self.server.port, "10.9.0.1")
        answer = await client.get("com.atproto.sync.getRepoStatus", did=did)
        client.close()
        return answer.status == 200

    def first(self):
        return next(did for what, did, _ in self.world.asked if what == "genesis")

    def kinds(self, since):
        return [what for what, _, _ in self.world.asked[since:]]

    async def is_free(self):
        """Somebody else can have the handle and the address."""
        answer = await self.sign_up("alice.pds.test", "another")
        self.check(answer is not None and answer.status == 200, f"the handle isn't free: {answer and answer.error}")

    async def silence(self, did, *times):
        """In later lives nobody says anything about this DID any more."""
        for ahead in times:
            since = await self.live(ahead)
            said = await self.quiet()
            asked = [what for what, about, _ in self.world.asked[since:] if about == did]
            self.check(not asked and did not in said, f"{ahead} s later the directory was still asked {asked}, and the log says {said!r}")
            await self.die()

    async def left_alone(self, did, *times):
        """In later lives the log leaves this DID to an operator, and the directory hears nothing."""
        for ahead in times:
            since = await self.live(ahead)
            said = await self.quiet()
            self.check(not self.kinds(since), f"{ahead} s later the directory was asked {self.kinds(since)}")
            self.check(named(said) == ([did], 1), f"{ahead} s later the log says {said!r}")
            await self.die()

    async def killed(self, when, what, ahead, **more):
        """A life that ends when the directory gets this, or has done it. In the first one somebody signs up."""

        def end(asked, did):
            if asked == what:
                self.kill()
            return asked == what

        setattr(self.world, when, end)
        await self.live(ahead, **more)
        if what == "genesis":
            await self.sign_up("alice.pds.test")
        await self.server.end()
        setattr(self.world, when, lambda what, did: None)


# ---- One moment each


async def waits_for_the_row(trial):
    """the row isn't on disk yet, so the directory hears nothing"""
    await trial.live(0)
    trial.gate.touch()
    asking = asyncio.create_task(trial.sign_up("alice.pds.test"))
    await asyncio.sleep(1)
    trial.check(not trial.world.asked, f"the directory was asked {trial.world.asked} while the row wasn't on disk")
    await trial.die()
    trial.check(await asking is None, "the sign-up was answered")
    since = await trial.live(11 * MINUTE)
    (dids, count), asked = named(await trial.quiet()), trial.kinds(since)
    trial.check(not asked, f"asked {asked}")
    await trial.is_free()
    await trial.die()
    return f"DIDs that the next life left to the operator: {count}"


async def before_the_directory(trial):
    """the genesis has gone out, and the directory never took it"""
    await trial.killed("before", "genesis", 0)
    did = trial.first()
    await trial.left_alone(did, 0, 5 * MINUTE, 11 * MINUTE, 3 * HOUR, 48 * HOUR)
    since = await trial.live(5 * MINUTE, DIAMONDBACK_END_DIDS=did)
    await trial.quiet()
    trial.check(not trial.kinds(since), f"named by the operator after 5 minutes, and asked {trial.kinds(since)}")
    await trial.die()
    since = await trial.live(48 * HOUR, DIAMONDBACK_END_DIDS=did)
    said = await trial.quiet()
    trial.check(trial.kinds(since) == ["tombstone", "get"], f"named by the operator, and asked {trial.kinds(since)}")
    trial.check("the PLC directory doesn't have it" in said, f"the log says {said!r}")
    await trial.is_free()
    await trial.die()
    await trial.silence(did, 49 * HOUR)


async def after_the_directory(trial):
    """the directory took it, and the server never heard so"""
    await trial.killed("after", "genesis", 0)
    did = trial.first()
    await trial.left_alone(did, 0, 11 * MINUTE, 3 * HOUR, 48 * HOUR)
    since = await trial.live(48 * HOUR, DIAMONDBACK_END_DIDS=did)
    said = await trial.quiet()
    trial.check(trial.kinds(since) == ["tombstone"] and did in trial.world.ended, f"named by the operator, and asked {trial.kinds(since)}")
    trial.check("ended in the PLC directory" in said, f"the log says {said!r}")
    await trial.is_free()
    await trial.die()
    await trial.silence(did, 49 * HOUR)


async def account_under_way(trial):
    """the account is written, and its sync isn't done"""
    trial.world.after = lambda what, did: trial.gate.touch() if what == "get" else None
    await trial.live(0)
    asking = asyncio.create_task(trial.sign_up("alice.pds.test"))
    await asyncio.sleep(1.5)
    trial.check(trial.kinds(0) == ["genesis", "get"] and not asking.done(), f"asked {trial.kinds(0)}, or answered before the account was on disk")
    await trial.die()
    await asking
    trial.world.after = lambda what, did: None
    did = trial.first()
    since = await trial.live(11 * MINUTE)
    said = await trial.quiet()
    is_there, asked = await trial.is_there(did), trial.kinds(since)
    trial.check(not asked, f"the account {'is' if is_there else 'is not'} there, and the directory was asked {asked}")
    trial.check(named(said)[0] == ([] if is_there else [did]), f"the account {'is' if is_there else 'is not'} there, and the log says {said!r}")
    await trial.die()
    return f"The account was {'there' if is_there else 'gone'} in the next life"


async def account_made(trial):
    """the sign-up was answered"""
    await trial.live(0)
    answer = await trial.sign_up("alice.pds.test")
    await trial.die()
    trial.check(answer is not None and answer.status == 200, "no account")
    did = trial.first()
    await trial.silence(did, 11 * MINUTE, 3 * HOUR)
    since = await trial.live(4 * HOUR, DIAMONDBACK_END_DIDS=did)
    await trial.quiet()
    trial.check(not trial.kinds(since), f"an operator named it by mistake, and the directory was asked {trial.kinds(since)}")
    trial.check(await trial.is_there(did), "the account is gone")
    await trial.die()


async def copied(trial):
    """a copy of the data was made during a sign-up that then went well, and a second server starts on it"""
    copies = {}
    # Before the directory has the DID, and when it is asked for the document.
    for handle, moment in ("alice", "genesis"), ("bob", "get"):
        if not copies:
            await trial.live(0)

        async def hold(what, did):
            if what == moment:
                copies[did] = await trial.copy(handle)

        trial.world.hold = hold
        answer = await trial.sign_up(f"{handle}.pds.test")
        trial.check(answer is not None and answer.status == 200, f"{handle} got no account")
        trial.world.hold = None
    for did, copy in copies.items():
        try:
            await copy.left_alone(did, 0, 20 * MINUTE, 3 * HOUR, 48 * HOUR)
        finally:
            copy.kill()
    trial.check(all([await trial.is_there(did) for did in copies]) and len(copies) == 2, "an account is gone")
    trial.check(not trial.world.ended, f"ended {trial.world.ended}")
    await trial.die()
    for did in copies:
        await trial.silence(did, 11 * MINUTE)


async def waits_for_the_claim(trial):
    """no tombstone goes out before the claim is on disk"""
    await trial.killed("after", "genesis", 0)
    after = []
    for least in ("0", "500000"):
        # The first of these has another folder, so that both have the same to do.
        copy = trial.folder / "copy"
        if least == "0":
            shutil.copytree(trial.folder / "data", copy)
        await trial.live(11 * MINUTE, LEAST_SYNC_US=least, DIAMONDBACK_END_DIDS=trial.first())
        await asyncio.sleep(2)
        await trial.quiet()
        after += [at - trial.started for what, _, at in trial.world.asked if what == "tombstone"][len(after) :][:1]
        await trial.die()
        if least == "0":
            shutil.rmtree(trial.folder / "data")
            copy.rename(trial.folder / "data")
    # The server listens and begins to look at about the same time.
    trial.check(len(after) == 2 and after[0] < 0.3 and after[1] > 0.4, f"the tombstones came {after} s after the start")
    return f"The tombstone came {after[0]:.2f} s after the start, and {after[1]:.2f} s with syncs that take 0.5 s" if len(after) == 2 else None


async def claimed(trial):
    """the claim is on disk, and the tombstone never got there"""
    await trial.killed("after", "genesis", 0)
    did = trial.first()
    await trial.killed("before", "tombstone", 11 * MINUTE, DIAMONDBACK_END_DIDS=did)
    trial.check(did not in trial.world.ended, "it was ended already")
    since = await trial.live(3 * HOUR)
    said = await trial.quiet()
    trial.check(trial.kinds(since) == ["tombstone"] and did in trial.world.ended, f"asked {trial.kinds(since)}, the log says {said!r}")
    await trial.die()
    await trial.silence(did, 6 * HOUR)


async def ended(trial):
    """the directory took the tombstone, and the server never heard so"""
    await trial.killed("after", "genesis", 0)
    did = trial.first()
    await trial.killed("after", "tombstone", 11 * MINUTE, DIAMONDBACK_END_DIDS=did)
    trial.check(did in trial.world.ended, "it wasn't ended")
    since = await trial.live(12 * MINUTE)
    said = await trial.quiet()
    trial.check(trial.kinds(since) == ["tombstone", "get"], f"asked {trial.kinds(since)}")
    trial.check("it had ended in the PLC directory already" in said, f"the log says {said!r}")
    await trial.die()
    await trial.silence(did, 22 * MINUTE, 6 * HOUR)


# ---- Any moment


async def at_any_time(trial):
    """many sign-ups at once, some of which the directory answers with a 500, kills at any time, also while old DIDs are ended, and servers on copies"""
    args, world = trial.args, trial.world
    dice = random.Random(args.seed)
    world.pause, world.trouble = 0.02, 0.1
    answers, made, ahead, left, copies = collections.Counter(), {}, 0, [], 0

    async def client():
        while is_open:
            handle = f"user{trial.count}.pds.test"
            answer = await trial.sign_up(handle)
            answers[answer.status if answer else "none"] += 1
            if answer is None:
                return
            if answer.status == 200:
                made[answer.json()["did"]] = handle

    async def in_peace(**more):
        """What the directory was asked, and what the log leaves to the operator."""
        nonlocal ahead
        ahead += 11 * MINUTE
        since = await trial.live(ahead, **more)
        said = await trial.quiet()
        await trial.die()
        return trial.kinds(since), named(said)

    for round_ in range(args.rounds):
        ahead += 11 * MINUTE
        more = {"DIAMONDBACK_END_DIDS": ",".join(left)} if left and round_ % 3 == 2 else {}
        await trial.live(ahead, SLOW_SYNC_US=str(dice.choice([1, 5_000, 20_000])), **more)
        is_open, copy = True, None
        clients = [asyncio.create_task(client()) for _ in range(8)]
        await asyncio.sleep(0.05 + dice.random() * 1.5)
        if round_ % 3 == 0:
            copy = await trial.copy("copy")
            await asyncio.sleep(0.3)
        is_open = False
        await trial.die()
        await asyncio.gather(*clients)
        left = named("\n".join(trial.server.said()))[0]
        if copy:
            await copy.live(ahead + 20 * MINUTE)
            await copy.quiet()
            await copy.die()
            copies += 1
    _, (left, count) = await in_peace()
    first = count
    while left:
        await in_peace(DIAMONDBACK_END_DIDS=",".join(left))
        before, (_, (left, count)) = count, await in_peace()
        if count >= before:
            trial.check(False, f"the operator named {before} DIDs, and {count} are left")
            break
    asked, _ = await in_peace()
    trial.check(not asked, f"in the last life the directory was still asked {asked}")
    await trial.live(ahead)
    there = {did for did in world.operations if await trial.is_there(did)}
    await trial.die()
    tried = {did for what, did, _ in world.asked if what == "tombstone"}
    trial.check(not there & tried, f"{len(there & tried)} DIDs have an account and got a tombstone: {sorted(there & tried)[:3]}")
    trial.check(made.keys() <= there, f"{len(made.keys() - there)} accounts were acknowledged and aren't there")
    left = world.operations.keys() - there - world.ended
    trial.check(not left, f"{len(left)} DIDs have no account and were never ended: {sorted(left)[:3]}")
    return (
        f"{args.rounds} kills under load, {copies} servers on copies. Sign-ups answered: {dict(answers)}. The directory took {len(world.operations)} DIDs: "
        f"{len(there)} have an account, {len(there - made.keys())} of them without an answer, and {len(world.ended)} were ended. At the end {first} were left "
        f"to the operator. It got {trial.kinds(0).count('tombstone')} tombstones"
    )


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", default=str(RIG / "target/debug/diamondback"))
    parser.add_argument("--seed", type=int, default=random.SystemRandom().randrange(1 << 31))
    parser.add_argument("--rounds", type=int, default=60)
    args = parser.parse_args()
    print(f"seed {args.seed}, {args.binary}")
    is_bad = False
    for moment in (
        waits_for_the_row, before_the_directory, after_the_directory, account_under_way, account_made, copied, waits_for_the_claim, claimed, ended, at_any_time,
    ):  # fmt: skip
        trial = Trial(args, moment.__name__)
        await trial.begin()
        try:
            note = await moment(trial)
        finally:
            trial.kill()
        is_bad |= bool(trial.bad)
        print(f"{moment.__name__}, {moment.__doc__}: {'BAD: ' + '; '.join(trial.bad) if trial.bad else 'as it has to be'}.{' ' + note if note else ''}", flush=True)
    sys.exit(1 if is_bad else 0)


if __name__ == "__main__":
    asyncio.run(main())
