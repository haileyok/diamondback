#!/usr/bin/env python3
"""Compares how the reference and we take a request's body that is compressed.

    CONF_NAME=... CONF_PORT=... tools/surface/bodies.py

Needs a pair that conformance/run.sh has started. Each body goes to both, and the statuses, errors and CIDs have to be the same. "known" is an upload that isn't
what its header says, or that is in br: we answer that with a 400 or a 415, which says what is wrong.
"""

import gzip
import json
import os
import sys
import time
import urllib.error
import urllib.request
import zlib

PORT = int(os.environ["CONF_PORT"])
SIDES = [(f"http://127.0.0.1:{PORT}", "a.zz"), (f"http://127.0.0.1:{PORT + 1}", "b.zz")]
RUN = f"{time.time_ns() // 1000 % 10**10:010}"
POST, UPLOAD = "com.atproto.repo.createRecord", "com.atproto.repo.uploadBlob"
JSON = "application/json"


def call(side, method, body, headers):
    base, host = side
    named = {"Host": host, "X-Forwarded-For": "192.0.2.78", "X-Forwarded-Proto": "https"}
    request = urllib.request.Request(f"{base}/xrpc/{method}", body, named | headers)
    try:
        with urllib.request.urlopen(request, timeout=30) as answer:
            return answer.status, json.loads(answer.read() or b"null")
    except urllib.error.HTTPError as error:
        text = error.read()
        return error.code, json.loads(text) if text.startswith(b"{") else text.decode(errors="replace")
    except OSError as error:
        return 0, type(error).__name__


def main():
    accounts = []
    for side in SIDES:
        body = {"handle": f"body{RUN}.{side[1]}", "email": f"body{RUN}@{side[1]}", "password": "password-body"}
        status, account = call(side, "com.atproto.server.createAccount", json.dumps(body).encode(), {"Content-Type": JSON})
        assert status == 200, account
        accounts.append(account)

    different = []

    def compare(name, method, body, coding, kind="image/png", more=None):
        """`body` may depend on the account."""
        shown = []
        for side, account in zip(SIDES, accounts):
            sent = body(account["did"]) if callable(body) else body
            headers = {"Authorization": "Bearer " + account["accessJwt"], "Content-Type": kind} | ({} if coding is None else {"Content-Encoding": coding})
            status, answer = call(side, method, sent, headers | (more or {}))
            if status == 200:
                blob = answer.get("blob")
                answer = (blob["ref"]["$link"], blob["size"], blob["mimeType"]) if blob else sorted(answer)
            shown.append((status, answer))
        is_same = shown[0] == shown[1]
        is_known = method == UPLOAD and shown[0][0] == 500 and shown[1][0] in (400, 415)
        print("same " if is_same else "known" if is_known else "DIFF ", name, shown[0] if is_same else shown)
        if not is_same and not is_known:
            different.append(name)

    def record(length=10):
        value = {"$type": "app.bsky.feed.post", "text": "a", "createdAt": "2026-01-01T00:00:00Z", "more": "x" * length}
        return lambda did: json.dumps({"repo": did, "collection": value["$type"], "record": value}).encode()

    def packed(pack, length=10):
        make = record(length)
        return lambda did: pack(make(did))

    def damaged(at):
        def pack(data):
            out = bytearray(gzip.compress(data))
            out[at] ^= 0xFF
            return out
        return pack

    blob = b"some bytes" * 100
    for name, method, kind, make in (("a record", POST, JSON, lambda pack: packed(pack)), ("a blob", UPLOAD, "image/png", lambda pack: pack(blob))):
        def try_all(what, pack, coding):
            compare(f"{name}, {what}", method, make(pack), coding, kind)

        plain = lambda data: data
        for coding in (None, "", "identity", " identity ", "Identity", "identity, identity"):
            try_all(f"plain as {coding!r}", plain, coding)
        for coding in ("gzip", "GZIP", " gzip ", "x-gzip", "gzip, identity", "identity,gzip", "gzip,"):
            try_all(f"gzip as {coding!r}", gzip.compress, coding)
        try_all("deflate", zlib.compress, "deflate")
        try_all("deflate without zlib's head", lambda data: zlib.compress(data)[2:-4], "deflate")
        try_all("deflate and gzip", lambda data: gzip.compress(zlib.compress(data)), "deflate, gzip")
        try_all("gzip twice", lambda data: gzip.compress(gzip.compress(data)), "gzip, gzip")
        for coding in ("zstd", "compress", "gzip, zstd", "gzip;q=1"):
            try_all(f"unknown {coding!r}", gzip.compress, coding)
        try_all("br", plain, "br")
        try_all("nine times", plain, ",".join(["gzip"] * 9))
        try_all("not gzip at all", plain, "gzip")
        try_all("nothing at all as gzip", lambda data: b"", "gzip")
        try_all("cut short", lambda data: gzip.compress(data)[:-12], "gzip")
        try_all("a trailer cut short", lambda data: gzip.compress(data)[:-2], "gzip")
        try_all("a wrong sum", damaged(-5), "gzip")
        try_all("a wrong length", damaged(-1), "gzip")
        try_all("damaged within", damaged(14), "gzip")
        try_all("two members", lambda data: gzip.compress(data[:9]) + gzip.compress(data[9:]), "gzip")
        try_all("zeros behind it", lambda data: gzip.compress(data) + bytes(20), "gzip")
        try_all("something else behind it", lambda data: gzip.compress(data) + b"more", "gzip")
        try_all("deflate and something behind it", lambda data: zlib.compress(data) + b"more", "deflate")

    limit = json.loads(os.environ.get("BLOB_LIMIT", "5242880"))
    for more in (0, 1, 1 << 20):
        compare(f"a blob that is {more} bytes over the limit once it is unpacked", UPLOAD, gzip.compress(bytes(limit + more)), "gzip")
        compare(f"a record that is {more} bytes over it", POST, packed(gzip.compress, 1_000_000 - len(record(0)("did:plc:" + "a" * 24)) + more), "gzip", JSON)
    # A gigabyte of zeros, which is a megabyte of gzip.
    bomb = zlib.compressobj(9, wbits=31)
    pieces = [bomb.compress(bytes(1 << 20)) for _ in range(1024)] + [bomb.flush()]
    compare("a bomb as a blob", UPLOAD, b"".join(pieces), "gzip")
    compare("a bomb as a record", POST, b"".join(pieces), "gzip", JSON)
    if different:
        sys.exit(f"{len(different)} differ")


main()
