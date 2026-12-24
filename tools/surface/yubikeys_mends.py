#!/usr/bin/env python3
"""Attacks on what ends with a key, and after a program from before there were any: against the real program, as in yubikeys_attacks.py.

    tools/surface/yubikeys_mends.py PROGRAM --older OLD [--only NAME]

"HOLE" is something that a thief keeps, or a server that doesn't start for a reason that it should bear. The exit status is 1 if there is any.
"""

import argparse
import asyncio
import pathlib
import random
import re
import resource
import shutil
import signal
import subprocess
import sys
import time
import urllib.parse

import yubikeys
from yubikeys import PAGE, PASSWORD, S, Client
from yubikeys_attacks import Attacks

from grants import APPS, DOCUMENTS, App, Grant, why  # noqa: E402, I001  (yubikeys puts its folder on the path)

THEIRS = "the thief's"
R, A = "com.atproto.repo.", "com.atproto.admin."


def id_of(key):
    return key.public.translate(yubikeys.MODHEX)


class Mends(Attacks):
    async def to_the_older(self):
        await self.stop()
        self.server.binary = self.older
        for name in self.yubico:
            self.server.environment.pop(name, None)
        await self.start()

    def back_here(self):
        self.server.binary = self.binary
        self.server.environment |= self.yubico

    async def back(self):
        await self.stop()
        self.back_here()
        await self.start()

    async def alive(self, session):
        """How many of its tokens are good for something."""
        good = (await self.ask(self.next_address(), S + "getSession", token=session["accessJwt"], verb="GET")).status == 200
        return good + ((await self.ask(self.next_address(), S + "refreshSession", token=session["refreshJwt"])).status == 200)

    async def mail_reset(self, name, password=THEIRS):
        await self.ask(self.next_address(), S + "requestPasswordReset", {"email": f"{name}@mail.test"})
        return await self.ask(self.next_address(), S + "resetPassword", {"token": self.world.resets[f"{name}@mail.test"], "password": password})

    # ---- The start after an older program

    async def kills_at_the_start(self):
        """Thirty accounts got a new password there. The newer one is killed again and again while it ends what began with those."""
        people = [(name, *(await self.person(name))) for name in (f"many{number}" for number in range(30))]
        await self.to_the_older()
        got = {}
        for name, handle, *_ in people:
            assert (await self.mail_reset(name)).status == 200
            session = (await self.enter(handle, password=THEIRS)).json()
            app = (await self.ask(self.next_address(), S + "createAppPassword", {"name": "x"}, session["accessJwt"])).json()["password"]
            got[handle] = session, app, (await self.enter(handle, password=app)).json()
        await self.stop()
        self.back_here()
        ended = lambda: self.server.log.read_text().count("got a new password from an older program")  # noqa: E731
        folders, kept = ("data", "backup"), yubikeys.SCRATCH / "of-the-older"
        for one in folders:
            shutil.copytree(yubikeys.SCRATCH / one, kept / one)
        middle = []
        # A machine that has much else to do may let the server get through before the kill comes. Then it begins with the same data once more.
        for attempt in range(20):
            for one in folders if attempt else ():
                shutil.rmtree(yubikeys.SCRATCH / one)
                shutil.copytree(kept / one, yubikeys.SCRATCH / one)
            seen = [ended()]
            for _ in range(60):
                wanted, until = ended() + random.randrange(1, 4), time.monotonic() + 10
                await self.server.begin()
                # Nobody else has anything to do meanwhile, and each account takes only a moment.
                while ended() < wanted and time.monotonic() < until:
                    pass
                self.server.signal(signal.SIGKILL)
                await self.server.end()
                seen.append(ended())
                # The rest of them is ended, if not all of them said so.
                if seen[-1] == seen[-2]:
                    break
            middle += [count - seen[0] for count in seen[1:] if 0 < count - seen[0] < len(people)]
            if len(middle) > 3:
                break
        shutil.rmtree(kept)
        await self.start()
        left = [handle for handle, (session, app, by_app) in got.items() if await self.alive(session) or await self.alive(by_app) or (await self.enter(handle, password=app)).status == 200]
        alone = [handle for handle in got if (await self.enter(handle, password=THEIRS)).status == 200]
        touched = [handle for _, handle, key, *_ in people if (await self.enter(handle, key.touch(), password=THEIRS)).status != 200]
        self.held(f"{len(middle)} kills in the middle of it leave nothing", not left and not alone and not touched and len(middle) > 3, (left, alone, touched, middle))
        # The line comes before the write, so an account can be named twice, and a number of lines would say nothing.
        lines = [line for line in self.server.log.read_text().splitlines() if "got a new password from an older program" in line]
        silent = [handle for handle in got if not any(f"({handle})" in line for line in lines)]
        self.held("and the log names each of them", not silent, (len(lines), silent))

    async def all_that_began_there(self):
        """Every kind of thing that somebody can get there with the password alone."""
        handle, key, before, ticket = await self.person("trip")
        did = before["did"]
        self.server.environment["DIAMONDBACK_OAUTH"] = "true"
        await self.to_the_older()
        assert (await self.mail_reset("trip")).status == 200
        session = (await self.enter(handle, password=THEIRS)).json()
        token = session["accessJwt"]
        client = Client(self.server.port, self.next_address())
        client.nonce = None
        grants = []
        for app in (APPS[1], APPS[3]):
            self.world.documents.update(DOCUMENTS)
            grant = Grant(app)
            grant.is_for(await grant.push(client), handle, THEIRS)
            grant.fields["code"] = grant.code_in(await grant.say_yes(client))
            assert grant.fields["code"]
            grants.append(grant)
        used = await grants[0].exchange(client)
        assert used.status == 200, used.body
        used = used.json()
        client.close()
        me = "did:web:pds.test"
        until = int(time.time()) + 3000
        services = []
        for method in (R + "uploadBlob", S + "createAccount"):
            path = "/xrpc/" + S + "getServiceAuth?" + urllib.parse.urlencode({"aud": me, "lxm": method, "exp": until})
            answer = await self.ask(self.next_address(), path, token=token, verb="GET")
            services.append(answer.json().get("token") if answer.status == 200 else None)
        codes = {}
        for method in ("com.atproto.identity.requestPlcOperationSignature", S + "requestAccountDelete", S + "requestEmailConfirmation"):
            answer = await self.ask(self.next_address(), method, b"", token)
            codes[method] = answer.status, self.world.mails.get("trip@mail.test")
        assert codes[S + "requestAccountDelete"][0] == 200
        await self.ask(self.next_address(), S + "requestPasswordReset", {"email": "trip@mail.test"})
        reset = self.world.resets["trip@mail.test"]
        check = await self.ask(self.next_address(), R + "uploadBlob", b"x", services[0], kind="text/plain")
        print(f"note  there: service tokens {[bool(one) for one in services]}, uploadBlob by one {check.status}, codes {[status for status, _ in codes.values()]}")
        await self.back()

        client = Client(self.server.port, self.next_address())
        client.nonce = None
        good = {"the session": await self.alive(session), "the one from before": await self.alive(before)}
        good["an app's refresh"] = (await grants[0].refreshes(client, used["refresh_token"])).status == 200
        good["an app's access"] = (await grants[0].ask(client, "GET", "/xrpc/" + S + "getSession", access=used["access_token"])).status == 200
        good["an app's waiting code"] = (await grants[1].exchange(client)).status == 200
        client.close()
        good["a service token for here"] = (await self.ask(self.next_address(), R + "uploadBlob", b"x", services[0], kind="text/plain")).status == 200
        good["the page"] = (await self.form(PAGE + "/remove", ticket=ticket, key=id_of(key)))[0] == 200
        good["a mailed code for a password"] = (await self.ask(self.next_address(), S + "resetPassword", {"token": reset, "password": "x y z"})).status == 200
        deleted = await self.ask(self.next_address(), S + "deleteAccount", {"did": did, "password": THEIRS, "token": codes[S + "requestAccountDelete"][1]})
        good["a mailed code to delete it"] = deleted.status == 200
        mine = (await self.enter(handle, key.touch(), password=THEIRS)).json()
        signed = await self.ask(self.next_address(), "com.atproto.identity.signPlcOperation", {"token": codes["com.atproto.identity.requestPlcOperationSignature"][1]}, mine["accessJwt"])
        good["a mailed code for the DID"] = signed.status == 200
        self.held("nothing that began there is good here", not any(good.values()), [name for name, is_good in good.items() if is_good])

    async def the_address(self):
        """There the thief also changes the address, with a code from the owner's mailbox. What is that worth here, and can the owner mend it?"""
        handle, key, before, _ = await self.person("moved")
        await self.to_the_older()
        assert (await self.mail_reset("moved")).status == 200
        session = (await self.enter(handle, password=THEIRS)).json()
        token = session["accessJwt"]
        await self.ask(self.next_address(), S + "requestEmailConfirmation", b"", token)
        confirmed = await self.ask(self.next_address(), S + "confirmEmail", {"email": "moved@mail.test", "token": self.world.mails["moved@mail.test"]}, token)
        await self.ask(self.next_address(), S + "requestEmailUpdate", b"", token)
        changed = await self.ask(self.next_address(), S + "updateEmail", {"email": "thief@mail.test", "token": self.world.mails["moved@mail.test"]}, token)
        await self.ask(self.next_address(), S + "requestEmailConfirmation", b"", token)
        again = await self.ask(self.next_address(), S + "confirmEmail", {"email": "thief@mail.test", "token": self.world.mails["thief@mail.test"]}, token)
        assert (confirmed.status, changed.status, again.status) == (200, 200, 200), (confirmed.body, changed.body, again.body)
        await self.back()

        owner = await self.enter(handle, key.touch(), password=THEIRS)
        assert owner.status == 200
        reset = await self.mail_reset("thief", "another")
        out = await self.alive(owner.json())
        alone = (await self.enter(handle, password="another")).status
        _, _, page = await self.form(PAGE, identifier=handle, password="another", touch="")
        asks = await self.ask(self.next_address(), S + "deleteAccount", {"did": before["did"], "password": "another", "token": "AAAAA-AAAAA"})
        self.held("whoever has the address gets a new password, and with it nobody in", (alone, page) == (401, None) and asks.status >= 400, (alone, asks.status))
        print(f"note  but they can sign the owner out as often as they like: reset {reset.status}, the owner's tokens that go on {out}")
        mine = (await self.enter(handle, key.touch(), password="another")).json()["accessJwt"]
        mends = await self.ask(self.next_address(), S + "updateEmail", {"email": "moved@mail.test"}, mine)
        print(f"note  the owner puts the address back by themselves: {mends.status} {mends.error}")
        by_operator = await self.ask(self.next_address(), A + "updateAccountEmail", {"account": before["did"], "email": "moved@mail.test"}, self.server.admin)
        print(f"note  the operator does: {by_operator.status}")

    async def a_first_key_after_the_trip(self):
        """Without a key nothing ends at the start. The first one ends it."""
        handle, _, _, _ = await self.person("late", has_key=False)
        await self.to_the_older()
        session = (await self.enter(handle)).json()
        await self.back()
        went_on = (await self.ask(self.next_address(), S + "refreshSession", token=session["refreshJwt"])).json()
        key = self.world.new_key()
        _, _, ticket = await self.form(PAGE, identifier=handle, password=PASSWORD, touch="")
        assert (await self.form(PAGE + "/add", ticket=ticket, touch=key.touch()))[0] == 200
        left = await self.alive(session) + await self.alive(went_on)
        self.held("the first key ends a session from there", left == 0 and (await self.enter(handle)).status == 401, left)

    async def two_trips(self):
        """Back and forth, with a touch in between, and a new password each time or only the second time."""
        handle, key, _, _ = await self.person("twice")
        left = []
        for number in range(4):
            await self.to_the_older()
            session = None
            if number % 2:
                assert (await self.mail_reset("twice", f"{THEIRS} {number}")).status == 200
                session = (await self.enter(handle, password=f"{THEIRS} {number}")).json()
            else:
                left += [f"in there without a new password, {number}"] if (await self.enter(handle, password=f"{THEIRS} {number - 1}" if number else PASSWORD)).status == 200 else []
            await self.back()
            password = f"{THEIRS} {number if number % 2 else number - 1}" if number else PASSWORD
            left += [f"alone {number}"] if (await self.enter(handle, password=password)).status == 200 else []
            left += [f"no touch {number}"] if (await self.enter(handle, key.touch(), password=password)).status != 200 else []
            left += [f"session {number}"] if session and await self.alive(session) else []
        self.held("four trips leave nothing", not left, left)

    async def back_to_a_copy(self):
        """docs/DOCKER.md, "An update, and the way back": the data from before are put in the place of what the older program wrote. A token of the thief's from there names an epoch that comes again here."""
        handle, key, _, _ = await self.person("copy")
        other = self.world.new_key()
        _, _, ticket = await self.form(PAGE, identifier=handle, password=PASSWORD, touch=key.touch())
        assert (await self.form(PAGE + "/add", ticket=ticket, touch=other.touch()))[0] == 200
        await self.stop()
        data, copy = yubikeys.SCRATCH / "data", yubikeys.SCRATCH / "copy"
        shutil.copytree(data, copy)
        self.server.binary = self.older
        for name in self.yubico:
            self.server.environment.pop(name, None)
        await self.start()
        assert (await self.mail_reset("copy")).status == 200
        session = (await self.enter(handle, password=THEIRS)).json()
        await self.stop()
        shutil.rmtree(data)
        copy.rename(data)
        self.back_here()
        # As `docker compose run --rm do back` has it.
        ran = subprocess.run([self.binary, "renumber", "--old-has-ended", str(data)], env=self.server.environment, capture_output=True, text=True, timeout=60)
        assert ran.returncode == 0, ran.stdout + ran.stderr
        await self.start()
        first = await self.alive(session)
        _, _, ticket = await self.form(PAGE, identifier=handle, password=PASSWORD, touch=key.touch())
        assert (await self.form(PAGE + "/remove", ticket=ticket, key=id_of(other)))[0] == 200
        made = await self.ask(self.next_address(), S + "createAppPassword", {"name": "for good"}, session["accessJwt"])
        by_app = (await self.enter(handle, password=made.json()["password"])).status if made.status == 200 else None
        self.held("a token from a time that was taken back doesn't come to life again", first == 0 and made.status != 200, (first, made.status, by_app))

    async def a_way_back_that_is_cut_off(self):
        """`renumber` is killed at some moment, and then a server starts with what is there. If it does, nobody who was signed in may still be, and the app password goes on. A folder that nothing was done to yet has no such file, and
        there the server is right to start as if nothing had been."""
        handle, _, session, _ = await self.person("cut")
        app = (await self.ask(self.next_address(), S + "createAppPassword", {"name": "phone"}, session["accessJwt"])).json()["password"]
        await self.stop()
        kept, folders = yubikeys.SCRATCH / "kept", ("data", "backup")
        for one in folders:
            shutil.copytree(yubikeys.SCRATCH / one, kept / one)
        words, took = [self.binary, "renumber", "--old-has-ended", str(yubikeys.SCRATCH / "data")], None
        halfway = begun = 0
        alive, shut = [], []
        for number in range(16):
            for one in folders:
                shutil.rmtree(yubikeys.SCRATCH / one)
                shutil.copytree(kept / one, yubikeys.SCRATCH / one)
            since = time.monotonic()
            ran = subprocess.Popen(words, env=self.server.environment, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            if took is None:
                assert ran.wait(60) == 0
                took = time.monotonic() - since
            else:
                await asyncio.sleep(took * (0.3 + 0.7 * random.random()))
                ran.kill()
                ran.wait()
            is_halfway = (yubikeys.SCRATCH / "data/store/RESTORED").exists()
            halfway += is_halfway
            if await self.server.start() is None:
                assert is_halfway, "it doesn't start"
                continue
            if is_halfway or number == 0:
                begun += 1
                if await self.alive(session):
                    alive.append(number)
                if (await self.enter(handle, password=app)).status != 200:
                    shut.append(number)
            self.server.signal(signal.SIGTERM)
            await self.server.end()
        shutil.rmtree(kept)
        await self.server.start()
        print(f"note  killed halfway {halfway} times, and a server began with {begun - 1} of those")
        self.held("a way back that was cut off ends all sessions, and leaves app passwords", begun > 1 and not alive and not shut, (halfway, begun, alive, shut))

    # ---- A start that is held up

    async def a_full_disk_at_the_start(self):
        """Nothing can be written, so nothing can be ended: then nobody may be let in. Once there is room it goes on."""
        handle, key, _, _ = await self.person("full")
        await self.to_the_older()
        assert (await self.mail_reset("full")).status == 200
        session = (await self.enter(handle, password=THEIRS)).json()
        await self.stop()
        self.back_here()

        def no_room():
            signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
            resource.setrlimit(resource.RLIMIT_FSIZE, (0, resource.RLIM_INFINITY))

        self.server.prepare = no_room
        said = len(self.server.log.read_text())
        try:
            starts = await asyncio.wait_for(self.server.start(), 45)
        except TimeoutError:
            starts = "waits"
        self.server.signal(signal.SIGKILL)
        await self.server.end()
        self.server.prepare = None
        await self.start()
        self.held("a full disk at the start lets nobody in", starts in (None, "waits") and await self.alive(session) == 0, (starts, self.server.log.read_text()[said:][:300]))

    async def loses_its_files(self, before):
        """Stops the server and takes the files of this account away. Gives its number in their names, and what they were."""
        text = "x" * 90_000
        client = Client(self.server.port, self.next_address())
        made = []
        for at in range(1200):
            body = {"repo": before["did"], "collection": "com.example.note", "record": {"$type": "com.example.note", "text": text + str(at)}}
            answer = await client.ask("POST", "/xrpc/" + R + "createRecord", body, before["accessJwt"])
            assert answer.status == 200, answer.body
            made.append(answer.json()["uri"].rpartition("/")[2])
        # A repository that comes as a whole gets files of its own.
        car = await client.ask("GET", "/xrpc/com.atproto.sync.getRepo?did=" + before["did"])
        for rkey in made:
            answer = await client.ask("POST", "/xrpc/" + R + "deleteRecord", {"repo": before["did"], "collection": "com.example.note", "rkey": rkey}, before["accessJwt"])
            assert answer.status == 200, answer.body
        came = await client.ask("POST", "/xrpc/" + R + "importRepo", car.body, before["accessJwt"], kind="application/vnd.ipld.car")
        assert came.status == 200, came.body
        client.close()
        accounts = yubikeys.SCRATCH / "data/store/accounts"
        for _ in range(300):
            files = [file for file in accounts.rglob("*") if file.is_file()]
            if files:
                break
            await asyncio.sleep(0.2)
        await self.stop()
        files = sorted((file for file in accounts.rglob("*") if file.is_file()), key=lambda file: file.stat().st_size)
        print("note  files", [(file.name, file.stat().st_size) for file in files][-6:])
        big = files[-1]
        number = big.name.split("-")[0]
        tops = [file for file in files if file.name.startswith(number)]
        kept = [(file, file.read_bytes()) for file in tops]
        for file in tops:
            file.unlink()
        return number, kept

    async def a_file_that_is_damaged(self):
        """One account's file is gone, of somebody who has a key and was never at the older program. All others are to go on."""
        handle, key, before, _ = await self.person("broken")
        other, its, _, _ = await self.person("whole")
        number, kept = await self.loses_its_files(before)
        said = len(self.server.log.read_text())
        starts = await self.server.start()
        found = starts is not None and (await self.enter(other, its.touch())).status
        self.held("one account whose file is gone doesn't keep all others out", found == 200, (found, self.server.log.read_text()[said:][-300:]))
        self.held("the log names it, and speaks of no password", f"ACCOUNT {int(number, 16)} ({before['did']}) HAS A YUBIKEY, AND SOMETHING OF IT CAN'T BE READ" in self.server.log.read_text()[said:] and "got a new password" not in self.server.log.read_text()[said:], self.server.log.read_text()[said:][-600:])
        for file, content in kept:
            file.write_bytes(content)
        ways = [
            (await self.enter(handle)).status, (await self.enter(handle, key.touch())).status, await self.alive(before),
            (await self.form(PAGE, identifier=handle, password=PASSWORD, touch=key.touch()))[0],
        ]  # fmt: skip
        self.held("nobody gets in there before the next start, though its files are back", 200 not in ways and not ways[2], ways)
        old = self.server.process
        if old.returncode is None:
            self.server.signal(signal.SIGTERM)
            await self.server.end()
        await self.start()
        self.held("and with the file it is as before", (await self.enter(handle)).status == 401 and (await self.enter(handle, key.touch())).status == 200)

    # ---- A key that goes

    async def two_pages(self):
        """The owner removes the stolen key while the thief, with that key, adds one, removes the owner's, signs in and refreshes, all at once."""
        bad, outcomes = [], {}
        for number in range(25):
            handle, stolen, _, ticket = await self.person(f"race{number}")
            mine, new = self.world.new_key(), self.world.new_key()
            assert (await self.form(PAGE + "/add", ticket=ticket, touch=mine.touch()))[0] == 200
            session = (await self.enter(handle, stolen.touch())).json()
            _, _, theirs = await self.form(PAGE, identifier=handle, password=PASSWORD, touch=stolen.touch())
            _, _, ticket = await self.form(PAGE, identifier=handle, password=PASSWORD, touch=mine.touch())
            attack = [self.form(PAGE + "/add", ticket=theirs, touch=new.touch()), self.enter(handle, stolen.touch()), self.ask(self.next_address(), S + "refreshSession", token=session["refreshJwt"])]
            if number % 2:
                attack.append(self.form(PAGE + "/remove", ticket=theirs, key=id_of(mine)))
            removal = self.form(PAGE + "/remove", ticket=ticket, key=id_of(stolen))
            jobs = [removal, *attack]
            order = random.sample(range(len(jobs)), len(jobs))
            answers = dict(zip(order, await asyncio.gather(*[jobs[at] for at in order]), strict=True))
            status, page, fresh = answers[0]
            outcomes[status] = outcomes.get(status, 0) + 1
            if status != 200:
                continue
            listed = id_of(new) in page
            can = (await self.enter(handle, new.touch())).status == 200
            tokens = await self.alive(session) + sum([await self.alive(one.json()) for one in answers.values() if not isinstance(one, tuple) and one.status == 200])
            tickets = [one[2] for at, one in answers.items() if isinstance(one, tuple) and at and one[2]] + [theirs]
            open_ = sum([(await self.form(PAGE + "/add", ticket=one, touch=self.world.new_key().touch()))[0] == 200 for one in tickets if one != fresh])
            by_stolen = (await self.enter(handle, stolen.touch())).status == 200
            if can and not listed or tokens or open_ or by_stolen:
                bad.append((number, can, listed, tokens, open_, by_stolen))
        self.held("a removal that is done leaves the thief nothing that its page doesn't show", not bad and outcomes.get(200, 0) > 5, (bad, outcomes))

    async def while_yubico_waits(self):
        """A touch of the stolen key is on its way to Yubico while that key goes: by the page, and by the operator, one key and all."""
        bad = []
        for how in ("page", "one", "all"):
            handle, stolen, _, ticket = await self.person(f"wait{how}")
            mine = self.world.new_key()
            assert (await self.form(PAGE + "/add", ticket=ticket, touch=mine.touch()))[0] == 200
            _, _, ticket = await self.form(PAGE, identifier=handle, password=PASSWORD, touch=mine.touch())
            _, _, theirs = await self.form(PAGE, identifier=handle, password=PASSWORD, touch=stolen.touch())
            self.world.is_there.clear()
            new = self.world.new_key()
            waiting = [asyncio.create_task(one) for one in (self.enter(handle, stolen.touch()), self.form(PAGE, identifier=handle, password=PASSWORD, touch=stolen.touch()), self.form(PAGE + "/add", ticket=theirs, touch=new.touch()))]
            await asyncio.sleep(1)
            if how == "page":
                done = (await self.form(PAGE + "/remove", ticket=ticket, key=id_of(stolen)))[0]
            else:
                body = {"account": handle} | ({"key": id_of(stolen)} if how == "one" else {})
                done = (await self.ask(self.next_address(), "/operator/yubikeys/remove", body, self.server.admin)).status
            assert done == 200 and not any(one.done() for one in waiting)
            self.world.is_there.set()
            entered, page, added = await asyncio.gather(*waiting)
            # With no key left the password is enough, so what comes then is no way around.
            if how != "all" and (entered.status == 200 or page[2]):
                bad.append((how, entered.status, page[0]))
            if added[0] == 200:
                bad.append((how, "added"))
            print(f"note  {how}: {entered.status}, page {page[0]} {bool(page[2])}, adding {added[0]}")
        self.held("a touch that waits is worth nothing once its key is gone", not bad, bad)

    # ---- Yubico's host

    async def other_spellings(self):
        """An app, a DID, a handle, with that host in every spelling. What the server asks its proxy for is printed: the proxy is the second wall."""
        usual, asked = self.world.answer, []

        def answer(method, target, body):
            if re.search("yubi", urllib.parse.unquote(target), re.IGNORECASE) and not target.startswith("http://egress"):
                asked.append(target)
                return 200, {"id": "x"}, ""
            return usual(method, target, body)

        self.world.answer = answer
        end = "/wsapi/2.0/verify"
        hosts = ["api.yubico.com", "API.YUBICO.COM", "api.yubico.com.", "api.yubico.com..", "api.yubico.com:443", "api.yubico.com:0443", "api.yubico.com.:443", "a@api.yubico.com", "a:b@api.yubico.com", "x.zz@api.yubico.com:443", "api%2Eyubico.com", "%61pi.yubico.com",
                 "api\u3002yubico.com", "api.yubi\u200dco.com", "\uff41pi.yubico.com", "api.yubico.com\\.zz", "zz\\@api.yubico.com", "api.yubico.com\t", "api.yub\nico.com", "[::ffff:1.2.3.4]", "x.api.yubico.com", "api.yubico.com%00.zz", "api.yubico.com;.zz", "xapi.yubico.com"]  # fmt: skip
        try:
            for host in hosts:
                app = App(1)
                app.id, app.redirect = f"https://{host}{end}", f"https://{host}/cb"
                client = Client(self.server.port, self.next_address())
                client.nonce = None
                why(await Grant(app).push(client))
                client.close()
                plain = urllib.parse.quote(host, safe="")
                for path in (f"com.atproto.identity.resolveDid?did=did:web:{plain}", f"com.atproto.identity.resolveDid?did=did:web:{urllib.parse.quote(plain, safe='')}", f"com.atproto.identity.resolveHandle?handle={plain}", f"com.atproto.identity.resolveIdentity?identifier={plain}"):
                    client = Client(self.server.port, self.next_address())
                    await client.ask("GET", "/xrpc/" + path)
                    client.close()
        finally:
            self.world.answer = usual
        others = {one for one in asked if "//xapi.yubico.com/" not in one}
        self.held("no spelling of Yubico's host gets as far as the proxy, and another host does", not others and len(others) < len(set(asked)), (sorted(others), len(set(asked))))

    async def a_backup_of_an_older_program(self):
        """The older program wrote the backup too, with the new password in it."""
        handle, key, _, _ = await self.person("saved")
        await self.to_the_older()
        assert (await self.mail_reset("saved")).status == 200
        session = (await self.enter(handle, password=THEIRS)).json()
        app = (await self.ask(self.next_address(), S + "createAppPassword", {"name": "x"}, session["accessJwt"])).json()["password"]
        for _ in range(3000):
            state = (await self.client.ask("GET", "/operator/backup", token=self.server.admin)).json()["backups"][0]
            if state["state"] == "well" and state["bytesAtRisk"] == 0:
                break
            await asyncio.sleep(0.01)
        await self.stop()
        self.back_here()
        words = {name: value for name, value in self.server.environment.items() if name.endswith(("ROTATION_KEY", "SESSION_SECRET", "ADMIN_PASSWORD", "BACKUP_FOLDER", "BACKUP_KEY"))}
        ran = subprocess.run([self.binary, "restore", "--no-wait", str(yubikeys.SCRATCH / "again")], env=words, capture_output=True, text=True, timeout=60)
        assert ran.returncode == 0, ran.stdout + ran.stderr
        shutil.rmtree(yubikeys.SCRATCH / "data")
        (yubikeys.SCRATCH / "again").rename(yubikeys.SCRATCH / "data")
        await self.start()
        found = await self.alive(session), (await self.enter(handle, password=app)).status, (await self.enter(handle, password=THEIRS)).status, (await self.enter(handle, key.touch(), password=THEIRS)).status
        self.held("restored from there it takes the touch, and nothing goes on", found == (0, 401, 401, 200), found)


ATTACKS = [
    "kills_at_the_start", "all_that_began_there", "the_address", "a_first_key_after_the_trip", "two_trips", "back_to_a_copy", "a_full_disk_at_the_start", "two_pages", "while_yubico_waits",
    "a_way_back_that_is_cut_off", "other_spellings", "a_backup_of_an_older_program", "a_file_that_is_damaged",
]  # fmt: skip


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
        # Each has data of its own: some of them put other data in their place.
        run = Mends(arguments.program.resolve(), arguments.older.resolve())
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
