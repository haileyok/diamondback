"""Blobs that a moderator takes down: ones that a record names, that wait for one, that are gone already, and that were never here.

As long as that lasts nobody gets the blob, and nobody can upload it or name it, whatever becomes of its record, its password or the server. Once it is lifted all is as it
was, or the blob can be uploaded again if it had gone meanwhile.

Programs before the one that says `NOTES` forget a takedown when the blob goes, and pass over one of a blob that isn't here. If such a program lifts one that a later program
has kept for a blob that is gone, it leaves a row that says that the blob is here, without a file (DESIGN.md, "An older program"). An upload to the later one makes that right.
"""

from accounts import NOTE, PNG, Blob
from apps import NOTES, says


class TakenSteps:
    """For Worker."""

    async def take_blob(self, account):
        random = self.random
        if len(account.taken) >= 12:
            return
        free = lambda blobs: [blob for cid, blob in blobs.items() if cid not in account.taken and f"blob {cid}" not in account.locked]
        here, gone = free(account.blobs), free(account.gone_blobs | account.ended_blobs)
        if not says(self.load.binary, NOTES):
            gone = []
        elif random.random() < 0.15:
            # One that was never here.
            blob = Blob(PNG + self.load.number().to_bytes(4) + random.randbytes(200), "image/png")
            account.gone_blobs[blob.cid] = blob
            account.all_blobs.add(blob.cid)
            gone, here = [blob], []
        if blobs := gone if gone and (not here or random.random() < 0.3) else here:
            await self.judge(account, random.choice(blobs), f"blob case {self.load.number()}")

    async def give_back_blob(self, account):
        if blobs := [blob for cid, blob in account.taken.items() if f"blob {cid}" not in account.locked]:
            await self.judge(account, self.random.choice(blobs), None)

    async def judge(self, account, blob, ref):
        """`ref`: whom it is taken down for, or `None` if that is over."""
        account.locked.add(f"blob {blob.cid}")
        account.unsure_blobs[blob.cid] = blob, ref
        subject = {"$type": "com.atproto.admin.defs#repoBlobRef", "did": account.did, "cid": blob.cid}
        body = {"subject": subject, "takedown": {"applied": True, "ref": ref} if ref else {"applied": False}}
        # If there is no answer nobody touches the blob until the next start shows what became of it.
        answer = await self.send(self.client, "blob takedown" if ref else "blob lift", "com.atproto.admin.updateSubjectStatus", body, self.load.admin)
        account.unsure_blobs.pop(blob.cid)
        account.locked.discard(f"blob {blob.cid}")
        if answer is not None:
            account.judge(blob, ref, not says(self.load.binary, NOTES))


class TakenChecks:
    """For Checker."""

    async def ref_of(self, client, account, cid):
        """Whom it is taken down for, by the server."""
        answer = await client.get("com.atproto.admin.getSubjectStatus", self.load.admin, did=account.did, blob=cid)
        if answer.status == 200:
            return answer.json()["takedown"].get("ref")
        if answer.status != 400 or answer.json()["error"] != "NotFound":
            self.bad("taken", account, f"getSubjectStatus for the blob {cid}: {answer.status} {answer.error}")
        return None

    async def settle_taken(self, client, account):
        for cid, (blob, ref) in account.unsure_blobs.items():
            before, found = blob.ref, await self.ref_of(client, account, cid)
            if found not in (before, ref):
                self.bad("half", account, f"a takedown of the blob {cid} without an answer, from {before} to {ref}, made {found}")
            self.counts[f"blob {'takedown' if ref else 'lift'} without an answer that " + ("happened" if found == ref else "didn't")] += 1
            if found == ref:
                account.judge(blob, ref, self.load.was_forgetful)
        account.unsure_blobs = {}

    async def look_at_taken(self, client, account, is_all):
        taken = list(account.taken.values())
        for blob in taken if is_all else self.random.sample(taken, min(4, len(taken))):
            where = "named" if account.uses[blob.cid] else "waiting" if blob.cid in account.blobs else "gone"
            self.counts[f"{where} blobs that are taken down"] += 1
            if (found := await self.ref_of(client, account, blob.cid)) != blob.ref:
                self.bad("taken", account, f"{blob.cid}, {where}, was taken down for {blob.ref}, and getSubjectStatus says {found}")
            if account.status():
                continue
            answer = await client.get("com.atproto.sync.getBlob", did=account.did, cid=blob.cid)
            if answer.status != 400:
                self.bad("taken", account, f"{blob.cid}, {where}, is taken down, and getBlob says {answer.status} {answer.error}")
            answer = await client.post("com.atproto.repo.uploadBlob", blob.bytes, account.token, kind=blob.mime)
            if answer.status != 400 or "takendown" not in answer.error:
                self.bad("taken", account, f"{blob.cid}, {where}, is taken down, and an upload is answered {answer.status} {answer.error}")
            body = {"repo": account.did, "collection": NOTE, "record": {"$type": NOTE, "n": 0, "file": blob.json()}}
            answer = await client.post("com.atproto.repo.createRecord", body, account.token)
            if answer.status != 400 or not answer.error.startswith("BlobNotFound"):
                self.bad("taken", account, f"{blob.cid}, {where}, is taken down, and a record that names it is answered {answer.status} {answer.error}")
        if account.status() or not says(self.load.binary, NOTES):
            return
        for blob in account.odd_blobs.values():
            answer = await client.post("com.atproto.repo.uploadBlob", blob.bytes, account.token, kind=blob.mime)
            if answer.status != 200:
                self.bad("taken", account, f"{blob.cid} is not taken down any more, and an upload is answered {answer.status} {answer.error}")
                continue
            account.has_blob(blob)
            if await self.use(client, account, blob, False):
                answer = await client.get("com.atproto.sync.getBlob", did=account.did, cid=blob.cid)
                if answer.status != 200 or answer.body != blob.bytes:
                    self.bad("taken", account, f"{blob.cid} was uploaded once more, and getBlob says {answer.status} {answer.error}")
            self.counts["blobs uploaded again whose takedown an older program had lifted"] += 1
        account.odd_blobs = {}
