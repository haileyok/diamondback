"""Accounts that are taken down, deactivated or deleted: how clients ask for it, and what has to be so after a restart.

While somebody changes an account's state it is in none of the lists that the others choose from, so there is one such request at a time, and what it
has to come to is known. Requests that others had sent before may still be under way, and may be refused.
"""

import collections

from accounts import Session, token_id
from wire import Client

GONE = ["#account deleted"]
UP = ["#account active", "#identity", "#sync"]


class StateSteps:
    """For Worker."""

    async def alone(self, account, step):
        """`account` is in no list while `step` runs."""
        try:
            await step(account)
        finally:
            self.load.file(account)

    async def turn(self, account, wish, code=None):
        """Asks for another state. Whether it was granted."""
        method, body, token = {
            "takedown": ("com.atproto.admin.updateSubjectStatus", self.takedown(account, {"applied": True, "ref": f"case {self.load.number()}"}), self.load.admin),
            "lift": ("com.atproto.admin.updateSubjectStatus", self.takedown(account, {"applied": False}), self.load.admin),
            "deactivate": ("com.atproto.server.deactivateAccount", {}, account.token),
            "activate": ("com.atproto.server.activateAccount", None, account.token),
            "delete": ("com.atproto.server.deleteAccount", {"did": account.did, "password": account.password, "token": code}, None),
            "password": ("com.atproto.server.resetPassword", {"password": f"another one, {self.load.number()}", "token": code}, None),
        }[wish]
        account.turns += 1
        account.unsure = wish, body["takedown"].get("ref") if wish == "takedown" else body["password"] if wish == "password" else None
        # If there is no answer this stays as it is, until the next start shows what became of it.
        answer = await self.send(self.client, f"account {wish}", method, body, token)
        wished, account.unsure = account.unsure, None
        if answer is not None:
            account.turn(*wished)
        return answer is not None

    def takedown(self, account, takedown):
        return {"subject": {"$type": "com.atproto.admin.defs#repoRef", "did": account.did}, "takedown": takedown}

    async def turn_off(self, account):
        if len(self.load.accounts) < 8:
            return
        self.load.accounts.remove(account)
        await self.alone(account, lambda account: self.turn(account, self.random.choice(["takedown", "deactivate"])))

    async def turn_on(self, _=None):
        """One step on the way back of one that is off, or it is deleted."""
        # So that about five of them are off at any time.
        if self.random.random() * 10 >= len(self.load.away):
            return
        account = self.load.away.pop(self.random.randrange(len(self.load.away)))
        if account.ref:
            step = lambda account: self.turn(account, "lift")
        elif not account.has_session():
            step = self.sign_in
        elif self.random.random() < 0.3:
            step = self.delete_account
        else:
            step = lambda account: self.turn(account, "activate")
        await self.alone(account, step)

    async def leave(self, account):
        if len(self.load.accounts) < 8:
            return
        self.load.accounts.remove(account)
        await self.alone(account, self.delete_account)

    async def delete_account(self, account):
        if await self.send(self.client, "requestAccountDelete", "com.atproto.server.requestAccountDelete", token=account.token) is not None:
            # Who asks again within two minutes gets no other mail, and the code of the first one is still good.
            if code := self.load.world.mails.get(account.email):
                await self.turn(account, "delete", code)
            else:
                self.load.report.bad("mail", f"{account.handle} was told that a code is on its way, and never got one")


def without_the_second(account, found, told):
    """What the firehose has said, without the three events that come once more a minute after an activation."""
    left, at = [], 0
    while at < len(found):
        if found[at : at + 3] == UP and found[at : at + 3] != told[len(left) : len(left) + 3] and account.is_said_again(found[at].at):
            at += 3
        else:
            left.append(found[at])
            at += 1
    return left


class StateChecks:
    """For Checker."""

    def token_for(self, account):
        """What one needs to read it."""
        return self.load.admin if account.status() else None

    async def settle_states(self):
        """What became of the requests without an answer, which each happened or didn't."""
        client = Client(self.load.port, "10.3.0.3")
        accounts, self.load.unsettled = self.load.unsettled, []
        for account in accounts:
            await (self.settle_password if account.unsure[0] == "password" else self.settle_state)(client, account)
            self.load.file(account)
        for account in self.load.movers.accounts():
            if account.unsure:
                await self.settle_state(client, account)
        # Some are only waiting for their owner to sign in again.
        for account in [account for account in self.load.away if not account.status()]:
            self.load.away.remove(account)
            await self.sign_in(client, account)
            self.load.file(account)
        client.close()

    async def settle_state(self, client, account):
        wish, ref = account.unsure
        answer = await client.get("com.atproto.admin.getSubjectStatus", self.load.admin, did=account.did)
        before = account.state()
        account.unsure = None
        found = None
        if answer.status == 200:
            found = answer.json()["takedown"].get("ref"), answer.json()["deactivated"]["applied"]
        has_happened = found == account.state_after(wish, ref) and found != before
        if has_happened:
            account.turn(wish, ref, self.story.ended)
        elif found != before:
            self.bad("half", account, f"{wish}, without an answer, made {found} of {before}: {answer.error}")
        self.counts[f"{wish} without an answer that " + ("happened" if has_happened else "didn't")] += 1

    async def sign_in(self, client, account):
        answer = await client.post("com.atproto.server.createSession", {"identifier": account.did, "password": account.password})
        if answer.status == 200:
            account.sessions.insert(0, Session(answer.json()))
        else:
            self.bad("session", account, f"can't sign in: {answer.error}")

    async def look_at_state(self, client, account):
        """Everybody is told the state that was acknowledged last."""
        status, did = account.status(), account.did
        answer = await client.get("com.atproto.admin.getSubjectStatus", self.load.admin, did=did)
        said = answer.json()
        if answer.status != 200 or (said["takedown"].get("ref"), said["deactivated"]["applied"]) != account.state():
            self.bad("state", account, f"has to be {account.state()}, and getSubjectStatus says {answer.status} {said}")
        answer = await client.get("com.atproto.sync.getRepoStatus", did=did)
        said = answer.json()
        if answer.status != 200 or (said["active"], said.get("status")) != (status is None, status):
            self.bad("state", account, f"has to be {status or 'active'}, and getRepoStatus says {answer.status} {said}")
        if status is None:
            return
        self.counts[f"{status} accounts looked at"] += 1
        wanted = {"takendown": "RepoTakendown", "deactivated": "RepoDeactivated"}[status]
        for method in ("getLatestCommit", "getRepo", "listBlobs"):
            answer = await client.get(f"com.atproto.sync.{method}", did=did)
            if answer.status != 400 or answer.json()["error"] != wanted:
                self.bad("state", account, f"is {status}, and {method} says {answer.status} {answer.error[:100]}")
        for key in list(account.records)[:2]:
            collection, rkey = key.split("/")
            answer = await client.get("com.atproto.repo.getRecord", repo=did, collection=collection, rkey=rkey)
            if answer.status == 200:
                self.bad("state", account, f"is {status}, and everybody can read {key}")
        if status == "takendown":
            answer = await client.post("com.atproto.server.createSession", {"identifier": account.handle, "password": account.password})
            if answer.status != 401 or answer.json()["error"] != "AccountTakedown":
                self.bad("state", account, f"is taken down, and createSession says {answer.status} {answer.error}")
            for session in account.sessions:
                answer = await client.post("com.atproto.server.refreshSession", token=session.refresh)
                if answer.status == 200:
                    self.bad("state", account, "is taken down, and has a session")

    async def look_at_deleted(self):
        """Nothing of them is there, in the answers or in the files, and nobody gets in."""
        client = Client(self.load.port, "10.3.0.4")
        new = [account for account in self.load.deleted if account.told]
        old = [account for account in self.load.deleted if not account.told]
        for number, account in enumerate(new + self.random.sample(old, min(5, len(old)))):
            client.address = f"10.3.2.{number % 250 + 1}"
            self.counts["deleted accounts looked at"] += 1
            did = account.did
            asked = {f"sync.{method}": {"did": did} for method in ("getLatestCommit", "getRepo", "getRepoStatus", "listBlobs")}
            asked["repo.describeRepo"] = {"repo": did}
            for cid in list(account.blobs)[:2]:
                asked["sync.getBlob"] = {"did": did, "cid": cid}
            for key in list(account.records)[:1]:
                collection, rkey = key.split("/")
                asked["repo.getRecord"] = {"repo": did, "collection": collection, "rkey": rkey}
                asked["repo.listRecords"] = {"repo": did, "collection": collection}
            for method, params in asked.items():
                for token in (None, self.load.admin) if method in ("sync.getRepo", "sync.getBlob") else (None,):
                    answer = await client.get(f"com.atproto.{method}", token, **params)
                    if answer.status != 400:
                        self.bad("back", account, f"was deleted, and {method} says {answer.status} {answer.body[:100]}")
            answer = await client.get("com.atproto.admin.getSubjectStatus", self.load.admin, did=did)
            if answer.status != 400:
                self.bad("back", account, f"was deleted, and getSubjectStatus says {answer.status} {answer.body[:100]}")
            answer = await client.get("com.atproto.identity.resolveHandle", handle=account.handle)
            if answer.status == 200 and answer.json()["did"] == did:
                self.bad("back", account, "was deleted, and its handle still leads to it")
            for name in (did, account.handle, account.email):
                answer = await client.post("com.atproto.server.createSession", {"identifier": name, "password": account.password})
                if answer.status != 401:
                    self.bad("back", account, f"was deleted, and createSession with {name} says {answer.status}")
            for session in account.sessions[:3]:
                answer = await client.post("com.atproto.server.refreshSession", token=session.refresh)
                if answer.status == 200:
                    self.bad("back", account, f"was deleted, and has the session {token_id(session.refresh)}")
            body = {"repo": did, "collection": "com.example.crash.note", "record": {"n": 1}}
            answer = await client.post("com.atproto.repo.createRecord", body, account.token)
            if answer.status == 200:
                self.bad("back", account, "was deleted, and one can write to it")
        client.close()
        # A start removes their folders before it listens.
        there = {path.name.split(".")[0] for path in (self.folder.parent / "data/blobs").glob("*/*")}
        for account in self.load.deleted:
            if left := there & account.all_blobs:
                self.bad("back", account, f"was deleted, and {len(left)} of its {len(account.all_blobs)} blobs still have files")

    def compare_states(self):
        """The firehose tells each change of state once, in order, and an activation once more a minute later. Of a deleted account it says nothing but that it is deleted."""
        news, self.story.news = self.story.news, collections.defaultdict(list)
        for account in self.load.everyone() + self.load.movers.accounts() + self.load.deleted:
            told = GONE if account.is_deleted and account.told else account.told
            found = without_the_second(account, news.pop(account.did, []), told)
            if found != told and not self.story.may_lack(found, account.told):
                self.bad("event", account, f"has the events {found} besides its commits, and has to have {told}")
            if account.is_deleted:
                account.told = []
        for did, found in news.items():
            self.report.bad("nobody asked", f"the firehose has {found} of {did}")
