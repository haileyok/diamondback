#!/usr/bin/env python3
"""Asks the whole program who it takes a visitor for, with DIAMONDBACK_CLIENT_HEADER and without, and how much one may have under way.

    tools/rig/build.py build
    tools/rig/visitors.py

Each answer says how many requests its client has left (RateLimit-Remaining), so two requests are one client's if the second says one less.
The server listens on loopback, and its way out leads nowhere.
"""

import asyncio
import os
import pathlib
import shutil
import sys

HERE = pathlib.Path(__file__).resolve().parent
sys.path[:0] = [str(HERE / "crash"), str(HERE.parent)]

import paths  # noqa: E402
from server import Server, free_port  # noqa: E402

RIG = pathlib.Path(os.environ.get("RIG", paths.WORK / "rig/build"))
SCRATCH = pathlib.Path(os.environ.get("TMPDIR", RIG.parent / "tmp")) / "visitors"
BINARY = RIG / "target/debug/diamondback"
UNNAMED = "The proxy in front of this server doesn't say who the client is"
servers = []
passed = failed = 0


def check(what, found, expected):
    global passed, failed
    if found == expected:
        passed += 1
    else:
        failed += 1
        print(f"FAILED  {what}: {found!r} instead of {expected!r}")


async def ask(port, lines=(), path="/xrpc/com.atproto.server.describeServer", method="GET", body=b""):
    """The status, the headers and the body, on a connection of its own."""
    reader, writer = await asyncio.open_connection("127.0.0.1", port)
    head = [f"{method} {path} HTTP/1.1", "Host: pds.test", *lines]
    writer.write("\r\n".join(head).encode() + b"\r\n\r\n" + body)
    start, *found = (await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), 20)).decode("latin-1").split("\r\n")
    headers = {name.lower(): value.strip() for name, _, value in (line.partition(":") for line in found if line)}
    body = await reader.readexactly(int(headers.get("content-length", 0)))
    writer.close()
    return int(start.split(" ")[1]), headers, body.decode()


async def left(port, *lines):
    """How many requests the client has left, or why it is refused."""
    status, headers, body = await ask(port, lines)
    return int(headers["ratelimit-remaining"]) if status == 200 else (status, UNNAMED if UNNAMED in body else body)


async def started(name, **settings):
    folder = SCRATCH / name
    shutil.rmtree(folder, ignore_errors=True)
    folder.mkdir(parents=True)
    # Nobody listens where the way out would be.
    server = Server(BINARY, folder, free_port(), free_port())
    server.environment |= {"DIAMONDBACK_MODEL_STORE": "memory", "DIAMONDBACK_RATE_LIMITS": "true"} | {f"DIAMONDBACK_{key}": value for key, value in settings.items()}
    servers.append(server)
    return server, await server.start()


async def with_a_proxy():
    server, took = await started("proxy", CLIENT_HEADER="CF-Connecting-IP")
    check("it starts, and _health needs no name", took is not None, True)
    port, first, second = server.port, "CF-Connecting-IP: 203.0.113.70", "CF-Connecting-IP: 203.0.113.71"
    for what, lines, expected in [
        ("a visitor", [first], 2999),
        ("another one", [second], 2999),
        ("the first again", [first], 2998),
        ("a made-up X-Forwarded-For", [first, "X-Forwarded-For: 203.0.113.72"], 2997),
        ("the header in other letters", [first.lower()], 2996),
        ("an IPv4 address as IPv6 has it", ["CF-Connecting-IP: ::ffff:203.0.113.70"], 2995),
        ("the second again", [second], 2998),
        ("an IPv6 network", ["CF-Connecting-IP: 2001:db8:1:2::1"], 2999),
        ("another address in it", ["CF-Connecting-IP: 2001:db8:1:2:ffff:ffff:ffff:ffff"], 2998),
        ("the next network", ["CF-Connecting-IP: 2001:db8:1:3::1"], 2999),
        ("no header", [], (400, UNNAMED)),
        ("only another header", ["X-Forwarded-For: 203.0.113.70"], (400, UNNAMED)),
        ("an empty one", ["CF-Connecting-IP:"], (400, UNNAMED)),
        ("the header twice", [second, first], (400, UNNAMED)),
        ("twice the same", [first, first], (400, UNNAMED)),
        ("an empty one after a good one", [first, "CF-Connecting-IP:"], (400, UNNAMED)),
        ("a list", [second + ", 203.0.113.70"], (400, UNNAMED)),
        ("a list with nothing at its end", [first + ","], (400, UNNAMED)),
        ("no address", ["CF-Connecting-IP: visitor"], (400, UNNAMED)),
        ("half an address", ["CF-Connecting-IP: 203.0.113"], (400, UNNAMED)),
        ("an address with a port", [first + ":443"], (400, UNNAMED)),
        ("the first after all that", [first], 2994),
    ]:
        check(what, await left(port, *lines), expected)

    socket = ["Upgrade: websocket", "Connection: Upgrade", "Sec-WebSocket-Version: 13", "Sec-WebSocket-Key: AAAAAAAAAAAAAAAAAAAAAA=="]
    firehose = "/xrpc/com.atproto.sync.subscribeRepos"
    check("the firehose", (await ask(port, [first, *socket], firehose))[0], 101)
    check("the firehose for nobody", (await ask(port, socket, firehose))[0], 400)
    sign_in = "/xrpc/com.atproto.server.createSession"
    chunked = ["Content-Type: application/json", "Transfer-Encoding: chunked"]
    check("a body of nobody's", (await ask(port, chunked, sign_in, "POST", b"2\r\n{}\r\n0\r\n\r\n"))[0], 400)
    check("a page for nobody", (await ask(port, path="/"))[0], 400)
    server.signal(15)
    check("it ends well", await server.end(), 0)
    log = server.log.read_text()
    check("it says whom it believes", "diamondback: CF-Connecting-IP says who the client is, and a request without it is refused\n" in log, True)
    check("it says that it refused some", "requests refused since the last such line: 1 (400, as the proxy didn't say who" in log, True)


async def with_many_requests():
    """The firehose never ends, so each that somebody reads stays one of theirs."""
    server, took = await started("many", CLIENT_HEADER="CF-Connecting-IP", CLIENT_CONNECTIONS="3", LOOPS="1")
    check("it starts", took is not None, True)
    first, second = "CF-Connecting-IP: 203.0.113.70", "CF-Connecting-IP: 203.0.113.71"
    socket = ["Upgrade: websocket", "Connection: Upgrade", "Sec-WebSocket-Version: 13", "Sec-WebSocket-Key: AAAAAAAAAAAAAAAAAAAAAA=="]

    async def listen(who):
        reader, writer = await asyncio.open_connection("127.0.0.1", server.port)
        writer.write("\r\n".join(["GET /xrpc/com.atproto.sync.subscribeRepos HTTP/1.1", "Host: pds.test", who, *socket]).encode() + b"\r\n\r\n")
        return int((await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), 20)).split(b" ")[1]), writer

    listening = [await listen(first) for _ in range(4)]
    check("three at once and no fourth", [status for status, _ in listening], [101, 101, 101, 429])
    check("nor a short one", (await ask(server.port, [first]))[0], 429)
    check("another visitor has their own", [(await listen(second))[0], (await ask(server.port, [second]))[0]], [101, 200])
    listening[0][1].close()
    for _ in range(200):
        status = (await ask(server.port, [first]))[0]
        if status == 200:
            break
        await asyncio.sleep(0.05)
    check("one that ends makes room", status, 200)
    server.signal(15)
    check("it ends well", await server.end(), 0)


async def without_a_proxy():
    # Set to nothing is the same as not set. The crash tests' server has one.
    server, took = await started("alone", CLIENT_HEADER="")
    check("it starts", took is not None, True)
    lines = ["CF-Connecting-IP: 203.0.113.70", "X-Forwarded-For: 203.0.113.71", "X-Real-IP: 203.0.113.72", "Forwarded: for=203.0.113.73"]
    for i, line in enumerate(["Accept: */*", *lines]):
        check(f"{line!r} changes nothing", await left(server.port, line), 2999 - i)
    server.signal(15)
    check("it ends well", await server.end(), 0)
    check("it says nothing of a header", "who the client is" in server.log.read_text(), False)


async def with_a_mistake():
    for name in ("CF Connecting IP", "CF-Connecting-IP:", "$CLIENT"):
        server, took = await started("mistake", CLIENT_HEADER=name)
        said = server.log.read_text()
        expected = "diamondback: DIAMONDBACK_CLIENT_HEADER has to be a header's name such as CF-Connecting-IP\n"
        check(f"{name!r} is no header's name", (took, server.process.returncode, said), (None, 1, expected))


async def main():
    if not BINARY.exists():
        sys.exit(f"{BINARY} isn't there: tools/rig/build.py build")
    try:
        await with_a_proxy()
        await with_many_requests()
        await without_a_proxy()
        await with_a_mistake()
    finally:
        for server in servers:
            server.signal(9)
    print(f"test result: {'FAILED' if failed else 'ok'}. {passed} passed; {failed} failed")
    sys.exit(1 if failed else 0)


asyncio.run(main())
