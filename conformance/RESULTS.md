# Conformance results

Commits named here are from before this repository's history begins.

Written by `tools/rig/conform.py table`. Each run compares the server, compiled by rustc, with the reference PDS in cocoon's harness, on the scenarios of a milestone.
The store is the model in memory. The last two columns run the same scenarios again: with the model often cold and in conflict, and on the real store with its
files. They say how many steps differ from the run on the model. Rattle's own compiler has made none of these servers.
The harness's own check of the pair fails for our side at one thing, that a client can sign in with OAuth (two steps). That is off without DIAMONDBACK_OAUTH, and neither milestone looks at it.
"Unwritten": the scenario fails only for want of a handler, or because the harness needs a method that we don't have to set it up. "Real": it has a difference of
its own. Many of those meet unwritten parts too, so more may be behind them. Counts are of scenarios.

# M1

| Run | Commit | Pass | Unwritten | Real | Of | With a store that is often cold | On the real store |
|---|---|---|---|---|---|---|---|
| second | 0940677 | 6 | 49 | 47 | 102 | 0 changes | - |
| third | 86d87b4 | 9 | 44 | 49 | 102 | - | - |
| fourth | aeff8ad | 10 | 44 | 48 | 102 | 0 changes | - |
| fifth | 969d159 | 10 | 44 | 48 | 102 | 0 changes | - |
| sixth | 2955cfa | 26 | 26 | 50 | 102 | 0 changes | - |
| seventh | 627cebb | 28 | 25 | 49 | 102 | 0 changes | - |
| eighth | ab7f83c | 99 | 0 | 3 | 102 | 0 changes | 99 pass, 0 changes |
| ninth | 2d134ac | 99 | 0 | 3 | 102 | 0 changes | 99 pass, 0 changes |
| tenth | 5019b02 | 102 | 0 | 0 | 102 | 0 changes | 102 pass, 0 changes |
| eleventh | 02dcff2 | 101 | 0 | 1 | 102 | 1 changes | 102 pass, 1 changes |
| twelfth | 9df7ae11 | 102 | 0 | 0 | 102 | 0 changes | 102 pass, 0 changes |
| thirteenth | 2b67e256 | 102 | 0 | 0 | 102 | 0 changes | 102 pass, 0 changes |

The one of eleventh: createAccount gave a 500, as our egress proxy had cut the PLC directory's answer. The next runs don't have that.

## From one run to the next

- second to third: from pass to fail: none. Now pass: params/com.atproto.repo.applyWrites, params/com.atproto.repo.createRecord, repo/writes.
- third to fourth: from pass to fail: none. Now pass: auth/com.atproto.server.createAccount.
- fourth to fifth: from pass to fail: none. Now pass: none.
- fifth to sixth: from pass to fail: none. Now pass: auth/com.atproto.repo.describeRepo, auth/com.atproto.repo.getRecord, auth/com.atproto.repo.listRecords, auth/com.atproto.sync.getBlob, auth/com.atproto.sync.getBlocks, auth/com.atproto.sync.getLatestCommit, auth/com.atproto.sync.getRecord, auth/com.atproto.sync.getRepo, auth/com.atproto.sync.getRepoStatus, params/com.atproto.repo.deleteRecord, params/com.atproto.repo.putRecord, params/com.atproto.repo.uploadBlob, repo/apply writes, repo/listing, repo/swaps, repo/validation.
- sixth to seventh: from pass to fail: none. Now pass: auth/com.atproto.sync.listBlobs, sync/archive.
- seventh to eighth: from pass to fail: none. Now pass: auth/com.atproto.repo.applyWrites, auth/com.atproto.repo.createRecord, auth/com.atproto.repo.deleteRecord, auth/com.atproto.repo.putRecord, auth/com.atproto.repo.uploadBlob, auth/com.atproto.server.createSession, auth/com.atproto.server.getSession, auth/com.atproto.server.refreshSession, auth/com.atproto.sync.listRepos, params/com.atproto.identity.resolveHandle, params/com.atproto.repo.describeRepo, params/com.atproto.repo.listRecords, params/com.atproto.server.createSession, params/com.atproto.server.getSession, params/com.atproto.server.refreshSession, params/com.atproto.sync.getBlob, params/com.atproto.sync.getBlocks, params/com.atproto.sync.getLatestCommit, params/com.atproto.sync.getRecord, params/com.atproto.sync.getRepo, params/com.atproto.sync.getRepoStatus, params/com.atproto.sync.listBlobs, params/com.atproto.sync.listRepos, server/sessions, status/com.atproto.identity.resolveHandle, status/com.atproto.repo.applyWrites, status/com.atproto.repo.createRecord, status/com.atproto.repo.deleteRecord, status/com.atproto.repo.describeRepo, status/com.atproto.repo.listRecords, status/com.atproto.repo.putRecord, status/com.atproto.repo.uploadBlob, status/com.atproto.server.createAccount, status/com.atproto.server.createSession, status/com.atproto.server.deleteSession, status/com.atproto.server.describeServer, status/com.atproto.server.getSession, status/com.atproto.server.refreshSession, status/com.atproto.sync.getBlob, status/com.atproto.sync.getBlocks, status/com.atproto.sync.getLatestCommit, status/com.atproto.sync.getRecord, status/com.atproto.sync.getRepo, status/com.atproto.sync.getRepoStatus, status/com.atproto.sync.listBlobs, status/com.atproto.sync.listRepos, sync/list repos, sync/subscribe, transport/com.atproto.identity.resolveHandle, transport/com.atproto.repo.applyWrites, transport/com.atproto.repo.createRecord, transport/com.atproto.repo.deleteRecord, transport/com.atproto.repo.describeRepo, transport/com.atproto.repo.getRecord, transport/com.atproto.repo.listRecords, transport/com.atproto.repo.putRecord, transport/com.atproto.repo.uploadBlob, transport/com.atproto.server.createAccount, transport/com.atproto.server.createSession, transport/com.atproto.server.deleteSession, transport/com.atproto.server.describeServer, transport/com.atproto.server.getSession, transport/com.atproto.server.refreshSession, transport/com.atproto.sync.getBlob, transport/com.atproto.sync.getBlocks, transport/com.atproto.sync.getLatestCommit, transport/com.atproto.sync.getRecord, transport/com.atproto.sync.getRepo, transport/com.atproto.sync.getRepoStatus, transport/com.atproto.sync.listBlobs, transport/com.atproto.sync.listRepos.
- eighth to ninth: from pass to fail: none. Now pass: none.
- ninth to tenth: from pass to fail: none. Now pass: params/com.atproto.repo.getRecord, repo/reads, status/com.atproto.repo.getRecord.
- tenth to eleventh: from pass to fail: params/com.atproto.repo.deleteRecord. Now pass: none.
- eleventh to twelfth: from pass to fail: none. Now pass: params/com.atproto.repo.deleteRecord.
- twelfth to thirteenth: from pass to fail: none. Now pass: none.

## Causes of the real differences in thirteenth

| Scenarios | Steps | Cause | Crate |
|---|---|---|---|
| 0 | 0 | none | - |

## Pass in thirteenth: 102

auth/com.atproto.identity.resolveHandle, auth/com.atproto.repo.applyWrites, auth/com.atproto.repo.createRecord, auth/com.atproto.repo.deleteRecord, auth/com.atproto.repo.describeRepo, auth/com.atproto.repo.getRecord, auth/com.atproto.repo.listRecords, auth/com.atproto.repo.putRecord, auth/com.atproto.repo.uploadBlob, auth/com.atproto.server.createAccount, auth/com.atproto.server.createSession, auth/com.atproto.server.deleteSession, auth/com.atproto.server.describeServer, auth/com.atproto.server.getSession, auth/com.atproto.server.refreshSession, auth/com.atproto.sync.getBlob, auth/com.atproto.sync.getBlocks, auth/com.atproto.sync.getLatestCommit, auth/com.atproto.sync.getRecord, auth/com.atproto.sync.getRepo, auth/com.atproto.sync.getRepoStatus, auth/com.atproto.sync.listBlobs, auth/com.atproto.sync.listRepos, params/com.atproto.identity.resolveHandle, params/com.atproto.repo.applyWrites, params/com.atproto.repo.createRecord, params/com.atproto.repo.deleteRecord, params/com.atproto.repo.describeRepo, params/com.atproto.repo.getRecord, params/com.atproto.repo.listRecords, params/com.atproto.repo.putRecord, params/com.atproto.repo.uploadBlob, params/com.atproto.server.createAccount, params/com.atproto.server.createSession, params/com.atproto.server.deleteSession, params/com.atproto.server.describeServer, params/com.atproto.server.getSession, params/com.atproto.server.refreshSession, params/com.atproto.sync.getBlob, params/com.atproto.sync.getBlocks, params/com.atproto.sync.getLatestCommit, params/com.atproto.sync.getRecord, params/com.atproto.sync.getRepo, params/com.atproto.sync.getRepoStatus, params/com.atproto.sync.listBlobs, params/com.atproto.sync.listRepos, repo/apply writes, repo/listing, repo/reads, repo/swaps, repo/validation, repo/writes, server/sessions, status/com.atproto.identity.resolveHandle, status/com.atproto.repo.applyWrites, status/com.atproto.repo.createRecord, status/com.atproto.repo.deleteRecord, status/com.atproto.repo.describeRepo, status/com.atproto.repo.getRecord, status/com.atproto.repo.listRecords, status/com.atproto.repo.putRecord, status/com.atproto.repo.uploadBlob, status/com.atproto.server.createAccount, status/com.atproto.server.createSession, status/com.atproto.server.deleteSession, status/com.atproto.server.describeServer, status/com.atproto.server.getSession, status/com.atproto.server.refreshSession, status/com.atproto.sync.getBlob, status/com.atproto.sync.getBlocks, status/com.atproto.sync.getLatestCommit, status/com.atproto.sync.getRecord, status/com.atproto.sync.getRepo, status/com.atproto.sync.getRepoStatus, status/com.atproto.sync.listBlobs, status/com.atproto.sync.listRepos, sync/archive, sync/list repos, sync/subscribe, transport/com.atproto.identity.resolveHandle, transport/com.atproto.repo.applyWrites, transport/com.atproto.repo.createRecord, transport/com.atproto.repo.deleteRecord, transport/com.atproto.repo.describeRepo, transport/com.atproto.repo.getRecord, transport/com.atproto.repo.listRecords, transport/com.atproto.repo.putRecord, transport/com.atproto.repo.uploadBlob, transport/com.atproto.server.createAccount, transport/com.atproto.server.createSession, transport/com.atproto.server.deleteSession, transport/com.atproto.server.describeServer, transport/com.atproto.server.getSession, transport/com.atproto.server.refreshSession, transport/com.atproto.sync.getBlob, transport/com.atproto.sync.getBlocks, transport/com.atproto.sync.getLatestCommit, transport/com.atproto.sync.getRecord, transport/com.atproto.sync.getRepo, transport/com.atproto.sync.getRepoStatus, transport/com.atproto.sync.listBlobs, transport/com.atproto.sync.listRepos.

## Unwritten in thirteenth: 0

none.

## Real in thirteenth: 0

none.

## Accepted differences in thirteenth: 175

A scenario passes with these. conformance/allow.yaml says why each kind is meant.

| Count | Kind |
|---|---|
| 65 | db-blobs-and-cars-stay-as-they-are |
| 30 | db-walls-around-the-answers-of-others |
| 26 | one-op-per-path |
| 18 | db-no-dpop-proofs |
| 12 | block-order-of-a-proof |
| 6 | token-from-before-a-takedown |
| 6 | db-type-without-a-slash |
| 3 | write-conflicts |
| 2 | delete-missing-record-event |
| 2 | small-car-not-compressed |
| 1 | create-at-a-taken-rkey |
| 1 | delete-missing-record |
| 1 | db-no-old-session-says-who-it-is-during-a-takedown |
| 1 | db-secrets-are-not-compressed |
| 1 | bad-upload |

Methods that are missing: none.

# M2: accounts that move, mail, identity, administration

| Run | Commit | Pass | Unwritten | Real | Of | With a store that is often cold | On the real store |
|---|---|---|---|---|---|---|---|
| m2-first | 02dcff2 | 71 | 40 | 4 | 115 | 0 changes | 71 pass, 362 changes |
| m2-second | 9df7ae11 | 115 | 0 | 0 | 115 | 0 changes | 115 pass, 0 changes |
| thirteenth-m2 | 2b67e256 | 115 | 0 | 0 | 115 | 0 changes | 115 pass, 0 changes |

## From one run to the next

- m2-first to m2-second: from pass to fail: none. Now pass: auth/com.atproto.identity.requestPlcOperationSignature, auth/com.atproto.identity.signPlcOperation, auth/com.atproto.identity.submitPlcOperation, auth/com.atproto.identity.updateHandle, auth/com.atproto.repo.importRepo, auth/com.atproto.repo.listMissingBlobs, auth/com.atproto.server.checkAccountStatus, auth/com.atproto.server.reserveKemKey, auth/com.atproto.server.reserveSigningKey, blobs, identity/drift, identity/handles, identity/plc, migration, params/com.atproto.identity.requestPlcOperationSignature, params/com.atproto.identity.signPlcOperation, params/com.atproto.identity.submitPlcOperation, params/com.atproto.identity.updateHandle, params/com.atproto.repo.importRepo, params/com.atproto.repo.listMissingBlobs, params/com.atproto.server.checkAccountStatus, params/com.atproto.server.reserveKemKey, params/com.atproto.server.reserveSigningKey, proxy, server/lifecycle, server/signup, status/com.atproto.identity.requestPlcOperationSignature, status/com.atproto.identity.signPlcOperation, status/com.atproto.identity.submitPlcOperation, status/com.atproto.identity.updateHandle, status/com.atproto.repo.importRepo, status/com.atproto.repo.listMissingBlobs, status/com.atproto.server.checkAccountStatus, status/com.atproto.server.reserveKemKey, status/com.atproto.server.reserveSigningKey, transport/com.atproto.identity.requestPlcOperationSignature, transport/com.atproto.identity.signPlcOperation, transport/com.atproto.identity.submitPlcOperation, transport/com.atproto.identity.updateHandle, transport/com.atproto.repo.importRepo, transport/com.atproto.repo.listMissingBlobs, transport/com.atproto.server.checkAccountStatus, transport/com.atproto.server.reserveKemKey, transport/com.atproto.server.reserveSigningKey.
- m2-second to thirteenth-m2: from pass to fail: none. Now pass: none.

## Causes of the real differences in thirteenth-m2

| Scenarios | Steps | Cause | Crate |
|---|---|---|---|
| 0 | 0 | none | - |

## Pass in thirteenth-m2: 115

admin/subjects, auth/app.bsky.actor.getPreferences, auth/app.bsky.actor.putPreferences, auth/com.atproto.admin.getSubjectStatus, auth/com.atproto.admin.updateSubjectStatus, auth/com.atproto.identity.getRecommendedDidCredentials, auth/com.atproto.identity.requestPlcOperationSignature, auth/com.atproto.identity.signPlcOperation, auth/com.atproto.identity.submitPlcOperation, auth/com.atproto.identity.updateHandle, auth/com.atproto.repo.importRepo, auth/com.atproto.repo.listMissingBlobs, auth/com.atproto.server.activateAccount, auth/com.atproto.server.checkAccountStatus, auth/com.atproto.server.confirmEmail, auth/com.atproto.server.createInviteCode, auth/com.atproto.server.createInviteCodes, auth/com.atproto.server.deactivateAccount, auth/com.atproto.server.deleteAccount, auth/com.atproto.server.getServiceAuth, auth/com.atproto.server.requestAccountDelete, auth/com.atproto.server.requestEmailConfirmation, auth/com.atproto.server.requestEmailUpdate, auth/com.atproto.server.requestPasswordReset, auth/com.atproto.server.reserveKemKey, auth/com.atproto.server.reserveSigningKey, auth/com.atproto.server.resetPassword, auth/com.atproto.server.updateEmail, blobs, identity/drift, identity/handles, identity/plc, migration, params/app.bsky.actor.getPreferences, params/app.bsky.actor.putPreferences, params/com.atproto.admin.getSubjectStatus, params/com.atproto.admin.updateSubjectStatus, params/com.atproto.identity.getRecommendedDidCredentials, params/com.atproto.identity.requestPlcOperationSignature, params/com.atproto.identity.signPlcOperation, params/com.atproto.identity.submitPlcOperation, params/com.atproto.identity.updateHandle, params/com.atproto.repo.importRepo, params/com.atproto.repo.listMissingBlobs, params/com.atproto.server.activateAccount, params/com.atproto.server.checkAccountStatus, params/com.atproto.server.confirmEmail, params/com.atproto.server.createInviteCode, params/com.atproto.server.createInviteCodes, params/com.atproto.server.deactivateAccount, params/com.atproto.server.deleteAccount, params/com.atproto.server.getServiceAuth, params/com.atproto.server.requestAccountDelete, params/com.atproto.server.requestEmailConfirmation, params/com.atproto.server.requestEmailUpdate, params/com.atproto.server.requestPasswordReset, params/com.atproto.server.reserveKemKey, params/com.atproto.server.reserveSigningKey, params/com.atproto.server.resetPassword, params/com.atproto.server.updateEmail, proxy, server/email, server/lifecycle, server/password reset, server/signup, status/app.bsky.actor.getPreferences, status/app.bsky.actor.putPreferences, status/com.atproto.identity.getRecommendedDidCredentials, status/com.atproto.identity.requestPlcOperationSignature, status/com.atproto.identity.signPlcOperation, status/com.atproto.identity.submitPlcOperation, status/com.atproto.identity.updateHandle, status/com.atproto.repo.importRepo, status/com.atproto.repo.listMissingBlobs, status/com.atproto.server.activateAccount, status/com.atproto.server.checkAccountStatus, status/com.atproto.server.confirmEmail, status/com.atproto.server.deactivateAccount, status/com.atproto.server.deleteAccount, status/com.atproto.server.getServiceAuth, status/com.atproto.server.requestAccountDelete, status/com.atproto.server.requestEmailConfirmation, status/com.atproto.server.requestEmailUpdate, status/com.atproto.server.requestPasswordReset, status/com.atproto.server.reserveKemKey, status/com.atproto.server.reserveSigningKey, status/com.atproto.server.resetPassword, status/com.atproto.server.updateEmail, transport/app.bsky.actor.getPreferences, transport/app.bsky.actor.putPreferences, transport/com.atproto.admin.getSubjectStatus, transport/com.atproto.admin.updateSubjectStatus, transport/com.atproto.identity.getRecommendedDidCredentials, transport/com.atproto.identity.requestPlcOperationSignature, transport/com.atproto.identity.signPlcOperation, transport/com.atproto.identity.submitPlcOperation, transport/com.atproto.identity.updateHandle, transport/com.atproto.repo.importRepo, transport/com.atproto.repo.listMissingBlobs, transport/com.atproto.server.activateAccount, transport/com.atproto.server.checkAccountStatus, transport/com.atproto.server.confirmEmail, transport/com.atproto.server.createInviteCode, transport/com.atproto.server.createInviteCodes, transport/com.atproto.server.deactivateAccount, transport/com.atproto.server.deleteAccount, transport/com.atproto.server.getServiceAuth, transport/com.atproto.server.requestAccountDelete, transport/com.atproto.server.requestEmailConfirmation, transport/com.atproto.server.requestEmailUpdate, transport/com.atproto.server.requestPasswordReset, transport/com.atproto.server.reserveKemKey, transport/com.atproto.server.reserveSigningKey, transport/com.atproto.server.resetPassword, transport/com.atproto.server.updateEmail.

## Unwritten in thirteenth-m2: 0

none.

## Real in thirteenth-m2: 0

none.

## Accepted differences in thirteenth-m2: 284

A scenario passes with these. conformance/allow.yaml says why each kind is meant.

| Count | Kind |
|---|---|
| 92 | db-walls-around-the-answers-of-others |
| 54 | db-no-dpop-proofs |
| 18 | proxy-header-after-auth |
| 15 | db-type-without-a-slash |
| 13 | db-no-etag-for-the-errors-of-others |
| 12 | token-from-before-a-takedown |
| 12 | import-bad-car |
| 10 | db-blobs-and-cars-stay-as-they-are |
| 7 | fetch-headers |
| 6 | db-off-or-on-again-is-no-news |
| 4 | db-access-tokens-have-an-epoch |
| 4 | upstream-encoding |
| 4 | import-re-signs |
| 4 | token-of-deleted-account |
| 3 | db-service-auth-of-a-gone-account |
| 3 | import-another-did-status |
| 3 | db-activate-a-gone-account |
| 2 | token-of-ended-session |
| 2 | db-proxy-to-a-did-that-leads-nowhere |
| 2 | db-credentials-of-a-gone-account |
| 1 | db-a-body-that-is-not-what-it-says |
| 1 | db-a-changed-address-is-held |
| 1 | db-a-reset-confirms-the-address |
| 1 | empty-new-password |
| 1 | db-no-old-session-says-who-it-is-during-a-takedown |
| 1 | operation-in-a-message |
| 1 | report-etag |
| 1 | db-com-atproto-stays-here |
| 1 | malformed-proxy-header |
| 1 | db-sign-up-asks-others-last |
| 1 | db-an-account-that-came-begins-with-another-epoch |
| 1 | import-another-did |
| 1 | db-sign-up-asks-others-last-also-for-a-did-that-is-here |
| 1 | db-no-old-session-turns-an-account-on |

Methods that are missing: none.
