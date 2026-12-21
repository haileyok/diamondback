#!/usr/bin/env python3
"""Has another server answer a request that we pass on before the client has sent the whole body, right after its last byte or in the middle.

    tools/rig/build.py --real store build
    tools/surface/early.py

Runs the whole program on loopback, with a way out that ends here: this plays the egress proxy, and behind it the PLC directory and the AppView. The client has to
get the whole answer. And if the body wasn't sent to its end, the connection to the proxy must not have another request, which would be taken for the rest of it.
"""

import asyncio
import json
import os
import pathlib
import shutil
import signal
import socket
import sys
import threading

HERE = pathlib.Path(__file__).resolve().parent
sys.path[:0] = [str(HERE.parent / "rig/crash"), str(HERE.parent)]

import paths  # noqa: E402
from server import Server, free_port  # noqa: E402

RIG = pathlib.Path(os.environ.get("RIG", paths.WORK / "rig/build"))
SCRATCH = pathlib.Path(os.environ.get("TMPDIR", RIG.parent / "tmp")) / "early"
METHOD = "/xrpc/app.bsky.graph.muteActor"
SIZE = 3_000_000  # of a body and of a long answer: more than the buffers on the way have room for
SHORT, LONG = b"B" * 5, b"B" * SIZE
# Of an error we pass on its name and its message only, as the reference does.
ERROR = b'{"error":"TooMuch","message":"I have seen enough"}'
problems = []


def check(what, found, expected):
    print("ok  " if found == expected else "FAIL", what, "" if found == expected else f"{found!r} instead of {expected!r}")
    if found != expected:
        problems.append(what)


class Reader:
    def __init__(self, connection):
        self.connection, self.file = connection, connection.makefile("rb")

    def head(self):
        """The first line and the fields, or None at the end."""
        lines = []
        while (line := self.file.readline()) not in (b"\r\n", b""):
            lines.append(line.decode().rstrip("\r\n"))
        return (lines[0], {name.lower(): value for name, _, value in (line.partition(": ") for line in lines[1:])}) if lines else None

    def exactly(self, count):
        return self.file.read(count)


class Proxy:
    """Its connections have numbers. `early` says after how many bytes of a body the AppView answers, with what, and how it goes on: "stays", "ends" its side of
    the connection, or "closes" all of it. Whoever does the last with an answer that is still on its way loses it, so that is for short ones."""

    def __init__(self):
        self.listener = socket.create_server(("127.0.0.1", 0))
        self.port = self.listener.getsockname()[1]
        self.early = None
        self.asked = []  # The connection's number and the first line of each request
        self.ended = []  # What came on each connection after an answer that was early, if the body had no end
        self.whole = []  # The connections on which the body had its end all the same. Another request may come there.
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self):
        number = 0
        while True:
            connection, _ = self.listener.accept()
            number += 1
            threading.Thread(target=self.serve, args=(number, connection), daemon=True).start()

    def serve(self, number, connection):
        reader, rest = Reader(connection), None
        try:
            while found := reader.head():
                line, fields = found
                self.asked.append((number, line))
                if METHOD in line and self.early:
                    after, status, body, then = self.early
                    self.take(reader, after)
                    left = SIZE - after if "content-length" in fields else None  # of the body. That of one in chunks has no end.
                    if then == "ends" or then == "closes" and left == 0:
                        # The end has to come with the last bytes. If it's later, the server may already have sent the next request there, and a POST that got no answer
                        # isn't tried again.
                        connection.setsockopt(socket.IPPROTO_TCP, socket.TCP_CORK, 1)
                    connection.sendall(answer(status, body))
                    if then == "closes":
                        return
                    if then == "ends":
                        connection.shutdown(socket.SHUT_WR)
                        left = None  # Nothing may come here any more, whatever is left.
                    if left == 0:
                        continue
                    rest = b""
                    connection.settimeout(20)
                    while left != len(rest) and (more := reader.file.read1(65536 if left is None else min(left - len(rest), 65536))):
                        rest += more
                    if left != len(rest):
                        return
                    # On a busy machine all of the body may be here before the answer is with the client. Then nothing is left of this request, and who waited here for
                    # the end of the connection didn't answer the next one: the server got a 502 out of that, or a 408 for its client.
                    rest = None
                    self.whole.append(number)
                    continue
                reader.exactly(int(fields.get("content-length", 0)))
                connection.sendall(answer(200, b"ok"))
        except ConnectionResetError:
            pass
        except OSError as error:
            rest = str(error).encode() + b" HTTP/1.1"
        finally:
            if rest is not None:
                self.ended.append(rest)
            reader.file.close()
            connection.close()

    def take(self, reader, count):
        """Reads so many bytes of a body, without what is around them if it comes in chunks."""
        while count > 0:
            count -= reader.file.read1(min(count, 65536)).count(b"x")


def answer(status, body):
    return f"HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {len(body)}\r\n\r\n".encode() + body


def ask(port, lines, body=b"", sends=None):
    """An answer, however much of the body went out before it. `sends`: only so much of the body does, and the client then waits."""
    with socket.create_connection(("127.0.0.1", port), timeout=30) as client:
        client.sendall("\r\n".join([*lines, "Host: pds.test", "", ""]).encode())

        def send():
            try:
                client.sendall(body if sends is None else body[:sends])
            except OSError:
                pass  # It doesn't want more, but it has answered.

        sender = threading.Thread(target=send, daemon=True)
        sender.start()
        reader = Reader(client)
        (line, fields) = reader.head()
        found = int(line.split(" ")[1]), reader.exactly(int(fields.get("content-length", 0)))
    sender.join()
    return found


async def main():
    shutil.rmtree(SCRATCH, ignore_errors=True)
    SCRATCH.mkdir(parents=True)
    proxy = Proxy()
    server = Server(RIG / "target/debug/diamondback", SCRATCH, free_port(), proxy.port, more={"DIAMONDBACK_APPVIEW": "did:web:view.test"})
    try:
        assert await server.start() is not None, server.said()
        await asyncio.to_thread(checks, server.port, proxy)
        # The last ones may still be about to end.
        for _ in range(100):
            if len(proxy.ended) + len(proxy.whole) >= 17:
                break
            await asyncio.sleep(0.05)
        # That is all but those where the server closed or the body had its end before the answer.
        check("a connection that is over gets no more than the body", (len(proxy.ended) + len(proxy.whole), sum(b"HTTP/1.1" in rest for rest in proxy.ended)), (17, 0))
    finally:
        server.signal(signal.SIGTERM)
        await server.end()
    check("the server's log", server.said()[1:], [])
    if problems:
        sys.exit(f"{len(problems)} of the checks failed")


def checks(port, proxy):
    client = "X-Forwarded-For: 192.0.2.1"
    body = b'{"handle":"alice.pds.test","email":"alice@pds.test","password":"password"}'
    line = "POST /xrpc/com.atproto.server.createAccount HTTP/1.1"
    status, text = ask(port, [line, client, "Content-Type: application/json", f"Content-Length: {len(body)}"], body)
    assert status == 200, text
    head = [f"POST {METHOD} HTTP/1.1", client, f"Authorization: Bearer {json.loads(text)['accessJwt']}", "Content-Type: x/y"]
    counted, chunked = [*head, f"Content-Length: {SIZE}"], [*head, "Transfer-Encoding: chunked"]
    whole = b"x" * SIZE
    chunk = f"{SIZE:x}\r\n".encode() + whole
    ways = [
        ("right after the last byte", SIZE, counted, whole, None),
        ("right after the last byte, but for the end of the chunks", SIZE, chunked, chunk, None),
        ("in the middle, while the client goes on", 100_000, counted, whole, None),
        ("in the middle, while the client goes on in chunks", 100_000, chunked, chunk, None),
        ("in the middle, and the client waits", 100_000, counted, whole, 100_000),
    ]
    answers = [(200, SHORT, "stays"), (200, SHORT, "closes"), (200, LONG, "stays"), (200, LONG, "ends"), (413, ERROR, "stays"), (413, ERROR, "closes")]
    for status, body, then in answers:
        for when, after, lines, sent, stops in ways:
            what = f"{status} of {len(body)} bytes {when}; the server {then}"
            proxy.early, proxy.asked = (after, status, body, then), []
            found, text = ask(port, lines, sent, stops)
            check(what, (found, len(text), text == body), (status, len(body), True))
            proxy.early = None
            check("  the next one", ask(port, [*head, "Content-Length: 1"], b"x"), (200, b"ok"))
            [(first, _), (second, _)] = proxy.asked
            if lines is chunked or after < SIZE:
                check("  has a connection of its own", first != second or first in proxy.whole, True)


if __name__ == "__main__":
    asyncio.run(main())
