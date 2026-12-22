#!/usr/bin/env python3
"""Videos of up to 300 MB go into files as they come, with the real program and the real store.

    tools/rig/build.py --real store build
    tools/surface/large_blobs.py [--binary PATH] [--folder PATH] [--only SCENE]

Alice's video is killed again and again on its way: at any moment, and right after its last byte, when it gets its name and its row. After each kill all of it is here or nothing, and what was answered
stays. Bob's is as large as a post may have one, and the server takes some MB of memory for it, coming and going. Slow ones keep neither imports nor pictures out, and give their places to who waits.
A server that is told to end doesn't wait for one. The exit status is 1 if something was wrong, or if there were more or fewer checks than CHECKS.
"""

import argparse
import asyncio
import hashlib
import pathlib
import random
import signal
import sys
import time

import move
from move import CAR, NOTE, RIG, SCRATCH, Move, Place, R, S, Y, cid_of, cid_text, encode, file_of, note
from server import Server, free_port

CHECKS = 63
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
        for at in range(0, len(data), size):
            if reader.at_eof() or reader._buffer:
                # It has said something already.
                break
            piece = view[at : at + size]
            writer.write(b"%x\r\n" % len(piece) + bytes(piece) + b"\r\n" if is_chunked else piece)
            await writer.drain()
            if (early := began + (at + size) / pace - time.monotonic()) > 0:
                await asyncio.sleep(early)
        if is_chunked:
            writer.write(b"0\r\n\r\n")
        if sent:
            sent.set()
        head = await reader.readuntil(b"\r\n\r\n")
        answer = Answer(head, b"")
        answer.body = await reader.readexactly(int(answer.headers.get("content-length", 0)))
        return answer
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


async def with_slow_ones(run):
    people = [await run.sign_up(f"carol{number}") for number in range(11)]
    slow = [asyncio.create_task(send(run.port, token, film(13 * MB, number), client=f"10.2.0.{number}", pace=(100 if number == 3 else 270) * 1000)) for number, (_, token) in enumerate(people[:8])]
    await asyncio.sleep(3)
    began = time.monotonic()
    data = film(9 * MB, 8)
    answer = await send(run.port, people[8][1], data, client="10.2.0.8")
    run.check("all places are taken", (answer and answer.status, time.monotonic() - began < 2), (503, True))
    answer = await send(run.port, people[8][1], film(1 * MB, 9), client="10.2.0.8")
    run.check("a picture has its way", answer and answer.status, 200)
    did, token = people[9]
    await run.new.post("off", S + "deactivateAccount", {}, token)
    file, _ = file_of(did, {f"{NOTE}/{i:05}": encode(note(i)) for i in range(200)} | {f"{NOTE}/large{i:03}": encode({"$type": NOTE, "text": random.Random(i).randbytes(450_000).hex()}) for i in range(40)})
    answer = await send(run.port, token, file, client="10.2.0.9", method=R + "importRepo", kind=CAR)
    run.check("and a repository that goes into a file too", (len(file) > 32 * MB, answer and answer.status), (True, 200))
    # Then the slowest has had half a minute.
    await asyncio.sleep(31 - (time.monotonic() - began))
    answer = await send(run.port, people[8][1], data, client="10.2.0.8")
    run.check("who waits gets the place of the slowest", answer and answer.status, 200)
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
    scenes = {"kills": with_kills, "memory": with_memory, "backup": with_backup, "slow": with_slow_ones}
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
