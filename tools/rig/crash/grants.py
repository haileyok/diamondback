"""What people let apps do by OAuth: grants, with their codes and tokens. An app's uploads that no record names go with its grant.

A grant begins with four requests: the app asks (par), a person says yes on the page (allow), and the app gets tokens for the code that comes of that (exchange). After that
it refreshes them, and each refresh ends the tokens before it. A kill may take the answer to any of these, and then the app does what an app does, it asks again:

- a yes that had no answer can be said again within 5 minutes, and gives a code that is good, whether the first one had been written or not
- a code that had no answer gives tokens if it hadn't been used, and ends the grant if it had
- a refresh token that had no answer gives new tokens if it hadn't been used, and ends the grant if it had
- a grant that was given back without an answer is there or not

After that everybody knows how it is. An app that has an answer can rely on it: its tokens are good after a kill, those that were replaced or given back aren't, and a new
password or a takedown ends all grants of an account, with what they had uploaded.

Programs before the one that says `OAUTH` let no app in at a method. Nothing is asked of them here, and what they leave of the grants is looked at when the next one runs.
"""

import asyncio
import base64
import hashlib
import json
import secrets
import time
import urllib.parse

from cryptography.hazmat.primitives import hashes
from cryptography.hazmat.primitives.asymmetric import ec, utils

from wire import NoAnswer

# What a program says that lets apps in at the methods.
OAUTH = b"ScopeMissingError"
HERE = "https://pds.test"
SCOPE = "atproto transition:generic"
FORM = "application/x-www-form-urlencoded"
MOST = 4
# A code is good for so long after the yes. A little less, as the clocks aren't read at the same moment.
CODE_LIVES = 280
# An access token is good for an hour.
ACCESS_LIVES = 3500


def b64(bytes_):
    return base64.urlsafe_b64encode(bytes_).decode().rstrip("=")


def packed(value):
    return b64(json.dumps(value).encode())


class App:
    """One with a document that the server fetches, or a program on somebody's own computer, which has none."""

    def __init__(self, number):
        if number % 3:
            self.redirect = f"https://app{number}.example.com/callback"
            self.id = f"https://app{number}.example.com/client.json"
        else:
            self.redirect = f"http://127.0.0.1:{8000 + number}/callback"
            self.id = "http://localhost?" + urllib.parse.urlencode({"redirect_uri": self.redirect, "scope": SCOPE})


APPS = [App(number) for number in range(6)]
# What the world says of those that have one.
DOCUMENTS = {
    app.id: {
        "client_id": app.id, "client_name": "An app", "redirect_uris": [app.redirect], "scope": SCOPE, "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"], "token_endpoint_auth_method": "none", "dpop_bound_access_tokens": True,
    } for app in APPS if app.id.startswith("https://")
}  # fmt: skip


class Grant:
    """One app on one device, with a key of its own, and what a person lets it do."""

    count = 0
    # How far the server's clock is ahead, for guests.py.
    ahead = 0

    def __init__(self, app):
        Grant.count += 1
        self.app, self.name = app, f"grant {Grant.count} of {urllib.parse.urlsplit(app.id).hostname}"
        self.key = ec.generate_private_key(ec.SECP256R1())
        point = self.key.public_key().public_numbers()
        self.jwk = {"kty": "EC", "crv": "P-256", "x": b64(point.x.to_bytes(32, "big")), "y": b64(point.y.to_bytes(32, "big"))}
        self.access = self.refresh = None
        self.used = []
        # Until when the access token is good, and when somebody said yes, without an answer and with one.
        self.ends = self.asked = self.allowed = 0
        # What has to come next before it has tokens that are good: "allow", "exchange" or "refresh".
        self.next = "allow"
        # Its step has been asked for and has no answer.
        self.is_open = False
        # It was given back, or something was tried that ends it.
        self.may_be_over = False
        self.yes = self.fields = None

    def __str__(self):
        return self.name

    def is_usable(self):
        return self.next is None and not self.may_be_over and time.time() < self.ends

    def take(self, answer):
        if self.refresh:
            self.used = [*self.used[-3:], self.refresh]
        self.access, self.refresh, self.ends = answer["access_token"], answer["refresh_token"], time.time() + ACCESS_LIVES
        self.next, self.is_open = None, False

    def proof(self, method, path, nonce, access):
        claims = {"jti": secrets.token_hex(12), "htm": method, "htu": HERE + path.partition("?")[0], "iat": int(time.time() + self.ahead)}
        if nonce:
            claims["nonce"] = nonce
        if access:
            claims["ath"] = b64(hashlib.sha256(access.encode()).digest())
        text = packed({"typ": "dpop+jwt", "alg": "ES256", "jwk": self.jwk}) + "." + packed(claims)
        r, s = utils.decode_dss_signature(self.key.sign(text.encode(), ec.ECDSA(hashes.SHA256())))
        return text + "." + b64(r.to_bytes(32, "big") + s.to_bytes(32, "big"))

    async def ask(self, client, method, path, body=None, kind=FORM, access=None):
        """A request with a proof. The first one to each process has no nonce, or one of the last process, and is made again: nothing has happened then."""
        for _ in range(3):
            head = [f"DPoP: {self.proof(method, path, client.nonce, access)}"] + ([f"Authorization: DPoP {access}"] if access else [])
            answer = await client.ask(method, path, body, kind=kind, more=head)
            client.nonce = answer.headers.get("dpop-nonce", client.nonce)
            if answer.status not in (400, 401) or "use_dpop_nonce" not in answer.error:
                break
        return answer

    async def form(self, client, path, fields):
        return await self.ask(client, "POST", path, urllib.parse.urlencode({"client_id": self.app.id, **fields}).encode())

    async def push(self, client):
        """The app asks to be let in. The server keeps nothing of that."""
        verifier = secrets.token_urlsafe(32)
        self.fields = {"grant_type": "authorization_code", "redirect_uri": self.app.redirect, "code_verifier": verifier}
        asked = {
            "response_type": "code", "redirect_uri": self.app.redirect, "scope": SCOPE, "state": secrets.token_urlsafe(8),
            "code_challenge": b64(hashlib.sha256(verifier.encode()).digest()), "code_challenge_method": "S256",
        }  # fmt: skip
        return await self.form(client, "/oauth/par", asked)

    def is_for(self, answer, identifier, password):
        """What the person's browser gets to see, and what they write there."""
        self.yes = {"client_id": self.app.id, "request_uri": answer.json()["request_uri"], "identifier": identifier, "password": password, "answer": "allow"}

    async def say_yes(self, client):
        """The person's browser sends the form of our page."""
        head = [f"Origin: {HERE}", "Sec-Fetch-Site: same-origin", "Sec-Fetch-Mode: navigate", "Sec-Fetch-Dest: document"]
        return await client.ask("POST", "/oauth/authorize", urllib.parse.urlencode(self.yes).encode(), kind=FORM, more=head)

    @staticmethod
    def code_in(answer):
        """The browser is sent back to the app with it."""
        return urllib.parse.parse_qs(urllib.parse.urlsplit(answer.headers.get("location", "")).query).get("code", [None])[0] if answer.status == 303 else None

    async def exchange(self, client):
        return await self.form(client, "/oauth/token", self.fields)

    async def refreshes(self, client, token):
        return await self.form(client, "/oauth/token", {"grant_type": "refresh_token", "refresh_token": token})

    async def give_back(self, client, token):
        return await self.form(client, "/oauth/revoke", {"token": token})


def why(answer):
    if answer.headers.get("content-type", "").startswith("text/html"):
        text = answer.body.decode(errors="replace")
        return f"{answer.status} {' '.join(text[text.find('<main') :].split())[:200]}"
    try:
        said = answer.json()
        return f"{answer.status} {said.get('error')}: {said.get('error_description', said.get('message'))}"
    except ValueError:
        return f"{answer.status} {answer.body[:100]}"


class GrantSteps:
    """For Worker."""

    def grant_of(self, account):
        """One that the app can use now."""
        grants = [grant for grant in account.grants if grant.is_usable()] if self.load.lets_apps_in() else []
        return self.random.choice(grants) if grants else None

    async def hear(self, what, asking, wanted=200):
        """The answer of one of OAuth's own endpoints. `is_fine`: it is what was hoped for. `is_open`: nobody can tell from it what has happened."""
        answer = await asking
        self.load.on_answer(what)
        answer.is_fine, answer.is_open = answer.status == wanted, answer.status >= 500
        if answer.is_fine:
            self.load.answers[what] += 1
            return answer
        answer.why = why(answer)
        self.load.refusals[f"{what}: {answer.why}"[:160]] += 1
        if answer.status >= 500 and answer.status != 503 and not self.load.is_stopping:
            self.load.report.bad("error", f"{what} was answered {answer.why}")
        return answer

    async def hear_all(self, what, *asking, wanted=200):
        """Of several at once: those that were answered with a yes or a no, and whether one of the others may have come to something."""
        results = await asyncio.gather(*(self.hear(what, one, wanted) for one in asking), return_exceptions=True)
        for result in results:
            if isinstance(result, Exception) and not isinstance(result, (NoAnswer, OSError)):
                raise result
        answers = [result for result in results if not isinstance(result, Exception)]
        return [answer for answer in answers if not answer.is_open], len(answers) < len(results), any(answer.is_open for answer in answers)

    def is_as_before(self, account, grant, epoch):
        """Whether nothing has come in between that could end it."""
        return grant in account.grants and account.epoch == epoch and not account.unsure and account in self.load.accounts

    async def let_in(self, account):
        """Somebody lets an app in. Or an app goes on whose code waits, or whose hour is over."""
        if not self.load.lets_apps_in():
            return
        if waiting := [grant for grant in account.grants if not grant.is_open and not grant.may_be_over and not grant.is_usable()]:
            grant = self.random.choice(waiting)
            await (self.refresh_grant if grant.next is None else self.exchange)(account, grant)
            return
        if len(account.grants) >= MOST:
            return
        grant, epoch, password = Grant(self.random.choice(APPS)), account.epoch, account.password
        answer = await self.hear("oauth par", grant.push(self.client), 201)
        if not answer.is_fine:
            if not answer.is_open:
                self.load.report.bad("app", f"an app can't ask to be let in: {answer.why}")
            return
        if account.epoch != epoch or account.unsure or account not in self.load.accounts:
            return
        grant.is_for(answer, self.random.choice([account.handle, account.did]), password)
        account.grants.append(grant)
        # Some apps come for their tokens only later.
        if await self.allow(account, grant) and self.random.random() < 0.85:
            await self.exchange(account, grant)

    async def allow(self, account, grant):
        epoch = account.epoch
        grant.is_open, grant.asked = True, time.time()
        answer = await self.hear("oauth allow", grant.say_yes(self.client), 303)
        if answer.is_open:
            return False
        grant.is_open = False
        if code := grant.code_in(answer):
            grant.fields["code"], grant.next, grant.allowed = code, "exchange", time.time()
            return True
        if self.is_as_before(account, grant, epoch):
            self.load.report.bad("app", f"{account.handle} can't let in {grant}: {why(answer)}")
        account.forget_grant(grant)
        return False

    async def exchange(self, account, grant):
        epoch = account.epoch
        grant.is_open = True
        answer = await self.hear("oauth token (code)", grant.exchange(self.client))
        if answer.is_fine:
            grant.take(answer.json())
        elif not answer.is_open:
            if self.is_as_before(account, grant, epoch) and time.time() < grant.allowed + CODE_LIVES:
                self.load.report.bad("app", f"{account.handle} has let in {grant}, and the code isn't taken: {answer.why}")
            account.forget_grant(grant)

    async def refresh_grant(self, account, grant, is_twice=False):
        """Of two at once with one token the second ends the grant, as one of them must have stolen it."""
        epoch, token = account.epoch, grant.refresh
        grant.next, grant.is_open, grant.may_be_over = "refresh", True, is_twice
        clients = [self.client, self.other] if is_twice else [self.client]
        what = "oauth token (refresh) twice" if is_twice else "oauth token (refresh)"
        answers, is_cut, is_open = await self.hear_all(what, *(grant.refreshes(client, token) for client in clients))
        good, bad = [answer for answer in answers if answer.is_fine], [answer for answer in answers if not answer.is_fine]
        if len(good) > 1:
            self.load.report.bad("back", f"{account.handle} has {grant}, and its refresh token was good twice")
        if good:
            grant.take(good[0].json())
        if bad:
            if self.is_as_before(account, grant, epoch) and not good and not is_cut and not is_open:
                self.load.report.bad("app", f"{account.handle} has {grant}, and its refresh token isn't taken: {bad[0].why}")
            account.end_grant(grant)
        elif good and not is_twice:
            grant.may_be_over = False
        if is_cut:
            raise NoAnswer

    async def refresh_twice(self, account, is_twice=True):
        if grant := self.grant_of(account):
            await self.refresh_grant(account, grant, is_twice)

    async def end_grant(self, account, is_twice=False, grant=None):
        """The app gives it back, with any of its tokens. Or somebody comes with a refresh token or a code that has been used, which has to end it too."""
        grants = [one for one in account.grants if one.is_usable() and grant in (None, one)]
        if not grants or not self.load.lets_apps_in():
            return
        grant, epoch, way = self.random.choice(grants), account.epoch, self.random.random()
        grant.may_be_over = True
        if way < 0.6 or is_twice:
            token = self.random.choice([grant.access, grant.refresh, *grant.used])
            what, wanted = "oauth revoke twice" if is_twice else "oauth revoke", 200
            asking = [grant.give_back(client, token) for client in ([self.client, self.other] if is_twice else [self.client])]
        elif grant.used and way < 0.8:
            what, wanted, asking = "oauth token (used refresh token)", 400, [grant.refreshes(self.client, grant.used[-1])]
        else:
            what, wanted, asking = "oauth token (used code)", 400, [grant.exchange(self.client)]
        answers, is_cut, _ = await self.hear_all(what, *asking, wanted=wanted)
        if any(answer.is_fine for answer in answers):
            account.end_grant(grant)
        elif answers:
            if wanted == 400:
                self.load.report.bad("back", f"{account.handle} has {grant}, and what was used of it is good once more: {what}")
            elif self.is_as_before(account, grant, epoch):
                self.load.report.bad("app", f"{account.handle} can't give back {grant}: {answers[0].why}")
            account.forget_grant(grant)
        if is_cut:
            raise NoAnswer

    def heard_no(self, account, grant, access, epoch):
        """A method has refused an app. It mustn't say that the token isn't good if it is."""
        if self.refused == 401 and "invalid_token" in (self.why or "") and self.is_as_before(account, grant, epoch) and grant.is_usable() and grant.access == access:
            self.load.report.bad("app", f"{account.handle} has {grant}, and its token isn't taken: {self.why}")


class GrantChecks:
    """For Checker."""

    async def settle_grants(self, client, account):
        """The apps ask again for what had no answer."""
        for grant in list(account.grants):
            if grant.next == "allow":
                answer = await grant.say_yes(client)
                self.counts["yes without an answer, said again"] += 1
                code = grant.code_in(answer)
                if not code:
                    if time.time() < grant.asked + CODE_LIVES:
                        self.bad("app", account, f"has said yes to {grant} without an answer, and can't say it again: {why(answer)}")
                    account.forget_grant(grant)
                    continue
                grant.fields["code"], grant.next, grant.is_open, grant.allowed = code, "exchange", False, min(time.time(), grant.asked + 1)
            if grant.next == "exchange":
                await self.settle_code(client, account, grant)
            elif grant.next == "refresh":
                answer = await grant.refreshes(client, grant.refresh)
                self.counts["refresh tokens without an answer that " + ("hadn't been used" if answer.status == 200 else "had")] += 1
                if answer.status == 200:
                    grant.take(answer.json())
                    grant.may_be_over = False
                    continue
                if not is_over(answer):
                    self.bad("app", account, f"has {grant}, and its refresh token is answered {why(answer)}")
                account.end_grant(grant)
            elif grant.may_be_over:
                answer = await self.session_of(client, grant)
                self.counts["grants that may have ended without an answer, and " + ("are there" if answer.status == 200 else "are gone")] += 1
                if answer.status == 200:
                    grant.may_be_over = False
                    continue
                if not is_refused(answer):
                    self.bad("app", account, f"has {grant}, which may have ended, and its token is answered {why(answer)}")
                account.end_grant(grant)

    async def settle_code(self, client, account, grant):
        was_open = grant.is_open
        answer = await grant.exchange(client)
        self.counts[("codes without an answer that " if was_open else "codes that waited, and ") + ("hadn't been used" if answer.status == 200 else "weren't good")] += 1
        if answer.status == 200:
            grant.take(answer.json())
            return
        # If the first try had come to something, this one ends what it gave. A code that nobody had come for has to be good for its 5 minutes.
        if not is_over(answer) or not was_open and time.time() < grant.allowed + CODE_LIVES:
            self.bad("app", account, f"has let in {grant}, and the code isn't taken: {why(answer)}")
        account.forget_grant(grant)

    async def session_of(self, client, grant):
        return await grant.ask(client, "GET", "/xrpc/com.atproto.server.getSession", access=grant.access)

    async def look_at_grants(self, client, account):
        for grant in [grant for grant in account.grants if grant.next is None and not grant.may_be_over]:
            if grant.is_usable():
                answer = await self.session_of(client, grant)
                if answer.status != 200 or answer.json()["did"] != account.did:
                    self.bad("app", account, f"has {grant}, and getSession for it says {why(answer)}")
            answer = await grant.refreshes(client, grant.refresh)
            if answer.status != 200:
                self.bad("app", account, f"has {grant}, and its tokens are lost: {why(answer)}")
                account.end_grant(grant)
                continue
            grant.take(answer.json())
            self.counts["grants used"] += 1
            if self.random.random() < 0.1:
                # Whoever has a token that was replaced, or the code, ends it.
                answer = await (grant.refreshes(client, grant.used[-1]) if self.random.random() < 0.5 else grant.exchange(client))
                self.counts["used codes and refresh tokens that came again"] += 1
                if not is_over(answer):
                    self.bad("back", account, f"has {grant}, and what was used of it is good once more: {why(answer)}")
                account.end_grant(grant)
        for grant in account.old_grants:
            self.counts["ended grants looked at"] += 1
            if not is_refused(answer := await self.session_of(client, grant)):
                self.bad("back", account, f"had {grant}, which has ended, and getSession for it says {why(answer)}")
            if not is_over(answer := await grant.refreshes(client, grant.refresh)):
                self.bad("back", account, f"had {grant}, which has ended, and its refresh token is answered {why(answer)}")
        account.old_grants = account.old_grants[-3:]


def is_over(answer):
    """What an app hears for a code or a refresh token that isn't good."""
    return answer.status == 400 and answer.json()["error"] == "invalid_grant"


def is_refused(answer):
    """What it hears at a method."""
    return answer.status == 401 and answer.json()["error"] == "invalid_token"
