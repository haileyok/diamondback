#!/usr/bin/env python3
"""YubiCloud's place in the rehearsal: yubico.py PORT ID SECRET(base64) FILE. FILE has a key in each line, as `public private aes` in hex, and grows. Each request is written down on standard output."""

import base64
import hashlib
import hmac
import http.server
import pathlib
import struct
import subprocess
import sys
import urllib.parse

BACK = str.maketrans("cbdefghijklnrtuv", "0123456789abcdef")
port, id_, secret, file = int(sys.argv[1]), sys.argv[2], base64.b64decode(sys.argv[3]), pathlib.Path(sys.argv[4])
seen = {}


def sign(fields):
    return base64.b64encode(hmac.digest(secret, "&".join(f"{name}={value}" for name, value in sorted(fields.items())).encode(), hashlib.sha1)).decode()


def look(asked):
    keys = {public: (private, aes) for public, private, aes in (line.split() for line in file.read_text().splitlines())}
    plain = asked["otp"].translate(BACK)
    if plain[:12] not in keys:
        return {"status": "BAD_OTP"}
    private, aes = keys[plain[:12]]
    block = subprocess.run(["openssl", "enc", "-d", "-aes-128-ecb", "-nopad", "-K", aes], input=bytes.fromhex(plain[12:]), stdout=subprocess.PIPE, check=True).stdout
    if block[:6].hex() != private:
        return {"status": "BAD_OTP"}
    plugged, _, _, touched = struct.unpack("<HHBB", block[6:12])
    same = {"otp": asked["otp"], "nonce": asked["nonce"]}
    if seen.get(plain[:12], (0, 0)) >= (plugged, touched):
        return same | {"status": "REPLAYED_OTP"}
    seen[plain[:12]] = (plugged, touched)
    return same | {"status": "OK", "timestamp": 1, "sessioncounter": plugged, "sessionuse": touched, "sl": 100}


class Yubico(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        path, _, query = self.path.partition("?")
        asked = dict(urllib.parse.parse_qsl(query))
        h = asked.pop("h", None)
        if path != "/wsapi/2.0/verify" or asked.get("id") != id_ or h != sign(asked):
            said = {"status": "BAD_SIGNATURE"}
        else:
            said = {"t": "2026-12-23T10:00:00Z0123"} | look(asked)
        print(path, said["status"], flush=True)
        body = "".join(f"{name}={value}\r\n" for name, value in ({"h": sign(said)} | said).items()).encode() + b"\r\n"
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


http.server.ThreadingHTTPServer(("127.0.0.1", port), Yubico).serve_forever()
