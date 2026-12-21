#!/usr/bin/env python3
"""Compares app passwords here with the reference's: making them, listing them, revoking them, and what their sessions may do.

    CONF_NAME=... CONF_PORT=... tools/surface/apps.py

Needs a pair that conformance/run.sh has started, as none of the harness's scenarios has app passwords. Each step goes to both, with an account that is new there. The
answers have to be the same but for names, times and tokens. "known" is what docs/SURFACE.md lists as different.
"""

import base64
import json
import os
import re
import sys
import time
import urllib.error
import urllib.request

PORT = int(os.environ["CONF_PORT"])
RUN = f"{time.time_ns() // 1000 % 10**10:010}"
SERVER = "com.atproto.server."
JSON = "application/json"
# What differs on purpose, with our status.
KNOWN = {
    "one more with the same name": 400,
    "a name of 3,000 letters": 400,
    "a private session: confirmEmail": 400,
    "a plain session: confirmEmail": 400,
    "a private session: requestEmailConfirmation": 400,
    "a plain session: requestEmailConfirmation": 400,
    "a private session: how often its token says which app password": 1,
    "a plain session: how often its token says which app password": 1,
    "then its access token": 400,
    "a revoked session: revoking another": 400,
    "its token for this very server": 400,
}


class Side:
    def __init__(self, at, host):
        self.base, self.host, self.known = f"http://127.0.0.1:{PORT + at}", host, {}

    def call(self, method, body=None, token=None, verb=None):
        headers = {"Host": self.host, "X-Forwarded-For": "192.0.2.81", "X-Forwarded-Proto": "https"}
        headers |= {"Content-Type": JSON} if body is not None else {}
        headers |= {"Authorization": f"Bearer {token}"} if token else {}
        data = json.dumps(body).encode() if body is not None else b"" if verb == "POST" else None
        request = urllib.request.Request(f"{self.base}/xrpc/{method}", data, headers)
        try:
            with urllib.request.urlopen(request, timeout=30) as answer:
                return answer.status, json.loads(answer.read() or b"null"), answer.headers.get("Content-Type")
        except urllib.error.HTTPError as error:
            return error.code, json.loads(error.read()), error.headers.get("Content-Type")

    def sign_in(self, password):
        return self.call(SERVER + "createSession", {"identifier": self.known["did"], "password": password})


def scope(token):
    part = token.split(".")[1]
    return sorted(json.loads(base64.urlsafe_b64decode(part + "=" * (-len(part) % 4))).items(), key=lambda pair: pair[0])


def masked(value):
    """The same for both, if they do the same. A password or a time in another form stays as it is."""
    if isinstance(value, dict):
        return {key: "<token>" if key.endswith("Jwt") or key == "token" else "<own>" if key in ("did", "handle", "email", "didDoc") else masked(part) for key, part in value.items()}
    if isinstance(value, list):
        return [masked(part) for part in value]
    if isinstance(value, str):
        value = re.sub(r"^x{100,}$", lambda found: f"<{len(found[0])} x>", value)
        value = re.sub(r"^[a-z2-7]{4}(-[a-z2-7]{4}){3}$", "<app password>", value)
        return re.sub(r"^20\d\d-\d\d-\d\dT\d\d:\d\d:\d\d\.\d\d\dZ$", "<time>", value)
    return value


def main():
    sides = [Side(0, "a.zz"), Side(1, "b.zz")]
    different = []

    def compare(name, ask):
        """`ask` gives a status, a body and its type."""
        found = [ask(side) for side in sides]
        shown = [(status, list(masked(body).items()) if isinstance(body, dict) else body, kind) for status, body, kind in found]
        is_known = KNOWN.get(name) == found[1][0]
        print("same " if shown[0] == shown[1] else "known" if is_known else "DIFF ", name, shown[0] if shown[0] == shown[1] else shown)
        if shown[0] != shown[1] and not is_known:
            different.append(name)
        return [body for _, body, _ in found]

    def keep(name, values):
        for side, value in zip(sides, values):
            side.known[name] = value

    def create(name, body, token="owner"):
        return compare(name, lambda side: side.call(SERVER + "createAppPassword", body, side.known.get(token)))

    def names(name, token="owner"):
        return compare(name, lambda side: side.call(SERVER + "listAppPasswords", None, side.known.get(token)))

    def revoke(name, body, token="owner"):
        compare(name, lambda side: side.call(SERVER + "revokeAppPassword", body, side.known.get(token)))

    for side in sides:
        account = {"handle": f"app{RUN}.{side.host}", "email": f"app{RUN}@{side.host}", "password": "password-app"}
        status, made, _ = side.call(SERVER + "createAccount", account)
        assert status == 200, made
        side.known |= {"did": made["did"], "owner": made["accessJwt"], "refresh": made["refreshJwt"]}

    names("none yet")
    keep("plain", [made["password"] for made in create("a plain one", {"name": "plain"})])
    keep("private", [made["password"] for made in create("one that sees private messages", {"name": "private", "privileged": True})])
    create("one that says that it doesn't", {"name": "a/b \u00e9 \U0001f4f1", "privileged": False})
    names("the newest first")
    create("one more with the same name", {"name": "plain"})
    create("the same in other letters", {"name": "Plain"})
    create("no letters", {"name": ""})
    create("a name with a zero", {"name": "a\0b"})
    create("half a pair", {"name": "\ud83d"})
    create("a name of 1,000 letters", {"name": "x" * 1000})
    create("a name of 3,000 letters", {"name": "x" * 3000})
    for name, body in (("no name", {}), ("a number", {"name": 1}), ("null", {"name": None}), ("privileged as a text", {"name": "x", "privileged": "yes"}), ("something else in it", {"name": "more", "x": 1})):
        create(name, body)
    create("nobody", {"name": "x"}, "nobody")
    names("nobody lists", "nobody")
    revoke("nobody revokes", {"name": "plain"}, "nobody")
    create("a refresh token", {"name": "x"}, "refresh")
    revoke("no name to revoke", {})
    revoke("one that there isn't", {"name": "nope"})
    revoke("the one of 3,000 letters", {"name": "x" * 3000})

    for kind in ("private", "plain"):
        made = compare(f"{kind}: signing in", lambda side: side.sign_in(side.known[kind]))
        keep("access", [session["accessJwt"] for session in made])
        keep("again", [session["refreshJwt"] for session in made])
        compare(f"a {kind} session: its scope", lambda side: (200, dict(pair for pair in scope(side.known["access"]) if pair[0] == "scope"), sorted(pair[0] for pair in scope(side.known["access"]) if pair[0] != "app")))
        compare(f"a {kind} session: how often its token says which app password", lambda side: (sum(pair[0] == "app" for pair in scope(side.known["access"])), None, None))
        for wrong, change in (("in capitals", str.upper), ("without its dashes", lambda text: text.replace("-", "")), ("and a space", lambda text: text + " ")):
            compare(f"{kind}, {wrong}", lambda side: side.sign_in(change(side.known[kind])))
        names(f"a {kind} session: listing", "access")
        create(f"a {kind} session: another one", {"name": "more"}, "access")
        for method, body in (
            ("getSession", None), ("confirmEmail", {"email": "x@y.zz", "token": "x"}), ("updateEmail", {"email": "x@y.zz"}), ("deactivateAccount", {}),
            ("requestEmailConfirmation", None), ("requestEmailUpdate", None), ("requestAccountDelete", None), ("activateAccount", None),
        ):
            verb = None if method == "getSession" else "POST"
            compare(f"a {kind} session: {method}", lambda side: side.call(SERVER + method, body, side.known["access"], verb))
        compare(f"a {kind} session: refreshing", lambda side: side.call(SERVER + "refreshSession", None, side.known["again"], "POST"))
    for side in sides:
        side.known["service"] = side.call(SERVER + "describeServer")[1]["did"]
    made = compare("a token for this very server", lambda side: side.call(f"{SERVER}getServiceAuth?aud={side.known['service']}&lxm=com.atproto.repo.uploadBlob", None, side.known["access"]))
    keep("upload", [answer["token"] for answer in made])
    compare("what it is good for", lambda side: side.call("com.atproto.repo.uploadBlob", {}, side.known["upload"]))
    revoke("a plain session: revoking another", {"name": "private"}, "access")
    revoke("a plain session: revoking itself", {"name": "plain"}, "access")
    compare("then its access token", lambda side: side.call(SERVER + "getSession", None, side.known["access"]))
    compare("its token for this very server", lambda side: side.call("com.atproto.repo.uploadBlob", {}, side.known["upload"]))
    compare("its refresh token", lambda side: side.call(SERVER + "refreshSession", None, side.known["again"], "POST"))
    compare("signing in with it", lambda side: side.sign_in(side.known["plain"]))
    revoke("a revoked session: revoking another", {"name": "Plain"}, "access")
    compare("the owner's own refresh token", lambda side: side.call(SERVER + "refreshSession", None, side.known["refresh"], "POST"))
    create("the old name again", {"name": "plain"})
    compare("the old one's refresh token", lambda side: side.call(SERVER + "refreshSession", None, side.known["again"], "POST"))
    if different:
        sys.exit(f"{len(different)} differ")


main()
