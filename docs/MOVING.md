# Moving an account in and out

An account can leave any PDS for any other and keep its DID, and with it everybody who follows it. This page says how to bring one to a diamondback server and how to take one away from it. Both go
the same way, so most of it is true of every PDS.

- [What comes along, and what doesn't](#what-comes-along-and-what-doesnt)
- [Before you go](#before-you-go)
- [With goat, in one command](#with-goat-in-one-command)
- [With goat, step by step](#with-goat-step-by-step)
- [With curl](#with-curl)
- [With a web page](#with-a-web-page)
- [Handles](#handles)
- [Large accounts](#large-accounts)
- [Accounts that aren't like others](#accounts-that-arent-like-others): `did:web`, back to a server where you were before, taken down, a server that is gone
- [What can go wrong, and how to go on](#what-can-go-wrong-and-how-to-go-on)
- [What can't be undone](#what-cant-be-undone)
- [For whoever runs a server](#for-whoever-runs-a-server)

The commands on this page are run by a test (`tools/moves/run.py --only page`), as they stand here, between this server and the reference PDS in both directions. It has a network of its own with a PLC directory, a relay
and somebody who follows that. Nobody has moved an account that anybody cares about with them yet.

## What comes along, and what doesn't

| | |
|---|---|
| Your DID, your followers, the likes and answers that others gave you | stay. They name your DID, and that is the same |
| Posts, likes, follows, lists, your profile | come along: the repository |
| Pictures, videos, captions | come along: the blobs, one by one |
| Preferences: feeds, muted words, the birth date | come along. An app that you signed in to with OAuth can't see the birth date, so a web page that works so leaves it behind, and you type it in again |
| Muted accounts, notifications, chats | don't move, as they aren't at your PDS. They go by your DID |
| Your handle | comes along if it is a domain of your own. One below the old server's name ends there |
| App passwords, apps that you signed in to | **don't come along.** Make new passwords, and sign in to the apps again |
| Your password, the second factor | are new. You choose a password at the new server |
| Permissioned spaces | not with the steps on this page |

**You are active at one server at a time.** The new account is off until the last step but one, and nobody sees it. The DID's document says where you live, and as soon as it names the new server, everybody
looks there.

## Before you go

You need

- **the account's own password** at the old server. An app password can't move it.
- **the mails of the old account.** The old server sends a code to them, and changes your DID only with that. If the address is an old one, change it first. diamondback gives nobody such a code
  for 72 hours after an address has been changed without a code from the one before.
- an address, a password and a handle for the new server, and an invite code if it wants one.
- **a key of your own, in your DID.** Nobody asks for it, but without it you depend on the old server's help. With it you can also leave a server that is gone or doesn't let you go.
- **a copy of your data.**

The last two, with [goat](https://github.com/bluesky-social/goat):

```bash
OLD=https://old.example.com           # where the account is
WHO=alice.old.example.com             # its handle now
read -rsp 'Its password: ' OLD_PASSWORD

goat key generate                     # keep the secret key where you keep passwords
OWN_KEY=did:key:zQ3sh...              # the public key that it printed
goat account login --pds-host "$OLD" -u "$WHO" -p "$OLD_PASSWORD"
goat account plc request-token
CODE=ABCDE-FGHIJ                      # from the mail
goat account plc add-rotation-key --first --token "$CODE" "$OWN_KEY"

goat repo export -o repo.car "$WHO"
goat blob export -o blobs "$WHO"
```

`--first` matters: the keys in a DID have an order, and for 72 hours a key can undo what one behind it has done.

**Don't post, like or follow while you move.** What you write at the old server after its repository was fetched isn't at the new one.

## With goat, in one command

For accounts with up to some hundred pictures and videos:

```bash
OLD=https://old.example.com           # where the account is
NEW=https://new.example.com           # where it goes
WHO=alice.old.example.com             # its handle now
NEW_HANDLE=alice.new.example.com
EMAIL=alice@example.org
INVITE=                               # a code, if the new server wants one
read -rsp 'The old password: ' OLD_PASSWORD
read -rsp 'A new password: ' NEW_PASSWORD

goat account login --pds-host "$OLD" -u "$WHO" -p "$OLD_PASSWORD"
goat account plc request-token
CODE=ABCDE-FGHIJ                      # from the mail. It works for 15 minutes
goat account migrate --pds-host "$NEW" --new-handle "$NEW_HANDLE" --new-email "$EMAIL" --new-password "$NEW_PASSWORD" --invite-code "$INVITE" --plc-token "$CODE"

goat account logout
goat account login --pds-host "$NEW" -u "$NEW_HANDLE" -p "$NEW_PASSWORD"
goat account missing-blobs            # has to print nothing
```

**Read what `migrate` prints.** It goes on when a file can't be moved, and says so with a line that has `WARN` in it. `missing-blobs` names those that aren't there, and the old server still has them: step 4 below brings them.

**The code is asked for before anything is moved, and it ends after 15 minutes.** If moving takes longer, `migrate` stops with `failed requesting PLC operation signature`. Nothing is lost then. The new server has everything already, so go on with step 6 below.

**It writes the new server's keys into your DID, and no others.** A key of your own that was in there is gone. Put it in again at the new server, with the commands under "Before you go".

## With goat, step by step

The same in pieces. Each of them can be done again if it fails. goat is signed in to one server at a time, so there are some changes between them.

```bash
OLD=https://old.example.com           # where the account is
NEW=https://new.example.com           # where it goes
WHO=alice.old.example.com             # its handle now
NEW_HANDLE=alice.new.example.com
EMAIL=alice@example.org
INVITE=                               # a code, if the new server wants one
read -rsp 'The old password: ' OLD_PASSWORD
read -rsp 'A new password: ' NEW_PASSWORD

at_old() { goat account logout; goat account login --pds-host "$OLD" -u "$DID" -p "$OLD_PASSWORD"; }
at_new() { goat account logout; goat account login --pds-host "$NEW" -u "$DID" -p "$NEW_PASSWORD"; }

# 1. An account at the new server, for the same DID. It is off.
goat account login --pds-host "$OLD" -u "$WHO" -p "$OLD_PASSWORD"
DID=$(goat resolve --did "$WHO")
NEW_DID=$(goat pds describe "$NEW" | jq -r .did)
TOKEN=$(goat account service-auth --lxm com.atproto.server.createAccount --aud "$NEW_DID" --duration-sec 600)
goat account create --pds-host "$NEW" --existing-did "$DID" --service-auth "$TOKEN" --handle "$NEW_HANDLE" --email "$EMAIL" --password "$NEW_PASSWORD" --invite-code "$INVITE"

# 2. What there is to move
goat repo export -o repo.car "$DID"
goat blob export -o blobs --pds-host "$OLD" "$DID"
goat bsky prefs export > preferences.json

# 3. The repository. It comes before the files: once the records are there, the server knows which files it waits for.
at_new
goat repo import repo.car

# 4. The files that aren't there yet. Do this again until the last command prints nothing.
goat account missing-blobs | cut -f1 | while read -r cid; do goat blob upload "blobs/$cid" > /dev/null; done
goat account missing-blobs

# 5. The preferences
goat bsky prefs import preferences.json

# 6. The DID. This is the step that moves you.
goat account plc recommended > recommended.json
at_old
goat account plc request-token
CODE=ABCDE-FGHIJ                      # from the mail
goat account plc sign --token "$CODE" recommended.json > signed.json
at_new
goat account plc submit signed.json

# 7. On at the new server, off at the old one
goat account activate
at_old
goat account deactivate
```

To keep a key of your own, put it into `recommended.json` before it is signed, in front of the others in `rotationKeys`.

## With curl

You need `curl` and `jq`. This is also what every other tool does, request by request.

```bash
OLD=https://old.example.com           # where the account is
NEW=https://new.example.com           # where it goes
WHO=alice.old.example.com             # its handle now
NEW_HANDLE=alice.new.example.com
EMAIL=alice@example.org
INVITE=                               # a code, if the new server wants one
OWN_KEY=                              # did:key:..., a key of your own for the DID, if you have one
read -rsp 'The old password: ' OLD_PASSWORD
read -rsp 'A new password: ' NEW_PASSWORD

umask 077                             # what is written here has tokens in it
JSON='Content-Type: application/json'
ask() { curl --silent --show-error --fail-with-body "$@"; }
session() { jq -n --arg id "$2" --arg password "$3" '{identifier: $id, password: $password}' | ask -H "$JSON" -d @- "$1/xrpc/com.atproto.server.createSession"; }

# 1. An account at the new server, for the same DID. It is off.
old=$(session "$OLD" "$WHO" "$OLD_PASSWORD")
DID=$(jq -r .did <<< "$old")
AT_OLD="Authorization: Bearer $(jq -r .accessJwt <<< "$old")"
NEW_DID=$(ask "$NEW/xrpc/com.atproto.server.describeServer" | jq -r .did)
TOKEN=$(ask -H "$AT_OLD" "$OLD/xrpc/com.atproto.server.getServiceAuth?aud=$NEW_DID&lxm=com.atproto.server.createAccount" | jq -r .token)
jq -n --arg did "$DID" --arg handle "$NEW_HANDLE" --arg email "$EMAIL" --arg password "$NEW_PASSWORD" --arg code "$INVITE" \
    '{did: $did, handle: $handle, email: $email, password: $password} + if $code == "" then {} else {inviteCode: $code} end' |
  ask -H "Authorization: Bearer $TOKEN" -H "$JSON" -d @- "$NEW/xrpc/com.atproto.server.createAccount" > /dev/null
AT_NEW="Authorization: Bearer $(session "$NEW" "$DID" "$NEW_PASSWORD" | jq -r .accessJwt)"

# 2. The repository
ask -o repo.car "$OLD/xrpc/com.atproto.sync.getRepo?did=$DID"
ask -H "$AT_NEW" -H 'Content-Type: application/vnd.ipld.car' -X POST -T repo.car "$NEW/xrpc/com.atproto.repo.importRepo"

# 3. The files that aren't there yet. Do this again until it prints nothing.
cursor=
while page=$(ask -H "$AT_NEW" "$NEW/xrpc/com.atproto.repo.listMissingBlobs?limit=500${cursor:+&cursor=$cursor}"); do
  for cid in $(jq -r '.blobs[].cid' <<< "$page"); do
    type=$(ask -o file -w '%{content_type}' "$OLD/xrpc/com.atproto.sync.getBlob?did=$DID&cid=$cid") &&
      ask -o /dev/null -H "$AT_NEW" -H "Content-Type: $type" -X POST -T file "$NEW/xrpc/com.atproto.repo.uploadBlob" || echo "$cid is still missing"
  done
  cursor=$(jq -r '.cursor // empty' <<< "$page")
  [ -n "$cursor" ] || break
done

# 4. The preferences
ask -H "$AT_OLD" "$OLD/xrpc/app.bsky.actor.getPreferences" | ask -H "$AT_NEW" -H "$JSON" -d @- "$NEW/xrpc/app.bsky.actor.putPreferences"

# 5. Is everything there? importedBlobs has to be expectedBlobs, and indexedRecords what the old server says. validDid is false until step 6.
ask -H "$AT_NEW" "$NEW/xrpc/com.atproto.server.checkAccountStatus" | jq
ask -H "$AT_OLD" "$OLD/xrpc/com.atproto.server.checkAccountStatus" | jq

# 6. The DID. This is the step that moves you.
ask -H "$AT_OLD" -X POST "$OLD/xrpc/com.atproto.identity.requestPlcOperationSignature"
CODE=ABCDE-FGHIJ                      # from the mail
ask -H "$AT_NEW" "$NEW/xrpc/com.atproto.identity.getRecommendedDidCredentials" |
  jq --arg token "$CODE" --arg own "$OWN_KEY" '. + {token: $token} | if $own == "" then . else .rotationKeys = [$own] + .rotationKeys end' |
  ask -H "$AT_OLD" -H "$JSON" -d @- "$OLD/xrpc/com.atproto.identity.signPlcOperation" > signed.json
ask -H "$AT_NEW" -H "$JSON" -d @signed.json "$NEW/xrpc/com.atproto.identity.submitPlcOperation"

# 7. On at the new server, off at the old one
ask -H "$AT_NEW" -X POST "$NEW/xrpc/com.atproto.server.activateAccount"
ask -H "$AT_OLD" -H "$JSON" -d '{}' "$OLD/xrpc/com.atproto.server.deactivateAccount"
```

A session lasts for two hours. If an answer is `ExpiredToken`, get `AT_OLD` and `AT_NEW` again with the lines of step 1, and go on where you were.

## With a web page

There are pages that do all of this in your browser, such as [PDS MOOver](https://pdsmoover.com). Whoever made such a page could take your account while you use it, so choose one that you trust.

**Those that ask for your password** need the account's own, at both servers.

**Those that sign you in at the old server** (OAuth) show you that server's page. If that is a diamondback, the first lines there, each with "Careful", are these:

| The page says | What the app can do with that alone |
|---|---|
| Open an account with your identity on any other server. That is how an account moves away | open an account elsewhere for your DID. It stays off there, as your DID still names this server, and nobody who follows you sees anything of it |
| Change your identity. With that it can take your account away from you for good | change your handle, and have the code mailed to you |
| Turn your account off and on | turn it off. You can turn it on again |

**With the first two and the code from the mail it can move your account for good, to a server of its choice.** So type the code into a page only if you want exactly that, and look at the address of the page
first. An app that isn't there to move accounts has no use for the first line. Allow it only if you are moving.

`/account` at a diamondback server shows which apps have access, and ends it.

## Handles

- **Below the old server's name** (`alice.old.example.com`): it can't come along. You take one below the new server's name, or a domain of your own.
- **A domain of your own**: change nothing, and give it as the new handle. It leads to your DID by the DNS (a TXT record at `_atproto.alice.example.org` that says `did=did:plc:...`) or by a file
  (`https://alice.example.org/.well-known/atproto-did` with the DID in it), and the DID stays the same. The new server looks before it opens the account.
- **From now on a domain of your own**: move first, with a handle below the new server's name, and change it there afterwards.

Others see a new handle within minutes. Some keep the old one for up to a day.

## Large accounts

- **The code from the mail works for 15 minutes.** `goat account migrate` asks for it first. A file takes about a second between two servers that are far from each other, so with more than some
  hundred of them take the steps, where the code comes last.
- **Files.** A server lets an account upload so many in a day. The reference takes 1,000, whatever they are, so a move there with more takes several days: go on with the files of `missing-blobs` the next day.
  Here those that your records name don't count for that, up to 50,000 a day. The largest upload is a setting of each server, and `describeServer` doesn't say it. Here it is 5 MB if the
  operator hasn't changed it, and larger videos are refused with a 413, `request entity too large`.
- **The repository** goes in one request, whatever its size. If the server is behind a proxy such as Cloudflare's, that has a limit of its own for one request, which is 100 MB for most. A million records are about 330 MB.
- **Patience.** `goat repo import` waits for 5 minutes, and so does everything that is made with Node's `fetch`, unless it says otherwise. `curl` waits for as long as it takes. If the client has given up, look at
  `checkAccountStatus`: the server may have got further than the client knows.

## Accounts that aren't like others

### did:web

Your DID is a file on a domain of your own, so no server can change it, and there is no code from a mail. Do the steps for goat or curl without the sixth. In its place, ask the new server what your
document has to say, and write that into `https://YOUR.DOMAIN/.well-known/did.json`:

```bash
goat account plc recommended          # at the new server
```

`verificationMethods.atproto`, without the `did:key:` in front, is the `publicKeyMultibase` of the key with the id `#atproto`, the endpoint is the one of the service `#atproto_pds`, and `alsoKnownAs` has your handle.
Then activate the account.

### Back to a server where you were before

It may still have your account, turned off. Then you can't open one there. Do the same steps without the first, with the password and the handle that you had there. The repository that you bring takes the place of the old one: what you have deleted elsewhere is
gone here too.

### An account that was taken down

It may leave a diamondback server. Its owner signs in with `"allowTakendown": true` in the body of `createSession`. goat and most pages don't offer that, but with curl you add it to `session`, and send
`-H "$AT_OLD"` with getRepo and getBlob too. The birth date isn't in the preferences that such a session sees. A reference server doesn't let such an account go today, and its operator has to help.

### The old server is gone, or sends no code

With a key of your own in the DID you don't need it. Here `repo.car` and `blobs` are the copies from "Before you go", and the `did:plc` is looked up in the directory:

```bash
NEW=https://new.example.com           # where the account goes
DID=did:plc:...
NEW_HANDLE=alice.new.example.com
EMAIL=alice@example.org
INVITE=                               # a code, if the new server wants one
read -rsp 'A new password: ' NEW_PASSWORD
read -rsp 'Your own secret key: ' OWN_SECRET

change() { goat plc update "$@" "$DID" > operation.json && goat plc sign --plc-signing-key "$OWN_SECRET" operation.json > signed.json && goat plc submit --did "$DID" signed.json; }

# 1. A new signing key for the account, which speaks for it for as long as this takes
goat key generate --terse > signing.key
SIGNING=$(cat signing.key)
change --atproto-key "$(goat key inspect "$SIGNING" | grep -o 'did:key:.*')"

# 2. An account at the new server, for the same DID
NEW_DID=$(goat pds describe "$NEW" | jq -r .did)
TOKEN=$(goat account service-auth-offline --atproto-signing-key "$SIGNING" --iss "$DID" --lxm com.atproto.server.createAccount --aud "$NEW_DID")
goat account create --pds-host "$NEW" --existing-did "$DID" --service-auth "$TOKEN" --handle "$NEW_HANDLE" --email "$EMAIL" --password "$NEW_PASSWORD" --invite-code "$INVITE"

# 3. What you have a copy of
goat account login --pds-host "$NEW" -u "$DID" -p "$NEW_PASSWORD"
goat repo import repo.car
goat account missing-blobs | cut -f1 | while read -r cid; do goat blob upload "blobs/$cid" > /dev/null; done

# 4. The new server's key and address into the DID, and on
goat account plc recommended > recommended.json
change --atproto-key "$(jq -r .verificationMethods.atproto recommended.json)" --pds "$NEW" --handle "$NEW_HANDLE" --add-rotation-key "$(jq -r '.rotationKeys[0]' recommended.json)"
goat account activate
```

Without a key of your own nobody but the old server's operator can change the DID, and without that it can't move.

## What can go wrong, and how to go on

Until step 6 of the lists above nothing has changed for anybody: the account goes on at the old server, and what is at the new one can be deleted there or left. **After step 6 go on to the end.** In between nobody can
reach you, as the DID names a server where the account is still off.

| It says | What that means, and what to do |
|---|---|
| `Repo already exists`, `AlreadyExists` | the new server has an account for your DID, from an earlier try or an earlier life. Sign in there with the password that you gave it then, and go on with the next step |
| `Handle already taken` | choose another one |
| `Provided invite code not available` | the server wants a code, and this one is used up or wrong |
| `Missing auth to create account with did: ...`, or that a token isn't good | the token of step 1 is good for a minute, or for as long as you asked. Get another one |
| `insufficient access to request a service auth token` | you have signed in with an app password. It takes the account's own |
| `Token is expired`, `Token is invalid` with the code | it is older than 15 minutes, or a newer one was mailed. Ask for another one |
| No mail comes | look into the spam. The server may send none, and a diamondback that doesn't says so. Then its operator can put a key of yours into your DID, and [you sign for yourself](#the-old-server-is-gone-or-sends-no-code) |
| `The email address of this account was changed lately, ...` | wait until the time that it names, or use the code in the mail that went to the address before |
| `This server changes no DIDs in the PLC directory` | the operator has turned that off (`DIAMONDBACK_PLC_WRITES`). Ask them, or use a key of your own |
| 413 `PayloadTooLarge`, or a 413 with a page of HTML | the first is the server's: a file is larger than it takes, or the repository is. The second comes from a proxy in front of it: ask the operator for a way past it |
| `The repository isn't whole: ...` | the import was cut off. Send the same file again, then activate |
| `DID document atproto_pds service endpoint does not match PDS public url`, `Server rotation key not included in PLC DID data` | step 6 hasn't happened yet, or named something else. Look at `goat account plc current` |
| `RateLimitExceeded` | wait until the time in the header `RateLimit-Reset`, and go on where you were |
| Pictures are missing after the move | `goat account missing-blobs` at the new server names them. As long as the old one still has the account, step 4 for goat, or step 3 for curl, brings them |
| Others see the account as deactivated, or your posts don't show | wait for some minutes. The old server's "off" may have reached others after the new one's "on", and a diamondback says its own once more after a minute. If it stays so, turn the account off and on again at the new server (`goat account deactivate`, `goat account activate`) |

**Leave the old account where it is, turned off, for some weeks.** It costs nothing, it still has every file, and you can go back to it. Then delete it there, at the old server. That deletes nothing at the new one.

## What can't be undone

- **The PLC directory keeps every operation for good**, and everybody can read it: where the account was, under which handles, and when.
- **After the move the old server has no say in your DID any more.** You come back by moving again, and it is the new server that has to help then. With a key of your own that comes first in the list you can take back
  what somebody else's key did, for 72 hours. After that nobody can.
- **Whoever has the code from the mail and your session can take the account for good.** No server will ever ask you for that code on the phone or in a message.
- **App passwords and the access of apps** end at the old server when you delete the account there. They never work at the new one.
- **An import replaces.** What was in the account at the new server before, and isn't in the file, is deleted.

## For whoever runs a server

- **People can only come and go if the server may write to the directory** (`DIAMONDBACK_PLC_WRITES=true`, with `DIAMONDBACK_PLC_URL=https://plc.directory`) **and sends mails** (`DIAMONDBACK_MAIL_FROM`). Leave both on for as long as somebody has an account, or they can't leave. A `did:web` needs neither.
- `DIAMONDBACK_BLOB_LIMIT` is 5 MB if you don't set it. Bluesky's servers take videos of up to 100 MB, and an account that has some can't bring them otherwise.
- `DIAMONDBACK_ACCOUNT_BLOBS` limits what the files of one account may take. An account that moves in may upload 50,000 files a day, if its records name them, so without that limit it is the free space on the disk that ends it (`DIAMONDBACK_KEEP_FREE`).
- A proxy in front must take the whole repository in one request, and wait until the server has answered.
- Which of all this is ours and not the reference's is in [SURFACE.md](SURFACE.md), and what an app needs for it in [crates/server/OAUTH.md](../crates/server/OAUTH.md), "Moving away with an app".
