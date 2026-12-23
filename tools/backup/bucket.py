#!/usr/bin/env python3
"""A bucket as S3 has them, on loopback, which can fail, stall, answer late and lose connections. It checks signatures with botocore, so not with our own code.

    tools/backup/bucket.py --port 9000 [--folder FOLDER] [--fail P] [--stall P] [--late P] [--lose P] [--plain | --refuse-conditions] [--skew SECONDS] [--slow things/:2] [--held claims/:9]
                           [--hushed claims/:8:2]

It has one bucket, whatever its name is, and the key `key` with the secret `secret`. Without --folder it keeps all in memory. P is a part of the requests:

  --fail     500 or 503, and half of those that write have done it all the same
  --stall    nothing comes, for as long as the client waits
  --late     the answer comes after up to 3 s
  --slow     whatever is written below this name, behind the server's prefix, is there only after up to so many seconds
  --held     the first object that is written below this name is there only after so many seconds, each time that it is sent. The client doesn't wait for so long, but it was there to its end
  --hushed   what is written below this name is there at once, and for the first so many of them the answer takes so many seconds
  --lose     the connection ends: before the request is read, before the answer, or in the middle of it, when it has been done
  --wild     what was asked for is done, and the answer is one that no bucket gives: empty, cut, far too long, not HTTP at all, with dates, sizes, names and numbers that nobody would write. It never says that
             something is written or gone if that isn't so, and leaves no name out of a list, as nobody could find that out

GET /_/names?prefix=.. has the names of all objects, GET /_/counts has how often what was asked, and POST /_/faults with a JSON object changes the faults. These need no signature.
"""

import argparse
import collections
import datetime
import hashlib
import json
import pathlib
import random
import re
import select
import socket
import socketserver
import threading
import time
import unittest.mock
import urllib.parse
from email.utils import formatdate
from http.server import BaseHTTPRequestHandler
from xml.sax.saxutils import escape

FAULTS = ("fail", "stall", "late", "lose", "wild")
DATES = ["Fri, 31 Dec 9999 23:59:59 GMT", "Thu, 01 Jan 1970 00:00:00 GMT", "Tue, 99 Feb 2026 99:99:99 GMT", "Thu, 01 Jan 0000 00:00:00 GMT", "", "yesterday", "\xff" * 29]


def client(url, keys):
    """Amazon's own library, for a bucket whose URL has its name in the path. `keys` is ACCESS_KEY:SECRET_KEY:REGION."""
    import botocore.config
    import botocore.session

    access, secret, region = keys.split(":")
    server, _, bucket = url.rpartition("/")
    config = botocore.config.Config(s3={"addressing_style": "path"}, request_checksum_calculation="when_required", response_checksum_validation="when_required")
    return botocore.session.Session().create_client("s3", region_name=region, endpoint_url=server, aws_access_key_id=access, aws_secret_access_key=secret, config=config), bucket


def names(url, keys, prefix):
    """All that begin like this."""
    s3, bucket = client(url, keys)
    return [one["Key"] for page in s3.get_paginator("list_objects_v2").paginate(Bucket=bucket, Prefix=prefix) for one in page.get("Contents", [])]


def empty(url, keys, prefix):
    """Removes them."""
    s3, bucket = client(url, keys)
    for name in names(url, keys, prefix):
        s3.delete_object(Bucket=bucket, Key=name)


class Bucket:
    def __init__(self, folder=None):
        self.folder, self.lock = folder and pathlib.Path(folder), threading.Lock()
        # Of each: its bytes, unless there is a folder, how many there are, their digest, and when they came.
        self.objects = {}
        if self.folder:
            for path in self.folder.rglob("*"):
                if path.is_file():
                    bytes_ = path.read_bytes()
                    self.objects[str(path.relative_to(self.folder))] = (None, len(bytes_), hashlib.md5(bytes_).hexdigest(), path.stat().st_mtime)

    def put(self, name, bytes_, is_new):
        with self.lock:
            if is_new and name in self.objects:
                return False
            if self.folder:
                path = self.folder / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(bytes_)
            self.objects[name] = (None if self.folder else bytes_, len(bytes_), hashlib.md5(bytes_).hexdigest(), time.time())
            return True

    def get(self, name):
        with self.lock:
            it = self.objects.get(name)
            return it and (it[0] if it[0] is not None else (self.folder / name).read_bytes())

    def delete(self, name):
        with self.lock:
            if self.objects.pop(name, None) and self.folder:
                (self.folder / name).unlink()


class Lost(Exception):
    pass


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    timeout = 120

    def log_message(self, *_):
        pass

    def answer(self, status, body=b"", kind="application/xml", more=()):
        self.server.counts[f"{self.command} {status}"] += 1
        if self.lose == "half":
            body = body or b"x" * 50
        self.send_response(status)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Content-Type", kind)
        self.send_header("Date", formatdate(time.time() + self.server.args.skew, usegmt=True))
        for name, value in more:
            self.send_header(name, value)
        self.end_headers()
        if self.command != "HEAD":
            if self.lose == "half":
                self.wfile.write(body[: len(body) // 2])
                raise Lost
            self.wfile.write(body)

    def refuse(self, status, code, message=""):
        self.answer(status, f"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Error><Code>{code}</Code><Message>{escape(message)}</Message></Error>".encode())

    def do(self):
        self.lose = None
        try:
            self.one()
        except Lost:
            self.server.counts["lost"] += 1
            self.close_connection = True
            self.connection.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, b"\1\0\0\0\0\0\0\0")
        except (BrokenPipeError, ConnectionResetError, TimeoutError):
            self.close_connection = True

    do_GET = do_PUT = do_DELETE = do_HEAD = do_POST = do

    def one(self):
        server, dice = self.server, random
        url = urllib.parse.urlsplit(self.path)
        length = int(self.headers.get("Content-Length") or 0)
        if url.path.startswith("/_/"):
            return self.own(url, self.rfile.read(length))
        chance = dice.random()
        kind = None
        for name in FAULTS:
            if chance < server.faults[name]:
                kind = name
                break
            chance -= server.faults[name]
        if kind == "lose":
            self.lose = dice.choice(["before", "after", "half"])
        if self.lose == "before":
            self.rfile.read(dice.randrange(length + 1))
            raise Lost
        body = self.rfile.read(length)
        if len(body) < length:
            raise Lost
        if why := self.is_wrong(url, body):
            return self.refuse(*why)
        if kind == "fail" and dice.random() < 0.5:
            server.counts["failed"] += 1
            return self.refuse(*dice.choice([(500, "InternalError"), (503, "SlowDown"), (503, "ServiceUnavailable")]))
        name, _, seconds = server.args.slow.partition(":")
        if name and self.command == "PUT" and f"/{name}" in url.path:
            time.sleep(dice.random() * float(seconds))
            # A client that has gone meanwhile would have sent only a part, and of a part nothing is written.
            if select.select([self.connection], [], [], 0)[0] and not self.connection.recv(1, socket.MSG_PEEK):
                raise Lost
        name, _, seconds = server.args.held.partition(":")
        if name and self.command == "PUT" and f"/{name}" in url.path:
            with server.bucket.lock:
                server.held = server.held or url.path
            if server.held == url.path:
                time.sleep(float(seconds))
        act = self.act(url, body)
        name, _, rest = server.args.hushed.partition(":")
        if name and self.command == "PUT" and f"/{name}" in url.path:
            seconds, _, count = rest.partition(":")
            server.counts["hushed"] += 1
            if server.counts["hushed"] <= int(count):
                time.sleep(float(seconds))
        if kind == "stall":
            server.counts["stalled"] += 1
            time.sleep(server.args.stall_seconds)
            raise Lost
        if kind == "late":
            server.counts["late"] += 1
            time.sleep(dice.random() * server.args.late_seconds)
        if kind == "fail":
            server.counts["failed"] += 1
            return self.refuse(500, "InternalError")
        if self.lose == "after":
            raise Lost
        if kind == "wild":
            server.counts["wild"] += 1
            return self.answer_wildly(*act)
        self.answer(*act)

    def answer_wildly(self, status, body=b"", *_):
        dice = random.Random()
        is_list = body.startswith(b"<?xml") and b"<ListBucketResult" in body
        what = dice.choice(["empty", "cut", "long", "status", "date", "heads", "raw", "chunks"] + ["list"] * 5 * is_list)
        date, more = formatdate(usegmt=True), []
        if what == "empty":
            # An empty list would leave names out.
            body = b""
        elif what == "cut":
            body = body[: dice.randrange(len(body) + 1)]
        elif what == "long":
            body = dice.choice([body + b" " * dice.randrange(1, 9 << 20), dice.randbytes(dice.randrange(1, 60 << 20)), b"<Contents>" * 500_000])
        elif what == "status":
            status = dice.choice([100, 101, 199, 301, 304, 400, 403, 404, 409, 418, 500, 507, 599, 999, 0, 65536, "abc", -1])
        elif what == "date":
            date = dice.choice(DATES)
        elif what == "heads":
            more = dice.choice([[("x-many", "y")] * 5000, [("x-long", "y" * 100_000)], [("Content-Length", "18446744073709551616")], [("Content-Length", "-1")], [("Transfer-Encoding", "chunked")], [("", "")], [("Egress-Error", "x" * 5000)]])
        elif what == "list":
            body = self.strange_list(dice, body.decode()).encode("utf-8", "replace")
        self.close_connection = True
        if what == "raw":
            return self.wfile.write(dice.choice([b"", b"\0" * 5000, dice.randbytes(100_000), b"HTTP/1.1 200\r\n\r\n", b"HTTP/1.1 " * 20_000, b"HTTP/1.1 100 Continue\r\n\r\n" * 20_000]))
        head = [f"HTTP/1.1 {status} OK", f"Date: {date}"] + ([f"Content-Length: {len(body)}"] if what != "heads" and what != "chunks" else []) + (["Transfer-Encoding: chunked"] if what == "chunks" else [])
        head += [f"{name}: {value}" for name, value in more]
        self.wfile.write("\r\n".join(head).encode("latin-1", "replace") + b"\r\n\r\n")
        if what == "chunks":
            size = dice.choice([b"ffffffffffffffff", b"%x" % (len(body) + 5), b"-1", b"", b"zz", b"0" * 5000 + b"5"])
            self.wfile.write(size + b"\r\n")
        self.wfile.write(body)

    @staticmethod
    def strange_list(dice, text):
        """The same names, and more that aren't there, or things of them that can't be."""
        front, _, rest = text.partition("<IsTruncated>")
        prefix = front.partition("<Prefix>")[2].partition("</Prefix>")[0]
        kind = dice.choice(["sizes", "lengths", "times", "names", "order", "lacks", "endless", "cut"])
        if kind == "lengths":
            return re.sub(r"<Size>\d+", lambda _: f"<Size>{dice.choice([0, 1, 51, 2**63, 2**64 - 1])}", text)
        if kind == "sizes":
            return text.replace("<Size>", "<Size>" + dice.choice(["-", "9999999999999999999", "x", " "]))
        if kind == "times":
            return text.replace("<LastModified>20", "<LastModified>" + dice.choice(["99", "00", "", "-20", "é"]))
        if kind == "names":
            # Below the prefix, behind all others, and mostly of the right form.
            forms = {"log": (16, 16, 12, 12), "index": (16, 16, 16, 8, 8), "lists": (16, 16, 12, 8, 8), "things": (8, 8), "claims": (8, 16)}
            form = next((form for name, form in forms.items() if f"{name}/" in prefix), (8,))
            front_of = {"things/": "ab/" + "cd" * 15 + "-", "log/": "00000001/", "index/": "00000001/", "lists/": "ffffffff/"}
            more = next((more for name, more in front_of.items() if prefix.endswith(name)), "")
            its = [prefix + more + "-".join(dice.choice(["f" * 20, "f" * 19 + "e", "0" * 20, "0" * 19 + "1", "0" * 19 + "2", dice.randbytes(10).hex(), "x" * 20])[-dice.choice([long] * 9 + [7]) :] for long in form) for _ in range(40)]
            last = text.rpartition("<Key>")[2].partition("</Key>")[0] if "<Key>" in text else ""
            its = sorted({name for name in its if name > last})
            more = "".join(f"<Contents><Key>{name}</Key><LastModified>{dice.choice(['2026', '1970', '9999'])}-01-01T00:00:00.000Z</LastModified><Size>{dice.choice([0, 1, 100, 2**63, 2**64 - 1])}</Size></Contents>" for name in its)
            at = front.rfind("</Contents>") + len("</Contents>") if "<Contents>" in front else front.find("</MaxKeys>") + len("</MaxKeys>")
            return front[:at] + more + front[at:] + "<IsTruncated>" + rest
        if kind == "order":
            return text.replace("<Contents>", "<Contents><Key>~</Key></Contents><Contents>", 1)
        if kind == "lacks":
            return text.replace("<Key>", "<Kex>", 1) if "<Key>" in text else text.replace("ListBucketResult", "Error")
        if kind == "endless":
            return text.replace("<IsTruncated>false", "<IsTruncated>true")
        return text[: dice.randrange(len(text))] if dice.random() < 0.5 else text + "<Contents>" * 1000

    def is_wrong(self, url, body):
        """Whether the signature isn't the one that Amazon's library makes for this request with our key."""
        import botocore.auth
        from botocore.awsrequest import AWSRequest
        from botocore.credentials import Credentials

        given = self.headers.get("Authorization", "")
        try:
            its = dict(part.strip().split("=", 1) for part in given.removeprefix("AWS4-HMAC-SHA256 ").split(","))
            access_key, _, region, service, _ = its["Credential"].split("/")
            when = datetime.datetime.strptime(self.headers["X-Amz-Date"], "%Y%m%dT%H%M%SZ").replace(tzinfo=datetime.timezone.utc)
        except (KeyError, ValueError, TypeError):
            return 403, "AccessDenied", "no signature"
        if abs(when.timestamp() - time.time() - self.server.args.skew) > 900:
            return 403, "RequestTimeTooSkewed", "The difference between the request time and the current time is too large."
        if access_key != "key":
            return 403, "InvalidAccessKeyId", ""
        if self.headers.get("X-Amz-Content-SHA256") != hashlib.sha256(body).hexdigest():
            return 400, "XAmzContentSHA256Mismatch", ""
        scheme, host = url.scheme or "http", url.netloc or self.headers["Host"]
        target = f"{scheme}://{host}{url.path or '/'}" + (f"?{url.query}" if url.query else "")
        request = AWSRequest(method=self.command, url=target, data=body)
        with self.server.clock, unittest.mock.patch("botocore.auth.get_current_datetime", lambda remove_tzinfo=True: when.replace(tzinfo=None) if remove_tzinfo else when):
            botocore.auth.S3SigV4Auth(Credentials("key", "secret"), service, region).add_auth(request)
        if request.headers["Authorization"].rsplit("Signature=", 1)[1] != its["Signature"]:
            return 403, "SignatureDoesNotMatch", "The request signature we calculated does not match the signature you provided."

    def act(self, url, body):
        """Does what is asked for, and gives the answer."""
        bucket = self.server.bucket
        name = url.path.lstrip("/").partition("/")[2]
        if not name:
            return self.list(urllib.parse.parse_qs(url.query))
        if self.command == "PUT":
            condition = self.headers.get("If-None-Match")
            if condition and self.server.args.refuse_conditions:
                return 501, b"<Error><Code>NotImplemented</Code></Error>"
            if not bucket.put(name, body, condition == "*" and not self.server.args.plain):
                return 412, b"<Error><Code>PreconditionFailed</Code></Error>"
            return 200, b"", "application/xml", [("ETag", f'"{hashlib.md5(body).hexdigest()}"')]
        if self.command == "DELETE":
            if self.server.args.no_deletes:
                return 403, b"<Error><Code>AccessDenied</Code></Error>"
            bucket.delete(name)
            return 204, b""
        there = bucket.get(name)
        if there is None:
            return 404, b"<Error><Code>NoSuchKey</Code></Error>"
        return 200, there, "binary/octet-stream"

    def list(self, query):
        prefix, after = query.get("prefix", [""])[0], query.get("start-after", [""])[0]
        self.server.counts["lists of one thing"] += "things/" in prefix and prefix.endswith("-")
        most = min(int(query.get("max-keys", ["1000"])[0]), 1000)
        with self.server.bucket.lock:
            found = sorted(name for name in self.server.bucket.objects if name.startswith(prefix) and name > after)
            items = [(name, *self.server.bucket.objects[name][1:]) for name in found[:most]]
        text = "".join(
            f"<Contents><Key>{escape(name)}</Key><LastModified>{datetime.datetime.fromtimestamp(time_ + self.server.args.skew, datetime.timezone.utc):%Y-%m-%dT%H:%M:%S.000Z}</LastModified>"
            f"<ETag>&quot;{digest}&quot;</ETag><Size>{size}</Size><StorageClass>STANDARD</StorageClass></Contents>"
            for name, size, digest, time_ in items
        )
        is_cut = "true" if len(found) > most else "false"
        return 200, f'<?xml version="1.0" encoding="UTF-8"?>\n<ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><Name>bucket</Name><Prefix>{escape(prefix)}</Prefix><KeyCount>{len(items)}</KeyCount><MaxKeys>{most}</MaxKeys><IsTruncated>{is_cut}</IsTruncated>{text}</ListBucketResult>'.encode()

    def own(self, url, body):
        server = self.server
        if url.path == "/_/names":
            prefix = urllib.parse.parse_qs(url.query).get("prefix", [""])[0]
            with server.bucket.lock:
                answer = sorted(name for name in server.bucket.objects if name.startswith(prefix))
        elif url.path == "/_/counts":
            answer = dict(server.counts) | {"objects": len(server.bucket.objects), "bytes": sum(it[1] for it in server.bucket.objects.values())}
        else:
            server.faults.update(json.loads(body))
            answer = server.faults
        text = json.dumps(answer).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(text)))
        self.end_headers()
        self.wfile.write(text)


class Server(socketserver.ThreadingMixIn, socketserver.TCPServer):
    allow_reuse_address = daemon_threads = True
    request_queue_size = 256


class OnASocket(Server):
    address_family = socket.AF_UNIX
    allow_reuse_address = False


def serve(args):
    server = OnASocket(args.unix, Handler) if args.unix else Server(("127.0.0.1", args.port), Handler)
    server.args, server.bucket, server.counts, server.clock = args, Bucket(args.folder), collections.Counter(), threading.Lock()
    server.held = None
    server.faults = {name: getattr(args, name) for name in FAULTS}
    return server


def arguments():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--port", type=int, default=9000)
    parser.add_argument("--unix", help="a path for a socket, in the place of the port")
    parser.add_argument("--folder")
    for name in FAULTS:
        parser.add_argument(f"--{name}", type=float, default=0)
    parser.add_argument("--late-seconds", type=float, default=3, help="how long an answer takes at the most that comes late. Our server waits for three at first, and by then what it has sent is there")
    parser.add_argument("--slow", default="", help="NAME:SECONDS")
    parser.add_argument("--held", default="", help="NAME:SECONDS")
    parser.add_argument("--hushed", default="", help="NAME:SECONDS:COUNT")
    parser.add_argument("--stall-seconds", type=float, default=400)
    parser.add_argument("--plain", action="store_true", help="passes over If-None-Match without a word")
    parser.add_argument("--refuse-conditions", action="store_true", help="answers 501 to it")
    parser.add_argument("--no-deletes", action="store_true", help="nobody may delete")
    parser.add_argument("--skew", type=float, default=0, help="how far its clock is ahead")
    return parser


if __name__ == "__main__":
    serve(arguments().parse_args()).serve_forever()
