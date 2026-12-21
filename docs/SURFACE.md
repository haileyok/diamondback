# What the outside world sees

Every endpoint of the reference PDS (atproto 941254a), and for M1 what each accepts, answers and touches. The reference decides; where
cocoon differs on purpose, the last section says whom we follow.

Paths: `P/` is packages/pds/src, `A/` is `P/api/com/atproto`, `X/` is packages/xrpc-server/src. Errors are written
`status Name "message"`; where the name is `InvalidRequest` (the default of a 400) it is left out.

## Counts

| | M1 | M2 | Later |
|---|---|---|---|
| XRPC methods (112) | 26 | 53 | 33 |
| Other routes | `/`, `/robots.txt`, `/xrpc/_health`, `/.well-known/atproto-did` | everything else goes on to other servers | OAuth, `/account` and `/.well-known/oauth-*`, which are here with `DIAMONDBACK_OAUTH`. `/.well-known/change-password`, which isn't |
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
expired". Without one, an account that wants a code (updateEmail) gets a mail with it and 401 `AuthFactorTokenRequired` "A sign in code has been sent to your email address" (743-760), but not with an app password. 401 `AccountTakedown` "Account has been taken down" unless `allowTakendown` (82), and that session has scope `com.atproto.takendown` and no refresh row.
Never sooner than 350 ms after it began. Store: reads account, password, app passwords; writes session, and with an app password its mark.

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

**identity.resolveHandle** (A/identity/resolveHandle.ts). Auth: none. Out: `{did}`. Ours from the store. Otherwise under our own domain 400 `HandleNotFound` "Unable to
resolve handle" (29); otherwise asks the AppView, or DNS and `/.well-known/atproto-did` if there is none, and any failure is 400 "Unable to resolve handle" (61).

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
"Cursor in the future." and close (32). One in front of this server's very first number isn't that, also while there is no event: it is from before the host lost its data. It gets `OutdatedCursor` and then all events. The reference has no such case, as it begins at 1 again. A cursor after which something is older than a day, or was forgotten: first `#info` `OutdatedCursor` "Requested cursor exceeded limit. Possibly missing events" (38), then from the first event of the last day. That one is there for another hour, so that it can be read. No cursor: from now on. A consumer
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

### The identity, and an account that moves

M2. How these work here, and what happens if a step fails or the process dies: crates/server/DESIGN.md, "Changing a DID" and "An account that moves here". "leaver" is **access** with a session that began with the
account's own password, also of an account that is taken down (`ACCESS_FULL` and `.takendown`). "resident", "owner" and "code" are as above.

| Method | In | Out | Errors | What it does |
|---|---|---|---|---|
| identity.updateHandle (A/identity/updateHandle.ts); resident; 10 in 5 minutes and 50 a day for each account | handle | nothing | below | the handle in the PLC directory, then here; #identity with the handle, also if it is the one that it was |
| identity.requestPlcOperationSignature (A/identity/requestPlcOperationSignature.ts); leaver | | nothing | "account not found" (45); "account does not have an email address" (48) | mails a code and keeps it |
| identity.signPlcOperation (A/identity/signPlcOperation.ts); leaver | token, rotationKeys, alsoKnownAs, verificationMethods, services | `{operation}` | "email confirmation token required to sign PLC operations" (43); code; "Did is tombstoned" (55) | asks the directory for the DID's last operation (`/<did>/log/last`), puts what came in the place of what that says, and signs it with the server's rotation key. Nothing is sent, and nothing is said against an operation without our rotation key: that is submitPlcOperation's to refuse, and the owner may send it to the directory without us |
| identity.submitPlcOperation (A/identity/submitPlcOperation.ts); **access**, app passwords too | operation | nothing | below | sends it; #identity without a handle |
| server.reserveSigningKey, reserveKemKey (A/server/reserveSigningKey.ts, reserveKemKey.ts); none | did | `{signingKey}`, `{kemKey}`: `did:key` of secp256k1 and P-256 | | makes a key and keeps it. The same `did` gets the same key again (P/actor-store/actor-store.ts:221-262) |
| server.checkAccountStatus (A/server/checkAccountStatus.ts); **access** | | activated, validDid, repoCommit, repoRev, repoBlocks, indexedRecords, privateStateValues (always 0), expectedBlobs, importedBlobs | "Repo not found" | reads. `validDid` is what activateAccount looks at. `repoBlocks` are the blocks of the tree as it is, with records and commit; `expectedBlobs` those that records name, each once; `importedBlobs` those that are here |
| repo.listMissingBlobs (A/repo/listMissingBlobs.ts); **access** | limit (500), cursor | `{cursor, blobs: [{cid, recordUri}]}` | the same | reads: blobs that a record names and that aren't here, in the order of their CIDs' texts, with one record each (P/actor-store/blob/reader.ts:146). `cursor` is the last CID, on the last page too |
| repo.importRepo (A/repo/importRepo.ts); owner, `checkTakedown` | a CAR file | nothing | "Service is not accepting repo imports" (31), which ours never says; "expected one root" (41); "invalid MST: node referenced more than once: X" (65); "Could not parse record at 'X'" (90) | the repository is then the one of the file: what isn't in it is deleted. The commit's signature isn't looked at, nor whether the blobs are here |

updateHandle, in this order: "Account not found"; the handle's form as in createAccount, but one from elsewhere is welcome; `HandleNotAvailable` "Handle already taken: X"; "External handle did not resolve to DID" (account-manager.ts:255);
for a did:web "DID is not properly configured for handle" (account-manager.ts:383) if its document has another handle; and what the directory says to the operation. For did:plc the new handle takes the place of the first `at://` name
of the last operation, or comes first if there is none (`createAtprotoUpdateOp` in @did-plc/lib 1.0.0).

submitPlcOperation, in this order (A/identity/submitPlcOperation.ts:19-81): "Invalid operation", for whatever `plc.def.operation` doesn't take: its schema is strict, so a member that it doesn't know is one too many; "Rotation keys do not include
server's rotation key"; "Incorrect type on atproto_pds service"; "Incorrect endpoint on atproto_pds service"; "Incorrect signing key"; `IncorrectKemKey` "Operation would remove the KEM key" if the document has the account's and the operation has
none, or "Incorrect KEM key" for another one; "Incorrect handle in alsoKnownAs", for an account that isn't taken down, if its handle isn't the first name; and what the directory says to the operation, which looks at `prev` and at the signature.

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
| admin.deleteAccount (A/admin/deleteAccount.ts); **admin** alone | did | nothing | | as server.deleteAccount, in any state and without a code. For a DID that isn't here only `#account`, deleted |
| admin.disableAccountInvites, admin.enableAccountInvites; moderator | account (a DID), note (nobody keeps it) | nothing, also if there is no such account | | whether it gets codes to give to others |
| admin.disableInviteCodes (A/admin/disableInviteCodes.ts); moderator | codes, accounts | nothing, also for codes that there aren't | "cannot disable admin invite codes" if `admin` is among the accounts | these codes, and those that the accounts may give to others |
| admin.sendEmail (A/admin/sendEmail.ts); moderator | recipientDid, content (HTML), subject ("Message via your PDS"), senderDid and comment (nobody reads these two) | `{"sent": true}` | "Recipient not found"; "account does not have an email address" | nothing. The mail goes out before the answer |
| admin.updateAccountEmail (A/admin/updateAccountEmail.ts); **admin** alone | account (a DID or a handle), email | nothing | "Account does not exist: X" | the address, in small letters and not confirmed, and all codes are gone. In any state |
| admin.updateAccountHandle (A/admin/updateAccountHandle.ts); **admin** alone | did, handle | nothing | "Account not found", also for one that is taken down; the rest as updateHandle, but reserved names and insults are welcome | as updateHandle |
| admin.updateAccountPassword (A/admin/updateAccountPassword.ts); **admin** alone | did, password | nothing | "Invalid password length." (over 256) | the password; ends all sessions. The address stays as it is. In any state |

### Other routes

| Route | Answer | Where |
|---|---|---|
| GET / | a banner as text | P/basic-routes.ts:9 |
| GET /robots.txt | "# Hello!..., User-agent: *, Allow: /" | P/basic-routes.ts:33 |
| GET /xrpc/_health | `{"version": ...}`. The reference answers 503 when its database does; when our store fails, the process ends | P/basic-routes.ts:40 |
| GET /.well-known/atproto-did | the DID of the account whose handle is the Host, as text; 404 "User not found" | P/well-known.ts:8 |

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
| `/account`, with OAuth on | the apps that somebody has let in, with a button to end each. It takes the password each time | the reference has a page with devices, address, handle and deletion too. Those are XRPC methods here |
| `/.well-known/oauth-authorization-server`, with OAuth on | names only what we have: ES256 for clients' proofs and assertions, no `form_post`, no request objects, no `create` prompt | every client has to have ES256 by the profile, and no client has to use the others |
| A preflight for `/.well-known/oauth-authorization-server` and `/oauth/jwks` | 204, as everywhere | the reference says 200 for these alone. A browser takes either |
| `/.well-known/oauth-protected-resource`: headers | of CORS's only `Access-Control-Allow-Origin` | the reference adds `Access-Control-Allow-Method`, which is no header, and `-Headers`, which only counts in the answer to a preflight |
| The DPoP scheme at a method | `algs` in WWW-Authenticate is `ES256` alone. No `DPoP-Nonce` with OAuth off | we take no other, and with OAuth off no proof at all |
| getServiceAuth for an app, with OAuth on | no token without `lxm`, for `com.atproto.admin.*` or for `com.atproto.server.createAccount`, whatever the app was allowed: 400 `InvalidRequest` "insufficient access to request a service auth token for the following method: X", or ".. for every method. lxm must name one". **So a tool that moves an account to another server can't do it with OAuth here.** It has to sign in with the account's password | an app gets nothing of which the page says nothing on which somebody allows it |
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
| requestPlcOperationSignature, signPlcOperation and submitPlcOperation for a did:web | 400 "X isn't in the PLC directory, so its owner changes its document" | the reference mails a code, and then the directory's words, that it doesn't have the DID, are the answer to the second |
| Two changes of one account's identity at once | the second: 400 "Another request is changing the identity of this account" | in the reference both go to the directory, which refuses the one that comes later, since both follow on the same operation |
| updateHandle to the handle that the directory has already | nothing is sent there. Our row and the event as ever | nothing would change there. This is what a client sends again when an answer was lost |
| A change of a DID that the directory doesn't answer to, or with 5xx | we ask once more what the last operation is. If it is ours all goes on, else the client gets the first failure | the directory may have the operation although its answer was lost, and then our row has to follow |
| signPlcOperation: when the code is used up | with the answer that has the signature. A directory that doesn't answer, and a request that is wrong, leave it as it is | the reference uses it up first, so whoever hears 502 since the directory was away needs another mail |
| signPlcOperation: a member that no operation can have so | 400 "verificationMethods isn't as an operation has it", and the like, before the code is looked at | the directory would refuse it later |
| signPlcOperation and submitPlcOperation for an account that isn't here any more | 403 `AccountNotFound` "Account not found" | there is no key to sign with |
| requestPlcOperationSignature: how often | as every method that sends a mail | it is one |
| reserveSigningKey and reserveKemKey: how many | 60 an hour for each client, and 10,000 kept in all: the next takes the place of the oldest | whoever asks needs no login, so there has to be a limit |
| Who gets a reserved key | the account that createAccount makes for the `did` that it was reserved for. It is gone then. One that was reserved without a `did` goes to nobody | for a key without a `did` nobody can say whose it is: a document that names it proves nothing, as anybody can put any public key into theirs |
| importRepo: the repository of another DID | 400 "this is the repository of another DID" | its records are another's, and what they say of themselves by DID would be wrong here |
| importRepo: a file that is no CAR, that lacks a block of the tree, or with a block that isn't what its CID says | 400, with what is wrong | the reference: 500 for most |
| importRepo: the commit | always a new one with the account's key here, with a `rev` after the old server's if that isn't more than 5 minutes ahead of our clock | whoever checks signatures can take the repository at once |
| importRepo: how much | a file of 900 MB at most, 3,500,000 blocks, and records of 2,000,000 bytes: else 413 `PayloadTooLarge` "This repository is too large to be imported here: its file may have 900 MB at the most", or what else is too much, such as "it would take more than 600 MB" for what an hour has no points for. **While the account is active** all that comes has to fit into one batch of the store, which is a file of up to 32 MiB and some 60,000 records: else 413 `PayloadTooLarge` "This repository is too large to be imported into an account that is active. Deactivate the account (com.atproto.server.deactivateAccount), send the file again, and activate the account when that has answered". 20 an hour for each password of the account and 40 for all of them, one at a time for it and on the whole server, 8 may wait, 2 of them from one client, and 8 larger or slow ones may be here or on their way: else 503. An account that isn't active yet has points of its own for it, 30,000 an hour and 60,000 a day for each password and twice that for all of them, which is a million records in one go; an active one pays with those for writing. If the disk has no room for all that an import would write, and `DIAMONDBACK_KEEP_FREE` besides, it is a 503 before anything is written | one large import shouldn't keep everybody else from writing. Whoever comes through a tunnel or proxy has the limit of that too: 100 MB at Cloudflare, some 300,000 records (PUBLIC.md) |
| importRepo of more than one batch holds, into an account that isn't active | in parts of about 8 MB, in the order of the keys, each a signed repository. The file has to have all of the tree then, and each record that isn't here yet: else 400 "the CAR lacks the block X" or "Could not parse record at 'X'". If it is cut off, that stays, with the file's records up to some key and the old ones behind it, and the same file goes on from there. checkAccountStatus counts what there is | the reference has the old repository or the new one, and nothing in between |
| importRepo with a file that comes slowly, while all 8 places are taken and somebody else wants one | the slowest that has brought less than 256 KiB in a second for the last minute (or since its begin, after 30 s; after 5 s if this account or this address gave up a place in the last hour before its file was there) ends with a 503 `NotEnoughResources` "The file came more slowly than 256 KiB in a second, and others were waiting for its place. Send it again over a faster connection, or when fewer are waiting", and its file has cost its points. As long as nobody waits it may be as slow as 16 KiB in a second. With 2 Mbit/s the largest file that Cloudflare's tunnel takes, 100 MB, comes in six and a half minutes, so few are slower. **But whoever is can be put out again and again while others wait** | there are only 8 places, and a file can take hours |
| An import that is under way when the account gets a new password, is taken down, or its takedown ends | it ends there, with a 400 `ExpiredToken` "Token has been revoked" or what a takedown says, also while its file is still coming. What it has written stays (the row above), and nothing says so but the numbers of checkAccountStatus, as the lexicon has no field for it. **The account isn't activated by that.** Its owner can import at once, with points of their own, or activate it as it is | whoever has put somebody out sees nothing new of them |
| activateAccount while an import in parts isn't at its end | 400 `InvalidRequest` "The repository isn't whole: an import of it has begun and hasn't come to its end. Send the file with com.atproto.repo.importRepo again, and activate the account when that has answered". Not if the account got a new password since that import began | follows from the rows above. At the reference the old repository would be there, and be activated |
| importRepo when the old records that go don't fit into one batch with the new ones | they go first, in several commits, and the new ones come all at once at the end. In between getRepo and the other methods show the old repository with fewer of its records. If it is cut off that stays, until the file is sent again. An import whose client leaves goes on | a batch has a largest size |
| importRepo: what the firehose has of that | for an account that isn't active nothing, as for every import. For an active one a #sync with each of those commits, so the last one always has what is there, also if the import is cut off. No #commit | the records that go in these steps are gone, or have another value at the end. Whoever follows the account may fetch it several times |
| checkAccountStatus and listMissingBlobs for a large account (over 2,000 records or blobs) | each once at a time for an account, else 503 `NotEnoughResources` | both read all that an account has |
| importRepo for an account that is active | #sync | whoever follows the account has to hear that all of it changed |
| uploadBlob: a service token of a DID that has no account here | 403 `AccountNotFound` "Account not found", whatever else is wrong with its signature, issuer or audience | so nobody is asked for a document that nobody needs |
| uploadBlob: uploads that no record refers to yet | each password of an account (its own, an app password, an app's grant) has at most 1,000 of them and 20 times the largest size, and all together have twice that, else 400 `TooManyBlobs` "Too many blobs were uploaded that no record refers to yet. They are deleted after 6 hours." That is what happens to each, and to upload it again begins the 6 hours anew. **They also go at once when their password ends**: with a new one, a revoked app password, or a takedown of the account. What a revoked app password has used up of the day's 1,000 uploads stays used, see "All other methods that write". A record that then names one gets `BlobNotFound`, and the app has to upload it again. With less than `DIAMONDBACK_KEEP_FREE` (1 GiB) left on the disk: 503 `NotEnoughResources` | uploads alone shouldn't fill the disk. The lexicon says "The blob will be deleted if it is not referenced within a time window (for example, 6 hours)", so a client has to expect that |
| uploadBlob: what all blobs of an account take | with `DIAMONDBACK_ACCOUNT_BLOBS` set, an upload that would take the account beyond so many bytes is refused: 400 `AccountBlobsFull` "This account's images, videos and other files may take 2000 MB here, and this one doesn't fit. Delete posts that have some to make room." Each blob counts once, from its upload until its last record is deleted. Not set, there is no limit | for a small disk with several accounts. The lexicon has no name for the error. Clients show the message as it is. 400, since to try it again helps nobody |
| A blob that is taken down, when the last record that names it is deleted | **the takedown stays**: uploading the blob again is a 400 "Blob has been takendown, cannot re-upload", and no new record can name it (`BlobNotFound`). getSubjectStatus still shows the takedown. When a moderator lifts it, the blob is as one that was never here, and can be uploaded again. Its file goes with that last record, and it counts for none of the account's limits. The same goes for one that no record names within 6 hours. importRepo takes a record that names it, as it takes any, and the blob isn't served then; listMissingBlobs doesn't name it, since sending it would be refused. Once the takedown is lifted it does | a takedown is about the picture, and not about the post that has it. **The file isn't kept**: whoever deletes a picture expects that it is gone, an operator shouldn't have to store one that was bad enough to be taken down, and no method would show it, to a moderator either. Who needs it as evidence has to copy it from the disk while a record names it. One account's takedown is nobody else's |
| updateSubjectStatus: a takedown of a blob that the account doesn't have | **it stays**, as if the blob had been here and were gone: the upload that comes later is a 400 "Blob has been takendown, cannot re-upload", getSubjectStatus shows it, and lifting it leaves nothing. An account that isn't here is a 400 `NotFound` | a takedown can come a moment after the post was deleted, and the moderator has to be able to rely on it |
| createRecord, putRecord, deleteRecord, applyWrites, importRepo, putPreferences: what a request costs that writes much | the reference's points, and one more for each 20,000 bytes that it begins beyond the first 20,000 of each record, and beyond the first 50,000 of all else that a write makes, which is nearly only nodes of the tree. putPreferences counts with them, 2 points and one more for each 20,000 bytes beyond the first 20,000, and so does importRepo, with 1. So `RateLimit-Remaining` is less by that and the 429 comes sooner. The size of what came counts first, also for a request that is refused, and what it would write counts before anything is written. A body that isn't JSON or doesn't fit the lexicon costs one point for each 20,000 bytes that its text begins beyond the first 20,000, and with no points left the answer is the 429 before the body is looked at. An applyWrites without a write costs 1, as it makes a commit. Records of up to 20,000 bytes and every write in a tree that nobody made for it cost what they cost at the reference | one that writes much should cost more than one that writes little. One account can take 1.8 GB of the disk in a day with these, imports aside, and 0.7 GB of what stays. No ordinary write came to the line in trees of up to a million records (crates/server/DESIGN.md, "Blobs") |
| All other methods that write: what they cost | 1 point for each request that writes something, whatever the address. For uploadBlob, submitPlcOperation, deactivateAccount and createAccount from the same 5,000 an hour and 35,000 a day as records. These have points of their own, for an hour and a day: createSession and OAuth's page 200 and 2,000 for each password, the account's own or an app's; refreshSession 200 and 2,000 for each session or app password, and deleteSession 400 and 4,000 (all sessions together three times as many, and all app passwords too); `/oauth/token` 100 and 1,600 for each app, and three times as many for all, and `/oauth/revoke` 400 and 400; revokeAppPassword 300 and 300; createAppPassword 100 and 100; resetPassword 5 and 10; and each of requestPasswordReset, requestEmailConfirmation, confirmEmail, requestEmailUpdate, updateEmail, requestAccountDelete, deleteAccount, requestPlcOperationSignature, signPlcOperation, updateHandle and activateAccount 100 and 1,000. All but resetPassword's begin anew with a new password, and so do uploadBlob's 1,000 a day and importRepo's 20 an hour. **None begins anew when an app password is revoked**, or whoever holds the owner's session could make and revoke them for ever. So after a program that has used up the account's day the owner gets a 429 for up to 24 hours, unless they set a new password, which ends that at once. reserveSigningKey and reserveKemKey have 5,000 and 120,000 for all clients together. Over it, the same 429 | each of these writes some pages, however little it says. Who writes until no points are left can still sign in, refresh and change the password, and nobody who has only a stolen session, an old password or an app password can keep the owner from it. An honest client is far from any of these numbers (crates/server/DESIGN.md, "Blobs") |
| An hour's limit that a client is over | what it refuses doesn't count for the day | or a client that goes on asking for some seconds would have nothing left for that day |
| deactivateAccount for an account that is deactivated, activateAccount for an active one | the answer is the same, and nobody hears of it | nothing changed. Whoever wants others to hear them again turns the account off and on, or asks the operator |
| A request that fails with a 5xx | costs no points | the reference counts it |
| Names that lead nowhere | a DID that nobody has a document for and a handle that leads to no DID aren't asked for again for a minute, unless the DID's document has to be a fresh one. The same goes for a DID whose document nobody could give us, as while the directory is away or refuses us, if there is none from the last 24 hours; whoever asks meanwhile gets the same error. A sign-up with a DID asks all the same, up to ten times a minute for each DID | anybody can name one |
| did:web with a port | only 443, else as an unknown method | what stands at other ports isn't for strangers to have us ask |
| Service tokens: an issuer that nobody can find | 401 "could not resolve iss did" for a method other than plc and web, a did:web with a path or without a document, whatever the reason, a DID that ended (410) and another DID's document, 401 "missing or bad key in did doc" for a key that is none | the reference throws and answers 500. Where the directory can't be reached both say 500 |
| activateAccount: an account that isn't here, and a DID that the directory doesn't have | `AccountNotFound` "user not found" without a question to anybody; 400 "Could not resolve DID" for a DID that ended | the reference asks the directory first, so an account that isn't here gets the directory's 404 as "DID not registered: X", or a 500 if the DID ended |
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
| createSession with an app password and an `authFactorToken` | the token isn't looked at | such a password needs none, and we count wrong ones |
| createSession with the right `authFactorToken` for an account that is taken down, without `allowTakendown` | 401 `AccountTakedown`, and the code goes on working | an app asks once more with `allowTakendown`, and the owner has the code before them |
| confirmEmail and requestEmailConfirmation with the session of an app password | 400 `InvalidToken` "Bad token scope" | the address is the owner's business, and an app password isn't for that. Whoever signs in to an app with an app password can't confirm their address there |
| An access token from before a new password, a takedown or its end, **at every method that takes one** | 400 `ExpiredToken` "Token has been revoked", or 401 `AccountTakedown` while the account is taken down | whoever sets a new password expects that nobody else is in from then on. Apps answer to this error with a refresh, which fails with the same words, and then ask for the password. **Leaving after a takedown**: requestPlcOperationSignature and signPlcOperation don't take the session from before either. The app has to sign in again, with createSession and `allowTakendown: true`, and use that access token for both. **getSession** says 401 `AccountTakedown` to a session from before, where the reference says 400 "Could not find user info for account". That tells the app more. **The scope comes after this**: a session that began with `allowTakendown` hears `ExpiredToken` at every method once the takedown has ended. The reference says 400 `InvalidToken` "Bad token scope" at most of them, and apps don't refresh on that |
| Access tokens after a takedown, its end or a new password, and those of an account that came with its DID | have a claim `epoch`, which counts these, from 0 or from the time when the account came. If it is 0 there is none. A service token whose `aud` is this server has it too, and ends with the sessions: 400 `ExpiredToken` "Token has been revoked" | the row above needs it. Nothing reads it but this server |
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
| Asking relays to crawl us (`com.atproto.sync.requestCrawl`, P/crawlers.ts) | `DIAMONDBACK_CRAWLERS`, `https://` and a name for each relay with commas between them, none unless it is set. When and what is as in the reference: after an event is on disk, at most once in 20 minutes, `{hostname}`, and a failure is a line in the log. But each has 30 s to answer, no redirect is followed, the end of the process waits for none, and whoever is named twice is asked once. A URL of another form ends the start, and so does a missing `DIAMONDBACK_HOSTNAME` | a relay that says nothing shouldn't hold up the end |
| createSession: whose tries count together | each client's for one identifier, whatever the case of its letters | a handle is the same one however it is written |

Keys that look like array indices come first and in the order of their numbers in the reference's JSON, at every level, as in any JavaScript object. There we do the same (`cbor_to_json`).

`conformance/allow.yaml` has those of these differences that the harness sees, each with its reason.
