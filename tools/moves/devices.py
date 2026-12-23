"""An authenticator app and a YubiKey, and how somebody adds them on the account page of a cocoon server. There they take the place of the codes from mails."""

import base64
import hashlib
import hmac
import html
import http.cookies
import re
import secrets
import struct
import subprocess
import time
import urllib.parse

MODHEX = str.maketrans("0123456789abcdef", "cbdefghijklnrtuv")


class Page:
    """The account page in a browser, signed in with the password alone."""

    def __init__(self, person):
        self.person, self.cookies = person, {}
        self.post("/account/signin", username=person.did, password=person.password)
        if "Sign out" not in self.get("/account"):
            raise RuntimeError("the account page doesn't let them in")

    def ask(self, method, path, body=None):
        server = self.person.server
        headers = {"Origin": server.url, "Cookie": "; ".join(f"{name}={value}" for name, value in self.cookies.items())}
        if body is not None:
            headers["Content-Type"] = "application/x-www-form-urlencoded"
        answer = server.ask(method, path, body, headers)
        for line in answer.headers.get_all("Set-Cookie") or []:
            self.cookies |= {name: one.value for name, one in http.cookies.SimpleCookie(line).items()}
        if answer.status == 303:
            return self.ask("GET", urllib.parse.urljoin(path, answer.headers["Location"]))
        return answer.body.decode()

    def get(self, path):
        return self.ask("GET", path)

    def post(self, path, **fields):
        return self.ask("POST", path, urllib.parse.urlencode(fields))

    def fill_in(self, path, **fields):
        """The form of this page, with what it has in it already. `fields` may be made from that."""
        hidden = {}
        for tag in re.findall(r"<input[^>]*type=\"hidden\"[^>]*>", self.get(path)):
            hidden[re.search(r'name="([^"]*)"', tag)[1]] = html.unescape(re.search(r'value="([^"]*)"', tag)[1])
        hidden.pop("next", None)
        return self.post(path, **hidden | {name: value(hidden) if callable(value) else value for name, value in fields.items()})

    def backup_codes(self, said):
        """Those that the page shows once, after the first device."""
        codes = re.findall(r"\b[a-zA-Z0-9]{5}-[a-zA-Z0-9]{5}\b", html.unescape(re.sub(r"<style.*?</style>|<[^>]+>", " ", said, flags=re.DOTALL)))
        if len(codes) != 10:
            raise RuntimeError(f"no backup codes: {html.unescape(re.sub(r'<[^>]+>', ' ', said))[-600:]}")
        return codes


class App:
    """An authenticator app (RFC 6238), which shows another code every 30 seconds. Each is good for one time."""

    def __init__(self, person):
        page, self.last = Page(person), 0

        def first(shown):
            self.secret = base64.b32decode(shown["secret"])
            return self()

        self.backup = page.backup_codes(page.fill_in("/account/2fa/totp", code=first, password=person.password, name="my phone"))

    def __call__(self):
        # The server takes one that comes half a minute early.
        self.last = max(self.last + 1, int(time.time()) // 30)
        time.sleep(max(0, (self.last - 1) * 30 + 1 - time.time()))
        digest = hmac.digest(self.secret, struct.pack(">Q", self.last), hashlib.sha1)
        start = digest[-1] & 15
        return f"{(int.from_bytes(digest[start : start + 4]) & 0x7FFFFFFF) % 1_000_000:06}"


class YubiKey:
    """A key with a secret of the owner's own (https://developers.yubico.com/OTP/OTPs_Explained.html). One as it comes from the shop would have the server ask Yubico."""

    def __init__(self, person):
        self.key, self.public, self.private, self.touches = secrets.token_bytes(16), secrets.token_hex(6), secrets.token_bytes(6), 0
        page = Page(person)
        self.backup = page.backup_codes(page.fill_in("/account/2fa/yubikey", aes_key=self.key.hex(), otp=self(), password=person.password, name="my key"))

    def __call__(self):
        self.touches += 1
        block = self.private + struct.pack("<HHBB", 1, 0, 0, self.touches) + secrets.token_bytes(2)
        crc = 0xFFFF
        for byte in block:
            crc ^= byte
            for _ in range(8):
                crc = crc >> 1 ^ (0x8408 if crc & 1 else 0)
        block += struct.pack("<H", ~crc & 0xFFFF)
        sealed = subprocess.run(["openssl", "enc", "-aes-128-ecb", "-nopad", "-K", self.key.hex()], input=block, stdout=subprocess.PIPE, check=True).stdout
        return (self.public + sealed.hex()).translate(MODHEX)


class Paper:
    """The backup codes, one after the other."""

    def __init__(self, person):
        self.codes = App(person).backup

    def __call__(self):
        return self.codes.pop()
