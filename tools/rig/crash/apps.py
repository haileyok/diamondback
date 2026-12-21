"""App passwords, new passwords, and uploads that no record names: they end with the password that sent them.

An upload counts for the password that its token came from: the account's own, or an app password. When that one ends its waiting uploads do too, whether the
owner chose a new password, revoked the app password, or the account was taken down. The server removes them after it has answered, so a kill may come before
that or in the middle. Then the next start has to do it. So once a server has started and swept,

- the only files are those of blobs that a record names or that still wait for one, and all of these are there
- an account has just as many rows of blobs, by checkAccountStatus
- a revoked app password lets nobody in any more, and neither do its sessions; the other ones do

Programs before the one that says `NOTES` keep such uploads for their 6 hours. What was sent to one of them ends with no password, also not under a later one.
"""

import asyncio
import functools
import pathlib
import time

from accounts import App, Session, token_id
from wire import NoAnswer

NOTES = b"can't look for the uploads of a password that has ended"
RESETS = b"password reset"
NAMES = [f"app {number}" for number in range(6)]
SWEPT_AFTER = 20  # seconds after which nothing may be left, on a slow disk too


@functools.cache
def says(binary, text):
    return text in pathlib.Path(binary).read_bytes()


class AppSteps:
    """For Worker."""

    def app_of(self, account, is_usable=True):
        """One of them that is signed in, or one that isn't."""
        apps = [app for app in account.apps if app.password and app.is_usable() == is_usable and not app.may_be_over and f"app {app.name}" not in account.locked]
        return self.random.choice(apps) if apps else None

    def sender_of(self, account):
        """An app of either kind."""
        app, grant = self.app_of(account), self.grant_of(account)
        return self.random.choice([app, grant]) if app and grant else app or grant

    async def new_app(self, account):
        """An app password, and an app that signs in with it. Or an app that has to sign in once more."""
        if app := self.app_of(account, False):
            await self.sign_in_app(account, app)
            return
        used = {app.name for app in account.apps}
        free = [name for name in NAMES if name not in used and f"app {name}" not in account.locked]
        if len(used) >= 3 or not free:
            return
        name = self.random.choice(free)
        account.locked.add(f"app {name}")
        epoch = account.epoch
        try:
            answer = await self.send(self.client, "createAppPassword", "com.atproto.server.createAppPassword", {"name": name}, account.token)
        except NoAnswer:
            account.apps.append(App(name, None))
            raise
        account.locked.discard(f"app {name}")
        if answer:
            app = App(name, answer["password"])
            # It may be from before a new password that came meanwhile.
            app.may_be_over = account.epoch != epoch
            account.apps.append(app)
            await self.sign_in_app(account, app)

    async def sign_in_app(self, account, app):
        account.locked.add(f"app {app.name}")
        epoch = account.epoch
        try:
            answer = await self.send(self.client, "createSession (app)", "com.atproto.server.createSession", {"identifier": account.did, "password": app.password})
        finally:
            account.locked.discard(f"app {app.name}")
        if answer:
            app.session = Session(answer)
            app.session.may_be_over = account.epoch != epoch

    async def refresh_app(self, account, app):
        account.locked.add(f"app {app.name}")
        session = app.session
        try:
            answer = await self.send(self.client, "refreshSession (app)", "com.atproto.server.refreshSession", token=session.refresh)
        finally:
            account.locked.discard(f"app {app.name}")
        if answer:
            session.used.append((session.refresh, token_id(answer["refreshJwt"])))
            session.take(answer)

    async def revoke(self, account, is_twice=False, app=None):
        """Whatever that app has uploaded and no record names goes too. Any session may ask for it, also the app's own."""
        apps = [one for one in account.apps if not one.may_be_over and f"app {one.name}" not in account.locked and app in (None, one)]
        if not apps:
            return
        app = self.random.choice(apps)
        token = app.session.access if app.is_usable() and self.random.random() < 0.3 else account.token
        what = "revokeAppPassword twice" if is_twice else "revokeAppPassword"
        app.may_be_over = True
        clients = [self.client, self.other] if is_twice else [self.client]
        results = await asyncio.gather(*(self.send(client, what, "com.atproto.server.revokeAppPassword", {"name": app.name}, token) for client in clients), return_exceptions=True)
        if any(isinstance(result, dict) for result in results):
            account.end_app(app)
        if any(isinstance(result, Exception) for result in results):
            raise NoAnswer
        app.may_be_over = False

    async def burst(self, account):
        """So many that they don't go in one moment. Nobody means to write a record for any of them, and often the app's password is revoked right after that."""
        app = self.sender_of(account)
        for _ in range(self.random.choice([10, 40, 120])):
            if self.load.is_stopping or not await self.upload(account, app, self.random.randrange(500)):
                return
        if app and self.random.random() < 0.7:
            await (self.end_grant(account, grant=app) if app in account.grants else self.revoke(account, app=app))

    async def new_password(self, account):
        """The account's own, by a code in a mail. All sessions, all app passwords and all uploads that wait end with the old one."""
        if len(self.load.accounts) < 8:
            return
        self.load.accounts.remove(account)
        await self.alone(account, self.choose_password)

    async def choose_password(self, account):
        # Programs before that have no such method.
        is_new = not says(self.load.binary, RESETS)
        if await self.send(self.client, "requestPasswordReset", "com.atproto.server.requestPasswordReset", {"email": account.email}, is_new=is_new) is None:
            return
        if code := self.load.world.resets.get(account.email):
            await self.turn(account, "password", code)
        else:
            self.load.report.bad("mail", f"{account.handle} was told that a code for a new password is on its way, and never got one")


class AppChecks:
    """For Checker."""

    async def settle_password(self, client, account):
        """Either the new password is good now or the old one still is."""
        _, new = account.unsure
        account.unsure = None
        found = [(await client.post("com.atproto.server.createSession", {"identifier": account.did, "password": password})).status for password in (account.password, new)]
        if has_happened := found == [401, 200]:
            account.turn("password", new, self.story.ended)
        elif found != [200, 401]:
            self.bad("half", account, f"got a new password without an answer, and the old one and the new one are answered {found}")
        self.counts["resetPassword without an answer that " + ("happened" if has_happened else "didn't")] += 1

    async def settle_apps(self, client, account):
        """What became of app passwords that were made or revoked without an answer. After this the names have to be the same."""
        answer = await client.get("com.atproto.server.listAppPasswords", account.token)
        if answer.status != 200:
            if account.apps or account.old_apps:
                self.bad("app", account, f"listAppPasswords: {answer.status} {answer.error}")
            return
        there = {app["name"] for app in answer.json()["passwords"]}
        for app in list(account.apps):
            if app.password and not app.may_be_over:
                continue
            what = "revokeAppPassword" if app.password else "createAppPassword"
            has_happened = (app.name in there) != bool(app.password)
            if not app.is_known:
                self.counts[f"{what} without an answer that " + ("happened" if has_happened else "didn't")] += 1
            app.is_known, app.may_be_over, app.was_unsure = True, False, True
            if app.name not in there:
                account.end_app(app)
        if there != (known := {app.name for app in account.apps}):
            self.bad("app", account, f"has the app passwords {sorted(there)}, and has to have {sorted(known)}")

    async def look_at_apps(self, client, account):
        for app in account.apps:
            if not app.is_usable():
                continue
            answer = await client.get("com.atproto.server.getSession", app.session.access)
            if answer.status != 200:
                self.bad("app", account, f"has {app.name}{', whose revocation had no answer' if app.was_unsure else ''}, and getSession for it says {answer.status} {answer.error}")
            old = app.session.refresh
            answer = await client.post("com.atproto.server.refreshSession", token=old)
            if answer.status != 200:
                self.bad("app", account, f"has {app.name}, and its session is lost: {answer.status} {answer.error}")
                app.session.is_over = True
                continue
            app.session.take(answer.json())
            app.session.used = [(old, app.session.id)]
            self.counts["sessions of apps used"] += 1
        for app in account.old_apps:
            self.counts["ended app passwords looked at"] += 1
            if app.session:
                answer = await client.post("com.atproto.server.refreshSession", token=app.session.refresh)
                if answer.status != 400 or answer.json()["error"] != "ExpiredToken":
                    self.bad("back", account, f"has a session of {app.name}, whose password has ended: {answer.status} {answer.error}")
                answer = await client.get("com.atproto.server.getSession", app.session.access)
                if says(self.load.binary, NOTES) and (answer.status != 400 or answer.json()["error"] != "ExpiredToken"):
                    self.bad("back", account, f"has an access token of {app.name}, whose password has ended: {answer.status} {answer.error}")
        # Not each time, as it takes hashes.
        for app in account.old_apps[-1:] if self.random.random() < 0.3 else []:
            answer = await client.post("com.atproto.server.createSession", {"identifier": account.did, "password": app.password})
            if answer.status != 401:
                self.bad("back", account, f"has the password of {app.name}, which has ended: {answer.status} {answer.error}")
        account.old_apps = account.old_apps[-3:]

    def left_by_kill(self):
        """How many uploads of ended passwords have files yet, now that the server is gone. The next start has to remove them."""
        ended = {cid for account in self.load.everyone() for cid, blob in account.ended_blobs.items() if blob.is_noted}
        left = len(ended & self.files())
        self.counts["uploads that ended with a password, and had files when the server was ended"] += left
        return left

    def files(self):
        return {path.name for path in (self.folder.parent / "data/blobs").glob("*/*")}

    async def look_at_files(self, client):
        """Nothing is there but what somebody can use, once the server has removed the rest."""
        ends = says(self.load.binary, NOTES)
        kept, unknown, ended = {}, set(), {}
        for account in self.load.everyone():
            kept |= dict.fromkeys(account.blobs, account)
            unknown |= {blob.cid for blob in account.doubtful} | {cid for cid, blob in account.blobs.items() if blob.by and blob.by.may_be_over and not account.uses[cid]}
            unknown |= {cid for cid, blob in account.ended_blobs.items() if not ends or not blob.is_noted} | account.odd_blobs.keys() | account.unwatched
            ended |= dict.fromkeys(account.ended_blobs, account)
        began = time.monotonic()
        while (left := self.files() - kept.keys() - unknown) and time.monotonic() < began + SWEPT_AFTER:
            await asyncio.sleep(0.05)
        self.longest_sweep = max(self.longest_sweep, time.monotonic() - began)
        for cid in sorted(left)[:5]:
            account = ended.get(cid)
            why = f"was sent by {account.ended_blobs[cid].by or 'the owner'} of {account.handle}, whose password has ended" if account else "belongs to nobody"
            self.report.bad("left", f"{len(left)} files of blobs are left after {SWEPT_AFTER} s. {cid} {why}")
        for cid in sorted(kept.keys() - unknown - self.files())[:5]:
            self.bad("blob", kept[cid], f"{cid} has no file, and {'a record names it' if kept[cid].uses[cid] else 'it waits for a record'}")
        gone = ended.keys() - unknown
        self.counts["uploads that ended with a password, and are gone"] += len(gone - left - self.gone)
        self.gone |= gone
        if not ends:
            return
        for account in self.load.accounts:
            some = unknown & (account.blobs.keys() | account.ended_blobs.keys() | account.odd_blobs.keys() | account.unwatched | {blob.cid for blob in account.doubtful})
            answer = await client.get("com.atproto.server.checkAccountStatus", account.token)
            count = answer.json()["importedBlobs"] if answer.status == 200 else None
            if count is None or not len(account.blobs.keys() - some) <= count <= len(account.blobs.keys() | some):
                self.bad("rows", account, f"has {len(account.blobs)} blobs{f', perhaps {len(some)} of them or besides' if some else ''}, and checkAccountStatus says {answer.status} {count}")
            self.counts["rows of blobs counted"] += count or 0
