# What the outside world sees

Every endpoint of the reference PDS (atproto 941254a), and for M1 what each accepts, answers and touches. The reference decides; where
cocoon differs on purpose, the last section says whom we follow.

Paths: `P/` is packages/pds/src, `A/` is `P/api/com/atproto`, `X/` is packages/xrpc-server/src. Errors are written
`status Name "message"`; where the name is `InvalidRequest` (the default of a 400) it is left out.

## Counts

| | M1 | M2 | Later |
|---|---|---|---|
| XRPC methods (112) | 26 | 53 | 33 |
| Other routes | `/`, `/robots.txt`, `/xrpc/_health`, `/.well-known/atproto-did` | everything else goes on to other servers | The methods of spaces are here with `DIAMONDBACK_SPACES`. OAuth, `/account` and `/.well-known/oauth-*`, which are here with `DIAMONDBACK_OAUTH`. `/account/yubikeys`, which is ours, and always here. `/.well-known/change-password`, which isn't |
| Harness steps, by the endpoint they call (5,534) | 1,872 | 1,658 | 2,004 |
| Harness scenarios, by the last milestone they need (336) | 102 (1,546 steps) | 115 (1,765) | 119 (2,223) |

From the 336 scenarios of `conformance/run.sh list`, and the steps that a full run of cocoon took. M1's scenarios are
23 endpoints times params (509 steps), auth (243), transport (296) and status (186), plus repo/writes, swaps, validation, apply writes, reads, listing (249),
sync/archive, list repos, subscribe (38) and server/sessions (25). `transport` has one gzip step for each endpoint, so M1's
transport scenarios need the compressor too. `blobs` and `server/signup` need one M2 endpoint each way.

tools/surface/methods.txt has the methods of each milestone, and `tools/surface/counts.py` says how many of them are here by now, and which aren't. It reads route.rt.

## Every XRPC request

In this order (X/server.ts, `createHandlerInternal`): route, parameters, authentication, body, rate limit, handler. A request with several faults
gets the error of the first.

| Check | Answer | Where |
|---|---|---|
| Path after `/xrpc/` isn't an NSID (one `/` at its end is allowed) | 400 "invalid xrpc path" | X/server.ts:381, X/util.ts:687 |
| A valid NSID we don't have, and subscribeRepos without a WebSocket | passed on to the AppView, or to whom `atproto-proxy` names, for whoever passes **access**, without a look at parameters or body. crates/server/DESIGN.md, "The way through to other servers", has every check. Without a service for it: 400 "No service configured for <nsid>" | X/server.ts:420, P/pipethrough.ts:101 |
| A method below `com.atproto.` or `internal.pds.` that we don't have, but for `com.atproto.label.*` (`is_kept` in route.rt) | for whoever passes **access** 501 `MethodNotImplemented` "Method Not Implemented", and it goes to nobody else | |
| GET, HEAD or POST where the method takes another | 400 "Incorrect HTTP method (GET) expected POST" | X/server.ts:206-242 |
| PUT, DELETE or PATCH, for a method that we have and for any other name | 400 "XRPC requests only supports GET and POST" | P/pipethrough.ts:121 |
| Parameters | 400 "Invalid <nsid> params: <issues, joined with ', '>" | X/util.ts:216-240 |
| No body where one is expected | 400 "A request body is expected but none was provided" | X/util.ts:342 |
| No content type | 400 "Request encoding (Content-Type) required but not provided" | X/util.ts:483 |
| Another content type | 400 "Wrong request encoding (Content-Type): X" | X/util.ts:349 |
| A body where none is expected | 400 "A request body was provided when none was expected" | X/util.ts:545-565 |
| Too long: JSON 150 KiB (createRecord, putRecord and applyWrites 1,000,000 bytes) | 413 `PayloadTooLargeError` "request entity too large" | P/index.ts:178, body-parser |
| Too long: a blob, over the configured limit | 413 `PayloadTooLarge` "request entity too large" | X/util.ts:624 |
| `Content-Encoding` | gzip and deflate are unpacked, and the limits above count what comes out. What comes in may be a little longer for JSON, and no longer for a blob or a repository. The latter may be packed up to eight times, with x-gzip and identity too | X/util.ts:593, packages/common/src/streams.ts `createDecoders`, body-parser |
| Another one | 415 `UnsupportedMediaTypeError` "unsupported content encoding "X"" for JSON, `UnsupportedMediaType` "unsupported content-encoding" for the others | X/util.ts:613-627 |
| A body that isn't what its `Content-Encoding` says | 400 `Error` with zlib's words, such as "incorrect header check" | body-parser |
| Not JSON, or its first character isn't `{` or `[` | 400 `SyntaxError` with V8's message (`JsonError::message`) | body-parser, X/errors.ts:100 |
| `Content-Length: 0` | is read as `{}` | body-parser |
| Not in the atproto data model (repo writes) | 400 (`json::check`), before any schema | |
| A record, in this order | `json::check`, a missing `$type` is added, `validate_record`, `to_value`, `encode`. `validate: false` skips the third; `validate: true` with no such lexicon is 400 "Unknown lexicon type: X" | P/repo/prepare.ts:49-90, 140-218 |
| Against the input schema | 400 with the issues, joined with ", " | X/util.ts:365 |
| Anything unexpected | 500 `InternalServerError` "Internal Server Error", never the cause | X/errors.ts |

"Body present" goes by Transfer-Encoding and Content-Length, not by what arrives (X/util.ts:534). Errors are `{"error": Name, "message": text}`.
JSON answers are `application/json; charset=utf-8`; a method without output answers 200 with an empty body and no type.
All answers have CORS (`Access-Control-Allow-Origin: *`, preflight 204 with a max age of a day: P/index.ts:238), `Vary: Accept-Encoding`, and Express's weak
`ETag` when the whole body was in memory; `If-None-Match` then gives 304, without a type and so without `Vary: Accept-Encoding`. The tag looks
like Express's, but its value is our own; see "Where we differ from both". JSON from 1 KiB on is gzipped, and so are CARs. We never do that where an answer has a token or a code in it (`Route::is_secret`: createAccount, createSession, refreshSession, createInviteCode(s)); see "Where we differ from both".

**Identifiers with a lone surrogate** (`Json::Surrogates`): JavaScript keeps the text, and the format's pattern then refuses it, so handle, DID, email, record key
and the like give the same 400 as any other malformed value of that field. Passwords are hashed as UTF-8, in which node writes U+FFFD for it.

### Authentication

Every verifier adds `Cache-Control: private` and `Vary: Authorization` (P/auth-verifier.ts:1053). The names used below:

| Name | Accepts | Errors |
|---|---|---|
| **none** | anything; the header is not looked at | |
| **access** (314) | Bearer session token `at+jwt` for our DID, not expired, with a scope that the method takes. ACCESS_STANDARD: `com.atproto.access`, `.appPass`, `.appPassPrivileged` | no header: 401 `AuthMissing` "Authentication Required" (350). Other header type: 400 `InvalidToken` "Unexpected authorization type" (344), "Unsupported authorization type: X" (958) or "Malformed authorization header" (946). Expired: 400 `ExpiredToken` "Token has expired" (751). Anything else: 400 `InvalidToken` "Token could not be verified", "Malformed token" or "Bad token scope" (755-788) |
| **refresh** (279) | the same with `refresh+jwt`, scope `com.atproto.refresh` and a `jti` | as access; without `jti` 401 `MissingTokenId` |
| **admin** (155) | Basic `admin:<password>`, compared in constant time | 401 `AuthenticationRequired` "Authentication Required". After ten wrong ones in an hour from one client: 429, see "Where we differ from both" |
| **service** (389, 795) | a JWT signed with the issuer's `#atproto` key for our DID and this method (`lxm`); needs the issuer's DID document | 401 `BadJwt*`, `JwtExpired`, `UntrustedIss` (X/auth.ts) |
| **access or admin, optional** (370) | none, access or admin. Anything else is an error, not "none" | 401 "Invalid authorization header" (146) |
| **service, optional** (567) | Bearer is **service**; no header is none | 401 "Invalid authorization header" |

`checkTakedown` and `checkDeactivated` add: 403 `AccountNotFound` "Account not found", 401 `AccountTakedown` "Account has been taken down",
401 `AccountDeactivated` "Account is deactivated" (707-731). **access** also takes an app's token, `Authorization: DPoP ..` with a proof, if `DIAMONDBACK_OAUTH` lets that app in;
crates/server/OAUTH.md has what each method asks of an app. Without the setting it answers to that type as the reference does to a token that isn't an OAuth token: 401 `invalid_token` with
`WWW-Authenticate: DPoP algs="ES256", error="invalid_token"`, and no `DPoP-Nonce`, as no proof is checked.

### Rate limits

Off in the harness, on in production. Per IP unless said (P/rate-limits.ts, and each handler): 3,000 in 5 minutes for everything, createAccount 100 in 5 minutes, createSession 30 in 5
minutes and 300 a day for each identifier and IP, repo writes 5,000 points an hour and 35,000 a day for each account (create 3, update 2, delete 1; ours count more for who writes much, count every other method that writes, and once more as much for a new password, see "Where we differ from both"), uploadBlob
1,000 a day, getRepo 6,000 in 5 minutes for each IP (by an app, whose proof we look at first, also one of the 3,000 for everything here), requestPasswordReset 15 an hour and 50 a day, resetPassword 50 in 5 minutes, updateHandle 10 in 5 minutes and 50 a day for each account, and each other method that sends a mail 5 an hour and 15 a day for each account.
The last two, and uploadBlob's, begin anew with a new password here ("Where we differ from both"). An answer that was counted names the limit
that is nearest in `RateLimit-Limit`, `-Remaining`, `-Reset` and `-Policy`, and that may be the one for everything, and `Access-Control-Expose-Headers` names those four. Over it, 429 `RateLimitExceeded`
"Rate Limit Exceeded", with `Retry-After` too.

## M1

"Store" says what the handler touches: `head`, `records`, `blocks` and `events` are the store's own; the rest are meta rows, whose keys are in
crates/server/DESIGN.md. `ident(x)` is a handle or DID to account lookup, and `avail(did)` is A/sync/util.ts:6-38:

> 400 `RepoNotFound` "Could not find repo for DID: X"; and unless the caller is the admin or the account itself
> 400 `RepoTakendown` "Repo has been takendown: X" and 400 `RepoDeactivated` "Repo has been deactivated: X".

### Accounts and sessions

**server.createAccount** (A/server/createAccount.ts). Auth: service, optional.
In: handle, email, password, did, inviteCode, recoveryKey, plcOp. Out: `{handle, did, didDoc, accessJwt, refreshJwt}`.
In this order: "Unsupported input: "plcOp"" (316); "Password too long. Maximum length is 256 characters." (321); `InvalidInviteCode` "No invite code provided" (326); "Email is
required" (333); "This email address is not supported, please use a different email." (335, also for disposable domains); the handle, below;
`InvalidInviteCode` "Provided invite code not available" (P/account-manager/helpers/invite.ts:108, 121), here only if a code is required; "Handle already taken: X" (362); "Email already taken: X" (364); with
`did`, 401 "Missing auth to create account with did: X" unless the service token is from that DID (377); without `did`, 400 "This server makes no new DIDs in the PLC directory" unless
`DIAMONDBACK_PLC_WRITES=true` (ours, and by default it is off: what goes there can't be taken back).
With `did`, `AlreadyExists` "Repo already exists" if the account is here. A code that nobody had to give is looked at next, with the same words. Without `did`, a `recoveryKey` that is none:
"Unsupported key type X: Error: Incorrect prefix for did:key: X" and the like, which in the reference are the PLC directory's words. **Only then others are asked**: the token's issuer (401, see
Authentication), then with a handle from elsewhere whom it names ("External handle did not resolve to DID").
Without `did` it makes the genesis operation and sends it to the PLC directory; with `did` the account starts deactivated and no event is written.
Handle (P/account-manager/account-manager.ts:209-260, P/handle/index.ts): `InvalidHandle` with the syntax's message; `InvalidHandle` "Handle TLD is invalid or disallowed";
`InvalidHandle` "Inappropriate language in handle"; under our own domain `InvalidHandle` "Invalid characters in handle" (a dot in the first label), "Handle too short" (< 3), "Handle too long" (> 18), and
`HandleNotAvailable` "Reserved handle"; elsewhere without `did`, `UnsupportedDomain` "Not a supported handle domain". An e-mail address is stored only with a password (account-manager.ts:295-312).
Store: reads handle, email, invite; writes account, handle, email, password, keys, invite use, session, the first commit; events identity, account, commit, sync, in one batch.

**server.createSession** (A/server/createSession.ts). Auth: none. In: identifier (handle, DID or email; lower case is used), password, authFactorToken, allowTakendown.
Out: `{accessJwt, refreshJwt, did, didDoc, handle, email, emailConfirmed, emailAuthFactor, active, status}`. `didDoc` only with `DIAMONDBACK_DID_DOC_IN_SESSIONS=true`
(the reference's `PDS_ENABLE_DID_DOC_WITH_SESSION`, util.ts:58), here and in the next two; without it nobody is asked for the document. createAccount and describeRepo always have it.
401 "Password too long. Consider resetting your password." (over 512, line 57); 401 "Invalid identifier or password" for an unknown account and for a wrong password alike
(account-manager.ts:716-732). An `authFactorToken` that isn't empty is checked and used up, also for an account that wants none (736-741; with an app password it isn't looked at): 400 `InvalidToken` "Token is invalid", `ExpiredToken` "Token is
expired". Without one, an account that wants a code (updateEmail) gets a mail with it and 401 `AuthFactorTokenRequired` "A sign in code has been sent to your email address" (743-760), but not with an app password. An account with a YubiKey needs a touch of that instead, and gets no mail: "YubiKeys" below. 401 `AccountTakedown` "Account has been taken down" unless `allowTakendown` (82), and that session has scope `com.atproto.takendown` and no refresh row.
Never sooner than 350 ms after it began. Store: reads account, password, app passwords, YubiKeys; writes session, the count of a YubiKey, and with an app password its mark.

**server.getSession** (A/server/getSession.ts). Auth: access, plus `.signupQueued`. Out: as createSession without the tokens. 400 "Could not find user info for account: X" (47).

**server.refreshSession** (A/server/refreshSession.ts). Auth: refresh. Out: as createSession. "Could not find user info for account: X" (31); 401 `AccountTakedown` (36);
400 `ExpiredToken` "Token has been revoked" (54). The old token works for two more hours and then always gives the same successor (account-manager.ts:593-647).
Store: reads and writes session.

**server.deleteSession** (A/server/deleteSession.ts). Auth: refresh, also expired. Out: nothing. Store: deletes session. Unknown or used up tokens are not an error.

**server.createAppPassword** (A/server/createAppPassword.ts). Auth: a session that began with the account's own password (`com.atproto.access`), of an account that isn't taken down; 100 a day for each account (ours). In: name, privileged.
Out: `{name, password, createdAt, privileged}`, the password as `xxxx-xxxx-xxxx-xxxx` in small letters and the digits 2 to 7, which nobody can see again. Any name will do, also an empty one. "name is too long" (over 1,000 bytes), "there is
already an app password with this name", "an account can have 100 app passwords" and 400 `ExpiredToken` "Token has been revoked" for an old token are ours: see "Where we differ from both". Store: reads and writes app password, account.

**server.listAppPasswords** (A/server/listAppPasswords.ts). Auth: access. Out: `{passwords: [{name, createdAt, privileged}]}`, the newest first.

**server.revokeAppPassword** (A/server/revokeAppPassword.ts). Auth: access, so an app password's session can revoke itself and any other. In: name. Out: nothing, also if there is none with this name. Its sessions end: their refresh tokens get
400 `ExpiredToken` "Token has been revoked", and so do their access tokens and the service tokens for this server that they got (ours: see "Where we differ from both"). Store: deletes app password and mark.

What a session may do that began with an app password: all that **access** says. It doesn't get at what "owner" stands at, nor at confirmEmail and requestEmailConfirmation (ours). It neither sees nor sets the birth date (Preferences). Without `privileged` it
gets no token for `chat.bsky.*` and createAccount, and has nothing passed on there. `tools/surface/apps.py` compares all this with the reference.

**server.describeServer** (A/server/describeServer.ts). Auth: none. Out: `{did, availableUserDomains, inviteCodeRequired, links, contact, blobUploadLimit}`. No store.

**identity.resolveDid**, **identity.resolveIdentity** (ours: the reference has their lexicons and not the methods, and answers 501). Auth: none; about a DID or a handle that isn't here, with `DIAMONDBACK_LOOKUPS_ACCOUNTS_ONLY`, access. In: did; identifier (a DID or a handle).
Out: `{didDoc}`; `{did, handle, didDoc}`, where `handle` is the first one that the document names if that leads back to the DID, by DNS or its website, and `handle.invalid` if not. Errors: 400 `DidNotFound`, 400 `DidDeactivated`, 400 `HandleNotFound`, 400 "Unsupported DID method: X", 502 `UpstreamFailure` if nobody can say.

**identity.refreshIdentity** (ours, as those). Auth: access; ours 50 a day for each account. In: identifier. Out: as resolveIdentity, with a document that is fetched now (for others' DIDs ten times a minute for each). About the account that asks it also sends #identity, with `handle.invalid` if the handle leads nowhere: so the network looks again once a record is back.

**identity.resolveHandle** (A/identity/resolveHandle.ts). Auth: none. Out: `{did}`. Ours from the store. Otherwise under our own domain 400 `HandleNotFound` "Unable to
resolve handle" (29); for a name that nobody can have (`handle.invalid`, .local, .onion and so on) at once 400 "Unable to resolve handle"; otherwise asks the AppView, or DNS and `/.well-known/atproto-did` if there is none, and any failure is 400 "Unable to resolve handle" (61).

### Tokens for other servers

**getServiceAuth** (A/server/getServiceAuth.ts). GET, **access + takendown**; `aud`, `lxm?`, `exp?` (seconds) → `{token}`, signed with the account's key: `iat`, `iss` the account, `aud` as asked, `exp` (in 60 s), `lxm` as asked, `jti`.
In this order: 400 "aud must be a valid atproto DID or did#serviceId reference" (38); 400 `InvalidToken` "Bad token scope" for a taken down account, unless `lxm` is createAccount (48); 400 "insufficient access to request a service auth
token for the following method: X" for an app password without privileges and `chat.bsky.*` or createAccount (57); 400 `BadExpiration`: "expiration is in past", "cannot request a token with an expiration more than an hour in the future",
"cannot request a method-less token with an expiration more than a minute in the future" (68-86), and `exp=0` isn't checked and is what the token gets; 400 "cannot request a service auth token for the following protected method: X" (88) for
the 16 of P/pipethrough.ts:806, in whatever case. Why each of these is there: crates/server/DESIGN.md, "The way through to other servers". Store: ident, `k/sign`.

### Preferences

Ours only if there is an AppView, and for a client that uses that one. If `atproto-proxy` is there and isn't exactly the AppView's DID with `#bsky_appview`, or there is no AppView, both go on as a method that isn't ours does.

**app.bsky.actor.getPreferences** (P/api/app/bsky/actor/getPreferences.ts, P/actor-store/preference/reader.ts). Auth: **access + takendown**, or the moderation service's token with `did` in the query, without which it gets 400 "Invalid or missing did
parameter". Out: `{preferences}`: all that are stored, in their order, and if the first `app.bsky.actor.defs#personalDetailsPref` has a `birthDate`, one more, `{isOverAge13, isOverAge16, isOverAge18, $type: "app.bsky.actor.defs#declaredAgePref"}`, by the calendar in UTC.
Only a session with scope `com.atproto.access` and the moderation service see a personalDetailsPref. An account that isn't here: 400 `NotFound` "Repo not found". A moderator who names another AppView: 400 "Moderator requests cannot be proxied to other app views".

**app.bsky.actor.putPreferences** (P/api/app/bsky/actor/putPreferences.ts, P/actor-store/preference/transactor.ts). Auth: **access**, checkTakedown. In: `{preferences}`, up to 300 KiB. Out: nothing. In this order: 400 "Preference is missing a $type"; 400 "Some preferences
are not in the app.bsky namespace" (a `$type` of `app.bsky` or `app.bsky.*`); for an app password 400 "Do not have authorization to set preferences: X, X" with the type of each personalDetailsPref. A declaredAgePref is left out without a word. The rest takes the
place of all that the session may set. Store: reads and writes `n/`. No event.

### Feeds and notifications

Ours only if there is an AppView. DESIGN.md, "A token for whom the request names", has the rest.

**app.bsky.feed.getFeed** (P/api/app/bsky/feed/getFeed.ts). Auth: **access**. Asks the AppView, as nobody, for the record at `feed` (`com.atproto.repo.getRecord`), whose error is the answer if it has none. A record without a `did`: 400 "could not resolve feed did". The request then
goes on as any other, with a token whose `aud` is that `did` and whose `lxm` is `app.bsky.feed.getFeedSkeleton`. Store: ident, `k/sign`.

**app.bsky.notification.registerPush**, **unregisterPush** (P/api/app/bsky/notification). Auth: **access**, registerPush **+ signupQueued**. In: `{serviceDid, token, platform, appId}`, and `ageRestricted` for the first; whatever else is there goes on too. Out: nothing. It goes with a token
to the AppView if `serviceDid` is that one, or to the `#bsky_notif` of its document, of type `BskyNotificationService`. Without a document: 400 "could not resolve did document: <did>"; with a badly formed one 400 "invalid did document: <did>"; without such a service 400
"invalid notification service details in did document: <did>". Store: ident, `k/sign`.

### What an account has just written

Ours only if there is an AppView, which then still answers them. DESIGN.md, "What an account has just written", has the rest.

**app.bsky.actor.getProfile**, **getProfiles**, **app.bsky.feed.getActorLikes**, **getAuthorFeed**, **getPostThread**, **getTimeline** (P/api/app/bsky/actor, P/api/app/bsky/feed, P/read-after-write). Auth: **access**. The parameters are checked by the lexicon, and the request goes on as
any other. If the answer's `atproto-repo-rev` is older than the account's repository, its new profile and posts are put into it, and it has `Atproto-Upstream-Lag` instead of that header. getPostThread also answers for a post of the account that the AppView
doesn't have. Else, and whatever goes wrong, the AppView's answer. Store: head, records, ident, `k/sign`, `t/`.

### Writing

The four write methods take **access** (ACCESS_STANDARD), then look at `repo`: `ident(repo)` with checkTakedown and checkDeactivated, and 401 `AuthenticationRequired` if it is another account
(A/repo/createRecord.ts:55-62). Errors that they share (P/repo/prepare.ts:49-206, P/actor-store/repo/transactor.ts:81-163):

- "Invalid $type: expected X, got Y"; "Invalid record key for X: ..."; "Unacceptable slur in record key"; "Legacy blobs are not allowed (cid)"
- with `validate: true`, "Unknown lexicon type: X"; and unless `validate: false`, "Invalid X record: ..."
- `BlobNotFound` "Could not find blob: X", `InvalidMimeType` "Referenced Mimetype does not match stored blob. Expected: X, Got: Y", `InvalidSize` "Referenced Size does not match stored blob. Expected: X, Got: Y"
- `InvalidSwap` "Commit was at X", "Record was at X" or "Record was at null" (P/repo/types.ts:60-72)
- "Too many writes. Max: 200" (A/repo/applyWrites.ts:88); "Too many writes. Max event size: 2MB" (transactor.ts:93)

`validationStatus` in the answer is `valid`, `unknown` (no such lexicon), or absent with `validate: false`. All four read head, blocks, backlinks and blobs, and write one commit,
the backlinks and blob references that changed, and one #commit.

**repo.createRecord**. In: repo, collection, rkey, validate, record, swapCommit. Out: `{uri, cid, commit: {cid, rev}, validationStatus}`. A like, repost, follow or block of something that the
account has already liked, reposted, followed or blocked first deletes the older record, in the same commit, unless `validate: false` (createRecord.ts:92-108).

**repo.putRecord**. In: createRecord's plus swapRecord (null: must not exist). Out: the same. Unchanged record: no commit, and the answer has no `commit`.

**repo.deleteRecord**. In: repo, collection, rkey, swapRecord, swapCommit. Out: `{commit}`. No such record: 200 `{}`.

**repo.applyWrites**. In: repo, validate, writes (`#create`, `#update`, `#delete`), swapCommit. Out: `{commit, results}`, one result for each write as given. Always commits.

**repo.uploadBlob** (A/repo/uploadBlob.ts). Auth: access or service, checkTakedown (a deactivated account may, to migrate). In: any type. Out: `{blob: {$type, ref, mimeType, size}}`.
The type is sniffed from the first bytes, else the header's. "Blob has been takendown, cannot re-upload" (P/actor-store/blob/transactor.ts:129). Store: writes the file and its row, as temporary until a record refers to it.

### Reading

**repo.getRecord** (A/repo/getRecord.ts). Auth: none. In: repo, collection, rkey, cid. Out: `{uri, cid, value}`. 400 `RecordNotFound` "Could not locate record: at://..." (19). A repo that isn't
here goes to the AppView, as from nobody, or is a 400 "Could not locate record" without one (35). `cid` other than the current one is not found. Store: ident, records.

**repo.listRecords** (A/repo/listRecords.ts). Auth: none. In: repo, collection, limit 1-100 (50), cursor, reverse. Out: `{records, cursor}`, newest key first unless `reverse`; `cursor` is the last key and is there
whenever a record is. A page may have fewer than `limit` and more may follow, see "Where we differ from both". "Could not find repo: X" (12). Store: ident, records.

**repo.describeRepo** (A/repo/describeRepo.ts). Auth: none. Out: `{handle, did, didDoc, collections, handleIsCorrect}`. `avail` (as nobody); "Could not resolve DID: ..." (20). Needs the DID document. Store: ident, the first key of each collection.

### Sync

Auth is **access or admin, optional** unless said; the admin and the account itself pass `avail` always. CARs are `application/vnd.ipld.car`, streamed.

| Method | In | Out | Errors besides `avail` | Store |
|---|---|---|---|---|
| getRepo (A/sync/getRepo.ts) | did, since | CAR: commit, then all blocks, or those with a newer rev | "Could not find repo for DID: X" (73) | export |
| getRecord (A/sync/getRecord.ts) | did, collection, rkey | CAR: commit and the path to the key, also when it isn't there | "Could not find repo for DID: X" (33) | head, blocks |
| getBlocks (A/sync/getBlocks.ts) | did, cids | CAR without roots | "Could not find cids: X, Y" (27) | blocks |
| getLatestCommit (A/sync/getLatestCommit.ts) | did | `{cid, rev}` | `RepoNotFound` "Could not find root for DID: X" (22) | head |
| getRepoStatus (A/sync/getRepoStatus.ts); auth none | did | `{did, active, status, rev}`, `rev` only if active | only `RepoNotFound` | account, head |
| listRepos (A/sync/listRepos.ts); auth none | limit 1-1000 (500), cursor | `{repos: [{did, head, rev, active, status}], cursor}` by age | "Malformed cursor" (71) | accounts, head |
| listBlobs (A/sync/listBlobs.ts) | did, since, limit 1-1000 (500), cursor | `{cids, cursor}`, in CID order | | blob references |
| getBlob (A/sync/getBlob.ts) | did, cid | the bytes, with `content-length`, `x-content-type-options: nosniff`, `content-disposition: attachment; filename="<cid>"`, `content-security-policy: default-src 'none'; sandbox` | `BlobNotFound` "Blob not found" (26), or without that name (42, 49) | blob row, file |
| getHead, getCheckout (A/sync/deprecated) | did | `{root}`; getRepo's CAR | `HeadNotFound` "Could not find root for DID: X" | head, export |

**sync.subscribeRepos** (A/sync/subscribeRepos.ts, P/sequencer). Auth: none. In: cursor. A WebSocket of binary messages, each a CBOR header and body. A cursor beyond the last event: one error frame `FutureCursor`
"Cursor in the future." and close (32). One in front of this server's very first number isn't that, also while there is no event: it is from before the host lost its data. It gets `OutdatedCursor` and then all events. The reference has no such case, as it begins at 1 again. After a restore from a backup the numbers jump ahead, and a cursor from the range that they have jumped over is treated in the same way: it is of a server that has gone on without these data. A cursor after which something is older than a day, or was forgotten: first `#info` `OutdatedCursor` "Requested cursor exceeded limit. Possibly missing events" (38), then from the first event of the last day. That one is there for another hour, so that it can be read. No cursor: from now on. A consumer
that falls too far behind: an error frame `ConsumerTooSlow` "Stream consumer too slow" (P/sequencer/outbox.ts:95), and close 1008. In the reference that is one with 500 events waiting; here one whose next event was
forgotten, wherever it was in the log, or that took nothing for 5 minutes. The reference's own client, indigo's relay and tap, and hydrant all come back with their cursor after that (read in their code), and then get `OutdatedCursor`.
Events that are hidden since their account was deleted are no gap. Where some can't be read any more, as the disk has damaged them, there is an `#info` `OutdatedCursor` "Some events can't be read any more. Possibly missing events" in the middle of the stream, and it goes on; for the minutes before
the store gives them up it ends there, with an error frame `InternalServerError` "Internal Server Error".

### The state of an account

The first of M2's methods, since most `status/*` scenarios need them. "owner" is **access** with a session that began with the account's own password (`com.atproto.access`); "moderator" is **admin**, or **service** from the DID
in `DIAMONDBACK_MODERATION`, or from its `#atproto_labeler`. Another issuer gets 401 `UntrustedIss` "Untrusted issuer", and nobody is asked for its document.

| Method | In | Out | Errors | Store |
|---|---|---|---|---|
| server.deactivateAccount (A/server/deactivateAccount.ts); owner, plus `.takendown` | deleteAfter | nothing | "Account not found" | account; #account. If it is deactivated already: only another deleteAfter, and no event ("Where we differ from both") |
| server.activateAccount (A/server/activateAccount.ts); owner | | nothing | the document, below; `AccountNotFound` "user not found" if it isn't here or is taken down | account; #account, #identity, #sync (P/account-manager/account-manager.ts, `activateAccount`). Nothing if it is active already |
| server.requestAccountDelete (A/server/requestAccountDelete.ts); owner, `checkTakedown`; 15 a day and 5 an hour for each account | | nothing | "account not found"; "account does not have an email address" | mails a code that works for 15 minutes, and keeps it |
| server.deleteAccount (A/server/deleteAccount.ts); none; 50 in 5 minutes | did, password, token | nothing | 401 "Password too long. Consider resetting your password."; "account not found"; 401 "Invalid did or password"; `InvalidToken` "Token is invalid"; `ExpiredToken` "Token is expired"; 401 `AccountTakedown` | deletes the account and all that is under it, its handle and email; #account |
| admin.updateSubjectStatus (A/admin/updateSubjectStatus.ts); moderator | subject, takedown, deactivated | `{subject, takedown}` as they came | "Cannot activate and takedown an account at the same time"; "Invalid subject (X)"; "Space records cannot be taken down"; as activateAccount | account, `t/` or blob row. For an account #account, also if nothing was to change |
| admin.getSubjectStatus (A/admin/getSubjectStatus.ts); moderator | did, uri, blob | `{subject, takedown, deactivated}`, the last for an account only | "Must provide a did to request blob state"; "No provided subject"; `NotFound` "Subject not found" | the same, read |

### The address and the password

M2. "resident" is **access** by an account that is here and not taken down (`checkTakedown`), "owner" as above and the same. A code works for 15 minutes and once, in either case of its letters: else 400 `InvalidToken` "Token is invalid" or `ExpiredToken`
"Token is expired". These two are "code" below.

| Method | In | Out | Errors | Store |
|---|---|---|---|---|
| server.requestEmailConfirmation (A/server/requestEmailConfirmation.ts); owner (ours); 15 a day and 5 an hour for each account | | nothing | "account not found"; "account does not have an email address" | mails a code, and keeps it |
| server.confirmEmail (A/server/confirmEmail.ts); owner (ours) | email, token | nothing | `AccountNotFound` "user not found"; `InvalidEmail` "invalid email" for another one than the account's; code | the address is confirmed |
| server.requestEmailUpdate (A/server/requestEmailUpdate.ts); owner; 15 a day and 5 an hour for each account | | `{tokenRequired}` | as requestEmailConfirmation | mails a code and keeps it, if the address is confirmed or the account is held. Else nothing, and `tokenRequired` is false. While the account is held it is true, whatever became of the mail ("Where we differ from both") |
| server.updateEmail (A/server/updateEmail.ts); owner | email, token, emailAuthFactor | nothing | below | the new address, not confirmed; no code at sign-in; all codes removed. Without a code the account is held, and the address before is warned. The address that it has already changes nothing then (both in "Where we differ from both") |
| server.requestPasswordReset (A/server/requestPasswordReset.ts); none; 50 a day and 15 an hour | email | nothing | "account does not have an email address", also for one that nobody has | mails a code and keeps it. Also for an account that is off or taken down |
| server.resetPassword (A/server/resetPassword.ts); none; 50 in 5 minutes | token, password | nothing | "Invalid password length." (over 256); code; "Invalid password length." for an empty one | the password; the address is confirmed; ends all sessions, those of app passwords too (account-manager.ts, `updateAccountPassword`). Ours ends the access tokens and removes the app passwords as well: "Where we differ from both" |

updateEmail, in this order: "Could not find user info for account: X". `emailAuthFactor: true` turns the code at sign-in on if the address is the account's own and confirmed, else "Please change and verify your email before enabling OTP". `false` with the
account's own address turns it off: 200 if it is off already, without a token a mail with a code (the same as requestEmailUpdate's, and it counts there) and `TokenRequired` "confirmation token required", else code. All else is a change of the address, also to the same one: "This email address is not
supported, please use a different email."; code, if a token was sent; `TokenRequired` if none was and the old address is confirmed; 200 if it is the same one, without a token; "This email address is already in use, please use a different email."

activateAccount needs a DID whose document says that the account lives here. For did:plc the directory's data are asked (`<plc>/<did>/data`), and then in this order: "Server rotation key not included in PLC DID data"; "DID document atproto_pds service
endpoint does not match PDS public url"; "DID document verification method does not match expected signing key". For every other DID its document, and the last two.
A takedown, and its end too, ends all sessions but not the app passwords (account-manager.ts:468). A takedown or an end for a DID that isn't here is answered with 200 and sends #account "deleted".

### YubiKeys

Ours: neither the reference nor any lexicon has them. The owner of an account registers up to five at `/account/yubikeys`, a page of this server. From then on **the account's own password alone doesn't sign in: it takes a touch of one of these keys too.** The key types a code of 44 letters (Yubico OTP), and this server asks YubiCloud about it.
There are no codes from authenticator apps, no backup codes and no passkeys. The operator has to set `DIAMONDBACK_YUBICO_ID` and `DIAMONDBACK_YUBICO_KEY`. Without them the page says that this server has no YubiKeys.

What createSession says about an account with a YubiKey, if the account's own password is right:

| `authFactorToken` | |
|---|---|
| none | 401 `AuthFactorTokenRequired` "This account needs its YubiKey too. Click into the field for the code, and touch the key." No mail goes out, also if the account wanted a mailed code before |
| a new code of one of the account's keys, which Yubico confirms | a session. Blanks, dashes and capitals in it don't matter |
| anything else, and also a code of a key that isn't this account's, about which nobody asks Yubico | 400 `InvalidToken` "Token is invalid. That wasn't a code of a YubiKey that this account has. ..." |
| a code that was used before | 400 `InvalidToken` "Token is invalid. That code was used before, ..." Each is good once. A code from before one that was used here isn't good any more either |
| any, after 10 that were wrong or used within 15 minutes, from the same address | 429 `RateLimitExceeded`. From another address the owner still gets in |
| any, if Yubico gives no answer that counts within 6 seconds | 503 `SecondFactorUnavailable`. Nobody gets in, and it doesn't count as a wrong code |
| any, if the operator has taken the settings away | the same 503, with other words. The password alone is never enough again by that |

With a wrong password the answer is the same as for every other account, whatever is in `authFactorToken`, and nobody asks Yubico. **App passwords go on without a touch**, as they do without the mailed code. OAuth's page and its list of apps want the touch too.

| Route | |
|---|---|
| GET `/account/yubikeys` | asks for handle, password, and a touch if there are keys already |
| POST `/account/yubikeys` | the account's keys, each with its name, the 12 letters with which its codes begin, and the day when it was added. It also has the account's address, as whoever reads the mails there can set a new password, and says before the last key goes that this is enough then. App passwords don't open it |
| POST `/account/yubikeys/add` | adds one, by a touch of it, which Yubico has to confirm. With the first one **all sessions and all apps are signed out**, as they began with the password alone. App passwords stay |
| POST `/account/yubikeys/remove` | takes one away. **All sessions and all apps are signed out** then too, and so is every other browser that has this page open: whoever has the key that goes may have signed in with it, and nothing says which session began with which key. App passwords stay, so whoever had a key stolen should look through those. After the last one the password alone is enough again |

The last two take the ticket that came with the list. It is good for 10 minutes, for this page only. The page has all that OAuth's sign-in page has against others' pages ([OAUTH.md](../crates/server/OAUTH.md), "The page"), and is there without `DIAMONDBACK_OAUTH` too.

A new password, by mail or from the operator, **takes no key away**. So whoever has lost all of theirs has to ask the operator, who can remove them (below). The keys go with the account when that is deleted, and stay through a takedown. They don't move to another server.

### The identity, and an account that moves

M2. How these work here, and what happens if a step fails or the process dies: crates/server/DESIGN.md, "Changing a DID" and "An account that moves here". "leaver" is **access** with a session that began with the
account's own password, also of an account that is taken down (`ACCESS_FULL` and `.takendown`). "resident", "owner" and "code" are as above.

| Method | In | Out | Errors | What it does |
|---|---|---|---|---|
| identity.updateHandle (A/identity/updateHandle.ts); resident; 10 in 5 minutes and 50 a day for each account | handle | nothing | below | the handle in the PLC directory, then here; #identity with the handle, also if it is the one that it was |
| identity.requestPlcOperationSignature (A/identity/requestPlcOperationSignature.ts); leaver | | nothing | "account not found" (45); "account does not have an email address" (48) | mails a code and keeps it |
| identity.signPlcOperation (A/identity/signPlcOperation.ts); leaver | token, rotationKeys, alsoKnownAs, verificationMethods, services | `{operation}` | "email confirmation token required to sign PLC operations" (43); code; "Did is tombstoned" (55) | asks the directory for the DID's last operation (`/<did>/log/last`), puts what came in the place of what that says, and signs it with the server's rotation key. Nothing is sent, and nothing is said against an operation without our rotation key: that is submitPlcOperation's to refuse, and the owner may send it to the directory without us |
| identity.submitPlcOperation (A/identity/submitPlcOperation.ts); **access**, app passwords too | operation | nothing | below | sends it; #identity without a handle. If it names a signing key or a KEM key that was reserved for this DID, the account has that from then on: a commit with it, and #sync |
| server.reserveSigningKey, reserveKemKey (A/server/reserveSigningKey.ts, reserveKemKey.ts); none | did | `{signingKey}`, `{kemKey}`: `did:key` of secp256k1 and P-256 | | makes a key and keeps it. The same `did` gets the same key again (P/actor-store/actor-store.ts:221-262), until an account has it. For the DID of an account that is here it is the way to another key |
| server.checkAccountStatus (A/server/checkAccountStatus.ts); **access** | | activated, validDid, repoCommit, repoRev, repoBlocks, indexedRecords, privateStateValues (always 0), expectedBlobs, importedBlobs | "Repo not found" | reads. `validDid` is what activateAccount looks at. `repoBlocks` are the blocks of the tree as it is, with records and commit, each once; if there are more than a million, and some records are there under several keys, it is an estimate. `expectedBlobs` those that records name, each once; `importedBlobs` those that are here |
| repo.listMissingBlobs (A/repo/listMissingBlobs.ts); **access** | limit (500), cursor | `{cursor, blobs: [{cid, recordUri}]}` | the same | reads: blobs that a record names and that aren't here, in the order of their CIDs' texts, with one record each (P/actor-store/blob/reader.ts:146). `cursor` is the last CID, on the last page too |
| repo.importRepo (A/repo/importRepo.ts); owner, `checkTakedown` | a CAR file | nothing | "Service is not accepting repo imports" (31), which ours never says; "expected one root" (41); "invalid MST: node referenced more than once: X" (65); "Could not parse record at 'X'" (90) | the repository is then the one of the file: what isn't in it is deleted. The commit's signature isn't looked at, nor whether the blobs are here |

updateHandle, in this order: "Account not found"; the handle's form as in createAccount, but one from elsewhere is welcome; `HandleNotAvailable` "Handle already taken: X"; "External handle did not resolve to DID" (account-manager.ts:255);
for a did:web "DID is not properly configured for handle" (account-manager.ts:383) if its document has another handle; and what the directory says to the operation. For did:plc the new handle takes the place of the first `at://` name
of the last operation, or comes first if there is none (`createAtprotoUpdateOp` in @did-plc/lib 1.0.0).

submitPlcOperation, in this order (A/identity/submitPlcOperation.ts:19-81): "Invalid operation", for whatever `plc.def.operation` doesn't take: its schema is strict, so a member that it doesn't know is one too many; "Rotation keys do not include
server's rotation key"; "Incorrect type on atproto_pds service"; "Incorrect endpoint on atproto_pds service"; "Incorrect signing key"; `IncorrectKemKey` "Operation would remove the KEM key" if the document has the account's and the operation has
none, or "Incorrect KEM key" for another one; "Incorrect handle in alsoKnownAs", for an account that isn't taken down, if its handle isn't the first name; and what the directory says to the operation, which looks at `prev` and at the signature.

### A repository that comes in pieces

importRepo takes its file in one request, as it always did, or in several. That is for whoever comes through a tunnel or a proxy that lets only so many bytes through at once, as Cloudflare's does with 100 MB, and for a line that breaks off. It goes by the IETF's draft "Resumable Uploads for HTTP"
(draft-ietf-httpbis-resumable-upload-16, interop version 11), so a client that knows that can do it. The reference has nothing like it: there `Upload-Complete` means nothing, and what comes is taken for the whole file. So OPTIONS on importRepo has `Upload-Limit` here, by which a client can tell. Who may, what it costs and what is refused is as with importRepo.

| Request | Headers | Answer |
|---|---|---|
| POST /xrpc/com.atproto.repo.importRepo with the file's first bytes, or none | `Content-Type: application/vnd.ipld.car`, `Upload-Complete: ?0`, and `Upload-Length`, how long the whole file is, if it is known | 201 with `Location: /imports/<id>`. The upload that the account had before, if any, is over |
| PATCH /imports/ID with the next bytes | `Content-Type: application/partial-upload`, `Upload-Offset`, where they begin, and `Upload-Complete: ?0`, or `?1` with the last ones, which may be none | 204 with the new `Upload-Offset`. After the last ones what importRepo answers to the whole file, with `Upload-Complete: ?1` |
| HEAD /imports/ID (or GET) | | 204 with `Upload-Offset`, how much is here, `Upload-Complete`, and `Upload-Length` if it was said |
| DELETE /imports/ID | | 204, and nothing of it is left |

- All of them take the same `Authorization` as importRepo. An app makes a DPoP proof for each, with that request's method and address. Without `Upload-Complete: ?0` nothing of this happens.
- Each answer but the import's own has `Upload-Complete: ?0`, and most have `Upload-Limit`: `max-size`, how long the file may be; `max-append-size=90000000`, what a piece should have at the most, though a longer one is welcome if nothing on the way stops it; and `max-age`, for how many seconds the upload stays if nothing more comes. That is six hours after something has come, and no more than three days in all. An empty piece doesn't make it longer.
- **After anything that went wrong** HEAD says where to go on. What came of a piece that broke off stays, and what was said to be here is still here after a restart of the server. A new request ends the one before it, so nobody waits for one that hangs.
- `Upload-Offset` that isn't where the upload ends: 409 `UploadOffsetMismatch` as the draft has it (`application/problem+json`, with `expected-offset`). An upload that isn't there, isn't this account's, or began with another password: 404 `UploadNotFound`. A file that gets longer than was said ends the upload, 400, and one that gets longer than may be too, 413. An `Upload-Length` that is too long, or shorter than what is here, is refused with the same, and the upload stays as it was.
- **While it waits the file counts in what the account may have** (`DIAMONDBACK_ACCOUNT_DATA`), with its records and settings: a file that comes at once is gone in a moment, and this one isn't. So a piece can be a 413 "An account may have 10000 MB here, and a file that comes in pieces counts in that until it is imported, together with what the account has already. Send it in one request, or delete some of that first", and a write of the
  account a 400 `AccountDataFull` that says to wait for the upload or to end it. The files of all accounts together leave as much of the disk free as they take, else a piece is the 503 for want of room.
- importRepo with a whole file, or with the first piece of another one, ends an upload that waits, as DELETE does. What is still on its way to it ends too.
- A piece costs its points before it is written. So a long one without `Content-Length` can be a 429 in the middle, and what is here then stays and is paid for.
- **Whoever didn't hear the answer to the last piece** sends an empty one with `Upload-Offset` at the end of the file and `Upload-Complete: ?1` again. While the import goes on that is a 503, and then the same answer. If the import was refused for want of room, places or points (429, 5xx), the file stays, and the same request tries it once more.

### An account that is fetched

These are ours, and no lexicon has them. With `DIAMONDBACK_PULL=true`; without it all three are 501 `MethodNotImplemented`, whoever asks. Whoever moves an account here can send its repository and its blobs (importRepo, uploadBlob), as at any other server. Or this server fetches them
itself, in the background, from the server that has them. Then no tunnel's limit for the size or the time of a request matters, and nobody has to stay online. crates/server/DESIGN.md, "An account that is fetched", says how. The names begin with a domain of this project's owner, turned round, as those of all methods do.

**owner** is a session that began with the account's own password: no app password, and no app. None of the three takes parameters or a body.

| Method | Out | Errors | Store |
|---|---|---|---|
| POST at.hailey.diamondback.startPull; owner, 20 an hour | as getPull | `AccountActive` if the account isn't deactivated; `SourceIsHere` if its DID document names this server already; `SourceUnknown` if there is no document, or it names no server, or one without a public name and `https`; "Account has been taken down" | what is to be done is on the disk before the answer. If a pull is under way already nothing changes, and the answer says how that one is |
| GET at.hailey.diamondback.getPull; owner | `state`: `none`, `running`, `done`, `failed` or `stopped`. If it isn't `none`: `step`, `repository` or `blobs`; `source`, the other server's URL; `startedAt`; `endedAt`; `problem`, a sentence that says why it waits or has ended, or which blobs are missing; `nextTryAt`, if it waits; `repository`: `{isHere, receivedBytes}`; `blobs`: `{fetched, fetchedBytes, missing}`, since it began, and `fetched` also has what its owner has uploaded meanwhile | | reads |
| POST at.hailey.diamondback.stopPull; owner, 20 an hour | as getPull | | it ends at once, also what is under way. What has come stays: a whole repository or none, and each blob |

- **What comes** is what com.atproto.sync.getRepo and getBlob of that server give to anybody. So an account that is taken down or deactivated there can't be fetched. The repository goes through the same checks and limits as with importRepo, and takes its points and its 20 an hour. Then each blob that a record names and that isn't here is asked
  for once, up to eight at a time. One that isn't what its CID says is as good as missing. checkAccountStatus and listMissingBlobs say what is here at any time.
- **From where**: from the server that the account's DID document names when the pull begins, and again at each try. Nobody can name another one. If the account moves on (activateAccount) once its repository is here, the blobs still come from there.
- **Two repositories are fetched at a time**, for all accounts. Whoever waits is `running` with `step` `repository`, and no `problem`.
- **If the other server is away** or breaks off, it waits for 10 seconds, a minute, 10 minutes, 1, 3, 6, 12 and 24 hours, and then it has `failed`. After a 429 it waits for five minutes at least. What it says with another 4xx ends it at once, and is the `problem`. So does a redirect, as this server asks at no other address: what has come by then stays, and the owner brings the rest. With blobs it's less at first, and one that fails five times while others come counts as missing. After 1,000 blobs in a row that the other server
  doesn't have nobody asks for more. In a day one account may have 20 GB of blobs, and 200,000 questions; it goes on by itself on the next.
- **What ends it**: stopPull, a new password, a takedown, the account's end, and, before the repository is here, activateAccount. A restart of this server doesn't.
- startPull after one that has ended begins anew: the repository is fetched again, which changes nothing if it is the same, and then the blobs that are still missing.

### An account for an agent

With `DIAMONDBACK_AGENT_PRINCIPALS`; without it 501 `MethodNotImplemented`, whoever asks, and it goes to nobody else. No lexicon of atproto has this method. Cocoon had it first, so it has the name and the answers that programs know from there. crates/server/DESIGN.md, "Agent accounts", says how it works.

| Method | In | Out | Errors | Store |
|---|---|---|---|---|
| POST at.hailey.cocoon.createAgent; access, app passwords too. An app needs `rpc:at.hailey.cocoon.createAgent?aud=<this server's DID>` and create on `repo:link.ident.endorsement`; `transition:generic` is enough for the second and not for the first; so many an hour as `DIAMONDBACK_AGENTS_PER_HOUR` says | a JSON object. handle, below one of the server's domains, or `a-` and 10 letters and digits; recoveryKey, a did:key. All else in it is ignored | did, handle, password, endorsement (the record's URI, if there is one), endorsed | 403 `Forbidden` "agents can't create agents", "this account may not create agents here"; `InvalidHandle` "an agent's handle ends in X or Y", and the others of a handle; `HandleNotAvailable`; 400 for a recoveryKey as for createAccount; 429 `RateLimitExceeded` "at most N agents an hour"; "This server makes no new DIDs in the PLC directory"; 401 `AccountDeactivated`, `AccountTakedown` | an account as createAccount makes it, without an address, a code or a session; a record `link.ident.endorsement/<the agent's DID>` in the caller's repository. #identity, #account, #commit, #sync of the agent, then #commit of the caller |

- **The DID says whose it is**: `alsoKnownAs` has the handle and then `https://ident.link/agent-of/<the caller's DID>`. recoveryKey stands before the server's own rotation key.
- **The password** is in this answer and nowhere else.
- `endorsed` is false if the caller's repository can't take the record, as when it is full, or if other writes there came first 30 times in a row. The account is there all the same, and the caller can write the record later, as any other.
- One caller's agents are made one after the other. Whoever has waited for 15 seconds gets a 503 `NotEnoughResources`, and no DID.
- **What an agent can't do**, whatever it signed in with: any method of `com.atproto.identity.*` that takes a session (403 `Forbidden` "agent accounts can't change their identity"), requestEmailUpdate and updateEmail ("agent accounts can't change their email address"), getServiceAuth for createAccount or without `lxm` ("agent accounts can't move to another server"), and createAgent. It gets no YubiKey either.
- **Nobody has an address at `agents.invalid`** or below it: createAccount, updateEmail and admin.updateAccountEmail refuse it as one that isn't supported. admin.updateAccountEmail gives an agent none at all.

### Spaces

Later. With `DIAMONDBACK_SPACES=true`; without it all of these but `internal.pds.*` are 501 `MethodNotImplemented`, whoever asks. crates/server/DESIGN.md, "Spaces", says how it works and what stays private. A space is named
`at:space/<authority's DID>/<type>/<key>`. All answers have `Cache-Control: private`. Who may come, beside the names above:

| Name | Accepts | Errors |
|---|---|---|
| **writer** | a session that began with the account's own password, or an app with a scope for this space. The account is here, active and not taken down. App passwords, privileged or not, get into no method of spaces | as access; 400 `InvalidToken` "Bad token scope"; for an app 403 `ScopeMissingError` |
| **reader** | the same in any state, the admin, or a credential: `Authorization: Atproto-Space-Credential <JWT>` with `Atproto-Space-Audience: <the writer's DID>` and an RFC 9421 signature of both by the key that the credential names | for a credential 401 `BadJwt`, `JwtExpired`, `BadJwtIss`, `BadJwtSub`, `BadJwtSignature`, `BadSpaceSignature`, `BadSpaceAudience`, `CredentialRevoked`; 400 `InvalidCredential` "Credential is not scoped to this space". A repository that is there and one that isn't look the same to everybody else: `RepoNotFound` |
| **server** | a service token of any account for this method. `aud` is looked at by the method | as service |

getRecord, getLatestCommit, listRepoOps and getRepo come with a MAC, made with the writer's KEM key, if `Accept-Signature` asks for one: `Atproto-Space-Record` or `Atproto-Space-Commit`, `Signature-Input` and `Signature`. Whoever comes with a credential has to ask for it. Otherwise, and for a header that isn't right, 400 `InvalidSpaceMac`.

| Method | In | Out | Errors | Store |
|---|---|---|---|---|
| space.createSpace; writer | spaceType, skey (a TID if there is none), policy | `{space}` | `SpaceAlreadyExists` "Space already exists"; `UnsupportedPolicy` "Unsupported policy: X"; "managingApp must be a did#serviceId reference, got: X"; ours: "The names of allowedApps can have 32768 bytes here, all together", "An account can have 10000 spaces here" | the space, and a record of its policy if that is to be published |
| space.updateSpace; writer, the authority | space, policy | nothing | `SpaceNotFound` "Space not found"; `NotAuthorized` "Not the space authority"; as createSpace | the policy. Another kind of policy ends the list of members |
| space.deleteSpace; writer, the authority | space | nothing, also if it was deleted before | `SpaceNotFound` | all of it goes, and the authority's own records there. What others wrote is theirs and stays. Each syncer hears it |
| space.getSpace; **owner**, the authority | space | `{space, policy}` | `SpaceNotFound`, `NotAuthorized` | reads |
| space.listSpaces; owner, or who is taken down | spaceDid, spaceType, limit 1-100 (50), cursor | `{spaces, cursor}`: each with `space`, the account's own `repoRev` and `data` if it has written there, and as the authority `spaceRev` | "Malformed cursor" | reads |
| memberspace.putMembers; writer, the authority | space, members (up to 100: did, read, write) | nothing | `PolicyMismatch` "Space is not governed by the memberspace policy"; ours: "A space can have 20000 members here", "A DID can have 300 bytes here" | the members, a record for each if they are published. Who may no longer write leaves the list of writers |
| memberspace.removeMembers; writer, the authority | space, dids (up to 100) | nothing, also for those that aren't members | `PolicyMismatch` | the same |
| memberspace.listMembers; owner, the authority | space, limit 1-1,000 (100), cursor | `{members, cursor}` | `PolicyMismatch`, "Malformed cursor" | reads |
| space.createRecord, putRecord, deleteRecord, applyWrites; writer | as repo.*, with `space` and without the swaps. `repo` has to be the asker's DID | `{uri, cid, validationStatus}`, for deleteRecord nothing, for applyWrites `{results}` | 403 `Forbidden` "repo must match authenticated user"; `RecordAlreadyExists`, `RecordNotFound`; "Record too large: X bytes, max 1048576"; those of repo.* about records and blobs; for one's own space `SpaceNotFound` | the records, the log of operations, the set hash. The space's authority hears of it |
| space.clearRecords; writer | space, repo | nothing | as those | all of the account's records there, but for those that the server writes itself |
| space.removeWriter; writer, the authority | space, repo | nothing | `SpaceNotFound` | takes them off the list, until they write again and may |
| space.getRecord; reader | space, repo, collection, rkey | `{uri, cid, value}` | `RecordNotFound` "Could not locate record: X" | reads |
| space.listRecords; reader | space, repo, collection, limit 1-1,000 (50), cursor, excludeValues | `{records, cursor}`, the last key first. Ours: no more than 1 MB of them | "Malformed cursor" | reads |
| space.listBlobs; reader, or who is taken down | space, repo, limit 1-1,000 (500), cursor | `{cids, cursor}` | | reads |
| space.getBlob; reader, or who is taken down | space, repo, cid | the file | `BlobNotFound` "Blob not found", also for one that no record there names | reads |
| space.getLatestCommit; reader | space, repo | `{commit}`: repo, space, rev, data | `RepoNotFound` "Could not find repo for space: X" | reads |
| space.listRepoOps; reader | space, repo, since, limit 1-1,000 (100), cursor, excludeValues | `{ops, commit, cursor}` | as before; "Malformed cursor" | reads. The log has 10,000 at the most |
| space.getRepo; reader, or who is taken down | space, repo | a STAR file, streamed | `RepoNotFound` | reads |
| space.listWriters; **a credential** | space, limit 1-1,000 (100), cursor | `{repos, cursor}`: each writer's repo, repoRev, data and spaceRev, or that they were removed, in the order in which it happened. `cursor` is a rev of the space and there also at the end | `SpaceNotFound` | reads |
| space.getDelegationToken; writer | space | `{token}`: the account's word for 60 seconds that somebody asks in its name | | nothing |
| space.authorizeSpaceSync; none | space, credentialKey (P-256), delegationToken, clientAttestation, notify (endpoint, token) | `{credential, spaceRev}`: for ten minutes | `SpaceNotFound` for whoever may not read; `SpaceDeleted` "Space has been deleted"; `AppNotAuthorized`; `InvalidDelegationToken`, `InvalidClientAttestation`; `RegistrationNotConfirmed` "Notify endpoint did not confirm the registration"; "credentialKey must be a P-256 did:key" | with `notify` who hears of writes from now on. Asks the endpoint whether it wants to |
| space.notifyRepoUpdate; server | space, repo, repoRev, data | nothing | 403 `Forbidden` "Notification iss does not match the repo", "Notification aud does not match the space authority", "Repo is not authorized to write to the space"; `FutureRev`; "data is not a SHA-256 digest"; ours: "Too many accounts write to this space" | the writer, with their newest rev. All syncers hear it |
| space.notifyCredentialsRevoked; server | space, credentials (up to 100 of their `jti`) | nothing | 403 `Forbidden` "Revocation issuer is not the space authority", "Revocation audience does not match a repo hosted here" | these credentials count for nothing any more here |
| space.exportSpaceMeta; owner, the authority, or who is taken down | space | a STAR file: the policy, the members and the writers | `SpaceNotFound`, `NotAuthorized` | reads |
| space.importSpaceMeta; owner, who isn't taken down | a STAR file, up to 12 MB | nothing | `InvalidSpaceMeta`; `NotAuthorized`; ours: "A space can have 20000 members and 50000 writers here", 413 `PayloadTooLarge` | makes the space, or takes the place of what was there but for records and syncers |
| space.importRepo; owner, who isn't taken down | a STAR file, up to 900 MB | nothing | `InvalidRepoFile`; `RepoMismatch`; `SpaceNotFound`, if it is the account's own space and isn't here; ours: 413 `PayloadTooLarge` for more than the account has points for | takes the place of the account's whole repository there |

This server asks others `managedspace.checkAccess`, and tells them `space.confirmRegistration`, `space.notifySpaceUpdate` and `space.notifyRepoUpdate`. It has none of these four but the last.

**internal.pds.\***, for the operator, with or without the setting. In the reference they belong to a program that goes through accounts from before there were spaces and has the PLC directory know their KEM keys. Here each account has had that key since its sign-up, and the
operator's own requests tell the directory (`"do": "publish"`, below).

| Method | In | Out | Errors | Store |
|---|---|---|---|---|
| prepareSpacesMigration; **admin** alone | did | `{kemKey, signingKey}` | `NotFound` "Repo not found" | makes a KEM key if there is none |
| completeSpacesMigration; **admin** alone | did | nothing | `KemKeyNotPublished` "KEM key not published" if the DID's document doesn't name it | #identity |
| checkSpacesMigration; **admin** alone | did | `{did, storeMigrated, kemKey, kemPublished, unpublishableReason, recordedKemKeyState}`. `storeMigrated` is always true: all that there is of an account is in one form | `NotFound` | notes what the document said |
| recountSpacesMigration; **admin** alone | fix | `{stored, recounted, fixed}`: how many accounts there are, and what the two methods before have last seen of each. It is counted each time, so both are the same, and `fixed` is false | | reads |

### What the operator sees and does

M2. None of the harness's scenarios has these, so `tools/surface/admin.py` compares them with the reference, on a pair where everybody needs an invite code and on one where nobody does. `tools/surface/races.py` has others
write to the same account at the same moment. "admin" and "moderator" are
as above, and nobody else gets anything: `deploy/`'s edge answers 404 to all of `com.atproto.admin.*` from outside (PUBLIC.md). The last two aren't behind that.

| Method | In | Out | Errors | Store |
|---|---|---|---|---|
| admin.getAccountInfo (A/admin/getAccountInfo.ts); moderator | did | accountView: did, handle, email, indexedAt (when it was made), emailConfirmedAt, invitesDisabled, deactivatedAt. Where everybody needs a code also `invitedBy`, the code that it came with, and `invites`, those that it may give to others | `NotFound` "Account not found" | reads. In any state, also taken down |
| admin.getAccountInfos (A/admin/getAccountInfos.ts); moderator | dids | `{infos}`: the same for each that is here, once | | reads |
| admin.getInviteCodes (A/admin/getInviteCodes.ts); moderator | sort (`recent`, `usage`), limit (100, at most 500), cursor | `{cursor, codes}`: the latest first, or those that were used most. A code: code, available (its uses in all, not those that are left), disabled, forAccount, createdBy, createdAt, uses with the latest first | "unknown sort method: X"; "Malformed cursor" | reads all codes for each page. `cursor` is `<ms or uses>::<code>` of the last one, on the last page too |
| server.getAccountInviteCodes (A/server/getAccountInviteCodes.ts); owner, `checkTakedown`; ours 100 in 5 minutes for each account | includeUsed (true), createAvailable (true) | `{codes}`: its own that aren't turned off, and unless `includeUsed` only those with uses left | `NotFound` "Account not found", also for one that is off | reads |
| temp.checkSignupQueue (A/temp/checkSignupQueue.ts); **access** and `.signupQueued`; ours 100 in 5 minutes for each account | | `{"activated": true}` | | nothing. Only a server with an entryway lets anybody wait |
| admin.deleteAccount (A/admin/deleteAccount.ts); **admin** alone | did | nothing, but for one that a restore has left off, or that is shut: there it is `message` | | as server.deleteAccount, in any state and without a code. Also for one with a YubiKey that is shut, as something of it can't be read: that is all that goes through there. For a DID that isn't here only `#account`, deleted. For these two there is no event, as they are to come again from an older moment of the backup ([BACKUPS.md](BACKUPS.md#an-account-that-isnt-whole)), and an AppView that hears of a deletion forgets what doesn't come back with the records. Whoever means it says it twice |
| admin.disableAccountInvites, admin.enableAccountInvites; moderator | account (a DID), note (nobody keeps it) | nothing, also if there is no such account | | whether it gets codes to give to others |
| admin.disableInviteCodes (A/admin/disableInviteCodes.ts); moderator | codes, accounts | nothing, also for codes that there aren't | "cannot disable admin invite codes" if `admin` is among the accounts | these codes, and those that the accounts may give to others |
| admin.sendEmail (A/admin/sendEmail.ts); moderator | recipientDid, content (HTML), subject ("Message via your PDS"), senderDid and comment (nobody reads these two) | `{"sent": true}` | "Recipient not found"; "account does not have an email address" | nothing. The mail goes out before the answer |
| admin.updateAccountEmail (A/admin/updateAccountEmail.ts); **admin** alone | account (a DID or a handle), email | nothing | "Account does not exist: X" | the address, in small letters and not confirmed, and all codes are gone. In any state |
| admin.updateAccountHandle (A/admin/updateAccountHandle.ts); **admin** alone | did, handle | nothing | "Account not found", also for one that is taken down; the rest as updateHandle, but reserved names and insults are welcome | as updateHandle |
| admin.updateAccountSigningKey (the reference has its lexicon and not the method); **admin** alone | did, signingKey | nothing | "Account not found"; "This server doesn't have the secret of that key. .."; "This account's DID names another server, X"; for a did:web "DID is not properly configured for signing key"; what the directory says | the key has to be one that reserveSigningKey gave for this DID. It goes into the PLC directory, then into the account, with a commit that it signs; #identity, #sync. With the key that the account has already it is only put into the directory again, if that has another one |
| admin.updateAccountPassword (A/admin/updateAccountPassword.ts); **admin** alone | did, password | nothing | "Invalid password length." (over 256) | the password; ends all sessions. The address stays as it is. In any state |

### Other routes

| Route | Answer | Where |
|---|---|---|
| GET / | a banner as text | P/basic-routes.ts:9 |
| GET /robots.txt | "# Hello!..., User-agent: *, Allow: /" | P/basic-routes.ts:33 |
| GET /xrpc/_health | `{"version": ...}`. The reference answers 503 when its database does; when our store fails, the process ends | P/basic-routes.ts:40 |
| GET /.well-known/atproto-did | the DID of the account whose handle is the Host, as text; 404 "User not found" | P/well-known.ts:8 |

### The operator's own requests

These are ours, and no lexicon has them. Each takes the operator's password, as com.atproto.admin does (HTTP Basic, `admin:PASSWORD`), and no token. JSON goes in and comes out, and the errors are XRPC's. A member or a
parameter that isn't known is a 400, so nobody is misunderstood because of a slip. `deploy/`'s tunnel answers 404 to all of `/operator` from outside; whoever has another proxy in front should do the same.

| Request | In | Out |
|---|---|---|
| GET /operator | | `{"requests": [{"method", "path"}]}`: all of these |
| GET /operator/backup | | `{"backups": [..], "restored": ..}`. Of each backup: `to`, `state` (`well`, `strangers`, `damaged`, `lacking`, `first backup`, `comparing`, `failing`, `behind`, `refused`, `starting`), `life`, `safeAt`, `secondsAtRisk`, `bytesAtRisk`, `trouble` with `troubleSince`, `why` if it is refused or not clear yet, `waitsForAccount` with an account whose new files are still on their way, `strangers` with up to 20 names there that aren't from this server, `lastDay` with the bytes that were `sent` and `removed` `from` one time `until` another, and the ten accounts that brought the `most` of it, each with `account` and `bytes`, `damaged` with how many things the server's own disk doesn't give any more and the backup has, and `damages` with up to 100 of them, `lacking` and `lacks` for those that the backup never had. Each has `why`, `since`, and `account` with `file`, `blob`, `rows` or `lost`, or else `checkpoint`; a `lost` one also `wholeAt`, and one of `BACKUP_LET_GO` has `letGo`, `comparedAt`, and counts since the start. `restored` is `null`, or after a restore `of`, `at`, `lostFrom`, `lostTo`, `accounts`, `accountsLeft`, `found` with a `did`, `what` and `at` for each account that has left or changed, and `notWhole` with an `account`, `did` and `wholeAt` for each that is off as it lacks something. [BACKUPS.md](BACKUPS.md) says what to do about them |
| POST /operator/identity | `did` (or a handle), `do`, `send`, `recoveryKey`, `anyway` | what is, or would be, done about this account's DID, below. Without `"send": true` nothing is sent and nothing changes. `recoveryKey`, a `did:key` whose secret the owner keeps, gets the first place among the keys that can change the DID: for owners on a server that sends no mail, who can't have that signed themselves |
| POST /operator/identities | `do`, `send`, `pause` (milliseconds after each account, 500), `anyway` | begins a round through all accounts, and answers at once, as the next. 409 `RoundUnderWay` if there is one. Besides it has `addressesBefore`: `{address, answers}` for each of `DIAMONDBACK_HOSTNAMES_BEFORE`, by what com.atproto.server.describeServer says there. `answers` is `this server`, `another server` (it goes by the old name itself), `something else`, `nobody` or `not known` |
| GET /operator/identities | `is`, `limit` (100, at most 500), `cursor` | `{server, before, alsoRanAs, round: {do, send, state, began, ended, why, again, accounts, seen, minutesLeft, counts}, found, cursor}`: how far the last round is, how long it still takes at most (with `DIAMONDBACK_PLC_OPERATIONS_AN_HOUR`, if that is set, in mind), and what it has found at each account that isn't right. `state` is runs, waits (for the directory: `why`, `again`), stands (until `go-on`) or over. `is` picks those of one kind |
| POST /operator/identities/stop, /operator/identities/go-on | | the same without `found`. 409 `NoRound` |
| GET /operator/yubikeys | `account` (a DID or a handle), or `cursor` | `{"set", "accounts": [{"did", "handle", "email", "keys": [{"id", "name", "added"}], "unreadable", "shut"}], "cursor"}`, where `unreadable` and `shut` are only there if they are true: who has a YubiKey, or the keys of one account. `shut`: the account couldn't be read when the server began, and nobody gets in there before it begins again. `set` is whether this server can ask Yubico. If it is false, none of them can sign in with their password |
| POST /operator/yubikeys/remove | `account`, `key` (the first 12 letters of its codes; without it all go) | `{"did", "left"}`. For somebody who has lost theirs. All sessions and apps of the account are signed out, and app passwords stay. After the last one the password alone is enough. The log says that it happened |

With `send`, both answer 409 `ServerStillThere` if `another server` is at an address from which accounts would be moved: these data may be a copy of its data. And nothing is sent if the directory's answer for a DID has no `ETag` with the CID of its last operation, as the directory may not look at `If-Match` then: 409 `DirectoryWithoutIfMatch`, or the round `stands`. `"anyway": true` goes on all the same.

`do` is `renew`, if nothing is said: what follows from another `DIAMONDBACK_HOSTNAME` or `DIAMONDBACK_ROTATION_KEY`. `publish` does that, and puts the account's keys into the directory if that has others or none. `rekey` does that, and gives the account new ones.
DESIGN.md, "Another address, and other keys", has what each means. About an account the answer is `{did, handle, is, changes, differs, home, said}`. `changes` and `differs` have `{what, from, to}`: what the DID says, and what it is to say. `is` is one of these:

| `is` | |
|---|---|
| `right` | the DID says what this server says |
| `would change`, `changed` | see `changes` |
| `differs` | something in the DID isn't as it is here, see `differs`. With another signing key nothing is changed; `publish` puts ours back |
| `elsewhere` | it lives at another server, `home`. Never touched |
| `ended`, `unknown` | it was ended, or the directory doesn't have it |
| `locked` | none of its rotation keys is ours, or its last operation has something in it that we don't know |
| `its owner's` | a did:web whose document isn't right. `differs` has what its owner has to change |
| `refused` | the directory's word, in `said` |
| `overtaken`, `busy`, `too often` | somebody else has changed it at that moment or is at it, or the directory takes no more operations for this DID for now. A round tries it again |

## Where cocoon differs on purpose

From cocoon's own `allow.yaml`, for M1. "Reference" means that the entry must not match our side.

| Entry | We follow | Why |
|---|---|---|
| one-op-per-path | cocoon | relays refuse a frame that has one path twice; it is in INTERFACES.md |
| create-at-a-taken-rkey, write-conflicts | cocoon: 400 "invalid write: a record already exists at X", "no record to update at X" | the reference answers 500 to a client's mistake |
| delete-missing-record(-event) | cocoon: 200, and a commit without that op | the reference answers 500; for `repo::apply` the delete of a missing record does nothing |
| bad-upload | cocoon: 400 | as above |
| unknown-path, wrong-method-on-well-known | cocoon: JSON 404 and 405 with `Allow` | the reference shows Express's pages |
| allow-header-of-* | reference: no `Allow` with XRPC's 400 for a wrong method | the header belongs to a 405 |
| own-banner, own-version, block-order-*, small-car-not-compressed, long-query | our own | not part of the contract |
| forwarded-host | cocoon: Host only | the answer goes by the name that was asked for, and by nothing else |
| limits-before-the-service-token | cocoon | whoever is over a limit should cost us nothing more |
| writes-while-deactivated | reference: 401 `AccountDeactivated` | |
| token-alg, token-typ, token-ids, session-id | reference: HS256, `at+jwt`, no `sid` | |
| token-from-before-a-takedown, token-from-before-a-new-password, token-of-ended-session, token-of-deleted-account | our own: an access token goes on after deleteSession until it expires, but not after a new password, a takedown or its end: "Where we differ from both" | |
| future-cursor | reference: `FutureCursor` | |
| list-repos-cursor | reference: `<ms>::<did>` | |
| admin-reads-* | reference | |
| own-host-documents, head-on-well-known | reference: 404 | cheap to change if someone needs them |
| handle-lookup-failed | cocoon: 500 | a network fault isn't "no such handle" |
| (no entry) getServiceAuth for getServiceAuth itself, and for createAccount at this very server | cocoon: 400 "may not generate auth tokens recursively", "may not generate createAccount tokens for this server" | a token has to be for one method of another server, and a DID that has an account here needs none to come here |
| (no entry) getServiceAuth for createAccount, by who is taken down | cocoon: a token | whoever is taken down has to be able to move |

## Where we differ from both

Cocoon alone has createAgent, so here is what differs from cocoon there.

| What | We | Why |
|---|---|---|
| An agent's address | none. Cocoon: `<handle>@agents.invalid` | nothing can be sent where there is nothing, by a program from before this one neither |
| An agent's getServiceAuth for createAccount, or for every method | 403. Cocoon: a token | with it another server takes the DID in as soon as the directory names that one |
| createAgent while it is off | 501 `MethodNotImplemented`. Cocoon: 403 | whoever has turned nothing on has no such method |
| createAgent, for an app with `transition:generic` or `rpc:*` | 403 `ScopeMissingError`. Cocoon takes the first | the page says nothing of it, and what the app makes stays when the app is gone. It is as with a token for createAccount |
| The limit for an hour | an hour from the first one on, in memory. Whatever has got as far as the directory counts, also if no account came of it | the directory forgets no DID |
| The account and the record | come in one batch | there is no moment with one and not the other |

The reference's or cocoon's side is here only where a client may want to know it.

| What | We | Why |
|---|---|---|
| A body in chunks: a size of more than eight digits, zeros in front included, as in `000000005` | 400, and the connection ends, on purpose. So it does for blanks before the `;` of an extension (`5 ;x`), which RFC 9112's grammar allows | a proxy in front of us has to read a size as we do, and nobody writes one like that. Eight digits say 4 GiB, and that for one chunk |
| `atproto-proxy` for a service that the settings don't name | 400 "this server doesn't pass requests on to that service", unless `DIAMONDBACK_ANY_SERVICE=true` | Bluesky's app names the real AppView with every request, and nothing goes there before the operator says so |
| `atproto-proxy` for a did:web that has no document, whatever the reason, or a DID of another kind | 400 "could not resolve proxy did" (cocoon: the same) | the mistake is the client's, and nobody learns from us where a name leads |
| A method below `com.atproto.` that nobody here knows, but for `com.atproto.label.*` | 501 `MethodNotImplemented`, and it goes to nobody else | such methods are for the server that has the account (crates/server/DESIGN.md) |
| getPreferences for another AppView, by who is taken down | 400 "Bad token scope" | it is what every other method of app.bsky says to them |
| putPreferences for another AppView | goes on, with its body | as for every other method that goes on |
| getFeed: a `feed` without a collection or a record key | 400 "feed must be the URI of a record". The reference: 500 | the mistake is the client's |
| getFeed: a feed's record whose `did` is no DID, or that has none | 400 `UnknownFeed` "could not resolve feed did" | the lexicon has this name for it, and a token has to be for somebody |
| What an account has just written, in the AppView's answers: which of it | the profile, and what is new among the last 20 posts, by key. None that is taken down, or that its lexicon refuses | there is no index by rev, which would cost every write something |
| The same, if there are only likes and the like | the AppView's answer, with its `atproto-repo-rev`. The reference sends the same without that header, and with `Atproto-Upstream-Lag` | nothing was added |
| The same, if the AppView's answer isn't what its lexicon says | is looked at only as far as we need it. The reference then adds nothing | to check a timeline costs more than to make it |
| The same: what new posts quote | one getPosts for all quoted posts, and no more than three questions for feeds and lists. With more the AppView's answer goes on as it is, and so it does if more than 16 are being read, 4 for one client | one request of a client shouldn't be many of ours |
| registerPush and unregisterPush for a service that the settings don't name | 400 "this server doesn't pass requests on to that service", unless `DIAMONDBACK_ANY_SERVICE=true` | as with `atproto-proxy` |
| A request that goes on, and getServiceAuth, with a session from before its account was taken down | 401 `AccountTakedown`, also for what somebody who is taken down may still do: createReport, `tools.ozone.inbox.*`, and a token for createAccount elsewhere | a takedown counts from its first moment, also for what goes on to others. **To appeal or to leave, the app signs in again** with createSession and `allowTakendown: true`, as Bluesky's does, and that session can do both |
| getServiceAuth for `com.atproto.space.*`, `com.atproto.memberspace.*` and `com.atproto.managedspace.*`, with any app password, and for an app with OAuth on | the same 400 as in the row about `com.atproto.admin.*` | with such a token a space's host hears from the account that it has written there, or that credentials don't count any more. Servers send that with the account's key. App passwords get into no space, and an app only by a permission that says so |
| getServiceAuth without `lxm`, with an app password, privileged or not | 400 "insufficient access to request a service auth token for every method. lxm must name one" | a token can't say what it isn't good for, and there are methods that such a password gets no token for |
| getServiceAuth for `com.atproto.admin.*`, with any app password | 400 "insufficient access to request a service auth token for the following method: X" | an app password isn't for what a moderator may do |
| getServiceAuth for app.bsky.actor.getPreferences at this very server, with any app password, and for an app with OAuth on | the same 400. For any other `aud` there is a token | as in the row above |
| An answer of another server | has `X-Content-Type-Options: nosniff` and `Content-Security-Policy: default-src 'none'; sandbox` | what another server says is never a page of ours |
| A request that goes on: how long, and how many at once | 120 s in all; 512 with a session, 32 for an account and 64 for an address, and 128 without; nobody more than an eighth of what is free. Else 503 | each takes a connection and memory for as long as it goes on |
| The body of a request that goes on | 10 MiB at most (`DIAMONDBACK_PASS_LIMIT`, in bytes), else 413 `PayloadTooLarge` "request entity too large". If its client keeps us waiting for 10 s, or in all for more than 10 s and a second for each 16 KiB that came: 408 `RequestTimeout` "The body came too slowly". Time in which this server itself stood still doesn't count. Neither holds for bodies up to 64 KiB, which are here before anybody is asked | no lexicon says one. All of these bodies are JSON but for a video's, which apps send to the video service themselves. A body that doesn't come keeps a place from others |
| getRecord of a repository and resolveHandle of a handle that aren't here, for whoever isn't signed in | others are asked for it, unless `DIAMONDBACK_LOOKUPS_ACCOUNTS_ONLY=true`. Then 400 "Could not locate record" and "Unable to resolve handle", and nobody is asked, neither the AppView nor DNS nor the handle's own server. A token that isn't good hears what it hears at every other method. Whoever is signed in is served as before | whose server stands at home may not want that it asks others because of strangers |
| getRecord of a repository that isn't here, with `atproto-proxy` | the header counts for nothing | only somebody with a session may choose a server that we ask |
| A request that goes on, and getServiceAuth, with the session of an account that is gone | 400 AccountNotFound "Account not found". The reference: 500 | there is no key to sign with, and that is no mistake of ours |
| An error of another server | has no `ETag` | it goes on as it comes, so there is no tag of all of it when it begins |
| A U+FEFF at the start of a text or a key, in what getRecord and listRecords answer | stays | without it the JSON isn't what the CID is of |
| listRepos: how large a page is | it ends early, with a `cursor`, once it has some 256 KB. With DIDs of 100 characters on average 1,000 still fit, so did:plc never gets there | a DID can have 2,048 characters, so an answer to anybody could have 2.3 MB |
| getBlocks: how many blocks one request may name | 100 different ones, else 400 InvalidRequest "at most 100 cids per request" (cocoon says the same at 1,000) | each is looked for before the answer starts. Of the public clients that we know hydrant asks for the most at once, 100; others for 20 or 50 |
| getRepo, getCheckout, getBlocks and sync.getRecord over 256 KB: how many at once | 256, and 16 for one client (an IPv4 address or an IPv6 /64), else 503 NotEnoughResources with `Retry-After: 1` | each takes memory for as long as somebody reads it |
| Whom a request counts for, in limits and places | an IPv4 address or an IPv6 /64: the peer's, or if `DIAMONDBACK_CLIENT_HEADER` names a header, the address in that. If it isn't there once, with a single address: 400 InvalidRequest "The proxy in front of this server doesn't say who the client is", but for `/xrpc/_health` | only the operator knows which header the proxy in front writes. If one that sends none counted as the client, all visitors would be one |
| getBlob and the CAR files: `Cache-Control` | `private, no-transform` | Cloudflare, which may stand before us, rewrites e-mail addresses in `text/html` and `application/xhtml+xml` by default, unless this header [says no](https://developers.cloudflare.com/waf/tools/scrape-shield/email-address-obfuscation/), and then a blob doesn't match its CID. It is meant for those in between, so our own gzip may still pack a CAR file |
| listRecords: how large a page is | its records have at most 1 MiB of JSON, unless it is a single one; then `cursor` leads on. It also ends early after 300 records or 4 MiB of them if many are taken down, and may then be empty with a `cursor` | an answer stays in our memory for as long as somebody reads it. A client that goes on until there is no `cursor` gets every record once; one that stops at a page with fewer than `limit` misses some |
| The value of an `ETag` | `W/"<length in hex>-<27 characters>"` as in the reference, but the characters are of `hash::TagKey`, under a key that each process draws. So after a restart whoever asks with an old tag gets the whole answer once | the reference takes the SHA-1, which costs 3 ns a byte, more than making the answer. **What two answers with the same tag could do:** a client that has one of them hears 304 when it asks for the other at the same URL, and keeps what it has until the answer changes again. Nothing else reads a tag, and nobody gets wrong bytes. For any two answers of the same length and up to a megabyte the chance is below 2^-83, also if somebody chose them, as nobody outside knows the key and a tag doesn't show it. With another length the tags always differ |
| Compressed answers | none for the methods whose answer has a token, a password or an invite code. deflate and br aren't spoken. A CAR below 1 KiB stays as it is, and so does a blob that is a text | the length of a compressed answer says something about what is in it |
| A request's body in br | 415, as for any coding that we don't know | the reference unpacks a blob or a repository that comes so, but not JSON. We have no decoder for it |
| A blob or a repository that isn't what its `Content-Encoding` says | 400, as for JSON | the reference says 500 there. The mistake is the client's |
| A Content-Type without a `/` | "Request encoding (Content-Type) required but not provided", always | the reference looks it up as a file's extension in a table of 1,000 (`application` is `application/x-ms-application`) and says "Wrong request encoding" to all but `json`, whose body it then doesn't read. So such a request fails in both. Only an upload as `png` would pass there |
| `/.well-known/atproto-did` | `text/plain`, as the handle's specification says | the reference sends `text/html`. No browser should take a line of text for a page |
| `POST /xrpc/_health` | 405 with `Allow`, as on every address that isn't a method's | the reference says 400 "invalid xrpc path" |
| Sign-in for apps (OAuth) | off, unless `DIAMONDBACK_OAUTH` says `true` for any app, or names those that may sign in: every address of it is 404, and no method takes an app's token. An app that isn't named then, or is in `DIAMONDBACK_OAUTH_REFUSED`, hears 400 `unauthorized_client` at `par` and `token`, and a person who follows its link sees a page that says so. crates/server/OAUTH.md says what it is, and where it differs | the reference always has it, for any app |
| `/oauth/par`, with OAuth on | needs a DPoP proof. Takes 10 permission sets (`include:..`) at most. Refuses `form_post`, `prompt=create`, apps whose name has a port, and more than 100 redirect URIs. The reasons are in our words, the errors' names are the reference's | the profile asks for a proof, and it comes before we fetch an app's metadata. OAUTH.md, "Differences from the reference", has all of them |
| `/oauth/authorize`, with OAuth on | one page without a script or a picture. It asks for the password each time, shows the app's address and never the name or picture that the app gives itself, and has no list of accounts, no sign-up and no reset of a password. An app that names an account (`login_hint`) gets that one or none | so nothing stays in the browser, and there is no script to trust. OAUTH.md, "The page" |
| An authorization request of an app | isn't bound to the browser that opened it first | the reference sets a cookie for that. Without one somebody who sees the authorize URL in its five minutes can open it too, and sign in to an account **of their own**. OAUTH.md says what comes of it, under "Not answered" |
| `/oauth/token` and `/oauth/revoke`, with OAuth on | a wrong verifier, key, app or redirect URI leaves a code good. `revoke` without a proof is 401. A new password ends what apps have. An app may ask for tokens 100 times an hour and 1,600 times a day, and all of an account's together three times as often, then 429 | whoever sets a new password expects that nobody else is in from then on. OAUTH.md, "Differences from the reference" |
| Apps that sign (`private_key_jwt`), with OAuth on | with ES256 alone. A key that the app took out of its list gets no new token, and ends nothing; another of its keys ends the grant. An assertion that comes twice is `invalid_client` | every client has to have ES256 by the profile, and `invalid_grant` would have an app forget the person. OAUTH.md, "Clients that sign" |
| Permissions for spaces (`space:..`), with OAuth on | an app may name 10 types of spaces and permission sets together that have to be looked up, and hears at `par` if one can't be had. The page shows a type by its name and never by its title, and an account that isn't here by its DID alone | each takes up to three questions to hosts that the app has chosen. A title is a stranger's text beside a password field. OAUTH.md, "Spaces" |
| Client attestations and delegation tokens (com.atproto.space.authorizeSpaceSync) | refused if they were made before the server's start, with 5 seconds for clocks that differ: 400 `InvalidClientAttestation` or `InvalidDelegationToken` ".. is from before the last start of this server, which can't say whether it was used". The app's metadata have to name their own URL, which has to be https. They needn't be such that the app could sign in here | they are good once, and which ones came is in memory only. Whoever asks for a credential makes new ones for each try |
| admin.getSubjectStatus for a record in a space | the operator's password gets its CID, and that it isn't taken down. The moderation service hears 400 `NotFound` "Subject not found" | nobody can take such a record down, and nothing in a space is the moderation service's business |
| Spaces | off, unless `DIAMONDBACK_SPACES` says `true`: 501 `MethodNotImplemented`, as for a method that nobody here knows | with it this server asks others for keys and tells them of writes |
| A write in a space whose authority lives elsewhere: when the answer goes out | at once. The space's host hears of it right after, and again and again for a day if it can't be reached | the reference answers after that. A client shouldn't wait for somebody else's server, and what has a row isn't lost |
| A write in a space whose authority has moved from here to another server | the new server hears of it, as soon as the account here is off and its document names another one | a write should be known where the space is now |
| notifyRepoUpdate about a space whose authority was here and lives at another server by now | 503 `SpaceMoved` "The authority of this space lives at another server by now. Its DID says at which". While the authority is off and still lives here it is taken | after a 200 the new server would never hear of the write. After a 503 the writer's server tries again, and finds the new place once its copy of the DID's document is old. Ours fetches the document anew after the first try that failed, and before that if the one that it has is older than ten minutes |
| importRepo into somebody else's space | that space's host hears the new rev | until the next write the host would have a rev that nobody can find any more |
| space.notifyRepoUpdate for a space that doesn't exist, or was deleted | 403 `Forbidden` "Repo is not authorized to write to the space", as for one in which the DID may not write | which spaces there are is nobody's business |
| space.authorizeSpaceSync, if the app that manages a space gives no answer | 400 `SpaceNotFound`, as for whoever may not read. Each such answer goes out after 4 seconds, and the app has 3. Who is told of writes stays that | the reason is the one before |
| What syncers are told of writes, if they can't keep up | of each writer in a space only the newest waits. It names the rev before it (`prevSpaceRev`), so a syncer sees that it has missed some, and asks for listWriters. 1,000 may wait for the spaces of one authority, and 10,000 for all | there has to be an end to it, and a busy space mustn't keep all others waiting |
| `notify.endpoint` | only the server of it is kept, `https://` and a name in DNS, perhaps with a port, and up to 300 bytes. Another one is `RegistrationNotConfirmed` | the rest counts for nothing in the reference either |
| Who may be told of writes | 200 for each space. When they are all taken a new one gets the place of one whose time is over, or else of somebody whom the policy doesn't name, from the server that has most, which is told that its time is over. If all are there for people whom the policy names, a stranger gets the credential and isn't told of writes. The lexicon has no word for that | each write is a request to each of them, and nobody should keep others out |
| A credential for a space that was deleted and made again | 401 `CredentialRevoked` if it is older than the new one, where the authority lives here. Another server can't know | the new space may have other members |
| A deleted space | says so for 7 days, and counts among the 10,000 that an account may have until then. After that it's as if it had never been | syncers are told for 3 days, and one that comes later asks for a credential and hears it then |
| space.notifyCredentialsRevoked for an account that has nothing in the space | nothing, and nothing is kept | such a credential opens nothing there, and whoever has a DID could fill the room for all others |
| Members and writers | a DID of a member or a writer may have 300 bytes. 20,000 members and 50,000 writers | did:web has 269 at the most. A change of the policy can write a record for each member at once |
| `data` in notifyRepoUpdate and importSpaceMeta | has to be 32 bytes, a digest | the lexicon says only that it is bytes |
| importSpaceMeta: what belongs to a policy, and a policy | up to 8 values, and 4,096 | a member has three. Each byte of a file could be a value of 32 bytes in memory |
| space.importRepo: an app that may import into no space at all | 403 `ScopeMissingError` that names any space, before the file is read | a file can have 900 MB |
| space.putRecord and clearRecords, for an app without a permission | the error names both `create` and `update`, or `collection=*`, whatever there is | otherwise it says whether there is such a record, or any |
| importedBlobs in server.checkAccountStatus | without those that only records in spaces name | any app may ask for it. A tool that compares it with `expectedBlobs`, which never counts them, would wait for ever |
| `/account`, with OAuth on | the apps that somebody has let in, with a button to end each. It takes the password each time | the reference has a page with devices, address, handle and deletion too. Those are XRPC methods here |
| `/.well-known/oauth-authorization-server`, with OAuth on | names only what we have: ES256 for clients' proofs and assertions, no `form_post`, no request objects, no `create` prompt | every client has to have ES256 by the profile, and no client has to use the others |
| A preflight for `/.well-known/oauth-authorization-server` and `/oauth/jwks` | 204, as everywhere | the reference says 200 for these alone. A browser takes either |
| `/.well-known/oauth-protected-resource`: headers | of CORS's only `Access-Control-Allow-Origin` | the reference adds `Access-Control-Allow-Method`, which is no header, and `-Headers`, which only counts in the answer to a preflight |
| The DPoP scheme at a method | `algs` in WWW-Authenticate is `ES256` alone. No `DPoP-Nonce` with OAuth off | we take no other, and with OAuth off no proof at all |
| getServiceAuth for an app, with OAuth on | no token without `lxm` or for `com.atproto.admin.*`, whatever the app was allowed: 400 `InvalidRequest` "insufficient access to request a service auth token for the following method: X", or ".. for every method. lxm must name one". For `com.atproto.server.createAccount` only if the app was allowed a scope with that very name, `rpc:com.atproto.server.createAccount?aud=..`. Then the page has said, first of all and marked, "Open an account with your identity on any other server. That is how an account moves away". `transition:generic`, a scope for all methods and a permission set don't do. At the reference `transition:generic` does | an app gets nothing of which the page says nothing on which somebody allows it. With such a token alone an app can open an account elsewhere for this DID, which stays off, since the DID still names this server. To take the account away it needs `identity:*` too, which is marked as well, and the code from the owner's mail |
| A service token for this very server that an app asked for, with OAuth on | has a claim `grant`, which names what the app was allowed. Once that is gone, over, or from before a new password, the token is refused: 400 `ExpiredToken` "Token has been revoked" | an app that is out should be out at once. OAUTH.md, "What a token leaves behind" |
| What an app may write, with OAuth on | an applyWrites without a write needs `repo:*?action=update`. An app that deactivates the account ends no other app and no app password | an applyWrites without a write makes a commit all the same. What else has got in is the owner's to end |
| How much an app may ask for, with OAuth on | 100 collections, types and methods together, in 8,192 bytes. More is `invalid_scope` | somebody has to read the list. The most that we have seen an app ask for is 88. OAUTH.md, "Scopes" |
| How large a commit may be | its CAR in the event has at most 2,000,000 bytes, else 400 "Too many writes. Max event size: 2MB" | the lexicon (`blocks`, maxLength) and relays count the whole CAR, which has some 40 bytes for each block beside its content |
| describeRepo: how many collections it names | 2,000 at most, the first by key. No sign that there are more | the lexicon has no cursor, and 2,000 names can be 640 KB |
| How many values a JSON body may have, in all its objects and arrays together | 4,096 for methods that take a few named fields and for OAuth's (a form there: as many parameters), 16,384 for createInviteCodes, 262,144 for records and preferences. Else 400 SyntaxError "Input has too many values" (OAuth: `invalid_request`) | a value can take a hundred times as much of our memory as its text. We know of no client that comes near: what these methods take has some 20 values, and no list of accounts that fits into 150 KB has more than 16,384 |
| Wrong passwords of the operator | ten in an hour for each client (an IPv4 address or an IPv6 /64), at all methods together that take it. After that 429 `RateLimitExceeded` for whoever sends one from there, also the right one, until an hour after the first. Requests without one go on. `DIAMONDBACK_RATE_LIMITS=false` turns it off | this password is good for everything, and many methods take it |
| getAccountInviteCodes with `createAvailable` | makes no codes | the reference makes some if its operator sets `PDS_INVITE_INTERVAL`, which is off by default. We have no such setting |
| getAccountInfos: how much one answer may have | 400 InvalidRequest "Too many uses of invite codes for one answer. Ask for fewer accounts at once" over 100,000 uses, but never for a single account | each account shows all uses of the code that it came with |
| createInviteCodes: how many codes one request may ask for | 5,000 in all, else 400 InvalidRequest "Too many invite codes. Maximum is 5000 at once." | all of them are in memory at once. `useCount` has no limit |
| Service tokens: when the issuer's document is asked for again | after an `alg` that isn't its key's too, if some key could have it | somebody may have moved to a key on the other curve |
| Service tokens: how often that is | once for each request, 10 times a minute for each DID, 300 times a minute for all. After that the document that we have decides. A DID that we know nothing of is always asked for | plc.directory might block a server that asks too much |
| createAccount: when others are asked | after everything that we can see for ourselves: the token's claims, the code, the form of all input, and what is taken here. So with several mistakes in one request the first in our order is told | nobody should have us ask others for a request that can't succeed |
| Changes of a did:plc: updateHandle, requestPlcOperationSignature, signPlcOperation, submitPlcOperation | 400 "This server changes no DIDs in the PLC directory", unless `DIAMONDBACK_PLC_WRITES=true` | as with new DIDs: what goes there can't be taken back |
| updateHandle, admin.updateAccountHandle for an account whose DID names another server | 400 "This account's DID names another server, X, so its handle is changed there" | the reference changes it in the directory. Whoever has moved away does that at the server where the account is now |
| signPlcOperation: `rotationKeys` | has to have one to ten different keys of secp256k1 or P-256, or it is a 400 | the reference signs any list. With an empty one nobody could ever change the DID again, and the specification of did:plc wants each key once |
| submitPlcOperation, activateAccount: another signing key or KEM key | the one that was reserved for this DID is taken, and the account has it from then on | the reference refuses all but the one that the account has, so there nobody but the operator can change it, with a script |
| createAccount: a `did` that no account can have | 400 "An account can't have this DID: X. ..", before anybody is asked: other methods than plc and web, a did:web with a port (443 too) or a path, with capital letters, of a name that nobody can have, and the server's own | the specification of DIDs. Others couldn't find such an account, or would take it for another |
| createAccount: `recoveryKey` that is the server's own | 400 "The recovery key is one that this server has. .." | no key may be in a DID twice |
| requestPlcOperationSignature, signPlcOperation and submitPlcOperation for a did:web | 400 "X isn't in the PLC directory, so its owner changes its document" | the reference mails a code, and then the directory's words, that it doesn't have the DID, are the answer to the second |
| Two changes of one account's identity at once | the second: 400 "Another request is changing the identity of this account" | in the reference both go to the directory, which refuses the one that comes later, since both follow on the same operation |
| updateHandle to the handle that the directory has already | nothing is sent there. Our row and the event as ever | nothing would change there. This is what a client sends again when an answer was lost |
| A change of a DID that the directory doesn't answer to, or with 5xx | we ask once more what the last operation is. If it is ours all goes on, else the client gets the first failure | the directory may have the operation although its answer was lost, and then our row has to follow |
| signPlcOperation: when the code is used up | with the answer that has the signature. A directory that doesn't answer, and a request that is wrong, leave it as it is | the reference uses it up first, so whoever hears 502 since the directory was away needs another mail |
| signPlcOperation: a member that no operation can have so | 400 "verificationMethods isn't as an operation has it", and the like, before the code is looked at | the directory would refuse it later |
| signPlcOperation and submitPlcOperation for an account that isn't here any more | 403 `AccountNotFound` "Account not found" | there is no key to sign with |
| requestPlcOperationSignature at a server that sends no mails | 400 `InvalidRequest` "This server sends no mails, so nobody can get a code from it. Its operator can put a key of yours into your DID instead, and with that you can move" | whoever wants to leave would otherwise wait for a code that never comes |
| requestPlcOperationSignature: how often | as every method that sends a mail | it is one |
| reserveSigningKey and reserveKemKey: how many | 60 an hour for each client, and 10,000 kept in all: the next takes the place of the oldest | whoever asks needs no login, so there has to be a limit |
| Who gets a reserved key | the account that createAccount makes for the `did` that it was reserved for. It is gone then. One that was reserved without a `did` goes to nobody | for a key without a `did` nobody can say whose it is: a document that names it proves nothing, as anybody can put any public key into theirs |
| importRepo: the repository of another DID | 400 "this is the repository of another DID" | its records are another's, and what they say of themselves by DID would be wrong here |
| importRepo: a file that is no CAR, that lacks a block of the tree, or with a block that isn't what its CID says | 400, with what is wrong | the reference: 500 for most |
| importRepo: the commit | always a new one with the account's key here, with a `rev` after the old server's if that isn't more than 5 minutes ahead of our clock | whoever checks signatures can take the repository at once |
| importRepo: how much | with it the account's records and rows may take what `DIAMONDBACK_ACCOUNT_DATA` says: a twenty-fifth of the disk if nobody has set it, from 500 MB to 10 GB. The numbers here are for 10 GB. Life-like records take 1.5 times their file, so that is a file of 6.5 GB with some 18 million of them. Else 413 `PayloadTooLarge` "This repository is too large to be imported here: it would take 33509 MB with all that belongs to it, and an account may have 10000 MB", and that is clear before the first of its records is written. A file longer than those 10 GB is refused before it is read, "its file may have 10000 MB at the most", and so is one with more than 23 million blocks or a record of more than 2,000,000 bytes. **While the account is active** a file may have 400 MB, as it costs the points for writing: else 413 "This repository is too large to be imported into an account that is active: its file may have 400 MB then. Deactivate the account (com.atproto.server.deactivateAccount), send the file again, and activate the account when that has answered". 20 an hour for each password of the account and 40 for all of them, one at a time for it, 8 may wait, 2 of them from one client, and 8 larger or slow ones may be here or on their way: else 503. An account that isn't active yet has points of its own for it, 100,000 an hour and 200,000 a day for each password and twice that for all of them, which as much fits into as an account may have; a smaller setting gives fewer. If the disk has no room for the file and two and a half times as much, or later for all that is to be written, beside `DIAMONDBACK_KEEP_FREE` and what other imports are still going to write, it is a 503 "This server's disk has no room for a repository of this size: it lacks N MB for this one" | one large import shouldn't keep everybody else from writing, or take the disk. Whoever comes through a tunnel or proxy has the limit of that for each request: 100 MB at Cloudflare, some 300,000 records (PUBLIC.md). A longer file can come in pieces, or this server fetches it (above) |
| createRecord, putRecord, applyWrites, putPreferences, records in spaces and importRepo when the account is full | 400 `AccountDataFull` "This account's records and settings may take 10000 MB here, and they do. Delete some to make room: it is there when the server has written the account's file anew, within a week." The number is that of `DIAMONDBACK_ACCOUNT_DATA`. Deletes, sign-ins and all else go on, and so does an import that makes it smaller. **An account that has more than that already**, as from before this server had the limit, keeps it and is full. The same error, "Too many of this account's records have long keys that differ only at their ends", comes when what the server has in memory of the account's keys whenever it reads them would be more than half of `DIAMONDBACK_FILES_MEMORY`. With the longest keys that there can be that takes 600 MB of them. An import of these is a 413 | the reference has no such limit. Without one, whoever has an account can fill the disk in a few weeks, however little they may write in an hour. The lexicons have no name for the error. 400, since to try it again helps nobody |
| importRepo with a file that comes slowly, while all 8 places are taken and somebody else wants one | the slowest that has brought less than 256 KiB in a second for the last minute (or since its begin, after 30 s; after 5 s if this account or this address gave up a place in the last hour before its file was there) ends with a 503 `NotEnoughResources` "The file came more slowly than 256 KiB in a second, and others were waiting for its place. Send it again over a faster connection, or when fewer are waiting", and its file has cost its points. As long as nobody waits it may be as slow as 16 KiB in a second. With 2 Mbit/s the largest file that Cloudflare's tunnel takes, 100 MB, comes in six and a half minutes, so few are slower. **But whoever is can be put out again and again while others wait** | there are only 8 places, and a file can take hours |
| An import that is under way when the account gets a new password, is taken down, or its takedown ends | it ends there, with a 400 `ExpiredToken` "Token has been revoked" or what a takedown says, also while its file is still coming. Nothing of it is there. **The account isn't activated by that** | whoever has put somebody out sees nothing new of them |
| activateAccount for an account that an older version of this server has left with half of an import | 400 `InvalidRequest` "The repository isn't whole: an import of it has begun and hasn't come to its end. Send the file with com.atproto.repo.importRepo again, and activate the account when that has answered". Not if the account got a new password since that import began | that version wrote a large import in parts, and a kill left some of them. This one writes it at once, so whatever ends an import leaves the old repository. An account that somebody activates while its import is under way has the old repository, and then the new one |
| checkAccountStatus and listMissingBlobs for a large account (over 2,000 records or blobs) | each once at a time for an account, else 503 `NotEnoughResources`. The answer says how it was when the request began | both read all that an account has, and let others go first every 20,000 records or blobs |
| importRepo for an account that is active | one #sync at its end, and no #commit | whoever follows the account has to hear that all of it changed |
| uploadBlob: a service token of a DID that has no account here | 403 `AccountNotFound` "Account not found", whatever else is wrong with its signature, issuer or audience | so nobody is asked for a document that nobody needs |
| uploadBlob: uploads that no record refers to yet | each password of an account (its own, an app password, an app's grant) has at most 1,000 of them and 20 times the largest size, and all together have twice that, else 400 `TooManyBlobs` "Too many blobs were uploaded that no record refers to yet. They are deleted after 6 hours." That is what happens to each, and to upload it again begins the 6 hours anew. **They also go at once when their password ends**: with a new one, a revoked app password, or a takedown of the account. What a revoked app password has used up of the day's 1,000 uploads stays used, see "All other methods that write". A record that then names one gets `BlobNotFound`, and the app has to upload it again. With less than `DIAMONDBACK_KEEP_FREE` (1 GiB) left on the disk: 503 `NotEnoughResources` | uploads alone shouldn't fill the disk. The lexicon says "The blob will be deleted if it is not referenced within a time window (for example, 6 hours)", so a client has to expect that |
| uploadBlob for an account that isn't active, of a blob that one of its records names | doesn't count among the 1,000 uploads of a day, nor among the points for writing. It has points of its own, 25,000 an hour and 50,000 a day for each password and twice that for all of them. Whether it is one of those is known only once it is here. If it isn't, it counts as ever, and may be a 429 then. **What one account can cost so:** what its records name, 50,000 files of `DIAMONDBACK_BLOB_LIMIT` a day at the most, which is 260 GB with the usual 5 MB, and never more than `DIAMONDBACK_ACCOUNT_BLOBS` in all, if that is set, or than leaves `DIAMONDBACK_KEEP_FREE` on the disk. An operator who gives invite codes to strangers should set the first of these two | somebody who has posted pictures for years brings thousands when they move here, and the account isn't in use anywhere until they are here. Tools go on without what is refused. So send the repository first, and then the blobs |
| uploadBlob: the type of a file that one of the account's records names already, if its first bytes don't show it and the request says `*/*` or `application/octet-stream` | what the record says, and the reference keeps what the request says | tools that move accounts send files without the type that the old server had for them. Captions, drawings and other files without a signature lost it by a move |
| uploadBlob of more than 8 MiB, with a `DIAMONDBACK_BLOB_LIMIT` that allows it | 8 at once, 2 for an account and 4 from one address. **The others wait for up to 25 s**, in the order in which they came, and nothing of them is read meanwhile. Then, or if 8 of the account, 16 from the address or 64 in all wait already, or if the request doesn't say how long its body is, it is a 503 `NotEnoughResources`, which costs none of the day's uploads. If all 8 are taken and somebody else comes, the slowest that has brought less than 256 KiB in a second for the last minute (or since its begin, after 30 s) ends with a 503 "The file came more slowly than 256 KiB in a second, and others were waiting for its place. ..". It is refused before it is read if its length is more than `DIAMONDBACK_BLOB_LIMIT` (413) or than what is left of `DIAMONDBACK_ACCOUNT_BLOBS` (400 `AccountBlobsFull`), or if the disk has no room for it (503). **One with a `Content-Encoding` may have no more than 8 MiB, as it comes and once it is unpacked**, whatever `DIAMONDBACK_BLOB_LIMIT` says: else 413 `PayloadTooLarge`. A larger one has to come as it is. One that breaks off counts among the day's 1,000 | such a file is written to the disk as it comes, and a thread waits for each. The reference has no bound for how many. Most clients send videos one after the other, and for a tool that sends several at once the wait takes the place of a refusal. No longer, as Cloudflare gives up on an upload that nobody reads for 30 s |
| uploadBlob and getBlob: how many from one address | 15,000 in 5 minutes for each of the two, apart from the 3,000 for everything else, unless it is an app's (DPoP) | whoever moves an account sends or fetches thousands of files in a few minutes. A file that is refused then may be missing afterwards |
| uploadBlob: what all blobs of an account take | with `DIAMONDBACK_ACCOUNT_BLOBS` set, an upload that would take the account beyond so many bytes is refused: 400 `AccountBlobsFull` "This account's images, videos and other files may take 2000 MB here, and this one doesn't fit. Delete posts that have some to make room." Each blob counts once, from its upload until its last record is deleted. Not set, there is no limit | for a small disk with several accounts. The lexicon has no name for the error. Clients show the message as it is. 400, since to try it again helps nobody |
| A blob that is taken down, when the last record that names it is deleted | **the takedown stays**: uploading the blob again is a 400 "Blob has been takendown, cannot re-upload", and no new record can name it (`BlobNotFound`). getSubjectStatus still shows the takedown. When a moderator lifts it, the blob is as one that was never here, and can be uploaded again. Its file goes with that last record, and it counts for none of the account's limits. The same goes for one that no record names within 6 hours. importRepo takes a record that names it, as it takes any, and the blob isn't served then; listMissingBlobs doesn't name it, since sending it would be refused. Once the takedown is lifted it does | a takedown is about the picture, and not about the post that has it. **The file isn't kept**: whoever deletes a picture expects that it is gone, an operator shouldn't have to store one that was bad enough to be taken down, and no method would show it, to a moderator either. Who needs it as evidence has to copy it from the disk while a record names it. One account's takedown is nobody else's |
| updateSubjectStatus: a takedown of a blob that the account doesn't have | **it stays**, as if the blob had been here and were gone: the upload that comes later is a 400 "Blob has been takendown, cannot re-upload", getSubjectStatus shows it, and lifting it leaves nothing. An account that isn't here is a 400 `NotFound` | a takedown can come a moment after the post was deleted, and the moderator has to be able to rely on it |
| createRecord, putRecord, deleteRecord, applyWrites, importRepo, putPreferences: what a request costs that writes much | the reference's points, and one more for each 20,000 bytes that it begins beyond the first 20,000 of each record, and beyond the first 50,000 of all else that a write makes, which is nearly only nodes of the tree. putPreferences counts with them, 2 points and one more for each 20,000 bytes beyond the first 20,000, and so does importRepo, with 1. So `RateLimit-Remaining` is less by that and the 429 comes sooner. The size of what came counts first, also for a request that is refused, and what it would write counts before anything is written. A body that isn't JSON or doesn't fit the lexicon costs one point for each 20,000 bytes that its text begins beyond the first 20,000, and with no points left the answer is the 429 before the body is looked at. An applyWrites without a write costs 1, as it makes a commit. Records of up to 20,000 bytes and every write in a tree that nobody made for it cost what they cost at the reference | one that writes much should cost more than one that writes little. One account can take 1.8 GB of the disk in a day with these, imports aside, and 0.7 GB of what stays. No ordinary write came to the line in trees of up to a million records (crates/server/DESIGN.md, "Blobs") |
| All other methods that write: what they cost | 1 point for each request that writes something, whatever the address. For uploadBlob, submitPlcOperation, deactivateAccount and createAccount from the same 5,000 an hour and 35,000 a day as records. These have points of their own, for an hour and a day: createSession and OAuth's page 200 and 2,000 for each password, the account's own or an app's; refreshSession 200 and 2,000 for each session or app password, and deleteSession 400 and 4,000 (all sessions together three times as many, and all app passwords too); `/oauth/token` 100 and 1,600 for each app, and three times as many for all, and `/oauth/revoke` 400 and 400; revokeAppPassword 300 and 300; createAppPassword 100 and 100; resetPassword 5 and 10; and each of requestPasswordReset, requestEmailConfirmation, confirmEmail, requestEmailUpdate, updateEmail, requestAccountDelete, deleteAccount, requestPlcOperationSignature, signPlcOperation, updateHandle and activateAccount 100 and 1,000. All but resetPassword's begin anew with a new password, and so do uploadBlob's 1,000 a day and importRepo's 20 an hour. **None begins anew when an app password is revoked**, or whoever holds the owner's session could make and revoke them for ever. So after a program that has used up the account's day the owner gets a 429 for up to 24 hours, unless they set a new password, which ends that at once. reserveSigningKey and reserveKemKey have 5,000 and 120,000 for all clients together. Over it, the same 429 | each of these writes some pages, however little it says. Who writes until no points are left can still sign in, refresh and change the password, and nobody who has only a stolen session, an old password or an app password can keep the owner from it. An honest client is far from any of these numbers (crates/server/DESIGN.md, "Blobs") |
| An hour's limit that a client is over | what it refuses doesn't count for the day | or a client that goes on asking for some seconds would have nothing left for that day |
| deactivateAccount for an account that is deactivated, activateAccount for an active one | the answer is the same, and nobody hears of it | nothing changed. Whoever wants others to hear them again turns the account off and on, or asks the operator |
| A request that fails with a 5xx | costs no points | the reference counts it |
| Names that lead nowhere | a DID that nobody has a document for and a handle that leads to no DID aren't asked for again for a minute, unless the DID's document has to be a fresh one. The same goes for a DID whose document nobody could give us, as while the directory is away or refuses us, if there is none from the last 24 hours; whoever asks meanwhile gets the same error. A sign-up with a DID asks all the same, up to ten times a minute for each DID | anybody can name one |
| did:web with a port | only 443, else as an unknown method. No account can have one | what stands at other ports isn't for strangers to have us ask |
| DNS: several `_atproto` TXT records | the same DID in all of them is that DID. Different ones are none, and the handle's website isn't asked either | the handle's specification has it fail then. The reference takes two records for none, also if they say the same, and goes on to the website |
| Handles below several of our domains | the longest counts | the reference takes the first of `availableUserDomains`, so with one of them below another nobody could have a name below the longer one |
| Service tokens: an issuer that nobody can find | 401 "could not resolve iss did" for a method other than plc and web, a did:web with a path or without a document, whatever the reason, a DID that ended (410) and another DID's document, 401 "missing or bad key in did doc" for a key that is none | the reference throws and answers 500. Where the directory can't be reached both say 500 |
| activateAccount: an account that isn't here, and a DID that the directory doesn't have | `AccountNotFound` "user not found" without a question to anybody; 400 "Could not resolve DID" for a DID that ended | the reference asks the directory first, so an account that isn't here gets the directory's 404 as "DID not registered: X", or a 500 if the DID ended |
| activateAccount for an account that was off: what others hear | #account, #identity and #sync as at the reference, and a minute later all three once more, if the account is still active then | whoever moves here turns the account off at the old server right after that. Events of two servers reach others in no order, and with the old one's word as the last an account that has moved stayed `deactivated` for them. And a relay that comes to a new server because of this very account begins with what happens after that |
| deactivateAccount for an account whose DID names another server by now | it is turned off, and no #account says so. We ask for the DID's document first; without an answer, or a place to ask, the event goes out as ever. An operator's updateSubjectStatus always sends it | the new server has said a moment before that the account is active, and events of two servers reach others in no order. What a server says of an account that isn't there any more counts for nothing, so nobody misses it |
| updateSubjectStatus: a URI with a handle in it, and a repository that isn't here | 400 "AtUri "X" does not have a DID hostname"; 400 `NotFound` "Repo not found" | the reference throws and answers 500 |
| updateSubjectStatus with `takedown` and `deactivated`, if the second fails | nothing has changed | it is one request |
| getRecommendedDidCredentials for an account that isn't here any more | 400 "Account not found" | the reference has no key file then, and answers 500 |
| The subject of the mail with a code | names this server's host | the reference's says "Bluesky" |
| A code from a mail: how many wrong guesses | 10, and then the right one is `ExpiredToken` too. Codes for a new password aren't counted, as everybody can guess at them. See "Codes in mails" in DESIGN.md | nobody should get there by trying |
| A code from a mail, once the account has another address | worth nothing, also if the mail was on its way when the address changed | a code says that somebody reads that mailbox |
| whatever mails a code: another request for the same purpose and address within 2 minutes, unless the last code was used | no second mail. The same answer as before if the last code still works, else 429 `RateLimitExceeded` "A mail went to this address a moment ago. Wait two minutes before you ask for another". A new code for a password leaves the others good for their time | nobody's mailbox should fill up, and nobody's code end because somebody else asked for one |
| `emailConfirmed` after resetPassword | true | the code came from that mailbox |
| updateEmail without a code, which an address that isn't confirmed doesn't need | **for 72 hours no code from a mail takes the account**: requestPlcOperationSignature, signPlcOperation, requestPasswordReset, resetPassword, requestAccountDelete, deleteAccount and `emailAuthFactor: true` are a 400 "The email address of this account was changed lately, without a code from the one before. In case that wasn't its owner, codes from mails can't be used for this until DATE UTC. ...". The address before gets a mail with a code, and updateEmail with that puts it back, confirmed. It counts from when the mail server took that mail, so on a server without `DIAMONDBACK_MAIL_FROM` it doesn't end. "An address that changes without a code" in DESIGN.md has the rest | whoever changed it may not have been the owner |
| the address that such an account had before | stays with it for that time, or until a server without a sender has one. So whoever's address was mistyped by a stranger can't sign up with it for three days: "Email already taken" | it may be put back |
| updateEmail without a code, with the address that the account has already (however it is written in capitals), which isn't confirmed | 200, and nothing is written, so no code ends and it counts for nothing. For a confirmed one it is `TokenRequired`, as in the reference | nothing changes, so nothing should end |
| updateEmail without a code | 5 an hour and 15 a day for each account, as each causes a mail. While the mail about the last one is still due: 429 "The address before this one still has to hear of the last change. Try again in a few minutes" | whoever had the address before has to hear of each |
| requestEmailUpdate in that time | `tokenRequired` is true, also for an address that isn't confirmed, for an account that is over its limit, and if the mail can't be sent. An app asks for a code only then, and its owner may have the one that puts the address back | false for an address that isn't confirmed; 429 and 500 |
| A mail with a code (but for a new password), while the code from the last one works | the same code, and it works for 15 minutes from this mail. After 45 minutes since the first mail with it there is a new one, as none lives for more than an hour | mails come late and in any order |
| The limits for mails, updateHandle, createAppPassword, and changes of the address without a code, after a new password, a takedown or its end | they begin anew | an owner who has just put out a thief has to be able to move the account, delete it, or give it its name back, whatever the thief has used up |
| The limits for writing records, uploadBlob and importRepo then | they begin anew too, but all that an account has had in one window is twice the limit, however many new passwords there are: 10,000 points an hour and 70,000 a day, 60,000 and 120,000 for imports into an account that isn't active, 2,000 uploads a day, 40 imports an hour | the owner has to be able to delete what a thief has posted |
| updateEmail with `emailAuthFactor: false` and without a code | counts as a requestEmailUpdate: 5 an hour and 15 a day, then 429 | it sends the same mail |
| createSession for an account with a YubiKey | wants a touch of it, and mails nothing: "YubiKeys" | the reference has no such thing |
| createSession, if nobody can say whether a code is right | 503 `SecondFactorUnavailable`, which no lexicon names | it is no fault of the client's, and an app shouldn't say that the code was wrong |
| createSession with an app password and an `authFactorToken` | the token isn't looked at | such a password needs none, and we count wrong ones |
| createSession with the right `authFactorToken` for an account that is taken down, without `allowTakendown` | 401 `AccountTakedown`, and the code goes on working | an app asks once more with `allowTakendown`, and the owner has the code before them |
| confirmEmail and requestEmailConfirmation with the session of an app password | 400 `InvalidToken` "Bad token scope" | the address is the owner's business, and an app password isn't for that. Whoever signs in to an app with an app password can't confirm their address there |
| An access token from before a new password, a takedown or its end, **at every method that takes one** | 400 `ExpiredToken` "Token has been revoked", or 401 `AccountTakedown` while the account is taken down | whoever sets a new password expects that nobody else is in from then on. Apps answer to this error with a refresh, which fails with the same words, and then ask for the password. **Leaving after a takedown**: requestPlcOperationSignature and signPlcOperation don't take the session from before either. The app has to sign in again, with createSession and `allowTakendown: true`, and use that access token for both. **getSession** says 401 `AccountTakedown` to a session from before, where the reference says 400 "Could not find user info for account". That tells the app more. **The scope comes after this**: a session that began with `allowTakendown` hears `ExpiredToken` at every method once the takedown has ended. The reference says 400 `InvalidToken` "Bad token scope" at most of them, and apps don't refresh on that |
| Access tokens after a takedown, its end or a new password, and those of an account that came with its DID | have a claim `epoch`, another one after each of these: 0 at first, or the time when the account came, and then the time when it was. If it is 0 there is none. A service token whose `aud` is this server has it too, and ends with the sessions: 400 `ExpiredToken` "Token has been revoked" | the row above needs it. Nothing reads it but this server |
| An access token of an app password that is revoked, and a service token for this very server that it got, **at every method that takes one** | 400 `ExpiredToken` "Token has been revoked", at once | somebody who revokes an app password believes that this program is out. A request of it that is under way writes nothing either. All other sessions go on |
| The access tokens of sessions that began with an app password | have a claim `app`, 16 hex digits that stand for the app password. So have their service tokens whose `aud` is this server. One without it is refused with 400 `ExpiredToken` "Token has been revoked" | the row above needs it. Nothing reads it but this server. Only a server from before has made any without it, and an app that hears this refreshes |
| A request that is under way when a new password, a takedown or its end comes | writes nothing: the answer is the one for a token from before | whoever has just put a thief out sees nothing new of them |
| Limits that are by the account | begin anew with a new password, a takedown and its end. For writes, uploads and imports, all that an account has in one window is twice the limit, however often that happens | as above |
| createAppPassword: a name that is taken | 400 "there is already an app password with this name", as cocoon. The reference: 500 | the mistake is the client's |
| createAppPassword: how many, and how long a name | 100 for an account, 100 a day (anew after a new password), and names of 1,000 bytes: else 400 "an account can have 100 app passwords", 429, and 400 "name is too long" | each sign-in with one reads all of them |
| resetPassword, and the account's app passwords | they are all gone, and the mail with the code says before how many there are | the reset is what an owner can do to put out whoever got at the account, so nobody may be left. What an app notices: one that signs in with the account's own password, nothing more than now, since a reset ends its sessions anyway. One that signs in with an app password (a bot, a bridge) is refused at its next request, with a 400 `ExpiredToken`, and so is its refresh. Signing in again is a 401 "Invalid identifier or password" for good. listAppPasswords is empty, and the owner has to make new ones and enter them everywhere |
| admin.updateAccountPassword | ends all app passwords and codes for a new password as well, and every access token from before. For a DID that isn't here: 400 "Account not found". An empty password: 400 "Invalid password length." | whoever does this for an owner whose account was stolen has to be able to rely on it |
| admin.updateAccountEmail | the account isn't held after it (above). 400 "This email address is not supported, please use a different email." for one that is no address, and "This email address is already in use, please use a different email." for somebody else's, or one that another account had until three days ago | the operator should hear of a mistake |
| admin.sendEmail | the text goes out without its markup, and links say where they go. 5 an hour and 15 a day for each account, and one in two minutes, else 429. At most 60,000 bytes and 250 characters of subject. If this server sends no mails: `{"sent": false}` | a mail from the server's own address shouldn't hide where a link goes |
| admin.disableInviteCodes: how many | 5,000 at once | as for createInviteCodes |
| resetPassword with an empty password | 400 "Invalid password length." | an empty password is none |
| A sign-up whose DID went to the PLC directory, but which got no account | the DID is ended, in the end also if the directory didn't answer. After a crash the log names it, and an operator ends it with `DIAMONDBACK_END_DIDS` | nobody should be left with a DID that leads nowhere |
| Session tokens without `exp` | 400 InvalidToken | all that this server makes have one |
| createSession: how long a refusal takes | as long as one check of a password, whether or not there is such an account | the time shouldn't say what the answer doesn't |
| A P-256 key whose point has x = 0 | is a key like any other, as SEC 1 has it | nobody knows the secret key of either of these two points, so it makes no difference to anybody |
| Asking relays to crawl us (`com.atproto.sync.requestCrawl`, P/crawlers.ts) | `DIAMONDBACK_CRAWLERS`, `https://` and a name for each relay with commas between them, none unless it is set. What is asked is as in the reference, `{hostname}`, and also when: after an event is on disk, at most once in 20 minutes. A failure is a line in the log. **But all are asked about 1, 5, 10, 20 and 40 minutes after each start too, and after somebody has left who had the firehose open for 20 minutes or more, without an event.** No relay gets more than 8 requests in an hour, over restarts too (crates/server/DESIGN.md, "Asking relays to come"). Each has 30 s to answer, no redirect is followed, the end of the process waits for none, and whoever is named twice is asked once. A URL of another form ends the start, and so does a missing `DIAMONDBACK_HOSTNAME` | Bluesky's relay gives a server up that it couldn't reach for three minutes, and while it still tries it takes a request and does nothing. In the reference nobody notices until 20 minutes are over and somebody writes. And a relay that says nothing shouldn't hold up the end |
| createSession: whose tries count together | each client's for one identifier, whatever the case of its letters | a handle is the same one however it is written |

Keys that look like array indices come first and in the order of their numbers in the reference's JSON, at every level, as in any JavaScript object. There we do the same (`cbor_to_json`).

`conformance/allow.yaml` has those of these differences that the harness sees, each with its reason.

## What is read for spaces

crates/space reads the tokens, headers and archives of permissioned spaces. [Its NOTES.md](../crates/space/NOTES.md) has all of its rules. These a client may meet:

| What | We | Why |
|---|---|---|
| A delegation token or a client attestation that lasts more than an hour | refused as `BadJwt`, "token lasts too long" | each is good once, so we remember it for as long as it lasts. Ours last a minute |
| Any token: base64url that isn't as we write it, a `crit`, more than 16 KB, more than 34 containers in each other | refused as `BadJwt` | as for all other tokens |
| `Signature-Input`, `Signature` and `Accept-Signature` with more than 8,192 characters, or more than 64 members, items or parameters | as if they were broken | a request with a credential has one signature, and an answer one MAC |
| An archive with a record that isn't canonical CBOR, or has a float | refused at that record | as `com.atproto.repo.importRepo` |
| A space's archive with more than 4,096 values in its policy, or 8 in one part of its state or one writer | refused at that key | they are held in memory. The largest policy that we know has a list of apps, and the largest state three values |
| Both kinds of archives: metadata with more than 1,024 values, or 32 containers in each other | refused at the start | they have a handful there |
| Both kinds of archives: more than 64 KiB of metadata, 4 KiB in a key or 1 MiB in a value | refused before the bytes are read | the limits that the proposal names |
