#!/usr/bin/env python3
"""The first start of PROGRAM on the data of the one that is in use (MIDDLE), which has accounts with YubiKeys, and what an operator does afterwards: against the real programs, as in yubikeys_walks.py.

    tools/surface/yubikeys_release.py PROGRAM --older OLD --middle MIDDLE [--only NAME]

"LOST" is what an owner has lost for nothing, or what an operator can't do any more. "HOLE" is what somebody without the key has. The exit status is 1 if there is any.

"KNOWN" is what ends at this first start though nobody got in, and it doesn't count. MIDDLE has put the data in the place of others once, by `restore` or `renumber`, and leaves none of the marks that would say that no older program was there in between. So whatever such a program
could have let in ends: the table in crates/server/DESIGN.md, "YubiKeys", has these cases. The owners make their app passwords anew, and sign in with a touch. What isn't in EXPECTED still counts.
"""

import argparse
import asyncio
import pathlib
import secrets
import shutil
import signal
import subprocess
import sys

import yubikeys
from yubikeys import PAGE, PASSWORD, S, Client
from yubikeys_mends import A, R, id_of
from yubikeys_walks import Walks

from grants import APPS, DOCUMENTS, Grant  # noqa: E402, I001  (yubikeys puts its folder on the path)
from data import decode_at  # noqa: E402
from wire import consume  # noqa: E402

BEFORE, OLDER, LATE = "an app password from before it", "a session of an older key", "an app password from after it, before the key"
EXPECTED = {"restore": {BEFORE, OLDER, LATE}, "renumber": {LATE}}
BACKUP_WORDS = ("ROTATION_KEY", "SESSION_SECRET", "ADMIN_PASSWORD", "BACKUP_FOLDER", "BACKUP_KEY")


class Release(Walks):
    async def grant(self, handle, key):
        self.world.documents.update(DOCUMENTS)
        client = Client(self.server.port, self.next_address())
        client.nonce = None
        grant = Grant(APPS[1])
        grant.is_for(await grant.push(client), handle, PASSWORD)
        if key:
            grant.yes["touch"] = key.touch()
        grant.fields["code"] = grant.code_in(await grant.say_yes(client))
        assert grant.fields["code"]
        tokens = (await grant.exchange(client)).json()
        client.close()
        return grant, tokens

    async def grant_lives(self, grant, tokens):
        client = Client(self.server.port, self.next_address())
        client.nonce = None
        got = await grant.ask(client, "GET", "/xrpc/" + S + "getSession", access=tokens["access_token"])
        client.close()
        return got.status == 200

    async def key_for(self, handle, touch=""):
        key = self.world.new_key()
        _, _, ticket = await self.form(PAGE, identifier=handle, password=PASSWORD, touch=touch)
        assert (await self.form(PAGE + "/add", ticket=ticket, touch=key.touch()))[0] == 200
        return key

    async def new_handle(self, handle, token, to):
        answer = await self.ask(self.next_address(), "com.atproto.identity.updateHandle", {"handle": to}, token)
        assert answer.status == 200, answer.body
        return to

    async def the_first_start(self):
        """Eight accounts, each with another past at MIDDLE. Whatever is good there before the update is good after it, after a second start, after a way back to MIDDLE and after another update."""
        await self.runs("mid")
        people = {}
        for at, past in enumerate(("no key", "a key", "two keys", "a key that went", "a new password", "a takedown and its end", "another handle", "a key and an older app password")):
            name = f"live{at}"
            handle, _, first, _ = await self.person(name, has_key=False)
            app = await self.new_app(first["accessJwt"])
            key = await self.key_for(handle) if past != "no key" else None
            if past in ("two keys", "a key that went"):
                other = await self.key_for(handle, key.touch())
                if past == "a key that went":
                    _, _, ticket = await self.form(PAGE, identifier=handle, password=PASSWORD, touch=key.touch())
                    assert (await self.form(PAGE + "/remove", ticket=ticket, key=id_of(other)))[0] == 200
            if past == "a new password":
                assert (await self.mail_reset(name, PASSWORD)).status == 200
            if past == "a takedown and its end":
                await self.takedown(first["did"])
            session = (await self.enter(handle, key.touch() if key else "")).json()
            if past != "a key and an older app password":
                app = await self.new_app(session["accessJwt"])
            if past == "another handle":
                handle = await self.new_handle(handle, session["accessJwt"], f"{name}x.pds.test")
            people[past] = handle, key, session, app, await self.grant(handle, key)
        lost, holes = [], []
        for when, which in enumerate(("new", "new", "mid", "new", "mid", "new")):
            await self.runs(which)
            for past, (handle, key, session, app, grant) in people.items():
                good = {
                    "session": await self.is_in(session["accessJwt"]), "app password": (await self.enter(handle, password=app)).status == 200, "app": await self.grant_lives(*grant),
                    "touch": (await self.enter(handle, key.touch() if key else "")).status == 200,
                }  # fmt: skip
                lost += [(when, which, past, what) for what, is_good in good.items() if not is_good]
                if key and (await self.enter(handle)).status == 200:
                    holes.append((when, past))
                if when in (2, 4):
                    # A day's ordinary changes at the one before
                    await self.new_handle(handle, session["accessJwt"], f"day{when}{handle.split('.')[0]}.pds.test")
                    people[past] = f"day{when}{handle.split('.')[0]}.pds.test", key, session, app, grant
        for past, (_, _, session, _, _) in people.items():
            if (await self.ask(self.next_address(), S + "refreshSession", token=session["refreshJwt"])).status != 200:
                lost.append(("at the end", past, "refresh"))
        self.held("the first start, and a way back and forth", not lost and not holes, (lost, holes))

    async def restored_before(self):
        """The data of MIDDLE were restored by it once, from the newest moment, before the update. Keys and app passwords from before and after that."""
        await self.went_back_before(("restore",))

    async def renumbered_before(self):
        """The same with `renumber`."""
        await self.went_back_before(("renumber",))

    async def went_back_before(self, ways):
        for at, how in enumerate(ways):
            await self.runs("mid")
            before = await self.person(f"before{at}")
            app_before = await self.new_app(before[2]["accessJwt"])
            late = await self.person(f"late{at}", has_key=False)
            for _ in range(3000):
                state = (await self.client.ask("GET", "/operator/backup", token=self.server.admin)).json()["backups"][0]
                if state["state"] == "well" and state["bytesAtRisk"] == 0:
                    break
                await asyncio.sleep(0.01)
            await self.stop()
            if how == "restore":
                words = {name: value for name, value in self.server.environment.items() if name.endswith(BACKUP_WORDS)}
                ran = subprocess.run([self.middle, "restore", "--no-wait", str(yubikeys.SCRATCH / "again")], env=words, capture_output=True, text=True, timeout=60)
                assert ran.returncode == 0, ran.stdout + ran.stderr
                shutil.rmtree(yubikeys.SCRATCH / "data")
                (yubikeys.SCRATCH / "again").rename(yubikeys.SCRATCH / "data")
            else:
                self.copy("copy")
                self.put("copy", "mid")
                shutil.rmtree(yubikeys.SCRATCH / "copy")
            await self.runs("mid")
            # After it: an app password, and only then a key
            session = (await self.enter(late[0])).json()
            app_late = await self.new_app(session["accessJwt"])
            key = await self.key_for(late[0])
            session = (await self.enter(late[0], key.touch())).json()
            app_later = await self.new_app(session["accessJwt"])
            session_before = (await self.enter(before[0], before[1].touch())).json()
            await self.runs("new")
            found = {
                BEFORE: (await self.enter(before[0], password=app_before)).status == 200, OLDER: await self.is_in(session_before["accessJwt"]),
                LATE: (await self.enter(late[0], password=app_late)).status == 200,
                "an app password from after the key": (await self.enter(late[0], password=app_later)).status == 200, "a session of a newer key": await self.is_in(session["accessJwt"]),
            }  # fmt: skip
            gone = [what for what, is_good in found.items() if not is_good]
            if known := [what for what in gone if what in EXPECTED[how]]:
                print(f"KNOWN  after a {how} by MIDDLE this has ended: {', '.join(known)}", flush=True)
            self.held(f"nothing else after a {how} by MIDDLE", len(gone) == len(known), [what for what in gone if what not in known])

    async def a_raise_and_a_day_before(self):
        """The owner gets a new password at PROGRAM, and before its next start there is a day at MIDDLE with a new handle. Nobody got in there."""
        await self.runs("new")
        handle, key, _, _ = await self.person("raised")
        assert (await self.mail_reset("raised", PASSWORD)).status == 200
        session = (await self.enter(handle, key.touch())).json()
        app = await self.new_app(session["accessJwt"])
        await self.runs("mid")
        handle = await self.new_handle(handle, session["accessJwt"], "raisedx.pds.test")
        await self.runs("new")
        found = (await self.enter(handle, password=app)).status, await self.is_in(session["accessJwt"])
        self.held("a new password here, a new handle at MIDDLE, and back", found == (200, True), found)

    async def a_shut_one_goes(self):
        """The files of an account with a key are gone. The operator deletes it, and somebody else gets the name. Nobody else may delete it."""
        await self.runs("new")
        handle, key, before, _ = await self.person("shut")
        other, its, theirs, _ = await self.person("whole")
        await self.loses_its_files(before)
        assert await self.server.start() is not None
        did, method = before["did"], A + "deleteAccount"
        tried = [(await self.ask(self.next_address(), method, {"did": did}, token)).status for token in (None, before["accessJwt"], theirs["accessJwt"], "x")]
        tried.append((await self.enter(handle, key.touch())).status)
        here = (await self.enter(other, its.touch())).status
        gone = await self.ask(self.next_address(), method, {"did": did}, self.server.admin)
        self.held("only the operator deletes it", 200 not in tried and gone.status == 200 and here == 200, (tried, gone.status, gone.body[:200]))
        once_more = await self.ask(self.next_address(), S + "createAccount", {"handle": handle, "email": "shut@mail.test", "password": PASSWORD})
        await self.runs("new")
        found = [once_more.status, (await self.enter(handle)).status, (await self.enter(other, its.touch())).status, await self.is_in(before["accessJwt"])]
        listed = (await self.ask(self.next_address(), "/operator/yubikeys", token=self.server.admin, verb="GET")).json()["accounts"]
        self.held("its name is free, and nothing is left of it after a start", found == [200, 200, 200, False] and [one["did"] for one in listed] == [theirs["did"]], (found, listed))

    async def nobody_is_told(self):
        """What others hear of it on the firehose: nothing at first, even after a start, and one deletion once the operator has said so twice. Of a whole account at once."""
        await self.runs("new")
        _, _, before, _ = await self.person("quiet")
        _, _, whole, _ = await self.person("loud", has_key=False)
        await self.loses_its_files(before)
        assert await self.server.start() is not None

        async def deletes(did):
            answer = await self.ask(self.next_address(), A + "deleteAccount", {"did": did}, self.server.admin)
            return answer.status, answer.body.decode()

        async def told():
            last = (await self.ask(self.next_address(), S + "createAccount", {"handle": f"z{secrets.token_hex(5)}.pds.test", "email": f"z{secrets.token_hex(5)}@mail.test", "password": PASSWORD})).json()["did"]
            seen = []

            def saw(payload):
                header, at = decode_at(payload, 0)
                body, _ = decode_at(payload, at)
                if header.get("t") == "#account" and body.get("status") == "deleted":
                    seen.append(body["did"])
                return body.get("did") == last

            await asyncio.wait_for(consume(self.server.port, 0, saw), 30)
            return [seen.count(before["did"]), seen.count(whole["did"])]

        first = await deletes(before["did"])
        heard = [await told()]
        await self.runs("new")
        heard.append(await told())
        loud = await deletes(whole["did"])
        heard.append(await told())
        second = await deletes(before["did"])
        heard.append(await told())
        self.held("a shut one goes in silence, and by the second word aloud", heard == [[0, 0], [0, 0], [0, 1], [1, 1]] and "no other server was told so" in first[1], (heard, first))
        self.held("nothing else is said", (first[0], loud, second) == (200, (200, ""), (200, "")), (loud, second))

    async def by_its_handle(self):
        """admin.deleteAccount with a handle in the place of the DID, at both programs."""
        answers = []
        for at, which in enumerate(("mid", "new")):
            await self.runs(which)
            handle, _, session, _ = await self.person(f"named{at}", has_key=False)
            answer = await self.ask(self.next_address(), A + "deleteAccount", {"did": handle}, self.server.admin)
            answers.append((which, answer.status, answer.body[:100], "is here" if await self.is_in(session["accessJwt"]) else "is gone"))
        self.held("a handle is refused, or it is deleted", all(status != 200 or left == "is gone" for _, status, _, left in answers), answers)


SCENES = ["the_first_start", "restored_before", "renumbered_before", "a_raise_and_a_day_before", "a_shut_one_goes", "nobody_is_told", "by_its_handle"]


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("program", type=pathlib.Path)
    parser.add_argument("--older", type=pathlib.Path, required=True)
    parser.add_argument("--middle", type=pathlib.Path, required=True)
    parser.add_argument("--only", choices=SCENES)
    options = parser.parse_args()
    holes = steps = 0
    for name in SCENES:
        if options.only not in (None, name):
            continue
        print(f"---- {name}", flush=True)
        run = Release(options.program.resolve(), options.older.resolve())
        run.middle = options.middle.resolve()
        await run.begin()
        try:
            await run.stop()
            run.server.environment |= {"DIAMONDBACK_OAUTH": "true"}
            await run.start()
            await getattr(run, name)()
        except Exception as error:  # noqa: BLE001
            run.holes += 1
            print(f"WRONG  {name} broke off: {type(error).__name__}: {error} (line {error.__traceback__.tb_next and error.__traceback__.tb_next.tb_lineno})")
        finally:
            run.server.signal(signal.SIGKILL)
            await run.server.end()
        holes, steps = holes + run.holes, steps + run.steps
    print(f"{steps} checks, {holes} wrong")
    sys.exit(1 if holes else 0)


if __name__ == "__main__":
    asyncio.run(main())
