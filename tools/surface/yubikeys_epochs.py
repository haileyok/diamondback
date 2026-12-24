#!/usr/bin/env python3
"""Attacks on the numbers that end sessions, over every order of an update, a way back to a copy, and an update again: against the real program, as in yubikeys_mends.py.

    tools/surface/yubikeys_epochs.py PROGRAM --older OLD [--only NAME]

OLD is a program from before there were YubiKeys. It adds one to an account's epoch, and its own `renumber` ends no sessions. The thief knows the password and reads the mails of the account, but has no key. "HOLE" is
something that the thief has at this program. The exit status is 1 if there is any.
"""

import argparse
import asyncio
import itertools
import json
import pathlib
import shutil
import signal
import subprocess
import sys
import time
import urllib.parse

import yubikeys
from yubikeys import PAGE, PASSWORD, S, Client
from yubikeys_mends import A, THEIRS, Mends, R, id_of

from grants import APPS, DOCUMENTS, Grant  # noqa: E402, I001  (yubikeys puts its folder on the path)


class Epochs(Mends):
    async def runs(self, which):
        """Stops, and goes on as this one: "old" or "new"."""
        await self.stop()
        if which == "new":
            self.back_here()
        else:
            self.server.binary = self.older
            for name in self.yubico:
                self.server.environment.pop(name, None)
        await self.start()

    def copy(self, name):
        shutil.copytree(yubikeys.SCRATCH / "data", yubikeys.SCRATCH / name)

    def put_back(self, name, which, *more):
        """As `do back` has it, with the image of the one or the other."""
        data = yubikeys.SCRATCH / "data"
        shutil.rmtree(data)
        shutil.copytree(yubikeys.SCRATCH / name, data)
        program = self.binary if which == "new" else self.older
        ran = subprocess.run([program, "renumber", "--old-has-ended", *more, str(data)], env=self.server.environment, capture_output=True, text=True, timeout=60)
        assert ran.returncode == 0, ran.stdout + ran.stderr

    async def takedown(self, did):
        """Raises the epoch twice."""
        for is_down in (True, False):
            body = {"subject": {"$type": "com.atproto.admin.defs#repoRef", "did": did}, "takedown": {"applied": is_down}}
            answer = await self.ask(self.next_address(), A + "updateSubjectStatus", body, self.server.admin)
            assert answer.status == 200, answer.body

    async def there(self, name, handle, count=4):
        """What the thief gets at the older one: a session at each of the next epochs."""
        got = []
        for _ in range(count):
            assert (await self.mail_reset(name)).status == 200
            answer = await self.enter(handle, password=THEIRS)
            assert answer.status == 200, answer.body
            got.append(answer.json())
        return got

    async def lives(self, sessions):
        """Which access tokens are good."""
        good = []
        for number, one in enumerate(sessions):
            answer = await self.ask(self.next_address(), S + "getSession", token=one["accessJwt"], verb="GET")
            good += [number] if answer.status == 200 else []
        return good

    async def every_order(self):
        """New, a copy, old where the thief is in, back to the copy with the one's or the other's `renumber`, on with the one or the other, and at the end new."""
        for number, (by, on, raises) in enumerate(itertools.product(("new", "old"), ("new", "old"), (0, 1, 2))):
            handle, key, before, _ = await self.person(f"order{number}")
            await self.stop()
            self.copy("copy")
            await self.runs("old")
            theirs = await self.there(f"order{number}", handle)
            await self.stop()
            self.put_back("copy", by)
            shutil.rmtree(yubikeys.SCRATCH / "copy")
            await self.runs(on)
            for _ in range(raises):
                await self.takedown(before["did"])
            at_that = await self.lives(theirs)
            await self.runs("new")
            first = await self.lives(theirs)
            made = None
            for one in first:
                answer = await self.ask(self.next_address(), S + "createAppPassword", {"name": "for good"}, theirs[one]["accessJwt"])
                made = (await self.enter(handle, password=answer.json()["password"])).status if answer.status == 200 else answer.status
            await self.takedown(before["did"])
            after = await self.lives(theirs)
            alone, touched = (await self.enter(handle)).status, (await self.enter(handle, key.touch())).status
            what = f"renumber by the {by} one, on with the {on} one, {raises} takedowns there, then the new one"
            self.held(what, not first and not after and made is None and alone == 401 and touched == 200, f"there {at_that}, here {first} (an app password {made}), after a raise {after}, alone {alone}, with a touch {touched}")

    async def two_lines_of_this_one(self):
        """Back to the same copy three times, all with this program. Nothing of a line counts in a later one, and at once after `renumber` nothing of any."""
        handle, _, before, _ = await self.person("lines")
        plain, _, session, _ = await self.person("plain", has_key=False)
        await self.stop()
        self.copy("copy")
        await self.start()
        theirs, left = [session], []
        for number in range(4):
            await self.takedown(before["did"])
            await self.takedown(session["did"])
            assert (await self.mail_reset("plain", PASSWORD)).status == 200
            theirs.append((await self.enter(plain)).json())
            left += [(number, "itself")] if len(await self.lives(theirs)) != 1 else []
            await self.stop()
            self.put_back("copy", "new")
            await self.start()
            left += [(number, "first", await self.lives(theirs))] if await self.lives(theirs) else []
            await self.takedown(session["did"])
            left += [(number, "raised", await self.lives(theirs))] if await self.lives(theirs) else []
        self.held("four lines from one copy, and an account without a key", not left and (await self.enter(handle)).status == 401, left)

    async def a_kept_line(self):
        """`renumber --keep-sessions` and the newest `restore` end no session. What is from before the copy goes on, the thief's from the other line doesn't."""
        handle, key, before, _ = await self.person("kept")
        # From before the key, with the password alone
        plain, _, early, _ = await self.person("early", has_key=False)
        its = self.world.new_key()
        _, _, ticket = await self.form(PAGE, identifier=plain, password=PASSWORD, touch="")
        assert (await self.form(PAGE + "/add", ticket=ticket, touch=its.touch()))[0] == 200
        for _ in range(3000):
            state = (await self.client.ask("GET", "/operator/backup", token=self.server.admin)).json()["backups"][0]
            if state["state"] == "well" and state["bytesAtRisk"] == 0:
                break
            await asyncio.sleep(0.01)
        await self.stop()
        # What the older one writes afterwards never reaches the backup.
        backup, kept = yubikeys.SCRATCH / "backup", yubikeys.SCRATCH / "backup-then"
        shutil.copytree(backup, kept)
        words = {name: value for name, value in self.server.environment.items() if name.endswith(("ROTATION_KEY", "SESSION_SECRET", "ADMIN_PASSWORD", "BACKUP_FOLDER", "BACKUP_KEY"))}
        ran = subprocess.run([self.binary, "restore", "--no-wait", str(yubikeys.SCRATCH / "again")], env=words, capture_output=True, text=True, timeout=60)
        assert ran.returncode == 0, ran.stdout + ran.stderr
        await self.runs("old")
        theirs = await self.there("kept", handle, 3)
        await self.stop()
        shutil.rmtree(backup)
        kept.rename(backup)
        shutil.rmtree(yubikeys.SCRATCH / "data")
        (yubikeys.SCRATCH / "again").rename(yubikeys.SCRATCH / "data")
        self.back_here()
        await self.start()
        found = [await self.lives(theirs), await self.lives([early]), await self.lives([before])]
        for name in (handle, plain):
            await self.takedown(before["did"] if name == handle else early["did"])
        found += [await self.lives(theirs), (await self.enter(handle)).status, (await self.enter(plain)).status, (await self.enter(plain, its.touch())).status]
        self.held("the newest backup, with keys in it: nothing with the password alone", found == [[], [], [0], [], 401, 401, 200], found)

    # ---- An account that is shut

    async def the_shut_account(self):
        """Its files are gone at the start, and are back while the server runs. Every way in that is left, and what strangers see."""
        handle, key, before, ticket = await self.person("shut")
        did, token = before["did"], before["accessJwt"]
        other, its, other_session, other_ticket = await self.person("open")
        self.world.documents.update(DOCUMENTS)
        app_password = (await self.ask(self.next_address(), S + "createAppPassword", {"name": "phone"}, token)).json()["password"]
        by_app = (await self.enter(handle, password=app_password)).json()
        until = int(time.time()) + 3000
        service = await self.ask(self.next_address(), "/xrpc/" + S + "getServiceAuth?" + urllib.parse.urlencode({"aud": "did:web:pds.test", "lxm": R + "uploadBlob", "exp": until}), token=token, verb="GET")
        assert service.status == 200, service.body
        await self.ask(self.next_address(), S + "requestPasswordReset", {"email": "shut@mail.test"})
        code = self.world.resets["shut@mail.test"]
        record = {"repo": did, "collection": "com.example.note", "record": {"$type": "com.example.note", "text": "x"}}
        client = Client(self.server.port, self.next_address())
        client.nonce = None
        grants = []
        for app in (APPS[1], APPS[3]):
            grant = Grant(app)
            grant.is_for(await grant.push(client), handle, PASSWORD)
            grant.yes["touch"] = key.touch()
            grant.fields["code"] = grant.code_in(await grant.say_yes(client))
            assert grant.fields["code"]
            grants.append(grant)
        used = (await grants[0].exchange(client)).json()
        assert (await grants[0].ask(client, "GET", "/xrpc/" + S + "getSession", access=used["access_token"])).status == 200
        client.close()
        _, kept = await self.loses_its_files(before)
        assert await self.server.start() is not None

        async def ways():
            found = {}

            async def one(name, *words, **more):
                found[name] = (await self.ask(self.next_address(), *words, **more)).status

            async def page(name, path, **fields):
                found[name] = (await self.form(path, **fields))[0]

            client = Client(self.server.port, self.next_address())
            client.nonce = None
            found["an app"] = (await grants[0].ask(client, "GET", "/xrpc/" + S + "getSession", access=used["access_token"])).status
            found["an app: write"] = (await grants[0].ask(client, "POST", "/xrpc/" + R + "createRecord", json.dumps(record).encode(), "application/json", access=used["access_token"])).status
            found["an app: refresh"] = (await grants[0].refreshes(client, used["refresh_token"])).status
            found["an app: a waiting code"] = (await grants[1].exchange(client)).status
            grant = Grant(APPS[2])
            grant.is_for(await grant.push(client), handle, PASSWORD)
            grant.yes["touch"] = key.touch()
            found["a new app"] = (await grant.say_yes(client)).status
            client.close()
            for name, session in (("own", before), ("by an app password", by_app)):
                await one(f"{name}: getSession", S + "getSession", token=session["accessJwt"], verb="GET")
                await one(f"{name}: write", R + "createRecord", record, session["accessJwt"])
                await one(f"{name}: blob", R + "uploadBlob", b"x", session["accessJwt"], kind="text/plain")
                await one(f"{name}: refresh", S + "refreshSession", token=session["refreshJwt"])
                await one(f"{name}: preferences", "/xrpc/app.bsky.actor.getPreferences", token=session["accessJwt"], verb="GET")
            await one("a new app password", S + "createAppPassword", {"name": "x"}, token)
            await one("a list of app passwords", S + "listAppPasswords", token=token, verb="GET")
            await one("a service token of before", R + "uploadBlob", b"x", service.json()["token"], kind="text/plain")
            await one("a new service token", "/xrpc/" + S + "getServiceAuth?aud=did:web:example.com", token=token, verb="GET")
            for name in (handle, did, "shut@mail.test"):
                for which, password, touch in (("alone", PASSWORD, ""), ("with a touch", PASSWORD, key.touch()), ("an app password", app_password, ""), ("a wrong one", "wrong", "")):
                    found[f"{name} {which}"] = (await self.enter(name, touch, password=password)).status
                await page(f"{name}: the page of keys", PAGE, identifier=name, password=PASSWORD, touch=key.touch())
                await page(f"{name}: the page of apps", "/account", identifier=name, password=PASSWORD, touch=key.touch())
            await page("a ticket of before: a key", PAGE + "/add", ticket=ticket, touch=self.world.new_key().touch())
            await page("a ticket of before: no key", PAGE + "/remove", ticket=ticket, key=id_of(key))
            await one("a code from before", S + "resetPassword", {"token": code, "password": THEIRS})
            await one("another code", S + "requestPasswordReset", {"email": "shut@mail.test"})
            await one("the operator: password", A + "updateAccountPassword", {"did": did, "password": THEIRS}, self.server.admin)
            await one("the operator: address", A + "updateAccountEmail", {"account": did, "email": "x@mail.test"}, self.server.admin)
            await one("the operator: no keys", "/operator/yubikeys/remove", {"account": did}, self.server.admin)
            await one("the DID once more", S + "createAccount", {"handle": "again.pds.test", "email": "again@mail.test", "password": PASSWORD, "did": did}, service.json()["token"])
            await one("the handle once more", S + "createAccount", {"handle": handle, "email": "again@mail.test", "password": PASSWORD})
            return found

        async def public():
            """What others need."""
            sync, found = "/xrpc/com.atproto.sync.", {}
            for name, path in (
                ("listRepos", sync + "listRepos"), ("listHosts", "/xrpc/_health"), ("getRepoStatus", sync + "getRepoStatus?did=" + did), ("getRepo", sync + "getRepo?did=" + did),
                ("getLatestCommit", sync + "getLatestCommit?did=" + did), ("resolveHandle", "/xrpc/com.atproto.identity.resolveHandle?handle=" + handle), ("other", sync + "getRepo?did=" + other_session["did"]),
                ("operator's list", "/operator/yubikeys"), ("operator's accounts", "/xrpc/" + A + "getAccountInfos?dids=" + other_session["did"] + "&dids=" + did), ("invites", "/xrpc/" + A + "getInviteCodes"),
            ):  # fmt: skip
                token = self.server.admin if "operator" in name or name == "invites" else None
                answer = await self.ask(self.next_address(), path, token=token, verb="GET")
                found[name] = answer.status, answer.body[:120] if answer.status != 200 else b""
            return found

        gone, seen = await ways(), await public()
        for file, content in kept:
            file.write_bytes(content)
        back, seen_back = await ways(), await public()
        for when, found in (("gone", gone), ("back", back)):
            good = {name: status for name, status in found.items() if status == 200 and name != "another code"}
            self.held(f"{len(found)} ways into a shut account, files {when}", not good, good)
            print("note  " + ", ".join(f"{name} {status}" for name, status in found.items() if status != 503))
        for when, found in (("gone", seen), ("back", seen_back)):
            print(f"note  others, files {when}: {found}")
        self.held("others are listed all the same", seen["listRepos"][0] == seen_back["listRepos"][0] == seen["other"][0] == 200, (seen["listRepos"], seen["other"]))
        self.held("nobody else is held up", (await self.enter(other, its.touch())).status == 200 and (await self.enter(other)).status == 401)
        await self.stop()
        await self.start()
        now = [(await self.enter(handle)).status, (await self.enter(handle, key.touch())).status, (await self.enter(handle, key.touch(), password=THEIRS)).status]
        self.held("and after the next start it is as it was", now == [401, 200, 401], now)

    async def whose_address(self):
        """The page and the operator's list show the account's address. Who else gets it?"""
        handle, key, before, ticket = await self.person("seen")
        _, its, _, other_ticket = await self.person("nosy")
        app = (await self.ask(self.next_address(), S + "createAppPassword", {"name": "phone"}, before["accessJwt"])).json()["password"]
        tries = {
            "a stranger": {"identifier": handle, "password": "wrong", "touch": ""},
            "a stranger by the address": {"identifier": "seen@mail.test", "password": "wrong", "touch": key.touch()},
            "the password alone": {"identifier": handle, "password": PASSWORD, "touch": ""},
            "the touch of another": {"identifier": handle, "password": PASSWORD, "touch": its.touch()},
            "an app password": {"identifier": handle, "password": app, "touch": ""},
            "an app password and a touch": {"identifier": handle, "password": app, "touch": key.touch()},
        }
        told = []
        for name, fields in tries.items():
            for path in (PAGE, "/account"):
                _, text, _ = await self.form(path, **fields)
                # What somebody has typed themselves comes back in the field.
                told += [(name, path)] if "address of this account" in text or ("seen@mail.test" in text and "@" not in fields["identifier"]) else []
        for name, fields in (("another's ticket", {"ticket": other_ticket}), ("no ticket", {"ticket": "x"}), ("a ticket for another", {"ticket": other_ticket, "identifier": handle})):
            for path, more in ((PAGE + "/add", {"touch": its.touch()}), (PAGE + "/remove", {"key": id_of(key)})):
                _, text, _ = await self.form(path, **fields, **more)
                told += [(name, path)] if "seen@mail.test" in text else []
        for token in (None, before["accessJwt"], "x"):
            answer = await self.ask(self.next_address(), "/operator/yubikeys", token=token, verb="GET")
            told += [("the operator's list", answer.status)] if answer.status == 200 or b"mail.test" in answer.body else []
        _, text, _ = await self.form(PAGE, identifier=handle, password=PASSWORD, touch=key.touch())
        self.held("nobody but its owner and the operator sees the address", not told and "seen@mail.test" in text, told)


ATTACKS = ["every_order", "two_lines_of_this_one", "a_kept_line", "the_shut_account", "whose_address"]


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("program", type=pathlib.Path)
    parser.add_argument("--older", type=pathlib.Path, required=True)
    parser.add_argument("--only", choices=ATTACKS)
    arguments = parser.parse_args()
    holes = steps = bad = 0
    for name in ATTACKS:
        if arguments.only not in (None, name):
            continue
        print(f"---- {name}", flush=True)
        run = Epochs(arguments.program.resolve(), arguments.older.resolve())
        await run.begin()
        try:
            await run.stop()
            run.server.environment |= {"DIAMONDBACK_OAUTH": "true"}
            await run.start()
            await getattr(run, name)()
        except Exception as error:  # noqa: BLE001
            run.bad += 1
            print(f"WRONG  {name} broke off: {type(error).__name__}: {error} (line {error.__traceback__.tb_next and error.__traceback__.tb_next.tb_lineno})")
        finally:
            run.server.signal(signal.SIGKILL)
            await run.server.end()
        holes, steps, bad = holes + run.holes, steps + run.steps, bad + run.bad
    print(f"{steps} checks, {holes} holes, {bad} wrong")
    sys.exit(1 if holes or bad else 0)


if __name__ == "__main__":
    asyncio.run(main())
