#!/usr/bin/env python3
"""What an account's owner does with goat (github.com/bluesky-social/goat), the command line tool that people have for this, at our server and the PLC directory's own.

    bwrap --dev-bind / / --unshare-net --die-with-parent tools/surface/goat.py --directory did-method-plc [--binary PATH] [--folder PATH]

$GOAT is the program, or `goat` in the PATH. It asks the real directory and the DNS for what it isn't told, so this refuses to run where there is a way out.

Somebody makes keys of both curves, puts one into the first place with a code from a mail, and asks for another signing key that the server has reserved. The server's own key changes the handle, and the owner
takes that back with an operation that forks the log, as the specification allows a key that stands before the one that signed. In the end the owner takes the server's key out, and nothing here can
change the DID any more. The exit status is 1 if something was wrong, or if there were more or fewer checks than CHECKS."""

import asyncio
import json
import os
import re
import shutil
import sys

import dids
from dids import A, S, Y

CHECKS = 41
GOAT = os.environ.get("GOAT") or shutil.which("goat")


class Tool:
    """goat, with a home folder of its own, where it keeps the session."""

    def __init__(self, town):
        self.town, self.home = town, town.folder / "home"
        self.home.mkdir()

    async def run(self, *words):
        going = await asyncio.create_subprocess_exec(
            GOAT, *map(str, words), stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE, cwd=self.home,
            env={"HOME": str(self.home), "XDG_STATE_HOME": str(self.home), "ATP_PLC_HOST": f"http://127.0.0.1:{self.town.outside.port}"})  # fmt: skip
        out, error = await asyncio.wait_for(going.communicate(), dids.LONG)
        return going.returncode, out.decode(), error.decode()

    async def does(self, what, *words):
        code, out, error = await self.run(*words)
        self.town.check(f"goat {what}", (code, error[-400:] if code else ""), (0, ""))
        return out

    async def fails(self, what, why, *words):
        code, _, error = await self.run(*words)
        self.town.check(f"goat {what}", (code != 0, why if why in error else error[-400:]), (True, why))

    async def key(self, kind):
        """A new one: its secret as goat writes it, and its did:key."""
        out = await self.does(f"makes a key for {kind}", "key", "generate", "--type", kind)
        return re.search(r"\b(z[1-9A-HJ-NP-Za-km-z]{40,60})\b", out)[1], re.search(r"did:key:\S+", out)[0]

    def file(self, name, value):
        path = self.home / name
        path.write_text(value if isinstance(value, str) else json.dumps(value))
        return path


async def live(town):
    check, outside, tool = town.check, town.outside, Tool(town)
    # goat comes without a proxy that says who it is.
    del town.server.environment["DIAMONDBACK_CLIENT_HEADER"]
    await town.again()
    alice = await town.sign_up("alice")
    await alice.write(3)
    server = (await outside.last(alice.did))["rotationKeys"]
    await tool.does("signs in", "account", "login", "-u", alice.did, "-p", "the password of alice", "--pds-host", f"http://127.0.0.1:{town.server.port}")
    said = json.loads(await tool.does("shows what the directory says", "account", "plc", "current"))
    check("that is so", (said["did"], said["alsoKnownAs"], said["rotationKeys"]), (alice.did, ["at://alice.pds.test"], server))
    said = json.loads(await tool.does("shows what the server wants", "account", "plc", "recommended"))
    last = await outside.last(alice.did)
    check("which is what is there", {name: said[name] for name in said}, {name: last[name] for name in said})

    # A recovery key of each curve, the later one before the earlier.
    owned, (_, other) = [], await tool.key("P-256")
    for kind in ("P-256", "K-256"):
        secret, key = await tool.key(kind)
        await tool.does("asks for a code", "account", "plc", "request-token")
        code = outside.mails["alice@mail.test"]
        await tool.does("adds it", "account", "plc", "add-rotation-key", "--token", code, "--first", key)
        owned.insert(0, (secret, key))
        check("it stands first", (await outside.last(alice.did))["rotationKeys"], [key for _, key in owned] + server)
        await tool.fails("doesn't get another operation for the same code", "Token is invalid", "account", "plc", "add-rotation-key", "--token", code, other)

    # Another signing key.
    next_key = (await town.client.post(S + "reserveSigningKey", {"did": alice.did})).json()["signingKey"]
    last = await outside.last(alice.did)
    wanted = {name: last[name] for name in ("rotationKeys", "alsoKnownAs", "services")} | {"verificationMethods": last["verificationMethods"] | {"atproto": next_key}}
    await tool.does("asks for a code", "account", "plc", "request-token")
    signed = await tool.does("has it signed", "account", "plc", "sign", "--token", outside.mails["alice@mail.test"], tool.file("wanted.json", wanted))
    await tool.does("sends it", "account", "plc", "submit", tool.file("signed.json", signed))
    check("the DID and the account have it", ((await outside.last(alice.did))["verificationMethods"]["atproto"], await alice.is_whole(), await alice.status()), (next_key, (True, 3), True))
    await alice.write()
    car = tool.home / "alice.car"
    car.write_bytes((await town.client.get(Y + "getRepo", None, did=alice.did)).body)
    out = await tool.does("reads the export", "repo", "inspect", car)
    check("it is that account's", alice.did in out, True)

    # The server's key does something that the owner doesn't want.
    before = (await outside.audit(alice.did))[-1]["cid"]
    await town.post("the operator changes the handle", A + "updateAccountHandle", {"did": alice.did, "handle": "mallory.pds.test"}, town.server.admin)
    check("the directory has that", (await outside.last(alice.did))["alsoKnownAs"], ["at://mallory.pds.test"])
    forked = await tool.does("writes an operation that follows on the one before", "plc", "update", "--prev", before, "--handle", "alice.pds.test", alice.did)
    signed = await tool.does("signs it with the owner's key", "plc", "sign", "--plc-signing-key", owned[0][0], tool.file("forked.json", forked))
    await tool.does("sends it to the directory", "plc", "submit", "--did", alice.did, tool.file("signed.json", signed))
    log = await outside.audit(alice.did)
    check("the server's operation counts no more", ([one["nullified"] for one in log[-2:]], (await outside.last(alice.did))["alsoKnownAs"]), ([True, False], ["at://alice.pds.test"]))
    found = await town.operator("the operator looks", "/operator/identity", {"did": alice.did})
    check("and sees that the handle isn't the one from here", (found["is"], [one["what"] for one in found.get("differs", [])]), ("differs", ["handle"]))
    await alice.rename("the owner has it here too", "alice.pds.test")
    check("without another operation", (await alice.handle(), len(await outside.audit(alice.did)), await alice.status()), ("alice.pds.test", len(log), True))

    # The owner needs nobody.
    alone = await tool.does("writes an operation without the server's key", "plc", "update", "--remove-rotation-key", server[-1], alice.did)
    signed = await tool.does("signs it", "plc", "sign", "--plc-signing-key", owned[1][0], tool.file("alone.json", alone))
    await tool.fails("can't have our server send that", "Rotation keys do not include server's rotation key", "account", "plc", "submit", tool.file("signed.json", signed))
    await tool.does("sends it", "plc", "submit", "--did", alice.did, tool.file("signed.json", signed))
    check("the server's key is out", (await outside.last(alice.did))["rotationKeys"], [key for _, key in owned])
    found = await town.operator("the operator sees it", "/operator/identity", {"did": alice.did, "send": True})
    check("and can't change it", found["is"], "locked")
    await alice.write()
    check("the account goes on", await alice.is_whole(), (True, 5))


if __name__ == "__main__":
    if GOAT is None:
        sys.exit("where is goat? $GOAT")
    with open("/proc/net/route") as routes:
        if len(routes.readlines()) > 1:
            sys.exit("there is a way out of here, and goat would take it: bwrap --dev-bind / / --unshare-net --die-with-parent ..")
    asyncio.run(dids.main(__doc__, live, CHECKS))
