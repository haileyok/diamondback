#!/usr/bin/env python3
"""Somebody goes back and forth between three programs and copies of the data at random, and a thief takes what they can get on the way: against the real programs, as in yubikeys_epochs.py.

    tools/surface/yubikeys_walks.py PROGRAM --older OLD --middle MIDDLE [--walks N] [--steps N] [--seed N] [--begins new|mid] [--only NAME]

OLD is from before there were YubiKeys. MIDDLE knows them, and not the marks by which PROGRAM sees that another one was here (`looked`, `raises`). The thief knows the password and reads the mails, and has no key. Each time that
PROGRAM starts nothing of theirs may be good, and the owner still has an app password and a session unless something happened that is said to end them. "HOLE" is what the thief has, "LOST" what the owner has lost for
nothing. The exit status is 1 if there is any. "KNOWN" is a hole that no program can see, which docs/DOCKER.md names ("Back"): it doesn't count.
"""

import argparse
import asyncio
import copy
import pathlib
import random
import shutil
import signal
import subprocess
import sys

import yubikeys
from yubikeys import PAGE, PASSWORD, S
from yubikeys_epochs import Epochs
from yubikeys_mends import A, THEIRS, id_of


class Walks(Epochs):
    middle, made = None, 0

    async def runs(self, which):
        await self.stop()
        self.back_here()
        if which == "old":
            self.server.binary = self.older
            for name in self.yubico:
                self.server.environment.pop(name, None)
        elif which == "mid":
            self.server.binary = self.middle
        await self.start()
        self.now = which

    def put(self, name, by):
        """The copy in the place of the data, with somebody's `renumber`, or with none: then there is no backup."""
        data = yubikeys.SCRATCH / "data"
        shutil.rmtree(data)
        shutil.copytree(yubikeys.SCRATCH / name, data)
        if by:
            program = {"new": self.binary, "mid": self.middle, "old": self.older}[by]
            ran = subprocess.run([program, "renumber", "--old-has-ended", str(data)], env=self.server.environment, capture_output=True, text=True, timeout=60)
            assert ran.returncode == 0, ran.stdout + ran.stderr

    async def is_in(self, token):
        return (await self.ask(self.next_address(), S + "getSession", token=token, verb="GET")).status == 200

    async def new_app(self, token):
        self.made += 1
        answer = await self.ask(self.next_address(), S + "createAppPassword", {"name": f"app {self.made}"}, token)
        return answer.json()["password"] if answer.status == 200 else None

    async def settles(self, state):
        """The owner signs in with a touch, and makes an app password if they have none."""
        answer = await self.enter(self.handle, self.key.touch(), password=state["password"])
        assert answer.status == 200, answer.body
        state["session"] = answer.json()["accessJwt"]
        if not state["app"]:
            state["app"] = await self.new_app(state["session"])
            assert state["app"]
        state |= {"written": set(), "ends": False, "is_seen": True}

    async def looks(self, state, trace):
        """Right after a start of PROGRAM."""
        good = []
        for number, token in enumerate(self.tokens):
            if await self.is_in(token):
                good.append(f"a token, {number}")
        for number, password in enumerate(self.apps):
            if (await self.enter(self.handle, password=password)).status == 200:
                good.append(f"an app password, {number}")
        if (await self.enter(self.handle, password=state["password"])).status == 200:
            good.append("the password alone")
        lost = []
        if state["app"] and (await self.enter(self.handle, password=state["app"])).status != 200:
            state["app"] = None
            if not state["written"]:
                lost.append("an app password")
            elif state["written"] == {"mid"}:
                self.by_middle += 1
        if state["session"] and not state["written"] and not state["ends"] and not await self.is_in(state["session"]):
            lost.append("a session")
        if good:
            self.found.append(("HOLE", good, trace))
        if lost:
            self.found.append(("LOST", lost, trace))
        return not good and not lost

    async def walk(self, name, steps, begins, source):
        """One account's. Gives False at the first thing that is wrong."""
        self.tokens, self.apps, self.made = [], [], 0
        await self.runs(begins)
        self.handle, self.key, before, _ = await self.person(name)
        self.did = before["did"]
        state = {"password": PASSWORD, "app": None, "session": None, "written": set(), "ends": False}
        await self.settles(state)
        # Whether PROGRAM has looked at the account, and nothing took the sign of that away.
        state["is_seen"] = begins == "new"
        # Whether OLD or MIDDLE has ever put these data back.
        state["went_back"] = False
        copies, trace, is_back = [], [begins, "key"], False
        for step in range(steps):
            # What the thief can do they do at OLD.
            if self.now != "old":
                chances = [5, 1, 2, 2 if copies else 9, 2, 1, 0, 1]
            elif not self.tokens:
                chances = [1, 1, 1, 0, 1, 1, 9, 0]
            elif not is_back:
                chances = [0, 1, 1, 1, 12, 1, 2, 0]
            else:
                chances = [0, 2, 4, 1, 1, 7, 4, 0]
            what = source.choices(["old", "mid", "new", "copy", "back", "takedown", "thief", "key"], chances)[0]
            if step == steps - 1:
                what = "new"
            if what in ("old", "mid", "new"):
                trace.append(what)
                await self.runs(what)
            elif what == "copy":
                trace.append(f"copy{len(copies)}")
                await self.stop()
                self.copy(f"copy{len(copies)}")
                copies.append(copy.deepcopy(state))
                await self.runs(self.now)
            elif what == "back" and copies:
                at, by, then = source.randrange(len(copies)), source.choice(["old", "old", "old", "mid", "new"]), source.choice(["old", "old", "old", "old", "mid", "new"])
                is_back = True
                trace.append(f"back to {at} by {by}, {then}")
                await self.stop()
                self.back_here()
                self.put(f"copy{at}", by)
                state = copy.deepcopy(copies[at]) | {"ends": True}
                if by == "mid" or by == "old" and not state["is_seen"]:
                    # MIDDLE writes the rows of all accounts. And with a copy of its own nobody can tell what was done since OLD put it back, so app passwords end.
                    state["written"].add("mid")
                state["went_back"] |= by != "new"
                await self.runs(then)
            elif what == "takedown":
                trace.append("takedown")
                await self.takedown(self.did)
                state["ends"] = True
                state["written"] |= {self.now} - {"new"}
            elif what == "key" and self.now != "old":
                # Another one comes, and goes.
                trace.append("another key")
                its = self.world.new_key()
                _, _, ticket = await self.form(PAGE, identifier=self.handle, password=state["password"], touch=self.key.touch())
                assert (await self.form(PAGE + "/add", ticket=ticket, touch=its.touch()))[0] == 200
                _, _, ticket = await self.form(PAGE, identifier=self.handle, password=state["password"], touch=self.key.touch())
                assert (await self.form(PAGE + "/remove", ticket=ticket, key=id_of(its)))[0] == 200
                state["ends"] = True
                state["is_seen"] = self.now == "new"
                if self.now == "mid" and state["went_back"]:
                    # That takes away which ways back PROGRAM has looked at, and so an app password from after one of them ends.
                    state["written"].add("mid")
            elif what == "thief" and self.now == "old":
                trace.append("thief")
                for token in list(self.tokens):
                    if await self.is_in(token) and (made := await self.new_app(token)):
                        trace.append("with a token of before")
                        self.apps.append(made)
                if source.random() < (0.2 if is_back else 0.9):
                    trace.append("by mail")
                    for _ in range(source.randrange(1, 4)):
                        assert (await self.mail_reset(name)).status == 200
                        self.tokens.append((await self.enter(self.handle, password=THEIRS)).json()["accessJwt"])
                    self.apps.append(await self.new_app(self.tokens[-1]))
                    state["password"], state["ends"] = THEIRS, True
                    state["written"] |= {"old"}
            if self.now == "new" and what == "new":
                is_back = False
            if self.now == "new" and what in ("new", "back"):
                if not await self.looks(state, " > ".join(trace)):
                    return False
                await self.settles(state)
        return True

    async def walk_number(self, number, options):
        """With data of its own, as a way back leaves its row there for good."""
        self.found, self.by_middle = [], 0
        await self.walk(f"walk{number}", options.steps, options.begins, random.Random(f"{options.seed} {number}"))
        for which, what, trace in self.found:
            print(f"{which}  {', '.join(what)}: {trace}", flush=True)
        if self.by_middle:
            print("note  the owner's app password went as MIDDLE had written the row, or as OLD had put back a copy of MIDDLE's", flush=True)
        self.steps += 1
        self.holes += len(self.found)

    # ---- Ones that chance seldom finds

    async def the_first_update(self):
        """From MIDDLE, which knows keys, by OLD and a copy, to PROGRAM. No mark was ever there. With `renumber` by OLD, or with none: then nothing says that the data went back."""
        for at, by in enumerate((None, "old")):
            if by is None:
                await self.stop()
                kept = {name: self.server.environment.pop(name) for name in [*self.server.environment] if "_BACKUP_" in name}
            else:
                self.server.environment |= kept
            await self.runs("mid")
            handle, key, before, _ = await self.person(f"first{at}")
            await self.stop()
            self.copy("copy")
            await self.runs("old")
            theirs = await self.there(f"first{at}", handle)
            await self.stop()
            self.put("copy", by)
            shutil.rmtree(yubikeys.SCRATCH / "copy")
            await self.runs("old")
            await self.takedown(before["did"])
            apps = [await self.new_app(one["accessJwt"]) for one in theirs]
            await self.runs("new")
            found = await self.lives(theirs), [(await self.enter(handle, password=app)).status for app in apps if app]
            is_over = not found[0] and 200 not in found[1]
            if by or is_over:
                self.held(f"the first update after a way back by OLD, with {'its' if by else 'no'} renumber", is_over, found)
            else:
                print(f"KNOWN  the first update after a copy that was put back by hand, without renumber: {found}", flush=True)

    async def one_that_hides_another(self):
        """OLD leaves a sign, and MIDDLE writes over it before PROGRAM comes. If it takes the key away again, it raises the epoch too."""
        for number, goes in enumerate((False, True)):
            await self.hides(f"hidden{number}", goes)

    async def hides(self, name, goes):
        await self.runs("new")
        handle, key, before, _ = await self.person(name)
        await self.stop()
        self.copy("copy")
        await self.runs("old")
        theirs = await self.there(name, handle)
        await self.stop()
        self.put("copy", "old")
        shutil.rmtree(yubikeys.SCRATCH / "copy")
        await self.runs("old")
        await self.takedown(before["did"])
        apps = [await self.new_app(one["accessJwt"]) for one in theirs]
        assert any(apps)
        await self.runs("mid")
        its = self.world.new_key()
        _, _, ticket = await self.form(PAGE, identifier=handle, password=PASSWORD, touch=key.touch())
        assert (await self.form(PAGE + "/add", ticket=ticket, touch=its.touch()))[0] == 200
        if goes:
            _, _, ticket = await self.form(PAGE, identifier=handle, password=PASSWORD, touch=key.touch())
            assert (await self.form(PAGE + "/remove", ticket=ticket, key=id_of(its)))[0] == 200
        await self.runs("new")
        found = await self.lives(theirs), [(await self.enter(handle, password=app)).status for app in apps if app]
        self.held(f"OLD, then a key at MIDDLE{', which goes again' if goes else ''}, then PROGRAM", not found[0] and 200 not in found[1], found)

    async def a_number_twice(self):
        """OLD deletes an account with a key, and knows nothing of the list. Does somebody else get its number, and what then?"""
        for at, which in enumerate(("old", "new")):
            await self.runs("new")
            handle, _, before, _ = await self.person(f"gone{at}")
            await self.runs("old")
            answer = await self.ask(self.next_address(), A + "deleteAccount", {"did": before["did"]}, self.server.admin)
            assert answer.status == 200, answer.body
            await self.runs(which)
            other, _, session, _ = await self.person(f"next{at}", has_key=False)
            await self.runs("new")
            await self.runs("new")
            found = (await self.enter(other)).status, await self.lives([session])
            self.held(f"an account without a key that came after one that OLD deleted, made at the {which} one", found == (200, [0]), found)

    async def nothing_ends(self):
        """What the owners have stays over updates, restarts, kills in the middle of writes, and ordinary changes."""
        for begins in ("old", "mid"):
            await self.runs(begins)
            people = [(*await self.person(f"{begins}{number}", has_key=begins == "mid" and number % 2 == 0),) for number in range(6)]
            apps = []
            for handle, _, session, _ in people:
                apps.append(await self.new_app(session["accessJwt"]))
            lost = []
            for start in range(8):
                await self.runs("new")
                for (handle, key, session, _), app in zip(people, apps, strict=True):
                    if not await self.is_in(session["accessJwt"]) or (await self.enter(handle, password=app)).status != 200:
                        lost.append((start, handle))
                    new = f"{handle.split('.')[0]}x{start}.pds.test"
                    changed = await self.ask(self.next_address(), "com.atproto.identity.updateHandle", {"handle": new}, session["accessJwt"])
                    back = await self.ask(self.next_address(), "com.atproto.identity.updateHandle", {"handle": handle}, session["accessJwt"])
                    assert (changed.status, back.status) == (200, 200), (changed.body, back.body)
                if start % 2:
                    writes = [asyncio.create_task(self.ask(self.next_address(), S + "createAppPassword", {"name": f"k{start}{at}"}, one[2]["accessJwt"])) for at, one in enumerate(people)]
                    await asyncio.sleep(0.002)
                    self.server.signal(signal.SIGKILL)
                    await self.server.end()
                    await asyncio.gather(*writes, return_exceptions=True)
                    await self.server.start()
            for (handle, _, session, _), app in zip(people, apps, strict=True):
                if (await self.ask(self.next_address(), S + "refreshSession", token=session["refreshJwt"])).status != 200:
                    lost.append(("refresh", handle))
            self.held(f"an update from the {begins} one, eight starts, four kills and new handles take nothing from anybody", not lost, lost)

    async def a_trip_to_the_middle(self):
        """PROGRAM, a day at MIDDLE with an ordinary change, and back. MIDDLE knows keys and raises as far, so the thief had nothing there. Does the owner lose their app passwords?"""
        await self.runs("new")
        handle, key, session, _ = await self.person("trip")
        app = await self.new_app(session["accessJwt"])
        await self.runs("mid")
        answer = await self.ask(self.next_address(), "com.atproto.identity.updateHandle", {"handle": "tripped.pds.test"}, session["accessJwt"])
        assert answer.status == 200, answer.body
        await self.runs("new")
        found = (await self.enter("tripped.pds.test", password=app)).status, await self.is_in(session["accessJwt"])
        self.held("a new handle at MIDDLE takes no app password and no session", found == (200, True), found)

    async def a_restore_of_each(self):
        """A backup that each program has written, restored by each, and PROGRAM on it."""
        for at, (wrote, by) in enumerate((wrote, by) for wrote in ("old", "mid", "new") for by in ("old", "mid", "new")):
            await self.runs("new")
            name = f"saved{at}"
            handle, key, session, _ = await self.person(name)
            app = await self.new_app(session["accessJwt"])
            await self.runs(wrote)
            theirs = []
            if wrote == "old":
                theirs = await self.there(name, handle, 2)
            for _ in range(3000):
                state = (await self.client.ask("GET", "/operator/backup", token=self.server.admin)).json()["backups"][0]
                if state["state"] == "well" and state["bytesAtRisk"] == 0:
                    break
                await asyncio.sleep(0.01)
            await self.stop()
            self.back_here()
            words = {name: value for name, value in self.server.environment.items() if name.endswith(("ROTATION_KEY", "SESSION_SECRET", "ADMIN_PASSWORD", "BACKUP_FOLDER", "BACKUP_KEY"))}
            program = {"new": self.binary, "mid": self.middle, "old": self.older}[by]
            ran = subprocess.run([program, "restore", "--no-wait", str(yubikeys.SCRATCH / "again")], env=words, capture_output=True, text=True, timeout=60)
            assert ran.returncode == 0, ran.stdout + ran.stderr
            shutil.rmtree(yubikeys.SCRATCH / "data")
            (yubikeys.SCRATCH / "again").rename(yubikeys.SCRATCH / "data")
            await self.runs(by)
            await self.runs("new")
            password = THEIRS if theirs else PASSWORD
            found = await self.lives(theirs), (await self.enter(handle, password=password)).status, (await self.enter(handle, key.touch(), password=password)).status
            self.held(f"a backup of the {wrote} one, restored by the {by} one", found == ([], 401, 200), found)
            has_app, has_session = (await self.enter(handle, password=app)).status == 200, await self.is_in(session["accessJwt"])
            print(f"note  there the owner has {'their' if has_app else 'NO'} app password, and {'their' if has_session else 'NO'} session")

    async def a_backup_that_lacks_a_file(self):
        """The backup has lost the file in which an account's older rows are, its keys and its password too. After a restore it is off. What can the operator still do?"""
        await self.runs("new")
        for name in ("lacking",):
            handle, key, before, _ = await self.person(name)
            await self.loses_its_files(before)
            # The largest thing there, of all its parts, is the account's.
            backup, things = yubikeys.SCRATCH / "backup", {}
            for file in (backup / "things").rglob("*-*"):
                things.setdefault(file.parent.name + file.name.split("-")[0], []).append(file)
            parts = max(things.values(), key=lambda parts: sum(file.stat().st_size for file in parts))
            print("note  gone from the backup:", sum(file.stat().st_size for file in parts))
            for file in parts:
                file.unlink()
            words = {name: value for name, value in self.server.environment.items() if name.endswith(("ROTATION_KEY", "SESSION_SECRET", "ADMIN_PASSWORD", "BACKUP_FOLDER", "BACKUP_KEY"))}
            ran = subprocess.run([self.binary, "restore", "--no-wait", str(yubikeys.SCRATCH / "again")], env=words, capture_output=True, text=True, timeout=60)
            print("note  the restore gives", ran.returncode, (ran.stdout + ran.stderr)[-700:])
            shutil.rmtree(yubikeys.SCRATCH / "data")
            (yubikeys.SCRATCH / "again").rename(yubikeys.SCRATCH / "data")
            shutil.copytree(yubikeys.SCRATCH / "data", yubikeys.SCRATCH / "kept")
            shutil.copytree(backup, yubikeys.SCRATCH / "kept-backup")
            for program in ("mid", "new"):
                await self.stop()
                for one, other in (("data", "kept"), ("backup", "kept-backup")):
                    shutil.rmtree(yubikeys.SCRATCH / one)
                    shutil.copytree(yubikeys.SCRATCH / other, yubikeys.SCRATCH / one)
                await self.runs(program)
                found, did = {}, before["did"]
                found["alone"] = (await self.enter(handle)).status
                for what, method, body in (
                    ("on again", A + "updateSubjectStatus", {"subject": {"$type": "com.atproto.admin.defs#repoRef", "did": did}, "takedown": {"applied": False}}),
                    ("no keys", "/operator/yubikeys/remove", {"account": did}), ("a password", A + "updateAccountPassword", {"did": did, "password": "another one"}),
                ):  # fmt: skip
                    found[what] = (await self.ask(self.next_address(), method, body, self.server.admin)).status
                found["with it"] = (await self.enter(handle, password="another one")).status
                found["deleted"] = (await self.ask(self.next_address(), A + "deleteAccount", {"did": did}, self.server.admin)).status
                self.held(f"the operator can do something, at the {program} one", found["alone"] != 200 and (found["with it"] == 200 or found["deleted"] == 200), found)


SCENES = ["the_first_update", "one_that_hides_another", "a_number_twice", "nothing_ends", "a_trip_to_the_middle", "a_restore_of_each", "a_backup_that_lacks_a_file"]


async def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("program", type=pathlib.Path)
    parser.add_argument("--older", type=pathlib.Path, required=True)
    parser.add_argument("--middle", type=pathlib.Path, required=True)
    parser.add_argument("--walks", type=int, default=20)
    parser.add_argument("--steps", type=int, default=14)
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--begins", choices=["new", "mid"], default="new")
    parser.add_argument("--only", choices=["walks", *SCENES])
    options = parser.parse_args()
    holes = steps = 0
    for name in [*(range(options.walks) if options.only in (None, "walks") else ()), *SCENES]:
        if isinstance(name, str) and options.only not in (None, name):
            continue
        if isinstance(name, str):
            print(f"---- {name}", flush=True)
        run = Walks(options.program.resolve(), options.older.resolve())
        run.middle = options.middle.resolve()
        await run.begin()
        try:
            await (getattr(run, name)() if isinstance(name, str) else run.walk_number(name, options))
        except Exception as error:  # noqa: BLE001
            run.holes += 1
            print(f"WRONG  {name} broke off: {type(error).__name__}: {error} (line {error.__traceback__.tb_next and error.__traceback__.tb_next.tb_lineno})")
        finally:
            run.server.signal(signal.SIGKILL)
            await run.server.end()
        holes, steps = holes + run.holes, steps + run.steps
    print(f"{steps} checks, {holes} holes")
    sys.exit(1 if holes else 0)


if __name__ == "__main__":
    asyncio.run(main())
