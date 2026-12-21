#!/usr/bin/env python3
"""How much memory others can make the server take, with the settings of a small public one: row by row, and then all at once.

    tools/rig/rows.py [--shape nests|zeros|few] [--packed] [--oauth] [--rows sign_ins,unfinished,..] [--binary PROGRAM]

    sign_ins      as many createSession as may wait for a password's hash, each as large as it may be. No account is needed
    fetches       as many requests as may wait for an app's document, which never comes. No account is needed, but --oauth
    unfinished    4,000 requests that each send 1 MB and never end, as in deploy/check-server. No account is needed
    together      all of these at once
    writes        40 records at once of one account, each of which takes as much memory as a record can
    many_writes   the same with 16 accounts
    waits         60 writes at once of one account that each need the disk, while 200 packed ones of another keep its threads busy. It has more points than
                  an account has in an hour, so there are no rate limits
    uploads       40 blobs at once of each of 16 accounts, as large as they may be, and packed, so that little is sent

The bodies are JSON with a member that no method knows: with nested arrays, which take most when they are parsed, with zeros, or, for sign_ins, with objects
in one another that stay within 4,000 values (few). --packed sends those of sign_ins with gzip. It says RssAnon of the server, looked at every 10 ms, so
a shorter peak isn't seen, and VmHWM, the most that RssAnon and RssFile ever were. Nothing here is good or bad by itself. conformance/CRASH.md says what
each row may be. The kernel's buffers aren't in it. Nothing leaves the machine: the way out is a listener here.

The most in MB, under rustc, each on a server that had just started. Since 71ae080 small bodies have a limit of 4,096 values, and a job keeps nothing parsed
while it waits. (These commits are from before this repository's history begins.)

               sign_ins   --packed   --shape few   uploads   many_writes   waits
    5ec051d         951      1,214           171       505           530   2,058
    71ae080          19         10            90       203           549     621

With Rattle's compiler, on 403cdc1: sign_ins 734, --packed 813, uploads 406, many_writes 449 after two times writes.
"""

import argparse
import asyncio
import base64
import collections
import gzip
import hashlib
import json
import os
import pathlib
import random
import shutil
import sys
import time

HERE = pathlib.Path(__file__).resolve().parent
sys.path[:0] = [str(HERE / "crash"), str(HERE.parent)]

from cryptography.hazmat.primitives import hashes  # noqa: E402
from cryptography.hazmat.primitives.asymmetric import ec, utils  # noqa: E402
import paths  # noqa: E402
from server import Server, free_port  # noqa: E402
from wire import Client, World  # noqa: E402

RIG = pathlib.Path(os.environ.get("RIG", paths.WORK / "rig/build-real"))
SCRATCH = pathlib.Path(os.environ.get("TMPDIR", RIG.parent / "tmp")) / "rows"
KEY = ec.generate_private_key(ec.SECP256R1())


def b64(bytes_):
    return base64.urlsafe_b64encode(bytes_).decode().rstrip("=")


POINT = KEY.public_key().public_numbers()
JWK = {"kty": "EC", "crv": "P-256", "x": b64(POINT.x.to_bytes(32, "big")), "y": b64(POINT.y.to_bytes(32, "big"))}


def proof(nonce):
    claims = {"jti": os.urandom(12).hex(), "htm": "POST", "htu": "https://pds.test/oauth/par", "iat": int(time.time())} | ({"nonce": nonce} if nonce else {})
    text = b64(json.dumps({"typ": "dpop+jwt", "alg": "ES256", "jwk": JWK}).encode()) + "." + b64(json.dumps(claims).encode())
    r, s = utils.decode_dss_signature(KEY.sign(text.encode(), ec.ECDSA(hashes.SHA256())))
    return text + "." + b64(r.to_bytes(32, "big") + s.to_bytes(32, "big"))


def filled(members, size, shape, deep=120):
    """These members and one more that makes it as long as it may be."""
    head = json.dumps(members)[:-1] + ', "x": ['
    if shape == "few":
        # Objects with one member and a long name, in one another, and 4,000 of them: what takes most memory among the bodies that sign_ins may send.
        count = min(4000, (size - len(head) - 2) // 34) // 101 * 100
        name = "k" * min(28, (size - len(head) - 2) // count - 7)
        return (head + ",".join([f'{{"{name}":' * 100 + "0" + "}" * 100] * (count // 100)) + "]}").encode()
    room = size - len(head) - 2
    one = "[" * deep + "0" + "]" * deep if shape == "nests" else "0"
    return (head + ",".join([one] * ((room + 1) // (len(one) + 1))) + "]}").encode()


async def ask(port, visitor, path, body, more=(), kind="application/json"):
    reader, writer = await asyncio.open_connection("127.0.0.1", port)
    head = [f"POST {path} HTTP/1.1", "Host: pds.test", f"X-Forwarded-For: {visitor}", f"Content-Type: {kind}", f"Content-Length: {len(body)}", *more]
    try:
        writer.write("\r\n".join(head).encode() + b"\r\n\r\n" + body)
        start, *found = (await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), 40)).decode("latin-1").split("\r\n")
        headers = {name.lower(): value.strip() for name, _, value in (line.partition(":") for line in found if line)}
        answer = await reader.readexactly(int(headers.get("content-length", 0)))
        return int(start.split(" ")[1]), headers, answer
    except (OSError, EOFError, TimeoutError) as error:
        return type(error).__name__, {}, b""
    finally:
        writer.close()


class Rows:
    def __init__(self, args):
        self.args = args
        self.numbers = iter(range(1, 1 << 24))
        self.waiting = self.longest = 0
        self.nonce = None

    def visitor(self):
        number = next(self.numbers)
        return f"11.{number >> 16}.{number >> 8 & 255}.{number & 255}"

    async def way_out(self, reader, writer):
        self.waiting += 1
        try:
            await reader.read()
        finally:
            self.waiting -= 1
            writer.close()

    def look(self):
        found = {line.split()[0]: int(line.split()[1]) // 1000 for line in open(f"/proc/{self.server.process.pid}/status") if line.startswith(("RssAnon", "VmHWM", "Threads"))}
        return found["RssAnon:"], found["VmHWM:"]

    async def watch(self):
        self.most = self.look()[0]
        self.held = 0
        while True:
            self.most = max(self.most, self.look()[0])
            self.held = max(self.held, self.waiting)
            await asyncio.sleep(0.01)

    async def one_fetch(self, visitor, answers):
        host = f"a{next(self.numbers)}.slow.example.org"
        body = filled({"client_id": f"https://{host}/app.json", "response_type": "code"}, 31 * 1024 if self.args.shape == "nests" else 32 * 1024, self.args.shape, self.args.deep)
        status, _, answer = await ask(self.server.port, visitor, "/oauth/par", body, [f"DPoP: {proof(self.nonce)}"])
        answers[status, answer[:60].decode()] += 1

    async def fetches(self):
        """As many as may wait for an app's document, 16 for each visitor."""
        answers = collections.Counter()
        status, headers, answer = await ask(self.server.port, self.visitor(), "/oauth/par", filled({"client_id": "https://a.test/a", "response_type": "code"}, 1000, "zeros"), [f"DPoP: {proof(None)}"])
        assert "dpop-nonce" in headers, (status, headers, answer)
        self.nonce = headers["dpop-nonce"]
        await asyncio.gather(*(self.one_fetch(visitor, answers) for visitor in [self.visitor() for _ in range(18)] for _ in range(16)))
        return answers

    def packed(self, body):
        """The body as it is sent, and the header that says so."""
        return (gzip.compress(body, 6), ["Content-Encoding: gzip"]) if self.args.packed else (body, [])

    async def sign_ins(self, seconds=6):
        """More than there is room for, for a while: four at once from each visitor."""
        answers = collections.Counter()
        until = time.monotonic() + seconds

        async def one(visitor):
            while time.monotonic() < until:
                body = filled({"identifier": f"nobody{next(self.numbers)}.pds.test", "password": "no"}, 150 * 1024, self.args.shape)
                body, more = self.packed(body)
                self.longest = max(self.longest, len(body))
                status, _, answer = await ask(self.server.port, visitor, "/xrpc/com.atproto.server.createSession", body, more)
                answers[status, answer[:60].decode()] += 1

        await asyncio.gather(*(one(visitor) for visitor in [self.visitor() for _ in range(24)] for _ in range(4)))
        return answers

    async def account(self):
        client = Client(self.server.port, self.visitor())
        code = (await client.post("com.atproto.server.createInviteCode", {"useCount": 1}, self.server.admin)).json()["code"]
        name = f"user{next(self.numbers)}"
        answer = await client.post("com.atproto.server.createAccount", {"handle": f"{name}.pds.test", "email": f"{name}@mail.org", "password": "a password", "inviteCode": code})
        assert answer.status == 200, answer.error
        client.close()
        return answer.json()

    async def writes(self, accounts=1, seconds=8):
        """Each account from an address of its own, 40 records at once, each as large in memory as a body may become."""
        answers = collections.Counter()
        theirs = [(self.visitor(), await self.account()) for _ in range(accounts)]
        until = time.monotonic() + seconds

        async def one(visitor, account):
            record = filled({"$type": "org.example.nests"}, 520_000 if self.args.shape == "nests" else 990_000, self.args.shape)
            body = json.dumps({"repo": account["did"], "collection": "org.example.nests"})[:-1].encode() + b', "record": ' + record + b"}"
            while time.monotonic() < until:
                status, _, answer = await ask(self.server.port, visitor, "/xrpc/com.atproto.repo.createRecord", body, [f"Authorization: Bearer {account['accessJwt']}"])
                answers[status, answer[:60].decode()[:12 if status == 200 else 60]] += 1

        await asyncio.gather(*(one(*each) for each in theirs for _ in range(40)))
        return answers

    async def many_writes(self):
        return await self.writes(16)

    async def uploads(self, seconds=8):
        answers = collections.Counter()
        theirs = [(self.visitor(), await self.account()) for _ in range(16)]
        until = time.monotonic() + seconds

        async def one(visitor, account):
            while time.monotonic() < until:
                # Another blob each time, or its file would be there already.
                body = gzip.compress(next(self.numbers).to_bytes(8, "big") + bytes(self.args.blob - 8), 6)
                self.longest = max(self.longest, len(body))
                more = [f"Authorization: Bearer {account['accessJwt']}", "Content-Encoding: gzip"]
                status, _, answer = await ask(self.server.port, visitor, "/xrpc/com.atproto.repo.uploadBlob", body, more, "application/octet-stream")
                answers[status, answer[:12 if status == 200 else 60].decode()] += 1

        await asyncio.gather(*(one(*each) for each in theirs for _ in range(40)))
        return answers

    async def waits(self):
        """60 writes of one account that each need a disk thread, as 1,200 uses of their file are gone, while 200 packed ones of another one keep those busy."""
        answers = collections.Counter()
        (visitor, mine), other = (self.visitor(), await self.account()), await self.account()
        bearer = f"Authorization: Bearer {mine['accessJwt']}"
        _, _, answer = await ask(self.server.port, visitor, "/xrpc/com.atproto.repo.uploadBlob", b"hello", [bearer], "text/plain")
        value = {"$type": "org.example.a", "b": json.loads(answer)["blob"]}

        async def write(which, visitor, account, body, packed=False):
            more = [f"Authorization: Bearer {account['accessJwt']}"] + (["Content-Encoding: gzip"] if packed else [])
            status, _, answer = await ask(self.server.port, visitor, "/xrpc/com.atproto.repo.applyWrites", body, more)
            answers[which, status, answer[:12 if status == 200 else 90].decode()] += 1

        def batch(kind, first, last):
            more = {"value": value} if kind == "create" else {}
            writes = [{"$type": f"com.atproto.repo.applyWrites#{kind}", "collection": "org.example.a", "rkey": f"k{number:04}"} | more for number in range(first, last)]
            return json.dumps({"repo": mine["did"], "writes": writes}).encode()

        for first in range(0, 1400, 200):
            await write("before", visitor, mine, batch("create", first, first + 200))
        for first in range(0, 1201, 200):
            await write("before", visitor, mine, batch("delete", first, min(1201, first + 200)))

        def large(account, more):
            head = json.dumps({"repo": account["did"], "writes": more})[:-2] + (", " if more else "")
            head += '{"$type": "com.atproto.repo.applyWrites#create", "collection": "org.example.a", "value": {"$type": "org.example.a", "n": %d, "a": ' % next(self.numbers)
            chain = '{"":' * 100 + "0" + "}" * 100
            return (head + "[" + ",".join([chain] * min(2500, (999_000 - len(head)) // 502)) + "]}}]}").encode()

        packed = [gzip.compress(large(other, []), 6) for _ in range(200)]
        plain = [large(mine, [{"$type": "com.atproto.repo.applyWrites#delete", "collection": "org.example.a", "rkey": f"k{1300 + number}"}]) for number in range(60)]
        self.most = 0
        strangers = [self.visitor() for _ in range(8)]
        await asyncio.gather(*(write("packed", strangers[number % 8], other, body, True) for number, body in enumerate(packed)), *(write("waits", visitor, mine, body) for body in plain))
        return answers

    async def unfinished(self, wait=0.0):
        """4,000 requests that each send 1 MB and never end, as in deploy/check-server."""
        piece = b"f0000\r\n" + b" " * 0xF0000 + b"\r\n"
        writers = []
        for _ in range(4000):
            try:
                _, writer = await asyncio.open_connection("127.0.0.1", self.server.port)
            except OSError:
                continue
            writer.write(f"POST /xrpc/com.atproto.repo.applyWrites HTTP/1.1\r\nHost: pds.test\r\nX-Forwarded-For: {self.visitor()}\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n".encode())
            writers.append(writer)
        await asyncio.sleep(wait)
        for writer in writers:
            writer.write(piece)
        await asyncio.sleep(6)
        for writer in writers:
            writer.transport.abort()
        return collections.Counter({"connections": len(writers)})

    async def together(self):
        """The bodies come last: once they have filled what http counts, it takes no further request."""
        bodies = asyncio.create_task(self.unfinished(3.5))
        await asyncio.sleep(1.5)
        answers = await asyncio.gather(*([self.fetches()] if self.args.oauth else []), self.sign_ins(), bodies)
        return sum(answers, collections.Counter())

    async def run(self):
        shutil.rmtree(SCRATCH, ignore_errors=True)
        SCRATCH.mkdir(parents=True)
        has_accounts = any(row in self.args.rows for row in ("writes", "uploads", "waits"))
        if has_accounts:
            # Accounts need a directory that answers.
            port = await World(random.Random(1)).start()
        else:
            way = await asyncio.start_server(self.way_out, "127.0.0.1", 0, backlog=1024)
            port = way.sockets[0].getsockname()[1]
        self.server = Server(self.args.binary, SCRATCH, free_port(), port)
        self.server.environment |= {"DIAMONDBACK_LOOPS": "2", "DIAMONDBACK_INVITE_REQUIRED": "true", "DIAMONDBACK_RATE_LIMITS": "false" if "waits" in self.args.rows else "true", "DIAMONDBACK_CLIENT_CONNECTIONS": "40", "DIAMONDBACK_PLC_WRITES": "true" if has_accounts else "false", "DIAMONDBACK_OAUTH": "true" if self.args.oauth else "false"}
        assert await self.server.start() is not None, self.server.log.read_text()
        print(f"{pathlib.Path(self.args.binary).name}, sha256 {hashlib.sha256(pathlib.Path(self.args.binary).read_bytes()).hexdigest()[:12]}, bodies of {self.args.shape}; the machine's load {os.getloadavg()[0]:.0f}")
        print(f"at rest: {self.look()[0]} MB")
        for what in self.args.rows.split(","):
            before = self.look()[0]
            watch = asyncio.create_task(self.watch())
            answers = await getattr(self, what)()
            watch.cancel()
            await asyncio.sleep(4)
            alive = self.server.process.returncode is None
            print(f"{what}: {before} MB before, {self.most} MB at most, at most {self.held} waited at the way out; {self.look()[0] if alive else 'it has ended:'} MB four seconds after; VmHWM {self.look()[1] if alive else self.server.process.returncode} MB" + (f"; the longest body sent had {self.longest} bytes" if self.longest else ""))
            if alive:
                spent = open(f"/proc/{self.server.process.pid}/stat").read().rsplit(")", 1)[1].split()
                spent = (int(spent[11]) + int(spent[12])) / os.sysconf("SC_CLK_TCK")
                print(f"    {spent:.1f} s of CPU so far")
            for answer, count in answers.most_common(6):
                print(f"    {count} times {answer}")
            if not alive:
                break
        print(self.server.log.read_text()[-1500:])
        self.server.signal(15)
        print("it ends with", await self.server.end())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", default=str(RIG / "target/debug/diamondback"))
    parser.add_argument("--shape", default="nests", choices=["nests", "zeros", "few"])
    parser.add_argument("--packed", action="store_true")
    parser.add_argument("--blob", type=int, default=5 << 20, help="bytes of a blob")
    parser.add_argument("--deep", type=int, default=28, help="how deep the nests for OAuth are")
    parser.add_argument("--oauth", action="store_true", help="with OAuth, which public hasn't switched on")
    parser.add_argument("--rows", default="sign_ins,unfinished,together,together")
    rows = Rows(parser.parse_args())

    async def main():
        try:
            await rows.run()
        finally:
            rows.server.signal(9)

    asyncio.run(main())
