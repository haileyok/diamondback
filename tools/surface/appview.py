#!/usr/bin/env python3
"""Whether we do the AppView's part as the reference does, where cocoon's harness doesn't look.

    CONF_NAME=... CONF_PORT=... tools/surface/appview.py [part, ...]

Needs a fresh pair that conformance/run.sh has started. Asks both of its servers the same, and compares status and body. The AppView and the moderation service
are the harness's own stand-ins. Their names (appview.zz, mod.zz) don't exist outside of its container.
"""

import base64
import hashlib
import hmac
import json
import os
import re
import sys
import time
import urllib.error
import urllib.request

from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec, utils

PORT = int(os.environ["CONF_PORT"])
RUN = f"{time.time_ns() // 1000 % 10**8:08}"
SERVERS = {"a": (PORT, "conformance-jwt-secret-0123456789abcdef"), "b": (PORT + 1, "conformance-session-secret-0123456789")}
CONTROL = PORT + 3
GET, PUT = "app.bsky.actor.getPreferences", "app.bsky.actor.putPreferences"
# What differs on purpose, by the name of the step. docs/SURFACE.md says why.
KNOWN = {
    "no DID", "a number for a DID", "without a key",
    # A put to another AppView goes on like any other method.
    "no service in the header: put", "at another AppView: app.bsky.actor.putPreferences",
    # An answer to which nothing is added keeps the AppView's rev.
    "only a like is new",
    # A session from before a takedown is over (docs/SURFACE.md, "An access token from before").
    "taken down, a session from before",
}
problems = []
count = 0


def call(port, host, path, body=None, headers=None):
    """Status, headers and body. `body` is sent as JSON unless it is bytes."""
    data = body if body is None or isinstance(body, bytes) else json.dumps(body, ensure_ascii=True).encode()
    named = {"Host": host, "X-Forwarded-For": "192.0.2.77", "X-Forwarded-Proto": "https"} | ({"Content-Type": "application/json"} if data is not None else {})
    request = urllib.request.Request(f"http://127.0.0.1:{port}{path}", data, named | (headers or {}))
    try:
        with urllib.request.urlopen(request, timeout=30) as answer:
            return answer.status, answer.headers, answer.read()
    except urllib.error.HTTPError as error:
        return error.code, error.headers, error.read()


def respond(host, path, body, status=200, headers=None):
    text = base64.b64encode(json.dumps(body).encode()).decode()
    answer = {"host": host, "path": path, "status": status, "body": text, "headers": {"Content-Type": ["application/json"]} | (headers or {})}
    assert call(CONTROL, "control", "/respond", answer)[0] == 200


def part(value):
    data = value if isinstance(value, bytes) else json.dumps(value, separators=(",", ":")).encode()
    return base64.urlsafe_b64encode(data).decode().rstrip("=")


class Side:
    """One of the two servers, with accounts of its own."""

    def __init__(self, slot):
        self.slot, self.host = slot, f"{slot}.zz"
        self.port, self.secret = SERVERS[slot]
        self.accounts, self.marks = {}, {}

    def call(self, nsid, query="", body=None, headers=None):
        return call(self.port, self.host, f"/xrpc/{nsid}{'?' if query else ''}{query}", body, headers)

    def account(self, name):
        handle = f"{name}{RUN}.{self.host}"
        status, _, text = self.call("com.atproto.server.createAccount", "", {"handle": handle, "email": f"{name}{RUN}@{self.host}", "password": f"password-{name}"})
        assert status == 200, text
        self.accounts[name] = json.loads(text)

    def app(self, name, scope):
        """Has the account sign in with an app password of this scope. Its tokens say which one it was, and we take none that doesn't."""
        password = {"name": scope, "privileged": scope.endswith("Privileged")}
        status, _, text = self.call("com.atproto.server.createAppPassword", "", password, bearer(self.accounts[name]["accessJwt"]))
        assert status == 200, text
        status, _, text = self.call("com.atproto.server.createSession", "", {"identifier": self.did(name), "password": json.loads(text)["password"]})
        assert status == 200, text
        claims = json.loads(text)["accessJwt"].split(".")[1]
        claims = json.loads(base64.urlsafe_b64decode(claims + "=" * (-len(claims) % 4)))
        assert claims["scope"] == scope and ("app" in claims) == (self.slot == "b"), claims
        self.marks[name, scope] = {"app": claims["app"]} if "app" in claims else {}

    def did(self, name):
        return self.accounts[name]["did"]

    def epoch_of(self, name):
        """What a session that begins now has. The reference's tokens have none."""
        login = {"identifier": self.did(name), "password": f"password-{name}", "allowTakendown": True}
        status, _, text = self.call("com.atproto.server.createSession", "", login)
        assert status == 200, text
        claims = json.loads(text)["accessJwt"].split(".")[1]
        epoch = json.loads(base64.urlsafe_b64decode(claims + "=" * (-len(claims) % 4))).get("epoch", 0)
        assert (epoch > 0) == (self.slot == "b"), epoch
        return epoch

    def session(self, name, scope, epoch=0):
        """A token of this scope, as if somebody had signed in with a password of that kind. `epoch`: which only we look at. It is another one after a new password, a takedown and the end of one (`epoch_of`)."""
        now = int(time.time())
        claims = {"scope": scope, "sub": self.did(name), "aud": f"did:web:{self.host}", "iat": now, "exp": now + 3600} | ({"epoch": epoch} if epoch else {}) | self.marks.get((name, scope), {})
        text = f"{part({'typ': 'at+jwt', 'alg': 'HS256'})}.{part(claims)}"
        return f"{text}.{part(hmac.new(self.secret.encode(), text.encode(), hashlib.sha256).digest())}"

    def plain(self, text):
        """An answer with the same names on both sides."""
        text = text.decode(errors="replace")
        for name, account in self.accounts.items():
            text = text.replace(account["did"], f"<{name}>").replace(account["did"].replace(":", "%3A"), f"<{name}>").replace(account["handle"], f"<{name}'s handle>")
        return text.replace(self.host, "<host>")


def compare(name, sides, ask, look=lambda side, answer: (answer[0], side.plain(answer[2]))):
    """Asks both sides, and says if they answer something else."""
    global count
    count += 1
    a, b = (look(side, ask(side)) for side in sides)
    if (a == b) != (name in KNOWN):
        print("ok  " if a == b else "known", name, str(a)[:150])
        return
    # Only from where they begin to differ
    a, b = str(a), str(b)
    start = max(0, next((at for at, (one, other) in enumerate(zip(a, b)) if one != other), min(len(a), len(b))) - 100)
    print("FAIL", name, "\n     a", a[start:start + 700], "\n     b", b[start:start + 700])
    problems.append(name)


def bearer(token):
    return {"Authorization": f"Bearer {token}"}


def another_appview(sides, name):
    """Makes one, and has both sides ask for its document, so that they don't do it later."""
    host = f"other-{RUN}.zz"
    service = {"id": "#bsky_appview", "type": "BskyAppView", "serviceEndpoint": f"https://{host}"}
    respond(host, "/.well-known/did.json", {"@context": ["https://www.w3.org/ns/did/v1"], "id": f"did:web:{host}", "service": [service]})
    for side in sides:
        side.call("app.bsky.feed.getLikes", "uri=x", None, bearer(side.accounts[name]["accessJwt"]) | {"Atproto-Proxy": f"did:web:{host}#bsky_appview"})


# ---- Preferences


def base58(data):
    number, text = int.from_bytes(data, "big"), ""
    while number:
        number, digit = divmod(number, 58)
        text = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"[digit] + text
    return text


class Moderator:
    """The moderation service that both servers know."""

    def __init__(self):
        self.key = ec.generate_private_key(ec.SECP256K1())
        point = self.key.public_key().public_bytes(serialization.Encoding.X962, serialization.PublicFormat.CompressedPoint)
        did, key = "did:web:mod.zz", "z" + base58(b"\xe7\x01" + point)
        methods = [{"id": f"{did}#{name}", "type": "Multikey", "controller": did, "publicKeyMultibase": key} for name in ("atproto", "atproto_label")]
        respond("mod.zz", "/.well-known/did.json", {"@context": ["https://www.w3.org/ns/did/v1"], "id": did, "verificationMethod": methods, "service": []})

    def token(self, side, method, issuer="did:web:mod.zz", left=60):
        now = int(time.time())
        claims = {"iss": issuer, "aud": f"did:web:{side.host}", "lxm": method, "iat": now, "exp": now + left, "jti": "x"}
        text = f"{part({'typ': 'JWT', 'alg': 'ES256K'})}.{part(claims)}"
        r, s = utils.decode_dss_signature(self.key.sign(text.encode(), ec.ECDSA(hashes.SHA256())))
        s = min(s, 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEBAAEDCE6AF48A03BBFD25E8CD0364141 - s)
        return f"{text}.{part(r.to_bytes(32, 'big') + s.to_bytes(32, 'big'))}"


def preferences(sides):
    for side in sides:
        for name in ("alice", "down"):
            side.account(name)
            for scope in ("com.atproto.appPass", "com.atproto.appPassPrivileged"):
                side.app(name, scope)
    now, tomorrow = time.gmtime(), time.gmtime(time.time() + 86400)

    def ago(years, day=now):
        return f"{day.tm_year - years}-{day.tm_mon:02}-{day.tm_mday:02}"

    def kind(name, **more):
        return {"$type": f"app.bsky.actor.defs#{name}"} | more

    def born(date):
        return kind("personalDetailsPref", birthDate=date)

    tags, adult = kind("interestsPref", tags=["b", "a"]), kind("adultContentPref", enabled=True)
    scopes = {"own": "com.atproto.access", "app": "com.atproto.appPass", "privileged": "com.atproto.appPassPrivileged", "takendown": "com.atproto.takendown"}

    def see(name, who="own", query="", account="alice", headers=None, epochs=None):
        compare(name, sides, lambda side: side.call(GET, query, None, bearer(side.session(account, scopes[who], (epochs or {}).get(side.slot, 0))) | (headers or {})))

    def put(name, prefs, who="own", account="alice", headers=None):
        body = prefs if isinstance(prefs, bytes) else {"preferences": prefs}
        compare(f"{name}: put", sides, lambda side: side.call(PUT, "", body, bearer(side.session(account, scopes[who])) | (headers or {})))
        see(f"{name}: then", account=account)

    see("none yet")
    put("two", [tags, adult])
    odd = {"$type": "app.bsky.x.y#z", "a": [None, 1.5, 1e21, 1.0, "\U0001f600", "\ud800", {"b": -0.0}]}
    put("what nobody knows", [odd, {"$type": "app.bsky"}, adult, adult])
    put("numbers as names", [{"$type": "app.bsky.x", "b": 1, "2": 1, "a": 1, "1": 1, "": 0}])
    muted = kind("mutedWordsPref", items=[{"value": "x", "targets": ["tag"]}])
    put("defaults", [kind("adultContentPref"), kind("feedViewPref", feed="home"), kind("threadViewPref"), muted])
    for years in (13, 16, 18):
        put(f"{years} today", [born(f"{ago(years)}T00:00:00.000Z"), tags])
        see(f"{years} today, by an app password", "app")
        put(f"{years} tomorrow", [born(f"{ago(years, tomorrow)}T00:00:00.000Z")])
    for date in ("1950-01-01T00:00:00Z", "0001-01-01T00:00:00Z", "2999-01-01T00:00:00Z", f"{ago(18)}T00:30:00+01:00", f"{ago(18, tomorrow)}T00:30:00+01:00"):
        put(f"born {date}", [born(date)])
    put("two births", [tags, born("1990-05-04T00:00:00Z"), born("2020-05-04T00:00:00Z")])
    put("no date", [kind("personalDetailsPref"), born("1990-05-04T00:00:00Z")])
    put("an age", [kind("declaredAgePref", isOverAge18=True), tags])
    put("not a date", [born("1990-05-04")])

    put("whole", [born("1990-05-04T00:00:00Z"), tags])
    for who in ("app", "privileged"):
        see(f"{who} sees", who)
        put(f"{who} sets the rest", [adult], who)
        put(f"{who} sets a date", [adult, born("2020-05-04T00:00:00Z"), born("2021-05-04T00:00:00Z")], who)
        put(f"{who} sets none", [], who)
        put(f"{who} sets an age", [kind("declaredAgePref", isOverAge18=False), tags], who)
        put(f"{who} sets a date and another's", [born("2020-05-04T00:00:00Z"), {"$type": "com.example.x"}], who)
    for name, prefs in {
        "outside": [tags, {"$type": "com.example.x"}],
        "beside": [{"$type": "app.bskyx"}],
        "case": [{"$type": "App.bsky.x"}],
        "hash": [{"$type": "app.bsky#x"}],
        "no type": [{}],
        "a number": [1],
        "null": [None],
        "a type that is none": [{"$type": 1}],
        "an empty type": [{"$type": ""}],
        "a list": [[]],
        "wrong value": [kind("adultContentPref", enabled="x")],
        "half a pair": [{"$type": "app.bsky.\ud800"}],
    }.items():
        put(name, prefs)
    for name, body in {
        "no list": b"{}",
        "a text": b'{"preferences":"x"}',
        "an array": b"[]",
        "null list": b'{"preferences":null}',
        "more": b'{"preferences":[],"x":1}',
    }.items():
        put(name, body)
    put("307,200 bytes", b'{"preferences":[]}' + b" " * (307_200 - 18))
    put("307,201 bytes", b'{"preferences":[]}' + b" " * (307_201 - 18))

    # Whoever is taken down
    put("before", [born("1990-05-04T00:00:00Z"), tags], account="down")
    admin = {"Authorization": "Basic " + base64.b64encode(b"admin:conf-admin").decode()}

    def order(side):
        return {"subject": {"$type": "com.atproto.admin.defs#repoRef", "did": side.did("down")}, "takedown": {"applied": True, "ref": "x"}}

    compare("the takedown", sides, lambda side: side.call("com.atproto.admin.updateSubjectStatus", "", order(side), admin))
    see("taken down, a session from before", account="down")
    epochs = {side.slot: side.epoch_of("down") for side in sides}
    for who in scopes:
        see(f"taken down, {who}", who, account="down", epochs=epochs)
        compare(f"taken down, {who} puts", sides, lambda side, who=who: side.call(PUT, "", {"preferences": []}, bearer(side.session("down", scopes[who], epochs[side.slot]))))
    see("taken down, after that", account="down", epochs=epochs)

    # The moderation service
    mods = Moderator()

    def ask(query, token):
        return lambda side: side.call(GET, query.replace("DID", side.did("down")), None, bearer(token(side)))

    def good(side):
        return mods.token(side, GET)

    for query in ("did=DID", "", "did=", "did=&did=DID", "did=DID&did=DID", "did=x", "Did=DID", "did=did:plc:aaaaaaaaaaaaaaaaaaaaaaaa"):
        compare(f"a moderator asks for ?{query}", sides, ask(query, good))
    for name, token in {
        "its labeler": lambda side: mods.token(side, GET, "did:web:mod.zz#atproto_labeler"),
        "another service of it": lambda side: mods.token(side, GET, "did:web:mod.zz#x"),
        "another method": lambda side: mods.token(side, PUT),
        "too late": lambda side: mods.token(side, GET, left=-10),
        "somebody else": lambda side: mods.token(side, GET, side.did("alice")),
        "a bad signature": lambda side: mods.token(side, GET)[:-4] + "AAAA",
    }.items():
        compare(f"a moderator with {name}", sides, ask("did=DID", token))
    compare("a moderator puts", sides, lambda side: side.call(PUT, "", {"preferences": []}, bearer(mods.token(side, PUT))))
    elsewhere = {"Atproto-Proxy": "did:web:other.zz#bsky_appview"}
    compare("a moderator goes elsewhere", sides, lambda side: side.call(GET, "did=" + side.did("down"), None, bearer(good(side)) | elsewhere))
    see("nobody else gets anything by the parameter", query="did=did:plc:aaaaaaaaaaaaaaaaaaaaaaaa")
    compare("the admin", sides, lambda side: side.call(GET, "", None, admin))

    see("our AppView by its name", headers={"Atproto-Proxy": "did:web:appview.zz#bsky_appview"})
    see("no service in the header", headers={"Atproto-Proxy": "did:web:appview.zz"})
    put("no service in the header", [adult], headers={"Atproto-Proxy": "did:web:appview.zz"})
    another_appview(sides, "alice")
    respond(f"other-{RUN}.zz", f"/xrpc/{GET}", {"preferences": ["theirs"]})
    respond(f"other-{RUN}.zz", f"/xrpc/{PUT}", {})
    for nsid, body in ((GET, None), (PUT, {"preferences": [tags]})):
        headers = {"Atproto-Proxy": f"did:web:other-{RUN}.zz#bsky_appview"}
        ask_and_look(f"at another AppView: {nsid}", sides, lambda side: side.call(nsid, "", body, bearer(side.accounts["alice"]["accessJwt"]) | headers))
    see("ours, after that")


# ---- What goes on with a token for somebody that the request names


def captured(side):
    """The requests that other servers got since the last time, but for those to the PLC directory: method, place, body, and whose token for whom."""
    status, _, text = call(CONTROL, "control", "/captures?drain=1")
    assert status == 200
    found = []
    for one in json.loads(text) or []:
        if one["host"].startswith("plc."):
            continue
        headers = {name.lower(): values for name, values in one["headers"].items()}
        token = headers.pop("authorization", [""])[0].removeprefix("Bearer ")
        claims = json.loads(base64.urlsafe_b64decode(token.split(".")[1] + "==")) if token else {}
        body = base64.b64decode(one.get("body") or "")
        if headers.get("accept-language") == ["*"]:  # Node's own
            del headers["accept-language"]
        names = sorted(name for name in headers if name not in ("user-agent", "connection", "accept", "accept-encoding", "content-length", "transfer-encoding"))
        names = [name for name in names if not name.startswith("sec-fetch")]
        told = tuple(side.plain(str(claims.get(name)).encode()) for name in ("iss", "aud", "lxm"))
        place = f"{one['method']} {one['host']}{one['path']}?{one.get('query', '')}"
        found.append((side.plain(place.encode()), told, side.plain(body), names))
    return found


def ask_and_look(name, sides, ask, look=None):
    """Compares what the client gets, and what everybody else does."""

    def both(side, answer):
        got = (answer[0], side.plain(answer[2])) if look is None else look(side, answer)
        return got, captured(side)

    captured(sides[0])
    compare(name, sides, ask, both)


def feeds(sides):
    for side in sides:
        side.account("reader")
    uri, maker = f"at://did:plc:{'a' * 24}/app.bsky.feed.generator/y", f"did:web:maker-{RUN}.zz"
    record = lambda value: {"uri": uri, "cid": "bafyreie5737gdxlw5i64vzichcalba3z2v5n6icifvx5xytvske7mr3hpm", "value": value}  # noqa: E731
    respond("appview.zz", "/xrpc/app.bsky.feed.getFeed", {"feed": []})

    def get(name, feed, value=None, status=200, headers=None):
        if value is not None:
            respond("appview.zz", "/xrpc/com.atproto.repo.getRecord", value, status)
        query = f"feed={feed}&limit=3"
        ask_and_look(name, sides, lambda side: side.call("app.bsky.feed.getFeed", query, None, bearer(side.accounts["reader"]["accessJwt"]) | (headers or {})))

    good = record({"$type": "app.bsky.feed.generator", "did": maker})
    get("a feed", uri, good)
    get("its URI escaped", uri.replace(":", "%3A").replace("/", "%2F"), good)
    get("by a handle", "at://bob.test/app.bsky.feed.generator/y:_~.-1", good)
    get("with a pointer", uri + "%23/value", good)
    get("no DID", uri, record({"$type": "app.bsky.feed.generator"}))
    get("a number for a DID", uri, record({"$type": "app.bsky.feed.generator", "did": 1}))
    get("unknown", uri, {"error": "RecordNotFound", "message": "Could not locate record"}, 400)
    get("an error of its own", uri, {"error": "InternalServerError", "message": "x"}, 500)
    get("too many", uri, {"error": "RateLimitExceeded", "message": "slow down"}, 429)
    get("the AppView by its name", uri, good, headers={"Atproto-Proxy": "did:web:appview.zz#bsky_appview"})
    respond(f"other-{RUN}.zz", "/xrpc/app.bsky.feed.getFeed", {"feed": []})
    another_appview(sides, "reader")
    get("another AppView", uri, good, headers={"Atproto-Proxy": f"did:web:other-{RUN}.zz#bsky_appview"})
    get("without a key", uri.rsplit("/", 1)[0], good)


def push(sides):
    for side in sides:
        side.account("phone")

    def tell(name, did, method="registerPush", headers=None, **more):
        body = {"serviceDid": did, "token": "a \u00e9 \"", "platform": "ios", "appId": "x"} | more
        nsid = f"app.bsky.notification.{method}"
        ask_and_look(name, sides, lambda side: side.call(nsid, "", body, bearer(side.accounts["phone"]["accessJwt"]) | (headers or {})))

    def service(name, *services, is_known=True, **more):
        """A DID with these services. Both sides have its document then, so that no question for it is in what is compared, unless `is_known` says otherwise."""
        host = f"{name}-{RUN}.zz"
        services = [{"id": key, "type": kind, "serviceEndpoint": url} for key, kind, url in services]
        document = {"@context": ["https://www.w3.org/ns/did/v1"], "id": f"did:web:{host}", "service": services} | more
        respond(host, "/.well-known/did.json", document)
        for side in sides if is_known else ():
            tell_quietly(side, f"did:web:{host}")
        return f"did:web:{host}"

    def tell_quietly(side, did):
        body = {"serviceDid": did, "token": "a", "platform": "ios", "appId": "x"}
        side.call("app.bsky.notification.registerPush", "", body, bearer(side.accounts["phone"]["accessJwt"]))

    there = f"push-{RUN}.zz"
    kind = "BskyNotificationService"
    for method in ("registerPush", "unregisterPush"):
        for host in ("appview.zz", there):
            respond(host, f"/xrpc/app.bsky.notification.{method}", {})
    good = service("push", ("#bsky_notif", kind, f"https://{there}"))
    whole = service("whole", (f"did:web:whole-{RUN}.zz#bsky_notif", kind, f"https://{there}/"))
    for method in ("registerPush", "unregisterPush"):
        tell(f"{method} at the AppView", "did:web:appview.zz", method, {"Accept-Language": "fr", "Cookie": "a=b", "X-Atproto-Thing": "1"})
        tell(f"{method} elsewhere", good, method, {"Atproto-Proxy": "did:web:nobody.zz#x"}, ageRestricted=True, more=[1.5])
        tell(f"{method} by its whole ID", whole, method)
    tell("another type", service("type", ("#bsky_notif", "BskyAppView", f"https://{there}")))
    tell("another ID", service("id", ("#bsky_notifs", kind, f"https://{there}")))
    tell("no services", service("none"))
    # Nobody can keep this one. So it is the first question for it that is compared, as we ask again only after a minute (docs/SURFACE.md, "Names that lead nowhere").
    tell("a document for somebody else", service("else", ("#bsky_notif", kind, f"https://{there}"), id="did:web:x.zz", is_known=False))
    tell("a wrong DID", "x")
    tell("a number for the service", 1)
    for status, body in ((400, {"error": "BadToken", "message": "no"}), (500, {"error": "InternalServerError", "message": "x"}), (503, {"error": "X", "message": "y"}), (429, {"error": "Slow", "message": "down"})):
        for host in ("appview.zz", there):
            respond(host, "/xrpc/app.bsky.notification.registerPush", body, status)
            tell(f"{status} of {host.split('-')[0]}", good if host == there else "did:web:appview.zz")


# ---- What an account has just written, in answers of an AppView that doesn't know it yet

SOME_CID = "bafyreie5737gdxlw5i64vzichcalba3z2v5n6icifvx5xytvske7mr3hpm"
SOMEBODY = "did:plc:" + "b" * 24
NAMES = "234567abcdefghijklmnopqrstuvwxyz"


BEGAN = time.time_ns() // 1000


def tid(number):
    """The same keys on both sides, and in the order of their numbers."""
    value, text = (BEGAN + number) << 10, ""
    for _ in range(13):
        value, digit = divmod(value, 32)
        text = NAMES[digit] + text
    return text


class Writer:
    """An account of one side with some old records, and the rev as of which the AppView knows it."""

    def __init__(self, side, name, begins=True):
        self.side, self.name = side, name
        side.account(name)
        self.did, self.token = side.did(name), side.accounts[name]["accessJwt"]
        self.cids = {}
        self.picture = self.upload(b"\x89PNG\r\n\x1a\n" + b"x" * 40, "image/png")
        if begins:
            self.write("app.bsky.actor.profile", "self", {"displayName": "Old", "description": "Old too"})
            self.old = self.post(1, "old")
        self.rev = self.now()

    def ask(self, nsid, query="", body=None, headers=None):
        return self.side.call(nsid, query, body, bearer(self.token) | (headers or {}))

    def upload(self, data, mime):
        status, _, text = self.ask("com.atproto.repo.uploadBlob", "", data, {"Content-Type": mime})
        assert status == 200, text
        return json.loads(text)["blob"]

    def write(self, collection, rkey, record):
        """Its strong reference."""
        body = {"repo": self.did, "collection": collection, "rkey": rkey, "record": {"$type": collection, "createdAt": "2026-12-18T00:00:00.000Z"} | record}
        status, _, text = self.ask("com.atproto.repo.putRecord", "", body)
        assert status == 200, text
        made = json.loads(text)
        self.cids[made["cid"]] = f"<cid of {rkey}>"
        return {"uri": made["uri"], "cid": made["cid"]}

    def post(self, number, text, **more):
        return self.write("app.bsky.feed.post", tid(number), {"text": text} | more)

    def now(self):
        status, _, text = self.side.call("com.atproto.sync.getLatestCommit", f"did={self.did}")
        assert status == 200, text
        return json.loads(text)["rev"]

    def author(self, did=None):
        return {"did": did or self.did, "handle": "x.test", "displayName": "As before", "avatar": "https://cdn.test/1"}

    def view(self, uri=None, at="2026-12-18T00:00:00.000Z", did=None, record=None, **more):
        """A post as the AppView shows it."""
        post = {"uri": uri or f"at://{SOMEBODY}/app.bsky.feed.post/a", "cid": SOME_CID, "author": self.author(did), "record": record or {"$type": "app.bsky.feed.post", "text": "x", "createdAt": at}, "indexedAt": at}
        return post | {"likeCount": 7, "labels": []} | more


def look_after(writers):
    """What the client gets, with names for what differs by the side or by the time."""

    def look(side, answer):
        writer = next(writer for writer in writers if writer.side is side)
        text = answer[2].decode()
        for cid, name in writer.cids.items():
            text = text.replace(cid, name)
        text = side.plain(text.encode())
        text = re.sub(r'"indexedAt": ?"%s-\d\d-\d\dT[0-9:.]+Z"' % time.strftime("%Y"), lambda found: found[0] if "00:00:00" in found[0] else '"indexedAt":"<now>"', text)
        lag = answer[1].get("Atproto-Upstream-Lag")
        try:
            text = json.dumps(json.loads(text), sort_keys=True)
        except ValueError:
            pass
        kind = (answer[1].get("Content-Type") or "").replace("; charset=utf-8", "")  # Which Express puts there.
        return answer[0], text, "late" if lag and 0 <= int(lag) < 60_000 else lag, kind, answer[1].get("Atproto-Repo-Rev") == writer.rev

    return look


def after(sides):
    writers = [Writer(side, "poster") for side in sides]
    by = {writer.side.slot: writer for writer in writers}
    seen = look_after(writers)

    def ask(name, nsid, answer, query=None, rev=None, status=200, headers=None, asking=None, writers=writers, seen=seen):
        """`answer`, `query` and `rev` are made for each side by its writer."""
        mine = {writer.side.slot: writer for writer in writers}

        def go(side):
            writer = mine[side.slot]
            more = {} if rev is False else {"Atproto-Repo-Rev": [rev or writer.rev]}
            respond("appview.zz", f"/xrpc/{nsid}", answer(writer) if callable(answer) else answer, status, more | (headers or {}))
            return side.call(nsid, query(writer) if callable(query) else query or "", None, bearer(writer.token) | (asking or {}))

        ask_and_look(name, sides, go, seen)

    timeline, authors, likes, thread = (f"app.bsky.feed.{name}" for name in ("getTimeline", "getAuthorFeed", "getActorLikes", "getPostThread"))
    profile, profiles = "app.bsky.actor.getProfile", "app.bsky.actor.getProfiles"
    late, early = "2098-01-01T00:00:00.000Z", "2020-01-01T00:00:00.000Z"
    mixed = lambda writer: {"cursor": "c", "feed": [{"post": writer.view(at=late)}, {"post": writer.view(at=early, did=writer.did)}, {"post": writer.view(at="2019-01-01T00:00:00.000Z")}]}  # noqa: E731
    own = lambda writer: {"feed": [{"post": writer.view(at=late, did=writer.did)}, {"post": writer.view(at=early)}, {"post": writer.view(at=early, did=writer.did)}]}  # noqa: E731
    actor = lambda writer: f"actor={writer.did}"  # noqa: E731
    whole = lambda writer: {"did": writer.did, "handle": "x.test", "displayName": "As before", "description": "x", "banner": "https://cdn.test/2", "followersCount": 3, "labels": []}  # noqa: E731
    page = lambda writer, uri, **more: {"$type": "app.bsky.feed.defs#threadViewPost", "post": writer.view(uri)} | more  # noqa: E731

    ask("nothing is new", timeline, mixed)
    for writer in writers:
        writer.write("app.bsky.feed.like", tid(2), {"subject": writer.old})
    ask("only a like is new", timeline, mixed)
    for writer in writers:
        writer.post(3, "one")
    ask("a post in the timeline", timeline, mixed)
    ask("an old profile in a profile", profile, whole, actor)
    for writer in writers:
        writer.post(4, "two \u00e9 \U0001f600", langs=["fr"], facets=[{"index": {"byteStart": 0, "byteEnd": 3}, "features": [{"$type": "app.bsky.richtext.facet#tag", "tag": "x"}]}])
    ask("two posts", timeline, mixed)
    ask("an empty timeline", timeline, {"feed": []})
    ask("only later ones", timeline, lambda writer: {"feed": [{"post": writer.view(at=late)}]})
    ask("likes, without a new profile", likes, own, actor)
    ask("one's own feed", authors, own, actor)
    ask("somebody else's feed", authors, mixed, actor)
    ask("an empty feed", authors, {"feed": []}, actor)
    reposted = lambda reason: lambda writer: {"feed": [{"post": writer.view(at=late), "reason": reason(writer)}, {"post": writer.view(at=early)}]}  # noqa: E731
    ask("a feed that begins with a repost", authors, reposted(lambda writer: {"$type": "app.bsky.feed.defs#reasonRepost", "by": writer.author(), "indexedAt": late}), actor)
    ask("with somebody else's", authors, reposted(lambda writer: {"$type": "app.bsky.feed.defs#reasonRepost", "by": writer.author(SOMEBODY), "indexedAt": late}), actor)
    ask("with a pinned post", authors, reposted(lambda writer: {"$type": "app.bsky.feed.defs#reasonPin"}), actor)

    ask("a rev that is no rev", timeline, mixed, rev="zzz")
    ask("one before all", timeline, mixed, rev="2222222222222")
    ask("one after all", timeline, mixed, rev="jzzzzzzzzzzzz")
    ask("no rev", timeline, mixed, rev=False)
    ask("no JSON by its type", timeline, mixed, headers={"Content-Type": ["text/html"]})
    ask("another type of JSON", timeline, mixed, headers={"Content-Type": ["application/ld+json"]})
    ask("no feed", timeline, {"feeds": []})
    ask("an error", timeline, {"error": "NotFound", "message": "x"}, status=400)
    ask("at another AppView", timeline, mixed, asking={"Atproto-Proxy": "did:web:appview.zz#bsky_appview"})
    ask("with gzip", timeline, mixed, asking={"Accept-Encoding": "br;q=0.1, identity"})
    captured(sides[0])
    for side in sides:
        assert side.call(timeline, "", None, bearer(by[side.slot].token))[0] == 200

    # New profiles
    for writer in writers:
        writer.write("app.bsky.actor.profile", "self", {"displayName": "New", "avatar": writer.picture, "banner": writer.picture, "description": "New too"})
    ask("a new profile", profile, whole, actor)
    ask("somebody else's", profile, lambda writer: whole(writer) | {"did": SOMEBODY}, f"actor={SOMEBODY}")
    both = lambda writer: {"profiles": [whole(writer) | {"did": SOMEBODY}, whole(writer)]}  # noqa: E731
    for name in ("actors", "actors[]", "actors[0]", "actors[12]"):
        ask(f"several, by {name}", profiles, both, lambda writer, name=name: f"{name}={writer.did}&{name}=x.test")
    for name in ("actors[x]", "actors[0", "actors]", "actor", "a[1]"):
        ask(f"none, by {name}", profiles, both, f"{name}=x.test")
    ask("only one, in brackets", profile, whole, "actor[]=x.test")
    ask("which is wrong first", profiles, both, "actors[]=a%20b&actors=c%20d")
    ask("a loose number", timeline, mixed, "limit[]=7&limit[0]=9")
    ask("a loose number too many", thread, mixed, "uri[]=at://x.test/a.b.c/d&depth[1]=2000")
    ask("a new name on likes", likes, own, actor)
    ask("on one's own feed", authors, own, actor)
    ask("on the timeline", timeline, own)
    for writer in writers:
        writer.write("app.bsky.actor.profile", "self", {})
    ask("an empty profile", profile, whole, actor)
    ask("an empty name in the timeline", timeline, {"feed": []})

    # Threads
    tops = {writer.side.slot: writer.post(10, "top") for writer in writers}
    top = lambda writer: tops[writer.side.slot]  # noqa: E731
    first = {writer.side.slot: writer.post(11, "first", reply={"root": top(writer), "parent": top(writer)}) for writer in writers}
    second = {writer.side.slot: writer.post(12, "second", reply={"root": top(writer), "parent": first[writer.side.slot]}) for writer in writers}
    for writer in writers:
        writer.post(13, "third", reply={"root": top(writer), "parent": top(writer)})
    asked = lambda writer: f"uri={top(writer)['uri']}"  # noqa: E731
    ask("replies to a post", thread, lambda writer: {"thread": page(writer, top(writer)["uri"])}, asked)
    ask("before others", thread, lambda writer: {"thread": page(writer, top(writer)["uri"], replies=[page(writer, f"at://{SOMEBODY}/app.bsky.feed.post/b", replies=[])])}, asked)
    ask("to a reply", thread, lambda writer: {"thread": page(writer, top(writer)["uri"], replies=[{"$type": "app.bsky.feed.defs#notFoundPost", "uri": "at://x.test/a.b.c/d", "notFound": True}, page(writer, first[writer.side.slot]["uri"])])}, asked)
    below = lambda writer: writer.view(first[writer.side.slot]["uri"], record={"$type": "app.bsky.feed.post", "text": "", "createdAt": early, "reply": {"root": top(writer), "parent": top(writer)}})  # noqa: E731
    ask("from within a thread", thread, lambda writer: {"thread": {"$type": "app.bsky.feed.defs#threadViewPost", "post": below(writer)}}, asked)
    ask("another thread", thread, lambda writer: {"thread": page(writer, f"at://{SOMEBODY}/app.bsky.feed.post/b")}, asked)
    ask("no such post", thread, {"thread": {"$type": "app.bsky.feed.defs#notFoundPost", "uri": "at://x.test/a.b.c/d", "notFound": True}}, asked)
    missing = {"error": "NotFound", "message": "Post not found"}
    ask("a post that is new", thread, missing, asked, status=400)
    ask("by its handle", thread, missing, lambda writer: f"uri={top(writer)['uri'].replace(writer.did, writer.side.accounts['poster']['handle'])}", status=400)
    ask("one that isn't", thread, missing, lambda writer: f"uri=at://{writer.did}/app.bsky.feed.post/{tid(1)}", status=400)
    ask("somebody else's that isn't there", thread, missing, f"uri=at://{SOMEBODY}/app.bsky.feed.post/{tid(10)}", status=400)
    ask("not there, without a rev", thread, missing, asked, status=400, rev=False)
    ask("another error", thread, {"error": "Other", "message": "x"}, asked, status=400)
    ask("not there, by another status", thread, missing, asked, status=404)
    # The AppView has nothing for the parent, as it answers this to every question.
    ask("a reply that is new", thread, missing, lambda writer: f"uri={second[writer.side.slot]['uri']}&parentHeight=3", status=400)

    # What posts show
    embeds(sides, ask, timeline)

    # A new account, and one with a single old record
    fresh = [Writer(side, "fresh", begins=False) for side in sides]
    for writer in fresh:
        writer.post(1, "first of all")
    ask("a new account", timeline, {"feed": []}, writers=fresh, seen=look_after(fresh))
    for writer in fresh:
        writer.rev = writer.now()
        writer.post(2, "after it")
    ask("its second post", timeline, {"feed": []}, writers=fresh, seen=look_after(fresh))
    follow = [Writer(side, "follow", begins=False) for side in sides]
    for writer in follow:
        writer.write("app.bsky.graph.follow", tid(1), {"subject": SOMEBODY})
        writer.rev = writer.now()
        writer.post(2, "after a follow")
    ask("a first post", timeline, {"feed": []}, writers=follow, seen=look_after(follow))


def embeds(sides, ask, timeline):
    """One new post for each kind of thing in a post."""
    writers = [Writer(side, "shower") for side in sides]
    seen = look_after(writers)
    number = 1

    def show(name, make):
        nonlocal number
        number += 1
        for writer in writers:
            writer.rev = writer.now()
            writer.post(number, name, embed=make(writer))
        ask(name, timeline, {"feed": []}, writers=writers, seen=seen)

    quoted = f"at://{SOMEBODY}/app.bsky.feed.post/q"
    quote = lambda uri: {"$type": "app.bsky.embed.record", "record": {"uri": uri, "cid": SOME_CID}}  # noqa: E731
    images = lambda writer: {"$type": "app.bsky.embed.images", "images": [{"alt": "a cat", "image": writer.picture, "aspectRatio": {"width": 3, "height": 2}}, {"alt": "", "image": writer.picture}]}  # noqa: E731
    external = lambda writer: {"$type": "app.bsky.embed.external", "external": {"uri": "https://x.test/", "title": "t", "description": "d", "thumb": writer.picture}}  # noqa: E731
    both = lambda uri, media: {"$type": "app.bsky.embed.recordWithMedia", "record": {"record": {"uri": uri, "cid": SOME_CID}}, "media": media}  # noqa: E731
    video = lambda writer: {"$type": "app.bsky.embed.video", "video": writer.picture | {"mimeType": "video/mp4"}}  # noqa: E731
    respond("appview.zz", "/xrpc/app.bsky.feed.getPosts", {"posts": [writers[0].view(quoted, did=SOMEBODY)]})
    show("pictures", images)
    show("a page", external)
    show("a page without a picture", lambda writer: {"$type": "app.bsky.embed.external", "external": {"uri": "https://x.test/", "title": "t", "description": "d"}})
    show("a page by its longer name", lambda writer: external(writer) | {"$type": "app.bsky.embed.external#main"})
    show("a quote", lambda writer: quote(quoted))
    show("a quote with pictures", lambda writer: both(quoted, images(writer)))
    show("a quote with a page", lambda writer: both(quoted, external(writer)))
    respond("appview.zz", "/xrpc/app.bsky.feed.getPosts", {"posts": [writers[0].view(quoted, did=SOMEBODY, embed={"$type": "app.bsky.embed.external#view", "external": {"uri": "https://y.test/", "title": "", "description": ""}})]})
    show("a quote of a post with a page", lambda writer: quote(quoted))
    respond("appview.zz", "/xrpc/app.bsky.feed.getPosts", {"posts": []})
    show("a quote of nothing", lambda writer: quote(quoted))
    respond("appview.zz", "/xrpc/app.bsky.feed.getPosts", {"error": "Broken", "message": "x"}, 500)
    show("a quote that can't be had", lambda writer: quote(quoted))
    maker = {"uri": f"at://{SOMEBODY}/app.bsky.feed.generator/g", "cid": SOME_CID, "did": "did:web:maker.test", "creator": writers[0].author(SOMEBODY) | {"indexedAt": "2026-12-18T00:00:00.000Z"}, "displayName": "G", "indexedAt": "2026-12-18T00:00:00.000Z"}
    respond("appview.zz", "/xrpc/app.bsky.feed.getFeedGenerator", {"view": maker, "isOnline": True, "isValid": True})
    show("a feed in a post", lambda writer: quote(maker["uri"]))
    people = {"uri": f"at://{SOMEBODY}/app.bsky.graph.list/l", "cid": SOME_CID, "creator": maker["creator"], "name": "L", "purpose": "app.bsky.graph.defs#curatelist", "indexedAt": "2026-12-18T00:00:00.000Z"}
    respond("appview.zz", "/xrpc/app.bsky.graph.getList", {"list": people, "items": []})
    show("a list in a post", lambda writer: quote(people["uri"]))
    respond("appview.zz", "/xrpc/app.bsky.graph.getList", {"error": "InvalidRequest", "message": "List not found"}, 400)
    show("a list that isn't there", lambda writer: quote(people["uri"]))
    show("something else in a post", lambda writer: quote(f"at://{SOMEBODY}/app.bsky.graph.starterpack/s"))
    show("a quote with a video", lambda writer: both(quoted, video(writer)))


PARTS = {"preferences": preferences, "feeds": feeds, "push": push, "after": after}


def main():
    sides = [Side("a"), Side("b")]
    for name in sys.argv[1:] or PARTS:
        PARTS[name](sides)
    print(f"{count} compared, {len(problems)} differ")
    sys.exit(1 if problems else 0)


if __name__ == "__main__":
    main()
