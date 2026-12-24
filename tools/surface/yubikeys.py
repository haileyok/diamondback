#!/usr/bin/env python3
"""YubiKeys with the real program and the real store: what tools/surface/tests can't show, as those have stand-ins for both.

    tools/surface/yubikeys.py PROGRAM [--older OLD]

Somebody registers a key, and signs in with it after a kill, after a restore of the backup, and while Yubico lets everybody wait. Many send one code at the same moment. Then the settings are
gone, and at last the operator takes the key away. OLD is a program from before there were YubiKeys: it runs on the same data in between, and must let nobody in with the password alone.
Yubico is a stand-in here, among all others in tools/rig/crash/wire.py, on loopback. It needs `openssl`. The exit status is 1 if something was wrong, or if there were more or fewer checks than CHECKS.
"""

import argparse
import asyncio
import base64
import collections
import hashlib
import hmac
import html
import json
import os
import pathlib
import random
import re
import secrets
import shutil
import signal
import struct
import subprocess
import sys
import time
import urllib.parse

ROOT = pathlib.Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "tools/rig/crash"), str(ROOT / "tools")]

import paths  # noqa: E402
from server import Server, free_port  # noqa: E402
from wire import Client, World  # noqa: E402

SCRATCH = pathlib.Path(os.environ.get("TMPDIR", paths.WORK / "tmp")) / "yubikeys"
CHECKS, WITH_OLDER = 37, 14
S = "com.atproto.server."
PAGE = "/account/yubikeys"
PLACE = "https://api.yubico.com/wsapi/2.0/verify?"
MODHEX = str.maketrans("0123456789abcdef", "cbdefghijklnrtuv")
BACK = str.maketrans("cbdefghijklnrtuv", "0123456789abcdef")
PASSWORD = "the password of alice"


def aes(key, block, *more):
    return subprocess.run(["openssl", "enc", "-aes-128-ecb", "-nopad", *more, "-K", key.hex()], input=block, stdout=subprocess.PIPE, check=True).stdout


def crc(block):
    crc = 0xFFFF
    for byte in block:
        crc ^= byte
        for _ in range(8):
            crc = crc >> 1 ^ (0x8408 if crc & 1 else 0)
    return crc


class Key:
    """https://developers.yubico.com/OTP/OTPs_Explained.html"""

    def __init__(self):
        self.key, self.public, self.private, self.touches = secrets.token_bytes(16), secrets.token_hex(6), secrets.token_bytes(6), 0

    def touch(self):
        self.touches += 1
        block = self.private + struct.pack("<HHBB", 1, 0, 0, self.touches) + secrets.token_bytes(2)
        block += struct.pack("<H", ~crc(block) & 0xFFFF)
        return (self.public + aes(self.key, block).hex()).translate(MODHEX)


class Cloud(World):
    """All others, and Yubico among them."""

    def __init__(self):
        super().__init__(random.Random(1))
        self.id, self.secret, self.keys, self.seen, self.asked = "87", secrets.token_bytes(20), {}, {}, 0
        # Whether it answers, and whether it calls each code new.
        self.is_there, self.lies = asyncio.Event(), False
        self.is_there.set()

    def new_key(self):
        key = Key()
        self.keys[key.public] = key
        return key

    def sign(self, fields):
        text = "&".join(f"{name}={value}" for name, value in sorted(fields.items()))
        return base64.b64encode(hmac.digest(self.secret, text.encode(), hashlib.sha1)).decode()

    async def leave(self, method, target, body):
        if target.startswith(PLACE):
            await self.is_there.wait()

    def answer(self, method, target, body):
        if not target.startswith(PLACE):
            return super().answer(method, target, body)
        self.asked += 1
        asked = dict(urllib.parse.parse_qsl(target.removeprefix(PLACE)))
        assert asked.pop("h") == self.sign(asked) and asked["id"] == self.id
        said = {"t": "2026-12-23T10:00:00Z0123"} | self.look(asked["otp"], asked["nonce"])
        lines = [f"h={self.sign(said)}"] + [f"{name}={value}" for name, value in said.items()]
        return 200, "\r\n".join([*lines, "", ""]).encode(), ""

    def look(self, otp, nonce):
        plain = otp.translate(BACK)
        key = self.keys.get(plain[:12])
        block = aes(key.key, bytes.fromhex(plain[12:]), "-d") if key else b""
        if not key or crc(block) != 0xF0B8 or block[:6] != key.private:
            return {"status": "BAD_OTP"}
        plugged, _, _, touched = struct.unpack("<HHBB", block[6:12])
        same = {"otp": otp, "nonce": nonce}
        if self.seen.get(key.public, (0, 0)) >= (plugged, touched) and not self.lies:
            return same | {"status": "REPLAYED_OTP"}
        self.seen[key.public] = (plugged, touched)
        return same | {"status": "OK", "timestamp": 1, "sessioncounter": plugged, "sessionuse": touched, "sl": 100}


class YubiKeys:
    def __init__(self, binary, older):
        shutil.rmtree(SCRATCH, ignore_errors=True)
        (SCRATCH / "backup").mkdir(parents=True)
        self.binary, self.older, self.steps, self.bad = binary, older, 0, 0

    def check(self, what, found, expected):
        self.steps += 1
        if found != expected:
            self.bad += 1
            print(f"WRONG  {what}\n         expected {expected!r}\n         found    {found!r}")

    async def begin(self):
        self.world = Cloud()
        self.server = Server(self.binary, SCRATCH, free_port(), await self.world.start())
        # One loop, so that whoever is held up by another one shows.
        self.yubico = {"DIAMONDBACK_YUBICO_ID": self.world.id, "DIAMONDBACK_YUBICO_KEY": base64.b64encode(self.world.secret).decode()}
        self.server.environment |= {"DIAMONDBACK_LOOPS": "1", "DIAMONDBACK_BACKUP_FOLDER": str(SCRATCH / "backup"), "DIAMONDBACK_BACKUP_KEY": secrets.token_hex(32)} | self.yubico
        await self.start()

    async def start(self):
        if await self.server.start() is None:
            sys.exit(f"the server doesn't start: see {self.server.log}")
        self.client = Client(self.server.port, "10.1.0.1")

    async def stop(self, which=signal.SIGTERM):
        self.client.close()
        self.server.signal(which)
        self.check("the process ends", await self.server.end(), -signal.SIGKILL if which == signal.SIGKILL else 0)

    async def sign_in(self, code="", password=PASSWORD, address="10.1.0.1"):
        client = Client(self.server.port, address)
        try:
            return await client.post(S + "createSession", {"identifier": "alice.pds.test", "password": password, "authFactorToken": code})
        finally:
            client.close()

    async def enters(self, what, code, expected, **more):
        answer = await self.sign_in(code, **more)
        self.check(what, (answer.status, "" if answer.status == 200 else answer.json()["error"]), expected if isinstance(expected, tuple) else (expected, ""))
        return answer.json()

    async def form(self, path, **fields):
        head = ["Origin: https://pds.test", "Sec-Fetch-Site: same-origin"]
        answer = await self.client.ask("POST", path, urllib.parse.urlencode(fields).encode(), kind="application/x-www-form-urlencoded", more=head)
        text = html.unescape(answer.body.decode())
        ticket = re.search('name="ticket" value="([^"]+)"', text)
        return answer.status, text, ticket and ticket[1]

    async def go(self):
        needs, used, silent = (401, "AuthFactorTokenRequired"), (400, "InvalidToken"), (503, "SecondFactorUnavailable")
        made = await self.client.post(S + "createAccount", {"handle": "alice.pds.test", "email": "alice@mail.test", "password": PASSWORD})
        self.check("alice signs up", made.status, 200)
        did, old = made.json()["did"], made.json()["refreshJwt"]

        # ---- A key
        key = self.world.new_key()
        page = await self.client.ask("GET", PAGE)
        self.check("the page", (page.status, b"YubiKeys of your account" in page.body, "frame-ancestors 'none'" in page.headers["content-security-policy"]), (200, True, True))
        status, _, ticket = await self.form(PAGE, identifier="alice.pds.test", password=PASSWORD, touch="")
        self.check("the list", (status, ticket is not None), (200, True))
        status, text, ticket = await self.form(PAGE + "/add", ticket=ticket, name="on my keys", touch=key.touch())
        self.check("a key is added", (status, "on my keys" in text), (200, True))
        self.check("the session from before is over", (await self.client.post(S + "refreshSession", token=old)).status, 400)
        await self.stop(signal.SIGKILL)
        await self.start()
        await self.enters("the password alone after a kill", "", needs)
        first = key.touch()
        token = (await self.enters("with a touch", first, 200))["accessJwt"]
        await self.stop(signal.SIGKILL)
        self.world.lies = True
        await self.start()
        await self.enters("the same code after a kill, though Yubico says that it is new", first, used)
        code = key.touch()
        answers = await asyncio.gather(*[self.sign_in(code, address=f"10.1.1.{number}") for number in range(20)])
        self.check("of twenty at once with one code one gets in", collections.Counter((answer.status, answer.status == 200 or answer.json()["error"]) for answer in answers), {(200, True): 1, (400, "InvalidToken"): 19})
        self.world.lies = False

        # ---- Yubico lets everybody wait
        self.world.is_there.clear()
        began = time.monotonic()
        waiting = asyncio.create_task(self.sign_in(key.touch(), address="10.1.0.2"))
        await asyncio.sleep(1)
        slowest = 0
        for _ in range(20):
            asked = time.monotonic()
            self.check("others go on", (await self.client.get(S + "getSession", token)).status, 200) if _ == 0 else await self.client.get(S + "getSession", token)
            slowest = max(slowest, time.monotonic() - asked)
        self.check("nobody else waits, and it does", (slowest < 0.5, waiting.done()), (True, False))
        answer = await waiting
        self.check("no answer", ((answer.status, answer.json()["error"]), 5 < time.monotonic() - began < 10), (silent, True))
        self.world.is_there.set()
        await self.enters("then a new touch", key.touch(), 200)
        self.check("no code is in the log, nor the key to Yubico", [one in self.server.log.read_text() for one in (first, code, key.public.translate(MODHEX), self.yubico["DIAMONDBACK_YUBICO_KEY"])], [False] * 4)

        # ---- A new password
        await self.client.post(S + "requestPasswordReset", {"email": "alice@mail.test"})
        other = "another password"
        reset = await self.client.post(S + "resetPassword", {"token": self.world.resets["alice@mail.test"], "password": other})
        self.check("a new password by mail", reset.status, 200)
        await self.enters("it isn't enough", "", needs, password=other)
        await self.enters("with a touch", key.touch(), 200, password=other)

        if self.older:
            await self.with_older(key, other, needs)

        # ---- The backup in another place
        for _ in range(3000):
            state = (await self.client.ask("GET", "/operator/backup", token=self.server.admin)).json()["backups"][0]
            if state["state"] == "well" and state["bytesAtRisk"] == 0:
                break
            await asyncio.sleep(0.01)
        self.check("the backup is whole", (state["state"], state["bytesAtRisk"]), ("well", 0))
        await self.stop()
        words = {name: value for name, value in self.server.environment.items() if name.endswith(("ROTATION_KEY", "SESSION_SECRET", "ADMIN_PASSWORD", "BACKUP_FOLDER", "BACKUP_KEY"))}
        restored = subprocess.run([self.binary, "restore", "--no-wait", str(SCRATCH / "restored")], env=words, capture_output=True, text=True, timeout=60)
        self.check("the backup is restored", 0 if restored.returncode == 0 else restored.stdout + restored.stderr, 0)
        (SCRATCH / "data").rename(SCRATCH / "lost")
        (SCRATCH / "restored").rename(SCRATCH / "data")
        await self.start()
        await self.enters("the password alone", "", needs, password=other)
        await self.enters("with a touch", key.touch(), 200, password=other)

        # ---- Without the settings
        await self.stop()
        for name in self.yubico:
            del self.server.environment[name]
        asked = self.world.asked
        await self.start()
        self.check("the log says so", "ACCOUNTS HERE HAVE YUBIKEYS" in self.server.log.read_text(), True)
        for code in ("", key.touch()):
            await self.enters("nobody gets in", code, silent, password=other)
        self.check("nobody asks Yubico", self.world.asked, asked)
        listed = await self.client.ask("GET", "/operator/yubikeys", token=self.server.admin)
        self.check("the operator sees whose they are", [(one["did"], len(one["keys"])) for one in listed.json()["accounts"]], [(did, 1)])
        self.check("nobody else does", (await self.client.ask("GET", "/operator/yubikeys")).status, 401)
        removed = await self.client.ask("POST", "/operator/yubikeys/remove", {"account": "alice.pds.test"}, self.server.admin)
        self.check("the operator takes it away", (removed.status, removed.json()), (200, {"did": did, "left": 0}))
        self.check("which the log says", f"the operator removes all YubiKeys of {did}" in self.server.log.read_text(), True)
        await self.enters("the password alone", "", 200, password=other)
        await self.stop()
        await self.start()
        await self.enters("and after a restart", "", 200, password=other)
        await self.stop()

    async def with_older(self, key, password, needs):
        """docs/DOCKER.md, "YubiKeys", says what a way back does."""
        refused = (401, "AuthenticationRequired")
        await self.stop()
        self.server.binary = self.older
        self.check("it doesn't start with settings that it doesn't know", await self.server.start(), None)
        self.check("and says which", "DIAMONDBACK_YUBICO_" in self.server.log.read_text().splitlines()[-1], True)
        for name in self.yubico:
            del self.server.environment[name]
        await self.start()
        await self.enters("the older one lets nobody in by the password", "", refused, password=password)
        await self.enters("nor with a touch", key.touch(), refused, password=password)
        # Its new passwords know nothing of keys.
        set_ = await self.client.post("com.atproto.admin.updateAccountPassword", {"did": self.did(), "password": password}, self.server.admin)
        self.check("the operator gives a new password there", set_.status, 200)
        session = await self.enters("which is enough there", "", 200, password=password)
        made = await self.client.post(S + "createAppPassword", {"name": "from there"}, session["accessJwt"])
        self.check("an app password from there", made.status, 200)
        await self.stop()
        self.server.binary = self.binary
        self.server.environment |= self.yubico
        # What the password alone began there ends before anybody is served, and a kill right after that doesn't bring it back.
        ended = "got a new password from an older program"
        for nth in ("first", "second"):
            await self.start()
            went_on = await self.client.post(S + "refreshSession", token=session["refreshJwt"])
            by_app = await self.sign_in(password=made.json()["password"])
            self.check(f"the {nth} start: neither the session nor the app password goes on, and the log says it once", (went_on.status, by_app.status, self.server.log.read_text().count(ended)), (400, 401, 1))
            if nth == "first":
                await self.stop(signal.SIGKILL)
        await self.enters("and here it needs a touch again", "", needs, password=password)
        await self.enters("as before", key.touch(), 200, password=password)

    def did(self):
        return next(iter(self.world.operations))


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("program", type=pathlib.Path)
    parser.add_argument("--older", type=pathlib.Path)
    arguments = parser.parse_args()
    run = YubiKeys(arguments.program.resolve(), arguments.older and arguments.older.resolve())
    await run.begin()
    try:
        await run.go()
    finally:
        run.server.signal(signal.SIGKILL)
    wanted = CHECKS + (WITH_OLDER if arguments.older else 0)
    print(f"{run.steps} checks of {wanted}, {run.bad} wrong")
    sys.exit(1 if run.bad or run.steps != wanted else 0)


if __name__ == "__main__":
    asyncio.run(main())
