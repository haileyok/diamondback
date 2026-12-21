#!/usr/bin/env python3
"""Thousands of clients ask for all that they can get and read nothing. How much memory does the whole server take?

    CPUS=0-3 tools/net/attack/boxed.sh SERVER tools/net/attack/{unread,badday,twins}.py -- python3 ./unread.py ./SERVER [CLIENTS [MOST]]

Each of CLIENTS (3000) has an address of its own. A third of them want pages of records of 1 MiB, a third a repository, and a third an answer of the AppView
that has no end. The server has one event loop, so http's `memory` is 512 MiB. Exit status 0 only if it grew by no more than MOST (640) MiB, somebody else was
answered all the while, and all is well once they have left."""

import asyncio
import multiprocessing
import os
import signal
import socket
import sys
import time

import badday
import twins


async def crowd(twin, people, clients):
    loop, open_ones, others, sizes = asyncio.get_running_loop(), [], [], []

    async def one(number):
        did, token, _ = people[number % len(people)]
        address = f"10.{number >> 16}.{number >> 8 & 255}.{number & 255}"
        stream = socket.socket()
        stream.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4096)
        stream.setblocking(False)
        await loop.sock_connect(stream, ("127.0.0.1", twin.port))
        open_ones.append(stream)
        request = [
            lambda: badday.ask("GET", f"com.atproto.repo.listRecords?repo={did}&collection=app.bsky.feed.post&limit=100", address),
            lambda: badday.ask("GET", f"com.atproto.sync.getRepo?did={did}", address),
            lambda: badday.ask("GET", "app.bsky.bad.x?way=unread", address, token),
        ][number % 3]()
        await loop.sock_sendall(stream, request)

    async def somebody_else():
        reader, writer = await badday.connect(twin.port)
        while True:
            start = time.monotonic()
            writer.write(badday.ask("GET", "_health", "192.0.2.200"))
            status, _ = await badday.read_answer(reader)
            others.append(time.monotonic() - start if status == 200 else status)
            await asyncio.sleep(0.01)

    async def watch():
        while True:
            sizes.append(twin.resident())
            await asyncio.sleep(0.005)

    background = [asyncio.create_task(somebody_else()), asyncio.create_task(watch())]
    refused = 0
    for start in range(0, clients, 100):
        results = await asyncio.gather(*[one(number) for number in range(start, min(start + 100, clients))], return_exceptions=True)
        refused += sum(isinstance(it, OSError) for it in results)
        for it in results:
            if isinstance(it, Exception) and not isinstance(it, OSError):
                raise it
    await asyncio.sleep(5)
    for task in background:
        task.cancel()
    failures = [it for it in await asyncio.gather(*background, return_exceptions=True) if not isinstance(it, asyncio.CancelledError)]
    # The first bytes have come to whoever was answered. The server is still connected to those that it hasn't cut off.
    answered = 0
    for stream in open_ones:
        try:
            answered += stream.recv(12) == b"HTTP/1.1 200"
        except OSError:
            pass
    there = twin.descriptors()
    for stream in open_ones:
        stream.close()
    return max(sizes), others, failures, answered, there, refused


def main():
    server, clients, most = sys.argv[1], int((sys.argv + ["3000"])[2]), int((sys.argv[3:] + ["640"])[0])
    os.symlink(os.path.abspath(server), "/box/fresh")
    listener = socket.create_server(("127.0.0.1", 0), backlog=1000)
    stalls = multiprocessing.Event()
    upstream = multiprocessing.Process(target=badday.be_upstream, args=(listener, stalls), daemon=True)
    upstream.start()
    twins.MORE |= {"APPVIEW": "did:web:view.test#bsky_appview", "APPVIEW_URL": "https://view.test", "CLIENT_HEADER": "X-Client", "INVITE_REQUIRED": "false", "LOOPS": "1"}
    twin = twins.Twin("fresh", 23456, listener.getsockname()[1])
    people = []
    for number in range(20):
        made = twin.call("POST", "com.atproto.server.createAccount", {"handle": f"person{number}.pds.test", "email": f"p{number}@example.com", "password": "correct horse"})
        token = "Bearer " + made["accessJwt"]
        for start in range(0, 100, 20):
            writes = [{"$type": "com.atproto.repo.applyWrites#create", "collection": "app.bsky.feed.post",
                "value": {"$type": "app.bsky.feed.post", "text": f"{start + it}", "createdAt": "2026-12-18T00:00:00Z", "filler": "x" * 9000}} for it in range(20)]  # fmt: skip
            twin.call("POST", "com.atproto.repo.applyWrites", {"repo": made["did"], "writes": writes}, token)
        people.append((made["did"], made["accessJwt"], None))
    before = twin.resident()
    peak, others, failures, answered, there, refused = asyncio.run(crowd(twin, people, clients))
    others.sort()
    print(f"{clients} clients: {before} MiB before, {peak} at most, so {peak - before} more; {answered} got an answer, the server has {there} descriptors, {refused} didn't get in")
    print(f"somebody else: {len(others)} answers in the meantime, ms: {others[len(others) // 2] * 1000:.1f} in the middle, {others[-1] * 1000:.1f} the slowest", *failures)
    time.sleep(3)
    print(f"3 s after they left: {twin.resident()} MiB, {twin.descriptors()} descriptors")
    twin.call("GET", "com.atproto.repo.describeRepo?repo=" + people[0][0])
    twin.process.send_signal(signal.SIGTERM)
    status = twin.process.wait(60)
    print(f"SIGTERM: status {status}\n" + open("/box/fresh.log", errors="replace").read()[-800:])
    # Of 3,000 all got in, and 2,839 to 2,884 had an answer. The others were cut off, for memory.
    if refused or answered < clients // 2 or not upstream.is_alive():
        sys.exit(f"WRONG: this wasn't the crowd that it should be; the tool's upstream is {'there' if upstream.is_alive() else 'dead'}")
    sys.exit(peak - before > most or others[-1] > 5 or bool(failures) or status != 0)


if __name__ == "__main__":
    main()
