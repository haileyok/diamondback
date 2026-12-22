"""What is known of each account: what the server has said, and what it was asked without an answer."""

import base64
import collections
import json
import time

from data import CBOR, RAW, cid_of, cid_text, encode

NOTE, POST, FOLLOW = "com.example.crash.note", "app.bsky.feed.post", "app.bsky.graph.follow"
COLLECTIONS = [NOTE, POST, FOLLOW]
PNG = b"\x89PNG\r\n\x1a\n"
# Others hear of an activation once more a minute later (the server's again.rt). Its answer comes a little after the first time.
AGAIN = 60 - 10


class Record:
    def __init__(self, json_):
        self.json = json_
        self.cid = cid_text(cid_of(CBOR, encode(json_)))
        self.blobs = {blob["ref"]["$link"] for blob in blobs_in(json_)}

    @property
    def collection(self):
        return self.json["$type"]

    def locks(self):
        subject = {f"subject {self.json['subject']}"} if self.collection == FOLLOW else set()
        return {f"blob {cid}" for cid in self.blobs} | subject


def blobs_in(value):
    if isinstance(value, dict):
        if value.get("$type") == "blob":
            yield value
        else:
            for item in value.values():
                yield from blobs_in(item)
    elif isinstance(value, list):
        for item in value:
            yield from blobs_in(item)


class Blob:
    def __init__(self, bytes_, mime):
        self.bytes, self.mime = bytes_, mime
        self.cid = cid_text(cid_of(RAW, bytes_))
        # Whose upload it is as long as no record names it: this app password's, or the owner's. If `is_noted` isn't so, a program had it that doesn't write that down, and it may
        # as well be nobody's.
        self.by, self.is_noted = None, True
        # Nobody means to write a record for it.
        self.is_left = False
        # Whom it is taken down for.
        self.ref = None

    def json(self):
        return {"$type": "blob", "ref": {"$link": self.cid}, "mimeType": self.mime, "size": len(self.bytes)}


class Change:
    """One request that writes records: all of `effects` happens, or none of it. `None` is no record, and `loose` a record whose key the server picks."""

    def __init__(self, what, effects, loose=None):
        self.what, self.effects, self.loose = what, effects, loose
        self.commit = self.rev = None

    def summary(self):
        return {key: record and record.cid for key, record in self.effects.items()}

    def __str__(self):
        effects = [f"{key} -> {record and record.cid}" for key, record in self.effects.items()]
        return f"{self.what} {', '.join(effects[:3])}{' ...' if len(effects) > 3 else ''}"


class Said(str):
    """What the firehose has to say of an account, and when we knew that it has happened. The event isn't younger than that."""

    def __new__(cls, text, at=None):
        said = super().__new__(cls, text)
        said.at = at or time.time()
        return said


class Session:
    def __init__(self, answer):
        self.used = []
        self.is_over = False
        self.may_be_over = False
        self.take(answer)

    def take(self, answer):
        self.access, self.refresh = answer["accessJwt"], answer["refreshJwt"]
        self.id = token_id(self.refresh)


class App:
    """An app password, and what has signed in with it. Without `password` it was made for somebody who never got the answer."""

    def __init__(self, name, password):
        self.name, self.password, self.session = name, password, None
        self.may_be_over = False
        # Whether a check has seen it that nobody knows the password of.
        self.is_known = self.was_unsure = False

    def __str__(self):
        return self.name

    def is_usable(self):
        return bool(self.session) and not (self.may_be_over or self.session.is_over or self.session.may_be_over)


def token_id(token):
    claims = token.split(".")[1]
    return json.loads(base64.urlsafe_b64decode(claims + "=" * (-len(claims) % 4)))["jti"]


class Account:
    def __init__(self, name, number):
        # Another account may have had the name before.
        self.name, self.handle, self.email, self.password = name, f"{name}.pds.test", f"{name}@mail.test", f"the password of {name}, {number}"
        self.did = None
        self.sessions = []
        # Its app passwords, and the last ones that have ended.
        self.apps, self.old_apps = [], []
        # The same for apps that were let in by OAuth.
        self.grants, self.old_grants = [], []
        self.records = {}
        self.uses = collections.Counter()
        self.blobs = {}
        # Some that no record names any more.
        self.gone_blobs = {}
        # Some that no record named when the password ended that they came with. The server removes them, but a request that named one may have come before that. One that isn't noted
        # may stay.
        self.ended_blobs = {}
        # Those that are taken down, whether they are here or not, and the takedowns and their ends that have no answer yet.
        self.taken, self.unsure_blobs = {}, {}
        # Those that may have a row without a file, as taken.py says.
        self.odd_blobs = {}
        self.follows = {}
        self.locked = set()
        self.last_rev = ""
        self.head = None
        # Whom a moderator took it down for, and whether its owner has turned it off.
        self.ref, self.is_off, self.is_deleted = None, False, False
        # When it was turned on, for those times of which nobody has heard once more yet.
        self.activated = []
        # The change of state that has no answer yet, how many were asked for, and how many ended all sessions.
        self.unsure, self.turns, self.epoch = None, 0, 0
        # Uploads without an answer.
        self.doubtful = []
        # What others may have uploaded for it without looking at the answer.
        self.unwatched = set()
        # Every blob that it may ever have had.
        self.all_blobs = set()
        self.forget_round()

    def forget_round(self):
        """What is kept only until the next start has been checked."""
        self.acknowledged, self.unanswered = [], []
        self.touched = set()
        # What the firehose has to say of it besides its commits.
        self.told = []

    def is_said_again(self, at):
        """Whether the three events of an activation at this time are those that come once more a minute after it, once for each."""
        due = next((when for when in self.activated if when + AGAIN <= at), None)
        if due is None:
            return False
        # A later activation takes the place of the ones before.
        self.activated = [when for when in self.activated if when > due]
        return True

    def join(self, answer, at=None):
        """`at`: it was made before that. Without it: just now."""
        self.did = answer["did"]
        self.sessions = [Session(answer)]
        self.born = at or time.time()
        self.told = [Said(text, at) for text in ("#identity", "#account active", "#sync")]

    @property
    def token(self):
        return self.sessions[0].access

    def has_session(self):
        return any(not session.is_over and not session.may_be_over for session in self.sessions)

    def status(self):
        return "takendown" if self.ref else "deactivated" if self.is_off else None

    def state(self):
        return self.ref, self.is_off

    def state_after(self, wish, ref):
        return {"takedown": (ref, self.is_off), "lift": (None, self.is_off), "deactivate": (self.ref, True), "activate": (self.ref, False)}.get(wish)

    def turn(self, wish, ref, at=None):
        """This has happened, just now or before `at`."""
        if wish == "delete":
            self.is_deleted = True
            self.told.append(Said("#account deleted", at))
            return
        if wish == "password":
            self.password = ref
            self.end_sessions()
            for app in list(self.apps):
                self.end_app(app)
            return
        self.ref, self.is_off = self.state_after(wish, ref)
        self.told.append(Said(f"#account {self.status() or 'active'}", at))
        if wish == "activate":
            self.told += [Said("#identity", at), Said("#sync", at)]
            self.activated.append(at or time.time())
        if wish in ("takedown", "lift"):
            self.end_sessions()

    def end_sessions(self):
        self.epoch += 1
        for session in [*self.sessions, *(app.session for app in self.apps if app.session)]:
            session.is_over = True
        for grant in list(self.grants):
            self.end_grant(grant)
        self.end_uploads(list(self.blobs.values()))

    def end_grant(self, grant):
        """What is left of it is good for nothing."""
        if grant not in self.grants:
            return
        self.forget_grant(grant)
        if grant.access:
            self.old_grants.append(grant)
        self.end_uploads([blob for blob in self.blobs.values() if blob.by is grant])

    def forget_grant(self, grant):
        """It has come to nothing, or nobody knows what it has come to."""
        if grant in self.grants:
            self.grants.remove(grant)

    def end_app(self, app):
        app.may_be_over = False
        if app not in self.apps:
            # A new password came first.
            return
        self.apps.remove(app)
        if app.password:
            self.old_apps.append(app)
        self.end_uploads([blob for blob in self.blobs.values() if blob.by is app])

    def end_uploads(self, blobs):
        for blob in blobs:
            if not self.uses[blob.cid]:
                self.ended_blobs[blob.cid] = self.blobs.pop(blob.cid)

    def judge(self, blob, ref, is_forgetful):
        """It was taken down for `ref`, or given back. `is_forgetful`: by a program that knows only takedowns of blobs that are here."""
        blob.ref = ref
        if ref:
            self.taken[blob.cid] = blob
            return
        del self.taken[blob.cid]
        if is_forgetful and blob.cid not in self.blobs:
            self.gone_blobs.pop(blob.cid, None)
            self.ended_blobs.pop(blob.cid, None)
            self.odd_blobs[blob.cid] = blob

    def forget_senders(self):
        """A program ran that doesn't note whom an upload counts for, and may have changed some of the notes that were there. If one had gone before, the next that sends it has it."""
        for cid, blob in (self.blobs | self.ended_blobs).items():
            if not self.uses[cid]:
                blob.is_noted = False

    def apply(self, effects, is_forgetful=False):
        """A blob goes with the last record that names it. `is_forgetful`: and its takedown too, see taken.py."""
        left = set()
        for key, record in effects.items():
            old = self.records.pop(key, None)
            if old:
                self.uses.subtract(old.blobs)
                left |= old.blobs
                if old.collection == FOLLOW and self.follows.get(old.json["subject"]) == key:
                    del self.follows[old.json["subject"]]
            if record:
                self.records[key] = record
                self.uses.update(record.blobs)
                self.blobs |= {cid: self.ended_blobs.pop(cid) for cid in record.blobs & self.ended_blobs.keys()}
                if record.collection == FOLLOW:
                    self.follows[record.json["subject"]] = key
        for cid in left:
            if not self.uses[cid]:
                self.gone_blobs[cid] = self.blobs.pop(cid)
                if is_forgetful and self.taken.pop(cid, None):
                    self.gone_blobs[cid].ref = None
                if len(self.gone_blobs) > 20:
                    del self.gone_blobs[next(iter(self.gone_blobs))]
        self.touched |= effects.keys()

    def has_blob(self, blob, by=None, is_noted=True):
        """It was uploaded, or a record names it. One that waits already stays the owner's, and one that counts for nobody stays so."""
        waits = blob.cid in self.blobs and not self.uses[blob.cid]
        if not is_noted or waits and blob.by is None:
            by = None
        if waits or blob.cid in self.ended_blobs:
            is_noted = is_noted and blob.is_noted
        blob.by, blob.is_noted = by, is_noted
        self.blobs[blob.cid] = blob
        self.gone_blobs.pop(blob.cid, None)
        self.ended_blobs.pop(blob.cid, None)
