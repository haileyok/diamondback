#!/usr/bin/env python3
"""Accounts for automated agents, with the whole program, the real store, and the PLC directory's own server.

    tools/surface/agents.py --directory did-method-plc [--binary PATH] [--folder PATH] [--older OLD]

Alice makes agents, which write, get into a space of hers, and can't change who they are. The server is killed when the directory has an agent's DID and nobody else has heard of it, and right after an answer. Its
data are restored from a backup. With --older, a program from before there were agents runs on the same data for a while, and an agent does there what that one lets it do.

All of it is on loopback. The exit status is 1 if something was wrong, or if there were more or fewer checks than CHECKS.
"""

import asyncio
import contextlib
import pathlib
import shutil
import signal
import subprocess
import sys

import dids
from dids import A, I, K256, R, S, Y, Key, Listener, Person
from wire import NoAnswer

CREATE = "at.hailey.cocoon.createAgent"
ENDORSEMENT = "link.ident.endorsement"
M, P = "com.atproto.memberspace.", "com.atproto.space."
NOTE = dids.NOTE
CHECKS = 41
IDENTITY = (403, "Forbidden: agent accounts can't change their identity")
AGENTS = ("AGENT_PRINCIPALS", "AGENTS_PER_HOUR")


async def sign_in(town, what, made):
    session = await town.post(what, S + "createSession", {"identifier": made["did"], "password": made["password"]})
    return Person(town, made["handle"], session)


async def record_of(town, principal, agent):
    answer = await town.client.get(R + "getRecord", None, repo=principal, collection=ENDORSEMENT, rkey=agent)
    return answer.json()["value"] if answer.status == 200 else None


async def live(town, older):  # noqa: PLR0915
    check, outside = town.check, town.outside
    target = town.folder / "backup"
    target.mkdir()
    alice, bob = await town.sign_up("alice"), await town.sign_up("bob")
    await town.post("nobody makes agents unless the operator says so", CREATE, {}, alice.token, (501, "MethodNotImplemented: Method Not Implemented"))
    await town.again(signal.SIGTERM, AGENT_PRINCIPALS=alice.did, SPACES="true", BACKUP_FOLDER=target, BACKUP_KEY="5a" * 32)
    check("the log says who may", any(f"may make up to 120 accounts an hour for agents: {alice.did}" in line for line in town.server.said()), True)
    await town.post("bob may not", CREATE, {}, bob.token, (403, "Forbidden: this account may not create agents here"))

    # ---- An agent
    kept = Key(K256)
    made = await town.post("alice makes an agent", CREATE, {"recoveryKey": kept.did}, alice.token)
    first = await outside.last(made["did"])
    check("its DID says whose it is", first["alsoKnownAs"], [f"at://{made['handle']}", f"https://ident.link/agent-of/{alice.did}"])
    check("her key stands first", (first["rotationKeys"][0], len(first["rotationKeys"])), (kept.did, 2))
    check("she says so too", (made["endorsed"], await record_of(town, alice.did, made["did"])), (True, {"$type": ENDORSEMENT, "agent": made["did"]}))
    robot = await sign_in(town, "it signs in", made)
    await robot.write(3)
    check("its repository is whole", await robot.is_whole(), (True, 3))
    check("and the account's DID right", await robot.status(), True)
    space = (await town.post("a space of hers", P + "createSpace", {"spaceType": "com.example.lounge", "skey": "main", "policy": {"$type": "com.atproto.memberspace.policy"}}, alice.token))["space"]
    write = {"space": space, "repo": robot.did, "collection": NOTE, "rkey": "here", "record": {"$type": NOTE}}
    await town.post("she lets it in", M + "putMembers", {"space": space, "members": [{"did": robot.did, "read": True, "write": True}]}, alice.token)
    await town.post("it writes there", P + "createRecord", write, robot.token)
    listener = Listener(town)
    lines = await listener.read()
    check("others hear of it, and then of her record", [line for line in lines if line[0] == robot.did][:3], [(robot.did, f"#identity {made['handle']}"), (robot.did, "#account active"), (robot.did, "#commit")])
    signed = [dids.is_signed(unsigned, signature, first["verificationMethods"]["atproto"]) for _, _, unsigned, signature in listener.commits[robot.did]]
    check("each commit has the DID's signature", (all(signed), len(signed) >= 5), (True, True))

    async def is_refused(when):
        await town.post(f"it can't change its handle {when}", I + "updateHandle", {"handle": "other.pds.test"}, robot.token, IDENTITY)
        await town.post(f"nor have anything signed {when}", I + "signPlcOperation", {"token": "x"}, robot.token, IDENTITY)
        await town.post(f"nor make agents {when}", CREATE, {}, robot.token, (403, "Forbidden: agents can't create agents"))
        await town.get(f"nor move away {when}", S + "getServiceAuth", robot.token, (403, "Forbidden: agent accounts can't move to another server"), aud="did:web:other.test", lxm=S + "createAccount")

    await is_refused("at first")

    # ---- A kill between the directory and the store
    lost = []

    def taken(did):
        lost.append(did)
        town.server.signal(signal.SIGKILL)

    outside.taken = taken
    with contextlib.suppress(NoAnswer, OSError):
        await town.client.post(CREATE, {"handle": "lost.pds.test"}, alice.token)
    outside.taken = None
    await town.server.end()
    await town.again()
    check("the directory has the DID", (await outside.last(lost[0]))["type"], "plc_operation")
    await town.get("nobody has the account", A + "getAccountInfo", town.server.admin, (400, "NotFound: Account not found"), did=lost[0])
    check("and she has no record of it", await record_of(town, alice.did, lost[0]), None)
    check("the log says what to do", any(f"DIAMONDBACK_END_DIDS={lost[0]}" in line for line in town.server.said()), True)
    again = await town.post("the name is free", CREATE, {"handle": "lost.pds.test"}, alice.token)
    # And right behind the answer
    town.server.signal(signal.SIGKILL)
    await town.server.end()
    await town.again()
    check("what was answered stays, both of it", ((await sign_in(town, "that one signs in", again)).did, await record_of(town, alice.did, again["did"])), (again["did"], {"$type": ENDORSEMENT, "agent": again["did"]}))

    # ---- Back from a backup
    for _ in range(3000):
        state = (await town.operator("", "/operator/backup"))["backups"][0]
        town.steps -= 1
        if state["state"] == "well" and state["bytesAtRisk"] == 0:
            break
        await asyncio.sleep(0.01)
    check("the backup has all of it", (state["state"], state["bytesAtRisk"]), ("well", 0))
    town.server.signal(signal.SIGTERM)
    await town.server.end()
    words = {name: value for name, value in town.server.environment.items() if name.endswith(("ROTATION_KEY", "SESSION_SECRET", "ADMIN_PASSWORD", "BACKUP_FOLDER", "BACKUP_KEY"))}
    ran = subprocess.run([town.server.binary, "restore", "--no-wait", str(town.folder / "again")], env=words, capture_output=True, text=True, timeout=60)  # noqa: ASYNC221
    check("a restore", ran.returncode, 0)
    shutil.rmtree(town.folder / "data")
    (town.folder / "again").rename(town.folder / "data")
    await town.again()
    robot = await sign_in(town, "the agent signs in there", made)
    alice = Person(town, "alice", await town.post("alice too", S + "createSession", {"identifier": alice.did, "password": "the password of alice"}))
    await is_refused("after a restore")
    check("its repository is still whole", await robot.is_whole(), (True, 3))

    # ---- The operator
    await town.post("another handle", A + "updateAccountHandle", {"did": robot.did, "handle": "robot.pds.test"}, town.server.admin)
    check("it still says whose it is", (await outside.last(robot.did))["alsoKnownAs"], ["at://robot.pds.test", f"https://ident.link/agent-of/{alice.did}"])
    await town.post("the other one goes", A + "deleteAccount", {"did": again["did"]}, town.server.admin)
    await town.get("and is gone", Y + "getLatestCommit", None, (400, f"RepoNotFound: Could not find repo for DID: {again['did']}"), did=again["did"])
    if older:
        await there_and_back(town, older, alice, robot, made, is_refused)
    said = town.server.log.read_text(errors="replace")
    secret = [part for one in (made, again) for part in one["password"].split("-")]
    check("no password is in the log", [part for part in secret if part in said], [])


async def there_and_back(town, older, alice, robot, made, is_refused):
    """What a program from before does with an agent, and what this one finds afterwards."""
    check, binary, environment = town.check, town.server.binary, town.server.environment
    kept = {name: environment.pop(name) for name in [f"DIAMONDBACK_{one}" for one in AGENTS] if name in environment}
    town.server.signal(signal.SIGTERM)
    await town.server.end()
    town.server.binary = older
    environment |= kept
    check("it doesn't start with a setting that it doesn't know", await town.server.start(), None)
    for name in kept:
        environment.pop(name)
    await town.start()
    there = await sign_in(town, "the agent signs in there", made)
    await there.write()
    await town.post("nobody makes agents there", CREATE, {}, alice.token, (400, f"InvalidRequest: No service configured for {CREATE}"))
    # Nobody stops it there.
    await town.post("it changes its handle", I + "updateHandle", {"handle": "another.pds.test"}, there.token)
    await town.post("and gives itself an address", S + "updateEmail", {"email": "free@mail.test"}, there.token)
    town.server.signal(signal.SIGTERM)
    await town.server.end()
    town.server.binary = binary
    environment |= kept
    await town.start()
    await is_refused("once this program is back")
    # For the first days it hears that the address is too new. No mail goes there after that either (accounts/agents.rs).
    before = len(town.outside.mails)
    await town.client.post(S + "requestAccountDelete", None, there.token)
    await town.client.post(S + "requestPasswordReset", {"email": "free@mail.test"})
    check("and gets no mail", (len(town.outside.mails), "free@mail.test" in town.outside.mails), (before, False))
    check("what it did there stays", ((await town.outside.last(robot.did))["alsoKnownAs"][1:], await robot.is_whole()), ([f"https://ident.link/agent-of/{alice.did}"], (True, 4)))
    next_one = await town.post("alice makes more", CREATE, {}, alice.token)
    check("with a record", next_one["endorsed"], True)


if __name__ == "__main__":
    older = None
    if "--older" in sys.argv:
        at = sys.argv.index("--older")
        older = pathlib.Path(sys.argv[at + 1])
        del sys.argv[at : at + 2]
    asyncio.run(dids.main(__doc__, lambda town: live(town, older), CHECKS + (13 if older else 0)))
