#!/usr/bin/env python3
"""Videos of up to 300 MB go into files as they come, with the real program and the real store.

    tools/rig/build.py --real store build
    tools/surface/large_blobs.py [--binary PATH] [--folder PATH] [--only SCENE]

Alice's video is killed again and again on its way: at any moment, and right after its last byte, when it gets its name and its row. After each kill all of it is here or nothing, and what was answered
stays. Bob's is as large as a post may have one, and the server takes some MB of memory for it, coming and going. Slow ones keep neither imports nor pictures out, and give their places to who waits.
Erin sends more at once than an account has places for: the others wait, in their order, for 25 s, and as many as may wait cost little. A server that is told to end doesn't wait for one. The exit status is 1 if something was wrong, or if there were more or fewer checks than CHECKS.
"""

import argparse
import asyncio
import contextlib
import hashlib
import pathlib
import random
import signal
import socket
import struct
import sys
import time

import move
from move import CAR, NOTE, RIG, SCRATCH, Move, Place, R, S, Y, cid_of, cid_text, encode, file_of, note
from server import Server, free_port

CHECKS = 78
FILM = 300_000_000
KILLS, LATE_KILLS = 16, 16
MB = 1_000_000
# What one upload or download may take of memory, in MB. The film would be 300.
MOST = 40


def film(length, seed):
    """Bytes that begin like a video, and that nobody can make shorter."""
    return b"\0\0\0\x18ftypmp42" + random.Random(seed).randbytes(length - 12)


class Answer:
    def __init__(self, head, body):
        start, *lines = head.decode("latin-1").split("\r\n")
        self.status, self.body = int(start.split(" ")[1]), body
        self.headers = {name.lower(): value.strip() for name, _, value in (line.partition(":") for line in lines if line)}


async def send(port, token, data, client="10.1.0.2", pace=2000 * MB, method=R + "uploadBlob", kind="video/mp4", is_chunked=False, sent=None):
    """POSTs `data`, so many bytes in a second. None if there is no answer. `sent`: an event for when the last byte is on its way."""
    try:
        reader, writer = await asyncio.open_connection("127.0.0.1", port, limit=1 << 20)
    except OSError:
        return None
    try:
        length = "Transfer-Encoding: chunked" if is_chunked else f"Content-Length: {len(data)}"
        head = [f"POST /xrpc/{method} HTTP/1.1", "Host: new.test", f"X-Forwarded-For: {client}", "Connection: close", f"Authorization: Bearer {token}", f"Content-Type: {kind}", length]
        writer.write("\r\n".join(head).encode() + b"\r\n\r\n")
        size, began, view = max(min(1_000_000, pace // 20), 1), time.monotonic(), memoryview(data)

        async def write():
            for at in range(0, len(data), size):
                piece = view[at : at + size]
                writer.write(b"%x\r\n" % len(piece) + bytes(piece) + b"\r\n" if is_chunked else piece)
                await writer.drain()
                if (early := began + (at + size) / pace - time.monotonic()) > 0:
                    await asyncio.sleep(early)
            if is_chunked:
                writer.write(b"0\r\n\r\n")
            if sent:
                sent.set()

        writing = asyncio.create_task(write())
        try:
            # The answer may come before all is sent, and while nobody takes any of it.
            head = await reader.readuntil(b"\r\n\r\n")
        finally:
            writing.cancel()
            await asyncio.gather(writing, return_exceptions=True)
        answer = Answer(head, b"")
        answer.body = await reader.readexactly(int(answer.headers.get("content-length", 0)))
        answer.took = time.monotonic() - began
        return answer
    except asyncio.CancelledError:
        # Whoever sends it goes, and says so: without this Linux keeps what it has, and the server hears nothing.
        writer.get_extra_info("socket").setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
        writer.transport.abort()
        raise
    except (OSError, EOFError):
        return None
    finally:
        writer.close()


async def fetch(port, did, cid, pace=None):
    """The digest of a blob, read as fast as it comes or at this pace."""
    reader, writer = await asyncio.open_connection("127.0.0.1", port, limit=1 << 20)
    writer.write(f"GET /xrpc/{Y}getBlob?did={did}&cid={cid} HTTP/1.1\r\nHost: new.test\r\nX-Forwarded-For: 10.1.0.3\r\nConnection: close\r\n\r\n".encode())
    head = await reader.readuntil(b"\r\n\r\n")
    digest, size, began = hashlib.sha256(), 0, time.monotonic()
    while piece := await reader.read(1 << 20):
        digest.update(piece)
        size += len(piece)
        if pace and (early := began + size / pace - time.monotonic()) > 0:
            await asyncio.sleep(early)
    writer.close()
    return int(head.split(b" ")[1]), size, digest.digest()


class Films(Move):
    async def begin(self):
        self.world = move.Directory()
        self.egress = await self.world.start()
        self.new = await self.start("new", {})

    async def start(self, name, more):
        place = Place(self, name, self.egress)
        more = more | {"DIAMONDBACK_HOSTNAME": "new.test", "DIAMONDBACK_APPVIEW": "did:web:view.test", "DIAMONDBACK_BLOB_LIMIT": str(FILM)}
        place.server = Server(self.binary, self.folder / name, free_port(), self.egress, more=more)
        await place.start()
        return place

    async def sign_up(self, name):
        made = await self.new.client.post(S + "createAccount", {"handle": f"{name}.new.test", "email": f"{name}@mail.test", "password": f"the password of {name}"})
        made = made.json()
        return made["did"], made["accessJwt"]

    @property
    def port(self):
        return self.new.server.port

    def left(self):
        """Files that no row names yet or any more, and the names of all blobs."""
        blobs = self.new.server.folder / "data/blobs"
        return [path.name for path in blobs.glob("passing/*")], sorted(path.name for path in blobs.glob("[0-9]*/*"))

    async def are_left(self, names):
        """The sweep of a start goes on for a moment."""
        for _ in range(200):
            if (found := self.left()) == ([], sorted(names)):
                break
            await asyncio.sleep(0.05)
        return found

    async def use(self, did, token, blob):
        record = {"$type": NOTE, "text": "a film", "film": blob}
        return await self.new.client.post(R + "createRecord", {"repo": did, "collection": NOTE, "record": record}, token)

    def memory(self, is_new=False):
        """The most MB that it has had since the last look with `is_new`, or what it has now with that."""
        pid = self.new.server.process.pid
        status = pathlib.Path(f"/proc/{pid}/status").read_text()
        if is_new:
            pathlib.Path(f"/proc/{pid}/clear_refs").write_text("5")
            return int(status.partition("VmRSS:")[2].split()[0]) / 1000
        return int(status.partition("VmHWM:")[2].split()[0]) / 1000


async def with_kills(run):
    did, token = await run.sign_up("alice")
    chance, kept, middle, outcomes = random.Random(5), [], 0, set()
    for number in range(KILLS + LATE_KILLS):
        is_late = number >= KILLS
        data = film(chance.randrange(9, 40) * MB, number)
        name, sent = cid_text(cid_of(move.RAW, data)), asyncio.Event()
        client = asyncio.create_task(send(run.port, token, data, pace=(1000 if is_late else 60) * MB, sent=sent, is_chunked=number % 3 == 0))
        if is_late:
            await sent.wait()
            await asyncio.sleep(chance.random() ** 2 * 0.2)
        else:
            await asyncio.sleep(chance.random() * 0.6)
        middle += not sent.is_set()
        run.new.stop()
        answer = await client
        await run.new.again()
        status = None if answer is None else answer.status
        # Whoever hasn't heard an answer finds out what is here by sending it again, or by a record that names it.
        used = await run.use(did, token, {"$type": "blob", "ref": {"$link": name}, "mimeType": "video/mp4", "size": len(data)})
        outcomes.add((is_late, status, used.status))
        if status not in (None, 200) or status == 200 and used.status != 200:
            run.check(f"kill {number}", (status, used.status), "no answer, or one that stays")
        if used.status == 200:
            kept.append((name, len(data), hashlib.sha256(data).digest()))
        found = await run.are_left([one[0] for one in kept])
        if found != ([], sorted(one[0] for one in kept)):
            run.check(f"what is here after kill {number}", found, kept)
    run.check("most of the first kills came in the middle", middle > KILLS // 2, True)
    run.check("some of the late ones came before there was a row, and some after", {(True, None, 200), (True, None, 400)} <= outcomes or {(True, 200, 200), (True, None, 400)} <= outcomes, True)
    run.check("all that is here is whole", [await fetch(run.port, did, name) for name, _, _ in kept], [(200, size, digest) for _, size, digest in kept])
    data = film(40 * MB, 99)
    answer = await send(run.port, token, data)
    run.check("after all that one comes through", answer and answer.status, 200)
    print(f"alice: {KILLS + LATE_KILLS} kills, {middle} of them in the middle of a film, and {len(kept)} films were here afterwards")


async def with_memory(run):
    did, token = await run.sign_up("bob")
    data = film(FILM, "bob")
    name, digest = cid_text(cid_of(move.RAW, data)), hashlib.sha256(data).digest()
    took = {}
    # What it has kept from before would hide what it takes.
    await run.new.kill()
    before = run.memory(is_new=True)

    async def measure(what, work):
        run.memory(is_new=True)
        began = time.monotonic()
        found = await work
        took[what] = (round(run.memory() - before, 1), round(time.monotonic() - began, 1))
        if took[what][0] > MOST:
            run.check(f"the memory for {what}", took[what][0], f"no more than {MOST} MB")
        return found

    run.check("one byte too much", (await send(run.port, token, data + b"x")).status, 413)
    run.check("and in chunks", (await send(run.port, token, data + b"x", is_chunked=True)).status, 413)
    answer = await measure("300 MB that come", send(run.port, token, data))
    run.check("the film is here", (answer.status, name.encode() in answer.body, b'"mimeType":"video/mp4"' in answer.body), (200, True, True))
    answer = await measure("300 MB that come in chunks", send(run.port, token, data, is_chunked=True, kind="*/*"))
    run.check("once more, in chunks", (answer.status, name.encode() in answer.body), (200, True))
    run.check("a record", (await run.use(did, token, {"$type": "blob", "ref": {"$link": name}, "mimeType": "video/mp4", "size": FILM})).status, 200)
    run.check("and back", await measure("300 MB that go", fetch(run.port, did, name)), (200, FILM, digest))
    run.check("and back, slowly", await measure("300 MB that go to somebody slow", fetch(run.port, did, name, 100 * MB)), (200, FILM, digest))
    others = [await run.sign_up(f"bob{number}") for number in range(4)]
    films = [film(100 * MB, number) for number in range(4)]
    answers = await measure("four of 100 MB at once", asyncio.gather(*(send(run.port, token, data) for (_, token), data in zip(others, films, strict=True))))
    run.check("four at once", [answer and answer.status for answer in answers], [200] * 4)

    # The same address has something else to ask all the time.
    is_over, busy = asyncio.Event(), []

    async def asks():
        while not is_over.is_set():
            busy.append((await run.new.client.get(Y + "getRepoStatus", did=did)).status)
            await asyncio.sleep(0.005)

    asking = asyncio.create_task(asks())
    answer = await send(run.port, token, film(200 * MB, 7), client="10.1.0.1", pace=150 * MB)
    is_over.set()
    await asking
    run.check("beside other requests of the same address", (answer and answer.status, set(busy), len(busy) > 50), (200, {200}, True))
    run.check("nothing passing is left", run.left()[0], [])
    print(f"bob: beside the {before:.0f} MB of a new process, MB of memory and seconds for " + ", ".join(f"{what}: {mb} and {seconds}" for what, (mb, seconds) in took.items()))


async def with_backup(run):
    """The film goes into the backup and comes from there, and neither takes it into memory."""
    first, target = run.new, run.folder / "target"
    target.mkdir()
    settings = {"DIAMONDBACK_BACKUP_FOLDER": str(target), "DIAMONDBACK_BACKUP_KEY": f"{random.getrandbits(256):064x}"}
    run.new = await run.start("backed", settings)
    did, token = await run.sign_up("dora")
    data = film(FILM, "dora")
    name = cid_text(cid_of(move.RAW, data))
    before = run.memory(is_new=True)
    answer = await send(run.port, token, data)
    used = await run.use(did, token, {"$type": "blob", "ref": {"$link": name}, "mimeType": "video/mp4", "size": FILM})
    run.check("a film with a backup", (answer.status, used.status), (200, 200))
    size = lambda: sum(path.stat().st_size for path in target.rglob("*") if path.is_file())  # noqa: E731
    for _ in range(600):
        if size() > FILM:
            break
        await asyncio.sleep(0.1)
    # And what belongs to it: a point is written each second.
    await asyncio.sleep(5)
    run.check("the backup has it", FILM < size() < FILM * 1.1, True)
    sent = run.memory() - before
    run.new.server.signal(signal.SIGTERM)
    await run.new.server.end()
    environment = {key: value for key, value in run.new.server.environment.items() if key.startswith("DIAMONDBACK_BACKUP") or key.endswith(("ROTATION_KEY", "SESSION_SECRET", "EGRESS"))}
    restored = run.folder / "restored"
    restored.mkdir()
    program = await asyncio.create_subprocess_exec("/usr/bin/time", "-f", "%M KB", run.binary, "restore", "--no-wait", str(restored / "data"), env=environment, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.STDOUT)
    said = (await program.communicate())[0].decode()
    file = next((restored / "data/blobs").glob(f"*/{name}"), None)
    run.check("and a restore brings it", (program.returncode, file and hashlib.sha256(file.read_bytes()).digest()), (0, hashlib.sha256(data).digest()))
    took = {"sending it": round(sent, 1), "the restore": round(int(said.split()[-2]) / 1000, 1)}
    # Four parts of 4 MB may be on their way, each of them once as it is and once encrypted. A restore has sixteen.
    run.check("the memory for that", (took["sending it"] < 80, took["the restore"] < 200), (True, True))
    print(f"dora: MB of memory for {took}")
    run.new.client.close()
    run.new = first


async def with_many_at_once(run):
    """More at once than there are places: the others wait, and nobody reads what they send."""
    did, token = await run.sign_up("erin")
    films, times = [film(20 * MB, f"erin{number}") for number in range(36)], []

    async def worker(own):
        for data in own:
            answer = await send(run.port, token, data, client="10.3.0.1")
            times.append((answer and answer.status, answer and answer.took))

    began = time.monotonic()
    await asyncio.gather(*(worker(films[number::6]) for number in range(6)))
    statuses = [status for status, _ in times]
    run.check("36 of 20 MB, six at once from one account", (statuses.count(200), len(statuses)), (36, 36))
    print(f"erin: 36 of 20 MB, six at once, in {time.monotonic() - began:.1f} s, and the longest took {max((took or 0) for _, took in times):.1f} s")

    # One place is taken for long, and the others go through the second one, in the order in which they came.
    held = asyncio.create_task(send(run.port, token, film(20 * MB, 100), client="10.3.0.1", pace=2 * MB))
    await asyncio.sleep(0.3)
    order, tasks = [], []

    async def noted(number):
        answer = await send(run.port, token, film(30 * MB, 101 + number), client="10.3.0.1", pace=150 * MB)
        order.append((number, answer and answer.status))

    for number in range(8):
        tasks.append(asyncio.create_task(noted(number)))
        await asyncio.sleep(0.03)
    await asyncio.gather(*tasks)
    run.check("they go in their order", order, [(number, 200) for number in range(8)])
    held.cancel()
    await asyncio.gather(held, return_exceptions=True)

    # Whoever just closes while they wait isn't noticed: Linux keeps what they had sent, and the end behind that. When it is their turn they keep the next one from its place for a moment.
    slow = [asyncio.create_task(send(run.port, token, film(20 * MB, 120 + number), client="10.3.0.1", pace=5 * MB)) for number in range(2)]
    await asyncio.sleep(0.3)
    for number in range(3):
        quiet = socket.create_connection(("127.0.0.1", run.port))
        quiet.sendall(f"POST /xrpc/{R}uploadBlob HTTP/1.1\r\nHost: new.test\r\nX-Forwarded-For: 10.3.0.1\r\nAuthorization: Bearer {token}\r\nContent-Type: video/mp4\r\nContent-Length: {20 * MB}\r\n\r\n".encode())
        quiet.setblocking(False)
        with contextlib.suppress(BlockingIOError):
            quiet.send(film(20 * MB, 130 + number))
        await asyncio.sleep(0.1)
        quiet.close()
    behind = await send(run.port, token, film(20 * MB, 140), client="10.3.0.1")
    run.check("those who have gone without a word", (behind and behind.status, behind and behind.took < 8), (200, True))
    print(f"erin: behind three that had gone it took {behind.took:.1f} s")
    run.check("and the two before", [answer.status for answer in await asyncio.gather(*slow)], [200] * 2)

    # Now nobody gets on for as long as anybody waits.
    slow = [asyncio.create_task(send(run.port, token, film(20 * MB, 200 + number), client="10.3.0.1", pace=400_000)) for number in range(2)]
    await asyncio.sleep(0.3)
    waits = [asyncio.create_task(send(run.port, token, film(20 * MB, 210 + number), client="10.3.0.1")) for number in range(8)]
    await asyncio.sleep(0.5)
    answer = await send(run.port, token, film(20 * MB, 220), client="10.3.0.1")
    run.check("one more than may wait hears so at once", (answer and answer.status, answer and answer.took < 2), (503, True))
    waits.pop(0).cancel()
    await asyncio.sleep(0.5)
    waits.append(asyncio.create_task(send(run.port, token, film(20 * MB, 221), client="10.3.0.1")))
    await asyncio.sleep(0.5)
    run.check("whoever goes makes room at once", waits[-1].done(), False)
    other = await run.sign_up("frank")
    answer = await send(run.port, other[1], film(20 * MB, 222), client="10.3.0.2")
    run.check("somebody else has a place", answer and answer.status, 200)
    answers = await asyncio.gather(*waits)
    run.check("their time is over", ([answer and answer.status for answer in answers], all(answer and 24 < answer.took < 28 for answer in answers)), ([503] * 8, True))
    waits = [asyncio.create_task(send(run.port, token, film(20 * MB, 230 + number), client="10.3.0.1")) for number in range(4)]
    await asyncio.sleep(0.5)
    run.new.client.close()
    began = time.monotonic()
    await run.new.client.post("com.atproto.admin.updateAccountPassword", {"did": did, "password": "another password"}, run.new.server.admin)
    answers = await asyncio.wait_for(asyncio.gather(*waits), 20)
    run.check("a new password ends the wait", ([answer and answer.status for answer in answers], time.monotonic() - began < 3), ([400] * 4, True))
    await asyncio.wait_for(asyncio.gather(*slow), 20)

    # As many as may wait, and what that costs.
    people = [await run.sign_up(f"gina{number}") for number in range(12)]
    slow = [asyncio.create_task(send(run.port, person[1], film(20 * MB, 300 + number), client=f"10.3.1.{number}", pace=400_000)) for number, person in enumerate(people[:8])]
    await asyncio.sleep(0.5)
    before = run.memory(is_new=True)
    same = film(20 * MB, 400)
    waits = [asyncio.create_task(send(run.port, people[number % 8][1], same, client=f"10.3.2.{number // 16}")) for number in range(64)]
    await asyncio.sleep(3)
    answer = await send(run.port, people[8][1], film(20 * MB, 500), client="10.3.3.1")
    run.check("64 wait, and no more", (answer and answer.status, [task.done() for task in waits].count(True)), (503, 0))
    took = run.memory() - before
    run.check("what they take of memory", took < MOST, True)
    answer = await send(run.port, people[9][1], film(1 * MB, 501), client="10.3.3.1")
    run.check("a picture has its way", answer and answer.status, 200)
    began = time.monotonic()
    run.new.server.signal(signal.SIGTERM)
    answers = await asyncio.wait_for(asyncio.gather(*waits), 5)
    run.check("they hear at once that the server ends", ([answer and answer.status for answer in answers], time.monotonic() - began < 2), ([503] * 64, True))
    run.check("which it does", (await run.new.server.end(), time.monotonic() - began < 12), (0, True))
    print(f"erin: 64 that wait take {took:.0f} MB")
    run.new.client.close()
    await asyncio.gather(*slow, return_exceptions=True)
    await run.new.start()
    run.check("nothing passing is left of them", run.left()[0], [])


async def with_slow_ones(run):
    people = [await run.sign_up(f"carol{number}") for number in range(11)]
    slow = [asyncio.create_task(send(run.port, token, film(13 * MB, number), client=f"10.2.0.{number}", pace=(100 if number == 3 else 270) * 1000)) for number, (_, token) in enumerate(people[:8])]
    began = time.monotonic()
    await asyncio.sleep(3)
    data = film(9 * MB, 8)
    answer = await send(run.port, people[8][1], data, client="10.2.0.8", is_chunked=True)
    run.check("one that doesn't say how long it is can't wait for a place", (answer and answer.status, answer and answer.took < 2), (503, True))
    answer = await send(run.port, people[8][1], film(1 * MB, 9), client="10.2.0.8")
    run.check("a picture has its way", answer and answer.status, 200)
    did, token = people[9]
    await run.new.post("off", S + "deactivateAccount", {}, token)
    file, _ = file_of(did, {f"{NOTE}/{i:05}": encode(note(i)) for i in range(200)} | {f"{NOTE}/large{i:03}": encode({"$type": NOTE, "text": random.Random(i).randbytes(450_000).hex()}) for i in range(40)})
    answer = await send(run.port, token, file, client="10.2.0.9", method=R + "importRepo", kind=CAR)
    run.check("and a repository that goes into a file too", (len(file) > 32 * MB, answer and answer.status), (True, 200))
    # After half a minute the slowest has had its time.
    await asyncio.sleep(max(15 - (time.monotonic() - began), 0))
    answer = await send(run.port, people[8][1], data, client="10.2.0.8")
    run.check("who waits gets the place of the slowest", (answer and answer.status, 28 < time.monotonic() - began < 34), (200, True))
    answer = await asyncio.wait_for(slow[3], 10)
    run.check("which hears why", (answer and answer.status, answer and b"The file came more slowly than 256 KiB in a second" in answer.body), (503, True))
    run.check("the others go on", [task.done() for task in slow], [number == 3 for number in range(8)])
    answers = await asyncio.gather(*(task for number, task in enumerate(slow) if number != 3))
    run.check("to their end", [answer and answer.status for answer in answers], [200] * 7)
    # A server that is told to end doesn't wait for one.
    late = asyncio.create_task(send(run.port, people[10][1], film(9 * MB, 10), pace=200_000))
    await asyncio.sleep(1)
    began = time.monotonic()
    run.new.server.signal(signal.SIGTERM)
    run.check("the server ends", await run.new.server.end(), 0)
    run.check("and soon", time.monotonic() - began < 12, True)
    run.new.client.close()
    await late
    await run.new.start()
    run.check("nothing passing is left at the end", run.left()[0], [])


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=pathlib.Path, default=RIG / "target/debug/diamondback")
    parser.add_argument("--folder", type=pathlib.Path, default=SCRATCH.with_name("large_blobs"), help="for the server's state and its log")
    scenes = {"kills": with_kills, "memory": with_memory, "backup": with_backup, "many": with_many_at_once, "slow": with_slow_ones}
    parser.add_argument("--only", choices=scenes)
    options = parser.parse_args()
    run = Films(options.binary.resolve(), options.folder.resolve())
    await run.begin()
    try:
        for name, scene in scenes.items():
            if options.only in (None, name):
                await scene(run)
        said = [line for line in run.new.server.said() if "panicked" in line or "internal error" in line or "the process ends" in line]
        run.check("it says nothing bad", said, [])
    finally:
        run.new.stop()
    if run.steps != CHECKS and not options.only:
        run.wrong.append("how many there were")
    print(f"{run.steps} checks of {CHECKS}, {len(run.wrong)} wrong")
    if run.wrong:
        sys.exit(f"wrong: {', '.join(run.wrong)}. See {run.folder}")
    (run.folder / move.CLEAN).touch()


if __name__ == "__main__":
    asyncio.run(main())
