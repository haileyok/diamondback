#!/usr/bin/env python3
"""What one request costs two builds of the test server, in their own CPU time, so that a busy machine changes little.

    CPUS=0-3 tools/net/attack/boxed.sh ONE OTHER tools/net/attack/cost.py -- python3 ./cost.py ./ONE ./OTHER [ROUNDS [ROW]]    all rows, or the one with this number

ONE and OTHER are what compiled.sh or the fuzzer's build make. Each round sends many requests down one connection, to one and then to the other. A tick of that clock is 10 ms, so it takes many. It prints the
median of the rounds and the middle half, in microseconds for each request: user time, where the parsers are, and all of it.

For "isn't slower": the new median lies in the old build's middle half. ONE and OTHER may be the same program, which shows how far apart two equal ones come out.
Row 6 needs 20 rounds for that: with 7, on a busy machine, two builds with the same instructions came to 277 and 330 us, with 21 to 347 and 340.
"""

import os
import socket
import statistics
import subprocess
import sys
import threading

PLAIN = b"GET /hello?id=1 HTTP/1.1\r\nHost: pds.example.com\r\n\r\n"
# As a browser and the proxy in front send it
USUAL = (b"GET /hello?id=1&did=did%3Aplc%3Aaaaaaaaaaaaaaaaaaaaaaaaa HTTP/1.1\r\nHost: pds.example.com\r\nCF-Connecting-IP: 198.51.100.7\r\nX-Forwarded-For: 198.51.100.7\r\n"
    b"User-Agent: Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0\r\nAccept: */*\r\nAccept-Language: en-US,en;q=0.5\r\nAccept-Encoding: gzip, br\r\n"
    b"Authorization: Bearer " + b"eyJhbGciOiJIUzI1NiJ9." * 15 + b"\r\nAtproto-Accept-Labelers: did:plc:ar7c4by46qjdydhdevvrndac;redact\r\nOrigin: https://bsky.app\r\nConnection: keep-alive\r\n\r\n")  # fmt: skip
SIZE = 100_000


def in_chunks(size):
    whole, rest = divmod(SIZE, size)
    chunk = lambda size: b"%x\r\n" % size + b"x" * size + b"\r\n"
    return chunk(size) * whole + (chunk(rest) if rest else b"") + b"0\r\n\r\n"


ECHO = b"POST /echo HTTP/1.1\r\nHost: a\r\n"
CHUNKED = ECHO + b"Transfer-Encoding: chunked\r\n\r\n"
MANY = b"GET /hello?id=1 HTTP/1.1\r\nHost: a\r\n" + b"X-Some-Field: and its value\r\n" * 600 + b"\r\n"


class Server:
    def __init__(self, path):
        self.process = subprocess.Popen([path, "serve", "1", str(512 << 20)], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        host, port = self.process.stdout.readline().decode().strip().rsplit(":", 1)
        self.address = host, int(port)

    def used(self):
        """User and system time in ticks"""
        with open(f"/proc/{self.process.pid}/stat") as file:
            fields = file.read().rsplit(") ", 1)[1].split()
        return int(fields[11]), int(fields[12])

    def cost(self, head, body, count, piece):
        """`piece`: how many bytes are written at once, and so read at once. None: as many as there is room for."""
        before = self.used()
        with socket.create_connection(self.address) as stream:
            stream.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            last = head.replace(b"\r\n\r\n", b"\r\nConnection: close\r\n\r\n").replace(b"Connection: keep-alive\r\n", b"") + body
            each = 1 if body else 50
            block = (head + body) * each

            def send():
                for number in range(count // each):
                    data = block if number < count // each - 1 else (head + body) * (each - 1) + last
                    for at in range(0, len(data), piece or len(data)):
                        stream.sendall(data[at : at + (piece or len(data))])

            threading.Thread(target=send).start()
            answers = 0
            tail = b""
            while more := stream.recv(1 << 18):
                answers += (tail + more).count(b"HTTP/1.1 200 ")
                tail = more[-12:]
        if answers != count:
            sys.exit(f"{answers} answers to {count} requests")
        after = self.used()
        tick = 1e6 / os.sysconf("SC_CLK_TCK") / count
        return (after[0] - before[0]) * tick, (sum(after) - sum(before)) * tick


def main():
    servers = [Server(path) for path in sys.argv[1:3]]
    rounds = int(sys.argv[3]) if len(sys.argv) > 3 else 15
    length = ECHO + b"Content-Length: %d\r\n\r\n" % SIZE
    whole = b"x" * SIZE
    rows = (
        ("a plain head", PLAIN, b"", 300_000, None),
        ("a usual one", USUAL, b"", 150_000, None),
        ("600 fields", MANY, b"", 30_000, None),
        ("a body with its length", length, whole, 10_000, None),
        ("the same, 500 bytes at once", length, whole, 2_000, 500),
        ("a body in chunks of 64 KiB", CHUNKED, in_chunks(65536), 10_000, None),
        ("a body in chunks of 5 bytes", CHUNKED, in_chunks(5), 3_000, None),
        ("the same, 500 bytes at once", CHUNKED, in_chunks(5), 1_000, 500),
        ("a usual head, 500 bytes at once", USUAL, b"", 50_000, 500),
        ("a plain one, a byte at once", PLAIN, b"", 5_000, 1),
    )
    for name, head, body, count, piece in [rows[int(sys.argv[4])]] if len(sys.argv) > 4 else rows:
        costs = [[], []]
        for number in range(rounds):
            for which in (0, 1) if number % 2 else (1, 0):
                costs[which].append(servers[which].cost(head, body, count, piece))
        for path, cost in zip(sys.argv[1:3], costs):
            said = []
            for kind in (0, 1):
                all_of = sorted(it[kind] for it in cost)
                said.append(f"{statistics.median(all_of):.2f} ({all_of[len(all_of) // 4]:.2f} to {all_of[-len(all_of) // 4 - 1]:.2f})")
            print(f"{name:31} {len(head) + len(body):7} bytes  {path:12} user {said[0]:26} all {said[1]}", flush=True)


main()
