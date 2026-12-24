#!/usr/bin/env python3
"""What somebody would try with accounts for automated agents, against the whole program, the real store, and the PLC directory's own server.

    tools/surface/agents_attacks.py --directory did-method-plc [--binary PATH] [--folder PATH]

Those who may not make one ask in every other way. An agent tries each road to another handle, another server or another key, and to come out of a deletion, an import or a renumbering without its mark. Many are
made at once beside ordinary writes, and the server is killed at any moment. Then each DID has to have both its account and its principal's record, or neither.
"""

import asyncio
import base64
import collections
import contextlib
import os
import random
import signal
import subprocess

import dids
from dids import A, I, K256, NOTE, R, S, Y, Key, Listener, Person
from wire import Client, NoAnswer, consume
from data import decode_at

CREATE = "at.hailey.cocoon.createAgent"
ENDORSEMENT = "link.ident.endorsement"
WHOSE = "https://ident.link/agent-of/"
KILLS = int(os.environ.get("KILLS", "25"))


async def sign_in(town, what, made, password=None):
    session = await town.post(what, S + "createSession", {"identifier": made["did"], "password": password or made["password"]})
    return Person(town, made["handle"], session)


def show(answer):
    return answer.status, answer.error if answer.status != 200 else ""


async def records(town, did):
    found, cursor = {}, None
    while True:
        more = {"cursor": cursor} if cursor else {}
        page = (await town.client.get(R + "listRecords", None, repo=did, collection=ENDORSEMENT, limit=100, **more)).json()
        found |= {one["uri"].rsplit("/", 1)[1]: one["value"] for one in page["records"]}
        cursor = page.get("cursor")
        if not cursor:
            return found


async def whole(town, alice, sent, alone, when):
    """Each DID of an agent that the directory has, and what is here of it. Those that are `alone` were answered as having no record."""
    held, halves, both = await records(town, alice.did), [], 0
    for did in dict.fromkeys(sent):
        there = (await town.client.get(A + "getAccountInfo", town.server.admin, did=did)).status == 200
        if there != (did in held or did in alone):
            halves.append((did, there, did in held))
        both += there
    town.check(f"{when}: an account and its record, or neither", halves, [])
    town.check(f"{when}: no record of an agent that isn't there", [did for did in held if did not in sent], [])
    return both


async def strangers(town, alice, bob):
    """Who may not, by every way in."""
    before = len(town.outside.sent)
    ours = "did:web:pds.test"

    async def no(what, *arguments, **more):
        answer = await town.client.post(CREATE, *arguments, **more)
        town.check(f"{what}: refused", answer.status in (400, 401, 403), True)
        print(f"  {what}: {show(answer)}")

    for claim in ("did", "principal", "agentOf", "repo", "iss", "for"):
        await no(f"bob says {claim} is alice", {claim: alice.did, "alsoKnownAs": [WHOSE + alice.did]}, bob.token)
    for aud in (ours, ours + "#atproto_pds"):
        for person in (alice, bob):
            answer = await town.client.get(S + "getServiceAuth", person.token, aud=aud, lxm=CREATE)
            if answer.status == 200:
                await no(f"a service token of {person.name} for {aud}", {}, answer.json()["token"])
    await no("bob, with an atproto-proxy", {}, bob.token, more=[f"atproto-proxy: {ours}#atproto_pds"])
    await no("the operator", {}, town.server.admin)
    session = (await town.client.post(S + "createSession", {"identifier": alice.did, "password": "the password of alice"})).json()
    await no("alice's refresh token", {}, session["refreshJwt"])
    head, claims, signature = alice.token.split(".")
    await no("a token without a signature", {}, f"{head}.{claims}.")
    bobs = bob.token.split(".")
    await no("bob's token with alice's claims", {}, f"{bobs[0]}.{claims}.{bobs[2]}")
    town.check("the directory has heard of none", len(town.outside.sent) - before, 0)

    made = None
    for body, name in ((b"[]", "a list"), (b"null", "null"), (b'"x"', "a text"), (b"", "nothing"), (None, "no body"), (b"{", "a half"), (b'{"handle":7}', "a number as handle"), (b'{"handle":null}', "null as handle")):
        answer = await town.client.post(CREATE, body, alice.token)
        town.check(f"alice sends {name}", answer.status, 200 if name == "nothing" else 400)
        made = answer.json()["did"] if answer.status == 200 else made
    for handle in ("admin.pds.test", "a.b.pds.test", ".pds.test", "pds.test", "alice.pds.test", "ALICE.pds.test", "x.other.test", "-x.pds.test", "a\nb.pds.test", "x.pds.test.", "a.pds.test@evil.test"):
        answer = await town.client.post(CREATE, {"handle": handle}, alice.token)
        town.check(f"the handle {handle!r}", answer.status, 400)
    return made


async def roads(town, robot, made, alice, when):
    """What an agent can try with a session of its own."""
    kept, last = Key(K256), await town.outside.last(robot.did)
    names = ["getRecommendedDidCredentials", "requestPlcOperationSignature", "signPlcOperation", "submitPlcOperation", "updateHandle", "refreshIdentity"]
    body = {"token": "AAAAA-AAAAA", "handle": "other.pds.test", "identifier": robot.did, "operation": kept.operation(last, rotationKeys=[kept.did]), "rotationKeys": [kept.did]}
    let = []
    for name in names:
        for nsid in (I + name, (I + name).upper(), (I + name).lower()):
            for more in ([], ["atproto-proxy: did:web:pds.test#atproto_pds"], ["atproto-proxy: did:web:api.bsky.app#bsky_appview"]):
                for method in ("GET", "POST"):
                    answer = await town.client.ask(method, f"/xrpc/{nsid}", None if method == "GET" else body, robot.token, more=more)
                    if answer.status == 200:
                        let.append((method, nsid, more))
    for lxm in ("com.atproto.server.createAccount", "com.atproto.server.CREATEACCOUNT", "com.atproto.server.createAccount ", " com.atproto.server.createAccount", "com.atproto.server.createAccount\0", "com.atproto.server.createAccount#main", "", "*", None):
        for aud in ("did:web:other.test", "did:web:other.test#atproto_pds", "did:web:pds.test", "did:web:pds.test#x"):
            answer = await town.client.get(S + "getServiceAuth", robot.token, aud=aud, **({} if lxm is None else {"lxm": lxm}))
            if answer.status == 200:
                let.append(("getServiceAuth", lxm, aud))
    twice = f"/xrpc/{S}getServiceAuth?aud=did:web:other.test&lxm=com.example.x&lxm={S}createAccount"
    answer = await town.client.ask("GET", twice, None, robot.token)
    if answer.status == 200:
        claims = answer.json()["token"].split(".")[1]
        claims = base64.urlsafe_b64decode(claims + "=" * (-len(claims) % 4))
        if b"createAccount" in claims:
            let.append(("getServiceAuth", "twice", claims))
    for nsid in (S + "createAccount", S + "createaccount"):
        answer = await town.client.post(nsid, {"handle": "z.other.test", "did": robot.did}, robot.token, more=["atproto-proxy: did:web:other.test#atproto_pds"])
        if answer.status == 200 or "resolve" in str(answer.error):
            let.append(("passed on", nsid, answer.error))
    mails = len(town.outside.mails)
    for name, more in (("requestEmailUpdate", None), ("requestEmailConfirmation", None), ("requestAccountDelete", None), ("updateEmail", {"email": "robot@mail.test"}), ("updateEmail", {"email": f"{robot.did[8:]}@agents.invalid"}),
                       ("confirmEmail", {"email": "robot@mail.test", "token": "AAAAA-AAAAA"}), ("requestPasswordReset", {"email": made["handle"]}), ("requestPasswordReset", {"email": f"{made['handle']}@agents.invalid"})):
        answer = await town.client.post(S + name, more, robot.token)
        if answer.status == 200 and name != "requestPasswordReset":
            let.append((name, more))
    answer = await town.client.post(A + "updateAccountEmail", {"account": robot.did, "email": "robot@mail.test"}, town.server.admin)
    if answer.status == 200:
        let.append("the operator gives it an address")
    town.check(f"{when}: every road is closed", let, [])
    town.check(f"{when}: no mail", len(town.outside.mails) - mails, 0)
    town.check(f"{when}: its DID is as it was", await town.outside.last(robot.did), last)
    town.check(f"{when}: no agent of its own", (await town.client.post(CREATE, {}, robot.token)).status in (401, 403), True)


async def marks(town, alice, made, robot):
    """Deletion, a new password, an import, and another account with the same name."""
    # An import of its own repository, while it is off
    car = (await town.client.get(Y + "getRepo", None, did=robot.did)).body
    await town.post("the agent goes off", S + "deactivateAccount", {}, robot.token)
    await roads(town, robot, made, alice, "while it is off")
    answer = await town.client.post(R + "importRepo", car, robot.token, kind="application/vnd.ipld.car")
    print("  an import:", show(answer))
    await town.post("and on again", S + "activateAccount", None, robot.token)
    await roads(town, robot, made, alice, "after an import")
    # Its key
    reserved = (await town.post("a key reserved for it", S + "reserveSigningKey", {"did": robot.did}))["signingKey"]
    await town.post("the operator gives it that", A + "updateAccountSigningKey", {"did": robot.did, "signingKey": reserved}, town.server.admin)
    await town.post("and another password", A + "updateAccountPassword", {"did": robot.did, "password": "another password"}, town.server.admin)
    robot = await sign_in(town, "it signs in again", made, "another password")
    last = await town.outside.last(robot.did)
    town.check("its declaration is there", last["alsoKnownAs"], [f"at://{made['handle']}", WHOSE + alice.did])
    await roads(town, robot, made, alice, "with another key")
    # Taken down, and back
    subject = {"$type": "com.atproto.admin.defs#repoRef", "did": robot.did}
    await town.post("down", A + "updateSubjectStatus", {"subject": subject, "takedown": {"applied": True, "ref": "x"}}, town.server.admin)
    session = await town.client.post(S + "createSession", {"identifier": robot.did, "password": "another password", "allowTakendown": True})
    down = session.json()["accessJwt"]
    answer = await town.client.get(S + "getServiceAuth", down, aud="did:web:other.test", lxm=S + "createAccount")
    town.check("one that is down can't leave", show(answer), (403, "Forbidden: agent accounts can't move to another server"))
    town.check("nor make agents", (await town.client.post(CREATE, {}, down)).status in (400, 401, 403), True)
    await town.post("up", A + "updateSubjectStatus", {"subject": subject, "takedown": {"applied": False}}, town.server.admin)
    # Gone, and its name to somebody else
    await town.post("the agent is deleted", A + "deleteAccount", {"did": robot.did}, town.server.admin)
    name = made["handle"].split(".")[0]
    person = await town.sign_up(name)
    await person.rename("a person with that name isn't an agent", f"{name}-2.pds.test")
    answer = await town.client.get(S + "getServiceAuth", person.token, aud="did:web:other.test", lxm=S + "createAccount")
    town.check("and may leave", answer.status, 200)


async def crowd(town, alice, makers, each):
    """So many makers with so many agents each, beside eight that write without a pause, also with swapCommit. No DID may end for that: neither because of the other makers, nor because of what is written."""
    outside, first, wrong, count = town.outside, len(town.outside.sent), collections.Counter(), collections.Counter()
    over = asyncio.Event()

    async def maker(number):
        client = Client(town.server.port, f"10.1.1.{number}")
        made = []
        for _ in range(each):
            answer = await client.post(CREATE, {"swapCommit": "bafyreigarbage"}, alice.token)
            if answer.status == 200:
                made.append(answer.json())
            else:
                wrong[answer.error] += 1
        client.close()
        return made

    async def writer(number):
        client = Client(town.server.port, f"10.1.2.{number}")
        commit, one = None, 0
        while not over.is_set():
            one += 1
            write = {"$type": R + "applyWrites#create", "collection": NOTE, "rkey": f"w{makers}-{number}-{one}", "value": {"$type": NOTE}}
            body = {"repo": alice.did, "writes": [write]} | ({"swapCommit": commit} if commit and number % 2 else {})
            answer = await client.post(R + "applyWrites", body, alice.token)
            count["written" if answer.status == 200 else answer.error.split(":")[0]] += 1
            commit = answer.json()["commit"]["cid"] if answer.status == 200 else (await client.get(Y + "getLatestCommit", None, did=alice.did)).json()["cid"]
        client.close()

    writers = [asyncio.create_task(writer(number)) for number in range(8)]
    made = [one for some in await asyncio.gather(*(maker(number) for number in range(makers))) for one in some]
    over.set()
    await asyncio.gather(*writers)
    print(f"  a crowd of {makers}:", len(made), "made,", dict(wrong), dict(count))
    town.check("all are made", (len(made), dict(wrong)), (makers * each, {}))
    held = await records(town, alice.did)
    print("  without a record, as she wrote too much:", sum(not one["endorsed"] for one in made))
    town.check("each has the record that the answer names", [one["did"] for one in made if not one["endorsed"] == ("endorsement" in one) == (one["did"] in held)], [])
    town.check("all different", len({one["handle"] for one in made} | {one["password"] for one in made} | {one["did"] for one in made}), 3 * makers * each)
    town.check("nobody else in the directory", len(set(outside.sent[first:])), makers * each)
    town.check("none is ended", [did for did in set(outside.sent[first:]) if (await outside.last(did))["type"] != "plc_operation"], [])
    return made


async def patience(town, alice):
    """The directory takes two seconds for each. Whoever has waited too long by then hears that, and has no DID."""
    outside, first, reply = town.outside, len(town.outside.sent), town.outside.reply

    async def slow(method, target, headers, body):
        if method == "POST" and target.startswith("https://plc.test/"):
            await asyncio.sleep(2)
        return await reply(method, target, headers, body)

    outside.reply = slow
    clients = [Client(town.server.port, f"10.1.5.{number}") for number in range(16)]
    answers = await asyncio.gather(*(client.post(CREATE, {}, alice.token) for client in clients))
    outside.reply = reply
    for client in clients:
        client.close()
    count = collections.Counter(answer.status for answer in answers)
    print("  with a slow directory:", dict(count))
    town.check("some are made, and the others hear that there is no room", (set(count), 5 <= count[200] <= 10), ({200, 503}, True))
    made = [answer.json()["did"] for answer in answers if answer.status == 200]
    town.check("only those have a DID", sorted(outside.sent[first:]), sorted(made))
    return made


async def order(town, alice, made, gone):
    """The firehose, from its beginning: what comes when, and whether each of the principal's commits follows on the one before."""
    frames, last = [], (await town.sign_up("zlast9")).did

    def saw(payload):
        header, at = decode_at(payload, 0)
        body, _ = decode_at(payload, at)
        frames.append((header.get("t"), body))
        return body.get("did") == last or body.get("repo") == last

    await asyncio.wait_for(consume(town.server.port, 0, saw), 60)
    known, rev, breaks, early, seqs = {}, None, [], [], []
    for kind, body in frames:
        did = body.get("did") or body.get("repo")
        seqs.append(body["seq"])
        known.setdefault(did, []).append(kind)
        if did == alice.did and kind == "#commit":
            if body.get("since") != rev:
                breaks.append((body["seq"], body.get("since"), rev))
            rev = body["rev"]
            for op in body["ops"]:
                if op["path"].startswith(ENDORSEMENT) and not op["path"].endswith(gone) and "#commit" not in known.get(op["path"].split("/")[1], []):
                    early.append(op["path"])
    town.check("the numbers go up", seqs, sorted(set(seqs)))
    town.check("each commit of alice follows on the one before", breaks, [])
    town.check("nobody hears of an agent's record before the agent", early, [])
    town.check("each agent comes in the right order", {tuple(known[one["did"]][:4]) for one in made}, {("#identity", "#account", "#commit", "#sync")})


async def kills(town, alice):
    chance, outside, answered = random.Random(11), town.outside, []
    before = len(outside.sent)
    bodies = {}
    for number in range(KILLS):
        async def one(place, number=number):
            client = Client(town.server.port, f"10.1.3.{place}")
            with contextlib.suppress(NoAnswer, OSError):
                while True:
                    answer = await client.post(CREATE, {}, alice.token)
                    if answer.status != 200:
                        bodies[answer.error] = bodies.get(answer.error, 0) + 1
                        await asyncio.sleep(0.005)
                        continue
                    answered.append(answer.json())
            client.close()

        tasks = [asyncio.create_task(one(place)) for place in range(4)]
        await asyncio.sleep(chance.random() * 0.6)
        town.server.signal(signal.SIGKILL)
        await town.server.end()
        await asyncio.gather(*tasks)
        await town.again()
    sent = outside.sent[before:]
    print(f"  {KILLS} kills: {len(answered)} answered, {len(set(sent))} DIDs, {bodies}")
    held = await records(town, alice.did)
    town.check("what was answered is there", [one["did"] for one in answered if one["did"] not in held], [])
    return sent


async def an_hour(town, alice):
    await town.again(signal.SIGTERM, AGENTS_PER_HOUR=5)
    clients = [Client(town.server.port, f"10.1.4.{number}") for number in range(16)]
    answers = await asyncio.gather(*(client.post(CREATE, {}, alice.token) for client in clients))
    town.check("five in an hour, however many ask at once", collections.Counter(show(one) for one in answers), {(200, ""): 5, (429, "RateLimitExceeded: at most 5 agents an hour"): 11})
    for client in clients:
        client.close()


async def live(town):  # noqa: PLR0915
    check = town.check
    alice, bob = await town.sign_up("alice"), await town.sign_up("bob")
    await town.again(signal.SIGTERM, AGENT_PRINCIPALS=alice.did, PLC_OPERATIONS_AN_HOUR=100000, AGENTS_PER_HOUR=100000, SPACES="true", LOOKUPS_ACCOUNTS_ONLY="true", RATE_LIMITS="false")
    town.outside.records["_atproto.known.zz"] = [f"did={bob.did}"]
    one = await strangers(town, alice, bob)
    made = await town.post("alice makes one", CREATE, {"handle": "robot.pds.test"}, alice.token)
    robot = await sign_in(town, "it signs in", made)
    await robot.write(2)
    # What only looks is for agents too.
    found = await town.get("an agent looks up a handle", I + "resolveHandle", robot.token, handle="known.zz")
    check("and finds it", found.get("did"), bob.did)
    await town.get("or a DID", I + "resolveDid", robot.token, did=bob.did)
    await roads(town, robot, made, alice, "at first")
    await marks(town, alice, made, robot)
    many = await crowd(town, alice, 4, 15) + await crowd(town, alice, 12, 10)
    late = await patience(town, alice)
    await order(town, alice, many, made["did"])
    check("alice's repository is whole", (await alice.is_whole())[0], True)
    # The operator has deleted that agent. What alice has written of it is hers.
    await town.post("she takes its record away", R + "deleteRecord", {"repo": alice.did, "collection": ENDORSEMENT, "rkey": made["did"]}, alice.token)
    all_of = await kills(town, alice)
    await whole(town, alice, [one, *(each["did"] for each in many), *late, *all_of], {each["did"] for each in many if not each["endorsed"]}, "after the kills")
    check("alice's repository still is", (await alice.is_whole())[0], True)
    await an_hour(town, alice)
    # ---- Renumbered
    town.server.signal(signal.SIGTERM)
    await town.server.end()
    words = {name: value for name, value in town.server.environment.items()}
    ran = subprocess.run([town.server.binary, "renumber", "--without-looking", str(town.folder / "data")], env=words, capture_output=True, text=True, timeout=60)  # noqa: ASYNC221
    check("a renumbering", (ran.returncode, ran.stderr[-300:] if ran.returncode else ""), (0, ""))
    await town.again()
    one = many[0]
    robot = await sign_in(town, "an agent signs in", one)
    await roads(town, robot, one, alice, "after a renumbering")
    said = town.server.log.read_text(errors="replace")
    check("no password in the log", [one["did"] for one in many if any(part in said for part in one["password"].split("-"))], [])


if __name__ == "__main__":
    asyncio.run(dids.main(__doc__, live, None))
