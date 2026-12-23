#!/usr/bin/env python3
"""Accounts move into and out of diamondback with the tools that people use, in a network of stand-ins without a way out.

    REFERENCE=CHECKOUT INDIGO=CHECKOUT [MOOVER=CHECKOUT] tools/moves/run.py PROGRAM [--only WORD..] [--list] [--folder PATH] [--keep]

There are the reference PDS (REFERENCE, a built checkout as for tools/reference-tests), two servers of ours, each behind its egress proxy, the PLC directory's own server, Bluesky's relay
(INDIGO, a checkout of github.com/bluesky-social/indigo), and somebody who follows the network through that relay and checks what it says (others.mjs). The tools are goat, which has to
be on the PATH, the script from Bluesky's documentation (script.mjs), and, with MOOVER, a checkout of the web page PDS MOOver (https://tangled.org/baileytownsend.dev/pds-moover) with its
dependencies, that one's own code in a browser, which signs in at the old server by OAuth (moover.mjs).

bsky.social has a stand-in too (entryway.mjs): one name, where people sign in, before several PDSs. In here it goes by its real name, as does plc.directory.

Each move is looked at from all sides when it is over: every record, blob and preference, the DID's document and its handle, sessions, who is active and who isn't, what the relay and the
one behind it think, and a post that is written afterwards. The exit status is 1 if something was wrong.
Then all states and logs stay in PATH/run. Otherwise only PATH/report.txt does, unless there is --keep.
"""

import argparse
import base64
import collections
import dataclasses
import hashlib
import json
import os
import pathlib
import random
import re
import shlex
import shutil
import signal
import subprocess
import sys
import time
import traceback

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import network as net  # noqa: E402
from data import RAW, cid_of, cid_text  # noqa: E402
from network import DOMAIN, HERE, Refused, Server, paths  # noqa: E402

import devices  # noqa: E402

S, R, I, Y = "com.atproto.server.", "com.atproto.repo.", "com.atproto.identity.", "com.atproto.sync."
CAR = "application/vnd.ipld.car"
POST, LIKE, FOLLOW, PROFILE = "app.bsky.feed.post", "app.bsky.feed.like", "app.bsky.graph.follow", "app.bsky.actor.profile"
NOW = "2026-01-01T00:00:00.000Z"
PREFERENCES = [
    {"$type": "app.bsky.actor.defs#adultContentPref", "enabled": True},
    {"$type": "app.bsky.actor.defs#savedFeedsPrefV2", "items": [{"id": "3l2sdkfj", "type": "timeline", "value": "following", "pinned": True}]},
    {"$type": "app.bsky.actor.defs#personalDetailsPref", "birthDate": "1990-05-05T00:00:00.000Z"},
    {"$type": "app.bsky.actor.defs#mutedWordsPref", "items": [{"id": "3l2sdkfk", "value": "spoiler", "targets": ["content"], "actorTarget": "all"}]},
]  # fmt: skip
# A picture as far as anybody looks who only wants to know what it is
PNG = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89\0\0\0\0IDAT"
# How large the video of a post may be (app.bsky.embed.video), in bytes
VIDEO = 300_000_000
LETTERS = "234567abcdefghijklmnopqrstuvwxyz"


# With what status a server says no to a password, or wants a code beside it
REFUSES = {"ours": (401,), "theirs": (401,), "cocoon": (400, 401)}


def tid(number):
    """A record key as clients make them, each after the last."""
    number += 1 << 60
    text = ""
    for _ in range(13):
        text, number = LETTERS[number % 32] + text, number // 32
    return text


@dataclasses.dataclass
class Person:
    """Whoever moves, and what is known of the account."""

    name: str
    server: Server
    handle: str
    email: str
    password: str
    did: str = ""
    token: str = ""
    refresh: str = ""
    # A did:web's own signing key, until a server has the account.
    key: str = ""
    is_taken_down: bool = False
    app_password: str = ""
    # Whether signing in takes a code too, and what shows one if it isn't a mail
    has_factor: bool = False
    device: object = None
    # The type of each file, by CID, as the records say it
    kinds: dict = dataclasses.field(default_factory=dict)

    def sign_in(self):
        more = ({"allowTakendown": True} if self.is_taken_down else {}) | ({"authFactorToken": self.sign_in_code()} if self.has_factor else {})
        made = self.server.xrpc(S + "createSession", {"identifier": self.did, "password": self.password} | more)
        self.token, self.refresh = made["accessJwt"], made["refreshJwt"]
        return self.token

    def sign_in_code(self):
        """From the mail that somebody gets who tries it without one, or from their device."""
        if self.device:
            return self.device()
        before = self.server.network.last_mail()
        answer = self.server.xrpc(S + "createSession", {"identifier": self.did, "password": self.password}, fine=False)
        if answer.status not in REFUSES[self.server.kind] or answer.json()["error"] != "AuthFactorTokenRequired":
            raise Wrong(f"no code is asked for: {answer}")
        return self.server.network.code(self.email, self.server.words["sign-in"], before)


class Wrong(Exception):
    pass


class Case:
    """One move, and what was wrong with it."""

    def __init__(self, world, name):
        self.world, self.name, self.wrong, self.checks, self.notes = world, name, [], 0, []

    def is_so(self, what, found, expected=True):
        self.checks += 1
        if found != expected:
            self.wrong.append(f"{what}: {str(found)[:300]}" + ("" if expected is True else f", and not {str(expected)[:300]}"))
        return found == expected


class World:
    """The network, and whoever stays where they are."""

    def __init__(self, folder, work, binary):
        self.network = net.Network(folder, work)
        self.network.others()
        self.count, self.more, self.entryway = 0, {}, None
        limits = {"BLOB_LIMIT": VIDEO}
        self.theirs = Server(self.network, "theirs", "theirs", more={"BLOB_UPLOAD_LIMIT": VIDEO})
        self.ours = Server(self.network, "ours", "ours", binary, more=limits)
        # This one takes nobody without a code.
        self.second = Server(self.network, "second", "ours", binary, more=limits | {"INVITE_REQUIRED": "true"})
        for server in (self.theirs, self.ours, self.second):
            self.network.crawl(server)
        # Somebody whom the others follow, and whose post they like.
        self.bob = self.sign_up(self.theirs, "bob")
        record = {"$type": POST, "text": "from bob", "createdAt": NOW}
        self.post = self.bob.server.xrpc(R + "createRecord", {"repo": self.bob.did, "collection": POST, "record": record}, self.bob.token)

    def server(self, name):
        if name == "social" and not self.entryway:
            self.entryway = net.Entryway(self.network)
            for server in self.entryway.behind:
                self.network.crawl(server)
        if name == "cocoon" and name not in self.more:
            self.more[name] = Server(self.network, name, "cocoon")
            self.network.crawl(self.more[name])
        return self.more[name] if name == "cocoon" else self.entryway.behind[0] if name == "social" else {"theirs": self.theirs, "ours": self.ours, "second": self.second}[name]

    # ---- Accounts

    def sign_up(self, server, name, is_web=False):
        self.count += 1
        name = f"{name}{self.count}"
        person = Person(name, server, f"{name}.{server.names}", f"{name}@mail.{DOMAIN}", f"the password of {name}")
        body = {"handle": person.handle, "email": person.email, "password": person.password} | ({"inviteCode": code} if (code := server.invite()) else {})
        if is_web:
            # The document is the owner's. A key of their own signs the first token.
            person.did = f"did:web:{name}.people.{DOMAIN}"
            person.key, public = self.new_key()
            # A cocoon that finds its own address in there wants to have the key already.
            self.set_document(person, Server.nowhere if server.kind == "cocoon" else server, public)
            token = self.goat(person, "account", "service-auth-offline", "--atproto-signing-key", person.key, "--iss", person.did, "--lxm", S + "createAccount", "--aud", server.did()).strip()
            made = server.xrpc(S + "createAccount", body | {"did": person.did}, token)
        else:
            made = server.xrpc(S + "createAccount", body)
        person.did, person.token, person.refresh = made["did"], made["accessJwt"], made["refreshJwt"]
        if isinstance(server, net.Behind):
            # The entryway has sorted them on to one of them.
            person.server = next(one for one in server.entryway.behind if one.url == self.home(person.did))
        if is_web:
            self.set_document(person, server)
            server.xrpc(S + "activateAccount", b"", person.token)
        return person

    def new_key(self):
        words = subprocess.run(["goat", "key", "generate", "--type", "K-256"], stdout=subprocess.PIPE, text=True, check=True).stdout.split()
        return next(one for one in words if one.startswith("z")), next(one for one in words if one.startswith("did:key:"))

    def set_document(self, person, server, key=None):
        """The did.json of a did:web, as its owner puts it on their own web server."""
        said = {"alsoKnownAs": [f"at://{person.handle}"]}
        if key is None:
            said = server.xrpc(I + "getRecommendedDidCredentials", token=person.token)
            key = said["verificationMethods"]["atproto"]
        method = {"id": f"{person.did}#atproto", "type": "Multikey", "controller": person.did, "publicKeyMultibase": key.removeprefix("did:key:")}
        service = {"id": "#atproto_pds", "type": "AtprotoPersonalDataServer", "serviceEndpoint": server.url}
        document = {"@context": ["https://www.w3.org/ns/did/v1", "https://w3id.org/security/multikey/v1"], "id": person.did}
        document |= {"alsoKnownAs": said["alsoKnownAs"], "verificationMethod": [method], "service": [service]}
        self.network.put_file(person.did.removeprefix("did:web:"), "/.well-known/did.json", document)

    def own_handle(self, person, how):
        """A handle that is a name of the person's own, which says whose it is by DNS or by a file."""
        handle = f"{person.name}.own-{how}.{DOMAIN}"
        if how == "dns":
            self.network.set_txt(f"_atproto.{handle}", f"did={person.did}")
        else:
            self.network.put_file(handle, "/.well-known/atproto-did", person.did)
        person.server.xrpc(I + "updateHandle", {"handle": handle}, person.token)
        person.handle = handle

    def confirm(self, person):
        before = self.network.last_mail()
        person.server.xrpc(S + "requestEmailConfirmation", b"", person.token)
        code = self.network.code(person.email, person.server.words["confirm"], before)
        person.server.xrpc(S + "confirmEmail", {"email": person.email, "token": code}, person.token)

    def second_factor(self, person):
        """From now on signing in takes a code from a mail as well."""
        self.confirm(person)
        person.server.xrpc(S + "updateEmail", {"email": person.email, "emailAuthFactor": True}, person.token)
        person.has_factor = True

    def live(self, person, posts=250, blobs=3):
        """Some years on the old server."""
        server, did, token = person.server, person.did, person.token

        def upload(data, kind):
            blob = server.xrpc(R + "uploadBlob", data, token, kind=kind)["blob"]
            person.kinds[blob["ref"]["$link"]] = kind
            return blob

        def flush():
            # No server keeps many files that no record names yet.
            for start in range(0, len(writes), 200):
                server.xrpc(R + "applyWrites", {"repo": did, "writes": writes[start : start + 200], "validate": False}, token)
            writes.clear()

        def write(record, collection, rkey):
            return {"$type": R + "applyWrites#create", "collection": collection, "rkey": rkey, "value": {"$type": collection} | record}

        writes = [write({"text": f"number {i} of {person.name}", "createdAt": NOW, "langs": ["en"]}, POST, tid(i)) for i in range(posts)]
        writes.append(write({"subject": self.bob.did, "createdAt": NOW}, FOLLOW, tid(0)))
        writes.append(write({"subject": {"uri": self.post["uri"], "cid": self.post["cid"]}, "createdAt": NOW}, LIKE, tid(0)))
        for i in range(blobs):
            picture = upload(PNG + hashlib.sha256(f"{person.name}{i}".encode()).digest() * (3000 + i if blobs < 100 else 30 + i % 300), "image/png")
            embed = {"$type": "app.bsky.embed.images", "images": [{"image": picture, "alt": ""}]}
            writes.append(write({"text": f"picture {i}", "createdAt": NOW, "embed": embed}, POST, tid(1_000_000 + i)))
            if len(writes) >= 200:
                flush()
        avatar = upload(b"\xff\xd8\xff\xe0" + person.name.encode() * 5000, "image/jpeg")
        text = upload(f"just words of {person.name}, and no picture".encode(), "text/plain")
        writes.append(write({"displayName": person.name, "description": "é ü 漢字 🦎", "avatar": avatar}, PROFILE, "self"))
        captions = upload(f"WEBVTT\n\n00:00.000 --> 00:01.000\n{person.name}\n".encode(), "text/vtt")
        writes.append(write({"captions": [{"lang": "en", "file": captions}]}, "com.example.video", "one"))
        writes.append(write({"file": text, "deep": {"a": [1, {"b": None}]}, "large": 2**53 - 1}, "com.example.anything", "self:with.odd~key_"))
        flush()
        server.xrpc("app.bsky.actor.putPreferences", {"preferences": PREFERENCES}, token)
        made = server.xrpc(S + "createAppPassword", {"name": "a bot"}, token, fine=False)
        if made.status == 200:
            person.app_password = made.json()["password"]
        elif server.kind != "cocoon":
            raise Refused(f"createAppPassword: {made}")

    def film(self, person, length):
        """A post with a video of so many bytes."""
        data = b"\0\0\0\x18ftypmp42" + random.Random(person.name).randbytes(length - 12)
        video = person.server.xrpc(R + "uploadBlob", data, person.token, kind="video/mp4")["blob"]
        person.kinds[video["ref"]["$link"]] = "video/mp4"
        record = {"$type": POST, "text": "a video", "createdAt": NOW, "embed": {"$type": "app.bsky.embed.video", "video": video}}
        person.server.xrpc(R + "createRecord", {"repo": person.did, "collection": POST, "record": record}, person.token)

    # ---- What is there

    def contents(self, server, person, token=None):
        """All that a server has of an account: the records by key, and the blobs by CID."""
        car = server.xrpc(Y + "getRepo", token=token, did=person.did)
        records, wrong = net.modules().verify(car, person.did, self.signer(person.did))
        cids, cursor = [], None
        while True:
            page = server.xrpc(Y + "listBlobs", token=token, did=person.did, **({"cursor": cursor} if cursor else {}))
            cids += page["cids"]
            cursor = page.get("cursor")
            if not cursor or not page["cids"]:
                break
        names = {name.decode() if isinstance(name, bytes) else name: cid_text(cid) for name, cid in records.items()}
        return {"records": names, "wrong": wrong, "blobs": sorted(cids)}

    def is_known(self, person):
        """Waits until whoever follows the relay knows this account's last commit, and gives that."""
        latest = person.server.xrpc(Y + "getLatestCommit", did=person.did)
        try:
            self.network.wait(lambda: (self.network.seen(person.did) or {}).get("rev") == latest["rev"], "the relay", 90)
        except TimeoutError:
            pass
        return latest

    def document(self, did):
        if did.startswith("did:web:"):
            return net.Site(self.network, did.removeprefix("did:web:")).ask("GET", "/.well-known/did.json").json()
        return self.network.site("plc").ask("GET", f"/{did}").json()

    def home(self, did):
        return next(one for one in self.document(did)["service"] if one["id"].endswith("#atproto_pds"))["serviceEndpoint"]

    def signer(self, did):
        methods = self.document(did)["verificationMethod"]
        return "did:key:" + next(one["publicKeyMultibase"] for one in methods if one["id"].endswith("#atproto"))

    # ---- goat

    def goat(self, person, *args, folder=None, fine=True):
        """Each person has a home of their own, where goat keeps its session."""
        home = self.network.folder / "home" / f"goat-{person.name}"
        home.mkdir(exist_ok=True)
        env = {key: value for key, value in os.environ.items() if not key.startswith(("ATP_", "GOAT_"))} | self.network.trusts
        env |= dict.fromkeys(("HOME", "XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME"), str(home))
        env |= {"ATP_PLC_HOST": f"https://plc.{DOMAIN}", "GOAT_LOG_LEVEL": "warn"}
        ran = subprocess.run(["goat", *map(str, args)], cwd=folder or home, env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True)
        with open(self.network.folder / "goat.log", "a") as log:
            log.write(f"$ goat {' '.join(map(str, args))}\n{ran.stdout[-3000:]}{ran.stderr[-3000:]}[{ran.returncode}]\n")
        if not fine:
            return ran
        if ran.returncode:
            raise Refused(f"goat {args[0]} {args[1]}: {(ran.stderr or ran.stdout).strip()[-400:]}")
        return ran.stdout


# ---- The tools


class Move:
    """Somebody goes to another server, with a new password and handle there."""

    def __init__(self, case, person, target, handle=None):
        self.case, self.world, self.person, self.target, self.source = case, case.world, person, target, person.server
        self.handle = handle or f"{person.name}.{target.names}"
        self.password, self.email, self.invite = f"another password of {person.name}", person.email, target.invite()
        self.before = 0
        # For whoever sends a repository in pieces: how large one is
        self.piece = 100_000

    def code(self):
        """The code for the PLC operation, from the old server's mail."""
        return self.world.network.code(self.person.email, "PLC", self.before)

    def arrived(self):
        """The same person, at the new server."""
        return dataclasses.replace(self.person, server=self.target, handle=self.handle, password=self.password, app_password="", is_taken_down=False, has_factor=False)


def with_goat(move, names_it=False):
    """goat account migrate. `names_it`: the old server is named, as people know it, and not looked up by the DID."""
    goat, person = move.world.goat, move.person
    where = (["--pds-host", move.source.told] if names_it else []) + (["--auth-factor-token", person.sign_in_code()] if person.has_factor else [])
    goat(person, "account", "login", "-u", person.did, "-p", person.password, *where)
    move.before = move.world.network.last_mail()
    goat(person, "account", "plc", "request-token")
    where = ["--pds-host", move.target.told, "--new-handle", move.handle, "--new-password", move.password, "--new-email", move.email]
    where += ["--invite-code", move.invite] if move.invite else []
    ran = goat(person, "account", "migrate", *where, "--plc-token", move.code(), fine=False)
    if ran.returncode:
        raise Refused(f"goat account migrate: {ran.stderr.strip()[-400:]}")
    # It goes on after a blob that it can't move, with nothing but a line.
    warnings = [line for line in ran.stderr.splitlines() if "WARN" in line]
    move.case.is_so(f"goat has nothing to warn of ({len(warnings)} lines)", warnings[-1:], [])


def with_goat_steps(move, is_new=True, pause=None):
    """goat's single steps, as in https://whtwnd.com/bnewbold.net/3l5ii332pf32u. Between them `pause` is called with the name of the one that comes next."""
    person = move.person
    folder = move.world.network.folder / "home" / f"steps-{person.name}-{move.target.name}"
    folder.mkdir()
    pause = pause or (lambda _: None)

    def step(*args):
        return move.world.goat(person, *args, folder=folder)

    def login(server, password):
        more = ["--auth-factor-token", person.sign_in_code()] if person.has_factor and server is move.source else []
        step("account", "login", "-u", person.did, "-p", password, "--pds-host", server.told, *more)

    login(move.source, person.password)
    if is_new:
        token = step("account", "service-auth", "--lxm", S + "createAccount", "--aud", move.target.did(), "--duration-sec", 3600).strip()
        where = ["--pds-host", move.target.told, "--handle", move.handle, "--password", move.password, "--email", move.email]
        where += ["--invite-code", move.invite] if move.invite else []
        step("account", "create", *where, "--existing-did", person.did, "--service-auth", token)
    pause("export")
    step("repo", "export", "-o", "repo.car", person.did)
    step("blob", "export", "-o", "blobs", "--pds-host", move.source.url, person.did)
    (folder / "preferences.json").write_text(step("bsky", "prefs", "export"))
    login(move.target, move.password)
    pause("import")
    step("repo", "import", "repo.car")
    pause("blobs")
    missing = {line.split()[0] for line in step("account", "missing-blobs").splitlines() if line.strip()}
    for file in sorted((folder / "blobs").iterdir()):
        if file.name in missing:
            step("blob", "upload", file)
    pause("preferences")
    step("bsky", "prefs", "import", "preferences.json")
    pause("identity")
    move.case.is_so("goat finds no missing blob", step("account", "missing-blobs").strip(), "")
    if person.did.startswith("did:web:"):
        # The owner changes the document by hand.
        new = move.arrived()
        new.sign_in()
        move.world.set_document(new, move.target)
    else:
        (folder / "recommended.json").write_text(step("account", "plc", "recommended"))
        login(move.source, person.password)
        move.before = move.world.network.last_mail()
        step("account", "plc", "request-token")
        (folder / "signed.json").write_text(step("account", "plc", "sign", "--token", move.code(), "recommended.json"))
        login(move.target, move.password)
        step("account", "plc", "submit", "signed.json")
    pause("activate")
    step("account", "activate")
    pause("deactivate")
    login(move.source, person.password)
    step("account", "deactivate")


def with_script(move, like="docs"):
    """The script of Bluesky's documentation."""
    person, network = move.person, move.world.network
    move.before = network.last_mail()
    given = {
        "oldUrl": move.source.told, "newUrl": move.target.told, "signInCode": person.has_factor and person.sign_in_code(), "handle": person.did, "password": person.password, "newHandle": move.handle, "newEmail": move.email, "newPassword": move.password,
        "code": [sys.executable, "-B", str(HERE / "code.py"), str(network.folder), person.email, "PLC", str(move.before)], "like": like, "isTakenDown": person.is_taken_down, "inviteCode": move.invite,
    }  # fmt: skip
    ran = subprocess.run(["node", HERE / "script.mjs", paths.REFERENCE.resolve()], input=json.dumps(given), env=os.environ | network.trusts, capture_output=True, text=True)
    if ran.returncode:
        raise Refused(f"the script: {ran.stderr.strip()[:1200]}")


def like_airport(move):
    with_script(move, "airport")


# ---- The commands of docs/MOVING.md

PAGE_OF_WORDS = HERE.parent.parent / "docs/MOVING.md"


def commands(heading):
    """What is to be typed in this part of the page."""
    text = PAGE_OF_WORDS.read_text()
    _, found, rest = text.partition(f"\n{heading}\n")
    if not found:
        raise Wrong(f"{PAGE_OF_WORDS.name} has no {heading}")
    level = heading.partition(" ")[0]
    # A single # may be a comment in there.
    part = re.split(rf"\n#{{2,{len(level)}}} ", rest)[0]
    return "\n".join(re.findall(r"```bash\n(.*?)```", part, re.DOTALL))


def type_in(world, person, script, values, folder):
    """Runs them as they stand there. Only what somebody would write in for themselves is written in: the lines that set one of `values`, or ask for it."""

    def set_one(line):
        name = line["name"] or line["asked"]
        if name not in values:
            raise Wrong(f"the page wants a {name}")
        value = values[name]
        return f"{name}={value if value.startswith('$(') else shlex.quote(value)}"

    script = re.sub(r"^(?:(?P<name>[A-Z_]+)=(?!\$\(|'|\").*|read -rsp '[^']*' (?P<asked>[A-Z_]+))$", set_one, script, flags=re.MULTILINE)
    home = world.network.folder / "home" / f"goat-{person.name}"
    home.mkdir(exist_ok=True)
    env = {key: value for key, value in os.environ.items() if not key.startswith(("ATP_", "GOAT_"))} | world.network.trusts | {"CURL_CA_BUNDLE": world.network.trusts["SSL_CERT_FILE"]}
    env |= dict.fromkeys(("HOME", "XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME"), str(home)) | {"ATP_PLC_HOST": f"https://plc.{DOMAIN}"}
    # `head` stops reading before `tail` has written all, which is right there.
    flags = ["-eux"] if "| head" in script else ["-euxo", "pipefail"]
    ran = subprocess.run(["bash", *flags, "-c", script], cwd=folder, env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True)
    (folder / "said").write_text(f"{ran.stdout}\n{ran.stderr}")
    if ran.returncode:
        raise Refused(f"the page's commands: {ran.stdout[-300:]} {ran.stderr[-1500:]}")
    return ran


def with_page(heading, more=None, instead=None, change=None):
    """`more` is another part of the page, whose lines go in before step 4, or take the place of the steps from the first of `instead` up to the second. `change` makes something else of the lines."""

    def tool(move):
        world, person = move.world, move.person
        folder = world.network.folder / "home" / f"page-{person.name}-{move.target.name}"
        while folder.exists():
            folder = folder.with_name(folder.name + "-again")
        folder.mkdir()
        script = commands(heading)
        if more:
            start, end = (script.index(f"\n# {step}. ") for step in instead or (4, 4))
            script = script[:start] + f"\n{commands(more)}" + script[end:]
        script = change(script) if change else script
        code = shlex.join([sys.executable, "-B", str(HERE / "code.py"), str(world.network.folder), person.email, "PLC", str(world.network.last_mail())])
        values = {"OLD": move.source.told, "NEW": move.target.told, "SIGN_IN_CODE": person.sign_in_code() if person.has_factor else "", "NEW_SIGN_IN_CODE": "", "WHO": person.handle, "NEW_HANDLE": move.handle, "EMAIL": move.email, "INVITE": move.invite or "", "OLD_PASSWORD": person.password, "NEW_PASSWORD": move.password, "CODE": f"$({code})"}
        if "PIECE=" in script:
            values["PIECE"] = str(move.piece)
        if "OWN_KEY" in script:
            _, values["OWN_KEY"] = world.new_key()
        ran = type_in(world, person, script, values, folder)
        move.case.is_so("nothing is said to be missing", [line for line in ran.stdout.splitlines() if "missing" in line and '"missing": 0' not in line or line.startswith("bafkrei")], [])
        if "OWN_KEY" in values and "signPlcOperation" in script:
            keys = world.network.site("plc").ask("GET", f"/{person.did}/data").json()["rotationKeys"]
            move.case.is_so("their own key comes first in the DID", keys[0], values["OWN_KEY"])

    return tool


def is_there(script):
    """The first step with curl for somebody who has an account at the new server already."""
    start, end = script.index("NEW_DID=$(ask"), script.index('AT_NEW="Authorization')
    return script[:start] + script[end:]


BY_PAGE = {"in one command": with_page("## With goat, in one command"), "step by step": with_page("## With goat, step by step"), "with curl": with_page("## With curl")}


MOOVER = os.environ.get("MOOVER")
PAGE = f"mover.{DOMAIN}"


def with_moover(move):
    """PDS MOOver's code in Chromium, on a page of another origin. It signs in at the old server by OAuth, and has no password of it."""
    person, network = move.person, move.world.network
    network.put_file(PAGE, "/moover.js", (network.work / "moover.js").read_text())
    network.put_file(PAGE, "/index.html", '<!doctype html><title>a mover</title><script src="/moover.js"></script>')
    network.put_file(PAGE, "/oauth/callback/index.html", '<!doctype html><title>a mover</title><script src="/moover.js"></script>')
    network.put_file(PAGE, "/oauth-client-metadata.json", json.loads((network.work / "moover.json").read_text()))
    move.before = network.last_mail()
    given = {
        "page": f"https://{PAGE}/", "did": person.did, "password": person.password, "old": move.source.kind, "picture": str(network.folder / f"moover-{person.name}.png"), "code": [sys.executable, "-B", str(HERE / "code.py"), str(network.folder), person.email, "PLC", str(move.before)],
        "more": {"plc": f"https://plc.{DOMAIN}", "appview": f"did:web:view.{DOMAIN}", "newUrl": move.target.told, "newHandle": move.handle, "newEmail": move.email, "newPassword": move.password, "inviteCode": move.invite},
    }  # fmt: skip
    if person.has_factor:
        given["signInCode"] = ["echo", person.device()] if person.device else [sys.executable, "-B", str(HERE / "code.py"), str(network.folder), person.email, person.server.words["sign-in"], str(move.before)]
    ran = subprocess.run(["node", HERE / "moover.mjs", "move", paths.REFERENCE.resolve()], input=json.dumps(given), env=os.environ | network.trusts, capture_output=True, text=True)
    if ran.returncode:
        raise Refused(f"moover.mjs: {ran.stderr.strip()[:1200]}")
    found = json.loads(ran.stdout)
    (network.folder / f"moover-{person.name}.json").write_text(json.dumps(found, indent=1))
    if "error" in found:
        raise Refused(f"PDS MOOver: {found['error'][:1500]} {found['complaints'][:5]}")
    is_so = move.case.is_so
    is_so("the app got what it needs", found["has"])
    is_so("PDS MOOver has missed nothing", (found["missing"], found["left"], found["old"]), ([], 0, "deactivated"))
    if move.source.kind == "ours":
        is_so("the page says first what can take the account away", sorted(one.split(". ")[0] for one in found["words"][:3]), sorted(LOSES))


LOSES = ["Careful: Open an account with your identity on any other server", "Careful: Change your identity", "Careful: Turn your account off and on"]


def build_moover(work):
    """The page's script, and what the page says of itself as an app."""
    subprocess.run(["node", HERE / "moover.mjs", "build", paths.REFERENCE.resolve(), MOOVER, work / "moover.js"], check=True)
    scopes = subprocess.run(["node", HERE / "moover.mjs", "metadata", paths.REFERENCE.resolve(), MOOVER, f"https://{PAGE}"], check=True, stdout=subprocess.PIPE, text=True).stdout
    (work / "moover.json").write_text(scopes.replace("did:web:api.bsky.app", f"did:web:view.{DOMAIN}"))


# ---- What has to be so afterwards


def remember(world, person):
    """What there is before a move, once everybody has heard of it: whoever comes to an old commit after the move would check it with the new key."""
    person.sign_in()
    if not person.is_taken_down:
        world.is_known(person)
    has = world.contents(person.server, person, person.token)
    if has["wrong"]:
        raise Wrong(f"the old repository: {has['wrong']}")
    preferences = person.server.xrpc("app.bsky.actor.getPreferences", token=person.token)["preferences"]
    # The server makes this one from the birth date, and nobody can store it. A session from a takedown sees it without the birth date.
    preferences = [one for one in preferences if one["$type"] != "app.bsky.actor.defs#declaredAgePref"]
    # Of thousands of blobs only each 50th or so is fetched.
    fetched = has["blobs"][:: 1 + len(has["blobs"]) // 100]
    kinds = {cid: person.server.xrpc(Y + "getBlob", token=person.token, fine=False, did=person.did, cid=cid).headers.get("content-type") for cid in fetched}
    if person.server.kind == "cocoon":
        # Here the records decide what type a file has.
        kinds = {cid: person.kinds.get(cid, kind) for cid, kind in kinds.items()}
    # Whose keys speak for the DID as long as the account is here
    said = person.server.xrpc(I + "getRecommendedDidCredentials", token=person.token, fine=False)
    # A did:web has no rotation keys.
    keys = [*said.json().get("rotationKeys", []), *said.json()["verificationMethods"].values()] if said.status == 200 else []
    return has | {"keys": keys, "preferences": preferences, "token": person.token, "kinds": kinds, "heard": len((world.network.seen(person.did) or {"events": []})["events"])}


def look_back(case, move, before):
    """Whether the account is off where it was."""
    person, source, did, is_so = move.person, move.source, move.person.did, case.is_so
    status = source.xrpc(Y + "getRepoStatus", did=did)
    is_so("off at the old server", (status["active"], status.get("status")), (False, "takendown" if person.is_taken_down else "deactivated"))
    late = {"repo": did, "collection": POST, "record": {"$type": POST, "text": "too late", "createdAt": NOW}}
    answer = source.xrpc(R + "createRecord", late, before["token"], fine=False)
    if source.kind == "cocoon":
        # It lets accounts that are off go on writing (https://github.com/haileyok/cocoon/pull/185).
        case.notes.append(f"the old server answers a write with {answer.status}")
    else:
        is_so("nobody can write at the old server", answer.status in (400, 401, 403))


def look(case, move, before, is_gone=False, is_back=False, has_spaces=False):
    """Whether everything of this person is at the new server, and everybody knows."""
    world, person, target, did = case.world, move.person, move.target, move.person.did
    new, is_so = move.arrived(), case.is_so

    # The new server
    is_so("active at the new server", target.xrpc(Y + "getRepoStatus", did=did).get("active"))
    new.sign_in()
    account = target.xrpc(S + "checkAccountStatus", token=new.token)
    numbers = {"activated": True, "validDid": True, "indexedRecords": len(before["records"]), "expectedBlobs": len(before["blobs"]), "importedBlobs": len(before["blobs"])}
    if target.kind != "ours" and is_back:
        # There may be more from before.
        numbers = {name: numbers[name] for name in ("activated", "validDid", "indexedRecords")}
    if target.kind != "ours" and has_spaces:
        # The files of spaces count there too.
        numbers["importedBlobs"] += 2
    is_so("the new server's numbers", {name: account[name] for name in numbers}, numbers)
    after = world.contents(target, person)
    if target.kind != "theirs":
        is_so("the new repository", after["wrong"], None)
    is_so("all records", after["records"] == before["records"])
    is_so("all blobs are listed", [one for one in after["blobs"] if one in before["blobs"]] if is_back else after["blobs"], before["blobs"])
    for cid, kind in before["kinds"].items():
        blob = target.xrpc(Y + "getBlob", fine=False, did=did, cid=cid)
        is_so(f"the blob {cid}", blob.status == 200 and cid_text(cid_of(RAW, blob.body)) == cid)
        # goat sends files as */*. Here the record says what a file is that doesn't show it by its first bytes. Elsewhere that is up to the server.
        found = blob.headers.get("content-type")
        if "cocoon" in (person.server.kind, target.kind):
            # A record doesn't say in what letters a text is.
            kind, found = kind.partition(";")[0], found.partition(";")[0]
            found = kind if target.kind == "cocoon" and found == "application/octet-stream" else found
        is_so(f"the type of the blob {cid}", kind if "*/*" in (kind, found if target.kind != "ours" else "") else found, kind)
    is_so("no missing blobs", target.xrpc(R + "listMissingBlobs", token=new.token)["blobs"], [])
    preferences = target.xrpc("app.bsky.actor.getPreferences", token=new.token)["preferences"]
    is_so("the preferences", [one for one in preferences if one["$type"] != "app.bsky.actor.defs#declaredAgePref"], before["preferences"])
    session = target.xrpc(S + "getSession", token=new.token)
    is_so("the session's handle, address and DID", (session["handle"], session["email"], session["did"]), (move.handle, move.email.lower(), did))
    refreshed = target.xrpc(S + "refreshSession", b"", new.refresh)
    is_so("the session can be refreshed", refreshed["did"], did)
    new.token, new.refresh = refreshed["accessJwt"], refreshed["refreshJwt"]
    if person.app_password:
        answer = target.xrpc(S + "createSession", {"identifier": did, "password": person.app_password}, fine=False)
        is_so("the old app password is nothing here", answer.status in REFUSES[target.kind])
    is_so("the old session is nothing here", target.xrpc(S + "getSession", token=before["token"], fine=False).status in (400, 401))

    # Who the account is
    document = world.document(did)
    server = next(one for one in document["service"] if one["id"].endswith("#atproto_pds"))["serviceEndpoint"]
    # cocoon puts other names into the DID of an account for a program.
    names = [one for one in document["alsoKnownAs"] if one.startswith("at://") or person.server.kind != "cocoon"]
    is_so("the DID's server and handle", (server, names[0]), (target.url, f"at://{move.handle}"))
    described = target.xrpc(R + "describeRepo", repo=did)
    is_so("the new server describes it", (described["handle"], described["handleIsCorrect"]), (move.handle, True))
    is_so("the handle leads to the DID", target.xrpc(I + "resolveHandle", handle=move.handle)["did"], did)
    if did.startswith("did:plc:"):
        data = world.network.site("plc").ask("GET", f"/{did}/data").json()
        wanted = target.xrpc(I + "getRecommendedDidCredentials", token=new.token)["rotationKeys"]
        is_so("the new server may sign for the DID", set(wanted) <= set(data["rotationKeys"]))
        is_so("the old server has no say in the DID any more", [key for key in [*data["rotationKeys"], *data["verificationMethods"].values()] if key in before["keys"]], [])

    # The old server, unless there is none any more
    if not is_gone:
        look_back(case, move, before)

    # What the old server says may reach others last, and a relay may not have been there yet. So ours says everything once more after a minute.
    wanted = ("account active", "identity", "sync") if target.kind != "theirs" else ("account active", "identity")

    def is_known():
        seen = world.network.seen(did) or {"events": []}
        return seen.get("status") == "active" and set(wanted) <= set(seen["events"][before["heard"] :])

    try:
        world.network.wait(is_known, "what an account's first moment here says", 5)
    except TimeoutError:
        world.network.wait(is_known, "what an account's first moment here says", 90)
        case.notes.append("others knew of it only after a minute")

    # A post from the new server, and what the others think
    here = {"repo": did, "collection": POST, "record": {"$type": POST, "text": "here I am", "createdAt": NOW}}
    made = target.xrpc(R + "createRecord", here, new.token)
    records = before["records"] | {made["uri"].removeprefix(f"at://{did}/"): made["cid"]}
    latest = world.is_known(new)
    seen = world.network.seen(did) or {}
    is_so("whoever follows the relay knows the last commit", seen.get("rev"), latest["rev"])
    is_so("and all records", seen.get("records") == records)
    is_so("and that it's active, by this handle, at this server", (seen.get("status"), seen.get("handle"), seen.get("server")), ("active", move.handle, target.url))
    is_so("and found nothing wrong", seen.get("wrong"), [])
    relay = world.network.site("relay").xrpc(Y + "getRepoStatus", did=did)
    now = world.contents(target, person)
    is_so("the repository after the post", (now["wrong"], now["records"] == records), (None, True))
    is_so("the relay's own word", (relay["active"], relay.get("rev")), (True, latest["rev"]))
    is_so("the post is found by the handle", target.xrpc(R + "getRecord", repo=did if target.kind == "cocoon" else move.handle, collection=POST, rkey=made["uri"].rpartition("/")[2])["cid"], made["cid"])
    return new


# ---- The moves

CASES = {}


def simple(source, target, tool, prepare=None, handle=None, is_web=False):
    def run(this):
        world = this.world
        person = world.sign_up(world.server(source), "alice", is_web)
        world.live(person)
        if prepare:
            prepare(world, person)
        before = remember(world, person)
        move = Move(this, person, world.server(target), handle and handle(person))
        tool(move)
        if tool is with_moover:
            # No app sees the birth date, and the page goes on without it.
            before["preferences"] = [one for one in before["preferences"] if one["$type"] != "app.bsky.actor.defs#personalDetailsPref"]
        look(this, move, before)

    return run


WAYS = [("theirs", "ours"), ("ours", "theirs"), ("ours", "second")]
TOOLS = {"goat migrate": with_goat, "goat's steps": with_goat_steps, "the script": with_script, "Airport's requests": like_airport}
if MOOVER:
    TOOLS["PDS MOOver"] = with_moover
for source, target in WAYS:
    for word, tool in TOOLS.items():
        CASES[f"{source} to {target} with {word}"] = simple(source, target, tool)
    CASES[f"{source} to {target}, a did:web"] = simple(source, target, with_goat_steps, is_web=True)
    CASES[f"{source} to {target}, a confirmed address"] = simple(source, target, with_goat, World.confirm)
    for how in ("dns", "file"):
        prepare = lambda world, person, how=how: world.own_handle(person, how)  # noqa: E731
        CASES[f"{source} to {target}, a handle of one's own by {how}"] = simple(source, target, with_goat, prepare, lambda person: person.handle)


for source, target in WAYS:
    for word, tool in BY_PAGE.items():
        CASES[f"the page, {word}: {source} to {target}"] = simple(source, target, tool)

# From cocoon, another PDS, and to it
FROM_COCOON = [("cocoon", "ours"), ("ours", "cocoon")] if net.COCOON else []
for source, target in FROM_COCOON:
    for word, tool in (TOOLS | {f"the page, {word}": tool for word, tool in BY_PAGE.items()}).items():
        CASES[f"{source} to {target} with {word}"] = simple(source, target, tool)
    CASES[f"{source} to {target}, a did:web"] = simple(source, target, with_goat_steps, is_web=True)
    CASES[f"{source} to {target}, a confirmed address"] = simple(source, target, with_goat, World.confirm)
    for how in ("dns", "file"):
        CASES[f"{source} to {target}, a handle of one's own by {how}"] = simple(source, target, with_goat, lambda world, person, how=how: world.own_handle(person, how), lambda person: person.handle)

# From bsky.social, or rather from what stands in for it here (entryway.mjs)
FACTOR = {"goat migrate": with_goat, "the script": with_script, **{f"the page, {word}": tool for word, tool in BY_PAGE.items()}} | ({"PDS MOOver": with_moover} if MOOVER else {})
for word, tool in (TOOLS | {f"the page, {word}": tool for word, tool in BY_PAGE.items()}).items():
    CASES[f"from bsky.social to ours with {word}"] = simple("social", "ours", tool)
for source, target in [("social", "ours"), *WAYS, *FROM_COCOON]:
    for word, tool in FACTOR.items():
        CASES[f"a code to sign in: {source} to {target} with {word}"] = simple(source, target, tool, World.second_factor)


def aside(source, target, tool):
    """The old server has its files elsewhere, and sends whoever wants one there."""

    def run(this):
        network, old = this.world.network, this.world.server(source)

        def by_then(move):
            network.set_way(old.name, aside=1)
            try:
                first = network.last_request()
                tool(move)
                this.is_so("they were sent there", any(one["host"].startswith("aside.") for one in network.requests(first)))
            finally:
                network.set_way(old.name)

        simple(source, target, by_then)(this)

    return run


for source, target in [("theirs", "ours"), *FROM_COCOON[:1]]:
    for word, tool in FACTOR.items():
        if tool is with_moover:
            # An app sends its token along, which a browser doesn't take to another address. It says which files it hasn't got.
            continue
        CASES[f"files elsewhere: {source} to {target} with {word}"] = aside(source, target, tool)


def left_behind(source, target):
    """The account has moved, but its files haven't. The page says how they come after it."""

    def run(this):
        def without_files(script):
            return script[: script.index("\n# 3. ")] + script[script.index("\n# 4. ") :]

        def only_files(script):
            return "\n".join([script.partition("\n# 1. ")[0], commands("### Files that stayed behind"), script[script.index("\n# 3. ") : script.index("\n# 4. ")]])

        def tool(move):
            with_page("## With curl", change=without_files)(move)
            missing = move.target.xrpc(R + "listMissingBlobs", token=move.arrived().sign_in())["blobs"]
            this.is_so("no file has come at first", len(missing), 6)
            with_page("## With curl", change=only_files)(move)

        simple(source, target, tool)(this)

    return run


for source, target in [("social", "ours"), *WAYS, *FROM_COCOON]:
    CASES[f"files that stayed behind: {source} to {target}, by the page with curl"] = left_behind(source, target)


def with_spaces(source, target, tool):
    """Somebody with a space of their own, who also writes in the space of somebody else. Both servers have spaces."""

    def run(this):
        world, network = this.world, this.world.network
        SPACE, MEMBERS, FORUM, NOTE = "com.atproto.space.", "com.atproto.memberspace.", "com.example.forum", "com.example.note"
        for name in ("vault", "strongbox"):
            if name not in world.more:
                world.more[name] = Server(network, name, "ours", world.ours.binary, more={"SPACES": "true"})
                network.crawl(world.more[name])
        old, new = ({"theirs": world.theirs, "cocoon": "cocoon" in (source, target) and world.server("cocoon"), "ours": world.more["vault"], "second": world.more["strongbox"]}[one] for one in (source, target))
        alice = world.sign_up(old, "alice")
        # Bob is always somewhere else.
        bob = world.sign_up(world.more["strongbox"] if source == "theirs" else world.theirs, "bob")
        world.live(alice, posts=3)

        def make(owner, member):
            policy = {"$type": MEMBERS + "policy", "publishPolicy": True, "publishMembers": True}
            space = owner.server.xrpc(SPACE + "createSpace", {"spaceType": FORUM, "skey": "main", "policy": policy}, owner.token)["space"]
            owner.server.xrpc(MEMBERS + "putMembers", {"space": space, "members": [{"did": member.did, "read": True, "write": True}]}, owner.token)
            return space

        def write(who, space, words, **more):
            who.server.xrpc(SPACE + "createRecord", {"space": space, "repo": who.did, "collection": NOTE, "record": {"$type": NOTE, "text": words} | more, "validate": False}, who.token)

        def rev(owner, space):
            """Of the space, which grows with whatever somebody writes there, once their server has told the owner's."""
            return next(one["spaceRev"] for one in owner.server.xrpc(SPACE + "listSpaces", token=owner.token)["spaces"] if one["space"] == space)

        hers, his = make(alice, bob), make(bob, alice)
        files = {}
        for space in (hers, his):
            blob = old.xrpc(R + "uploadBlob", f"a file of {alice.name} in {space}".encode(), alice.token, kind="text/x-notes")["blob"]
            files[space] = blob["ref"]["$link"]
            write(alice, space, "with a file", file=blob)
            for number in range(20):
                write(alice, space, f"number {number}")
        write(bob, hers, "from bob")

        def contents(who):
            server, token = who.server, who.token
            mine = {one["space"]: one.get("data") for one in server.xrpc(SPACE + "listSpaces", token=token)["spaces"]}
            records = {space: server.xrpc(SPACE + "listRecords", token=token, space=space, repo=who.did, limit=100)["records"] for space in mine}
            blobs = {space: server.xrpc(SPACE + "getBlob", token=token, space=space, repo=who.did, cid=cid) for space, cid in files.items()}
            return {"spaces": mine, "records": records, "blobs": blobs, "members": server.xrpc(MEMBERS + "listMembers", token=token, space=hers)["members"], "space": server.xrpc(SPACE + "getSpace", token=token, space=hers)}

        before = remember(world, alice)
        spaces = contents(alice)
        this.is_so("two spaces, and all that was written", {space: sum(one["collection"] == NOTE for one in all) for space, all in spaces["records"].items()}, {hers: 21, his: 21})
        move = Move(this, alice, new)
        tool(move)
        if tool is with_moover:
            before["preferences"] = [one for one in before["preferences"] if one["$type"] != "app.bsky.actor.defs#personalDetailsPref"]
        here = look(this, move, before, has_spaces=True)
        after = contents(here)
        for what, was in spaces.items():
            this.is_so(f"of the spaces, {what}", after[what], was)
        # Bob's server may still have the old document of Alice, for an hour at the most, and then it tells the old server. If that is ours it says no, and the new one hears of it later.
        last, first = rev(here, hers), network.last_request()
        write(bob, hers, "after the move")
        try:
            network.wait(lambda: rev(here, hers) > last, "news of Bob in Alice's space", 5)
        except TimeoutError:
            told = [(one["host"], one["status"]) for one in network.requests(first) if "notifyRepoUpdate" in one["path"]]
            this.notes.append(f"Bob's server has told {told}")
            if source == "ours":
                this.is_so("the old server doesn't take what isn't for it any more", (told or [None])[0], (old.host, 503))
        # When it hears of what Alice writes at the new server, it has to look at the new document.
        last = rev(bob, his)
        write(here, his, "after the move")
        network.wait(lambda: rev(bob, his) > last, "news of Alice in Bob's space", 90)
        last = rev(here, hers)
        write(bob, hers, "and once more")
        network.wait(lambda: rev(here, hers) > last, "news of Bob in Alice's space", 90)

    return run


for source, target in WAYS + FROM_COCOON:
    CASES[f"spaces, by the page with curl: {source} to {target}"] = with_spaces(source, target, with_page("## With curl", "### An account with spaces"))
    if MOOVER:
        CASES[f"spaces, with PDS MOOver: {source} to {target}"] = with_spaces(source, target, with_moover)


def the_page_without_the_old_server(this, kinds=("theirs", "ours")):
    """What it says to do before one goes, and then what to do when the old server is gone."""
    world, network = this.world, this.world.network
    for kind in kinds:
        old = Server(network, f"page-{kind}", kind, world.ours.binary if kind == "ours" else None)
        network.crawl(old)
        person = world.sign_up(old, "alice")
        world.live(person)
        folder = network.folder / "home" / f"page-alone-{kind}"
        folder.mkdir()
        secret, public = world.new_key()
        code = shlex.join([sys.executable, "-B", str(HERE / "code.py"), str(network.folder), person.email, "PLC", str(network.last_mail())])
        type_in(world, person, commands("## Before you go"), {"SIGN_IN_CODE": "", "WHO": person.handle, "OLD_PASSWORD": person.password, "OWN_KEY": public, "CODE": f"$({code})"}, folder)
        before = remember(world, person)
        network.end(old.name)
        for name in (old.host, f".{old.host}"):
            del network.places[name]
        network.set_places({})
        move = Move(this, person, world.ours)
        values = {"NEW": move.target.url, "DID": person.did, "NEW_HANDLE": move.handle, "EMAIL": move.email, "INVITE": "", "NEW_PASSWORD": move.password, "OWN_SECRET": secret}
        type_in(world, person, commands("### The old server is gone, or sends no code"), values, folder)
        # There is no copy of the preferences.
        look(this, move, before | {"preferences": []}, is_gone=True)


CASES["the page, without the old server"] = the_page_without_the_old_server
if net.COCOON:
    CASES["the page, without the old server, a cocoon"] = lambda this: the_page_without_the_old_server(this, ["cocoon"])


def there_and_back(source, target, tool):
    """The old server still has the account, turned off, when they come back to it."""

    def run(this):
        world = this.world
        person = world.sign_up(world.server(source), "alice")
        world.live(person)
        before = remember(world, person)
        away = Move(this, person, world.server(target))
        # With curl each file goes with its type.
        (BY_PAGE["with curl"] if target == "cocoon" else with_goat)(away)
        abroad = look(this, away, before)
        # They live there for a while: something new, something gone, something changed.
        ask = abroad.server.xrpc
        abroad.sign_in()
        picture = ask(R + "uploadBlob", b"\xff\xd8\xff\xe0" + os.urandom(20_000), abroad.token, kind="image/jpeg")["blob"]
        abroad.kinds[picture["ref"]["$link"]] = "image/jpeg"
        embed = {"$type": "app.bsky.embed.images", "images": [{"image": picture, "alt": ""}]}
        ask(R + "createRecord", {"repo": person.did, "collection": POST, "record": {"$type": POST, "text": "from abroad", "createdAt": NOW, "embed": embed}}, abroad.token)
        ask(R + "deleteRecord", {"repo": person.did, "collection": POST, "rkey": tid(3)}, abroad.token)
        ask(R + "deleteRecord", {"repo": person.did, "collection": POST, "rkey": tid(1_000_000)}, abroad.token)
        ask(R + "putRecord", {"repo": person.did, "collection": PROFILE, "rkey": "self", "record": {"$type": PROFILE, "displayName": "back soon"}}, abroad.token)
        ask("app.bsky.actor.putPreferences", {"preferences": PREFERENCES[:2]}, abroad.token)
        before = remember(world, abroad)
        # The account there has the handle and the password that it had.
        home = Move(this, abroad, person.server, person.handle)
        home.password = person.password
        tool(home)
        if tool is with_moover:
            before["preferences"] = [one for one in before["preferences"] if one["$type"] != "app.bsky.actor.defs#personalDetailsPref"]
        look(this, home, before, is_back=True)

    return run


for source, target in [*WAYS, ("second", "ours"), *FROM_COCOON]:
    CASES[f"{source} to {target} and back"] = there_and_back(source, target, lambda move: with_goat_steps(move, is_new=False))
BACK = with_page("## With goat, step by step", "### Back to a server where you were before", (1, 2))
CASES["ours to theirs and back, by the page"] = there_and_back("ours", "theirs", BACK)
CASES["from bsky.social to ours and back, by the page"] = there_and_back("social", "ours", BACK)
if MOOVER:
    CASES["from bsky.social to ours and back, with PDS MOOver"] = there_and_back("social", "ours", with_moover)


def taken_down(source, target):
    """An operator has taken the account down, and its owner may still leave."""

    def run(this):
        world = this.world
        person = world.sign_up(world.server(source), "alice")
        world.live(person)
        world.is_known(person)
        person.server.xrpc("com.atproto.admin.updateSubjectStatus", {"subject": {"$type": "com.atproto.admin.defs#repoRef", "did": person.did}, "takedown": {"applied": True}}, person.server.admin)
        person.is_taken_down = True
        before = remember(world, person)
        move = Move(this, person, world.server(target))
        if source == "theirs":
            # This server keeps such an account (docs/SURFACE.md), so the script ends there. Nothing has changed then.
            try:
                with_script(move)
                this.wrong.append("the reference lets them go by now: this case has to be a move like the others")
            except Refused as error:
                this.is_so("it is refused at the token", "getServiceAuth" in str(error) or "service auth token for the following method" in str(error))
            this.is_so("nobody is at the new server", world.server(target).xrpc(Y + "getRepoStatus", did=person.did, fine=False).status, 400)
            return
        with_script(move)
        look(this, move, before)

    return run


for source, target in WAYS + FROM_COCOON:
    CASES[f"{source} to {target}, taken down"] = taken_down(source, target)


def nothing_in_it(this, ways=WAYS):
    """Accounts without a single record, and with a few that are hard to carry."""
    world = this.world
    for source, target in ways:
        person = world.sign_up(world.server(source), "empty")
        person.server.xrpc("app.bsky.actor.putPreferences", {"preferences": PREFERENCES[:1]}, person.token)
        before = remember(world, person)
        move = Move(this, person, world.server(target))
        with_goat(move)
        look(this, move, before)
        person = world.sign_up(world.server(source), "strange")
        ask, token = person.server.xrpc, person.token
        deep = {"$type": "com.example.deep", "a": 1}
        for _ in range(255):
            deep = {"a": deep}
        records = [("com.example.deep", "deep", deep), ("com.example.long", "long", {"text": "ä" * 400_000}), ("com.example.keys", "a" * 512, {"": {"": ""}, "\u0000": "\u0000", "🦎" * 100: [[], {}, None, False, -(2**53) + 1]})]
        for collection, key, record in records:
            ask(R + "createRecord", {"repo": person.did, "collection": collection, "rkey": key, "record": record | {"$type": collection}, "validate": False}, token)
        ask("app.bsky.actor.putPreferences", {"preferences": PREFERENCES[:1]}, token)
        before = remember(world, person)
        move = Move(this, person, world.server(target))
        with_goat(move)
        look(this, move, before)


CASES["nothing in it, and strange things"] = nothing_in_it
if net.COCOON:
    CASES["nothing in it, and strange things: cocoon to ours"] = lambda this: nothing_in_it(this, [("cocoon", "ours")])
    CASES["nothing in it, and strange things: ours to cocoon"] = lambda this: nothing_in_it(this, [("ours", "cocoon")])


def with_an_app_password(this):
    """Whoever has only that can't take the account away, and hears so before anything has changed."""
    world = this.world
    for source, target in WAYS + FROM_COCOON:
        person = world.sign_up(world.server(source), "alice")
        world.live(person, posts=3)
        if not person.app_password:
            this.notes.append(f"{source} has no app passwords")
            continue
        theirs = dataclasses.replace(person, password=person.app_password)
        try:
            with_goat(Move(this, theirs, world.server(target)))
            this.wrong.append(f"{source} to {target}: an app password has moved the account")
        except Refused as error:
            this.notes.append(f"{source} to {target}: {error}")
        this.is_so(f"{source}: still active there", person.server.xrpc(Y + "getRepoStatus", did=person.did)["active"])
        this.is_so(f"{target}: nobody is there", world.server(target).xrpc(Y + "getRepoStatus", did=person.did, fine=False).status, 400)


CASES["with an app password"] = with_an_app_password


def interrupted(source, target):
    """Both servers are killed again and again, between any two steps."""

    def run(this):
        world = this.world
        person = world.sign_up(world.server(source), "alice")
        world.live(person)
        before = remember(world, person)
        move = Move(this, person, world.server(target))

        def pause(_):
            move.source.again()
            move.target.again()

        with_goat_steps(move, pause=pause)
        look(this, move, before)

    return run


for source, target in WAYS + FROM_COCOON:
    CASES[f"{source} to {target}, with kills"] = interrupted(source, target)


def without_the_old_server(this, kinds=("theirs", "ours")):
    """The old server is gone for good. They have a file of their repository, their blobs, and a rotation key of their own in the directory."""
    world, network = this.world, this.world.network
    for kind in kinds:
        old = Server(network, f"gone-{kind}", kind, world.ours.binary if kind == "ours" else None)
        network.crawl(old)
        person = world.sign_up(old, "alice")
        world.live(person)
        secret, public = world.new_key()
        goat, folder = lambda *args: world.goat(person, *args, folder=folder), network.folder / "home" / f"alone-{kind}"  # noqa: B023, E731
        folder.mkdir()
        goat("account", "login", "-u", person.did, "-p", person.password, "--pds-host", old.url)
        before_mail = network.last_mail()
        goat("account", "plc", "request-token")
        goat("account", "plc", "add-rotation-key", "--first", "--token", network.code(person.email, "PLC", before_mail), public)
        goat("repo", "export", "-o", "repo.car", person.did)
        goat("blob", "export", "-o", "blobs", person.did)
        before = remember(world, person)
        network.end(old.name)
        for name in (old.host, f".{old.host}"):
            del network.places[name]
        network.set_places({})

        # A key of their own signs for the account now, and with it the token for the new server.
        target = world.ours
        signing, signing_public = world.new_key()

        def operation(*changes, keys=None):
            changed = json.loads(goat("plc", "update", *changes, person.did)) | (keys or {})  # noqa: B023
            (folder / "operation.json").write_text(json.dumps(changed))  # noqa: B023
            (folder / "signed.json").write_text(goat("plc", "sign", "--plc-signing-key", secret, "operation.json"))  # noqa: B023
            goat("plc", "submit", "--did", person.did, "signed.json")  # noqa: B023

        operation("--atproto-key", signing_public)
        token = goat("account", "service-auth-offline", "--atproto-signing-key", signing, "--iss", person.did, "--lxm", S + "createAccount", "--aud", target.did()).strip()
        move = Move(this, person, target)
        where = ["--pds-host", target.url, "--handle", move.handle, "--password", move.password, "--email", move.email]
        goat("account", "create", *where, "--existing-did", person.did, "--service-auth", token)
        goat("account", "login", "-u", person.did, "-p", move.password, "--pds-host", target.url)
        goat("repo", "import", "repo.car")
        for file in sorted((folder / "blobs").iterdir()):
            goat("blob", "upload", file)
        target.xrpc("app.bsky.actor.putPreferences", {"preferences": PREFERENCES}, move.arrived().sign_in())
        recommended = json.loads(goat("account", "plc", "recommended"))
        # goat takes no other key of the old server out of it, such as the one for spaces.
        operation("--pds", target.url, "--handle", move.handle, keys={"rotationKeys": [public, *recommended["rotationKeys"]], "verificationMethods": recommended["verificationMethods"]})
        goat("account", "activate")
        look(this, move, before, is_gone=True)


CASES["without the old server"] = without_the_old_server
if net.COCOON:
    CASES["without the old server, a cocoon"] = lambda this: without_the_old_server(this, ["cocoon"])


def to_a_new_server(this):
    """Whoever moves is the first at a server that no relay has ever read. Nobody else asks one to come."""
    world, network = this.world, this.world.network
    for source in ("theirs", "ours"):
        person = world.sign_up(world.server(source), "alice")
        world.live(person, posts=3)
        before = remember(world, person)
        move = Move(this, person, Server(network, f"unknown-to-{source}", "ours", world.ours.binary))
        with_goat(move)
        look(this, move, before)
        network.end(move.target.name)


CASES["to a server that nobody knows yet"] = to_a_new_server


# ---- What this server fetches by itself

PULL = "at.hailey.diamondback."


def with_pull(move, meanwhile=None, patience=600, is_new=True):
    """Nobody sends the repository or the blobs: the new server fetches them (docs/MOVING.md). `meanwhile` happens while it does."""
    person, new = move.person, move.arrived()
    if is_new:
        with_account(move)
    new.sign_in()
    ask = move.target.xrpc
    ask(PULL + "startPull", b"", new.token)
    if meanwhile:
        meanwhile(lambda: ask(PULL + "getPull", token=new.token))
    end = time.monotonic() + patience
    while (state := ask(PULL + "getPull", token=new.token))["state"] == "running" and time.monotonic() < end:
        time.sleep(0.2)
    move.case.notes.append(f"the pull: {json.dumps(state)[:400]}")
    expected = ask(S + "checkAccountStatus", token=new.token)["expectedBlobs"]
    move.case.is_so("the pull is done", (state["state"], state["blobs"]["missing"], state["blobs"]["fetched"]), ("done", 0, expected))
    ask("app.bsky.actor.putPreferences", {"preferences": person.server.xrpc("app.bsky.actor.getPreferences", token=person.sign_in())["preferences"]}, new.token)
    end_move(move, new)


def with_account(move):
    """The account at the new server, and nothing else."""
    person = move.person
    token = person.server.xrpc(S + "getServiceAuth", token=person.sign_in(), aud=move.target.did(), lxm=S + "createAccount")["token"]
    body = {"did": person.did, "handle": move.handle, "email": move.email, "password": move.password} | ({"inviteCode": move.invite} if move.invite else {})
    move.target.xrpc(S + "createAccount", body, token)


def end_move(move, new, is_off=True):
    """The DID, and then on here and off there."""
    person, ask = move.person, move.target.xrpc
    # Whoever has asked ours a moment ago gets no other mail: the code in that one is good.
    if not move.before or move.source.kind == "theirs":
        move.before = move.world.network.last_mail()
    person.server.xrpc(I + "requestPlcOperationSignature", b"", person.token)
    wanted = ask(I + "getRecommendedDidCredentials", token=new.token)
    signed = person.server.xrpc(I + "signPlcOperation", wanted | {"token": move.code()}, person.token)
    ask(I + "submitPlcOperation", signed, new.token)
    ask(S + "activateAccount", b"", new.token)
    if is_off:
        person.server.xrpc(S + "deactivateAccount", {}, person.token)


def pulled(source, how="", blobs=40):
    def run(this):
        world, network = this.world, this.world.network
        way = how.replace(" ", "-") or "plain"
        target = Server(network, f"puller-{source}-{way}", "ours", world.ours.binary, more={"PULL": "true", "BLOB_LIMIT": VIDEO})
        network.crawl(target)
        more = {"BLOB_LIMIT" if source == "ours" else "BLOB_UPLOAD_LIMIT": VIDEO} | ({"RATE_LIMITS_ENABLED": "false"} if how == "with limits" else {})
        old = world.server("social") if source == "social" else Server(network, f"pulled-{source}-{way}", source, world.ours.binary if source == "ours" else None, more=more)
        network.crawl(old)
        person = world.sign_up(old, "alice")
        world.live(person, blobs=blobs)
        # One that goes into a file here, and takes some seconds
        world.film(person, 9_000_000)
        before = remember(world, person)
        move = Move(this, person, target)
        if how == "with limits":
            # So many requests in 5 minutes are too many for it.
            old.more = {"BLOB_UPLOAD_LIMIT": VIDEO}
            old.again(signal.SIGTERM)

        def away(state):
            """The old server is gone in the middle of it, for a while."""
            network.wait(lambda: state()["blobs"]["fetched"] > 0, "the first blob", 60)
            network.end(old.name, signal.SIGKILL)
            time.sleep(12)
            this.notes.append(f"while it was away: {json.dumps(state())[:400]}")
            this.is_so("it goes on", state()["state"], "running")
            old.start()

        def killed(state):
            """Our server is killed again and again meanwhile."""
            for _ in range(4):
                time.sleep(0.4)
                target.again()

        if how == "slow":
            network.set_way(old.name, far=400, rate=200_000)
        elif how == "without lengths":
            network.set_way(old.name, unsaid=1)
        elif how in ("away", "killed"):
            network.set_way(old.name, far=100, rate=4_000_000)
        if how == "by the page":
            with_page("## With curl", "### The new server fetches it", (2, 4))(move)
        else:
            with_pull(move, {"away": away, "killed": killed}.get(how), patience=1500)
        network.set_way(old.name)
        look(this, move, before)
        network.end(target.name)
        if source != "social":
            network.end(old.name)

    return run


CASES["fetched by the new server, by the page: from bsky.social to ours"] = pulled("social", "by the page")


def pulled_from_nowhere(this):
    """The old server goes for good before everything has come. What it says then, and that the owner can stop it and go on with a copy."""
    world, network = this.world, this.world.network
    target = Server(network, "puller-nowhere", "ours", world.ours.binary, more={"PULL": "true"})
    old = Server(network, "pulled-nowhere", "theirs")
    person = world.sign_up(old, "alice")
    world.live(person, posts=3)
    move = Move(this, person, target)
    with_account(move)
    network.end(old.name)
    new = move.arrived()
    new.sign_in()
    state = target.xrpc(PULL + "startPull", b"", new.token)
    time.sleep(25)
    state = target.xrpc(PULL + "getPull", token=new.token)
    this.notes.append(json.dumps(state))
    this.is_so("it says that it doesn't get there, and when it tries again", (state["state"], "problem" in state, "nextTryAt" in state), ("running", True, True))
    state = target.xrpc(PULL + "stopPull", b"", new.token)
    this.is_so("it ends when it's told", state["state"], "stopped")
    network.end(target.name)


def who_says_what(this):
    """What an account behind bsky.social hears from whom, by what the reference sends to an entryway and takes from it. Then goat with that address, as people know it, and what helps then."""
    world, network = this.world, this.world.network
    person = world.sign_up(world.server("social"), "alice")
    front, shard, is_so = world.entryway, person.server, this.is_so
    world.live(person, posts=3)
    is_so("a PDS behind it has the account", (person.handle.endswith(f".{net.SOCIAL}"), shard.host.endswith(net.HOSTS)), (True, True))
    session = front.xrpc(S + "createSession", {"identifier": person.handle, "password": person.password})
    is_so("each session comes with the document, which names that PDS", session["didDoc"]["service"][0]["serviceEndpoint"], shard.url)

    # The token for the new server. The PDS has the account's signing key, and the entryway passes on what it is asked.
    for at in (front, shard):
        token = at.xrpc(S + "getServiceAuth", token=session["accessJwt"], aud=world.ours.did(), lxm=S + "createAccount")["token"]
        header, claims = (json.loads(base64.urlsafe_b64decode(part + "=" * (-len(part) % 4))) for part in token.split(".")[:2])
        is_so(f"who speaks in the token from {at.host}, and to whom", (claims["iss"], claims["aud"], claims["lxm"], header["alg"]), (person.did, world.ours.did(), S + "createAccount", "ES256K"))

    wanted = shard.xrpc(I + "getRecommendedDidCredentials", token=person.token)
    is_so("the rotation key is the entryway's, and the address the PDS's", (wanted["rotationKeys"], wanted["services"]["atproto_pds"]["endpoint"], wanted["alsoKnownAs"]), ([front.public["plc"]], shard.url, [f"at://{person.handle}"]))
    cid = shard.xrpc(Y + "listBlobs", did=person.did)["cids"][0]
    for what, more in (("getRepo", {}), ("getBlob", {"cid": cid})):
        is_so(f"{what} at the PDS, and not at the entryway", (shard.xrpc(Y + what, fine=False, did=person.did, **more).status, front.xrpc(Y + what, fine=False, did=person.did, **more).status != 200), (200, True))

    # As people know it. goat asks the server that it's told for the repository.
    before = remember(world, person)
    move = Move(this, person, world.ours)
    try:
        with_goat(move, names_it=True)
        this.wrong.append("goat has moved an account from the entryway's address")
    except Refused as error:
        is_so("goat ends at the repository", "failed exporting repo" in str(error))
        this.notes.append(str(error))
    is_so("who has mailed the code", network.mails(person.email)[-1]["from"], "noreply@bsky.app")
    is_so("the account is active where it was", shard.xrpc(Y + "getRepoStatus", did=person.did)["active"])
    # The new server has an account by now, and everything else is as on the page.
    script = "### Back to a server where you were before"
    with_page("## With goat, step by step", script, (1, 2))(move)
    look(this, move, before)
    log = network.site("plc").ask("GET", f"/{person.did}/log").json()
    is_so("the entryway's key has signed, and has no say any more", (log[-2]["rotationKeys"], front.public["plc"] in log[-1]["rotationKeys"]), ([front.public["plc"]], False))
    # Whoever signs in there later still gets a session, to an account that is off.
    session = front.xrpc(S + "createSession", {"identifier": person.did, "password": person.password})
    is_so("the old password still opens the old account", (session["active"], session["status"], session["handle"]), (False, "deactivated", person.handle))


def off_at_the_entryway(this):
    """Somebody has moved away and turns the old account off much later. The PDS speaks to the entryway with the old signing key, which the DID doesn't name any more, so the entryway itself is the one to ask, as the page says."""
    world = this.world
    person = world.sign_up(world.server("social"), "alice")
    world.live(person, posts=3)
    before = remember(world, person)
    move = Move(this, person, world.ours)
    with_account(move)
    new = move.arrived()
    new.sign_in()
    world.ours.xrpc(R + "importRepo", person.server.xrpc(Y + "getRepo", did=person.did), new.token, kind=CAR)
    for cid in before["blobs"]:
        world.ours.xrpc(R + "uploadBlob", person.server.xrpc(Y + "getBlob", did=person.did, cid=cid, fine=False).body, new.token, kind="*/*")
    world.ours.xrpc("app.bsky.actor.putPreferences", {"preferences": before["preferences"]}, new.token)
    end_move(move, new, is_off=False)
    folder = world.network.folder / "home" / f"later-{person.name}"
    folder.mkdir()
    type_in(world, person, "DID=\nOLD_PASSWORD=\n" + commands("## From Bluesky's servers"), {"DID": person.did, "OLD_PASSWORD": person.password}, folder)
    look(this, move, before)


CASES["from bsky.social: who says what"] = who_says_what
CASES["from bsky.social: turned off later"] = off_at_the_entryway


def pulled_aside(source):
    """The old server has its files elsewhere. This server doesn't go there, and says so at once. What it has fetched is of use all the same."""

    def run(this):
        world, network = this.world, this.world.network
        target = Server(network, f"puller-{source}-aside", "ours", world.ours.binary, more={"PULL": "true"})
        network.crawl(target)
        old = world.server(source)
        person = world.sign_up(old, "alice")
        world.live(person)
        before = remember(world, person)
        move = Move(this, person, target)
        with_account(move)
        new = move.arrived()
        new.sign_in()
        network.set_way(old.name, aside=1)
        try:
            target.xrpc(PULL + "startPull", b"", new.token)
            state = network.wait(lambda: (one := target.xrpc(PULL + "getPull", token=new.token))["state"] != "running" and one, "the end of it", 30)
            this.is_so("it ends, and says why", (state["state"], state["repository"]["isHere"], "to another address" in state["problem"]), ("failed", True, True))
            with_page("## With curl", change=is_there)(move)
        finally:
            network.set_way(old.name)
        look(this, move, before)
        network.end(target.name)

    return run


for source in ("theirs", *(["cocoon"] if net.COCOON else [])):
    CASES[f"fetched by the new server, files elsewhere: {source} to ours"] = pulled_aside(source)


def past_a_proxy(this):
    """A proxy in front of the new server takes less at once than the repository has. goat ends there, and nothing has changed for anybody. Then the new server fetches everything, by a way that has no such proxy."""
    world, network = this.world, this.world.network
    target = Server(network, "narrow", "ours", world.ours.binary, proxy="cap=130000", more={"PULL": "true", "BLOB_LIMIT": VIDEO})
    network.crawl(target)
    refused = world.ours.xrpc(PULL + "getPull", token=world.sign_up(world.ours, "nobody").token, fine=False).json()
    this.is_so("a server that fetches nothing says so", refused["error"], "MethodNotImplemented")
    for source in ("theirs", "ours"):
        person = world.sign_up(world.server(source), "alice")
        world.live(person, posts=1000)
        before = remember(world, person)
        move = Move(this, person, target)
        try:
            with_goat(move)
            this.wrong.append("the proxy has let everything through")
        except Refused as error:
            this.is_so("goat says why", "413" in str(error) and "importing repo" in str(error))
        this.is_so("the account is active where it was", person.server.xrpc(Y + "getRepoStatus", did=person.did)["active"])
        with_pull(move, is_new=False)
        look(this, move, before)


CASES["fetched by the new server, past a proxy"] = past_a_proxy


def in_pieces(this):
    """A proxy that lets less through than the repository has, and a file that goes there in pieces."""
    world, network = this.world, this.world.network
    by_the_page = with_page("## With curl", "### A repository that is larger than a proxy lets through", (2, 3))
    person = world.sign_up(world.server("ours"), "alice")
    try:
        by_the_page(Move(this, person, world.server("theirs")))
        this.wrong.append("a server that takes no pieces has got the account")
    except Refused as error:
        this.is_so("whoever tries it where it doesn't work hears so", "takes no pieces" in str(error))
    this.is_so("and is still where they were", world.server("ours").xrpc(Y + "getRepoStatus", did=person.did)["active"])
    target = Server(network, "slot", "ours", world.ours.binary, proxy="cap=130000", more={"BLOB_LIMIT": VIDEO})
    network.crawl(target)
    for source in ("theirs", "ours"):
        person = world.sign_up(world.server(source), "alice")
        world.live(person, posts=1500)
        before = remember(world, person)
        move, first = Move(this, person, target), network.last_request()
        by_the_page(move)
        pieces = [one for one in network.requests(first) if one["path"].startswith("/imports/") and one["method"] == "PATCH"]
        this.is_so("it took several pieces, each of which the proxy let through", len(pieces) > 2 and max(one["sent"] for one in pieces) <= 100_000)
        look(this, move, before)


CASES["in pieces, by the page"] = in_pieces

for source in ("theirs", "ours", *(["cocoon"] if net.COCOON else [])):
    for how in ("", "by the page", "slow", "away", "killed", "without lengths"):
        CASES[f"fetched by the new server{', ' if how else ''}{how}: {source} to ours"] = pulled(source, how)
CASES["fetched by the new server, from nowhere"] = pulled_from_nowhere


def many_blobs(source, target, count=5000):
    """An account with thousands of pictures. Where they come from there are no limits, as nobody uploads so many in a day. Where they go there are."""

    def run(this):
        world, network = this.world, this.world.network
        without = {"RATE_LIMITS": "false"} if source == "ours" else {"RATE_LIMITS_ENABLED": "false"}
        old = Server(network, f"rich-{source}-{target}", source, world.ours.binary if source == "ours" else None, more=without)
        network.crawl(old)
        person = world.sign_up(old, "rich")
        began = time.monotonic()
        world.live(person, posts=10, blobs=count)
        this.notes.append(f"{count} uploads and the posts with them took {time.monotonic() - began:.0f} s")
        before = remember(world, person)
        new = world.server(target)
        if target == "theirs":
            # One that doesn't count how many files come in a day.
            new = Server(network, "roomy", "theirs", more={"RATE_LIMITS_ENABLED": "false"})
            network.crawl(new)
        move, began, first = Move(this, person, new), time.monotonic(), network.last_request()
        with_goat(move)
        this.notes.append(f"the move took {time.monotonic() - began:.0f} s")
        answers = collections.Counter(one["status"] for one in network.requests(first) if "uploadBlob" in one["path"])
        this.notes.append(f"what the uploads were answered: {dict(answers)}")
        status = move.target.xrpc(S + "checkAccountStatus", token=move.arrived().sign_in())
        this.notes.append(f"of {status['expectedBlobs']} blobs {status['importedBlobs']} are here")
        look(this, move, before)

    return run


for source, target in WAYS + FROM_COCOON:
    CASES[f"{source} to {target}, 5,000 blobs"] = many_blobs(source, target)


def with_video(source, target, tool):
    """The largest video that a post may have. What the new server took for it is in the notes."""

    def run(this):
        world, network = this.world, this.world.network
        person = world.sign_up(world.server(source), "alice")
        world.live(person, posts=3)
        world.film(person, VIDEO)
        before = remember(world, person)
        new = Server(network, f"films-of-{person.name}", target, world.ours.binary if target == "ours" else None, more={"PULL": "true", "BLOB_LIMIT": VIDEO} if target == "ours" else {"BLOB_UPLOAD_LIMIT": VIDEO})
        network.crawl(new)
        move, began = Move(this, person, new), time.monotonic()
        tool(move)
        this.notes.append(f"{time.monotonic() - began:.0f} s, and {new.most_memory()} MB at the most in the new server")
        look(this, move, before)
        network.end(new.name)

    return run


for source, target, word, tool in (
    *((("cocoon", "ours", "the page, with curl", BY_PAGE["with curl"]), ("cocoon", "ours", "the new server fetching it", with_pull)) if net.COCOON else ()),
    ("theirs", "ours", "goat migrate", with_goat),
    ("theirs", "ours", "the page, with curl", BY_PAGE["with curl"]),
    ("theirs", "ours", "the new server fetching it", with_pull),
    ("theirs", "ours", "the script", with_script),
    ("ours", "theirs", "the page, step by step", BY_PAGE["step by step"]),
):
    CASES[f"a video of 300 MB: {source} to {target} with {word}"] = with_video(source, target, tool)


def large(source, target, tool, records=int(os.environ.get("RECORDS", 1_000_000)), is_narrow=False, blobs=0):
    """An account with a million records, as life would have made them, and no blobs, or so many. What it cost is in the notes. `is_narrow`: the new server stands behind a proxy that takes 100 MB at once, and
    waits 100 s for an answer."""

    def run(this):
        world, network = this.world, this.world.network
        # Imports have a setting of their own there.
        roomy = {"RATE_LIMITS_ENABLED": "false", "MAX_REPO_IMPORT_SIZE": 2 << 30} | ({"NODE_OPTIONS": os.environ["NODE_OPTIONS_THERE"]} if "NODE_OPTIONS_THERE" in os.environ else {})
        name = f"{source}-{target}-{this.name.rpartition(' ')[2].lower()}"
        old = Server(network, f"vast-{name}", source, world.ours.binary if source == "ours" else None, more={"RATE_LIMITS": "false"} if source == "ours" else roomy if source == "theirs" else {})
        network.crawl(old)
        person = world.sign_up(old, "vast")
        with open(network.folder / "large", "a") as file:
            file.write(person.did + "\n")
        importer, car = network.work / "import", network.folder / "vast.car"
        took = {}

        def step(what, do):
            began = time.monotonic()
            found = do()
            took[what] = round(time.monotonic() - began, 1)
            return found

        def contents(server, token):
            data = server.xrpc(Y + "getRepo", token=token, did=person.did)
            car.write_bytes(data)
            if "cocoon" in (source, target):
                # Here it's about what the tree has, and not about what else is in the file.
                records, wrong = net.modules().verify(data, person.did, world.signer(person.did))
                return len(records), hashlib.sha256(repr(sorted(records.items())).encode()).hexdigest(), wrong
            said = subprocess.run([importer, "sum", "-file", car], check=True, stdout=subprocess.PIPE, text=True).stdout
            # Its commit is another one at each server.
            return said.split(":")[1].split()[0], said.split()[-1], server.xrpc(S + "checkAccountStatus", token=token)["indexedRecords"]

        subprocess.run([importer, "make", "-shape", "words", "-records", str(records), "-did", person.did, "-file", car], check=True, stdout=subprocess.DEVNULL)
        old.xrpc(S + "deactivateAccount", {}, person.token)
        step("into the old server", lambda: old.xrpc(R + "importRepo", car.read_bytes(), person.token, kind=CAR))
        old.xrpc(S + "activateAccount", b"", person.token)
        old.xrpc("app.bsky.actor.putPreferences", {"preferences": PREFERENCES}, person.token)
        old.xrpc(R + "createRecord", {"repo": person.did, "collection": POST, "record": {"$type": POST, "text": "that was a lot", "createdAt": NOW}}, person.token)
        if blobs:
            step(f"{blobs} blobs into the old server", lambda: world.live(person, posts=0, blobs=blobs))

        def files(server, token):
            cids, cursor = [], ""
            while (page := server.xrpc(Y + "listBlobs", token=token, did=person.did, limit=1000, **({"cursor": cursor} if cursor else {})))["cids"]:
                cids, cursor = cids + page["cids"], page.get("cursor")
                if not cursor:
                    break
            return sorted(cids)

        there = files(old, person.token)
        world.is_known(person)
        before = step("the old server's export", lambda: contents(old, person.token))
        this.notes.append(f"{old.xrpc(S + 'checkAccountStatus', token=person.token)['indexedRecords']} records, {car.stat().st_size >> 20} MB")

        new = world.server(target)
        if blobs and target == "ours":
            new = Server(network, f"roomy-{name}", "ours", world.ours.binary, more={"PULL": "true"})
            network.crawl(new)
        elif target == "theirs":
            new = Server(network, f"roomy-{name}", "theirs", more=roomy)
            network.crawl(new)
        elif is_narrow:
            new = Server(network, f"narrow-{name}", "ours", world.ours.binary, proxy="cap=100000000 patience=100", more={"PULL": "true"})
            network.crawl(new)
        move, first = Move(this, person, new), network.last_request()
        move.piece = 90_000_000
        step(f"the move to {target}", lambda: tool(move))
        this.notes.append(f"seconds: {took}. The new server had {move.target.most_memory()} MB at the most, and the old one {old.most_memory()}")
        for one in network.requests(first):
            if "Repo" in one["path"] and one["ms"] > 1000:
                this.notes.append(f"{one['host']}{one['path'].partition('?')[0]}: {one['status']} after {one['ms'] / 1000:.0f} s, {one['sent'] >> 20} MB in, {one['got'] >> 20} MB out")
        new = move.arrived()
        new.sign_in()
        this.is_so("everything is there", contents(new.server, new.token), before)
        this.is_so("and all blobs", (len(there) >= blobs, files(new.server, new.token)), (True, there))
        for cid in there:
            blob = new.server.xrpc(Y + "getBlob", fine=False, did=person.did, cid=cid)
            this.is_so(f"the blob {cid}", blob.status == 200 and cid_text(cid_of(RAW, blob.body)) == cid)
        this.is_so("active at the new server, and nowhere else", (new.server.xrpc(Y + "getRepoStatus", did=person.did)["active"], old.xrpc(Y + "getRepoStatus", did=person.did)["active"]), (True, False))
        made = new.server.xrpc(R + "createRecord", {"repo": person.did, "collection": POST, "record": {"$type": POST, "text": "here I am", "createdAt": NOW}}, new.token)
        this.is_so("whoever follows the relay knows the last commit", (world.network.seen(person.did) or {}).get("rev") if world.is_known(new) and made else None, new.server.xrpc(Y + "getLatestCommit", did=person.did)["rev"])
        network.end(old.name)
        if move.target.name not in ("theirs", "ours", "second", "cocoon"):
            network.end(move.target.name)

    return run


# These take minutes each, and run only if they are asked for.
LARGE = {"fetched, from a server with limits: 4,000 blobs": pulled("theirs", "with limits", 4000)}
for source, target in WAYS if net.IMPORT_TOOL.exists() else ():
    for word, tool in {"migrate": with_goat, "curl": BY_PAGE["with curl"], "script": with_script}.items():
        LARGE[f"a million records: {source} to {target} with {word}"] = large(source, target, tool)
    if MOOVER:
        LARGE[f"a million records: {source} to {target} with MOOver"] = large(source, target, with_moover)
if net.IMPORT_TOOL.exists():
    LARGE["a million records: ours to a narrow one, in pieces"] = large("ours", "ours", with_page("## With curl", "### A repository that is larger than a proxy lets through", (2, 3)), is_narrow=True)
    LARGE["a million records: ours to a narrow one, fetched"] = large("ours", "ours", with_page("## With curl", "### The new server fetches it", (2, 4)), is_narrow=True)


if net.IMPORT_TOOL.exists():
    for source, target in FROM_COCOON:
        for word, tool in {"migrate": with_goat, "curl": BY_PAGE["with curl"], "script": with_script}.items():
            LARGE[f"200,000 records and 2,000 blobs: {source} to {target} with {word}"] = large(source, target, tool, 200_000, blobs=2000)
    if net.COCOON:
        LARGE["200,000 records and 2,000 blobs: cocoon to ours, fetched"] = large("cocoon", "ours", with_page("## With curl", "### The new server fetches it", (2, 4)), 200_000, blobs=2000)


def at_once(this, ways=WAYS):
    """Many moves, one after the other, with everybody as far away as they are for most. Both servers have news of the account at nearly the same moment, and it has to end as active."""
    world, network = this.world, this.world.network
    for source, target in ways:
        world.server(source), world.server(target)
    for name, far in (("plc", 60), ("ours", 25), ("second", 25), ("theirs", 25), ("cocoon", 25)):
        network.set_way(name, far=far)
    try:
        for source, target in ways:
            moved = []
            for _ in range(int(os.environ.get("AT_ONCE", 12))):
                person = world.sign_up(world.server(source), "quick")
                move = Move(this, person, world.server(target))
                with_goat(move)
                moved.append(person.did)

            def lost():
                return [did for did in moved if (network.seen(did) or {}).get("status") != "active"]  # noqa: B023

            time.sleep(8)
            if first := lost():
                # Ours says so once more after a minute.
                this.notes.append(f"{source} to {target}: {len(first)} of {len(moved)} were off for others at first")
                time.sleep(70)
            states = [(network.seen(did) or {}).get("status") for did in moved]
            this.is_so(f"{source} to {target}: active for whoever follows the relay", (states.count("active"), "of", len(states)), (len(states), "of", len(states)))
            for did in lost():
                this.notes.append(f"{did}: {' '.join(network.seen(did)['events'])}")
    finally:
        for name in ("plc", "ours", "second", "theirs", "cocoon"):
            network.set_way(name)


CASES["at once"] = at_once
if net.COCOON:
    CASES["at once: cocoon to ours"] = lambda this: at_once(this, [("cocoon", "ours")])


# ---- What cocoon has and others haven't


def with_device(kind, tool):
    """Signing in takes a code from an authenticator app, a YubiKey or a sheet of paper, and no mail comes."""

    def run(this):
        world = this.world
        person = world.sign_up(world.server("cocoon"), "alice")
        world.live(person, posts=3)
        person.has_factor, person.device = True, kind(person)
        before = remember(world, person)
        mails = len(world.network.mails(person.email))
        move = Move(this, person, world.ours)
        tool(move)
        if tool is with_moover:
            before["preferences"] = [one for one in before["preferences"] if one["$type"] != "app.bsky.actor.defs#personalDetailsPref"]
        this.is_so("the only mail from the old server is the one with the code for the DID", [one["subject"] for one in world.network.mails(person.email)[mails:] if "PLC" not in one["subject"] and one["from"].endswith(person.server.host)], [])
        look(this, move, before)

    return run


def from_elsewhere(this):
    """They have come to cocoon from the reference before, and move on to ours. Nobody whom they have left has a say in their DID."""
    world = this.world
    person = world.sign_up(world.theirs, "alice")
    world.live(person)
    before = remember(world, person)
    first = Move(this, person, world.server("cocoon"))
    BY_PAGE["with curl"](first)
    here = look(this, first, before)
    before = remember(world, here)
    second = Move(this, here, world.ours)
    BY_PAGE["with curl"](second)
    look(this, second, before)


def off_before(source, target, tool, sees):
    """The account is off already when they go. Others hear nothing of its files then, but its owner does."""

    def run(this):
        world = this.world
        person = world.sign_up(world.server(source), "alice")
        world.live(person)
        before = remember(world, person)
        person.server.xrpc(S + "deactivateAccount", {}, person.token)
        move = Move(this, person, world.server(target))
        try:
            tool(move)
        except Refused as error:
            this.is_so("somebody who doesn't say who they are gets nothing", sees, False)
            this.notes.append(str(error)[-300:])
            this.is_so("the DID is where it was", world.home(person.did), person.server.url)
            # On again where it was, and then by the page once more
            person.sign_in()
            person.server.xrpc(S + "activateAccount", b"", person.token)
            with_page("## With curl", change=is_there)(move)
        else:
            this.is_so("its owner gets everything", sees)
        look(this, move, before)

    return run


def broken_off(source, target):
    """They stop after each step of the page, and begin once more with an account that is at the new server already."""

    def run(this):
        world = this.world
        for step in range(2, 8):
            person = world.sign_up(world.server(source), "alice")
            world.live(person, posts=20)
            before = remember(world, person)
            move = Move(this, person, world.server(target))
            with_page("## With curl", change=lambda script, step=step: script[: script.index(f"\n# {step}. ")])(move)
            status = person.server.xrpc(Y + "getRepoStatus", did=person.did)["active"]
            this.is_so(f"active at the old server before step {step}", status)
            if step == 7:
                # The DID names the new server by now. Beginning anew ends at the sixth step, and the seventh is all that is left.
                try:
                    with_page("## With curl", change=is_there)(move)
                    this.wrong.append("a second operation went through")
                except Refused as error:
                    this.notes.append(f"all of it again after step 6: {str(error)[-250:]}")
                with_page("## With curl", change=lambda script: "\n".join([is_there(script).partition("\n# 2. ")[0].replace("OLD=$(", "_=$("), script[script.index("\n# 7. ") :]]))(move)
            else:
                with_page("## With curl", change=is_there)(move)
            look(this, move, before)

    return run


def a_long_life(source, target, tool, seed=0):
    """Years with things written, changed, deleted and written again, the same thing under several keys, and files that no record names any more."""

    def run(this):
        world, chance = this.world, random.Random(seed)
        person = world.sign_up(world.server(source), "old")
        world.live(person, posts=50)
        ask, token, did, keys = person.server.xrpc, person.token, person.did, []

        def picture():
            """One of 12. It goes when the last record that names it does, so it is sent each time."""
            blob = ask(R + "uploadBlob", b"\xff\xd8\xff\xe0" + f"{person.name} {chance.randrange(12)}".encode() * 900, token, kind="image/jpeg")["blob"]
            person.kinds[blob["ref"]["$link"]] = "image/jpeg"
            return blob

        def thing():
            """One of few, so that many are the same."""
            collection = chance.choice((POST, LIKE, "com.example.thing"))
            record = {"$type": collection, "text": f"{chance.randrange(6)}", "createdAt": NOW}
            if chance.random() < 0.3:
                record["embed"] = {"$type": "app.bsky.embed.images", "images": [{"image": picture(), "alt": ""}]}
            return collection, record

        for number in range(700):
            what, (collection, record) = chance.random(), thing()
            if what < 0.5 or not keys:
                keys.append((collection, tid(2_000_000 + chance.randrange(1 << 40))))
                ask(R + "createRecord", {"repo": did, "collection": collection, "rkey": keys[-1][1], "record": record, "validate": False}, token)
            elif what < 0.7:
                collection, rkey = chance.choice(keys)
                ask(R + "putRecord", {"repo": did, "collection": collection, "rkey": rkey, "record": record | {"$type": collection}, "validate": False}, token)
            elif what < 0.95:
                collection, rkey = keys.pop(chance.randrange(len(keys)))
                ask(R + "deleteRecord", {"repo": did, "collection": collection, "rkey": rkey}, token)
            else:
                gone, new = [keys.pop() for _ in range(min(len(keys), 5))], [(thing(), tid(3_000_000 + chance.randrange(1 << 40))) for _ in range(9)]
                writes = [{"$type": R + "applyWrites#delete", "collection": collection, "rkey": rkey} for collection, rkey in gone]
                writes += [{"$type": R + "applyWrites#create", "collection": collection, "rkey": rkey, "value": record} for (collection, record), rkey in new]
                keys += [(collection, rkey) for (collection, _), rkey in new]
                ask(R + "applyWrites", {"repo": did, "writes": writes, "validate": False}, token)
        before = remember(world, person)
        this.is_so("the old server has what was written", {f"{collection}/{rkey}" for collection, rkey in keys} <= set(before["records"]))
        # The file that people get has what is there now, and perhaps more.
        move = Move(this, person, world.server(target))
        tool(move)
        look(this, move, before)

    return run


def an_agent(this):
    """An account that somebody made for a program. It can't change its DID itself, but whoever holds the key that comes first there can."""
    world, network = this.world, this.world.network
    old = Server(network, "agency", "cocoon")
    # The setting names the account that may make others.
    owner = world.sign_up(old, "owner")
    old.more["AGENT_PRINCIPALS"] = owner.did
    old.again()
    network.crawl(old)
    # The relay tries again after some seconds, and hears only what comes from then on.
    time.sleep(6)
    secret, public = world.new_key()
    made = old.xrpc("at.hailey.cocoon.createAgent", {"handle": f"helper.{old.host}", "recoveryKey": public}, owner.sign_in())
    agent = Person("helper", old, made["handle"], f"helper@mail.{DOMAIN}", made["password"], made["did"])
    agent.sign_in()
    world.live(agent, posts=5)
    before = remember(world, agent)
    move = Move(this, agent, world.ours)
    try:
        BY_PAGE["with curl"](move)
        this.wrong.append("it has moved itself")
    except Refused as error:
        this.notes.append(str(error)[-300:])
    this.is_so("it is where it was", world.home(agent.did), old.url)
    # By now it has an account at the new server, with all that belongs to it.
    folder = network.folder / "home" / "the-owner-of-the-agent"
    folder.mkdir()
    script = commands("### The old server is gone, or sends no code")
    sign_in = next(line for line in script.splitlines() if line.startswith("goat account login"))
    aliases = [one for one in world.document(agent.did)["alsoKnownAs"] if not one.startswith("at://")]
    values = {"NEW": move.target.url, "DID": agent.did, "NEW_HANDLE": move.handle, "EMAIL": move.email, "INVITE": "", "NEW_PASSWORD": move.password, "OWN_SECRET": secret}
    type_in(world, agent, "\n".join([script.partition("\n# 1. ")[0], sign_in, script[script.index("\n# 4. ") :]]), values, folder)
    old.xrpc(S + "deactivateAccount", {}, before["token"])
    this.is_so("whose agent it is still stands in the DID", [one for one in world.document(agent.did)["alsoKnownAs"] if not one.startswith("at://")], aliases)
    look(this, move, before)
    network.end(old.name)


if net.COCOON:
    for word, kind in (("an authenticator app", devices.App), ("a YubiKey", devices.YubiKey), ("a backup code", devices.Paper)):
        for tool_word, tool in FACTOR.items():
            CASES[f"{word} to sign in: cocoon to ours with {tool_word}"] = with_device(kind, tool)
    CASES["theirs to cocoon to ours"] = from_elsewhere
    CASES["an agent: cocoon to ours"] = an_agent
    CASES["ours to cocoon and back, by the page with curl"] = there_and_back("ours", "cocoon", with_page("## With curl", change=is_there))
    CASES["cocoon to ours and back, by the page with curl"] = there_and_back("cocoon", "ours", with_page("## With curl", change=is_there))
    CASES["cocoon to ours and back, by the page"] = there_and_back("cocoon", "ours", BACK)
for source, target in FROM_COCOON or [("theirs", "ours")]:
    CASES[f"broken off after each step: {source} to {target}"] = broken_off(source, target)
    CASES[f"off already: {source} to {target}, by the page with curl"] = off_before(source, target, BY_PAGE["with curl"], False)
    for seed in range(int(os.environ.get("LIVES", 1))):
        CASES[f"a long life: {source} to {target}, {seed}"] = a_long_life(source, target, BY_PAGE["with curl"], seed)


def main():
    parser = argparse.ArgumentParser(usage=__doc__)
    parser.add_argument("binary", type=pathlib.Path, nargs="?")
    parser.add_argument("--only", nargs="*", default=[])
    parser.add_argument("--list", action="store_true")
    parser.add_argument("--folder", type=pathlib.Path, default=paths.WORK / "moves")
    parser.add_argument("--keep", action="store_true")
    args = parser.parse_args()
    if args.list or not args.binary:
        return print(*CASES, *LARGE, sep="\n")
    folder, work, report = args.folder.resolve() / "run", args.folder.resolve() / "programs", args.folder.resolve() / "report.txt"
    if net.IN_BOX not in os.environ:
        work.mkdir(parents=True, exist_ok=True)
        net.build(work)
        if MOOVER:
            build_moover(work)
        report.write_text("")
        status = net.enter_box(folder)
        if not status and not args.keep:
            shutil.rmtree(folder)
        sys.exit(status)

    def say(line):
        print(line, flush=True)
        with open(report, "a") as file:
            file.write(line + "\n")

    world, bad, checks = World(folder, work, args.binary.resolve()), [], 0
    chosen = {name: run for name, run in (CASES | LARGE).items() if any(word in name for word in args.only) or not args.only and name in CASES}
    for name, run in chosen.items():
        this, began = Case(world, name), time.monotonic()
        try:
            run(this)
        except (Refused, Wrong, TimeoutError) as error:
            this.wrong.append(str(error))
        except SystemExit as error:
            # One of the programs has ended.
            this.wrong.append(str(error)[:1500])
        except Exception:  # noqa: BLE001
            this.wrong.append(traceback.format_exc())
        checks += this.checks
        say(f"{'WRONG' if this.wrong else 'ok   '}  {name} ({this.checks} checks, {time.monotonic() - began:.1f} s)")
        for one in this.wrong:
            say(f"         {one}")
        for one in this.notes:
            say(f"         note: {one}")
        if this.wrong:
            bad.append(name)
            # The next one needn't end with what has ended here.
            world.network.bury()
    say(f"{len(chosen) - len(bad)} of {len(chosen)} moves went well, {checks} checks." + (f" The logs are in {folder}" if bad or args.keep else ""))
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
