#!/usr/bin/env python3
"""What hardly ever happens to a backup, each made on purpose, with a bucket that takes its time.

    tools/rig/build.py --real store build
    tools/backup/rare.py [--binary FILE] [held] [hushed] [holes] [nothing] [apart]
    tools/backup/plants.py gives-up && tools/backup/rare.py --binary $RIG/../plants/gives-up ended

  held     two servers begin with one place in the same seconds, and the claim of the first is there only when the second has gone on. So there are two, and only the second one's counts
  hushed   both claims are there at once, and neither server gets an answer. Both have to take theirs back, or both wait for good
  holes    somebody has removed two parts of the log. The server sends it once more, and is killed when it has mended the first. The next one has to see the second, and to call nothing safe before that is there

  nothing  something in front of the bucket says 404 to everything for a while, as some do when what is behind them starts again: to a server that runs, and to one that begins. Nothing of that is a word of the bucket
  apart    an older copy is put back while the bucket is away. After ten seconds the server goes on, and people write. Then the bucket is back, the next start is refused, and somebody says `renumber`, as the log tells. What a
           restore brings after that has to be what this server has, though the old one had written something else at the same positions
  ended    the same as `nothing` with a program whose thread ends at such an answer, as ours did once. Then it has to say so at once. Only if it is asked for

The exit status is 0 if all went as expected.
"""

import argparse
import asyncio
import datetime
import json
import os
import pathlib
import shutil
import signal
import sys
import time

HERE = pathlib.Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent / "rig"), str(HERE.parent / "rig/crash"), str(HERE.parent)]

import ends  # noqa: E402
import kills  # noqa: E402
from accounts import NOTE, Session  # noqa: E402
from server import free_port  # noqa: E402

FOLDER = pathlib.Path(os.environ.get("TMPDIR", ends.RIG.parent / "tmp")) / "backup-rare"
MB = 1 << 20
checks = [0, 0]


def check(is_right, what):
    checks[not is_right] += 1
    print(f"{'ok   ' if is_right else 'WRONG'} {what}", flush=True)
    return is_right


class Place:
    """A bucket in a folder, and what the servers have to know of it."""

    def __init__(self, name):
        self.name, self.port, self.process = name, free_port(), None
        self.folder = FOLDER / f"{name}-bucket"
        shutil.rmtree(self.folder, ignore_errors=True)
        self.folder.mkdir(parents=True)
        url = f"http://127.0.0.1:{self.port}/bucket"
        kills.Outside.store = url
        ends.World = kills.Outside
        its = {"BUCKET": url, "ACCESS_KEY": "key", "SECRET_KEY": "secret", "REGION": "us-east-1", "PREFIX": "rare", "KEY": "11" * 32}
        self.settings = {f"DIAMONDBACK_BACKUP_{name}": value for name, value in its.items()}

    async def open(self, *how):
        await self.close()
        nothing = asyncio.subprocess.DEVNULL
        self.process = await asyncio.create_subprocess_exec(sys.executable, str(HERE / "bucket.py"), "--port", str(self.port), "--folder", str(self.folder), *how, stdout=nothing, stderr=nothing)
        for _ in range(500):
            try:
                (await asyncio.open_connection("127.0.0.1", self.port))[1].close()
                return
            except OSError:
                await asyncio.sleep(0.02)
        sys.exit("the bucket doesn't begin")

    async def close(self):
        if self.process:
            self.process.terminate()
            await self.process.wait()
            self.process = None

    def there(self, kind):
        return sorted(path for path in (self.folder / "rare" / kind).rglob("*") if path.is_file())


def site(name, binary):
    return ends.Site(name, binary, FOLDER / name)


async def end(its, how=signal.SIGTERM):
    its.server.process.send_signal(how)
    await its.server.process.wait()


def said(its, since=0):
    return [line for line in its.server.log.read_text()[since:].splitlines() if "backup to" in line]


async def report(its):
    answer = await its.client().ask("GET", "/operator/backup", token=its.server.admin)
    return answer.json()["backups"][0]


async def until(its, what, is_so, seconds=90):
    end = time.monotonic() + seconds
    while not is_so(last := await report(its)):
        if time.monotonic() > end:
            check(False, f"not after {seconds} s: {what}: {json.dumps({name: last.get(name) for name in ('state', 'why', 'safeAt', 'bytesAtRisk')})}")
            return last
        await asyncio.sleep(0.2)
    return last


async def write(its, count, size):
    """Records of the first account."""
    client, account = its.client(), its.accounts[0]
    for _ in range(count):
        record = {"$type": NOTE, "text": os.urandom(size // 2).hex()}
        while (answer := await client.post("com.atproto.repo.createRecord", {"repo": account.did, "collection": NOTE, "record": record}, account.token)).status == 429:
            await asyncio.sleep(0.3)
        assert answer.status == 200, answer.error
    client.close()


async def restore(its, name):
    """Gives the exit status, what it says, and up to when it has everything."""
    folder = its.folder / name
    process = await asyncio.create_subprocess_exec(str(its.binary), "restore", "--no-wait", str(folder), env=dict(its.server.environment), stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.STDOUT)
    text = (await process.communicate())[0].decode()
    moment = text.partition("it has all that was done before ")[2].partition(",")[0]
    return process.returncode, text, moment and datetime.datetime.fromisoformat(moment)


async def held(binary):
    place = Place("held")
    await place.open("--held", "claims/:9")
    one, two = site("held-1", binary), site("held-2", binary)
    beginning = asyncio.create_task(one.begin(1, **place.settings))
    await asyncio.sleep(1.2)
    await two.begin(1, **place.settings)
    await beginning
    await write(two, 5, 100)
    end_ = time.monotonic() + 60
    while len(place.there("claims")) < 2 and time.monotonic() < end_:
        await asyncio.sleep(0.2)
    if len(place.there("claims")) < 2:
        sys.exit("VOID: the late claim never came, so this says nothing")
    await until(two, "the second one is well", lambda it: it["state"] == "well")
    # Which of the two is the first by its name is chance, and a program that takes that one is right half of the time.
    order = "first" if max(place.there("claims"), key=lambda path: path.stat().st_mtime) == place.there("claims")[0] else "second"
    status, text, _ = await restore(two, "again")
    check(status == 0, f"with a late claim that is the {order} by its name a restore works{'' if status == 0 else ': ' + text}")
    state = await report(one)
    check(state["state"] in ("refused", "starting"), f"the first one backs up nothing: {state['state']}: {state.get('why')}")
    await end(two)
    await two.start()
    await write(two, 5, 100)
    await until(two, "the second one goes on after another start", lambda it: it["state"] == "well")
    for its in (one, two):
        await end(its, signal.SIGKILL)
    status, _, _ = await restore(two, "at-the-end")
    check(status == 0, "and a restore works after that")
    await place.close()


async def hushed(binary):
    place = Place("hushed")
    await place.open("--hushed", "claims/:8:2")
    both = [site("hushed-1", binary), site("hushed-2", binary)]
    await asyncio.gather(*(its.begin(1, **place.settings) for its in both))
    end_ = time.monotonic() + 120
    while time.monotonic() < end_:
        states = [(await report(its))["state"] for its in both]
        if "well" in states:
            break
        await asyncio.sleep(0.5)
    if check(states.count("well") == 1, f"one of them begins: {states}"):
        winner = both[states.index("well")]
        await write(winner, 5, 100)
        await asyncio.sleep(2)
        await until(winner, "all is there", lambda it: it["bytesAtRisk"] == 0)
        status, text, _ = await restore(winner, "again")
        check(status == 0, f"and a restore works{'' if status == 0 else ': ' + text}")
    else:
        for its in both:
            print("     ", *said(its)[-3:], sep="\n      ")
    for its in both:
        await end(its, signal.SIGKILL)
    await place.close()


async def holes(binary):
    place = Place("holes")
    await place.open()
    its = site("holes", binary)
    await its.begin(1, **place.settings)

    def pieces():
        """Those of the log: from, to, and the file."""
        found = [(*(int(part, 16) for part in path.name.split("-")[:2]), path) for path in place.there("log")]
        return sorted(found, key=lambda piece: piece[:2])

    def reaches():
        at = pieces()[0][0]
        for start, stop, _ in pieces():
            if start <= at:
                at = max(at, stop)
        return at

    began = time.monotonic()
    # The first hole is far enough from the end that a start doesn't come to it by itself.
    while sum(path.stat().st_size for *_, path in pieces()) < 110 * MB and time.monotonic() - began < 300:
        await write(its, 40, 60_000)
    await asyncio.sleep(3)
    await end(its)
    await place.close()
    all_ = pieces()
    first, last = all_[0][0], max(stop for _, stop, _ in all_)
    gone = []
    for far in (8, 60):
        start, stop = next((start, stop) for start, stop, _ in all_ if start - first > far * MB)
        gone.append((start, stop))
        for one in all_:
            if one[0] < stop and one[1] > start:
                one[2].unlink(missing_ok=True)
    print(f"      {(last - first) // MB} MB of log, and it is gone at " + " and ".join(f"{(start - first) / MB:.0f} to {(stop - first) / MB:.0f} MB" for start, stop in gone))
    if last - gone[1][0] < 48 * MB:
        sys.exit("VOID: the second hole is too near to the end")
    # A piece takes up to 14 s, so there is time to end in the middle.
    await place.open("--slow", "log/:14")
    mark = its.server.log.stat().st_size
    await its.start()
    while reaches() == gone[0][0] and time.monotonic() - began < 600:
        await asyncio.sleep(0.2)
    state = await report(its)
    check("safeAt" not in state, f"while it mends it calls nothing safe: {state['state']} {state.get('safeAt')}")
    await end(its, signal.SIGKILL)
    if reaches() >= gone[1][1]:
        sys.exit("VOID: both holes were mended before the server was killed")
    check(any("A PART OF THE LOG" in line for line in said(its, mark)), "it says that a part of the log isn't there")
    await place.open()
    await its.start()
    begun = datetime.datetime.now(datetime.timezone.utc)
    await write(its, 5, 100)
    await until(its, "the next one is well", lambda it: it["state"] == "well" and it["safeAt"] > f"{begun + datetime.timedelta(seconds=1):%Y-%m-%dT%H:%M:%S}")
    check(reaches() == max(stop for _, stop, _ in pieces()), "when it says that all is well the log has no hole")
    await end(its, signal.SIGKILL)
    status, text, moment = await restore(its, "again")
    check(status == 0 and "NOT THE NEWEST" not in text and moment and moment >= begun, f"and a restore has all to the end{'' if moment and moment >= begun else ': ' + text}")
    await place.close()


async def say_404(reader, writer):
    try:
        while await reader.readline():
            length = 0
            while (head := await reader.readline()).strip():
                if head.lower().startswith(b"content-length:"):
                    length = int(head.split(b":")[1])
            await reader.readexactly(length)
            writer.write(b"HTTP/1.1 404 Not Found\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: 19\r\n\r\n404 page not found\n")
            await writer.drain()
    except (OSError, EOFError):
        pass
    finally:
        writer.close()


async def nothing(binary):
    place = Place("nothing")
    await place.open()
    its = site("nothing", binary)
    await its.begin(1, **place.settings)
    await write(its, 5, 100)
    await until(its, "it is well", lambda it: it["state"] == "well")
    for at_start in (False, True):
        if at_start:
            await end(its)
        await place.close()
        proxy = await asyncio.start_server(say_404, "127.0.0.1", place.port, reuse_address=True)
        if at_start:
            await its.start()
        for _ in range(20):
            await write(its, 1, 100)
            await asyncio.sleep(0.3)
        state = await report(its)
        who = "a server that begins" if at_start else "a server that runs"
        check(state["state"] in ("failing", "starting") and "404" in state.get("trouble", ""), f"{who} says that it gets nowhere: {state['state']}: {state.get('trouble')}")
        proxy.close()
        proxy.close_clients()
        await place.open()
        begun = datetime.datetime.now(datetime.timezone.utc)
        await write(its, 5, 100)
        # It waits for 30 s at the most between two tries.
        await until(its, f"{who} goes on by itself", lambda it, begun=begun: it["state"] == "well" and it["safeAt"] > f"{begun + datetime.timedelta(seconds=1):%Y-%m-%dT%H:%M:%S}")
    await end(its, signal.SIGKILL)
    status, text, moment = await restore(its, "again")
    check(status == 0 and "NOT THE NEWEST" not in text and moment and moment >= begun, f"and a restore has all to the end{'' if moment and moment >= begun else ': ' + text}")
    await place.close()


async def records(its):
    """The status and the texts of the first account."""
    client, account = its.client(), its.accounts[0]
    answer = await client.get("com.atproto.repo.listRecords", repo=account.did, collection=NOTE, limit=100)
    client.close()
    return answer.status, sorted(record["value"]["text"] for record in answer.json().get("records", []))


async def apart(binary):
    place = Place("apart")
    await place.open()
    its = site("apart", binary)
    await its.begin(1, **place.settings)
    await write(its, 5, 100)
    await until(its, "it is well", lambda it: it["state"] == "well")
    await end(its)
    data, copy = its.folder / "data", its.folder / "copy"
    shutil.copytree(data, copy)
    await its.start()
    await write(its, 20, 100)
    await asyncio.sleep(2)
    await end(its)
    shutil.rmtree(data)
    copy.rename(data)
    await place.close()
    took = await its.start()
    check(took > 9, f"without the bucket the older copy is served, after {took:.1f} s")
    await write(its, 8, 100)
    await asyncio.sleep(1)
    await end(its)
    await place.open()
    mark = its.server.log.stat().st_size
    check(await its.server.start() is None and any("OLDER THAN ITS BACKUP" in line for line in said(its, mark)), "with the bucket it is refused")
    process = await asyncio.create_subprocess_exec(str(binary), "renumber", str(data), "--old-has-ended", env=dict(its.server.environment), stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.STDOUT)
    text = (await process.communicate())[0].decode()
    check(process.returncode == 0, f"renumber{'' if process.returncode == 0 else ': ' + text}")
    await its.start()
    # All sessions have ended with that.
    client, account = its.client(), its.accounts[0]
    account.sessions = [Session((await client.post("com.atproto.server.createSession", {"identifier": account.did, "password": account.password})).json())]
    client.close()
    await write(its, 5, 100)
    begun = datetime.datetime.now(datetime.timezone.utc)
    await until(its, "it is well again", lambda it: it["state"] == "well" and it["safeAt"] > f"{begun + datetime.timedelta(seconds=1):%Y-%m-%dT%H:%M:%S}")
    there = await records(its)
    check(there[0] == 200 and len(there[1]) == 18, f"it has what the copy had, what it wrote by itself, and what came since: {there[0]}, {len(there[1])} records")
    await end(its)
    status, text, _ = await restore(its, "again")
    if check(status == 0 and "NOT THE NEWEST" not in text, f"a restore works{'' if status == 0 else ': ' + text}"):
        shutil.rmtree(data)
        (its.folder / "again").rename(data)
        await its.start()
        again = await records(its)
        check(again == there, f"and brings the same: {again[0]}, {len(again[1])} records")
        await end(its, signal.SIGKILL)
    await place.close()


async def ended(binary):
    place = Place("ended")
    await place.open()
    its = site("ended", binary)
    await its.begin(1, **place.settings)
    await until(its, "it is well", lambda it: it["state"] == "well")
    await place.close()
    proxy = await asyncio.start_server(say_404, "127.0.0.1", place.port, reuse_address=True)
    await write(its, 1, 100)
    await asyncio.sleep(3)
    state = await report(its)
    check(state["state"] == "refused" and "has ended" in state.get("why", ""), f"the state says that a thread has ended: {state['state']}: {state.get('why')}")
    check(any("NOTHING IS BACKED UP ANY MORE" in line for line in said(its)), "and so does the log")
    proxy.close()
    proxy.close_clients()
    await end(its, signal.SIGKILL)


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=pathlib.Path, default=ends.RIG / "target/debug/diamondback")
    parser.add_argument("which", nargs="*", metavar="NAME", help="held, hushed, holes, nothing, apart, or all five; or ended")
    args = parser.parse_args()
    for work in (held, hushed, holes, nothing, apart, ended):
        if work.__name__ in (args.which or ["held", "hushed", "holes", "nothing", "apart"]):
            await work(args.binary)
    print(f"{checks[0]} checks went as expected, {checks[1]} didn't")
    sys.exit(1 if checks[1] else 0)


if __name__ == "__main__":
    asyncio.run(main())
