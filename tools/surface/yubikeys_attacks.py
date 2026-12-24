#!/usr/bin/env python3
"""Attacks on the YubiKeys, against the real program: somebody who knows a password, and has no key, tries to get in all the same.

    tools/surface/yubikeys_attacks.py PROGRAM [--older OLD] [--only NAME]

What works in general is in yubikeys.py. Here is what a thief does: many requests at once while the first key is added, forged and broken answers in Yubico's place, a disk that takes nothing, wrong
codes from many addresses, an app whose name is Yubico's address, and a way back to a program from before there were YubiKeys (OLD). Each attack has an account of its own. "HOLE" is something that
the thief has got. The exit status is 1 if there is any. All servers are stand-ins on loopback, as in yubikeys.py.
"""

import argparse
import asyncio
import base64
import collections
import hashlib
import hmac
import html
import os
import pathlib
import re
import resource
import secrets
import shutil
import signal
import socket
import statistics
import sys
import tempfile
import time
import urllib.parse

import yubikeys
from yubikeys import PAGE, PASSWORD, PLACE, S, Client, YubiKeys

from grants import App, Grant, why  # noqa: E402, I001  (yubikeys puts its folder on the path)

LISTS = "/account"


class Attacks(YubiKeys):
    holes = used = 0

    def next_address(self):
        """One that has used up nothing. The limits are on, and an attack that they stop here would say nothing."""
        self.used += 1
        return f"10.2.{self.used // 250}.{self.used % 250 + 1}"

    def held(self, what, is_held, about=""):
        self.steps += 1
        if not is_held:
            self.holes += 1
        print(f"{'held' if is_held else 'HOLE'}  {what}{f': {about}' if about != '' else ''}", flush=True)

    async def ask(self, address, method, body=None, token=None, verb="POST", **more):
        client = Client(self.server.port, address)
        try:
            return await client.ask(verb, method if method.startswith("/") else "/xrpc/" + method, body, token, **more)
        finally:
            client.close()

    async def form_from(self, address, path, **fields):
        """As `form`, on a connection of its own."""
        head = ["Origin: https://pds.test", "Sec-Fetch-Site: same-origin"]
        answer = await self.ask(address, path, urllib.parse.urlencode(fields).encode(), kind="application/x-www-form-urlencoded", more=head)
        text = html.unescape(answer.body.decode())
        ticket = re.search('name="ticket" value="([^"]+)"', text)
        return answer.status, text, ticket and ticket[1]

    async def form(self, path, **fields):
        return await self.form_from(self.next_address(), path, **fields)

    async def enter(self, name, code="", address=None, password=PASSWORD):
        return await self.ask(address or self.next_address(), S + "createSession", {"identifier": name, "password": password, "authFactorToken": code})

    async def person(self, name, has_key=True):
        """With the key, a session that took a touch, and a ticket for the page."""
        made = await self.ask(self.next_address(), S + "createAccount", {"handle": f"{name}.pds.test", "email": f"{name}@mail.test", "password": PASSWORD})
        assert made.status == 200, made.body
        handle = f"{name}.pds.test"
        if not has_key:
            return handle, None, made.json(), None
        key = self.world.new_key()
        _, _, ticket = await self.form(PAGE, identifier=handle, password=PASSWORD, touch="")
        status, text, ticket = await self.form(PAGE + "/add", ticket=ticket, name="", touch=key.touch())
        assert status == 200, text
        session = await self.enter(handle, key.touch())
        assert session.status == 200, session.body
        return handle, key, session.json(), ticket

    # ---- Attacks

    async def first_key_in_a_crowd(self):
        """Hundreds begin with the password alone while the first key is added: sessions, the tickets of both lists, app passwords, refreshes. None may be good afterwards, but for app passwords made before."""
        alive, before, tickets_alive = 0, 0, 0
        for number in range(6):
            handle, _, session, _ = await self.person(f"crowd{number}", has_key=False)
            key = self.world.new_key()
            _, _, ticket = await self.form(PAGE, identifier=handle, password=PASSWORD, touch="")
            got, tickets, is_over = [], [], asyncio.Event()

            async def thief(at, handle=handle, session=session, got=got, tickets=tickets, is_over=is_over):
                token = session["refreshJwt"]
                while not is_over.is_set():
                    match at % 3:
                        case 0:
                            answer = await self.enter(handle, address=f"10.3.{at}.1")
                            if answer.status == 200:
                                got.append(answer.json())
                        case 1:
                            answer = await self.ask(f"10.3.{at}.1", S + "refreshSession", token=token)
                            if answer.status == 200:
                                got.append(answer.json())
                                token = answer.json()["refreshJwt"]
                        case 2:
                            _, _, its = await self.form_from(f"10.3.{at}.1", PAGE, identifier=handle, password=PASSWORD, touch="")
                            if its:
                                tickets.append(its)

            thieves = [asyncio.create_task(thief(at)) for at in range(30)]
            await asyncio.sleep(0.6)
            client = Client(self.server.port, self.next_address())
            head = ["Origin: https://pds.test", "Sec-Fetch-Site: same-origin"]
            for _ in range(5):
                added = await client.ask("POST", PAGE + "/add", urllib.parse.urlencode({"ticket": ticket, "touch": key.touch()}).encode(), kind="application/x-www-form-urlencoded", more=head)
                if added.status == 200:
                    break
            assert added.status == 200, added.body
            await asyncio.sleep(0.6)
            is_over.set()
            await asyncio.gather(*thieves)
            before += len(got) + len(tickets)
            for its in got:
                alive += (await self.ask(self.next_address(), S + "getSession", token=its["accessJwt"], verb="GET")).status == 200
                alive += (await self.ask(self.next_address(), S + "refreshSession", token=its["refreshJwt"])).status == 200
            for its in tickets:
                status, _, _ = await self.form(PAGE + "/remove", ticket=its, key=key.public.translate(yubikeys.MODHEX))
                tickets_alive += status == 200
            answer = await self.enter(handle)
            alive += answer.status == 200
        self.held("the first key while 30 others sign in, refresh and open the page", before > 100 and alive == tickets_alive == 0, f"{before} things got before, {alive} sessions and {tickets_alive} tickets good after")

    async def other_names(self):
        """The same account by its DID, its address, and in capitals, on every way in."""
        handle, _, session, _ = await self.person("names")
        in_ = []
        for name in (handle, handle.upper(), session["did"], "names@mail.test", "NAMES@mail.test", "@" + handle, " " + handle):
            for code in (None, "", " ", "-", "\u0000", 0, True, ["x"], {"a": 1}, "\u2003", "c" * 44, "x" * 5000):
                answer = await self.ask(self.next_address(), S + "createSession", {"identifier": name, "password": PASSWORD, "authFactorToken": code, "allowTakendown": True})
                in_ += [(name, code)] if answer.status == 200 else []
            for path in (PAGE, LISTS):
                for more in ({}, {"touch": ""}, {"code": ""}, {"code": "x"}, {"touch": "", "code": "AAAAA-AAAAA"}):
                    _, _, ticket = await self.form(path, identifier=name, password=PASSWORD, **more)
                    in_ += [(name, path, more)] if ticket else []
        self.held("no name of the account, and no strange code, is a way around", not in_, in_ or "")

    async def answers_from_elsewhere(self):
        """Somebody sits between this server and Yubico, and has everything but the secret. Or Yubico answers strangely."""
        handle, key, _, _ = await self.person("between")
        sign, reflected, told = self.world.sign, [], []

        def fields_of(target):
            return dict(urllib.parse.parse_qsl(target.removeprefix(PLACE)))

        def lines(said, h=None, end="\r\n"):
            return end.join([f"h={sign(said) if h is None else h}"] + [f"{name}={value}" for name, value in said.items()] + ["", ""]).encode()

        def right(asked, **more):
            return {"t": "x", "otp": asked["otp"], "nonce": asked["nonce"], "sessioncounter": "9", "sessionuse": "9", "status": "OK"} | more

        def reflect(asked):
            # The same key signs our question: its MAC is over id, nonce, otp and timestamp.
            h = asked["h"]
            its = {name: asked[name] for name in ("id", "nonce", "otp", "timestamp")}
            reflected.append(h)
            return lines(its, h) + b"status=OK\r\nsessioncounter=9\r\nsessionuse=9\r\n"

        old = right({"otp": "c" * 44, "nonce": "0" * 32})
        attacks = {
            "unsigned": lambda asked: lines(right(asked), ""),
            "no h": lambda asked: lines(right(asked)).split(b"\r\n", 1)[1],
            "signed with nothing": lambda asked: lines(right(asked), base64.b64encode(hmac.digest(b"", b"&".join(f"{n}={v}".encode() for n, v in sorted(right(asked).items())), hashlib.sha1)).decode()),
            "our own signature back": reflect,
            "our own question back, whole": lambda asked: lines({name: asked[name] for name in ("id", "nonce", "otp", "timestamp")}, asked["h"]),
            "an old yes": lambda asked: lines(old),
            "an old yes with other fields behind it": lambda asked: lines(old) + f"otp={asked['otp']}\r\nnonce={asked['nonce']}\r\n".encode(),
            "other fields before an old yes": lambda asked: f"otp={asked['otp']}\r\nnonce={asked['nonce']}\r\n".encode() + lines(old),
            "two signatures": lambda asked: b"h=AAAA\r\n" + lines(right(asked)),
            "a yes behind a no": lambda asked: lines(right(asked, status="REPLAYED_OTP")) + b"status=OK\r\n",
            "a no in the t": lambda asked: lines({"t": "x&status=OK"} | {n: v for n, v in right(asked).items() if n != "status"}),
            "a no whose signature is a prefix": lambda asked: lines(right(asked), sign(right(asked))[:12]),
            "a yes for another nonce": lambda asked: lines(right(asked, nonce="0" * 32)),
            "a yes for the code in capitals": lambda asked: lines(right(asked, otp=asked["otp"].upper())),
            "a yes without a count": lambda asked: lines({n: v for n, v in right(asked).items() if n != "sessionuse"}),
            "a yes with a count below": lambda asked: lines(right(asked, sessioncounter="0", sessionuse="1")),
            "a count that overflows": lambda asked: lines(right(asked, sessioncounter="99999999999999999999")),
            "a negative count": lambda asked: lines(right(asked, sessioncounter="-1")),
            "longer than 4 KB": lambda asked: lines(right(asked, z="x" * 5000)),
            "lines that end in CR": lambda asked: lines(right(asked), end="\r"),
            "UTF-16": lambda asked: lines(right(asked)).decode().encode("utf-16"),
            "nothing": lambda asked: b"",
        }
        attack, status, more = None, 200, ""
        usual = self.world.answer

        def answer(method, target, body):
            if not target.startswith(PLACE):
                return usual(method, target, body)
            return status, attack(fields_of(target)), more

        self.world.answer = answer
        got_in = []
        try:
            number = 0
            for name, attack in attacks.items():
                number += 1
                answer_ = await self.enter(handle, key.touch(), address=f"10.4.0.{number}")
                told.append((name, answer_.status))
                got_in += [name] if answer_.status == 200 else []
            attack = lambda asked: lines(right(asked))  # noqa: E731
            for status, more in ((201, ""), (204, ""), (302, "Location: https://api.yubico.com/wsapi/2.0/verify?x\r\n"), (400, ""), (500, "")):
                answer_ = await self.enter(handle, key.touch(), address="10.4.1.1")
                got_in += [f"a right answer with a {status}"] if answer_.status == 200 else []
            status, more = 200, ""
            control = await self.enter(handle, key.touch(), address="10.4.1.2")
        finally:
            self.world.answer = usual
        self.held(f"{len(attacks) + 5} answers that aren't Yubico's word, and the right one lets in", not got_in and control.status == 200 and len(reflected) == 1, got_in or collections.Counter(status for _, status in told))

    async def many_at_once(self):
        """One code for many ways in at once, while Yubico calls everything new."""
        handle, key, _, _ = await self.person("once")
        self.world.lies = True
        most = 0
        for round_ in range(10):
            code = key.touch()
            answers = await asyncio.gather(
                *[self.enter(handle, code, address=f"10.5.{round_}.{at}") for at in range(16)],
                *[self.form_from(f"10.5.{round_}.{100 + at}", path, identifier=handle, password=PASSWORD, touch=code) for at in range(16) for path in (PAGE, LISTS)],
            )
            most = max(most, sum(answer[2] is not None if isinstance(answer, tuple) else answer.status == 200 for answer in answers))
        self.world.lies = False
        self.held("one code for 48 at three ways in opens one", most == 1, most)

    async def one_code_two_accounts(self):
        """A key that is registered at two accounts: its code opens one of them at most, by Yubico's word."""
        handle, key, _, _ = await self.person("twin1")
        other, _, _, ticket = await self.person("twin2")
        assert (await self.form(PAGE + "/add", ticket=ticket, touch=key.touch()))[0] == 200
        code = key.touch()
        answers = await asyncio.gather(self.enter(handle, code), self.enter(other, code))
        self.held("one code at two accounts opens one", sum(answer.status == 200 for answer in answers) == 1, [answer.status for answer in answers])

    async def thief_from_everywhere(self):
        """The limits are on. Whoever knows the password sends wrong codes from 60 addresses, and the owner still gets in from another one."""
        handle, key, _, _ = await self.person("flood")
        asked = self.world.asked
        bad = key.public.translate(yubikeys.MODHEX) + "c" * 32

        async def thief(at):
            said = collections.Counter()
            for _ in range(40):
                said[(await self.enter(handle, bad, address=f"10.6.{at}.1")).status] += 1
            return said

        said = sum(await asyncio.gather(*[thief(at) for at in range(60)]), collections.Counter())
        asked = self.world.asked - asked
        owner = await self.enter(handle, key.touch(), address="10.6.200.1")
        self.held("2400 wrong codes from 60 addresses don't keep the owner out", owner.status == 200, f"owner {owner.status}, thief {dict(said)}")
        self.held("and Yubico hears of ten for each address", asked <= 60 * 18, asked)
        same = await self.enter(handle, key.touch(), address="10.6.0.1")
        print(f"note  the owner behind the thief's own address: {same.status}")
        # One network of IPv6 is one client.
        said = collections.Counter([(await self.enter(handle, bad, address=f"2001:db8:0:1::{at:x}")).status for at in range(1, 15)])
        self.held("a /64 counts as one address", said[429] == 4, dict(said))

    async def an_app_named_yubico(self):
        """A stranger names an app whose document is at Yubico's address. Nobody but a key's owner is to have this server ask there."""
        asked, usual, said = [], self.world.answer, []

        def answer(method, target, body):
            if "api.yubico.com" not in target:
                return usual(method, target, body)
            asked.append(target)
            return 200, b"h=x\r\nstatus=OK\r\n", ""

        self.world.answer = answer
        try:
            for name in ("https://api.yubico.com/wsapi/2.0/verify?id=1&nonce=0123456789abcdef&otp=" + "c" * 44, "https://api.yubico.com/wsapi/2.0/verify", "https://api.yubico.com/wsapi/2.0/x.json"):
                app = App(1)
                app.id, app.redirect = name, "https://api.yubico.com/cb"
                client = Client(self.server.port, self.next_address())
                said.append(why(await Grant(app).push(client)))
                client.close()
        finally:
            self.world.answer = usual
        self.held("a stranger can't have this server ask Yubico", not asked, (asked, said))

    async def strangers_learn_nothing(self):
        """With a wrong password: the same words for an account with a key and one without, and the same time."""
        (with_, _, _, _), (without, _, _, _) = await self.person("quiet1"), await self.person("quiet2", has_key=False)
        said, took = {with_: set(), without: set()}, {with_: [], without: []}
        for at in range(40):
            for name in (with_, without):
                for code in ("", "c" * 44):
                    began = time.perf_counter()
                    answer = await self.enter(name, code, address=f"10.8.{at}.1", password="a guess")
                    took[name].append(time.perf_counter() - began)
                    said[name].add((answer.status, answer.body))
                page = await self.form_from(f"10.8.{at}.2", PAGE, identifier=name, password="a guess", touch="c" * 44)
                said[name].add((page[0], page[1].replace(name, "")))
        medians = [statistics.median(took[name]) * 1000 for name in (with_, without)]
        self.held("a wrong password hears the same", said[with_] == said[without], len(said[with_]))
        self.held("and as fast", abs(medians[0] - medians[1]) < 5, "{:.1f} and {:.1f} ms".format(*medians))

    async def app_passwords(self):
        handle, key, session, _ = await self.person("phones")
        made = (await self.ask(self.next_address(), S + "createAppPassword", {"name": "phone", "privileged": True}, session["accessJwt"])).json()["password"]
        app = (await self.enter(handle, password=made)).json()
        got = []
        for method, body in (("createAppPassword", {"name": "more"}), ("requestAccountDelete", None), ("requestEmailUpdate", None), ("updateEmail", {"email": "thief@mail.test"}), ("getAccountInviteCodes", None)):
            answer = await self.ask(self.next_address(), S + method, body, app["accessJwt"], verb="GET" if method.startswith("get") else "POST")
            got.append((method, answer.status))
        _, _, ticket = await self.form(PAGE, identifier=handle, password=made, touch=key.touch())
        _, _, apps = await self.form(LISTS, identifier=handle, password=made, touch="")
        self.held("an app password makes no other, changes no address and opens neither page", all(status >= 400 for name, status in got if name != "getAccountInviteCodes") and ticket is apps is None, got)

    async def a_key_that_is_gone(self):
        """The owner removes a key that was stolen together with the password. What the thief began with it goes on."""
        handle, stolen, _, ticket = await self.person("stolen")
        mine = self.world.new_key()
        assert (await self.form(PAGE + "/add", ticket=ticket, touch=mine.touch()))[0] == 200
        session = (await self.enter(handle, stolen.touch())).json()
        _, _, theirs = await self.form(PAGE, identifier=handle, password=PASSWORD, touch=stolen.touch())
        _, _, ticket = await self.form(PAGE, identifier=handle, password=PASSWORD, touch=mine.touch())
        assert (await self.form(PAGE + "/remove", ticket=ticket, key=stolen.public.translate(yubikeys.MODHEX)))[0] == 200
        goes_on = (await self.ask(self.next_address(), S + "refreshSession", token=session["refreshJwt"])).status
        self.held("a session that began with a key ends with that key", goes_on != 200, goes_on)
        another = self.world.new_key()
        status, _, _ = await self.form(PAGE + "/add", ticket=theirs, touch=another.touch())
        got = (await self.enter(handle, another.touch())).status
        self.held("nor can a page that it opened add another key", status != 200 and got != 200, (status, got))
        out = (await self.form(PAGE + "/remove", ticket=theirs, key=mine.public.translate(yubikeys.MODHEX)))[0]
        self.held("nor remove the owner's", out != 200, out)

    async def a_disk_that_takes_nothing(self):
        """The use of a code can't be written down: then nobody may be told that they are in. The server ends at its first write, which may be before Yubico was asked, so the code may still be good, once."""
        handle, key, _, _ = await self.person("disk")
        pid = self.server.process.pid
        before = resource.prlimit(pid, resource.RLIMIT_FSIZE)
        resource.prlimit(pid, resource.RLIMIT_FSIZE, (0, before[1]))
        code, answer = key.touch(), None
        try:
            answer = (await asyncio.wait_for(self.enter(handle, code), 20)).status
        except Exception as error:  # noqa: BLE001
            answer = type(error).__name__
        if self.server.process.returncode is None:
            self.server.signal(signal.SIGKILL)
        await self.server.end()
        await self.start()
        again = await self.enter(handle, code)
        alone = await self.enter(handle)
        self.held("with a disk that is full nobody gets in", answer != 200 and (await self.enter(handle, code)).status != 200 and alone.status == 401, (answer, again.status, alone.status))

    async def an_older_program_and_back(self):
        """Somebody reads the owner's mails, and the operator goes back to a program from before there were YubiKeys for an hour. What the thief gets there with a password of their own has to end here."""
        if not self.older:
            print("note  no older program was given")
            return
        handle, key, _, _ = await self.person("back")
        await self.stop()
        self.server.binary = self.older
        for name in self.yubico:
            del self.server.environment[name]
        await self.start()
        refused = await self.enter(handle)
        await self.ask("10.9.0.1", S + "requestPasswordReset", {"email": "back@mail.test"})
        code = self.world.resets["back@mail.test"]
        reset = await self.ask("10.9.0.1", S + "resetPassword", {"token": code, "password": "the thief's"})
        session = await self.enter(handle, password="the thief's")
        assert (refused.status, reset.status, session.status) == (401, 200, 200), (refused.status, reset.status, session.status)
        app = (await self.ask("10.9.0.1", S + "createAppPassword", {"name": "x"}, session.json()["accessJwt"])).json()["password"]
        await self.stop()
        self.server.binary = self.binary
        self.server.environment |= self.yubico
        await self.start()
        alone = (await self.enter(handle, password="the thief's")).status
        self.held("back at the newer one the password isn't enough", alone == 401, alone)
        goes_on = await self.ask("10.9.0.1", S + "refreshSession", token=session.json()["refreshJwt"])
        self.held("a session by the password alone from the older one ends", goes_on.status != 200, goes_on.status)
        if goes_on.status == 200:
            more = await self.ask("10.9.0.1", S + "createAppPassword", {"name": "for good"}, goes_on.json()["accessJwt"])
            self.held("nor does it make an app password here", more.status != 200, more.status)
        by_app = (await self.enter(handle, password=app)).status
        self.held("and an app password that it made there is none here", by_app != 200, by_app)

    async def goat_signs_in(self):
        """github.com/bluesky-social/goat, the command line tool: with a touch, without one, and with one that was used. Wants a network that leads nowhere, as in goat.py."""
        goat = os.environ.get("GOAT") or shutil.which("goat")
        if not goat or len(socket.if_nameindex()) != 1:
            print("note  no goat, or there is a way out of here")
            return
        handle, key, session, _ = await self.person("walker")
        home, usual = pathlib.Path(tempfile.mkdtemp()), self.world.answer
        # goat has no proxy: it asks the directory itself.
        self.world.answer = lambda method, target, body: usual(method, f"https://plc.directory{target}" if target.startswith("/did:") else target, body)
        # Nor does it say who it is.
        header = self.server.environment.pop("DIAMONDBACK_CLIENT_HEADER", None)
        await self.stop()
        await self.start()
        env = {"HOME": str(home), "XDG_STATE_HOME": str(home), "ATP_PLC_HOST": f"http://127.0.0.1:{self.world.server.sockets[0].getsockname()[1]}"}

        async def run(*words):
            going = await asyncio.create_subprocess_exec(goat, *words, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.STDOUT, cwd=home, env=env)
            out, _ = await asyncio.wait_for(going.communicate(), 60)
            return going.returncode, out.decode()[-300:]

        def login(code):
            return run("account", "login", "-u", session["did"], "-p", PASSWORD, "--pds-host", f"http://127.0.0.1:{self.server.port}", *(["--auth-factor-token", code] if code else []))

        without = await login("")
        code = key.touch()
        touched = await login(code)
        lists = await run("account", "check-auth")
        again = await login(code)
        shutil.rmtree(home)
        self.world.answer = usual
        if header:
            self.server.environment["DIAMONDBACK_CLIENT_HEADER"] = header
        await self.stop()
        await self.start()
        self.held("goat gets in with a touch, and not without one or with a used one", (without[0] != 0, "AuthFactorTokenRequired" in without[1], touched[0], lists[0], again[0] != 0) == (True, True, 0, 0, True), (without, touched, lists, again))

    async def nothing_in_the_log(self):
        text = self.server.log.read_text()
        letters = [key.public.translate(yubikeys.MODHEX) for key in self.world.keys.values()] + [self.yubico["DIAMONDBACK_YUBICO_KEY"], self.yubico["DIAMONDBACK_YUBICO_KEY"].rstrip("="), "&h=", "otp="]
        self.held("no code, no key and no signature is in the log", not any(one in text for one in letters), len(text))


ATTACKS = [
    "first_key_in_a_crowd", "other_names", "answers_from_elsewhere", "many_at_once", "one_code_two_accounts", "thief_from_everywhere", "an_app_named_yubico", "strangers_learn_nothing",
    "app_passwords", "a_key_that_is_gone", "a_disk_that_takes_nothing", "an_older_program_and_back", "goat_signs_in",
    "nothing_in_the_log",
]  # fmt: skip


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("program", type=pathlib.Path)
    parser.add_argument("--older", type=pathlib.Path)
    parser.add_argument("--only", choices=ATTACKS)
    arguments = parser.parse_args()
    run = Attacks(arguments.program.resolve(), arguments.older and arguments.older.resolve())
    await run.begin()
    try:
        # With the limits, and with OAuth, as it is on the net.
        await run.stop()
        run.server.environment |= {"DIAMONDBACK_RATE_LIMITS": "true", "DIAMONDBACK_OAUTH": "true"}
        await run.start()
        for name in ATTACKS:
            if arguments.only in (None, name):
                print(f"---- {name}", flush=True)
                run.client.close()
                # Another address each time, so that no attack uses up what the next one has.
                run.client = Client(run.server.port, f"10.1.{ATTACKS.index(name)}.1")
                await getattr(run, name)()
    finally:
        run.server.signal(signal.SIGKILL)
    print(f"{run.steps} checks, {run.holes} holes, {run.bad} wrong")
    sys.exit(1 if run.holes or run.bad else 0)


if __name__ == "__main__":
    asyncio.run(main())
