# What an app needs for each method

Written by the test `what_each_method_needs`, which asks the server with each token, until it isn't told any more that a permission is missing. It fails if this file says
something else. AppView, moderation and reports are view.zz, mods.zz and reports.zz there.

| Method | asked with | an app needs, beside `atproto` |
|---|---|---|
| app.bsky.actor.getPreferences |  | `rpc:app.bsky.actor.getPreferences?aud=did:web:view.zz%23bsky_appview` |
| app.bsky.actor.getProfile | `actor=a.zz` | `rpc:app.bsky.actor.getProfile?aud=did:web:view.zz%23bsky_appview` |
| app.bsky.actor.getProfiles | `actors=a.zz` | `rpc:app.bsky.actor.getProfiles?aud=did:web:view.zz%23bsky_appview` |
| app.bsky.actor.putPreferences | `{"preferences":[]}` | `rpc:app.bsky.actor.putPreferences?aud=did:web:view.zz%23bsky_appview` |
| app.bsky.feed.getActorLikes | `actor=a.zz` | `rpc:app.bsky.feed.getActorLikes?aud=did:web:view.zz%23bsky_appview` |
| app.bsky.feed.getAuthorFeed | `actor=a.zz` | `rpc:app.bsky.feed.getAuthorFeed?aud=did:web:view.zz%23bsky_appview` |
| app.bsky.feed.getFeed | `feed=at://did:web:feeds.zz/app.bsky.feed.generator/x` | `rpc:app.bsky.feed.getFeed?aud=did:web:view.zz%23bsky_appview` and `rpc:app.bsky.feed.getFeedSkeleton?aud=did:web:view.zz%23bsky_appview` |
| app.bsky.feed.getPostThread | `uri=at://did:web:feeds.zz/app.bsky.feed.generator/x` | `rpc:app.bsky.feed.getPostThread?aud=did:web:view.zz%23bsky_appview` |
| app.bsky.feed.getTimeline |  | `rpc:app.bsky.feed.getTimeline?aud=did:web:view.zz%23bsky_appview` |
| app.bsky.graph.getFollows (not ours) | `actor=a.zz` | `rpc:app.bsky.graph.getFollows?aud=did:web:view.zz%23bsky_appview` |
| app.bsky.notification.registerPush | `{"serviceDid":"did:web:view.zz","token":"t","platform":"ios","appId":"a"}` | `rpc:app.bsky.notification.registerPush?aud=did:web:view.zz%23bsky_notif` |
| app.bsky.notification.unregisterPush | `{"serviceDid":"did:web:view.zz","token":"t","platform":"ios","appId":"a"}` | `rpc:app.bsky.notification.unregisterPush?aud=did:web:view.zz%23bsky_notif` |
| chat.bsky.convo.getLog (not ours) | `Atproto-Proxy: did:web:chat.zz#bsky_chat` | `rpc:chat.bsky.convo.getLog?aud=did:web:chat.zz%23bsky_chat` |
| com.atproto.admin.deleteAccount | | **no app**: 401 as for nobody |
| com.atproto.admin.disableAccountInvites | | **no app**: 401 as for nobody |
| com.atproto.admin.disableInviteCodes | | **no app**: 401 as for nobody |
| com.atproto.admin.enableAccountInvites | | **no app**: 401 as for nobody |
| com.atproto.admin.getAccountInfo | | **no app**: 401 as for nobody |
| com.atproto.admin.getAccountInfos | | **no app**: 401 as for nobody |
| com.atproto.admin.getInviteCodes | | **no app**: 401 as for nobody |
| com.atproto.admin.getSubjectStatus | | **no app**: 401 as for nobody |
| com.atproto.admin.sendEmail | | **no app**: 401 as for nobody |
| com.atproto.admin.updateAccountEmail | | **no app**: 401 as for nobody |
| com.atproto.admin.updateAccountHandle | | **no app**: 401 as for nobody |
| com.atproto.admin.updateAccountPassword | | **no app**: 401 as for nobody |
| com.atproto.admin.updateSubjectStatus | | **no app**: 401 as for nobody |
| com.atproto.identity.getRecommendedDidCredentials |  | any app |
| com.atproto.identity.requestPlcOperationSignature |  | `identity:*` |
| com.atproto.identity.resolveHandle | | takes no session, and doesn't look at the token |
| com.atproto.identity.signPlcOperation | `{}` | `identity:*` |
| com.atproto.identity.submitPlcOperation | `{"operation":{}}` | `identity:*` |
| com.atproto.identity.updateHandle | `{"handle":"alice-new.pds.test"}` | `identity:handle` |
| com.atproto.moderation.createReport | `{"reasonType":"com.atproto.moderation.defs#reasonSpam","subject":{"$type":"com.atproto.admin.defs#repoRef","did":"did:web:a.zz"}}` | `rpc:com.atproto.moderation.createReport?aud=did:web:reports.zz%23atproto_labeler` |
| com.atproto.repo.applyWrites | `{"repo":"DID","writes":[{"$type":"com.atproto.repo.applyWrites#create","collection":"com.example.note","rkey":"a-create","value":{}}]}` | `repo:com.example.note?action=create` |
| com.atproto.repo.createRecord | `{"repo":"DID","collection":"com.example.note","record":{}}` | `repo:com.example.note?action=create` |
| com.atproto.repo.deleteRecord | `{"repo":"DID","collection":"com.example.note","rkey":"a"}` | `repo:com.example.note?action=delete` |
| com.atproto.repo.describeRepo | | takes no session, and doesn't look at the token |
| com.atproto.repo.getRecord | | takes no session, and doesn't look at the token |
| com.atproto.repo.importRepo | `x` | `account:repo?action=manage` |
| com.atproto.repo.listMissingBlobs |  | any app |
| com.atproto.repo.listRecords | | takes no session, and doesn't look at the token |
| com.atproto.repo.putRecord | `{"repo":"DID","collection":"com.example.note","rkey":"a","record":{}}` | `repo:com.example.note?action=create` and `repo:com.example.note?action=update` |
| com.atproto.repo.uploadBlob | `hello` | `blob:text/plain` |
| com.atproto.server.activateAccount |  | **no app**: 403 Account reactivation is not available with OAuth credentials. Sign in to your account management page to reactivate. |
| com.atproto.server.checkAccountStatus |  | any app |
| com.atproto.server.confirmEmail | `{"email":"alice@example.com","token":"x"}` | `account:email?action=manage` |
| com.atproto.server.createAccount | | **no app**: 401 Invalid authorization header |
| com.atproto.server.createAppPassword | `{"name":"x"}` | **no app**: 403 OAuth credentials are not supported for this endpoint |
| com.atproto.server.createInviteCode | | **no app**: 401 as for nobody |
| com.atproto.server.createInviteCodes | | **no app**: 401 as for nobody |
| com.atproto.server.createSession | | takes no session, and doesn't look at the token |
| com.atproto.server.deactivateAccount | `{}` | `account:status?action=manage` |
| com.atproto.server.deleteAccount | | takes no session, and doesn't look at the token |
| com.atproto.server.deleteSession | | **no app**: 401 as for nobody |
| com.atproto.server.describeServer | | takes no session, and doesn't look at the token |
| com.atproto.server.getAccountInviteCodes |  | **no app**: 403 OAuth credentials are not supported for this endpoint |
| com.atproto.server.getServiceAuth | `aud=did:web:a.zz#x&lxm=com.example.thing` | `rpc:com.example.thing?aud=did:web:a.zz%23x` |
| com.atproto.server.getSession |  | any app |
| com.atproto.server.listAppPasswords |  | **no app**: 403 OAuth credentials are not supported for this endpoint |
| com.atproto.server.refreshSession | | **no app**: 401 as for nobody |
| com.atproto.server.requestAccountDelete |  | **no app**: 403 OAuth credentials are not supported for this endpoint |
| com.atproto.server.requestEmailConfirmation |  | `account:email?action=manage` |
| com.atproto.server.requestEmailUpdate |  | **no app**: 403 Use the account manager interface to update email address associated with an account |
| com.atproto.server.requestPasswordReset | | takes no session, and doesn't look at the token |
| com.atproto.server.reserveKemKey | | takes no session, and doesn't look at the token |
| com.atproto.server.reserveSigningKey | | takes no session, and doesn't look at the token |
| com.atproto.server.resetPassword | | takes no session, and doesn't look at the token |
| com.atproto.server.revokeAppPassword | `{"name":"x"}` | **no app**: 403 OAuth credentials are not supported for this endpoint |
| com.atproto.server.updateEmail | `{"email":"other@example.com"}` | **no app**: 403 Use the account manager interface to update email address associated with an account |
| com.atproto.sync.getBlob | `did=DID&cid=bafkreihdwdcefgh4dqkjv67uzcmw7ojee6xedzdetojuzjevtenxquvyku` | any app |
| com.atproto.sync.getBlocks | `did=DID&cids=bafkreihdwdcefgh4dqkjv67uzcmw7ojee6xedzdetojuzjevtenxquvyku` | any app |
| com.atproto.sync.getCheckout | `did=DID` | any app |
| com.atproto.sync.getHead | `did=DID` | any app |
| com.atproto.sync.getLatestCommit | `did=DID` | any app |
| com.atproto.sync.getRecord | `did=DID&collection=com.example.note&rkey=a` | any app |
| com.atproto.sync.getRepo | `did=DID` | any app |
| com.atproto.sync.getRepoStatus | | takes no session, and doesn't look at the token |
| com.atproto.sync.listBlobs | `did=DID` | any app |
| com.atproto.sync.listRepos | | takes no session, and doesn't look at the token |
| com.atproto.temp.checkSignupQueue |  | **no app**: 403 OAuth credentials are not supported for this endpoint |
| com.example.thing (not ours) | `{}` | `rpc:com.example.thing?aud=did:web:view.zz%23bsky_appview` |
| tools.ozone.moderation.emitEvent (not ours) | `{}` | `rpc:tools.ozone.moderation.emitEvent?aud=did:web:mods.zz%23atproto_labeler` |
