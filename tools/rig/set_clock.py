#!/usr/bin/env python3
"""Somebody sets the clock of the machine, back or forwards, while the server runs. What waits, counts or is remembered inside the server has to go by the time that passes.

    tools/rig/build.py --real store build
    tools/rig/set_clock.py [--binary PATH]

- Limits: whoever has to wait for some minutes waits no longer because the clock was an hour ahead and is set right. And a limit isn't over because the clock was set forwards.
- Revs: somebody wrote while the clock was a day ahead. Whoever writes after that gets a rev and a key of today.
- The log says that the clock was set, and by how much.
- Two starts, by a clock that is ten days behind and by one that is right again. An upload from a minute before still has its file when its post comes, and a credential that was revoked stays that.
  The same for an upload that came while the clock was behind.

For rustc's program only, as a library that is loaded before it moves the clock (crash/ahead.c). The rows of a clock that was ahead have tests of their own in tools/surface/tests. It
takes a minute and Python's cryptography, and the exit status is 1 if something was wrong.
"""

import argparse
import asyncio
import base64
import json
import pathlib
import signal
import struct
import subprocess
import sys
import time

from ends import HERE, RIG, Site
from fill import NOTE, set_ahead

from accounts import Account, Session  # noqa: E402
from cryptography.hazmat.primitives import hashes, serialization  # noqa: E402
from cryptography.hazmat.primitives.asymmetric import ec, utils  # noqa: E402

LETTERS = "234567abcdefghijklmnopqrstuvwxyz"
BASE58 = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
SPACE = "com.atproto.space."


def set_clock(file, seconds):
    """By so many seconds from the right time, and nothing passes by that."""
    with open(file, "r+b") as inside:
        inside.seek(8)
        inside.write(struct.pack("q", seconds))


def seconds_of(tid):
    number = 0
    for letter in tid:
        number = number * 32 + LETTERS.index(letter)
    return (number >> 10) / 1e6


class Reader:
    """Who reads a space with a credential, and signs each request."""

    def __init__(self):
        self.key = ec.generate_private_key(ec.SECP256R1())
        self.credential = None

    def did_key(self):
        point = self.key.public_key().public_bytes(serialization.Encoding.X962, serialization.PublicFormat.CompressedPoint)
        number, text = int.from_bytes(b"\x80\x24" + point), ""
        while number:
            number, digit = divmod(number, 58)
            text = BASE58[digit] + text
        return f"did:key:z{text}"

    async def read(self, client, space, repo):
        """The status of an answer that has a writer's records, and its error."""
        authorization, params = f"Atproto-Space-Credential {self.credential}", '("authorization" "atproto-space-audience");tag="atproto-space-credential"'
        base = f'"authorization": {authorization}\n"atproto-space-audience": {repo}\n"@signature-params": {params}'
        r, s = utils.decode_dss_signature(self.key.sign(base.encode(), ec.ECDSA(hashes.SHA256())))
        # The smaller one of the two that are right.
        order = 0xFFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551
        signature = base64.b64encode(r.to_bytes(32) + min(s, order - s).to_bytes(32)).decode()
        headers = [f"Authorization: {authorization}", f"Atproto-Space-Audience: {repo}", f"Signature-Input: sig={params}", f"Signature: sig=:{signature}:"]
        answer = await client.ask("GET", f"/xrpc/{SPACE}listRecords?space={space}&repo={repo}", more=headers)
        return answer.status, "" if answer.status == 200 else answer.error.split(":")[0]


async def starts(binary, check):
    """What two starts make of rows that are right, the first by a clock that is ten days behind."""
    site = Site("set-clock-starts", binary)
    ahead, library = site.folder / "ahead", site.folder / "ahead.so"
    set_ahead(ahead, 0)
    set_clock(ahead, 0)
    subprocess.run(["cc", "-shared", "-fPIC", "-O1", "-o", library, HERE / "crash/ahead.c", "-ldl"], check=True)
    await site.begin(2, LD_PRELOAD=str(library), CLOCK_AHEAD=str(ahead), DIAMONDBACK_SPACES="true")
    host, writer = site.accounts

    async def post(method, body, token):
        answer = await site.client().post(method, body, token)
        if answer.status != 200:
            sys.exit(f"{method}: {answer.status} {answer.error}")
        return answer.json() if answer.body else {}

    async def again(seconds):
        site.server.signal(signal.SIGTERM)
        await site.server.end()
        set_clock(ahead, seconds)
        await site.start()
        # Whoever removes uploads looks at the start, and the courier soon after that.
        await asyncio.sleep(7)

    policy = {"$type": "com.atproto.memberspace.policy", "publicRead": True, "publicWrite": True}
    space = (await post(f"{SPACE}createSpace", {"spaceType": "com.example.forum", "skey": "main", "policy": policy}, host.token))["space"]
    await post(f"{SPACE}createRecord", {"space": space, "repo": writer.did, "collection": "com.example.note", "rkey": "a", "record": {"text": "x"}}, writer.token)
    token = (await site.client().get(f"{SPACE}getDelegationToken", writer.token, space=space)).json()["token"]
    reader = Reader()
    reader.credential = (await post(f"{SPACE}authorizeSpaceSync", {"space": space, "credentialKey": reader.did_key(), "delegationToken": token}, None))["credential"]
    found = await reader.read(site.client(), space, writer.did)
    check("a credential", found[0] == 200, found)
    claims = json.loads(base64.urlsafe_b64decode(reader.credential.split(".")[1] + "=="))
    method = f"{SPACE}notifyCredentialsRevoked"
    word = (await site.client().get("com.atproto.server.getServiceAuth", host.token, aud=writer.did, lxm=method)).json()["token"]
    await post(method, {"space": space, "credentials": [claims["jti"]]}, word)
    found = await reader.read(site.client(), space, writer.did)
    check("the same once it is revoked", found == (401, "CredentialRevoked"), found)
    uploads = [await site.upload(writer, 100_000)]
    await again(-10 * 86_400)
    # The token is from the future there, so this one has another.
    writer.sessions[0] = Session((await site.client().post("com.atproto.server.createSession", {"identifier": writer.handle, "password": writer.password})).json())
    uploads.append(await site.upload(writer, 100_000))
    await again(0)
    writer.sessions[0] = Session((await site.client().post("com.atproto.server.createSession", {"identifier": writer.handle, "password": writer.password})).json())
    found = await reader.read(site.client(), space, writer.did)
    check("and once more after a start by a clock that is ten days behind, and one by a right clock", found == (401, "CredentialRevoked"), found)
    check("an upload before those starts, and one between them", uploads == [200, 200], uploads)
    posts = [await site.create(account, site.client(), blob=blob) for account, blob in site.uploads]
    check("a post that names each of them", posts == [200, 200], posts)
    site.uploads = []
    await site.look()
    check("all that was answered with a 200 is there", not site.bad, site.bad or "yes")
    await site.finish()


async def run(binary):
    site = Site("set-clock", binary)
    ahead, library = site.folder / "ahead", site.folder / "ahead.so"
    set_ahead(ahead, 0)
    set_clock(ahead, 0)
    subprocess.run(["cc", "-shared", "-fPIC", "-O1", "-o", library, HERE / "crash/ahead.c", "-ldl"], check=True)
    await site.begin(0, DIAMONDBACK_RATE_LIMITS="true", LD_PRELOAD=str(library), CLOCK_AHEAD=str(ahead))
    wrong = []

    def check(what, is_right, found):
        print(f"{'ok   ' if is_right else 'WRONG'} {what}: {found}", flush=True)
        if not is_right:
            wrong.append(what)

    async def somebody(number):
        account = Account(f"user{number}", number)
        answer = await site.client().post("com.atproto.server.createAccount", {"handle": account.handle, "email": account.email, "password": account.password})
        account.did = answer.json()["did"]
        account.sessions.append(Session(answer.json()))
        return account

    async def write(account):
        answer = await site.client().post("com.atproto.repo.createRecord", {"repo": account.did, "collection": NOTE, "record": {"$type": NOTE, "text": "x"}}, account.token)
        said = answer.json()
        if answer.status != 200:
            sys.exit(f"a write: {said}")
        return seconds_of(said["commit"]["rev"]), seconds_of(said["uri"].rsplit("/", 1)[1])

    early, late = await somebody(1), await somebody(2)

    async def wait(client):
        """Tries a wrong password until that is too often, and gives for how long to wait, and how far off the time is at which it is over."""
        for _ in range(60):
            answer = await client.post("com.atproto.server.createSession", {"identifier": early.handle, "password": "wrong"}, None)
            if answer.status == 429:
                return int(answer.headers["retry-after"]), int(answer.headers["ratelimit-reset"])
        sys.exit("there is no limit")

    # An hour ahead, and then right.
    client = site.client()
    set_clock(ahead, 3600)
    before = await wait(client)
    check("a limit while the clock is an hour ahead", before[0] <= 300 and abs(before[1] - time.time() - 3600 - before[0]) < 3, before)
    set_clock(ahead, 0)
    after = await wait(client)
    check("the same limit once the clock is right", after[0] <= before[0], after)
    check("the time at which it is over goes by the clock", abs(after[1] - time.time() - after[0]) < 3, after[1] - time.time())
    set_clock(ahead, 3600)
    again = await wait(client)
    check("it isn't over for a clock that is set forwards", 0 < before[0] - again[0] < 60, again)
    set_clock(ahead, 0)
    set_ahead(ahead, 301)
    answer = await client.post("com.atproto.server.createSession", {"identifier": early.handle, "password": early.password}, None)
    check("it is over when the time has passed", answer.status == 200, answer.status)
    set_ahead(ahead, 302)

    # A day ahead.
    set_clock(ahead, 86_400)
    # The token was good for two hours.
    early.sessions[0] = Session((await site.client().post("com.atproto.server.refreshSession", token=early.sessions[0].refresh)).json())
    rev, key = await write(early)
    now = time.time() + 302
    check("a rev and a key while the clock is a day ahead", abs(rev - now - 86_400) < 60 and abs(key - now - 86_400) < 60, (round(rev - now), round(key - now)))
    set_clock(ahead, 0)
    rev, key = await write(late)
    now = time.time() + 302
    check("those of somebody else once it is right", abs(rev - now) < 60 and abs(key - now) < 60, (round(rev - now), round(key - now)))
    rev, key = await write(early)
    check("those of who wrote then: the rev goes on from there, and the key is new", abs(rev - now - 86_400) < 60 and abs(key - now) < 60, (round(rev - now), round(key - now)))

    # The log is looked at every ten seconds.
    set_clock(ahead, -7200)
    await asyncio.sleep(12)
    log = (site.folder / "server.log").read_text(errors="replace") if (site.folder / "server.log").exists() else "\n".join(path.read_text(errors="replace") for path in site.folder.glob("*.log"))
    said = [line for line in log.splitlines() if "the clock was set" in line]
    by = [int(line.split(" by ")[1].split()[0]) * (-1 if " back by " in line else 1) for line in said]
    check("the log says by how much, in all", sum(by) == -7200, by)
    await site.finish()
    await starts(binary, check)
    print(f"{len(wrong)} wrong")
    return bool(wrong)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=pathlib.Path, default=RIG / "target/debug/diamondback")
    sys.exit(asyncio.run(run(parser.parse_args().binary)))


if __name__ == "__main__":
    main()
