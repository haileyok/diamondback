# OAuth

A PDS is the authorization server for its own accounts, and the resource server that takes the tokens. This is how diamondback is both. "The reference" is atproto at 941254a: `packages/oauth/oauth-provider` (the server), `oauth-scopes`, `oauth-types`,
and `packages/pds/src/auth-verifier.ts`. "The profile" is atproto.com/specs/oauth and /specs/permission.

**Status: all of it is written: a person can allow an app on our page, the app gets its tokens, also one that signs with a key of its own, and may do with them at each method what it was allowed, also by the permission sets that it names. And the person can see which apps have access, and end each.** `DIAMONDBACK_OAUTH` is off by default ("Which apps"). What an operator should know before it goes on is in "On a public server".

Four decisions carry the rest:

1. **A stranger writes nothing.** A pushed request makes no row and takes no memory: the `request_uri` holds the request itself, with our MAC. The first write of an authorization comes after a right password.
2. **No browser session.** Each authorization asks for the password, on the page that names the app and what it gets. So there is no cookie, nothing that a page elsewhere could ride on, and no "remember me".
3. **Every token is looked up.** An access token counts only while its row says so, as in the reference (`AccessTokenMode.stateful`). What is ended is ended at once.
4. **A method takes no app unless `oauth/access.rt` says what the app needs.** The default refuses.

## Which apps

| | |
|---|---|
| `DIAMONDBACK_OAUTH` not set, empty, `false` | OAuth is off: every address of it is 404, and no method takes an app's token |
| `DIAMONDBACK_OAUTH=true` | any app, as in the reference |
| `DIAMONDBACK_OAUTH` with the `client_id` of each app, with spaces or line ends between them | those apps, and no other |
| `DIAMONDBACK_OAUTH_REFUSED`, in the same form | these apps may not come, whatever the other setting says. While that is off it does nothing |

**Letter for letter:** no case, port, slash or query is overlooked. An app without a document is named the same way, `http://localhost?redirect_uri=..` with all that it has. Only for a refused app does a name without a query stand for all that go on with one: its server could give the same document for `client.json?1`, and `http://localhost` alone refuses every app on somebody's own computer, also one that says `http://localhost/?..`, which is the same name. There is no name for all apps of a
host, so whoever is refused can come again under another address. Then nobody has let that one in yet, and what the old one had is worth nothing.

The server doesn't start if one of the names is none that an app can have, is there twice, ends with a comma or a semicolon, has a `*` before its query, or is two names without a space between them. The last three could be addresses, but hardly any that somebody has meant. The first lines of the log say which apps may come and which may not, as the server took it.

**`http://localhost?..` in the first list is no wall.** That name belongs to nobody: every program on anybody's computer that says it is let in as that app. Whoever has an account here still has to say yes to it, with their password.

An app that isn't on the list, or is refused, isn't let in (`Config::lets_in`):

- `par` and `token` answer it 400 `unauthorized_client` as soon as its form is read, before the proof, and **nothing is asked for because of it**, neither by the server nor of the egress proxy. A link to our page with its name, and both buttons of the page, show a page of ours that says so. Nobody is sent on to such an app, not by "Deny" either.
- **One that was let in before is out with its next request**, after the start that reads the new setting. Its access token is 401 `invalid_token`, also at the head of a long upload; its refresh token, a code that it hasn't used and a request that nobody has answered are refused as above; a service token that it had made for this server is refused too. One for another
  server is a signature that others check: that is good for its own time, an hour at most.
- **What it was allowed stays in the store**, until it ends by itself. If the app may come again before that, it goes on as if nothing had been, since the operator may have made a slip. So whoever let it in still finds it at `/account`, with the words that this server doesn't let the app in now, that it can do nothing here, and that it can go on if that changes, unless they end its
  access. The button does that for good. The app may still give its tokens back (`revoke`), and a used code or an old token of it ends its grant if it comes in the name of an app that is let in. In the app's own name nothing is looked at, and so nothing ends.

`oauth/named.rs` of the tests has all of this.

## The flow

| Step | Who | What we do |
|---|---|---|
| 1 | app | reads the two documents below `/.well-known` |
| 2 | app | `POST /oauth/par` with the request and a DPoP proof. We fetch the app's metadata if we don't have them, check the request against them, and give back a `request_uri` for 5 minutes |
| 3 | browser | `GET /oauth/authorize?client_id=..&request_uri=..`: the page, or a page that says what is wrong |
| 4 | browser | `POST /oauth/authorize` with identifier, password and "allow" or "deny": 303 to the app with `code`, `state` and `iss`, or with `error=access_denied`. They have 30 minutes, as they may have to find a password or wait for a mail |
| 5 | app | `POST /oauth/token` with the code, the verifier and a proof by the same key: access token (60 minutes), refresh token |
| 6 | app | `/xrpc/..` with `Authorization: DPoP <token>` and a proof for each request |
| 7 | app | `POST /oauth/token` with the refresh token, once each; `POST /oauth/revoke` to end it |

## Endpoints

All of them are 404 while the setting is off. Bodies are forms or JSON, as in the reference, at most 64 KB, with no field twice (in JSON neither). Errors are `{"error","error_description"}`.

| | Answers | As the reference, but |
|---|---|---|
| `GET /.well-known/oauth-protected-resource` | our URL as `resource` and as the one authorization server | |
| `GET /.well-known/oauth-authorization-server` | the metadata, `max-age=300` | says what we don't have: see "Differences" |
| `GET /oauth/jwks` | `{"keys":[]}` | the same: access tokens are HMAC, for nobody else to check |
| `POST /oauth/par` | 201 | a proof is needed, as the profile has it |
| `GET`, `POST /oauth/authorize` | HTML, or 303 | another page. The reference has an app in React, and an API of its own for it |
| `POST /oauth/token` | 200 | |
| `GET`, `POST /account`, `POST /account/end` | HTML: the list of apps | the reference has a page there too, for much more |
| `POST /oauth/revoke` | 200 `{}`, whatever came of it. Either token will do, also one that was replaced | without a proof it is 401, so that no app believes that it is signed out when it isn't |

`par`, `token` and `revoke` have `Cache-Control: no-store`, `DPoP-Nonce`, and CORS for every origin without credentials; so do errors. A page elsewhere can call them and learns only what it sent. `authorize` and `/account` have no CORS: no page elsewhere can read them, and their forms are refused to any origin but ours. A preflight says there what it says everywhere, that every origin may ask, and nothing comes of that.
Every answer here is secret in the sense of `Route::is_secret`: none is compressed.

These aren't XRPC methods, so they have no lexicon, and stand in a table of their own (`OAUTH` in `route.rt`). The same `Job` drives them: the same turns, facts, lanes, batches, limits and floor. What differs is how a body is read (`oauth::read_body`) and how a `Fault` is
written (`oauth::refusal`), which goes by the route's `Kind`: an app gets JSON, and a person a page. A form becomes the same `Json` object that a method's body would be, so what counts limits by a member of the input needs no change. Handlers are `fn(&mut Turn) -> Result<Done, Stop>`, as everywhere.

### The page

One page, one form, one button for each answer:

- the server's name, the app's host as the headline, and its `client_id` in full. `http://localhost` is "a program on this computer";
- where the browser goes afterwards, if that isn't the app's own host: another host, an app on the device by its scheme, or a program on this computer. With the last one a warning that we can't see which program it is;
- what it gets, in words. What can lose somebody their account or all that is in it comes first and is marked: `identity:*` takes the account away for good, `repo:*` and `transition:generic` can delete everything. Then comes what isn't about one kind of thing but about all of them,
  then what can change or delete some of what there is, and then the rest. What is allowed alike for several things is one line, with the verbs in front: "Create, change and delete records of these kinds: ..". And an app may name 100 things at most ("Scopes"). So no list is long enough to hide the worst in;
- identifier (filled in and fixed if the app gave a `login_hint`), password, Allow, Deny. Deny needs no password.

A form that names another account than the `login_hint` is refused before a password is looked at. Putting the hint in its place would let somebody guess at one account while the limits count another. What is written as identifier is trimmed, loses an `@` in front and
gets small letters before anything is counted, for the same reason.

What an app names reaches the page in two places: its address, which can have only what a URL may have, and its permissions. The types in a `blob:` permission may be any text. So all that isn't a visible ASCII letter is shown as `%XX` there, or a line of the list could
end in a sentence that looks like ours.

The app's name, logo and links from its metadata aren't shown: anybody can write "Bluesky" there, and the profile advises against it. The reference shows them for clients that the operator trusts; a list of those can come later.

A wrong password gives the same page with one line more, and the identifier kept.

**The second factor.** An account can want a mailed code beside the password. The page has the same rule as createSession, and by the same code: `session::sign_in`. It has the hash that every failure takes, the question for the code, the 10 wrong tries for each code, and
the batch that uses the code up and expects that neither the account nor its password changed meanwhile. If a code is wanted, one is mailed (every two minutes at most for an account), and the same form comes back with a field for it and with the password empty. The person gives both, so nothing
between the two requests has to say that the password was right already. An app password is refused, and no code is mailed for one. We trust no device, so every authorization of such an account takes a code.

**A YubiKey.** An account that has one needs a touch of it, and gets no mail. The page has a field for that whenever the server is set up for YubiKeys, whoever is signing in, so it tells nobody who has one, and one form is enough. The same `session::sign_in` decides, by `yubikeys::decide` (DESIGN.md, "YubiKeys"). A touch is good once: whoever presses "Allow" twice hears the second
time that the code was used. A new touch then gives the same answer to the app as the first.

No script, no image, no font, nothing from any other server. The style is inline, and named by its hash. Headers:

`Content-Security-Policy: default-src 'none'; style-src 'sha256-..'; base-uri 'none'; frame-ancestors 'none'`, `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: same-origin` (and `no-referrer` with the redirect to the app),
`Cross-Origin-Opener-Policy: same-origin`, `Cross-Origin-Resource-Policy: same-origin`, `Strict-Transport-Security` (two years, this host), `Cache-Control: no-store, no-transform` (Cloudflare writes a script of its own into pages that have a mail address in them, unless it is told not to change them), `Permissions-Policy` with nothing allowed. Refusals and redirects have them too, and none has
`Access-Control-Allow-Origin`, which all other answers of this server have. A request whose `Sec-Fetch-Dest` is anything but `document` is refused, so no browser that sends it shows the page inside another one.

Two of these aren't what one would expect:

- **`same-origin` and not `no-referrer`.** With `no-referrer` a browser sends `Origin: null` with our own form, and `Origin` is what tells our form from a stranger's. No other origin gets a referrer in either case.
- **No `form-action`.** Chrome applies it to every redirect after the form, also to those that the app makes after ours, so an app whose callback goes on to another host would break. It guards against a form that somebody injects. We answer that where it
  starts: all text goes through one function that escapes it, and only `&'static str` goes around that.

### The list of apps

`/account`, where the reference has a page of the kind too. The page for an app names it, without a link: that would lead away from the question. It asks for handle and password, with the same function, the same counters, the same words and the same 350 ms as the other page, and for the
code if the account wants one. An app password doesn't open it. Then it shows each grant that is good, the one that was renewed last first: whose it is (the host, and the whole `client_id`; the app's own name isn't there, for the same reason as on the other page), when it was allowed, when it
was renewed last, when it ends by itself, what it can do, folded up, and a button that ends it. That is at once, as each request with a token reads the grant.

**An app that hasn't come yet** stands before those: it was let in within the last 5 minutes and still may exchange its code. Whoever allowed one by mistake and goes to the list at once has to see it there, and an app that wants to outlast its end could keep back a second code. Its button makes the code good for nothing, as if it had been
used. If the app comes while the list is on the screen, or at the same moment, the same button ends what it got.

**No session here either.** With the list comes a ticket, `own-` with the account's number, its `epoch`, the time, and a MAC with a key of its own. It stands in the form of each button, and nowhere else: no cookie, no URL. It is good for 10 minutes, and only to see this list and to end what is
in it: not to let an app in, not to sign in, and for no method. A new password ends it. And the form has to come from our own page, as that of the other one.

Not in the list are the sessions of createSession, whether by the password or by an app password, and the page says so. It leads to the page for the YubiKeys, `/account/yubikeys` (`touches.rt`), which looks the same and has its own tickets. An account may have 200 grants, each with 32 KB of what it may do, so beyond 128 KB of those the page has only the names and the buttons.

### Left out of the reference's pages

| | Why, and what then |
|---|---|
| Staying signed in, several accounts, choosing one, devices that need no code | a cookie that is worth stealing. `prompt=none` is refused with `login_required` |
| Sign-up, reset of the password | `prompt=create` is refused and not offered. Sign-up is createAccount |
| `/account`: devices, sessions, email, handle, deletion | the XRPC methods do these. Of the reference's `/account` there is only the list of apps |
| hCaptcha, branding, languages, avatars | |

## What is stored

Keys are derived from the session secret, one for each use: `HMAC(session_secret, "oauth access")`, `"oauth refresh"`, `"oauth request"`, `"oauth code"`. So no text that we make for one use is good for another, nor is a session token an OAuth token.

| Text | Is | Stored |
|---|---|---|
| `request_uri` | `urn:ietf:params:oauth:request_uri:req-` and base64url of: id (6 bytes of time, 10 random), SHA-256 of the `client_id`, redirect URI, scope, state, challenge, response mode, login hint, key thumbprint, whether the client has refresh tokens, whether it asked for `prompt=none`, thumbprint of the app's key if it signed; then a MAC of 32 bytes | nowhere |
| code | `cod-`, the request's id, and 16 bytes of `HMAC(id, DID)` | nowhere. Its row is found by the id |
| access token | JWT, HS256, `at+jwt`, with the reference's claims: `iss`, `aud` (our DID), `sub`, `client_id`, `cnf.jkt`, `iat`, `exp`, `jti` = `tok-`, the grant's id (8 bytes) and 8 random bytes | the random part |
| refresh token | `ref-` and 32 bytes in hex: account number (4), the grant's id (8), count (4), MAC (16) | the count |

**The code isn't random.** The same account gets the same code for the same request, so whoever presses "Allow" twice is sent back with the same answer twice. A browser goes by the last answer only, and with a new code each time the app would get one that was replaced, or an error in place of a code that is good.
That holds for 5 minutes after the first "Allow", with the right password each time (and with the same code from the mail, if the account wants one: the first time uses it up, and the row has its digest), and as long as neither a takedown nor a new password nor the exchange came in between. For anybody else, and after that, the request "has been answered already". To make a code takes our key, so nobody who sees a request can.

So the row of a request is all that says whether its code is good, was used, or never was. **It has to stay longer than the page takes answers for the request**, or "Allow" would make a used code good again. It stays for a day after the last moment at which the code could be used, by the time of the request: 24 hours and 35 minutes. No "Allow" writes over it.

**The use of a code.** The proof is checked first, so that a code isn't lost to a missing nonce. Then the code's MAC, its five minutes, the app, the key, the redirect URI, the verifier, and that nobody used the challenge before. A wrong one of these leaves the code as good as it was: whoever has only the code can't keep it from the app
that asked for it, and can't guess the rest. Then one batch writes the grant, "used" into the row of the request, and the challenge's row. It expects that all three of request, challenge and account are as they were read, so of two at once only one gets anything.
A second use at any time that the row is there ends the grant of the first, **whoever comes and with whatever**: the whole code shows that somebody had it. Its first half, which can be read in the request, doesn't.

The refresh token has the reference's form, but says where its grant is, and which of the grant's tokens it is. So no index is needed, nor a row for each token that was used. One whose MAC is
right and whose count is old **was** ours and has been used: that is a replay, and no guess can look like one.

The MAC'd request is readable in the browser's address bar and history: state, login hint, scope. All of that was there before PAR existed, and the `client_id` is in it anyway. The alternative was a table in memory, 10,000 requests of up to 4 KB; then strangers can fill it, and logins end while they do.
RFC 9126 leaves the form to us (section 2.2). A request whose text would be over 4 KB is refused, so that the URL fits through proxies that stop at 8 KB. A list of scopes over 1 KB is packed (gzip) under the MAC: Tangled's app asks for 88 scopes in some 5,600 bytes, which come to 950.

**No log may have that query.** The server logs no requests. `tools/oauth/library.py` looks for each request, code and password of its sign-ins in the log, and there may be none. The door (`deploy/relay`) copies bytes and logs none of them, and the egress proxy cuts what is behind a `?`. cloudflared writes neither the path nor the query of a request that fails, as long as it speaks HTTP/2, which
`deploy/tunnel.yml` fixes, and `deploy/check-quick --only tunnel` tries it with a marker. With QUIC it would write the whole URL, by its source. What Cloudflare keeps itself can't be seen from here.

**Rows.** Owner 0:

| Key | Value | Until |
|---|---|---|
| `o/q/<request id>` | when, DID, the account's number (another account may have the same DID later), epoch, SHA-256 of the client id, redirect URI, scope with what its sets list, the scope that it asked for if that is another, challenge, key thumbprint, whether it gets refresh tokens, SHA-256 of the code from the mail that was used up for it, thumbprint of the app's key if it signed | written with "allow". The code is good for 5 minutes. After the exchange the row holds DID, challenge and grant instead. Either goes 24 hours and 35 minutes after the request |
| `o/c/<challenge>` | nothing | goes with the row of its request. The profile wants no challenge used twice |
| `o/a/<16 bytes of SHA-256 of the client id>` | until when somebody here may be using the app | for as long as any grant can go on: 2 weeks after the last new one, and for an app that signs a quarter of a year after its last use, and a week more, so that not each refresh writes it. Written with a grant, by an account that had the password for it. See "Fetching" |

Owner = an account:

| Key | Value | Until |
|---|---|---|
| `o/w/<request id>` | the client id | from "allow" until the app comes for its tokens. If it never does, the row goes with the next "allow", once nobody could come any more. What was allowed is in `o/q/` alone, so this row makes nothing good |
| `o/g/<grant>` | client id, thumbprint of the key with which it signed, if it signs, thumbprint of the DPoP key, scope with what its sets list, the scope that it asked for if that is another, created, refreshed, count, the access token's random part, its end, epoch | 2 weeks after its start for an app that doesn't sign. For one that does a quarter of a year after its last refresh, and 2 years after its start at most. As the reference |

A grant counts only while the account has the same `epoch` (`Account::still_has`, the one rule for sessions and apps), so a takedown and a new password end all of them with the rows we have: the refresh tokens, codes that wait, and the access tokens at once, as each request with one reads the grant. deleteAccount takes the rows away. An account may have 200 grants. The one that was refreshed the longest ago makes room. The sweeper that goes
through the notes for uploads every 5 minutes also removes old `o/q/` rows, whose keys are in the order of time, with their `o/c/`, and old `o/a/`. Old grants go when their account next allows an app.

A grant is found by the account's number and its own id, in the account's rows. The refresh token has both; from an access token's DID we take the number that it has now. So an account that was deleted and made again with the same DID has none of the old grants.

**In memory**, all lost with the process, and some 75 MB together when all of it is full. **Measured** by `tools/oauth/memory.py`, but for the keys, which fills the real tables, each in a process of its own, for the build of rustc and for Rattle's:

| | Bound | MB when full: rustc | Rattle, -O3 | |
|---|---|---|---|---|
| proofs that were used: 16 bytes of SHA-256 over thumbprint and `jti` | 458,752 for each minute's nonce, three of those at once. Beyond that 503 | 26, and 34 while the third grows | 27 | goes in only when all else about the proof and its token is right |
| apps: what we go by of their metadata | 1,000 apps, and 8 MB by our reckoning, which counts 48 bytes beside each text; 1 MB for those that one address made us fetch. The one goes that nobody has wanted for the longest time: first of those that never had a right request, and last of those of apps that somebody here may be using, which count for no address | 7 to 9, by what is in them | 7 to 10 | 10 minutes. A failure 1 minute, with 500 bytes of the reason at most. The lists of keys and the permission sets are in the same table and the same bounds |
| apps that we know: 16 bytes of SHA-256 over the name, for each that had a right request | 28,672; the one goes whose last request is the oldest | 2 | 2 | see "Fetching" |
| requests that wait for somebody else's question (`crowds.rt`), for as long as that takes, 7 seconds at most | 1,536, and 150 from one address | about 4 KB each by our reckoning, so 6. Not measured. What came over the network http counts | | |
| tokens of spaces that are good once, delegations and attestations: 16 bytes of SHA-256 over kind, issuer and `jti` | 100,352 for each minute in which they end, and 14,336 of those that last longer than two minutes, all together. Beyond that 503 | about 9 by its size, not measured | | until they end, an hour at most. Anybody can make many that last an hour, so those can't take the room of the usual ones. See "Spaces" for what is left of them after a start |
| assertions that were used: 16 bytes of SHA-256 over app and `jti` | 114,688 for each minute in which they end, three of those at once. Beyond that 503 | 7, and 8 while the third grows | 7 | up to 3 minutes. The same table as for proofs |
| keys that have signed three right requests or more (`often.rt`): 256 multiples of each, 16 KB | 257 keys. The ones go that nobody has used while 128 others came | 4, by reckoning | 4, the same | a key counts only once its signature was right |

So some 74 MB at most. All of these tables have random keys (`RandomState`): strangers choose what is in them, and Rattle's std gives a table the same keys in every process otherwise. A table of the standard library has 2^n places of 17 bytes for this and fills 7 of 8, so the bounds are the most that fit before it doubles; Rattle's is as large.
458,752 proofs in a minute are 7,600 requests a second that apps make with right proofs. An address may make 10 a second, so it takes hundreds of them to fill the table; then apps get a 503 for up to three minutes, and sessions of createSession notice nothing.

## Fetching what a stranger names

`client_id` is a URL that we fetch, and its `jwks_uri` is another. A permission set is a name that leads to a third: see "Permission sets".

- **How:** through the egress proxy like every request, so no private address, and none that a name turns into later. https only, no redirects, `Accept: application/json`, no cookie, nothing about who asked. The status must be 200 and the type JSON.
- **How large, how long:** 64 KB and 5 seconds, each.
- **How often:** an address may make us fetch 20 documents in 5 minutes, and one host gets 100 requests from us in 5 minutes, whoever asks. **All of them together have 600 questions in 5 minutes:** a document is one, a list of keys is one, and a permission set is three: who has the domain, where they are, and the record. So sets bring 200 questions to the directory at most, and one more for each record that isn't signed with the key that we had, within the limits that `did.rt` has for those. `DIAMONDBACK_RATE_LIMITS=false` doesn't turn these three off, since they protect others. Beside that the bounds of all fetches hold: 160 at once for those without a session, 16 for one address.
  What we have, or what failed a minute ago, costs no fetch, and while one asks again the others go on with what we have, for 10 seconds at most. If we have nothing, as after a start, or somebody signs with a key that we don't know, whoever comes while one asks waits for that answer, asks nobody and counts for no limit (`crowds.rt`): all who use an app come back at once then, and an app that signs asks for all of them from one address. 150 of them can wait from one address, and those after them get a 503. An app that signs with a key that we don't know makes us fetch its keys again before that, once a minute at most. If nobody answers then, those that we have stay.
- **Apps that we know don't count for their host**, or five addresses that ask for a hundred others there would keep everybody from signing in with that one. An app is known once it had a request that was right in all, and stays so when strangers push its metadata out of memory. To push it out of what we know takes 28,672 other
  apps with right requests, so 1,400 addresses within the same 5 minutes, or 120 for an app that is used only once an hour. An address is a /64 here, and one person with an IPv6 /48 has 65,536 of those. So an app that somebody here may be using is known in any case: whoever is over the limit for a host has the store asked for its row, `o/a/`, which each grant writes and which stays for as long as the grant can.
  **The ceiling for all of them** holds for every app, but one that somebody here may be using has a bound of its own before that, by the same row. That we know an app isn't enough there, as anybody can have a request that is right. Once it's reached, an app that nobody uses gets 429, and the log's line of refused requests says how often.
  **An app that somebody here may be using has a bound of its own first:** 30 permission sets in 5 minutes, and 20 questions for its document and its keys, whatever else its host or all of them were asked. Without a bound its owner could have us ask one host as often as they have addresses, as a document may name hundreds of sets and DNS says where each one is. The numbers are from what a busy app needs, however many people it has: a set is
  asked for once a day, and once more after a start, and a request names 16 at most, so 30 are almost twice all that. A document lasts for 10 minutes, and keys are looked at again once a minute at most: 6 questions, or 10 if neither can be had, and 20 are twice that. The two count apart, so an app with too many sets still gets its people in. No other app feels it.
  **Once its own is used up, the app goes on like one that nobody uses:** from what all of them share, and from the 100 for a host. That holds its owner as well, and an app isn't kept out only because its bound is used up: it may be somebody else who did that (see below). **The log names it** then, once an hour and without its query. What it says is what we know: that the bound
  is used up, by the app's own questions or by others who pushed what it needs out of memory. It isn't a reason to refuse that app.
  **Strangers can't use that bound up for the app**, as they would if they could push what it needs out of our memory: eight large documents of apps that had a right request do that. So what was asked for because of an app that is used goes last (`clients::Worth`), and counts for no address. A set or a document that was there before the app was used can go once, and is kept from then on. And what nobody could be asked for lack of a place counts for nothing of the app's (`Job::refuse`): an address has 16 places, and can take those with slow documents of its own.
  **What stays:** five addresses can keep an app that nobody here has used yet out for 5 minutes at a time, and eleven can keep out all of those: a permission set is three questions, a document may name as many as it likes, and so one address has sixty in its twenty. What is used goes on. Whoever has an account here has more: it may let in 100 apps a day, each with 30 sets that lead where its owner likes. That takes one address for each 20 questions, and each app that reaches its bound is in the log.
  **And with large documents of those they can push out what another app needs that is used:** some twenty with documents of 50 KB fill the 8 MB, or a dozen that have more and shorter scopes in them, and each time that somebody names the other app after that we ask for it again. 264 requests from 14 addresses use up its own bound, and it goes on with what all share. **But some twenty addresses can use up both, and then nobody gets in with that app and its refreshes get 429,** for 5 minutes
  at a time and for as long as somebody goes on with it. That ends no grant, and an access token is good for an hour. Other apps that are used have what is theirs, unless the same is done to them.
  **Who does this:** the log names each account that has let in apps 10 times within a day, with its DID, once for each password. It doesn't show whoever takes days for that, nor whoever has one app with some twenty large permission sets, which do the same within that app's own bound. **What ends it** at once is a list of the apps that may come in `DIAMONDBACK_OAUTH`, or the large ones in `DIAMONDBACK_OAUTH_REFUSED` if their names are known; nothing lists them. Taking the account down ends
  its grants, but its apps count as used here until those would have ended: two weeks, or a quarter of a year.
- **The keys of an app that signs** may be at any host, so they count for the host where they are, also for an app that we know, unless it's the app's own host or somebody here may be using the app. They are in the same table as the metadata, with the same bounds.
- **Not at the AppView, if the operator says so:** with `DIAMONDBACK_LOOKUPS_ACCOUNTS_ONLY=true` a `client_id`, a `jwks_uri` or the records of a permission set at its host are such that can't be fetched, unless the URL is below `/.well-known/` (`proxy::is_for_accounts`). Otherwise a stranger could name one of its methods. An app that lives at the very host of
  the AppView can't be used then. Nor is anything at the directory's host or at a relay's asked for because of an app (`clients::is_spared`), whatever port or scheme the settings have for it: we ask those for reasons of our own, and they could turn us away. One question to such a host is left for whoever owns a name in DNS: who has a permission set. If that names a `did:plc` the directory is asked for it, and if it names `did:web:` and one of these hosts, that host is asked for
  `/.well-known/did.json`. **An app that has its document or its keys at such a host** can't come in while the setting is on, and if it was let in before and signs, its refreshes are refused (400 `invalid_client_metadata`). That ends nothing: it goes on once it can be read again.
- **Nor at `googleusercontent.com`** or below it, with any setting, as the reference has it: anybody can have a file there under a name of Google's. It also refuses example.com, .org and .net, which we ask like any other: IANA has them, and there is no app.
- **A host is a name here.** Whoever has a wildcard in DNS has any number of names for one address, and only the egress proxy sees which address that is. So somebody can make us ask one address more often than that, by names that they own: 20 times in 5 minutes for each address that they come from, 160 at once. They could send those requests there themselves.
- **What the asker learns:** one text for every failure, and no difference between a name that isn't there, an address that is refused and a page that isn't JSON. More than that is said only of a document that names this URL as its `client_id`: whoever wrote it wanted to be read as an app. The time it took
  does tell something; the proxy's wall is what keeps our network out of it.
- **Before any fetch** the URL has to be what the profile allows: https, a name with a dot that somebody can own (no address, no `.local`, `.internal`, `.test`, `.onion` and the like), no port, a path that isn't `/` and doesn't end in one, no fragment, no user, at most 1,024 bytes, and as it would be written after
  parsing (no `..`, no upper case in the host).

The proof is checked before the fetch, so nobody gets one without a nonce of ours, and the limit is counted before it too.

`http://localhost?scope=..&redirect_uri=..` is a client that has no document: it stands in its own name. We take these, as the reference does in production too.

## Scopes

A request may only ask for what the client's metadata declare. `atproto` has to be there. What we don't know is dropped, as in the reference, so an app sees from the token's `scope` what it got. `openid` is refused, as there.

| Scope | Allows |
|---|---|
| `atproto` | getSession without the mail address, checkAccountStatus, listMissingBlobs, getRecommendedDidCredentials, and what is public |
| `transition:email` | the mail address in getSession |
| `transition:generic` | all of `repo`, `blob`, and `rpc` but for chat.bsky |
| `transition:chat.bsky` | `rpc` for chat.bsky |
| `repo:<collection>?action=..` | writes, by collection and create, update, delete |
| `blob:<type>` | uploads, by what `Content-Type` says |
| `rpc:<method>?aud=<service>` | what goes on to another server, and getServiceAuth. `*` for one of the two, not for both |
| `account:email\|repo\|status?action=read\|manage` | the mail address, and with `manage` to confirm it; importRepo; deactivateAccount |
| `identity:handle\|*` | updateHandle; signing PLC operations |
| `include:<permission set>?aud=<service>` | the `repo`, `rpc` and `space` that a lexicon lists, see below. The app sees them in the token's `scope` in place of the set, first of all, as at the reference |
| `space:<type>?authority=..&skey=..&collection=..&action=..&manage=..` | what is in spaces, and the spaces themselves. See "Spaces" below. No other scope reaches one, `transition:generic` neither: whoever allowed that was told nothing of spaces |

**How many.** An app may name 100 collections, types and methods at once, in however many scopes; one that names none of these counts as one. With more it hears `invalid_scope`, before there is a page. The specification speaks of "dozens or even hundreds" for a full client, and of
permission sets for that. What public apps ask for: Leaflet 9 scopes, four of them sets; Blento 5, one of which lists 13 collections; Tangled 88, a method or a collection each, which is the most that we found in their sources. The list has 8,192 bytes at most.

The syntax is that of `oauth-scopes`, also for what isn't valid (`repo:*?collection=x`, a parameter twice where there can be one, `rpc:*?aud=*`), and a refusal names the scope that is missing in the reference's spelling, since clients see it.

**Permission sets.** `include:com.example.authFull` stands for what the lexicon of that name lists, and whoever has `example.com` may change that at any time. So:

- **Where it is:** the TXT record of `_lexicon.example.com` names a DID, its document a server and a key, and there we ask `com.atproto.sync.getRecord` for the record in `com.atproto.lexicon.schema` with this name. It counts only with its proof: the commit is of that DID, signed with that key, and the tree leads from it to the record. If the signature is by
  another key we ask once more for the document, as often as for service tokens.
- **What may be in it:** collections and methods of the set's own group or below (`com.example.*`), never `*`, and no service by name: any (`aud: "*"`), or the one that the app wrote behind the set (`inheritAud`). A permission that breaks that, or has a word that we don't know, is left out, and the rest counts. Tried against the reference with 50 lists and 21 proofs
  (`tools/surface/tests/vectors/sets.mjs`). We are milder in two of them: a lexicon with a wrong part that we never read (a title that is a number) is no set there.
- **When:** at PAR, so that the app hears it at once if one can't be had (`invalid_scope`); at the page, for what the person sees and allows; and at each refresh, for a set may have changed. What it lists is in the grant's row, so no request with a token asks for anything. A grant made before the change goes on with the old list until a refresh sees the new one. As a rule that is a day and an hour later at most, since a set is looked for once a day. It is longer if the set can't be had then, and an app can see to that:
  one that refreshes from an address whose 20 questions are used up, while we don't have the set, goes on with the old names each time. The person has allowed those, so nothing more is promised.
- **A refresh has little time for that**, as nobody watches it, and an app that gives up after some seconds and asks again with the same token loses its grant. No question lasts longer than 2 seconds then (3 for the document of the DID), and after the first second it begins with no other. If somebody else is looking for the set at that moment it doesn't wait for
  them. PAR and the page do, and wait for each question as long as for all others.
- **A set that can't be had at a refresh** gives what it gave before: of what the grant had, all that names only things of the set's own group (`oauth::renew`). That goes by each set. If one stood for all, an app could name a set of its own beside somebody else's, take its own away, and keep what the other owner takes out later. Two sets under one domain
  can't be told apart in that, but they are one owner's.
- **A refresh has less time than whoever begins**: 2 seconds for each question, and none that begins after the first second. So if it gets no answer in time that is said of nobody else, and whoever begins next asks with 5 seconds of their own. After that no refresh asks for the same set for a minute, and each goes on with
  what it had. This counts only from when somebody was too slow whom the set's owner has chosen, a name server or their own. Or an app that asks and doesn't wait for the answers could keep a change from all others. That a name doesn't exist, or that nothing takes a connection there, holds for all as ever.
- **How long:** a set is looked for again after 24 hours. If it can't be had we go on with the old one for 90 days, and look again every 10 minutes. After that nobody new gets in with it. A session never ends by it, and keeps what it had. Both are what the specification asks. We keep sets in memory only: after a start a new sign-in looks them up again, and a refresh that can't find
  one changes nothing, as the grant has the list.
- **How much:** 16 sets for an app, 1,000 names in a set (the largest of Bluesky's has 78), 128 KB for the file with the proof, 5 seconds, and 32 KB for all that an app may do in the end, for we read that at each of its requests. Whom we ask counts as for metadata: 20 in 5 minutes for the address, 100 for a set's host.
- **On the page** the list is there line by line, with everything else that the app gets, and a sentence for each set: that whoever has this domain may change it, for things whose names start so. The set's own title isn't there. The specification would have it shown, but it's a stranger's text beside a password field, and could say anything.

**Spaces.** `space:com.example.forum` is about the spaces of one type, or of all with `*`. The other words, each with what it is without them:

| | | Without |
|---|---|---|
| `authority` | whose spaces: a DID, `*`, or `self`, who is the one that lets the app in | `self` |
| `skey` | the space with this key, or `*` | `*` |
| `action` | `read_self` (the account's own records there), `read` (everybody's), `create`, `update`, `delete` | all but `read_self`, which `read` includes |
| `collection` | what it may create, update and delete, or `*`. Reading doesn't go by this | those that the type's lexicon lists |
| `manage` | `create`, `update`, `delete`: the space itself, with its settings and members | none |

The grammar, the spelling and what covers what are the reference's (`crates/oauth/src/space.rt`), tried with 90 texts and with 78 scopes against 168 needs (`tools/surface/tests/vectors/spaces.mjs`).

- **While `DIAMONDBACK_SPACES` is off** there are none, so these are dropped like what we don't know, also out of a set: the page says nothing of them, no lexicon is looked up for one, and the app sees from its token's `scope` that it didn't get them.
- **`self` lets nobody in.** Once somebody has said yes, their DID stands in its place, in the grant's row and in the token. A grant that still said `self` would be good for nothing, at no method.
- **A type is a lexicon**, like a set, and lists collections. An app that names none gets those, and its token's `scope` has them. So all that is said of permission sets holds for types too: where the lexicon is, its proof, when we look, how long we go by it, and that a refresh which can't have it changes nothing. A type
  that lists none gives nothing to write, and is looked at again with each refresh. Whoever names collections, or all types, has nobody asked. What an app keeps goes by the whole permission: what it could write in somebody else's spaces, or with other actions, is no reason to have it here.
- **A set may have `space` permissions**, if the type is under the set's own group. Only the type: whose spaces they are and which collections are in there may be anything, as at the reference. So the page says of a set that it may change this too.
- **How many:** sets and types together are 16 at most that we have to look up for an app, with those types that a set names. Colibri needs 12: 5 sets, which name 7 types without their collections.
- **On the page** each kind of thing is a line of its own: to read, to write, to make spaces, to change their settings and members, to delete them. What is for all spaces of everybody is marked in each of its lines, as at the reference, where one has to tick that. To delete spaces is marked too, with what others have written there, and so is it to change or delete everything
  in all of one's own. What is for all spaces of a type, or for one's own, comes before all that is for one other account. A type is there by its name and not by its title, which is a stranger's text, and each that we looked up has a sentence that its owner may change what it lists.
- **Which app asks for a credential** of a space here, its client attestation says: `iss` and `sub` are the app, `aud` the space's host, and one of the app's own keys signed it, which are found as those of an app that signs at `par` (`oauth/attested.rt`). An app that signs nothing there may have keys for this alone,
  and one whose metadata aren't good for a sign-in may too, as at the reference: they only have to have `redirect_uris` and say where the keys are. Such an app is a `Said::Keyed` in `oauth/clients.rt` and no `Client`, so nothing but an attestation can come of it, and `par` says what is wrong. The app needn't
  be known here, as its people may live anywhere, but what the settings say of apps counts ("Which apps"), also in that nobody is asked for one that may not come. With OAuth off any app may. What can be seen in the text itself comes before the first question to anybody. Tried with 61 against the reference's verifier
  (`tools/surface/tests/vectors/attestations.mjs`). We are stricter in two of them: the document has to name the app's own URL, and that has to be https.
- **Attestations and delegation tokens are good once** (`oauth/once.rt`), for the job that brings them, however often that runs. Which ones came is forgotten with the process, so one that was made before the start (`iat`, or a minute before its end if it has none) is refused, with 5 seconds for clocks that differ. An honest client makes a new one for its next try, as the
  reference's does. One whose clock is behind by more than 5 seconds is refused for as long as it's behind, after a start. What is left: one that was made in the 5 seconds before the start, or by a clock that is ahead, can be used again within its minute. Whoever has both tokens of a request and is that quick gets a credential for one space, for ten minutes, by a key of their own.
- **An app can write somebody's DID where others write `self`**, and the page doesn't know yet who reads it. So a DID that has an account here stands there with its handle, and counts as if it were the reader's. Any other DID stands there alone. The reference looks up the handle of each. We would have to ask hosts that the app has chosen, for a name that says no more than that somebody has it.

**At each method.** `rule_of` in `oauth/access.rt` says what a method wants of an app: nothing (`Any`), a permission that is always the same (`Needs`), one that the head names (`Uploads`, `Asks`), one that depends on the rest of the request, for which the handler asks (`Handler`), or that no app gets in (`No`, with the
reference's words, 403 `Forbidden`). A method that isn't in that list takes none: whoever adds one that takes a session has to say so if it is to be otherwise, and `a_method_that_nobody_thought_of_takes_no_app` goes through all routes. If a handler that is to ask never does, job.rt answers 500 in
place of what it did.

An app is `Who::App`, and not a `Who::User` with one more `Scope`. Whatever looks for a `User`, such as what may be done with a full session only, so refuses an app without a change, and each `match` that has to decide does so under the compiler's eyes. An app is also never as much as the account's
owner where a session of an app password isn't: it neither sees nor sets the birth date, and gets no token for a protected method.

**All methods, one by one:** `tools/surface/tests/vectors/methods.md`. Nobody writes that table: `what_each_method_needs` does, by asking the server with every token until it isn't told any more that a permission is
missing (`METHODS_TABLE=FILE`), and it fails if the file says something else. What follows is why.

| Method | What an app needs |
|---|---|
| getSession, checkAccountStatus, listMissingBlobs, getRecommendedDidCredentials, `sync.get*`, listBlobs | nothing. getSession leaves `email`, `emailConfirmed` and `emailAuthFactor` out without `account:email` |
| createRecord, deleteRecord, applyWrites | `repo` for the collection and action of each write, all of them before anything is written. A list without a write makes a commit too, and needs `repo:*?action=update` |
| putRecord | create and update, whatever it turns out to be |
| uploadBlob | `blob` for the type that the app declares, not the one that we find in it |
| importRepo; deactivateAccount; confirmEmail, requestEmailConfirmation | `account:repo`, `account:status`, `account:email`, each with `?action=manage` |
| updateHandle; the three for PLC operations | `identity:handle`; `identity:*` |
| what goes on to another server, preferences, push | `rpc` for the method and the service, `did:web:..#name`, that `Atproto-Proxy` names or the settings do. getFeed needs getFeedSkeleton too. Nobody is asked anything before that, not even for a DID's document |
| com.atproto.space.*, com.atproto.memberspace.* | `space`, for the space that the request is about. Its handler asks, once it knows which one that is. Those that other servers call take no app at all, and none of them takes an app password |
| getServiceAuth | the same for `lxm` and `aud`. Without `lxm`, for `com.atproto.admin.*` and for what servers tell each other about spaces no app gets a token, whatever it may: the page doesn't say what that would mean. For createAccount it takes a scope that names it, see below. Nor for whatever takes the moderation service's word at this server, which is getPreferences today |
| app passwords, requestAccountDelete, deleteAccount, activateAccount, requestEmailUpdate, updateEmail | no app does that |

A refusal is 403 `ScopeMissingError` and names the scope in the reference's spelling: `Missing required scope "repo:app.bsky.feed.post?action=create"`. An app that asks for exactly that gets in: `what_each_method_needs` does so for every method.

**Agents by an app.** `rpc:at.hailey.cocoon.createAgent?aud=<this server's DID>` lets an app make accounts for agents (DESIGN.md, "Agent accounts"). The service has no `#name`, as it is the server itself, and this is the only method for which such an `aud` is taken: programs that know the method from cocoon ask for it like that. For all others it is no scope, as in the reference. `transition:generic`,
`rpc:*?aud=..` and permission sets don't have it, and the page has a line of its own for it.

**Moving away with an app.** Web pages that move accounts sign in at the old server with OAuth, and ask for `rpc:com.atproto.server.createAccount?aud=*` and `identity:*`. A token for createAccount proves to another server that whoever has it speaks for this DID. So:

- It takes a scope that names the method (`CREATE_ACCOUNT` in crates/oauth). `transition:generic` and `rpc:*?aud=..` say nothing of it on the page, and a permission set is left without it when it is read, since its owner may change the set after somebody has allowed it.
- The page has a line of its own for it, among those that are marked and before all others, however many methods the app names in the same scope.
- **What an app can do with that alone:** open an account elsewhere with this DID. It stays off there, as the DID's document still names this server, and nobody who follows the account sees anything of it. Its owner can have it deleted there, or go there with it.
- **With `identity:*` as well** it can ask for the mail with the code, and with the code have the operation signed that takes the account away for good. The code stays with whoever reads the mail.
- The token is for that one method and for the server that it names, for a minute or as long as the app asks, an hour at the most. It isn't bound to the app's access, as no other server could look that up. But nobody gets a new one once the access has ended, by `/account`, a new password or a takedown (`nobody_leaves_with_an_app_that_is_out`).

**While a request is under way**, somebody may end the app's access. `auth.rt` notes which row of the grant it saw (`Turn::grant`), and each batch of the request expects that row and the account's as they were (`Job::submit`). If one has changed, the handler starts again. If the
grant is gone, too old or of another epoch, the answer is 401 and nothing is written. If the app has only refreshed, or its token's hour has ended since the head of the request came, the request goes on: it began while the token was good. The file of an importRepo may come for hours. That goes on after the grant's two weeks too, and ends within two seconds once the grant is gone (`a_file_ends_with_its_app`). An app that changes the account all the
time can't keep anybody from it, since apps wait for the right of way as sessions do.

**What a token leaves behind.** An app may ask getServiceAuth for a token by which a service acts for the account, for up to an hour.

- For this very server (a service that uploads a blob here, say) the token names the grant (`grant`, the 8 bytes of its row's key in hex), and `auth.rt` looks at that row when it comes back. So it ends with the app, at once: 400 `ExpiredToken` "Token has been revoked". A refresh doesn't
  end it. A service that has several such tokens can see which are of the same app.
- For another server it is good until its time is over, up to an hour after the app's end. Nobody can take it back, and it says nothing of the app.
- What an app sends on with `atproto-proxy` carries a token of one minute.
- An app that may read a space can get a delegation token for it, which is good for a minute and once, and for that a credential from the space's host, for ten minutes. Neither says which grant it came from, so the app may go on reading for up to eleven minutes after its end.
- **What it has put up and no record names** goes with it. An app has room for uploads of its own, as each password has (DESIGN.md, "An upload that no record names"), and what a service uploads by its token counts there too. Whatever ends the grant frees that at once, as `Held::end` is
  the only way to end one by a request, and says so. If its time is over (two weeks, and more for an app that signs) the uploads count for nobody from then on, and the sweeper removes them within 5 minutes. What a record names stays, whoever put it up.

**Who pays.** An app that isn't allowed something can ask for it as often as it likes, and that must cost its person nothing. So wherever the head says what is asked for, the permission is looked at before anything is counted, as in the reference. Which records an app wants to write is in the
body, and somebody has to pay for reading that. An app that may write to no collection does so with points of its own, as many as the account has (`pay::asker`). One that may write to one uses the account's, for what it is refused too: it could use up the same with what it may.

**Whose turn it is** in a lane (DESIGN.md, "The lanes") goes by the account for whatever comes with an access token, as with a session's. At `par`, `token`, `revoke` and the page nobody is signed in: they go by the address, also where the app has a refresh token or a code, since that may be one that
has ended, and whoever has it must not take the account's turns. These read a row from the disk at the most, or hash the password on the page. Nothing of OAuth signs with a slow key, and the signatures of a proof and of an app that signs are looked at on the loop.

## DPoP

One function checks a proof, for all endpoints: `typ` is `dpop+jwt`, `alg` is ES256, `jwk` is a public P-256 key on the curve without a private part, the signature is right, `htm` is the method as sent, `htu` is our URL and the path (query and fragment are ignored),
`iat` is no more than 190 seconds old and 180 ahead, `jti` is a text of at most 256 bytes, `nonce` is one of ours, `ath` is the token's digest where there is a token and absent where there is none, and it wasn't used before.

**Nonces** are `HMAC(key, minute)`, with a key that each process draws. Those of the last, this and the next minute are good, and the next one is given out: so between 1 and 3 minutes, and at most 5 is what the profile allows. Since the key goes with the process, no
proof from before a restart is good after it, though the memory of used ones is gone. The nonce, not `iat`, is what says that a proof is new, so a client's wrong clock does no harm within 3 minutes. That is the reference's reckoning too.
**The signature** is most of what a request with a proof costs, and an app signs each of its requests with one key for as long as somebody is signed in. So a key that has signed three gets a table of its multiples, as the program has one of the base point
(`often.rt`, `curve::PreparedKey`), and from then on a check takes a third of the work: no more doublings but four. To make the table takes a little more than one check, so a stranger who comes with a new key each three requests makes us work a third more than before.
The minutes go by the time that passes, and not by the clock (DESIGN.md, "Which clock"). So no nonce is good again because somebody has set the clock back, and no app needs another one for that.
What was used is forgotten with the minute of its nonce. Which minute that is goes by the latest look that anybody here has had, since another request may look, forget a minute and be done while this one still checks a signature. Whose minute is forgotten hears `use_dpop_nonce`.

**Order**, so that a stranger costs little: a request with a token has the token's MAC checked first, then the grant's row, then whether the proof's key is the token's, then the nonce, and only then the signature (one P-256 verification, on the loop, as for service tokens). At
`par` and `token` the limit for the address comes first. Then the job runs, maybe several times, but the proof is checked and remembered once: it goes into `Facts`.

**Before the body.** A proof is good for two or three minutes, and a file over a thin line takes longer. So if an app's request has a body that is still to come, all that counts only now is looked at when the head is here, as in the reference: the token's time, whether it is its grant's newest, and the
proof, which is used up with that (`Pds::greet`, `access::greet`). The request counts for its address then and not when its body is here, or whoever has a good token could have us check and remember proofs without an end, by heads alone. Whoever doesn't get in hears it at once. The thumbprint of the proof's key goes along with the head (`Head::note`), and the job begins with it in `Facts`. What
may have ended meanwhile is looked at again as at every run: the grant, the account, and the permissions.

- Without that word the job looks at everything itself, at the time when the body is here. It enters the proof in the same table, so a proof that was looked at before is refused as used. A missing word is never taken for a proof that passed (`without_the_word_the_job_looks_itself`).
- A proof is used up with the head, also if nobody answers the request afterwards: the app leaves, its body doesn't come, or there is no memory for it. An app can't tell, and needs a new proof for each try anyway.
- Many clients look for an answer only when they have sent all, so a refused app has as long for its body as one that gets in (`Admit::Refuse`): 300 s and a second for each 16 KiB that it has announced, and 5 s after what came last. Otherwise its connection would break after 30 s, and
  whoever hears nothing but that never gets the nonce for the next try. That isn't rare: a client may forget a nonce after a minute, and then the first file after a pause is refused once. A body in chunks doesn't say how long it is, so it has only the 30 s (`refused_bodies` in tools/net/attack/limits.rs, and `library.py --slow`).
- An event loop doesn't wait for the disk. If the grant isn't in memory, only the proof is looked at, and its key and whether the token is the newest are compared when the body is here. So then, and only then, an app that refreshes while its body comes is refused.
- What is read as it comes needs none of this, as its job begins with the head: an import that is too long for memory or doesn't say how long it is, and more than 64 KiB for another server. Nor does a request without a body.

A failure is 401 `invalid_token` or `invalid_dpop_proof` with `WWW-Authenticate: DPoP`, and `use_dpop_nonce` with a new nonce: 400 at the authorization server and 401 at a method (RFC 9449, 8 and 9).

## Clients that sign

An app with a server can have a key of its own beside the one of each sign-in, and show with it who it is (`private_key_jwt`, RFC 7523). What it gets lasts longer for that, and nobody else gets anything in its name.

- **What it signs** (`crates/oauth/src/signer.rt`): a JWT with ES256, whose `iss` and `sub` are the app and whose `aud` is our issuer, alone or among others. `iat` is at most a minute ago. `exp` and `nbf` needn't be there, and count if they are. Its clock may be wrong by half a
  minute. `jti` has 256 bytes at most, and is good once. The signature is checked after all that costs less.
  After a restart of ours one that was used before is good once more, within its minute and a half and with a new proof. That gives nobody anything: whoever has it needs the key of the app's proofs too.
- **Its keys** are in its metadata (`jwks`) or at a URL that those name (`jwks_uri`), a hundred at most. A key counts if it is a public one for ES256 with a `kid`, and doesn't say that it's for something else. The assertion names its `kid`; if two have the same, neither counts.
  We go by a list for 10 minutes. An app that signs with a key that we don't know has us look again at once, so it may use a new key as soon as it's there. That holds for the URL that we know: an app that moves its `jwks_uri` together with a new key waits for up to ten minutes, until we look at its metadata again.
- **Where:** `par`, and `token` for all that was asked for so. The DPoP proof is checked first, so an app whose proof lacks our nonce may send the same assertion again. Its key can't be the one of the proof.
  `revoke` wants no signature: it takes the token and the key of its proofs, and whoever has stolen both can only end what they stole.
- **A code and a grant are for the key that signed the request**, by its thumbprint. Another key of the same app leaves the code as good as it was, and ends a grant, as at the reference. So does an app that signs no more. What an app got before it began to sign goes on without, for the rest of its 2 weeks.
- **A key that the app took out of its list refreshes nothing, and ends nothing.** An app takes back a stolen key so, and whoever has that gets no new token from then on: after 10 minutes at most, or as soon as the app itself signs with its new one. But the grants stay, since that request comes from the thief or from an
  app that made a mistake, and doesn't say which. If a list that is empty or wrong for an hour ended them, one slip in an app's setup would sign out all of its people. An app that wants them gone revokes them, or refreshes them with the new key. That its metadata or keys can't be fetched ends nothing either.

## Threats

For each the answer, and the test that is to fail if it is taken out. The tests are in `tools/surface/tests/src/oauth/` and beside the code, with stand-ins for the store, HTTP and other servers. `tools/oauth/mutants.py` plants one mistake at a time and shows which test notices. `tools/oauth/library.py` and `browser.py` run the program with its real store: the first signs in with the reference's client library, the second shows the page to a real browser, and to a site that would like to have it.

| Threat | Answer | Test |
|---|---|---|
| **Somebody takes the name of an app that signs** | nothing at `par` or `token` without its signature, which is for this server, for a minute and a half, and once | `who_does_not_sign_gets_nothing`, `assertions_as_the_reference_sees_them` (its word on 91), `an_assertion_counts_once`, `until_when_an_assertion_counts` |
| **A stolen key of an app** | the app takes it out of its list. Nothing that was asked for with another of its keys can be had with this one | `a_removed_key_refreshes_nothing`, `a_code_is_for_the_key_that_asked_for_it`, `a_refresh_by_another_of_its_keys_ends_the_grant`, `lists_as_the_reference_sees_them` |
| **The keys of a stranger's app at somebody else's host** | they count for that host, whoever asks | `whose_host_is_asked_for_keys`, `a_new_key_is_looked_for`, `keys_before_their_time` |
| **A crowd**: all who use an app come at once when we start again, or when it has a new key, from its server's one address | one asks and the others wait for that answer, which counts once | `a_crowd_asks_once`, `a_crowd_looks_once_for_a_new_key`, `a_crowd_without_an_answer`, `a_crowd_from_one_address_leaves_room`, `a_crowd_waits_for_a_set`, `nobody_waits_for_who_waits`, `who_waits_for_whom` |
| **Mix-up**: an app sends our code to another server | `iss` in every redirect, errors too, and the metadata say so (RFC 9207) | `each_redirect_names_us` |
| **Code injection**: a stolen code is put into the attacker's own session with the app | S256 challenge, always; the code is bound to the key of the PAR's proof, the client and the redirect URI, which are in its row | `a_person_says_yes` (the row), `a_code_needs_its_verifier`, `.._its_key`, `.._its_client`, `.._its_redirect`, `a_challenge_counts_once` |
| **Replay of a code** | the exchange replaces the row, and expects it as it was, so of two at once one wins. A second use within a day ends the grant that the first one made | `a_code_works_once`, `two_exchanges_at_once`, `one_challenge_twice_at_once`, `a_replayed_code_ends_its_grant` |
| **A used code that comes back to life**, since the same person gets the same code for the same request | the row stays longer than the request can be answered, and no "Allow" writes over it | `a_used_code_never_comes_back`, `old_rows_are_swept` |
| **Somebody who has seen a request ends the session that came of it** | only the whole code counts, for the first use as for the second, and half of it takes our key | `each_byte_of_a_codes_mac_counts`, `a_replayed_code_ends_its_grant` |
| **An app that begins requests and never ends them**, with a proof each, to keep our loop busy and to fill the table of used proofs | each counts for its address before its proof is looked at or with that, and nobody looks once an address is over its limit. getRepo too, which has a limit of its own for crawlers: that one counts only once we know who asks | `heads_count_without_their_bodies`, `refusals_count_too`, `a_repository_for_an_app_counts_like_all_else`. One that has counted isn't refused for others that came later: `others_that_come_meanwhile_take_nothing_from_it` |
| **Replay of a proof** | nonce, `jti`, method, URL, digest of the token. It is checked before the code or the refresh token is, so neither is lost to a proof that is only late | `a_proof_works_once`, one for each member, `a_proof_comes_first`; at a method `a_proof_is_for_one_request`, `a_request_that_takes_several_runs`, at a minute's end `what_was_forgotten_is_too_old_for_everybody`, and with a body that comes later `a_proof_counts_for_one_of_two_heads`, `without_the_word_the_job_looks_itself` |
| **Replay of a refresh token** | one whose count is old ends the grant, access token included. Whoever stole it and whoever had it both have to start again | `an_old_refresh_token_ends_its_grant`, `two_refreshes_at_once` |
| **A stolen access token without its key** | the thumbprint in the row. As `Bearer` it is refused too | `another_keys_proof`, `as_a_bearer_token` |
| **An access token after its end** | its own time, and its row: the grant is there, not too old, of this epoch, and this is its last token. If it ends while a request is under way, nothing more is written, also not what was still to come | `how_long_a_token_lasts`, `what_ends_while_the_body_comes`, `the_token_before_the_last_refresh`, `a_grant_that_is_over_ends_its_token`, `what_ends_all_apps`, `nothing_is_written_once_an_app_is_out`, `a_request_that_outlives_its_token` |
| **An app does more than it was allowed** | the table under "At each method"; what isn't in it is refused, and a handler that forgets to ask gives nothing | `needs_as_the_reference_sees_them` (the reference's word on 35 scopes and 57 needs), `what_each_method_needs`, `a_method_that_nobody_thought_of_takes_no_app`, `a_handler_that_forgets_to_ask_gives_nothing`, `an_app_writes_what_it_may`, `an_app_uploads_what_it_may`, `an_app_asks_whom_it_may`, `an_app_acts_for_one_account` |
| **An app from before there were spaces gets into one**, by `transition:generic` or by anything else that isn't `space:` | no other scope allows anything there, and an app that may do everything in spaces may do nothing with what is public | `nothing_from_before_spaces_reaches_one`, `needs_in_spaces_as_the_reference_sees_them` (the reference's word on 78 scopes and 168 needs), `who_gets_into_no_space`. Nor does it get a token with which it could tell another server something of a space in the account's name: `nobody_speaks_of_spaces_in_the_accounts_name` |
| **A grant whose `self` nobody has replaced** is taken for the account's, or for everybody's | it is for nobody. The DID stands there when the token is made, and at each refresh | `self_lets_nobody_in`, `who_gets_into_no_space`, `an_app_gets_into_spaces`, `a_type_that_changes` |
| **An app in other spaces than it was allowed** | type, authority, key, action and collection all have to fit, and a grant is one account's | `an_app_acts_in_the_spaces_that_it_was_allowed`, `what_each_method_needs` |
| **A type of spaces, or a set, that changes after consent** | the page says of each that it may. A set stays with types of its own group. What can't be had gives what it gave, and never what another permission had | `an_app_gets_what_the_reference_gives`, `a_type_that_changes`, `what_a_refresh_keeps_of_a_type`, `what_a_refresh_keeps_of_a_set_with_spaces`, `a_set_with_spaces` |
| **The page makes little of an app that wants much in spaces**, or names the reader's DID as if it were somebody else's | what is for all spaces is marked, as at the reference, and a DID that lives here stands there with its handle | `the_page_warns_as_much_as_the_references`, `powers_in_spaces_in_words`, `whose_spaces_the_page_says_they_are` |
| **An app that says it is another one**, to a space that lets in some apps only | the attestation is signed with a key of that very app, for this host, and good once | `attestations_as_the_reference_sees_them` (its word on 55), `an_attestation_counts_once`, `an_attestation_from_before_the_start`, `an_app_with_a_new_key` |
| **Attestations as a way to have us ask others**, or to fill our memory | the bounds of metadata, and nobody is asked for one that is wrong by its text. Those that last long have little room of their own | `what_is_wrong_at_once_has_us_ask_nobody`, `an_app_that_may_not_come`, `what_goes_wrong_here_uses_nothing_up`, `long_ones_leave_room_for_the_usual` |
| **An app makes itself something that outlives it**: a password, a token for all methods, an account elsewhere | no app gets the first two, and the third only by a scope that names createAccount, which the page says first ("Moving away with an app"). What else it gets is under "What a token leaves behind" | `what_each_method_needs`, `tokens_for_other_servers`, `a_service_token_ends_with_its_app` |
| **An app of the moderation service's account makes itself a moderator** of this server, if that account is here | no token for a method that takes that service's word, neither from getServiceAuth nor by `atproto-proxy`. App passwords neither | `an_app_is_no_moderator`, `an_app_password_is_no_moderator` |
| **An app that keeps the owner out** by changing the account without a pause | apps wait for the right of way, as sessions do | `an_app_that_changes_the_account_all_the_time` |
| **An app that uses up what its person may write or do in an hour**, with requests that it isn't allowed | "Who pays" above | `what_an_app_may_not_costs_its_person_nothing` (every method of the table, with the limits on), `an_app_that_may_write_nothing_pays_by_itself` |
| **An app that uses up the room for uploads** | room of its own, and all programs of an account have twice as much together. Whatever ends the app frees it | `each_app_has_room_of_its_own`, `whatever_ends_an_app_takes_its_uploads_along`, `an_app_that_signs_keeps_its_uploads` |
| **A stolen refresh token without its key** | refused, and the grant ends: the token has leaked. As the reference | `a_refresh_with_another_key_ends_the_grant`, `a_refresh_by_another_app_ends_the_grant` |
| **A stolen key and token** | nothing at our end tells them from the app. It ends with the grant: 2 weeks, revoke, a new password | `a_new_password_ends_grants`, `a_takedown_ends_grants`, `a_takedown_at_the_same_moment`, `how_long_a_grant_lasts`, `an_app_gives_them_back`, `what_ends_all_apps` |
| **A token of ours for another use** | each kind has its own key, and says in what is signed what it is | `refresh_tokens_that_are_not` |
| **Somebody else gives back an app's token** | that takes the app's key, and whoever hasn't it reads the same 200 | `nobody_else_ends_them` |
| **An account that writes without an end**, from however many addresses | limits by account for what a person allows and what apps refresh, 200 grants, and rows that go | `how_many_apps_a_day`, `how_often_an_app_may_refresh`, `how_many_grants_there_may_be`, `how_long_an_app_is_known` |
| **An app that the operator doesn't want**, not on the list or refused | "Which apps": nothing is asked for because of it, and what it has from before is good for nothing | `no_app_but_the_named_ones`, `any_app_but_the_refused_ones`, `an_app_that_is_taken_off_the_list`, `the_head_of_an_upload_by_such_an_app`, `what_is_seen_and_ended_of_such_an_app`, `such_an_app_can_still_be_ended`, and `only_the_apps_that_are_named` for the setting |
| **An app that lies about its redirect URI** | compared as text with the metadata's at PAR. Loopback addresses with any port, and only for native clients. A scheme of its own has to be the client's host reversed. https of a native client has to be on the client's origin | `redirect_uris` (the reference's word on 124 pairs) |
| **Open redirect** | we redirect only to what is under our MAC, and it gets there only from the metadata. Everything that fails before is a page of ours | `no_redirect_without_a_request` |
| **An app that uses us to send people to its own address** | a page of ours comes first, and it says where the browser goes. Only `prompt=none` has no page, and only an app that signs gets a request with it. It can be used for that: the address is one that the app's metadata name, and we say no more there than `login_required` | `no_redirect_without_a_request`, `a_question_without_a_person` |
| **A forged or changed request** | MAC, compared in constant time; the `client_id` in the URL is the one in the request | `a_changed_request`, for each byte; `no_two_requests_are_the_same_text`; `a_request_uri_that_we_did_not_make` |
| **CSRF on "allow"** | it needs the password. And `Origin` has to be ours, or `Sec-Fetch-Site: same-origin` if there is none; with neither it is refused. So a page elsewhere can't sign somebody in to an attacker's account either | `a_form_from_elsewhere` |
| **CSRF on "deny"** | it needs no password, so the rule for `Origin` is all there is. It comes before we look at which button it was | `a_denial_from_elsewhere` |
| **Clickjacking** | `frame-ancestors 'none'` and `X-Frame-Options`; `Sec-Fetch-Dest`; and a password can't be clicked | `the_pages_headers`, `a_page_in_a_page` |
| **Text of the app's in the page** | escaped by the only function that writes text; no script by CSP | `the_page_escapes`, `text_in_a_page`, `powers_in_words` |
| **A long list that hides the worst line** | sorted by how far a permission goes, wherever the app put it, and what can cost the account or all that is in it is marked. One line for all that is alike, and 100 names at most | `what_matters_most_is_at_the_top`, `powers_in_words`, `how_much_an_app_may_ask_for`; that a real app's list gets through: `an_app_with_a_long_list`, `a_long_request` |
| **An app that calls itself another one** | its name, logo and links aren't shown, only where its metadata are and where the browser goes | `who_the_page_says_the_app_is` |
| **Somebody else at the same computer** | nobody is ever signed in: each request asks for the password, and `prompt=none` hears `login_required` | `nobody_is_signed_in_already` |
| **A request that is answered twice** | the row is written once, by whoever is first. The same person gets the same code again, and anybody else a refusal | `whoever_presses_twice`, `whoever_presses_twice_with_a_code`, `two_answers_at_once` |
| **The page as an oracle for accounts** | one text, one slow hash and 350 ms for every failure, as createSession. A `login_hint` that isn't an account here changes nothing. "Account was taken down", "App passwords are not allowed" and the question for a code need the right password | `failures_look_alike` (bytes, and the hashes counted) |
| **Guessing passwords here to go around createSession's limits** | the same counters, not others of the same size: `Limit::SignIn` counts by client and identifier for all routes together, once for each request. And the same scrypt lane, with the same places for networks where somebody has signed in before (DESIGN.md). The account that is counted is the one whose password is looked at | `guesses_count_with_create_session`, `another_account_than_the_app_asked_for` |
| **OAuth as a way around the second factor**, or 10 more guesses at a code | one function for both, one purpose, and the tries belong to the code. It is used up in the batch that uses it, so it is good for one sign-in of either kind. An app password can't let an app in | `who_cannot_let_an_app_in`, `the_page_wants_the_code_too`, `wrong_codes_count_with_create_session`, `a_code_is_spent_for_both` |
| **OAuth as a way around a YubiKey** | the same function, and what makes a grant takes the pass that only `factor::decide` gives out. The first key ends all grants, and all requests that wait for their app | `an_app_needs_a_touch_too`, `the_first_key_ends_what_the_password_began` |
| **Somebody who gets at the page for the keys** | the password and a touch, or a ticket from the page of whoever had both, for 10 minutes. The two lists don't take each other's tickets | `only_our_own_page_and_only_its_owner`, `an_app_password_opens_no_page` |
| **An app that changes after consent** | what was allowed is in the grant, never read again from the metadata. A redirect URI that is taken out is refused at the next PAR. A key that is taken out refreshes nothing | `a_code_needs_its_redirect`, `more_scopes_in_the_metadata_add_none`, `a_removed_key_refreshes_nothing`, `an_app_that_signs_no_more_or_only_now` |
| **A permission set that changes after consent** | only within its own group, never to another domain's collections, `*`, an account or an identity. The page says that before anybody allows it. It counts from the refresh on that finds it, a day and an hour later as a rule | `what_a_set_lists_as_the_reference_sees_it`, `an_app_gets_what_its_set_lists`, `a_set_that_changes`, `a_set_that_changes_after_the_consent`, `what_a_refresh_keeps`, `an_app_keeps_nothing_by_a_set_of_its_own` |
| **Somebody's slow server ends an app's grant**, as the app doesn't wait so long for its refresh | a refresh has 3 seconds for all of its sets | `a_refresh_has_little_time_for_sets`, `a_refresh_waits_for_nobody`, `a_refresh_that_is_short_of_time`, `a_refresh_that_finds_out_nothing` |
| **Somebody who writes another's permission set** | DNS says whose it is, and their key has signed it. A server that lies about a record has no signature for it | `proofs_as_the_reference_sees_them`, `a_set_that_nobody_has`, `a_new_key_of_whoever_has_the_set` |
| **Somebody who gets at the list of apps** | it takes the password, or a ticket from the page of whoever had it, for 10 minutes. With one they can end the account's apps, and nothing else | `who_cannot_see_the_list`, `the_list_wants_the_code_too`, `what_a_ticket_is_good_for`, `a_new_password_ends_the_ticket`, `how_often_somebody_may_try`, `how_often_a_button_ends_nothing`, `what_somebody_else_has_allowed` |
| **A page elsewhere that ends somebody's apps** | needs the ticket, and `Origin` has to be ours | `a_list_from_elsewhere`, `the_lists_headers` |
| **An app that goes on while it is ended** | the end is written over whatever is there at that moment. One that hasn't come yet is on the list too | `an_app_that_goes_on_meanwhile`, `somebody_ends_an_app`, `an_app_that_has_not_come_yet`, `an_app_that_comes_meanwhile`, `who_may_still_come` |
| **Sets as a way to have us ask others** | the bounds of metadata, together with it, 16 sets for an app, and no port of the document's choice | `how_often_we_ask_for_sets`, `sets_count_with_all_that_strangers_ask`, `how_many_sets_an_app_may_name`, `how_much_a_set_lists`, `how_much_the_sets_may_come_to` |
| **A set that is gone** | whoever is signed in stays, with what they had | `a_set_that_is_gone_ends_nothing`, `a_set_that_goes_while_somebody_reads`, `how_long_a_set_lasts` |
| **A key of somebody else's as `jwk`** | the proof has to be signed with it; private parts (`d`) and `alg: none` or HS256 are refused; the point has to be on the curve | vectors in `crates/oauth` |
| **Clocks** | the server's own decides all ends. An app's `iat` may be 3 minutes off; its nonce carries the time. Ours may be set back or forwards | `proofs_as_the_reference_sees_them`, `nonces_have_three_minutes`, `a_nonce_goes_by_the_time_that_passes`, `a_clock_that_is_set_back`, `a_clock_that_is_wrong_for_a_moment` |
| **An app that somebody here has let in, whose owner has us ask a host of their choice** | a bound of its own for its sets, and one for its document and keys, that no other app feels. The log names it, so that the operator can refuse it | `an_app_that_is_used_has_a_bound_of_its_own`, `how_often_we_ask_for_an_app_that_is_used`, `strangers_push_out_nothing_that_is_used`, `what_nobody_could_be_asked_counts_for_no_app`, `what_one_app_has_us_ask`, `how_many_apps_one_line_names` |
| **Strangers who ask much** | nothing stored, limits by address (/64) before proof and fetch, for each host and for all together, bounded memory | `par_stores_nothing`, `no_fetch_without_a_proof`, `fetch_limits`, `a_ceiling_for_all_strangers`, `a_flood_locks_nobody_out`, `one_address_has_a_share`, `how_often_an_app_may_ask`, `strangers_cannot_fill_it`, `it_never_takes_more_than_there_is_room_for` |
| **The answer to a refresh gets lost** | the app has only its old token, and using it ends the grant. As the reference. The person signs in again. What goes wrong here (503) or is too often (429) ends nothing, nor does it that the app's keys can't be fetched. Each has another name than `invalid_grant`, by which apps know the end | `our_own_failures_end_nothing`, `how_often_an_app_may_refresh`, `metadata_that_are_gone_end_nothing` |

**Not answered**, and a difference for docs/SURFACE.md: somebody who sees the authorize URL within 5 minutes can open it in another browser and sign in **to an account of their own**; if they then get the person to open the app's callback, the person uses the app as them. The reference binds a request to the
first browser with a cookie, which stops that if the person was first. `state` doesn't help if the URL was seen, since ours can be read in it. Only one of the two gets a code, since a request can be allowed once.

`tools/oauth/touches.py` does with the checks for YubiKeys what `mutants.py` does with the others: 64 mistakes, one at a time, and a test has noticed each.

`tools/oauth/mutants.py` plants mistakes into these checks, one at a time, and a test had noticed each when all of them ran last. Since then the code has changed at 41 of the 969, so that those no longer find their place. The program says which,
and they have to be written anew before anybody can say the same of the code as it is now. It works on copies
only. Some of them go into the import's code (`job.rt` and `pay.rt` serve all requests, imports too) or are about an import, and a server with one of those could write half of a repository: such a build may never see real data.

## Limits

| | |
|---|---|
| any request here | the 3,000 in 5 minutes that every address has |
| `par` | 50 in 5 minutes for an app and address, if the app doesn't sign; 3,000 for one that signs, wherever it asks from, as its server asks for all of its people. As the reference |
| `GET authorize` | 50 in 5 minutes for an address |
| `POST authorize` | as createSession, in the same counters: 30 in 5 minutes and 300 a day for address and identifier. Wrong codes: 10 for each that was mailed, shared too |
| `/account` | `POST` as `POST authorize`, in the same counters. It has points of its own for what it writes: the network that a right password came from. To end apps: 300 in 5 minutes for an address, and each end counts as one by `revoke`. A button that ends nothing any more has the whole list read again, which takes some 6 ms for the longest: 200 of those in 5 minutes for an account, wherever they come from |
| "Allow" | also 100 requests a day for a password of an account, since each writes a row. The same answer once more writes none |
| `token`, `revoke` | whoever has no code or token gets a refusal after one MAC and one read. Tokens: 100 an hour and 1,600 a day for a grant, and three times as many for all grants of an account, each of which writes a page of 4 KB. An app needs one an hour, and 200 of them 4,800 a day. More is a 429 that ends nothing. The first tokens of a grant count for the password that let it in. Each end of a grant counts for the account, 400 a day, which are more than there can be. All of these begin anew with a new password, and go by the account, as whoever has an account can come from 65,536 addresses. pay.rt has them, and DESIGN.md the reasons ("What an account writes") |

## Differences from the reference

For `conformance/allow.yaml`, each with its reason:

- A PAR without a proof is refused. A client's first one usually has a proof without a nonce. It gets 400 `use_dpop_nonce` and a nonce, and has to get through with its second try: tested with the reference's own client library against a local server.
- An authorization request isn't bound to the browser that opened it first.
- `/oauth/revoke` without a proof is 401 `invalid_dpop_proof`, and ends nothing for an app or a key that the token isn't of. The answer is 200 `{}` for the latter, as for any token.
- A code that came with a wrong verifier, key, app or redirect URI is still good for whoever has them right, so nobody else can use it up.
- A code that comes a second time ends the first one's grant within a day. The row of the request is gone after that.
- A new password ends all grants, as a takedown does.
- `dpop_signing_alg_values_supported` and `token_endpoint_auth_signing_alg_values_supported` are `["ES256"]`. Every client has to have ES256 by the profile. No other key will do, neither RSA nor one on another curve.
- `response_modes_supported` has no `form_post`, which needs a script or a second click.
- An app that signs: a clock half a minute wrong is allowed. `jti` is a text of 1 to 256 bytes. An assertion that comes a second time is `invalid_client` and not `invalid_grant`, by which an app would think that the person is signed out. Its list of keys may be `application/jwk-set+json` and has to be answered with
  200; it has no port in its URL and 100 keys at most, and one that says `revoked` doesn't count. A key of the app's that also signs its proofs is refused, as the profile wants it. A key that was taken out of the list ends nothing. `revoke` takes no signature. And whether an app signs is asked by what it did when it
  began, so one that began without goes on without.
- An app may name 100 collections, types and methods, and its list of scopes has 8,192 bytes at most.
- An app may name 16 permission sets, one may list 1,000 names, and what comes of all has 32 KB at most, or the app hears `invalid_scope`. Each grant has its list, and after a start sets are looked up again. The titles of sets aren't on our page, and a server on a port of its own isn't asked.
- The 16 sets are together with the types of spaces that have to be looked up, and an app hears at PAR if a type can't be had. At the reference that shows when the person comes.
- The page has the DID of whoever has a space, and the handle only of those who live here. A type of spaces is there by its name, and not by its title.
- A permission for the spaces of `self` is for nobody's until the DID stands there, also for a request that would say `self` itself. No method does.
- A client attestation needs a document that names its own URL, at https. One that was made before the start of our process is refused, and so is a delegation token.
- No app gets a token of getServiceAuth without `lxm`, for `com.atproto.admin.*` or for `com.atproto.space.*`, `memberspace.*` and `managedspace.*`: 400 `InvalidRequest` "insufficient access to request a service auth token for ..", whatever its scope. For createAccount it gets one only by a scope that has its name, and not by `transition:generic`.
- Nor does an app get one for getPreferences at this server, which takes the moderation service's word. That holds for app passwords too.
- What an app has put up and no record names goes when the app ends ("What a token leaves behind"), so `importedBlobs` of checkAccountStatus gets smaller then.
- A token of getServiceAuth for this server that an app asked for has one more claim, `grant`, and ends with the app.
- applyWrites with an empty list needs `repo:*?action=update`.
- An app that deactivates an account ends nothing else, and nor does a session that does so.
- The case of letters in a type counts nowhere: `blob:image/png` is enough for `IMAGE/PNG`.
- An app's name has no port, by the profile, and is no more than 1,024 bytes. Nor may it be one that nobody can own (`https://app.internal/..`).
- An app has at most 100 redirect URIs, none with a fragment (RFC 6749, 3.1.2). https ones of a native app are on its own origin, by the profile. A scheme of its own is the host reversed and one slash (`zz.app:/cb`, and not `zz.app:cb`). Of loopback addresses only `127.0.0.1` and `[::1]` count, not other spellings.
- A `dpop_jkt` that isn't the proof's key is `invalid_request`, as other parameters that don't fit. `display` and `ui_locales` aren't looked at.
- No request objects (`request_parameter_supported: false`) and no `create` among the prompts. `none` is listed: it always has the answer that the reference gives when nobody is signed in, `login_required`.

**The profile asks for access tokens of less than 30 minutes** "in all situations". Ours live 60, as the reference's: one constant. A short life is for servers that can't end a token, and we look at its row at each request. What it costs is more refreshes, and each of those is a chance to lose the answer, and the
grant with it.

`Cross-Origin-Opener-Policy: same-origin` cuts a popup off from the page that opened it. The reference has the same, and its browser client hears from the popup by BroadcastChannel.

The harness plays the browser for each server in its own way: the reference's API, and cocoon's two forms. Ours takes one form with the password in it, so `tools/rig/conform.py` adds the two fields in its copy, where it already changes how tokens are forged.

## Code

**`crates/oauth`**: what needs no server. JWKs and thumbprints (RFC 7638), proofs, nonces, scopes, client metadata, redirect URIs, forms, the request's MAC'd form, HTML. Pure functions of bytes and a clock, so they can be tested with vectors and compiled alone. `crates/server/src/oauth/` has the
handlers, the caches and the rows.

**`crates/token`** reads a JWT that any P-256 key signed, without the rules for service tokens: `parse_signed(token) -> Signed`, with `header()`, `claims()` and `verify(&PublicKey)`, which takes 64 bytes and nothing else.

**`crates/curve`**: `PublicKey::from_sec1` takes `04 x y` and refuses points off the curve. `verify_malleable` takes a high S, which JOSE allows and WebCrypto makes, and the DER that it also takes is kept out by the length. That a signature has two forms does no harm: what is
remembered is `jti` and key, never the text.

**Not needed at all:** RSA, EdDSA, P-384, P-521, encryption, and a signing key of ours.

## On a public server

With OAuth on and no list of apps, any app may come, as with the reference PDS. Whoever wants a list can have one. Off is what a server does if nobody says anything.

### Whom our server asks then

A `client_id` is a URL, and whoever finds our server may name one, without an account. We ask that host from the home's address, so its owner sees that address. For one app that can be:

- its `client_id`, always: `GET https://HOST/PATH`;
- its `jwks_uri`, if its document names one and it signs a request, or attests to a space here who it is;
- for a permission set `com.example.authFull`, or a type of spaces `com.example.forum`: `TXT _lexicon.example.com`; for the DID that is there, the directory, or `GET https://HOST/.well-known/did.json` for a did:web; and `GET https://PDS/xrpc/com.atproto.sync.getRecord` at the server that the DID's document names.

So **the egress proxy has to let out `GET` to any public host at port 443 and the TXT records below `_lexicon.`**, and no other method for this. That is the price: whoever takes over the process can send out all that it has, in the URLs of such requests. With a list of apps the rules can be one for each address, and then they hold that in too. The rules alone would be no list, though: `http://localhost?..` has no document, so the
proxy never sees it, a rule stands for its address with any query, and an app that doesn't sign isn't asked for its document when it refreshes.

With `DIAMONDBACK_SPACES` on, an app's document and its keys are asked for because of a client attestation too, also with OAuth off. If the proxy doesn't let that out, the app hears that they can't be resolved, and a space that lets in some apps only lets in none.

### The bounds of such a request

| | |
|---|---|
| A redirect | is an answer that isn't 200, so nobody follows it |
| Size | 64 KB for a document and for keys, 128 KB for a set's record with its proof |
| Time | 5 seconds; 2 for a question at a refresh, and 3 for all of its sets |
| Where | https, no port, no address in place of a name, none that nobody can own, not googleusercontent.com |
| Private addresses | the egress proxy and the fence around it |

Ours asks 20 times in 5 minutes for an address, 100 for a host and 600 for all, 160 at once; for an app that somebody here uses 30 sets and 20 documents or keys go before the 100 and the 600 count.

### What is refused, and by whom

| | |
|---|---|
| The server, before any request | what isn't https, a port, a user, an address in place of a name, names without a dot or that nobody can own, more than the bounds above, and an app that isn't let in |
| The server, with `DIAMONDBACK_LOOKUPS_ACCOUNTS_ONLY=true` | an app, its keys or the records of a permission set at the host of the AppView, the directory or a relay. With `CONNECTED=yes` the proxy lets a `GET` to the directory through, as the server needs it, and a relay or the directory may block an address that asks too much |
| The proxy | every name of which one address is private, loopback, link-local, a tailnet's or the like. It asks DNS once and connects to the address that it has looked at. A certificate that isn't right for the name. An answer over 64 KB or after 5 seconds, or whatever the server asked for |
| The proxy, and it has to | **port 443 of the home's own public address**, if its router answers there from inside. It wants a right certificate for the name that the stranger chose, so nothing is read, but the time until the refusal may tell whether somebody answers. A handle can do the same, where strangers' handles are looked up |
| The fence around it (`fence-egress.nft`) | every port but 443, all IPv6, and private addresses once more. So an app that has only IPv6 can't be used |

### What an operator has to switch on

- `DIAMONDBACK_OAUTH=true`, by the setting of `deploy/` that gives the proxy its rules too.
- `DIAMONDBACK_RATE_LIMITS=true` and `DIAMONDBACK_CLIENT_HEADER`. `deploy/` has both. Without the first only the limits on fetches are left, and without the second all visitors are one, and share 50 requests to `par` in 5 minutes.
- `DIAMONDBACK_LOOKUPS_ACCOUNTS_ONLY=true`, or strangers can have the directory, the relays and the AppView asked from the home's address, at any path.
- With a named tunnel: the WAF rule that skips `/xrpc/` has to skip `/oauth/`, `/account` and `/.well-known/` as well, as it is apps' servers and scripts that come to `par`, `token` and `revoke`, and they can't answer a challenge. The zone's other settings are in PUBLIC.md, section 7. Our pages say `no-transform`, so mail addresses in them stay as they are.
- The hostname stays: apps know a server by it, and all of them begin anew under another one.
- Nothing for mail: an account with the second factor needs one for its code, as createSession does. On a server without a way out for mail nobody can turn that on.

### What has to run before

On the build that is to be served, and with the setting on:

- `deploy/check-all`, with lines that have OAuth on: signing in with a browser through `deploy/edge` and cloudflared, a refused app, and no code, token, `request_uri` or address of a visitor in any log. Line 16, the filter of system calls, with the scenarios of OAuth in it. Lines 12 and 13 as they are.
- An hour of `tools/rig/crash.py`, whose clients let apps in, end them and replay their tokens, and `guests.py` and `upgrade.py`: grants through an update and through its way back.
- `tools/rig/rows.py --oauth`: what strangers can fill. 2,078 MB with OAuth on by Rattle's program, on an older commit; deploy's container has 6 GB. What OAuth keeps in tables stays under 64 MB by its own bounds.
- `tools/net/attack/twins.py` with `OAUTH=true`, both programs.
- `library.py`, also with `--slow 230`, `browser.py`, and the scenarios of OAuth with M1 and M2.
- **A real app.** No test asks for a real one's document: in `library.py` the reference's own client library is the app, against a server beside it. So the first real one is a trial, with a test account of your own: sign in, post, wait for more than an hour and post again (a refresh), look at `/account`, end the app there, and see that it is out.

### What an operator can see and do

- **Little to see.** The first lines of the log say which apps may come. The line of refused requests counts those that the ceiling turned away ("429, as too much was asked of other servers for apps"), and no other limit of OAuth's. It also names the apps that have used up their own bound, which may be somebody else's doing, and the accounts that have let in apps 10 times within a day ("Fetching what a stranger names"). The proxy's log has a line for each question that failed, with host and path as the stranger wrote them, and without the query.
- **To end all of it:** switch the setting off and start again. Every address is 404 and every app's token a 401 from then on. The grants stay in the store, and go on if it is switched on again before their time is up.
- **To end one app for everybody:** name it in `DIAMONDBACK_OAUTH_REFUSED` and start again ("Which apps").
- **To end what one account has let in:** a new password, or the list at `/account` with that account's password. **For everybody:** a new session secret, which ends all sessions too.
- **There is no way to list who has let an app in.**

### Open in the code

- `Who::App` doesn't say which epoch its grant has, so `Who::epoch()` is `None` for an app, and importRepo's hold and place and a service token for this server take the account's present one. If a new password comes right between the look at the token and that at the account, an app that was just put out can keep its
  place for an import under the new password. `App` should carry the grant's epoch, which `access` has just read.

### What stays, and has to be known

- Somebody who sees an authorize URL within its 5 minutes can sign in with an account of their own and pass the end of it on to the person ("Not answered", under Threats). The reference has a cookie against that. Here there is none (2, below).
- An app that signs with RS256, wants `form_post`, or moves an account to another server doesn't work here ("Differences from the reference").
- Five addresses can keep an app out that nobody here has used yet, for 5 minutes at a time, as 100 questions use up what its host may be asked. Eleven can keep out all of those, by the ceiling for all. An address is a /64 here, so one person can have that many. Whoever has let an app in goes on with it, unless somebody with an account here and some twenty addresses is after that app.
- Passwords are typed into a page that comes through the tunnel. Cloudflare can read them there, as it can those of createSession.

## Decisions

1. The request stands in the `request_uri`, readable, under our MAC.
2. A password at each authorization, and no cookie. An account with the second factor takes a mailed code each time, too, or a touch of its YubiKey.
3. A PAR without a proof is refused.
4. ES256 only. An app that signs with RS256 doesn't work here.
