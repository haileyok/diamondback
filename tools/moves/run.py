#!/usr/bin/env python3
"""Accounts move into and out of diamondback with the tools that people use, in a network of stand-ins without a way out.

    REFERENCE=CHECKOUT INDIGO=CHECKOUT [MOOVER=CHECKOUT] tools/moves/run.py PROGRAM [--only WORD..] [--list] [--folder PATH] [--keep]

There are the reference PDS (REFERENCE, a built checkout as for tools/reference-tests), two servers of ours, each behind its egress proxy, the PLC directory's own server, Bluesky's relay
(INDIGO, a checkout of github.com/bluesky-social/indigo), and somebody who follows the network through that relay and checks what it says (others.mjs). The tools are goat, which has to
be on the PATH, the script from Bluesky's documentation (script.mjs), and, with MOOVER, a checkout of the web page PDS MOOver (https://tangled.org/baileytownsend.dev/pds-moover) with its
dependencies, that one's own code in a browser, which signs in at the old server by OAuth (moover.mjs).

Each move is looked at from all sides when it is over: every record, blob and preference, the DID's document and its handle, sessions, who is active and who isn't, what the relay and the
one behind it think, and a post that is written afterwards. The exit status is 1 if something was wrong.
Then all states and logs stay in PATH/run. Otherwise only PATH/report.txt does, unless there is --keep.
"""

import argparse
import collections
import dataclasses
import hashlib
import json
import os
import pathlib
import re
import shlex
import shutil
import subprocess
import sys
import time
import traceback

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import network as net  # noqa: E402
from data import RAW, cid_of, cid_text  # noqa: E402
from network import DOMAIN, HERE, Refused, Server, paths  # noqa: E402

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
LETTERS = "234567abcdefghijklmnopqrstuvwxyz"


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

    def sign_in(self):
        more = {"allowTakendown": True} if self.is_taken_down else {}
        made = self.server.xrpc(S + "createSession", {"identifier": self.did, "password": self.password} | more)
        self.token, self.refresh = made["accessJwt"], made["refreshJwt"]
        return self.token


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
        self.count = 0
        limits = {"BLOB_LIMIT": 100 << 20}
        self.theirs = Server(self.network, "theirs", "theirs", more={"BLOB_UPLOAD_LIMIT": 100 << 20})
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
        return {"theirs": self.theirs, "ours": self.ours, "second": self.second}[name]

    # ---- Accounts

    def sign_up(self, server, name, is_web=False):
        self.count += 1
        name = f"{name}{self.count}"
        person = Person(name, server, f"{name}.{server.host}", f"{name}@mail.{DOMAIN}", f"the password of {name}")
        body = {"handle": person.handle, "email": person.email, "password": person.password} | ({"inviteCode": code} if (code := server.invite()) else {})
        if is_web:
            # The document is the owner's. A key of their own signs the first token.
            person.did = f"did:web:{name}.people.{DOMAIN}"
            person.key, public = self.new_key()
            self.set_document(person, server, public)
            token = self.goat(person, "account", "service-auth-offline", "--atproto-signing-key", person.key, "--iss", person.did, "--lxm", S + "createAccount", "--aud", server.did()).strip()
            made = server.xrpc(S + "createAccount", body | {"did": person.did}, token)
        else:
            made = server.xrpc(S + "createAccount", body)
        person.did, person.token, person.refresh = made["did"], made["accessJwt"], made["refreshJwt"]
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
        code = self.network.code(person.email, "confirm", before)
        person.server.xrpc(S + "confirmEmail", {"email": person.email, "token": code}, person.token)

    def live(self, person, posts=250, blobs=3):
        """Some years on the old server."""
        server, did, token = person.server, person.did, person.token

        def upload(data, kind):
            return server.xrpc(R + "uploadBlob", data, token, kind=kind)["blob"]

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
        person.app_password = server.xrpc(S + "createAppPassword", {"name": "a bot"}, token)["password"]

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
        self.handle = handle or f"{person.name}.{target.host}"
        self.password, self.email, self.invite = f"another password of {person.name}", person.email, target.invite()
        self.before = 0

    def code(self):
        """The code for the PLC operation, from the old server's mail."""
        return self.world.network.code(self.person.email, "PLC", self.before)

    def arrived(self):
        """The same person, at the new server."""
        return dataclasses.replace(self.person, server=self.target, handle=self.handle, password=self.password, app_password="", is_taken_down=False)


def with_goat(move):
    """goat account migrate."""
    goat, person = move.world.goat, move.person
    goat(person, "account", "login", "-u", person.did, "-p", person.password, "--pds-host", move.source.url)
    move.before = move.world.network.last_mail()
    goat(person, "account", "plc", "request-token")
    where = ["--pds-host", move.target.url, "--new-handle", move.handle, "--new-password", move.password, "--new-email", move.email]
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
        step("account", "login", "-u", person.did, "-p", password, "--pds-host", server.url)

    login(move.source, person.password)
    if is_new:
        token = step("account", "service-auth", "--lxm", S + "createAccount", "--aud", move.target.did(), "--duration-sec", 3600).strip()
        where = ["--pds-host", move.target.url, "--handle", move.handle, "--password", move.password, "--email", move.email]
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
        "oldUrl": move.source.url, "newUrl": move.target.url, "handle": person.did, "password": person.password, "newHandle": move.handle, "newEmail": move.email, "newPassword": move.password,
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
    left = set(values)

    def set_one(line):
        name = line["name"] or line["asked"]
        if name not in values:
            raise Wrong(f"the page wants a {name}")
        left.discard(name)
        value = values[name]
        return f"{name}={value if value.startswith('$(') else shlex.quote(value)}"

    script = re.sub(r"^(?:(?P<name>[A-Z_]+)=(?!\$\(|'|\").*|read -rsp '[^']*' (?P<asked>[A-Z_]+))$", set_one, script, flags=re.MULTILINE)
    if left:
        raise Wrong(f"the page doesn't ask for {left}")
    home = world.network.folder / "home" / f"goat-{person.name}"
    home.mkdir(exist_ok=True)
    env = {key: value for key, value in os.environ.items() if not key.startswith(("ATP_", "GOAT_"))} | world.network.trusts | {"CURL_CA_BUNDLE": world.network.trusts["SSL_CERT_FILE"]}
    env |= dict.fromkeys(("HOME", "XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME"), str(home)) | {"ATP_PLC_HOST": f"https://plc.{DOMAIN}"}
    ran = subprocess.run(["bash", "-euxo", "pipefail", "-c", script], cwd=folder, env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True)
    (folder / "said").write_text(f"{ran.stdout}\n{ran.stderr}")
    if ran.returncode:
        raise Refused(f"the page's commands: {ran.stdout[-300:]} {ran.stderr[-1500:]}")
    return ran


def with_page(heading):
    def tool(move):
        world, person = move.world, move.person
        folder = world.network.folder / "home" / f"page-{person.name}-{move.target.name}"
        folder.mkdir()
        script = commands(heading)
        code = shlex.join([sys.executable, "-B", str(HERE / "code.py"), str(world.network.folder), person.email, "PLC", str(world.network.last_mail())])
        values = {"OLD": move.source.url, "NEW": move.target.url, "WHO": person.handle, "NEW_HANDLE": move.handle, "EMAIL": move.email, "INVITE": move.invite or "", "OLD_PASSWORD": person.password, "NEW_PASSWORD": move.password, "CODE": f"$({code})"}
        if "OWN_KEY" in script:
            _, values["OWN_KEY"] = world.new_key()
        ran = type_in(world, person, script, values, folder)
        move.case.is_so("nothing is said to be missing", [line for line in ran.stdout.splitlines() if "missing" in line or line.startswith("bafkrei")], [])
        if "OWN_KEY" in values:
            keys = world.network.site("plc").ask("GET", f"/{person.did}/data").json()["rotationKeys"]
            move.case.is_so("their own key comes first in the DID", keys[0], values["OWN_KEY"])

    return tool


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
        "more": {"plc": f"https://plc.{DOMAIN}", "appview": f"did:web:view.{DOMAIN}", "newUrl": move.target.url, "newHandle": move.handle, "newEmail": move.email, "newPassword": move.password, "inviteCode": move.invite},
    }  # fmt: skip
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
    return has | {"preferences": preferences, "token": person.token, "kinds": kinds, "heard": len((world.network.seen(person.did) or {"events": []})["events"])}


def look_back(case, move, before):
    """Whether the account is off where it was."""
    person, source, did, is_so = move.person, move.source, move.person.did, case.is_so
    status = source.xrpc(Y + "getRepoStatus", did=did)
    is_so("off at the old server", (status["active"], status.get("status")), (False, "takendown" if person.is_taken_down else "deactivated"))
    late = {"repo": did, "collection": POST, "record": {"$type": POST, "text": "too late", "createdAt": NOW}}
    is_so("nobody can write at the old server", source.xrpc(R + "createRecord", late, before["token"], fine=False).status in (400, 401, 403))


def look(case, move, before, is_gone=False, is_back=False):
    """Whether everything of this person is at the new server, and everybody knows."""
    world, person, target, did = case.world, move.person, move.target, move.person.did
    new, is_so = move.arrived(), case.is_so

    # The new server
    is_so("active at the new server", target.xrpc(Y + "getRepoStatus", did=did).get("active"))
    new.sign_in()
    account = target.xrpc(S + "checkAccountStatus", token=new.token)
    numbers = {"activated": True, "validDid": True, "indexedRecords": len(before["records"]), "expectedBlobs": len(before["blobs"]), "importedBlobs": len(before["blobs"])}
    if target.kind == "theirs" and is_back:
        # There may be more from before.
        numbers = {name: numbers[name] for name in ("activated", "validDid", "indexedRecords")}
    is_so("the new server's numbers", {name: account[name] for name in numbers}, numbers)
    after = world.contents(target, person)
    if target.kind == "ours":
        is_so("the new repository", after["wrong"], None)
    is_so("all records", after["records"] == before["records"])
    is_so("all blobs are listed", [one for one in after["blobs"] if one in before["blobs"]] if is_back else after["blobs"], before["blobs"])
    for cid, kind in before["kinds"].items():
        blob = target.xrpc(Y + "getBlob", fine=False, did=did, cid=cid)
        is_so(f"the blob {cid}", blob.status == 200 and cid_text(cid_of(RAW, blob.body)) == cid)
        # goat sends files as */*. The reference keeps that for all that it doesn't know by its first bytes, and here the record says what it is.
        found = blob.headers.get("content-type")
        is_so(f"the type of the blob {cid}", kind if "*/*" in (kind, found if target.kind == "theirs" else "") else found, kind)
    is_so("no missing blobs", target.xrpc(R + "listMissingBlobs", token=new.token)["blobs"], [])
    preferences = target.xrpc("app.bsky.actor.getPreferences", token=new.token)["preferences"]
    is_so("the preferences", [one for one in preferences if one["$type"] != "app.bsky.actor.defs#declaredAgePref"], before["preferences"])
    session = target.xrpc(S + "getSession", token=new.token)
    is_so("the session's handle, address and DID", (session["handle"], session["email"], session["did"]), (move.handle, move.email.lower(), did))
    is_so("the session can be refreshed", target.xrpc(S + "refreshSession", b"", new.refresh)["did"], did)
    if person.app_password:
        answer = target.xrpc(S + "createSession", {"identifier": did, "password": person.app_password}, fine=False)
        is_so("the old app password is nothing here", answer.status, 401)
    is_so("the old session is nothing here", target.xrpc(S + "getSession", token=before["token"], fine=False).status in (400, 401))

    # Who the account is
    document = world.document(did)
    server = next(one for one in document["service"] if one["id"].endswith("#atproto_pds"))["serviceEndpoint"]
    is_so("the DID's server and handle", (server, document["alsoKnownAs"][0]), (target.url, f"at://{move.handle}"))
    described = target.xrpc(R + "describeRepo", repo=did)
    is_so("the new server describes it", (described["handle"], described["handleIsCorrect"]), (move.handle, True))
    is_so("the handle leads to the DID", target.xrpc(I + "resolveHandle", handle=move.handle)["did"], did)
    if did.startswith("did:plc:"):
        keys = world.network.site("plc").ask("GET", f"/{did}/data").json()["rotationKeys"]
        wanted = target.xrpc(I + "getRecommendedDidCredentials", token=new.token)["rotationKeys"]
        is_so("the new server may sign for the DID", set(wanted) <= set(keys))

    # The old server, unless there is none any more
    if not is_gone:
        look_back(case, move, before)

    # What the old server says may reach others last, and a relay may not have been there yet. So ours says everything once more after a minute.
    wanted = ("account active", "identity", "sync") if target.kind == "ours" else ("account active", "identity")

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
    is_so("the post is found by the handle", target.xrpc(R + "getRecord", repo=move.handle, collection=POST, rkey=made["uri"].rpartition("/")[2])["cid"], made["cid"])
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


def the_page_without_the_old_server(this):
    """What it says to do before one goes, and then what to do when the old server is gone."""
    world, network = this.world, this.world.network
    for kind in ("theirs", "ours"):
        old = Server(network, f"page-{kind}", kind, world.ours.binary if kind == "ours" else None)
        network.crawl(old)
        person = world.sign_up(old, "alice")
        world.live(person)
        folder = network.folder / "home" / f"page-alone-{kind}"
        folder.mkdir()
        secret, public = world.new_key()
        code = shlex.join([sys.executable, "-B", str(HERE / "code.py"), str(network.folder), person.email, "PLC", str(network.last_mail())])
        type_in(world, person, commands("## Before you go"), {"OLD": old.url, "WHO": person.handle, "OLD_PASSWORD": person.password, "OWN_KEY": public, "CODE": f"$({code})"}, folder)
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


def there_and_back(source, target, tool):
    """The old server still has the account, turned off, when they come back to it."""

    def run(this):
        world = this.world
        person = world.sign_up(world.server(source), "alice")
        world.live(person)
        before = remember(world, person)
        away = Move(this, person, world.server(target))
        with_goat(away)
        abroad = look(this, away, before)
        # They live there for a while: something new, something gone, something changed.
        ask = abroad.server.xrpc
        abroad.sign_in()
        picture = ask(R + "uploadBlob", b"\xff\xd8\xff\xe0" + os.urandom(20_000), abroad.token, kind="image/jpeg")["blob"]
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
        look(this, home, before, is_back=True)

    return run


for source, target in [*WAYS, ("second", "ours")]:
    CASES[f"{source} to {target} and back"] = there_and_back(source, target, lambda move: with_goat_steps(move, is_new=False))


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
            # The reference gives such an account no token for createAccount (docs/SURFACE.md), so the script ends there. Nothing has changed then.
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


for source, target in WAYS:
    CASES[f"{source} to {target}, taken down"] = taken_down(source, target)


def nothing_in_it(this):
    """Accounts without a single record, and with a few that are hard to carry."""
    world = this.world
    for source, target in WAYS:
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


def with_an_app_password(this):
    """Whoever has only that can't take the account away, and hears so before anything has changed."""
    world = this.world
    for source, target in WAYS:
        person = world.sign_up(world.server(source), "alice")
        world.live(person, posts=3)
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


for source, target in WAYS:
    CASES[f"{source} to {target}, with kills"] = interrupted(source, target)


def without_the_old_server(this):
    """The old server is gone for good. They have a file of their repository, their blobs, and a rotation key of their own in the directory."""
    world, network = this.world, this.world.network
    for kind in ("theirs", "ours"):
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

        def operation(*changes):
            (folder / "operation.json").write_text(goat("plc", "update", *changes, person.did))  # noqa: B023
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
        operation("--atproto-key", recommended["verificationMethods"]["atproto"], "--pds", target.url, "--handle", move.handle, "--add-rotation-key", recommended["rotationKeys"][0])
        goat("account", "activate")
        look(this, move, before, is_gone=True)


CASES["without the old server"] = without_the_old_server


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
            # The reference takes 1,000 uploads a day from an account, whether or not it moves in. So this one has no limits.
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


for source, target in WAYS:
    CASES[f"{source} to {target}, 5,000 blobs"] = many_blobs(source, target)


def large(source, target, tool, records=int(os.environ.get("RECORDS", 1_000_000))):
    """An account with a million records, as life would have made them, and no blobs. What it cost is in the notes."""

    def run(this):
        world, network = this.world, this.world.network
        # Without that the reference takes no more than its largest upload.
        roomy = {"RATE_LIMITS_ENABLED": "false", "MAX_REPO_IMPORT_SIZE": 2 << 30}
        name = f"{source}-{target}-{this.name.rpartition(' ')[2].lower()}"
        old = Server(network, f"vast-{name}", source, world.ours.binary if source == "ours" else None, more={"RATE_LIMITS": "false"} if source == "ours" else roomy)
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
            car.write_bytes(server.xrpc(Y + "getRepo", token=token, did=person.did))
            said = subprocess.run([importer, "sum", "-file", car], check=True, stdout=subprocess.PIPE, text=True).stdout
            # Its commit is another one at each server.
            return said.split(":")[1].split()[0], said.split()[-1], server.xrpc(S + "checkAccountStatus", token=token)["indexedRecords"]

        subprocess.run([importer, "make", "-shape", "words", "-records", str(records), "-did", person.did, "-file", car], check=True, stdout=subprocess.DEVNULL)
        old.xrpc(S + "deactivateAccount", {}, person.token)
        step("into the old server", lambda: old.xrpc(R + "importRepo", car.read_bytes(), person.token, kind=CAR))
        old.xrpc(S + "activateAccount", b"", person.token)
        old.xrpc("app.bsky.actor.putPreferences", {"preferences": PREFERENCES}, person.token)
        old.xrpc(R + "createRecord", {"repo": person.did, "collection": POST, "record": {"$type": POST, "text": "that was a lot", "createdAt": NOW}}, person.token)
        world.is_known(person)
        before = step("the old server's export", lambda: contents(old, person.token))
        this.notes.append(f"{before[2]} records, {car.stat().st_size >> 20} MB")

        new = world.server(target)
        if target == "theirs":
            new = Server(network, f"roomy-{name}", "theirs", more=roomy)
            network.crawl(new)
        move, first = Move(this, person, new), network.last_request()
        step(f"the move to {target}", lambda: tool(move))
        this.notes.append(f"seconds: {took}. The new server had {move.target.most_memory()} MB at the most, and the old one {old.most_memory()}")
        for one in network.requests(first):
            if "Repo" in one["path"] and one["ms"] > 1000:
                this.notes.append(f"{one['host']}{one['path'].partition('?')[0]}: {one['status']} after {one['ms'] / 1000:.0f} s, {one['sent'] >> 20} MB in, {one['got'] >> 20} MB out")
        new = move.arrived()
        new.sign_in()
        this.is_so("everything is there", contents(new.server, new.token), before)
        this.is_so("active at the new server, and nowhere else", (new.server.xrpc(Y + "getRepoStatus", did=person.did)["active"], old.xrpc(Y + "getRepoStatus", did=person.did)["active"]), (True, False))
        made = new.server.xrpc(R + "createRecord", {"repo": person.did, "collection": POST, "record": {"$type": POST, "text": "here I am", "createdAt": NOW}}, new.token)
        this.is_so("whoever follows the relay knows the last commit", (world.network.seen(person.did) or {}).get("rev") if world.is_known(new) and made else None, new.server.xrpc(Y + "getLatestCommit", did=person.did)["rev"])
        network.end(old.name)
        if target == "theirs":
            network.end(move.target.name)

    return run


# These take minutes each, and run only if they are asked for.
LARGE = {}
for source, target in WAYS:
    for word, tool in {"migrate": with_goat, "curl": BY_PAGE["with curl"], "script": with_script}.items():
        LARGE[f"a million records: {source} to {target} with {word}"] = large(source, target, tool)
    if MOOVER:
        LARGE[f"a million records: {source} to {target} with MOOver"] = large(source, target, with_moover)


def at_once(this):
    """Many moves, one after the other, with everybody as far away as they are for most. Both servers have news of the account at nearly the same moment, and it has to end as active."""
    world, network = this.world, this.world.network
    for name, far in (("plc", 60), ("ours", 25), ("second", 25), ("theirs", 25)):
        network.set_far(name, far)
    try:
        for source, target in WAYS:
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
        for name in ("plc", "ours", "second", "theirs"):
            network.set_far(name, 0)


CASES["at once"] = at_once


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
    say(f"{len(chosen) - len(bad)} of {len(chosen)} moves went well, {checks} checks." + (f" The logs are in {folder}" if bad or args.keep else ""))
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
