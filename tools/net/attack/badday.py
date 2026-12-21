#!/usr/bin/env python3
"""The AppView has a bad day: what does that cost those who want something else?

    CPUS=0-3 TIME=1500 tools/net/attack/boxed.sh SERVER tools/net/attack/badday.py tools/net/attack/twins.py -- python3 ./badday.py ./SERVER [SECONDS [WAY..]]

In place of the egress proxy stands an upstream that goes wrong in each of WAYS, for SECONDS (8) each. Meanwhile
- one visitor opens 200 requests at once, and again whenever one ends,
- another does so too and leaves at any time, half of the times with a reset,
- 40 accounts, each with an address of its own, have 4 each,
- and others go on as always: /xrpc/_health, a record that is read, one that is written, and a method of the AppView that it answers at once with what they
  asked, so an answer that is somebody else's shows.
It prints how long those took and what went wrong, first without the bad ones. In the end all have left: then the server has to have its descriptors back and let
everybody through again. Exit status 0 only if nobody of the last group ever got a wrong answer or none, or waited for longer than SLOWEST."""

import asyncio
import collections
import json
import multiprocessing
import os
import random
import re
import signal
import socket
import struct
import sys
import time

import twins

GOOD, ACCOUNTS, WANTED, GREEDY = 12, 40, 4, 200
# Seconds. A bad upstream takes 12 to fail, so whoever has to wait for one of those waits longer than this.
SLOWEST = 5
WAYS = ["silent", "head-drips", "head-without-end", "interim-without-end", "body-drips", "chunks-drip", "error-drips", "body-without-end", "unread", "too-short", "length-lies",
    "resets", "closes", "more-than-said", "reads-nothing", "reads-slowly", "accepts-nobody"]  # fmt: skip

# ---- The upstream


async def answer_badly(way, reader, writer):
    async def drip(text, pause=1.0):
        for byte in text:
            writer.write(bytes([byte]))
            await writer.drain()
            await asyncio.sleep(pause)

    async def flood(text):
        while True:
            writer.write(text)
            await writer.drain()

    head = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n"
    if way == "reads-slowly":
        while await reader.read(1000):
            await asyncio.sleep(0.1)
    elif way in ("silent", "reads-nothing"):
        await asyncio.sleep(3600)
    elif way == "head-drips":
        await drip(head + b"X: " + b"y" * 100000)
    elif way == "head-without-end":
        writer.write(head)
        await flood((b"X-%d: " % random.randrange(10**6) + b"y" * 1000 + b"\r\n") * 60)
    elif way == "interim-without-end":
        await flood(b"HTTP/1.1 100 Continue\r\n\r\n" * 2000)
    elif way == "body-drips":
        writer.write(head + b"Content-Length: 1000000\r\n\r\n")
        await drip(b"x" * 1000000)
    elif way == "chunks-drip":
        writer.write(head + b"Transfer-Encoding: chunked\r\n\r\n")
        while True:
            await drip(b"1\r\nx\r\n", 0.2)
    elif way == "error-drips":
        writer.write(b"HTTP/1.1 500 X\r\nContent-Type: application/json\r\nContent-Length: 200000\r\n\r\n")
        await drip(b"[" * 200000)
    elif way in ("body-without-end", "unread"):
        writer.write(head + b"Transfer-Encoding: chunked\r\n\r\n")
        await flood((b"%x\r\n" % 50000 + b"x" * 50000 + b"\r\n"))
    elif way == "too-short":
        writer.write(head + b"Content-Length: 100000\r\n\r\n" + b"x" * random.randrange(99999))
        await writer.drain()
    elif way == "length-lies":
        writer.write(head + b"Content-Length: 99999999999999\r\n\r\n")
        await flood(b"x" * 60000)
    elif way == "resets":
        writer.get_extra_info("socket").setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
    elif way == "more-than-said":
        writer.write(head + b"Content-Length: 2\r\n\r\n{}" + head + b"Content-Length: 4\r\n\r\nevil")
        await writer.drain()
        await asyncio.sleep(0.05)


async def upstream(listener, stalls):
    async def one(reader, writer):
        try:
            while True:
                head = await reader.readuntil(b"\r\n\r\n")
                length = re.search(rb"(?i)\r\ncontent-length: *(\d+)", head)
                target = head.split(b" ")[1].decode()
                if length and "way=reads-" not in target:
                    await reader.readexactly(int(length[1]))
                if way := re.search(r"/xrpc/app\.bsky\.bad\.x\?way=([a-z-]+)", target):
                    return await answer_badly(way[1], reader, writer)
                if good := re.search(r"/xrpc/app\.bsky\.good\.x\?which=(\d+)", target):
                    body = json.dumps({"which": int(good[1]), "filler": "x" * 2000}).encode()
                elif did := re.search(r"https://plc.invalid/(did(?::|%3A)plc(?::|%3A)[a-z2-7]{24})$", target):
                    body = b"{}" if head.startswith(b"POST") else json.dumps({"id": did[1].replace("%3A", ":"), "service": []}).encode()
                else:
                    body = json.dumps({"id": "did:web:view.test", "service": [{"id": "#bsky_appview", "type": "x", "serviceEndpoint": "https://view.test"}]}).encode()
                writer.write(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: %d\r\n\r\n%s" % (len(body), body))
                await writer.drain()
        except (OSError, asyncio.IncompleteReadError, asyncio.LimitOverrunError):
            pass
        finally:
            writer.close()

    listener.setblocking(False)
    loop, tasks = asyncio.get_running_loop(), set()
    while True:
        while stalls.is_set():
            await asyncio.sleep(0.05)
        stream, _ = await loop.sock_accept(listener)
        reader, writer = await asyncio.open_connection(sock=stream)
        tasks.add(task := asyncio.create_task(one(reader, writer)))
        task.add_done_callback(tasks.discard)


def be_upstream(listener, stalls):
    asyncio.run(upstream(listener, stalls))


# ---- The visitors


async def connect(port):
    return await asyncio.open_connection("127.0.0.1", port)


def ask(method, path, address, token=None, body=None):
    head = f"{method} /xrpc/{path} HTTP/1.1\r\nHost: pds.test\r\nX-Client: {address}\r\n"
    if token:
        head += f"Authorization: Bearer {token}\r\n"
    if body is not None:
        head += f"Content-Type: application/json\r\nContent-Length: {len(body)}\r\n"
    return head.encode() + b"\r\n" + (body or b"")


async def read_answer(reader):
    head = await reader.readuntil(b"\r\n\r\n")
    length = re.search(rb"(?i)\r\ncontent-length: *(\d+)", head)
    return int(head.split(b" ")[1]), await reader.readexactly(int(length[1]) if length else 0)


class Visitors:
    def __init__(self, port, people, chance):
        self.port, self.people, self.chance = port, people, chance
        self.took = collections.defaultdict(list)
        self.wrong = collections.Counter()
        self.bad = collections.Counter()
        self.last = 0

    async def as_always(self, kind, who):
        """Asks again and again on one connection, which has to stay."""
        did, token, address = who
        while True:
            reader, writer = await connect(self.port)
            try:
                while True:
                    self.last += 1
                    which = self.last
                    request = {
                        "health": lambda: ask("GET", "_health", address),
                        "read": lambda: ask("GET", f"com.atproto.repo.getRecord?repo={did}&collection=app.bsky.feed.post&rkey=3kaaaaaaaaaaa", address),
                        "write": lambda: ask("POST", "com.atproto.repo.createRecord", address, token,
                            json.dumps({"repo": did, "collection": "app.bsky.feed.post", "record": {"$type": "app.bsky.feed.post", "text": "x", "createdAt": "2026-12-18T00:00:00Z"}}).encode()),
                        "passed on": lambda: ask("GET", f"app.bsky.good.x?which={which}", address, token),
                    }[kind]()  # fmt: skip
                    start = time.monotonic()
                    writer.write(request)
                    status, body = await asyncio.wait_for(read_answer(reader), 60)
                    self.took[kind].append(time.monotonic() - start)
                    if status != 200 or kind == "passed on" and json.loads(body).get("which") != which:
                        self.wrong[f"{kind}: {status} {body[:120]}"] += 1
                    await asyncio.sleep(0.02)
            except (OSError, asyncio.IncompleteReadError, TimeoutError) as error:
                self.wrong[f"{kind}: {type(error).__name__}"] += 1
                await asyncio.sleep(0.1)
            finally:
                writer.close()

    async def badly(self, way, who, leaves):
        """One request after another that the upstream answers badly."""
        did, token, address = who
        while True:
            try:
                reader, writer = await connect(self.port)
            except OSError as error:
                self.bad[type(error).__name__] += 1
                await asyncio.sleep(0.1)
                continue
            try:
                body = b'"' + b"x" * 5_000_000 + b'"' if way.startswith("reads-") else None
                writer.write(ask("POST" if body else "GET", f"app.bsky.bad.x?way={way}", address, token, body))
                if leaves:
                    await asyncio.sleep(self.chance.choice([0, 0.001, 0.01, 0.1, 1, 1.5]) * self.chance.random())
                    if self.chance.random() < 0.5:
                        writer.get_extra_info("socket").setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
                    self.bad["left"] += 1
                    continue
                head = await reader.readuntil(b"\r\n\r\n")
                status = int(head.split(b" ")[1])
                self.bad[status] += 1
                if way == "unread":
                    await asyncio.sleep(3600)
                while await reader.read(1 << 16):
                    if status != 200:
                        break
                await asyncio.sleep(0.05)
            except (OSError, asyncio.IncompleteReadError, asyncio.LimitOverrunError) as error:
                self.bad[type(error).__name__] += 1
            finally:
                writer.close()

    def died(self, results):
        """A task that ended before it was cancelled did less than was asked for, and nobody would see it."""
        for it in results:
            if isinstance(it, Exception):
                self.wrong[f"a task of this tool died: {it!r}"] += 1

    async def all_badly(self, way, seconds):
        rest = self.people[GOOD:]
        tasks = [asyncio.create_task(self.badly(way, rest[0], False)) for _ in range(GREEDY)]
        tasks += [asyncio.create_task(self.badly(way, rest[1], True)) for _ in range(GREEDY)]
        tasks += [asyncio.create_task(self.badly(way, who, False)) for who in rest[2:] for _ in range(WANTED)]
        await asyncio.sleep(seconds)
        for task in tasks:
            task.cancel()
        self.died(await asyncio.gather(*tasks, return_exceptions=True))

    async def round(self, name, seconds, bad):
        self.took.clear(), self.wrong.clear(), self.bad.clear()
        # The bad ones have a process of their own, so that it isn't this one that is slow.
        if bad:
            said = multiprocessing.Queue()
            process = multiprocessing.Process(target=be_bad, args=(self.port, self.people, bad, seconds + 0.5, said), daemon=True)
            process.start()
            await asyncio.sleep(0.5)
        good = [asyncio.create_task(self.as_always(kind, self.people[at])) for at, kind in enumerate(["health", "read", "write", "passed on"] * (GOOD // 4))]
        await asyncio.sleep(seconds)
        for task in good:
            task.cancel()
        self.died(await asyncio.gather(*good, return_exceptions=True))
        if bad:
            self.bad, wrong = await asyncio.to_thread(said.get)
            self.wrong.update(wrong)
            process.join()
        line, is_slow = [], False
        for kind in ["health", "read", "write", "passed on"]:
            took = sorted(self.took[kind]) or [float("inf")]
            # A new connection waits for an upstream that accepts nobody, whoever asks. Only one that was there already is answered.
            is_slow |= took[-1] > SLOWEST and not (bad == "accepts-nobody" and kind == "passed on")
            line.append(f"{kind} {len(took)}: {took[len(took) // 2] * 1000:.1f} / {took[len(took) * 99 // 100] * 1000:.1f} / {took[-1] * 1000:.1f}")
        print(f"{name}\n    ms (middle / 99 % / slowest)  " + "; ".join(line), flush=True)
        if bad:
            print("    the bad ones: " + ", ".join(f"{count} x {what}" for what, count in self.bad.most_common(6)), flush=True)
        for what, count in self.wrong.most_common(5):
            print(f"    WRONG: {count} x {what}", flush=True)
        return is_slow or bool(self.wrong)


def be_bad(port, people, way, seconds, said):
    visitors = Visitors(port, people, random.Random(1))
    asyncio.run(visitors.all_badly(way, seconds))
    said.put((visitors.bad, visitors.wrong))


def main():
    server, seconds, ways = sys.argv[1], float((sys.argv + ["", "8"])[2] or 8) if len(sys.argv) > 2 else 8.0, sys.argv[3:] or WAYS
    os.symlink(os.path.abspath(server), "/box/fresh")
    listener = socket.create_server(("127.0.0.1", 0), backlog=64)
    stalls = multiprocessing.Event()
    upstream = multiprocessing.Process(target=be_upstream, args=(listener, stalls), daemon=True)
    upstream.start()
    for name, value in (("APPVIEW", "did:web:view.test#bsky_appview"), ("APPVIEW_URL", "https://view.test"), ("CLIENT_HEADER", "X-Client"), ("INVITE_REQUIRED", "false")):
        twins.MORE[name] = value
    twin = twins.Twin("fresh", 23456, listener.getsockname()[1])
    people = []
    for number in range(GOOD + 2 + ACCOUNTS):
        made = twin.call("POST", "com.atproto.server.createAccount", {"handle": f"person{number}.pds.test", "email": f"p{number}@example.com", "password": "correct horse"})
        record = {"$type": "app.bsky.feed.post", "text": "first", "createdAt": "2026-12-18T00:00:00.000Z"}
        twin.call("POST", "com.atproto.repo.putRecord", {"repo": made["did"], "collection": "app.bsky.feed.post", "rkey": "3kaaaaaaaaaaa", "record": record}, "Bearer " + made["accessJwt"])
        people.append((made["did"], made["accessJwt"], f"192.0.2.{number + 1}"))
    visitors = Visitors(twin.port, people, random.Random(1))

    async def all_rounds():
        failed = await visitors.round("nobody goes wrong", seconds, None)
        before = twin.descriptors()
        for way in ways:
            if way == "accepts-nobody":
                stalls.set()
            failed |= await visitors.round(way, seconds, way)
            print(f"    {twin.descriptors()} descriptors, {twin.resident()} MiB", flush=True)
            stalls.clear()
        start = time.monotonic()
        while twin.descriptors() > before and time.monotonic() - start < 150:
            await asyncio.sleep(0.2)
        print(f"all have left: {twin.descriptors()} descriptors after {time.monotonic() - start:.1f} s, {before} before, {twin.resident()} MiB")
        failed |= twin.descriptors() > before
        return failed | await visitors.round("nobody goes wrong any more", seconds, None)

    failed = asyncio.run(all_rounds())
    start = time.monotonic()
    twin.process.send_signal(signal.SIGTERM)
    status = twin.process.wait(60)
    print(f"SIGTERM: status {status} after {time.monotonic() - start:.1f} s\n" + open("/box/fresh.log", errors="replace").read()[-1500:])
    if not upstream.is_alive():
        sys.exit("WRONG: the upstream of this tool has died, so nobody went wrong as he should")
    sys.exit(bool(failed or status))


if __name__ == "__main__":
    main()
