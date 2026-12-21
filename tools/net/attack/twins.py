#!/usr/bin/env python3
"""Sends the same bytes to two builds of the server and compares what comes back.

    tools/net/attack/twins.py ONE OTHER [SECONDS [SEED [THREADS [NUMBER]]]]

ONE is rustc's build and OTHER the one that Rattle's compiler made (or any two). Bounds and overflow are checked in the first and not in the second, so what
panics there goes wrong in silence here. All of it runs in a box with no network but its own loopback. A small stand-in for the egress proxy says yes to
the PLC directory's requests, so both get an account with records and blobs.

A conversation is one or more requests, mostly with bytes changed, cut or added at random, sent in pieces with pauses. At the end the client closes
its side, or leaves with a reset. Answers have to be the same but for dates, keys and what depends on them. In the end each server must still be there, answer,
and have given back its descriptors. Exit status 0 only if all of that holds.

With OAUTH=true in the environment both have DIAMONDBACK_OAUTH, and a third of the requests go there: to its documents, and to /oauth/par with proofs that
are signed here, many of them good.
"""

import base64
import collections
import contextlib
import hashlib
import json
import os
import pathlib
import random
import re
import shlex
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse

ADMIN = "11" * 32
PLC = "https://plc.invalid"

HAS_OAUTH = os.environ.get("OAUTH") == "true"
# Settings beyond these, for who uses this file from another one.
MORE = {}

# ---- Outside of the box


def box(arguments):
    one, other = arguments[:2]
    folder = tempfile.mkdtemp(prefix="twins-")
    try:
        for name, path in (("one", one), ("other", other), ("twins.py", __file__)):
            shutil.copy(path, f"{folder}/{name}")
            made = time.strftime("%F %T", time.gmtime(os.path.getmtime(path)))
            print(f"{name} is {hashlib.sha256(pathlib.Path(path).read_bytes()).hexdigest()[:12]} of {made}, {os.path.realpath(path)}", flush=True)
            os.chmod(f"{folder}/{name}", 0o755)
        limited = [str(pathlib.Path(__file__).resolve().parents[2] / "limited"), "-t", str(int(float((arguments + ["60"])[2])) + 600)]
        quiet = [*limited, *shlex.split(os.environ.get("GENTLY", "")), "taskset", "-c", os.environ.get("CPUS", "0-3")]
        walls = ["bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--clearenv", "--setenv", "PATH", "/usr/bin", "--ro-bind", "/usr", "/usr",
            "--ro-bind-try", "/nix", "/nix", "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib64", "/lib64", "--symlink", "usr/bin", "/bin",
            "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "--bind", folder, "/box", "--setenv", "OAUTH", os.environ.get("OAUTH", "false")]  # fmt: skip
        return subprocess.run([*quiet, *walls, "python3", "/box/twins.py", "--inside", *arguments[2:]]).returncode
    finally:
        shutil.rmtree(folder, ignore_errors=True)


# ---- The servers

# The other tools import this one, and all of them open thousands of connections. Linux remembers those of the whole machine together, and beyond 262,144 nobody on it gets a new one.
if __name__ != "__main__" and any(not line.lstrip().startswith("lo:") for line in open("/proc/self/net/dev").readlines()[2:]):
    sys.exit("this runs only on a loopback of its own: tools/net/attack/boxed.sh")


def read_head(stream):
    got = b""
    while b"\r\n\r\n" not in got:
        more = stream.recv(65536)
        if not more:
            return None
        got += more
    head, rest = got.split(b"\r\n\r\n", 1)
    length = re.search(rb"\r\ncontent-length: *(\d+)", head, re.I)
    while length and len(rest) < int(length[1]):
        rest += stream.recv(65536)
    return head


def outside(listener):
    """Everybody whom the servers may ask. A directory that takes all, and nothing else."""

    def one(stream):
        while (head := read_head(stream)) is not None:
            did = re.search(rb"^(POST|GET) https://plc.invalid/(did(?::|%3A)plc(?::|%3A)[a-z2-7]{24}) ", head)
            body = b"{}"
            if did and did[1] == b"GET":
                body = json.dumps({"id": did[2].decode().replace("%3A", ":"), "alsoKnownAs": ["at://alice.pds.test"],
                    "service": [{"id": "#atproto_pds", "type": "AtprotoPersonalDataServer", "serviceEndpoint": "https://pds.test"}]}).encode()  # fmt: skip
            stream.sendall(b"HTTP/1.1 %s\r\nContent-Type: application/json\r\nContent-Length: %d\r\n\r\n%s" % (b"200 OK" if did else b"404 Not Found", len(body), body))

    def guarded(stream):
        try:
            one(stream)
        except OSError:
            pass

    while True:
        threading.Thread(target=guarded, args=(listener.accept()[0],), daemon=True).start()



def died(it):
    """Without this a thread that an exception ends leaves the others to do less than was asked for, and the run still says that all is well. Runs without OAUTH=true
    once lost up to seven of their eight threads that way."""
    sys.__excepthook__(it.exc_type, it.exc_value, it.exc_traceback)
    print("WRONG: a thread of this tool has died, so the run says nothing", flush=True)
    os._exit(3)


# For all tools that import this one
threading.excepthook = died


class Twin:
    def __init__(self, name, port, egress):
        self.name, self.port, self.egress = name, port, egress
        self.did, self.token, self.cid = "", "", ""
        os.makedirs(f"/box/{name}-data", 0o700)
        for key, value in (("ADMIN_PASSWORD", ADMIN), ("SESSION_SECRET", "22" * 32), ("ROTATION_KEY", "33" * 32)):
            with open(os.open(f"/box/{name}-{key}", os.O_WRONLY | os.O_CREAT, 0o600), "w") as file:
                file.write(value)
        self.start()

    def start(self):
        settings = {"HOSTNAME": "pds.test", "DATA": f"/box/{self.name}-data", "PLC_URL": PLC, "EGRESS": f"127.0.0.1:{self.egress}",
            "LISTEN": f"127.0.0.1:{self.port}", "LOOPS": "2", "RATE_LIMITS": "false",
            "PLC_WRITES": "true"}  # fmt: skip
        if HAS_OAUTH:
            settings["OAUTH"] = "true"
        settings |= MORE
        settings |= {f"{key}_FILE": f"/box/{self.name}-{key}" for key in ("ADMIN_PASSWORD", "SESSION_SECRET", "ROTATION_KEY")}
        environment = {f"DIAMONDBACK_{key}": value for key, value in settings.items()} | {"PATH": "/usr/bin"}
        self.log = open(f"/box/{self.name}.log", "ab")
        self.process = subprocess.Popen([f"/box/{self.name}"], env=environment, stdout=self.log, stderr=self.log)
        for _ in range(200):
            try:
                self.connect().close()
                return
            except OSError:
                time.sleep(0.05)
        raise SystemExit(f"{self.name} doesn't start: " + open(f"/box/{self.name}.log").read())

    def connect(self):
        return socket.create_connection(("127.0.0.1", self.port), 30)

    def call(self, method, path, body=None, authorization=None, kind="application/json"):
        body = body if isinstance(body, bytes) else b"" if body is None else json.dumps(body).encode()
        head = f"{method} /xrpc/{path} HTTP/1.1\r\nHost: pds.test\r\nConnection: close\r\n"
        if "CLIENT_HEADER" in MORE:
            head += f"{MORE['CLIENT_HEADER']}: 198.51.100.1\r\n"
        if authorization:
            head += f"Authorization: {authorization}\r\n"
        if method == "POST":
            head += f"Content-Type: {kind}\r\nContent-Length: {len(body)}\r\n"
        with self.connect() as stream:
            stream.sendall(head.encode() + b"\r\n" + body)
            got = b"".join(iter(lambda: stream.recv(65536), b""))
        head, answer = got.split(b"\r\n\r\n", 1)
        if not head.startswith(b"HTTP/1.1 200 "):
            raise SystemExit(f"{self.name}: {path}: {got[:600]}")
        return json.loads(answer) if answer else None

    def fill(self):
        admin = "Basic " + base64.b64encode(f"admin:{ADMIN}".encode()).decode()
        code = self.call("POST", "com.atproto.server.createInviteCode", {"useCount": 1}, admin)["code"]
        made = self.call("POST", "com.atproto.server.createAccount",
            {"handle": "alice.pds.test", "email": "a@example.com", "password": "correct horse", "inviteCode": code})  # fmt: skip
        self.did, self.token = made["did"], made["accessJwt"]
        token = "Bearer " + self.token
        blob = self.call("POST", "com.atproto.repo.uploadBlob", b"\x89PNG" + bytes(range(256)) * 300, token, "image/png")["blob"]
        self.cid = blob["ref"]["$link"]
        for i in range(60):
            record = {"$type": "app.bsky.feed.post", "text": f"number {i} " + "é" * (i * 4), "createdAt": "2026-12-18T00:00:00.000Z"}
            if i == 0:
                record["embed"] = {"$type": "app.bsky.embed.images", "images": [{"image": blob, "alt": ""}]}
            self.call("POST", "com.atproto.repo.putRecord",
                {"repo": self.did, "collection": "app.bsky.feed.post", "rkey": f"3kaaaaaaaaa{i:02}".replace("0", "a").replace("1", "b").replace("8", "c").replace("9", "d"),
                 "record": record}, token)  # fmt: skip

    def nonce(self):
        """The one that the server wants to see in proofs now. It tells it to who asks without one."""
        with self.connect() as stream:
            stream.sendall(b"POST /oauth/par HTTP/1.1\r\nHost: pds.test\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
            got = b"".join(iter(lambda: stream.recv(65536), b""))
        # Without OAuth there is none. {P} comes up there too, since one flipped bit makes it of {T}.
        found = re.search(rb"(?i)\r\nDPoP-Nonce: ([^\r]+)", got)
        return found[1].decode() if found else "none"

    def descriptors(self):
        return len(os.listdir(f"/proc/{self.process.pid}/fd"))

    def resident(self):
        with open(f"/proc/{self.process.pid}/statm") as file:
            return int(file.read().split()[1]) * 4 // 1024

    def is_there(self):
        return self.process.poll() is None


# ---- Proofs of OAuth's (DPoP), signed with a key that everybody may know

P, A = 2**256 - 2**224 + 2**192 + 2**96 - 1, -3
N = 0xFFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551
G = (0x6B17D1F2E12C4247F8BCE6E563A440F277037D812DEB33A0F4A13945D898C296, 0x4FE342E2FE1A7F9B8EE7EB4A7C0F9E162BCE33576B315ECECBB6406837BF51F5)
SECRET = 0x1234567890


def plus(one, other):
    if one is None or other is None:
        return one or other
    if one[0] == other[0] and (one[1] + other[1]) % P == 0:
        return None
    slope = (3 * one[0] ** 2 + A) * pow(2 * one[1], -1, P) if one == other else (other[1] - one[1]) * pow(other[0] - one[0], -1, P)
    x = (slope**2 - one[0] - other[0]) % P
    return x, (slope * (one[0] - x) - one[1]) % P


def times(number, point):
    out = None
    while number:
        if number & 1:
            out = plus(out, point)
        point, number = plus(point, point), number >> 1
    return out


def packed(value):
    value = value if isinstance(value, bytes) else json.dumps(value, separators=(",", ":")).encode()
    return base64.urlsafe_b64encode(value).rstrip(b"=")


def proof(kind, nonce, name):
    """A proof that is good if `kind` is, or else wrong in the way that it says."""
    now = int(time.time())
    point = times(SECRET, G)
    key = {"kty": "EC", "crv": "P-256", "x": packed(point[0].to_bytes(32)).decode(), "y": packed(point[1].to_bytes(32)).decode()}
    header = {"typ": "JWT" if kind == "type" else "dpop+jwt", "alg": "none" if kind == "none" else "ES256", "jwk": key}
    claims = {"jti": name, "htm": "GET" if kind == "method" else "POST", "htu": "https://pds.test/oauth/" + ("token" if kind == "url" else "par"),
        "iat": now - 86400 if kind == "old" else now, "nonce": nonce}  # fmt: skip
    if kind in ("nonce", "jti", "iat"):
        del claims[kind]
    said = packed(header) + b"." + packed(claims)
    k = int.from_bytes(hashlib.sha256(said).digest()) % N or 1
    r = times(k, G)[0] % N
    s = pow(k, -1, N) * (int.from_bytes(hashlib.sha256(said).digest()) + r * SECRET) % N
    s = (s + 1) % N if kind == "signature" else min(s, N - s)
    return said + b"." + packed(r.to_bytes(32) + s.to_bytes(32))


PROOFS = ["good"] * 12 + ["type", "none", "method", "url", "old", "nonce", "jti", "iat", "signature"]
PAR = {"client_id": "http://localhost", "response_type": "code", "code_challenge": "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM", "code_challenge_method": "S256",
    "redirect_uri": "http://127.0.0.1/", "scope": "atproto", "state": "a b&c=\u00e9"}  # fmt: skip
CLIENTS = ["http://localhost", "http://localhost?scope=atproto%20transition:generic&redirect_uri=http%3A%2F%2F127.0.0.1%3A8080%2Fback", "http://localhost/x", "https://app.test/client.json",
    "https://127.0.0.1/client.json", "", "\0", "https://app.test/" + "a" * 3000]  # fmt: skip


def oauth(chance):
    fields = [b"Host: pds.test"] + [chance.choice(FIELDS[2:]) for _ in range(chance.choice([0, 0, 0, 1, 3]))]
    if chance.random() < 0.3:
        path = chance.choice([b"/.well-known/oauth-protected-resource", b"/.well-known/oauth-authorization-server", b"/oauth/jwks", b"/oauth/par", b"/oauth/authorize", b"/oauth/", b"/oauth/par?x=y"])
        return chance.choice([b"GET", b"GET", b"GET", b"HEAD", b"OPTIONS", b"DELETE"]) + b" " + path + b" HTTP/1.1\r\n" + b"\r\n".join(fields) + b"\r\n\r\n"
    asked = dict(PAR)
    for _ in range(chance.choice([0, 0, 0, 1, 2])):
        name = chance.choice([*asked, "prompt", "response_mode", "login_hint", "nonce", "claims", "request_uri", "x"])
        asked[name] = chance.choice(["", "none", "query", "fragment", "alice.pds.test", "atproto transition:generic repo:app.bsky.feed.post?action=create", "plain", "\ud83d\ude00".encode("utf-16", "surrogatepass").decode("utf-16"),
            "b" * 5000, *CLIENTS])  # fmt: skip
        if chance.random() < 0.3:
            del asked[name]
    if chance.random() < 0.7:
        body, kind = urllib.parse.urlencode(asked).encode(), b"application/x-www-form-urlencoded"
        if chance.random() < 0.1:
            body += b"&client_id=twice"
    else:
        body, kind = json.dumps(asked).encode(), b"application/json"
    fields += [b"Content-Type: " + kind, b"Content-Length: {L%d}" % len(body)]
    fields += [b"DPoP: {P}"] * chance.choice([1] * 12 + [0, 2])
    chance.shuffle(fields)
    return b"POST /oauth/par HTTP/1.1\r\n" + b"".join(it + b"\r\n" for it in fields) + b"\r\n" + body


# ---- Conversations. {D}, {T}, {C} and {P} stand for the account, its token, its blob and a proof, which each server has of its own.

METHODS = [b"com.atproto.sync.listRepos", b"com.atproto.sync.getRepo?did={D}", b"com.atproto.sync.getLatestCommit?did={D}", b"com.atproto.sync.getRepoStatus?did={D}",
    b"com.atproto.sync.getHead?did={D}", b"com.atproto.sync.listBlobs?did={D}&limit=5", b"com.atproto.sync.getBlob?did={D}&cid={C}",
    b"com.atproto.sync.getBlocks?did={D}&cids={C}&cids={C}", b"com.atproto.sync.getRecord?did={D}&collection=app.bsky.feed.post&rkey=3kaaaaaaaaaaa",
    b"com.atproto.sync.listRepos?limit=1&cursor=%ff+%zz", b"com.atproto.server.describeServer", b"_health", b"com.atproto.identity.resolveHandle?handle=alice.pds.test",
    b"com.atproto.repo.describeRepo?repo={D}", b"com.atproto.repo.getRecord?repo=alice.pds.test&collection=app.bsky.feed.post&rkey=3kaaaaaaaaaaa",
    b"com.atproto.repo.listRecords?repo={D}&collection=app.bsky.feed.post&limit=100", b"com.atproto.repo.listRecords?repo={D}&collection=app.bsky.feed.post&limit=3&reverse=true",
    b"com.atproto.repo.listRecords?repo={D}&collection=app.bsky.feed.post&limit=10&cursor=3kaaaaaaaaabb", b"com.atproto.server.getSession", b"nothing.like.this",
    b"com.atproto.sync.getBlob?did={D}&cid=bafkreiaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", b"com.atproto.sync.subscribeRepos?cursor=0"]  # fmt: skip
FIELDS = [b"Host: pds.test", b"Host: pds.test:80", b"Connection: close", b"Connection: keep-alive", b"Connection: upgrade, x", b"Upgrade: websocket",
    b"Accept-Encoding: gzip", b"Accept-Encoding: gzip;q=0, *;q=0.5", b"Authorization: Bearer {T}", b"Authorization: Bearer x.y.z", b"Authorization: Basic YWRtaW46eA==",
    b"Range: bytes=5-10", b"Range: bytes=-5", b"Range: bytes=99999999999999999999-", b"Range: bytes=0-0,2-3", b"If-None-Match: *", b"If-None-Match: \"{C}\"",
    b"Expect: 100-continue", b"X-Forwarded-For: 1.2.3.4, ::1", b"X-Forwarded-For: " + b"9" * 300, b"atproto-proxy: did:web:x.test#atproto_labeler",
    b"Content-Type: application/json", b"Content-Type: application/json; charset=utf-8", b"Content-Encoding: gzip", b"Origin: https://x.test", b"X: " + b"y" * 5000,
    b"Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==", b"Sec-WebSocket-Version: 13", b"Accept-Language: " + b"en,;q=" * 40, b"Cookie: \xff\xfe"]  # fmt: skip
WRONG = [b"Host:", b"host:\tpds.test ", b"Expect: 200-ok", b": x", b"X Y: z", b"X:\x00", b"Transfer-Encoding: gzip", b"Content-Length: 3", b"Content-Length: " + b"9" * 20, b"Content-Length: 1" + b"0" * 15]
JSONS = [b'{"repo":"{D}","collection":"app.bsky.feed.post","record":{"$type":"app.bsky.feed.post","text":"\\ud83d\\ude00","createdAt":"2026-12-18T00:00:00Z"},"validate":true}',
    b'{"repo":"{D}","collection":"app.bsky.feed.post","rkey":"self","record":{"a":[1,2,{"$bytes":"AAEC"}],"b":-9007199254740991,"$type":"app.bsky.feed.post"}}',
    b'{"repo":"{D}","writes":[{"$type":"com.atproto.repo.applyWrites#create","collection":"a.b.c","value":{"x":1e2}}]}', b'{"identifier":"alice.pds.test","password":"wrong"}',
    b"[" * 3000, b'{"a":' * 500 + b"1" + b"}" * 500, b'"\\u0000\\ud800"', b"{}", b"", b'{"repo":"{D}","collection":"app.bsky.feed.post","rkey":"3kaaaaaaaaazz"}', b"\xef\xbb\xbf{}", b"nul", b"-"]  # fmt: skip
POSTS = [b"com.atproto.repo.createRecord", b"com.atproto.repo.putRecord", b"com.atproto.repo.applyWrites", b"com.atproto.repo.deleteRecord", b"com.atproto.server.createSession",
    b"com.atproto.repo.uploadBlob", b"com.atproto.server.refreshSession", b"com.atproto.server.deleteSession", b"com.atproto.admin.updateSubjectStatus", b"app.bsky.actor.putPreferences"]  # fmt: skip
SPICES = [b"\r\n", b"\n", b"\r", b"\0", b" ", b"\t", b":", b"%", b"%00", b"%ff", b"/", b"?", b"&", b"=", b"\x80", b"\xff", b"\"", b"{", b"}", b"[", b"0", b"9" * 20, b"-1", b";", b",",
    b"Transfer-Encoding: chunked\r\n", b"Content-Length: 5\r\n", b"\r\n\r\n", b"0\r\n\r\n", b"GET / HTTP/1.1\r\n", b"a" * 300, b"%e2%82%ac", b"\xe2\x82"]  # fmt: skip


def chunked(chance, body):
    out, at = b"", 0
    while at < len(body):
        size = chance.randint(1, max(1, len(body) - at) if chance.random() < 0.7 else 3)
        # Now and then a size of 17 digits, which no integer of 64 bits holds.
        out += b"%x%s\r\n%s\r\n" % (size if chance.random() < 0.98 else size + (15 << 64), chance.choice([b"", b"", b";a=b", b";"]), body[at : at + size])
        at += size
    return out + b"0" + chance.choice([b"\r\n\r\n", b"\r\nX: y\r\n\r\n"])


def frames(chance):
    out = b""
    for _ in range(chance.randint(0, 6)):
        first = chance.choice([0x81, 0x82, 0x89, 0x8A, 0x01, 0x80, 0x88, 0x83, 0xC1, 0x8B])
        payload = chance.choice([b"", b"hello", struct.pack(">H", chance.choice([1000, 1001, 1008, 3000, 4000])) + b"bye", b"x" * 125, b"y" * 126, b"z" * 66000, b"\xff"])
        length = len(payload)
        size = bytes([0x80 | length]) if length < 126 else b"\xfe" + struct.pack(">H", length) if length < 65536 else b"\xff" + struct.pack(">Q", length)
        mask = chance.randbytes(4)
        out += bytes([first]) + size + mask + bytes(it ^ mask[i & 3] for i, it in enumerate(payload[:2000])) + b"\0" * max(0, length - 2000)
    return out + b"\x88\x82\0\0\0\0\x03\xe8"


def request(chance):
    if HAS_OAUTH and chance.random() < 0.33:
        return oauth(chance)
    fields = [chance.choice(FIELDS[:2])] if chance.random() < 0.97 else []
    fields += [chance.choice(FIELDS[2:]) for _ in range(chance.choice([0, 0, 1, 1, 2, 3, 8]))]
    if chance.random() < 0.05:
        fields.append(chance.choice(WRONG))
    if chance.random() < 0.5:
        fields.append(b"Authorization: Bearer {T}")
    version = chance.choice([b"HTTP/1.1"] * 40 + [b"HTTP/1.0", b"HTTP/2.0", b"http/1.1"])
    if chance.random() < 0.6:
        path = b"/xrpc/" + chance.choice(METHODS)
        if path.endswith(b"subscribeRepos?cursor=0") and chance.random() < 0.8:
            fields += [b"Connection: Upgrade", b"Upgrade: websocket", b"Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==", b"Sec-WebSocket-Version: 13"]
            return b"GET " + path + b" HTTP/1.1\r\n" + b"\r\n".join(fields) + b"\r\n\r\n" + frames(chance)
        name, body = chance.choice([b"GET"] * 20 + [b"HEAD", b"HEAD", b"OPTIONS", b"POST", b"PUT", b"gET"]), b""
    else:
        # A password takes a second to hash without an optimizer, so there are fewer of those.
        which = chance.choice([i for i in range(len(POSTS)) if i != 4 or chance.random() < 0.15])
        path, name = b"/xrpc/" + POSTS[which], chance.choice([b"POST"] * 20 + [b"GET"])
        body = chance.choice(JSONS) if chance.random() < 0.9 else chance.randbytes(chance.choice([1, 100, 70000, 300000]))
        if chance.random() < 0.6:
            # What the method expects, for the first of them.
            body = [JSONS[0], JSONS[1], JSONS[2], JSONS[9], JSONS[3], chance.randbytes(chance.choice([1, 1000, 262144, 700000]))][min(which, 5)]
        if chance.random() < 0.7:
            fields.append(b"Content-Type: application/json")
        if chance.random() < 0.3:
            body = chunked(chance, body)
            fields.append(b"Transfer-Encoding: chunked")
        else:
            fields.append(b"Content-Length: {L%d}" % len(body))
    chance.shuffle(fields)
    return name + b" " + path + b" " + version + b"\r\n" + b"".join(it + b"\r\n" for it in fields) + b"\r\n" + body


def change(chance, raw):
    out = bytearray(raw)
    for _ in range(chance.choice([0, 0, 0, 0, 1, 1, 2, 4])):
        at = chance.randrange(len(out) + 1) if chance.random() < 0.4 else chance.randrange(min(len(out), 400) + 1)
        kind = chance.randrange(6)
        if kind == 0 and at < len(out):
            out[at] ^= 1 << chance.randrange(8)
        elif kind == 1:
            out[at:at] = chance.choice(SPICES)
        elif kind == 2:
            del out[at : at + chance.choice([1, 1, 2, 10])]
        elif kind == 3 and at < len(out):
            out[at] = chance.randrange(256)
        elif kind == 4:
            out[at:at] = out[at : at + chance.choice([1, 8, 40])]
        elif kind == 5 and chance.random() < 0.3:
            del out[at:]
    return bytes(out)


class Talk:
    def __init__(self, seed, number):
        chance = random.Random(f"{seed}.{number}")
        raw = b"".join(change(chance, request(chance)) for _ in range(chance.choice([1, 1, 1, 2, 3, 6])))
        self.raw = re.sub(rb"\{L(\d+)\}", rb"\1", raw)
        # Pieces of the text before the names are put in, so that they are cut at the same places.
        cuts = sorted(chance.randrange(len(self.raw) + 1) for _ in range(chance.choice([0, 0, 1, 2, 5])))
        self.pieces = [self.raw[a:b] for a, b in zip([0, *cuts], [*cuts, len(self.raw)])]
        self.pauses = [chance.choice([0, 0, 0.001, 0.02]) for _ in self.pieces]
        self.is_reset = chance.random() < 0.05
        self.proof, self.name = chance.choice(PROOFS), f"{seed}.{number}"

    def hold(self, twin):
        names = [(b"{D}", twin.did.encode()), (b"{T}", twin.token.encode()), (b"{C}", twin.cid.encode())]
        if b"{P}" in self.raw:
            # Another one each time, since each may be used once. A second request of the same conversation has the same.
            names.append((b"{P}", proof(self.proof, twin.nonce(), f"{self.name} {time.time_ns()}")))
        got = b""
        with twin.connect() as stream:
            stream.settimeout(20)

            def send():
                try:
                    for piece, pause in zip(self.pieces, self.pauses):
                        for name, value in names:
                            piece = piece.replace(name, value)
                        stream.sendall(piece)
                        time.sleep(pause)
                    if self.is_reset:
                        stream.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
                        stream.close()
                    else:
                        stream.shutdown(socket.SHUT_WR)
                except OSError:
                    pass

            sender = threading.Thread(target=send)
            sender.start()
            end = "end"
            try:
                while more := stream.recv(65536):
                    got += more
            except TimeoutError:
                end = "nothing for 20 s"
            except OSError:
                end = "reset"
            sender.join()
        if self.is_reset:
            return "left"
        return shown(got, twin) + ("" if end == "reset" else f"<{end}>")


def shown(got, twin):
    """The answers without what depends on the time, the keys and the machine."""
    text = got.replace(twin.did.encode(), b"DID").decode("latin-1")
    # A message about broken JSON quotes its first bytes, and may cut the DID.
    for size in range(len(twin.did) - 1, len("did:plc:"), -1):
        text = text.replace(twin.did[:size], f"DID[:{size}]")
    text = re.sub(r"\r\nDate: [^\r]*", "", text)
    # Whether the last answer says so depends on whether the client's end was seen before it.
    text = re.sub(r"\r\nConnection: close", "", text)
    text = re.sub(r"\b1[789]\d{11}\b", "MS", text)
    text = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z", "TIME", text)
    text = re.sub(r"\b(bafy|bafk)[a-z2-7]{55}", "CID", text)
    text = re.sub(r"\b3[a-z2-7]{12}\b", "TID", text)
    text = re.sub(r"eyJ[\w-]+\.[\w-]+\.[\w-]+", "TOKEN", text)
    text = re.sub(r"(?i)(\r\netag: )[^\r]*", r"\1TAG", text)
    text = re.sub(r"(?i)(\r\ndpop-nonce: )[^\r]*", r"\1NONCE", text)
    text = re.sub(r"urn:ietf:params:oauth:request_uri:[\w%.~-]+", "URI", text)
    # What isn't text has signatures and digests in it, and may be compressed. Only its size is compared, and that of gzip not at all.
    parts = re.split(r"(?=HTTP/1\.1 \d\d\d )", text)
    out = []
    for part in parts:
        head, mark, body = part.partition("\r\n\r\n")
        if re.search(r"content-encoding: gzip", head, re.I):
            head, body = re.sub(r"\r\nContent-Length: \d+", "", head), "GZIP"
        elif re.search(r"content-type: application/vnd.ipld.car", head, re.I) or " 101 " in head[:16]:
            body = f"{len(body)} bytes"
        out.append(head + mark + body)
    return "".join(out)


# ---- All of it


def crowd(twin):
    """Many that do nothing, that send half a head, or that ask for much and read nothing."""
    kept = []
    for i in range(900):
        stream = twin.connect()
        stream.sendall([b"", b"GET /xrpc/_hea", b"POST /xrpc/com.atproto.repo.uploadBlob HTTP/1.1\r\nHost: a\r\nContent-Length: 900000\r\nAuthorization: Bearer " + twin.token.encode() + b"\r\n\r\nabc",
            b"GET /xrpc/com.atproto.sync.getRepo?did=" + twin.did.encode() + b" HTTP/1.1\r\nHost: a\r\n\r\n" * 1][i % 4])  # fmt: skip
        kept.append(stream)
    begin = time.time()
    twin.call("GET", "_health")
    took = time.time() - begin
    for i, stream in enumerate(kept):
        if i % 3 == 0:
            stream.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
        stream.close()
    return took


def inside(arguments):
    seconds, seed, count = [int(it) for it in arguments[:3]] + [60, 1, 8][len(arguments) :]
    subprocess.run(["ip", "link", "set", "lo", "up"], capture_output=True)
    listener = socket.create_server(("127.0.0.1", 25830), backlog=512)
    threading.Thread(target=outside, args=(listener,), daemon=True).start()
    twins = [Twin("one", 25831, 25830), Twin("other", 25832, 25830)]
    for twin in twins:
        twin.fill()
    before = [(twin.descriptors(), twin.resident()) for twin in twins]
    ends, lock, hashing = time.time() + seconds, threading.Lock(), threading.Lock()
    state = {"next": 0, "wrong": [], "bytes": 0}
    statuses, messages = collections.Counter(), collections.Counter()

    def hold(talk, twin):
        try:
            return talk.hold(twin)
        except OSError as error:
            return f"can't connect: {error}"

    def work():
        while time.time() < ends and len(state["wrong"]) < 40:
            with lock:
                number = state["next"]
                state["next"] += 1
            if len(arguments) > 3:
                number = int(arguments[3])
            talk = Talk(seed, number)
            # Few passwords are hashed at a time, and the rest gets a 503. A build that hashes more slowly gives that more often.
            order = hashing if b"createSession" in talk.raw else contextlib.nullcontext()
            with order:
                shows = [hold(talk, twin) for twin in twins]
            if shows[0] != shows[1]:
                # Again: a race within one build isn't a difference between two. Each may go one way four times out of five, so five of one kind here and five of the other there happen by chance,
                # as they do with junk behind a body: a 400 for it, or nothing more, as the client had gone. So only what stays apart for fifty times is a difference.
                shows = [set(), set()]
                for _ in range(10):
                    with order:
                        for them, twin in zip(shows, twins):
                            them.update(hold(talk, twin) for _ in range(5))
                    if shows[0] & shows[1]:
                        break
                if not shows[0] & shows[1]:
                    with lock:
                        state["wrong"].append(number)
                        one, other = (sorted(them)[0] for them in shows)
                        at = next((i for i, (a, b) in enumerate(zip(one, other)) if a != b), min(len(one), len(other)))
                        print(f"--- {seed}.{number}: {talk.raw[:1500]!r}\n  from byte {at} on of {len(one)} and {len(other)}, each time of 50:", flush=True)
                        print(f"  one:   {one[max(0, at - 200) : at + 400]!r}\n  other: {other[max(0, at - 200) : at + 400]!r}", flush=True)
                shows = ["", ""]
            with lock:
                state["bytes"] += len(talk.raw)
                statuses.update(re.findall(r"HTTP/1\.1 (\d\d\d) ", shows[0]))
                messages.update(it[:60] for it in re.findall(r'"(?:message|error_description)":"([^"]*)', shows[0]))
            if len(arguments) > 3 or not all(twin.is_there() for twin in twins):
                break

    threads = [threading.Thread(target=work) for _ in range(1 if len(arguments) > 3 else count)]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    is_well = not state["wrong"]
    # A thread does more than one in a second, also on a busy machine, and one that dies ends all of it (`died`).
    if len(arguments) <= 3 and state["next"] < count * seconds // 8:
        is_well = False
        print(f"WRONG: that's less than {count} threads do in {seconds} s, so something kept them from it")
    print(f"seed {seed}: {state['next']} conversations of {state['bytes'] // 1024} KiB in {seconds} s, {len(state['wrong'])} answered otherwise; {dict(sorted(statuses.items()))}")
    print("; ".join(f"{count} {message}" for message, count in messages.most_common(25)))
    for twin, (descriptors, resident) in zip(twins, before):
        if not twin.is_there():
            is_well = False
            print(f"{twin.name} is gone, status {twin.process.returncode}: {open(f'/box/{twin.name}.log').read()[-800:]}")
            continue
        most = twin.resident()
        took = crowd(twin)
        # Whoever hasn't sent a whole head has a minute, so those that were closed are waited for and no longer.
        for _ in range(100):
            if twin.descriptors() <= descriptors:
                break
            time.sleep(0.1)
        left = twin.descriptors() - descriptors
        is_well = is_well and left <= 0
        twin.process.send_signal(signal.SIGTERM)
        begin = time.time()
        status = twin.process.wait(30)
        is_well = is_well and status == 0
        print(f"{twin.name}: {resident} MiB before, {most} after, {left} descriptors left; /_health beside 900 others took {took * 1000:.0f} ms; SIGTERM: status {status} after {time.time() - begin:.1f} s")
        if open(f"/box/{twin.name}.log").read().count("\n") > 2:
            print(open(f"/box/{twin.name}.log").read()[-1500:])
    return 0 if is_well else 1


if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] == "--inside":
        sys.exit(inside(sys.argv[2:]))
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    sys.exit(box(sys.argv[1:]))
