#!/usr/bin/env python3
"""How long the DIDs of many accounts take to follow a server to another name, against the PLC directory's own server, and what a client of the server notices meanwhile.

    tools/surface/crowd.py --directory did-method-plc [--count 10000] [--binary PATH] [--folder PATH]

COUNT people sign up. The server gets another name. A look at all of them, which sends nothing, and then the round that does it, without any pause between two accounts, and with a kill when half of them are
done. In the end each DID has two operations and none has three. Then a third name, and two minutes of a round with the usual pause, for how fast that is. A client in a process of its own reads
and writes all the time, one request after the other.

It prints numbers, and checks only that everybody was done once. It takes some minutes for 10,000."""

import argparse
import asyncio
import collections
import http.client
import json
import pathlib
import signal
import statistics
import sys
import time

import dids
from dids import NOTE, R, S

# How many sign up at the same time
AT_ONCE = 24
# How long the usual pace is watched
WATCHED = 120


def visitor(port, did, token, seconds):
    """What a client sees: how long each request takes, in ms."""
    client = http.client.HTTPConnection("127.0.0.1", port, timeout=60)
    head = {"X-Forwarded-For": "10.9.0.1", "Authorization": f"Bearer {token}", "Content-Type": "application/json"}
    took, end, number, bad = {"read": [], "write": []}, time.monotonic() + seconds, 0, 0
    while time.monotonic() < end:
        number += 1
        for what, method, path, body in (
            ("write", "POST", f"/xrpc/{R}createRecord", json.dumps({"repo": did, "collection": NOTE, "record": {"$type": NOTE, "text": str(number)}})),
            ("read", "GET", f"/xrpc/{R}listRecords?repo={did}&collection={NOTE}&limit=20", None),
        ):
            began = time.monotonic()
            client.request(method, path, body, head)
            answer = client.getresponse()
            answer.read()
            bad += answer.status != 200
            took[what].append((time.monotonic() - began) * 1000)
        time.sleep(0.005)
    print(json.dumps({"bad": bad} | {what: times for what, times in took.items()}))


async def visits(town, person, what, until):
    """One client, until `until` is done."""
    say, stop = [], asyncio.ensure_future(until)
    while not stop.done():
        going = await asyncio.create_subprocess_exec(sys.executable, __file__, "--visitor", str(town.server.port), person.did, person.token, "2", stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.DEVNULL)
        out, _ = await going.communicate()
        # One that was there when the server was killed says nothing.
        if out:
            say.append(json.loads(out))
    line = []
    for kind in ("read", "write"):
        times = sorted(one for said in say for one in said[kind])
        line.append(f"{kind} {statistics.median(times):.1f} ms, one of a hundred over {times[len(times) * 99 // 100]:.1f}, the longest {times[-1]:.0f}")
    print(f"{what}: {'; '.join(line)}; {sum(said['bad'] for said in say)} errors", flush=True)
    return await stop


async def live(town):
    check, outside = town.check, town.outside
    began, lock, everybody = time.monotonic(), asyncio.Semaphore(AT_ONCE), []

    async def comes(number):
        async with lock:
            client = dids.Client(town.server.port, f"10.2.{number // 250}.{number % 250 + 1}")
            try:
                answer = await client.post(S + "createAccount", {"handle": f"p{number:06}.pds.test", "email": f"p{number}@mail.test", "password": "a password"})
                everybody.append(answer.json()["did"] if answer.status == 200 else answer.error)
            finally:
                client.close()

    await asyncio.gather(*(comes(number) for number in range(COUNT)))
    check("everybody has a DID", sum(did.startswith("did:plc:") for did in everybody), COUNT)
    print(f"{COUNT} people have signed up in {time.monotonic() - began:.0f} s", flush=True)
    alice = await town.sign_up("alice")
    await visits(town, alice, "a client before", asyncio.sleep(10))

    async def goes(half=None, **body):
        """A round to its end, or with a kill when `half` of them are done."""
        began, sent = time.monotonic(), len(outside.sent)

        def taken(_):
            if len(outside.sent) - sent == half:
                town.server.signal(signal.SIGKILL)

        outside.taken = taken if half else None
        await town.operator("a round begins", "/operator/identities", body)
        if half:
            await town.server.process.wait()
            outside.taken = None
            print(f"killed after {len(outside.sent) - sent} operations", flush=True)
            await town.again()
        while True:
            state = (await town.client.ask("GET", "/operator/identities?limit=1", token=town.server.admin)).json()["round"]
            if state["state"] in ("over", "stands"):
                break
            await asyncio.sleep(0.2)
        took = time.monotonic() - began
        print(f"{'a look' if not body.get('send') else 'the round'} took {took:.0f} s, {took * 1000 / (COUNT + 1):.1f} ms for each account: {state['counts']}", flush=True)
        return state

    await town.again(signal.SIGTERM, HOSTNAME="new.test", HOSTNAMES_BEFORE="pds.test")
    asked = sum(outside.asked.values())
    state = await visits(town, alice, "a client during a look", goes(pause=0))
    check("who would change", state["counts"], {"right": 0, "would change": COUNT + 1})
    print(f"it has asked the directory {sum(outside.asked.values()) - asked} times")
    state = await visits(town, alice, "a client during the round, but for the kill", goes(half=COUNT // 2, send=True, pause=0))
    check("who has changed", state["counts"], {"right": 0, "changed": COUNT + 1})
    logs = collections.Counter()
    for did in [alice.did, *everybody]:
        log = await outside.log(did)
        logs[len(log), log[-1]["services"]["atproto_pds"]["endpoint"]] += 1
    check("each DID has one operation more", logs, {(2, "https://new.test"): COUNT + 1})

    # With the usual pause
    await town.again(signal.SIGTERM, HOSTNAME="third.test", HOSTNAMES_BEFORE="new.test,pds.test")
    await town.operator("a round at the usual pace", "/operator/identities", {"send": True})
    sent = len(outside.sent)
    await visits(town, alice, "a client during that", asyncio.sleep(WATCHED))
    pace = (len(outside.sent) - sent) / WATCHED
    print(f"with the usual pause {pace:.2f} accounts a second, and {COUNT / pace / 60:.0f} minutes for {COUNT}. The directory gets {2 * pace:.1f} requests a second, one after the other", flush=True)
    await town.operator("that is enough", "/operator/identities/stop", {})


if __name__ == "__main__":
    if sys.argv[1:2] == ["--visitor"]:
        visitor(int(sys.argv[2]), sys.argv[3], sys.argv[4], float(sys.argv[5]))
        sys.exit()
    parser = argparse.ArgumentParser(add_help=False)
    parser.add_argument("--count", type=int, default=10_000)
    found, sys.argv[1:] = parser.parse_known_args()
    COUNT = found.count
    asyncio.run(dids.main(__doc__, live, None))
