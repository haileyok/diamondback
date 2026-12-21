"""An HTTP client, a consumer of the firehose, and the outside world of the server: a proxy with a PLC directory that knows only what it was sent."""

import asyncio
import base64
import collections
import datetime
import hashlib
import json
import os
import re
import socket
import urllib.parse

from data import CBOR, Bad, cid_of, cid_text, decode, decode_at, encode, read_car


class NoAnswer(Exception):
    """The connection ended before a whole answer came. Nobody knows what became of the request."""


class Answer:
    def __init__(self, status, headers, body):
        self.status, self.headers, self.body = status, headers, body

    def json(self):
        return json.loads(self.body)

    @property
    def error(self):
        try:
            said = self.json()
            return f"{said.get('error')}: {said.get('message')}"
        except ValueError:
            return repr(self.body[:100])


class Client:
    """One client at one address, with one connection that is made again when it is gone."""

    def __init__(self, port, address):
        self.port, self.address = port, address
        self.reader = self.writer = None
        # The last one that the server has given out for proofs, see grants.py.
        self.nonce = None

    async def ask(self, method, path, body=None, token=None, kind="application/json", more=()):
        """Raises NoAnswer once the request may have got there, and ConnectionError if it surely didn't. `token`: a text, or a grant of grants.py."""
        if hasattr(token, "ask"):
            return await token.ask(self, method, path, json.dumps(body).encode() if isinstance(body, dict) else body, kind, token.access)
        if self.writer is None:
            self.reader, self.writer = await asyncio.open_connection("127.0.0.1", self.port, limit=1 << 20)
        if isinstance(body, dict):
            body = json.dumps(body).encode()
        lines = [f"{method} {path} HTTP/1.1", "Host: pds.test", f"X-Forwarded-For: {self.address}", *more]
        if token:
            lines.append(f"Authorization: {token if token.startswith('Basic ') else 'Bearer ' + token}")
        if body is not None:
            lines += [f"Content-Type: {kind}", f"Content-Length: {len(body)}"]
        elif method == "POST":
            lines.append("Content-Length: 0")
        try:
            self.writer.write("\r\n".join(lines).encode() + b"\r\n\r\n" + (body or b""))
            return await self.read()
        except (OSError, EOFError, ValueError) as error:
            self.close()
            raise NoAnswer(str(error)) from None

    async def read(self):
        start, *lines = (await self.reader.readuntil(b"\r\n\r\n")).decode("latin-1").split("\r\n")
        headers = {name.lower(): value.strip() for name, _, value in (line.partition(":") for line in lines if line)}
        status = int(start.split(" ")[1])
        if headers.get("transfer-encoding") == "chunked":
            pieces = []
            while size := int(await self.reader.readuntil(b"\r\n"), 16):
                pieces.append(await self.reader.readexactly(size))
                await self.reader.readexactly(2)
            await self.reader.readexactly(2)
            body = b"".join(pieces)
        else:
            body = await self.reader.readexactly(int(headers.get("content-length", 0)))
        if headers.get("connection") == "close":
            self.close()
        return Answer(status, headers, body)

    async def get(self, method, token=None, **params):
        return await self.ask("GET", f"/xrpc/{method}?{urllib.parse.urlencode(params)}", token=token)

    async def post(self, method, body=None, token=None, **more):
        return await self.ask("POST", f"/xrpc/{method}", body, token, **more)

    def close(self):
        if self.writer:
            self.writer.close()
        self.reader = self.writer = None


class Frame:
    """What an event says, without its blocks."""

    def __init__(self, bytes_):
        header, at = decode_at(bytes_, 0)
        body, _ = decode_at(bytes_, at)
        self.kind, self.seq = header.get("t"), body.get("seq")
        self.status = "active" if body.get("active") else body.get("status")
        self.error = body if header.get("op") != 1 or self.kind == "#info" else None
        self.did = body.get("repo") or body.get("did")
        self.rev = body.get("rev")
        self.time = datetime.datetime.fromisoformat(body["time"]).timestamp() if "time" in body else 0
        if self.kind == "#commit":
            self.commit, self.since = cid_text(body["commit"]), body["since"]
            self.before = body.get("prevData") and cid_text(body["prevData"])
            self.ops = {
                op["path"]: (op["action"], op["cid"] and cid_text(op["cid"]), op.get("prev") and cid_text(op["prev"])) for op in body["ops"]
            }
            roots, blocks = read_car(body["blocks"])
            signed = decode(blocks[bytes(body["commit"])])
            if roots != [bytes(body["commit"])] or signed["rev"] != self.rev or signed["did"] != self.did:
                raise Bad(f"the event {self.seq} has another commit than it says")
            self.data = cid_text(signed["data"])


async def consume(port, cursor, saw, pause=0, opened=lambda: None):
    """Calls `saw` with each frame until that says True or the connection ends. `pause`: how long to wait after each, or what says it.
    `opened` is called once the server has agreed."""
    line = socket.socket()
    line.setblocking(False)
    if pause:
        line.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 1 << 16)
    try:
        await asyncio.get_running_loop().sock_connect(line, ("127.0.0.1", port))
        reader, writer = await asyncio.open_connection(sock=line, limit=1 << 16 if pause else 1 << 22)
    except OSError:
        line.close()
        return
    try:
        path = "/xrpc/com.atproto.sync.subscribeRepos" + ("" if cursor is None else f"?cursor={cursor}")
        key = base64.b64encode(os.urandom(16)).decode()
        writer.write(
            f"GET {path} HTTP/1.1\r\nHost: pds.test\r\nX-Forwarded-For: 10.4.0.2\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
            f"Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\n\r\n".encode()
        )
        if not (await reader.readuntil(b"\r\n\r\n")).startswith(b"HTTP/1.1 101"):
            raise Bad("no WebSocket")
        opened()
        while True:
            first, size = await reader.readexactly(2)
            if size >= 126:
                size = int.from_bytes(await reader.readexactly(2 if size == 126 else 8), "big")
            payload = await reader.readexactly(size)
            if first == 0x89:
                writer.write(bytes([0x8A, 0x80 | size]) + bytes(4) + payload)
            elif first == 0x88:
                return
            elif first != 0x82:
                raise Bad(f"a WebSocket frame that starts with {first:#x}")
            elif saw(payload):
                return
            if pause:
                await asyncio.sleep(pause() if callable(pause) else pause)
    except (OSError, EOFError):
        return
    finally:
        writer.close()


class World:
    """The proxy that the server sends everything to. It connects to nobody: a DID that it wasn't sent isn't there, and neither is anything else."""

    def __init__(self, random):
        self.random = random
        self.operations = {}
        # The code in the last mail to each address.
        self.mails = {}
        # And in the last one for a new password.
        self.resets = {}
        self.others = collections.Counter()
        # What else there is, by its address: the documents of apps, see grants.py.
        self.documents = {}

    async def start(self):
        self.server = await asyncio.start_server(self.serve, "127.0.0.1", 0)
        return self.server.sockets[0].getsockname()[1]

    async def serve(self, reader, writer):
        try:
            while True:
                start, *lines = (await reader.readuntil(b"\r\n\r\n")).decode("latin-1").split("\r\n")
                method, target, _ = start.split(" ")
                headers = {name.lower(): value.strip() for name, _, value in (line.partition(":") for line in lines if line)}
                body = await reader.readexactly(int(headers.get("content-length", 0)))
                await self.arrive(method, target, body)
                status, answer, more = self.answer(method, target, body)
                await self.leave(method, target, body)
                text = answer if isinstance(answer, bytes) else json.dumps(answer).encode() if status != 204 else b""
                kind = "application/octet-stream" if isinstance(answer, bytes) else "application/json"
                writer.write(f"HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\nContent-Length: {len(text)}\r\n{more}\r\n".encode() + text)
        except (OSError, EOFError):
            pass
        finally:
            writer.close()

    async def arrive(self, method, target, body):
        """A kill is to find some sign-ups between the directory and the store."""
        await asyncio.sleep(self.random.random() * 0.03)

    async def leave(self, method, target, body):
        pass

    def answer(self, method, target, body):
        """The status, what is sent, as JSON unless it is bytes, and lines for the head."""
        url = urllib.parse.urlsplit(target)
        did, _, part = urllib.parse.unquote(url.path[1:]).partition("/")
        if (method, target) == ("POST", "http://egress/mail"):
            mail = json.loads(body)
            to = self.resets if "password reset" in mail["subject"] else self.mails
            to[mail["to"]] = re.search(r"\b[A-Z2-7]{5}-[A-Z2-7]{5}\b", mail["text"])[0]
            return 204, {}, ""
        if method == "GET" and target in self.documents:
            return 200, self.documents[target], ""
        if url.scheme != "https" or url.hostname != "plc.test":
            self.others[target] += 1
            return 502, {}, "Egress-Error: no-such-name\r\n"
        if method == "POST":
            operation, last = json.loads(body), self.operations.get(did)
            if operation.get("prev"):
                if last is None or operation["prev"] != cid_text(cid_of(CBOR, encode(last))):
                    return 400, {"message": "Operations not correctly ordered"}, ""
            elif operation["type"] == "plc_operation":
                made = "did:plc:" + base64.b32encode(hashlib.sha256(encode(operation)).digest()).decode().lower()[:24]
                if made != did:
                    return 400, {"message": "another DID"}, ""
            self.operations[did] = operation
            return 200, {}, ""
        operation = self.operations.get(did)
        if operation is None or operation["type"] != "plc_operation":
            return 404, {"message": f"DID not registered: {did}"}, ""
        if part == "log/last":
            return 200, operation, ""
        if part == "data":
            return 200, {"did": did} | {name: operation[name] for name in ("rotationKeys", "verificationMethods", "alsoKnownAs", "services")}, ""
        return 200, self.document(did, operation), ""

    def document(self, did, operation):
        methods = operation["verificationMethods"].items()
        services = operation["services"].items()
        return {
            "@context": ["https://www.w3.org/ns/did/v1", "https://w3id.org/security/multikey/v1", "https://w3id.org/security/suites/secp256k1-2019/v1"],
            "id": did,
            "alsoKnownAs": operation["alsoKnownAs"],
            "verificationMethod": [
                {"id": f"{did}#{name}", "type": "Multikey", "controller": did, "publicKeyMultibase": key.removeprefix("did:key:")}
                for name, key in methods
            ],
            "service": [{"id": f"#{name}", "type": service["type"], "serviceEndpoint": service["endpoint"]} for name, service in services],
        }

    def signer(self, did):
        return self.operations[did]["verificationMethods"]["atproto"]


def cid_of_record(record):
    return cid_text(cid_of(CBOR, encode(record)))
