#!/usr/bin/env python3
"""Whether the reference's own client library gets through to our server, with the real program and the real store.

    tools/rig/build.py --real store build
    tools/oauth/library.py [--binary PATH] [--modules NODE_MODULES] [--slow SECONDS]

An app's first request has no nonce, for nobody has told it one. It has to be refused with 400, `use_dpop_nonce` and a nonce, and the library then has
to ask again by itself and get through. Then a person allows or denies the app on our page, and the library has to take the answer as one of ours. It
exchanges the code, asks some methods with the token, refreshes the tokens and gives them back, and hears what becomes of a session that somebody has
a copy of, and of one whose account gets another password, is taken down or deleted. Two apps do the same with keys of their own, and others try to
in their name. Nothing of all this may be in the server's log. Then the server starts twice more,
with one app named, and with that one refused. NODE_MODULES has the library as it is published, built; it is only read. The rest of the world is a stand-in: the proxy in tools/rig/crash/wire.py, which knows
the apps' metadata. The exit status is 1 if something was wrong. All of it runs in a box, whose network has nobody else in it, and may write to its scratch folder
only. So BINARY may be one that Rattle's compiler has made, and nothing can go out.

With --slow it is about something else: files that take so many seconds to come. A proof is good for less than 200, so with 230 it has ended long before the
file is here.
"""

import argparse
import asyncio
import collections
import json
import os
import pathlib
import random
import shutil
import signal
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "tools/rig/crash"), str(ROOT / "tools")]

import paths  # noqa: E402
from data import RAW, cid_of, cid_text  # noqa: E402
from server import Server, free_port  # noqa: E402
from wire import World  # noqa: E402

RIG = pathlib.Path(os.environ.get("RIG", paths.WORK / "rig/build"))
# Set to the scratch folder for whoever is in the box
IN_BOX = "OAUTH_BOX"
SCRATCH = pathlib.Path(os.environ.get(IN_BOX) or pathlib.Path(os.environ.get("TMPDIR", RIG.parent / "tmp")) / pathlib.Path(sys.argv[0]).stem)
# The code in the last mail to each address, for library.mjs
MAILS = SCRATCH / "mails.json"
# What the apps that sign have at their URLs, from library.mjs, which makes their keys
PAPERS = SCRATCH / "papers.json"
MODULES = pathlib.Path(os.environ.get("OAUTH_LIBRARY", paths.WORK / "oauth/reference/driver/node_modules"))

HOSTED = "https://app.example.com/client.json"
METADATA = {
    "client_id": HOSTED, "client_name": "An app", "redirect_uris": ["https://app.example.com/callback"], "scope": "atproto transition:generic",
    "grant_types": ["authorization_code", "refresh_token"], "response_types": ["code"], "token_endpoint_auth_method": "none", "dpop_bound_access_tokens": True,
}  # fmt: skip
PAGE = "https://pds.test/oauth/authorize"
READS = [["GET", "/.well-known/oauth-protected-resource", 200, ""], ["GET", "/.well-known/oauth-authorization-server", 200, ""]]
PRETENDED = [
    ["OAuthResponseError", "invalid_request", 'client authentication method "private_key_jwt" required a "client_assertion"'],
    ["OAuthResponseError", "invalid_client", 'Validation of "client_assertion" failed: signature verification failed'],
    ["OAuthResponseError", "invalid_client", 'Validation of "client_assertion" failed: no applicable key found in the JSON Web Key Set'],
]
BY_NAME = ["Ask any service as you for: com.example.getThing", "Create records of these kinds: com.example.note", "See which account this is: its handle and its DID"]
GETS = [
    200,
    [403, 'Missing required scope "repo:org.example.note?action=create"'],
    200,
    ["repo:com.example.note?action=create rpc:com.example.getThing?aud=* atproto", "https://pds.test/", "https://pds.test", False],
    [403, 'Missing required scope "repo:com.example.letter?action=create"'],
    ["OAuthResponseError", "invalid_scope", 'Unable to resolve the permission set "com.example.authNone"'],
]
# Once each, though the first one was changed: it isn't asked for again on the same day.
SET_ASKED = {"_lexicon": 3, "getRecord com.example.authFull": 1, "getRecord com.example.authNone": 1, "getRecord com.example.forum": 1}
_THERE = "space:com.example.forum?authority=DID&skey=main"
SPACES = {
    "listed": [
        "Read everything in your own spaces of the type com.example.forum",
        "Create, change and delete records in your own spaces of the type com.example.forum, of these kinds: com.example.note",
        "Make new spaces of the type com.example.forum in your name",
        "See which account this is: its handle and its DID",
    ],
    "told": [
        ["space.createSpace", 200],
        ["space.createRecord", 200],
        ["space.createRecord", 403, f'Missing required scope "{_THERE}&collection=com.example.letter&action=create"'],
        ["repo.createRecord", 403, 'Missing required scope "repo:com.example.note?action=create"'],
        ["space.listRecords", 200],
        ["space.getDelegationToken", 200],
        ["space.deleteSpace", 403, f'Missing required scope "{_THERE}&action=read_self&manage=delete"'],
        ["space.listSpaces", 403, 'Missing required scope "space:*?authority=*&action=read_self"'],
    ],
    "records": 1,
    "session": ["atproto space:com.example.forum?authority=DID&collection=com.example.note&manage=create", "https://pds.test/", "https://pds.test", False],
}
# A key that the list doesn't have ends nothing, or whoever has none could end what others have. One that is in it, and isn't the one that began, does.
OTHER_KEYS = {
    "told": [
        {"method": "private_key_jwt", "kid": "first"},
        ["OAuthResponseError", 'OAuth "invalid_client" error: Validation of "client_assertion" failed: no applicable key found in the JSON Web Key Set'],
        ["atproto transition:generic", "https://pds.test/", "https://pds.test", False],
        ["TokenRefreshError", "The session was initiated with a different key than the client assertion currently used"],
        ["TokenRefreshError", "Invalid refresh token"],
    ],
    # Each is an app of its own, which has no nonce at first.
    "seen": [one for last in ([400, "invalid_client"], [200, ""], [400, "invalid_grant"], [400, "invalid_grant"]) for one in (["/oauth/token", 400, "use_dpop_nonce"], ["/oauth/token", *last])],
}
USUAL = ["there is no AppView", "OAuth is on for any app"]
# Two more starts, one that names an app and one that refuses it: what each app hears that sends no proof
OTHERS = [f"{HOSTED}?a=b", "http://localhost", "https://app.example.com/signs.json", "https://other.example.com/client.json"]
COMES, REFUSED_APP = [401, "invalid_dpop_proof"], [400, "unauthorized_client"]
NAMED = {HOSTED: COMES} | dict.fromkeys(OTHERS, REFUSED_APP)
ONE_APP = [f"diamondback: OAuth is on for these apps and for no other: {HOSTED} (DIAMONDBACK_OAUTH)"]
UNWANTED = {HOSTED: REFUSED_APP, OTHERS[0]: REFUSED_APP, OTHERS[1]: REFUSED_APP, OTHERS[2]: COMES, OTHERS[3]: COMES}
NOT_ONE = ["diamondback: OAuth is on for any app (DIAMONDBACK_OAUTH)", f"diamondback: these apps are refused: {HOSTED} http://localhost (DIAMONDBACK_OAUTH_REFUSED)"]
# The sign-ins whose codes, tokens and assertions may not be in the log
SECRET = ("allowed", "allowedHere", "denied", "mixedUp", "nameless", "lent", "signed", "signedToo")
REFUSED, TAKEN = ["POST", "/oauth/par", 400, "use_dpop_nonce"], ["POST", "/oauth/par", 201, ""]


# Whoever publishes lexicons. The directory has another name of the server for them: it asks nobody whose name ends with .test, as no one can own that.
PUBLISHER, HOME = "at://frank.pds.test", "https://pds.example.com"


class Apps(World):
    """The world, with some apps in it. `kept`: the file for the codes that it was mailed. `papers`: the one with what other apps have at their URLs."""

    def __init__(self, kept=None, papers=None):
        super().__init__(random.Random(1))
        self.asked, self.kept, self.papers, self.port = collections.Counter(), kept, papers, None

    def document(self, did, operation):
        found = super().document(did, operation)
        return found | {"service": [service | {"serviceEndpoint": HOME} for service in found["service"]]} if PUBLISHER in found["alsoKnownAs"] else found

    def answer(self, method, target, body):
        # The server's own address in the world, where it looks for what one of its accounts has published
        if method == "GET" and target.startswith(f"{HOME}/xrpc/com.atproto.sync.getRecord?"):
            self.asked["getRecord " + target.rpartition("=")[2]] += 1
            try:
                asked = urllib.request.Request(f"http://127.0.0.1:{self.port}{target.removeprefix(HOME)}", headers={"X-Forwarded-For": "10.7.9.9"})
                with urllib.request.urlopen(asked, timeout=5) as found:
                    return 200, found.read(), ""
            except urllib.error.HTTPError as refused:
                return refused.code, refused.read(), ""
        if (method, target) == ("GET", "http://egress/dns/txt?name=_lexicon.example.com"):
            self.asked["_lexicon"] += 1
            return 200, {"records": [f"did={did}" for did, operation in self.operations.items() if PUBLISHER in operation.get("alsoKnownAs", [])]}, ""
        apps = {HOSTED: METADATA}
        if self.papers and self.papers.exists():
            apps |= json.loads(self.papers.read_text())
        if method != "GET" or target not in apps:
            told = super().answer(method, target, body)
            if self.kept:
                # library.mjs may be reading it.
                new = self.kept.with_suffix(".new")
                new.write_text(json.dumps(self.mails | self.resets))
                new.replace(self.kept)
            return told
        self.asked[target] += 1
        return 200, apps[target], ""


async def saw(modules, port, admin, slow):
    """What library.mjs says."""
    env = os.environ | {"MAILS": str(MAILS), "PAPERS": str(PAPERS), "ADMIN": admin, "SLOW": str(slow or "")}
    node = await asyncio.create_subprocess_exec("node", ROOT / "tools/oauth/library.mjs", modules, str(port), stdout=asyncio.subprocess.PIPE, env=env)
    text, _ = await asyncio.wait_for(node.communicate(), 60 + max(slow, 2 * min(slow, 60)))
    if node.returncode:
        sys.exit(f"library.mjs ended with {node.returncode}")
    return json.loads(text)


def hears(port, app):
    """What this app is told first when it asks for a person."""
    fields = {"client_id": app, "response_type": "code", "code_challenge": "x" * 43, "code_challenge_method": "S256", "scope": "atproto", "redirect_uri": METADATA["redirect_uris"][0]}
    asks = urllib.request.Request(f"http://127.0.0.1:{port}/oauth/par", urllib.parse.urlencode(fields).encode(), {"X-Forwarded-For": "10.7.9.8"})
    try:
        with urllib.request.urlopen(asks, timeout=5) as answer:
            return [answer.status, ""]
    except urllib.error.HTTPError as refused:
        return [refused.code, json.loads(refused.read())["error"]]


async def starts_with(server, world, **settings):
    """The same server after a start with these settings: what each app hears, whom we asked, and what the log says of it."""
    server.environment |= {f"DIAMONDBACK_{name}": value for name, value in settings.items()}
    if await server.start() is None:
        sys.exit(f"the server doesn't start with {settings}: see {server.log}")
    before = world.asked.copy()
    try:
        heard = {app: await asyncio.to_thread(hears, server.port, app) for app in NAMED}
    finally:
        server.signal(signal.SIGTERM)
        await server.end()
    return heard, world.asked - before, [line for line in server.said() if USUAL[0] not in line]


def enter_box():
    """Runs this program once more, where there is nobody to talk to. Its scratch folder is empty then."""
    shutil.rmtree(SCRATCH, ignore_errors=True)
    SCRATCH.mkdir(parents=True)
    box = ["bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "--tmpfs", "/dev/shm"]
    more = ["--bind", SCRATCH, SCRATCH, "--setenv", IN_BOX, SCRATCH, "--setenv", "TMPDIR", SCRATCH, "--setenv", "XDG_CACHE_HOME", SCRATCH, "--setenv", "XDG_CONFIG_HOME", SCRATCH]
    return subprocess.run([*box, *more, sys.executable, *sys.argv]).returncode


async def main(binary, modules, slow):
    world = Apps(MAILS, PAPERS)
    world.port = free_port()
    server = Server(binary, SCRATCH, world.port, await world.start(), more={"DIAMONDBACK_OAUTH": "true", "DIAMONDBACK_SPACES": "true"})
    if await server.start() is None:
        sys.exit(f"the server doesn't start: see {server.log}")
    try:
        found = await saw(modules, server.port, server.admin, slow)
    finally:
        server.signal(signal.SIGTERM)
        await server.end()
    if slow:
        return tell(slow_checks(found, slow, server))
    said = [line for line in server.said() if not any(usual in line for usual in USUAL)]
    log = server.log.read_text(errors="replace")
    named = await starts_with(server, world, OAUTH=HOSTED)
    unwanted = await starts_with(server, world, OAUTH="true", OAUTH_REFUSED=f"{HOSTED} http://localhost")

    sent_to = lambda app: [PAGE, app, True, ["client_id", "request_uri"]]  # noqa: E731
    local = found["loopback"]["told"][0][1]
    # The library keeps the two documents, and the nonce of its last answer: only the first request is refused.
    through = [*READS, REFUSED, TAKEN, TAKEN]
    names = ["iss", "state", "code"]
    good, gone = ["/oauth/token", 200, ""], ["/oauth/token", 400, "invalid_grant"]
    whole = [good, good, ["/oauth/revoke", 200, ""], gone]
    session = ["atproto transition:generic", "https://pds.test/", "https://pds.test", False]
    over = ["TokenRefreshError", "Invalid refresh token"]
    answer = lambda name: {key: found[name][key] for key in ("place", "names", "seen", "told")}  # noqa: E731
    all_of_it = lambda place: {"place": place, "names": names, "seen": whole, "told": ["a session of Alice", "mine", session, session, over]}  # noqa: E731
    hidden = [found["password"], *(secret for name in SECRET for secret in found[name]["secrets"] if secret)]
    waiting = sorted(file.name for file in (SCRATCH / "data/blobs").glob("*/*"))
    alice = next(did for did, operation in world.operations.items() if "at://alice.pds.test" in operation.get("alsoKnownAs", []))
    checks = [
        ("an app on the user's own machine: what went over the network", found["loopback"]["seen"], through),
        ("an app on the user's own machine: where the browser goes", found["loopback"]["told"], [sent_to(local)] * 2),
        ("an app with metadata: what went over the network", found["hosted"]["seen"], through),
        ("an app with metadata: where the browser goes", found["hosted"]["told"], [sent_to(HOSTED)] * 2),
        ("an app with metadata: how often we asked for it", world.asked[HOSTED], 1),
        ("the same as published by the library", {name: found["metadata"].get(name) for name in METADATA}, METADATA),
        ("without the nonce in the answer: the network", found["planted"]["seen"], [*READS, REFUSED, REFUSED]),
        ("without the nonce in the answer: the app", found["planted"]["told"], [["OAuthResponseError", "use_dpop_nonce"]] * 2),
        ("allowed: the code, a session, its refresh, its end, and a try after that", answer("allowed"), all_of_it("https://app.example.com/callback")),
        ("allowed, on the user's own machine", answer("allowedHere"), all_of_it("http://127.0.0.1:8080/callback")),
        ("an app that signs, with its keys beside its metadata", answer("signed"), all_of_it("https://app.example.com/callback")),
        ("an app that signs, with its keys in its metadata", answer("signedToo"), all_of_it("https://app.example.com/callback")),
        # The first request has no nonce, and is sent again with the same assertion.
        ("what they signed: all, and those that came twice", [[found[name]["signed"], found[name]["twice"]] for name in ("signed", "signedToo")], [[6, 1]] * 2),
        ("how often we asked for their papers", [world.asked[f"https://app.example.com/{name}.json"] for name in ("signs", "signs-keys", "signs-too")], [1] * 3),
        ("in the name of an app that signs: without a signature, with a strange key of the same name, and with one that it doesn't have", found["pretended"], PRETENDED),
        ("other keys of an app: one that isn't in its list, the one that began the session, another of its list, and the first again", found["otherKeys"], OTHER_KEYS),
        ("a set of permissions by its name: what the page says", found["byName"]["listed"], BY_NAME),
        ("what the app gets for it: a record of the set, one of another domain, a token for its service, a refresh after the set was changed, a record of the new list, and a set that nobody has", found["byName"]["told"], GETS),
        ("spaces of a type: what the page says, what the app may do in one that it makes, in public and in all others, and what a refresh gives", found["inSpaces"], SPACES),
        ("whom we asked for the two sets and the type", {name: world.asked[name] for name in SET_ASKED}, SET_ASKED),
        ("denied", answer("denied"), {
            "place": "https://app.example.com/callback", "names": ["iss", "state", "error", "error_description"], "seen": [],
            "told": ["OAuthCallbackError", "The user rejected the request", "mine"],
        }),
        ("a copied session: the app refreshes, the copy does, the app does, and signs in again", found["stolen"], {
            "told": [session, ["TokenRefreshError", "Refresh token replayed"], over, session], "seen": [good, good, gone, gone, good, good],
        }),
        ("the token at methods: what the app gets", found["uses"]["told"], [
            ["getSession", 200, "did handle active"],
            ["createRecord", 200, "uri cid commit validationStatus"],
            ["uploadBlob", 200, "blob"],
            ["getServiceAuth", 200, "token"],
            ["getServiceAuth", 400, "insufficient access to request a service auth token for every method. lxm must name one"],
            ["listAppPasswords", 403, "OAuth credentials are not supported for this endpoint"],
            ["updateHandle", 403, 'Missing required scope "identity:handle"'],
            ["getSession", 200, "did handle active"],
        ]),
        ("the token at methods: what went over the network", found["uses"]["seen"], [
            ["getSession", 401, "use_dpop_nonce"], ["getSession", 200, ""], ["createRecord", 200, ""], ["uploadBlob", 200, ""], ["getServiceAuth", 200, ""],
            ["getServiceAuth", 400, "InvalidRequest"], ["listAppPasswords", 403, "Forbidden"], ["updateHandle", 403, "ScopeMissingError"],
            ["/oauth/token", 200, ""], ["getSession", 401, "invalid_token"], ["/oauth/token", 200, ""], ["getSession", 200, ""],
        ]),
        ("a token that the app has given to a service for an upload here, before and after the app's end", found["lent"]["told"], [[200, ""], [400, "Token has been revoked"]]),
        ("the uploads that no record names: that of an app that goes on is there, and that of the one that has signed out isn't", waiting, [cid_text(cid_of(RAW, b"a text"))]),
        # At once, though the token would be good for an hour.
        ("a new password by mail, a takedown, and the end of an account: what the app hears", found["ended"], [
            {"told": [200, 401], "seen": [["getSession", 401, "invalid_token"], ["/oauth/token", 400, "invalid_grant"]]},
        ] * 3),
        ("another server's name in the answer", [found["mixedUp"]["told"][1], found["mixedUp"]["seen"]], ["Issuer mismatch", []]),
        ("no name in the answer", [found["nameless"]["told"][1], found["nameless"]["seen"]], ["iss missing from the response", []]),
        ("two people who answer at once: winners, codes, statuses", found["raced"], [[1, 1, "303 303 400 400"]] * 5),
        ("requests, codes, tokens and passwords that were looked for in the log", len(hidden), 43),
        ("those that are there", [secret for secret in hidden if secret in log or secret[-32:] in log], []),
        ("what is in the server's log: whose password let apps in that often, once", said, [f"these accounts have let in apps 10 times within a day: {alice}"]),
        ("a start that names one app: what each hears, whom we asked for them, and what the log says", named, (NAMED, {}, ONE_APP)),
        ("one that refuses it and every app on somebody's own computer", unwanted, (UNWANTED, {}, NOT_ONE)),
    ]
    return tell(checks)


def slow_checks(found, slow, server):
    sent = ["/xrpc/com.atproto.repo.uploadBlob", 200, ""]
    whole = ["nothing", [200, ""]]
    names = ["with its length", "in chunks", "while the app refreshes", "while the app signs out", "while somebody sends another one with the same proof", "by an app without a nonce that reads only at the end"]
    expected = [
        (whole, [sent]), (whole, [sent]), ([False, [200, ""]], [["/oauth/token", 200, ""], sent]),
        ([None, [401, "Invalid token"]], [["/oauth/revoke", 200, ""], ["/xrpc/com.atproto.repo.uploadBlob", 401, "invalid_token"]]),
        (["DPoP proof replayed", [200, ""]], [sent]), ([[200, ""]], [[sent[0], 401, "use_dpop_nonce"], sent]),
    ]  # fmt: skip
    # After half of the time the app's nonce may be too old for its next question to the authorization server. Then it asks twice.
    seen = lambda one: [step for step in one["seen"] if not (step[0].startswith("/oauth/") and step[2] == "use_dpop_nonce")]  # noqa: E731
    checks = [(f"a file {name}", (one["told"], seen(one)), wanted) for name, one, wanted in zip(names, found, expected, strict=True)]
    waiting = {file.name for file in (SCRATCH / "data/blobs").glob("*/*")}
    kept = {cid_text(cid_of(RAW, f"10.7.2.{number} ".encode() * 150_000)) for number in (1, 2, 3, 5, 6)}
    return [
        *checks,
        ("those that took less time than they should have", [name for name, one in zip(names, found, strict=True) if one["took"] < one["least"]], []),
        ("the files that are kept", waiting, kept),
        ("what is in the server's log", [line for line in server.said() if not any(usual in line for usual in USUAL)], []),
    ]


def tell(checks):
    """Says which of these (what, found, expected) are wrong, and whether any is."""
    bad = [check for check in checks if check[1] != check[2]]
    for what, seen, expected in bad:
        print(f"WRONG  {what}\n         expected {json.dumps(expected, default=sorted)}\n         found    {json.dumps(seen, default=sorted)}")
    print(f"{len(checks) - len(bad)} of {len(checks)} as expected")
    return bool(bad)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--binary", type=pathlib.Path, default=RIG / "target/debug/diamondback")
    parser.add_argument("--modules", type=pathlib.Path, default=MODULES)
    parser.add_argument("--slow", type=int, default=0, metavar="SECONDS")
    options = parser.parse_args()
    if IN_BOX not in os.environ:
        sys.exit(enter_box())
    sys.exit(asyncio.run(main(options.binary, options.modules.resolve(), options.slow)))
