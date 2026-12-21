#!/usr/bin/env python3
"""Whether the operator's methods do and say what the reference's do. None of the harness's scenarios has them.

    CONF_NAME=... CONF_PORT=... tools/surface/admin.py

Needs a fresh pair that conformance/run.sh has started. Asks both of its servers the same, about accounts of their own, and compares status and body. If it was started
with REF_ENV=PDS_INVITE_REQUIRED=true and DIAMONDBACK_INVITE_REQUIRED=true in COCOON_ENV, everybody comes with a code here, and what is said about them has more in it.
"""

import base64
import json
import re

import appview as pair
from appview import bearer, call, compare

ADMIN = {"Authorization": "Basic " + base64.b64encode(b"admin:conf-admin").decode()}
A, S = "com.atproto.admin.", "com.atproto.server."
NOBODY = "did:plc:" + "z" * 24
# What differs on purpose, by the name of the step. docs/SURFACE.md says why.
pair.KNOWN = {
    "the queue: somebody who is down",
    "updateAccountEmail: somebody else's",
    "updateAccountEmail: no address",
    "an access token from before",
    "an app password from before",
    "updateAccountPassword: 0 characters",
    "updateAccountPassword: nobody here",
    "the repository's document",
}


class Side(pair.Side):
    def __init__(self, slot):
        super().__init__(slot)
        self.codes = {}

    def admin(self, nsid, query="", body=None):
        return self.call(nsid, query, body, ADMIN)

    def json(self, answer):
        assert answer[0] == 200, answer
        return json.loads(answer[2])

    def code(self, name, uses, owner=None):
        """Makes an invite code that is called by this name here."""
        body = {"useCount": uses} | ({"forAccount": self.did(owner)} if owner else {})
        self.codes[name] = self.json(self.admin(S + "createInviteCode", "", body))["code"]

    def join(self, name, code=None):
        handle = f"{name}{pair.RUN}.{self.host}"
        body = {"handle": handle, "email": f"{name.capitalize()}{pair.RUN}@{self.host}", "password": f"password-{name}"}
        body |= {"inviteCode": self.codes[code]} if code else {}
        self.accounts[name] = self.json(self.call(S + "createAccount", "", body))

    def sign_in(self, name, more=None):
        self.accounts[name] |= self.json(self.call(S + "createSession", "", {"identifier": self.did(name), "password": f"password-{name}"} | (more or {})))

    def plain(self, text):
        """An answer with the same names on both sides, whatever the order of its members."""
        try:
            text = json.dumps(json.loads(text), sort_keys=True).encode()
        except ValueError:
            pass
        text = super().plain(text)
        for name, code in self.codes.items():
            text = text.replace(code, f"<code {name}>")
        # A cursor has the time in milliseconds.
        text = re.sub(r"\b1\d{12}::", "<ms>::", text)
        return re.sub(r'"20\d\d-\d\d-\d\dT\d\d:\d\d:\d\d\.\d\d\dZ"', '"<time>"', text)


def by_name(side, answer):
    """The answers of getAccountInfos in the order of the names. The reference has them in the order of its rows."""
    plain = side.plain(answer[2])
    if answer[0] != 200:
        return answer[0], plain
    return 200, sorted(json.dumps(info, sort_keys=True) for info in json.loads(plain)["infos"])


def whoever_asks(sides, mods, nsid, query="", body=None):
    """Everybody whom the method has to refuse. Nothing is to change by that."""
    posts = body is not None
    name = nsid.removeprefix(A)

    def ask(who, headers):
        compare(f"{name}: {who}", sides, lambda side: side.call(nsid, query(side) if query else "", body(side) if posts else None, headers(side)))

    basic = lambda text: {"Authorization": "Basic " + base64.b64encode(text.encode()).decode()}
    ask("nobody", lambda side: {})
    ask("a session", lambda side: bearer(side.accounts["alice"]["accessJwt"]))
    ask("a refresh token", lambda side: bearer(side.accounts["alice"]["refreshJwt"]))
    ask("an app password's session", lambda side: bearer(side.session("alice", "com.atproto.appPass")))
    ask("a privileged one's", lambda side: bearer(side.session("alice", "com.atproto.appPassPrivileged")))
    # Nobody gets one for sendEmail.
    made = {}

    def mine(side):
        answer = side.call(S + "getServiceAuth", f"aud=did:web:{side.host}&lxm={nsid}", None, bearer(side.accounts["alice"]["accessJwt"]))
        made[side] = json.loads(answer[2]).pop("token", "none")
        return answer

    compare(f"{name}: a service token for it", sides, mine, lambda side, answer: answer[0] if made[side] != "none" else (answer[0], side.plain(answer[2])))
    ask("the account's own service token", lambda side: bearer(made[side]))
    ask("the moderation service's token for something else", lambda side: bearer(mods.token(side, S + "createAccount")))
    ask("a token of another service", lambda side: bearer(mods.token(side, nsid, f"did:web:other-{pair.RUN}.zz")))
    ask("a wrong password", lambda side: basic("admin:conf-admi"))
    ask("no password", lambda side: basic("admin:"))
    ask("another name", lambda side: basic("root:conf-admin"))
    ask("the password as a token", lambda side: bearer("conf-admin"))


def reading(sides, mods):
    def info(name, who, headers=None):
        compare(name, sides, lambda side: side.call(A + "getAccountInfo", f"did={who if ':' in who else side.did(who)}", None, headers(side) if headers else ADMIN))

    def infos(name, *who):
        compare(name, sides, lambda side: side.admin(A + "getAccountInfos", "&".join(f"dids={one if ':' in one else side.did(one)}" for one in who)), by_name)

    info("a new account", "alice")
    info("one who came with somebody's code", "carl")
    info("the moderation service asks", "alice", lambda side: bearer(mods.token(side, A + "getAccountInfo")))
    info("somebody who isn't here", NOBODY)
    for query in ("", "did=", "did=alice", "did=did:plc:x&did=did:plc:y"):
        compare(f"getAccountInfo?{query}", sides, lambda side: side.admin(A + "getAccountInfo", query))
    infos("three of them", "alice", "bob", "carl")
    infos("twice the same, and nobody", "bob", NOBODY, "bob")
    infos("nobody", NOBODY)
    for query in ("", "dids=", "dids=alice", "dids=did:web:a.zz&dids=x"):
        compare(f"getAccountInfos?{query}", sides, lambda side: side.admin(A + "getAccountInfos", query))
    for nsid, query in (("getAccountInfo", lambda side: f"did={side.did('alice')}"), ("getAccountInfos", lambda side: f"dids={side.did('alice')}"), ("getInviteCodes", None)):
        whoever_asks(sides, mods, A + nsid, query)

    def codes(name, query, headers=None):
        ask = lambda side: side.call(A + "getInviteCodes", query(side) if callable(query) else query, None, headers(side) if headers else ADMIN)
        compare(name, sides, ask)
        return [json.loads(ask(side)[2]).get("cursor") for side in sides]

    codes("the latest codes", "limit=3")
    codes("the moderation service asks for codes", "sort=recent&limit=1", lambda side: bearer(mods.token(side, A + "getInviteCodes")))
    codes("the codes that were used most", "sort=usage&limit=3")
    for sort in ("recent", "usage"):
        cursors = [None, None]
        for number in range(3):
            cursors = codes(f"page {number} by {sort}", lambda side: f"sort={sort}&limit=1" + (f"&cursor={cursors[sides.index(side)]}" if number else ""))
    codes("after the oldest", "cursor=0::a")
    for query in ("sort=name", "sort=", "cursor=x", "cursor=1", "cursor=1::", "cursor=::a", "cursor=1::a::b", "cursor=x::a", "cursor=9000000000000000::a", "sort=x&cursor=x", "limit=0", "limit=501", "limit=x", "cursor=&limit=1"):
        codes(f"getInviteCodes?{query}", query)

    def own(name, query="", headers=lambda side: bearer(side.accounts["alice"]["accessJwt"])):
        compare(name, sides, lambda side: side.call(S + "getAccountInviteCodes", query, None, headers(side)))

    own("one's own codes")
    own("those of somebody who has none", "", lambda side: bearer(side.accounts["bob"]["accessJwt"]))
    for query in ("includeUsed=false", "includeUsed=true", "createAvailable=false", "createAvailable=true&includeUsed=false", "includeUsed=x", "createAvailable="):
        own(f"getAccountInviteCodes?{query}", query)
    own("by an app password", "", lambda side: bearer(side.session("alice", "com.atproto.appPassPrivileged")))
    own("by a refresh token", "", lambda side: bearer(side.accounts["alice"]["refreshJwt"]))
    own("by nobody", "", lambda side: {})
    own("by the operator", "", lambda side: ADMIN)

    queue = "com.atproto.temp.checkSignupQueue"
    for scope in ("access", "appPass", "appPassPrivileged", "signupQueued", "takendown", "refresh"):
        compare(f"the queue: {scope}", sides, lambda side: side.call(queue, "", None, bearer(side.session("alice", f"com.atproto.{scope}"))))
    compare("the queue: nobody", sides, lambda side: side.call(queue))
    compare("the queue: the operator", sides, lambda side: side.call(queue, "", None, ADMIN))

    # In every state
    account = lambda side: {"subject": {"$type": A + "defs#repoRef", "did": side.did("carl")}}
    compare("carl is off", sides, lambda side: side.call(S + "deactivateAccount", "", {}, bearer(side.accounts["carl"]["accessJwt"])))
    info("an account that is off", "carl")
    own("its codes", "", lambda side: bearer(side.accounts["carl"]["accessJwt"]))
    compare("carl is down", sides, lambda side: side.admin(A + "updateSubjectStatus", "", account(side) | {"takedown": {"applied": True, "ref": "x"}}))
    info("an account that is down", "carl")
    infos("the same among others", "alice", "carl")
    own("its codes too", "", lambda side: bearer(side.accounts["carl"]["accessJwt"]))
    compare("the queue: somebody who is down", sides, lambda side: side.call(queue, "", None, bearer(side.accounts["carl"]["accessJwt"])))


def changing(sides, mods):
    """What the operator does with accounts. After each step both sides say what has come of it."""
    everybody = lambda side, who: who if ":" in who or "." in who else side.did(who)
    own = lambda name: lambda side: bearer(side.accounts[name]["accessJwt"])

    def do(name, method, body, headers=None):
        compare(name, sides, lambda side: side.call(A + method, "", body(side) if callable(body) else body, headers(side) if headers else ADMIN))

    def info(name, who):
        compare(f"{name}: then", sides, lambda side: side.admin(A + "getAccountInfo", f"did={side.did(who)}"))

    def ask(name, method, query="", body=None, headers=lambda side: {}):
        compare(name, sides, lambda side: side.call(method, query(side) if callable(query) else query, body(side) if callable(body) else body, headers(side)))

    def signs_in(name, who, password, by=None):
        """`by`: another name than the DID"""
        body = lambda side: {"identifier": by(side) if by else side.did(who), "password": password}
        compare(name, sides, lambda side: side.call(S + "createSession", "", body(side)), lambda side, answer: (answer[0], side.plain(answer[2]) if answer[0] != 200 else sorted(json.loads(answer[2]))))

    mod = lambda method: lambda side: bearer(mods.token(side, A + method))
    for method, body in (
        ("deleteAccount", lambda side: {"did": side.did("dora")}),
        ("disableAccountInvites", lambda side: {"account": side.did("dora")}),
        ("disableInviteCodes", lambda side: {"codes": [side.codes["door"]]}),
        ("enableAccountInvites", lambda side: {"account": side.did("dora")}),
        ("sendEmail", lambda side: {"recipientDid": side.did("dora"), "senderDid": side.did("dora"), "content": "x"}),
        ("updateAccountEmail", lambda side: {"account": side.did("dora"), "email": "x@example.com"}),
        ("updateAccountHandle", lambda side: {"did": side.did("dora"), "handle": f"dora2{pair.RUN}.{side.host}"}),
        ("updateAccountPassword", lambda side: {"did": side.did("dora"), "password": "x"}),
    ):
        whoever_asks(sides, mods, A + method, None, body)
        # What the lexicon says
        for wrong in ({}, [], "x", {"did": "x", "account": "x", "recipientDid": "x", "senderDid": "x", "content": "x", "email": "x", "handle": "x", "password": "x", "codes": "x"}, {"did": 1, "account": 1, "codes": [1]}, b"{"):
            do(f"{method}: {str(wrong)[:40]}", method, wrong)
        if method in ("deleteAccount", "updateAccountEmail", "updateAccountHandle", "updateAccountPassword"):
            do(f"{method}: the moderation service", method, body, mod(method))
    info("whoever isn't the operator", "dora")

    # ---- Codes
    for method in ("disableAccountInvites", "disableAccountInvites", "enableAccountInvites", "disableAccountInvites"):
        do(method, method, lambda side: {"account": side.did("dora")})
        info(method, "dora")
    do("enableAccountInvites, by the moderation service", "enableAccountInvites", lambda side: {"account": side.did("dora"), "note": "x"}, mod("enableAccountInvites"))
    info("enableAccountInvites, by the moderation service", "dora")
    for method in ("disableAccountInvites", "enableAccountInvites"):
        do(f"{method}: nobody here", method, {"account": NOBODY})
    for side in sides:
        side.code("old", 3)
        side.code("dora's", 2, "dora")
        side.code("dora's other", 1, "dora")
    do("disableInviteCodes: nothing", "disableInviteCodes", {"codes": [], "accounts": []})
    do("disableInviteCodes: the operator's", "disableInviteCodes", lambda side: {"codes": [side.codes["old"]], "accounts": ["admin"]})
    do("disableInviteCodes: nobody's", "disableInviteCodes", {"codes": ["x"], "accounts": [NOBODY, "x"]})
    compare("codes that are still on", sides, lambda side: side.admin(A + "getInviteCodes", "limit=3"))
    do("disableInviteCodes: one", "disableInviteCodes", lambda side: {"codes": [side.codes["old"], "x"]})
    do("disableInviteCodes: dora's", "disableInviteCodes", lambda side: {"accounts": [side.did("dora")]}, mod("disableInviteCodes"))
    compare("codes that are off", sides, lambda side: side.admin(A + "getInviteCodes", "limit=3"))
    ask("dora's codes", S + "getAccountInviteCodes", "", None, own("dora"))
    info("codes that are off", "dora")

    # ---- Mails
    do("sendEmail: nobody here", "sendEmail", {"recipientDid": NOBODY, "senderDid": NOBODY, "content": "x"})
    do("sendEmail", "sendEmail", lambda side: {"recipientDid": side.did("dora"), "senderDid": NOBODY, "content": "<p>x</p>", "subject": "x", "comment": "x"})

    # ---- The address
    named = lambda who, email: lambda side: {"account": everybody(side, who), "email": email.replace("HOST", side.host)}
    do("updateAccountEmail", "updateAccountEmail", named("dora", f"Dora2{pair.RUN}@HOST"))
    info("updateAccountEmail", "dora")
    signs_in("the new address", "dora", "password-dora", lambda side: f"dora2{pair.RUN}@{side.host}")
    signs_in("the old address", "dora", "password-dora", lambda side: f"dora{pair.RUN}@{side.host}")
    ask("whoever is signed in", S + "getSession", "", None, own("dora"))
    compare("updateAccountEmail: by name", sides, lambda side: side.admin(A + "updateAccountEmail", "", {"account": side.accounts["dora"]["handle"], "email": f"dora3{pair.RUN}@{side.host}"}))
    info("updateAccountEmail: by name", "dora")
    do("updateAccountEmail: the same", "updateAccountEmail", named("dora", f"dora3{pair.RUN}@HOST"))
    do("updateAccountEmail: one that throws its mails away", "updateAccountEmail", named("dora", f"dora{pair.RUN}@mailinator.com"))
    info("updateAccountEmail: one that throws its mails away", "dora")
    do("updateAccountEmail: nobody here", "updateAccountEmail", {"account": NOBODY, "email": "x@example.com"})
    do("updateAccountEmail: no such name", "updateAccountEmail", {"account": "nobody.example.com", "email": "x@example.com"})
    do("updateAccountEmail: somebody else's", "updateAccountEmail", named("dora", f"alice{pair.RUN}@HOST"))
    info("updateAccountEmail: somebody else's", "dora")

    # ---- The handle
    renamed = lambda who, handle: lambda side: {"did": everybody(side, who), "handle": handle.replace("HOST", side.host)}
    do("updateAccountHandle", "updateAccountHandle", renamed("dora", f"Dora4{pair.RUN}.HOST"))
    info("updateAccountHandle", "dora")
    ask("the new name", "com.atproto.identity.resolveHandle", lambda side: f"handle=dora4{pair.RUN}.{side.host}")
    ask("the old name", "com.atproto.identity.resolveHandle", lambda side: f"handle={side.accounts['dora']['handle']}")
    repository = lambda side: side.call("com.atproto.repo.describeRepo", f"repo={side.did('dora')}")
    compare("the repository", sides, repository, lambda side, answer: (answer[0], side.plain(json.dumps({key: value for key, value in json.loads(answer[2]).items() if key in ("did", "handle", "collections")}).encode())))
    # Ours has the new name at once.
    compare("the repository's document", sides, repository, lambda side, answer: (json.loads(answer[2])["didDoc"]["alsoKnownAs"] == [f"at://dora4{pair.RUN}.{side.host}"], json.loads(answer[2])["handleIsCorrect"]))
    for name, handle in (("the same", f"dora4{pair.RUN}.HOST"), ("a name that nobody may have", "admin.HOST"), ("an insult", "kike.HOST")):
        do(f"updateAccountHandle: {name}", "updateAccountHandle", renamed("dora", handle))
        info(f"updateAccountHandle: {name}", "dora")
    for handle in ("ab.HOST", "a.b.HOST", "a-very-long-name-that-is-too-long.HOST", "HOST", "x.local", "x.invalid", "nobody.example.com", f"alice{pair.RUN}.HOST"):
        do(f"updateAccountHandle: {handle.replace(pair.RUN, '')}", "updateAccountHandle", renamed("dora", handle))
    do("updateAccountHandle: nobody here", "updateAccountHandle", {"did": NOBODY, "handle": "x.example.com"})
    do("updateAccountHandle: somebody who is down", "updateAccountHandle", renamed("carl", f"carl2{pair.RUN}.HOST"))
    do("updateAccountEmail: somebody who is down", "updateAccountEmail", named("carl", f"carl2{pair.RUN}@HOST"))
    info("somebody who is down", "carl")

    # ---- The password
    for side in sides:
        answer = side.call(S + "createAppPassword", "", {"name": "phone"}, bearer(side.accounts["dora"]["accessJwt"]))
        side.phone = side.json(answer)["password"]
    word = lambda who, password: lambda side: {"did": everybody(side, who), "password": password}
    do("updateAccountPassword", "updateAccountPassword", word("dora", "another password"))
    info("updateAccountPassword", "dora")
    signs_in("the old password", "dora", "password-dora")
    signs_in("the new password", "dora", "another password")
    ask("a refresh token from before", S + "refreshSession", "", b"", lambda side: bearer(side.accounts["dora"]["refreshJwt"]))
    ask("an access token from before", S + "getSession", "", None, own("dora"))
    compare("an app password from before", sides, lambda side: side.call(S + "createSession", "", {"identifier": side.did("dora"), "password": side.phone}), lambda side, answer: answer[0])
    for length in (0, 1, 256, 257):
        do(f"updateAccountPassword: {length} characters", "updateAccountPassword", word("dora", "x" * length))
    do("updateAccountPassword: nobody here", "updateAccountPassword", {"did": NOBODY, "password": "x"})
    do("updateAccountPassword: somebody who is down", "updateAccountPassword", word("carl", "another password"))
    signs_in("somebody who is down", "carl", "another password")

    do("updateAccountEmail: no address", "updateAccountEmail", named("bob", "nonsense"))

    # ---- The end
    for who in ("dora", "carl"):
        do(f"deleteAccount: {who}", "deleteAccount", lambda side: {"did": side.did(who)})
        info(f"deleteAccount: {who}", who)
        compare(f"{who}'s state", sides, lambda side: side.admin(A + "getSubjectStatus", f"did={side.did(who)}"))
        ask(f"{who}'s repository", "com.atproto.sync.getRepoStatus", lambda side: f"did={side.did(who)}")
        ask(f"{who}'s records", "com.atproto.repo.listRecords", lambda side: f"repo={side.did(who)}&collection=a.b.c")
        ask(f"{who}'s session", S + "refreshSession", "", b"", lambda side: bearer(side.accounts[who]["refreshJwt"]))
        signs_in(f"{who} signs in", who, "another password")
        do(f"deleteAccount: {who} again", "deleteAccount", lambda side: {"did": side.did(who)})
    do("deleteAccount: nobody here", "deleteAccount", {"did": NOBODY})
    # The codes stay, and who used them.
    compare("the codes of somebody who is gone", sides, lambda side: side.admin(A + "getInviteCodes", "limit=5"))
    compare("somebody else has the names", sides, lambda side: side.call(S + "createAccount", "", {"handle": side.accounts["carl"]["handle"], "email": f"carl2{pair.RUN}@{side.host}", "password": "x", "inviteCode": side.codes["door"]}), lambda side, answer: (answer[0], sorted(json.loads(answer[2]))))


def main():
    sides = [Side("a"), Side("b")]
    needs = [side.json(side.call(S + "describeServer")).get("inviteCodeRequired", False) for side in sides]
    assert needs[0] == needs[1], needs
    print("Everybody needs a code" if needs[0] else "Nobody needs a code")
    mods = pair.Moderator()
    for side in sides:
        side.code("door", 5)
        side.join("alice", "door")
        side.join("bob", "door")
        side.code("alice's", 2, "alice")
        side.code("alice's other", 1, "alice")
        side.join("carl", "alice's other")
        side.join("dora", "door")
        for scope in ("com.atproto.appPass", "com.atproto.appPassPrivileged"):
            side.app("alice", scope)
    reading(sides, mods)
    changing(sides, mods)
    print(f"{pair.count} compared, {len(pair.problems)} differ")
    raise SystemExit(1 if pair.problems else 0)


main()
