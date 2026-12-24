# Moving an account in and out

An account can leave any PDS for any other and keep its DID, and with it everybody who follows it. This page says how to bring one to a diamondback server and how to take one away from it. Both go
the same way, so most of it is true of every PDS.

- [What comes along, and what doesn't](#what-comes-along-and-what-doesnt)
- [Before you go](#before-you-go)
- [With goat, in one command](#with-goat-in-one-command)
- [With goat, step by step](#with-goat-step-by-step)
- [With curl](#with-curl)
- [With a web page](#with-a-web-page)
- [From Bluesky's servers](#from-blueskys-servers), and back to them
- [Handles](#handles)
- [Large accounts](#large-accounts), [a server that fetches them](#the-new-server-fetches-it), and [a repository in pieces](#a-repository-that-is-larger-than-a-proxy-lets-through)
- [Accounts that aren't like others](#accounts-that-arent-like-others): `did:web`, back to a server where you were before, taken down, a server that is gone
- [What can go wrong, and how to go on](#what-can-go-wrong-and-how-to-go-on)
- [What can't be undone](#what-cant-be-undone)
- [For whoever runs a server](#for-whoever-runs-a-server)

The commands on this page are run by a test (`tools/moves/run.py --only page`), as they stand here, between this server and the reference PDS in both directions, and with a stand-in for bsky.social. It has a network of its own with a PLC directory, a relay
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
| Your password, the second factor | are new. You choose a password at the new server. A YubiKey that you added at a diamondback stays behind, so **until you add it at the new server the password alone is enough there** |
| Permissioned spaces | come along if both servers have them, with [a step more](#an-account-with-spaces) |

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
WHO=alice.old.example.com             # your handle now, or your DID
SIGN_IN_CODE=                         # empty at first, see below
read -rsp 'The password: ' OLD_PASSWORD

goat key generate                     # keep the secret key where you keep passwords
OWN_KEY=did:key:zQ3sh...              # the public key that it printed
goat account login -u "$WHO" -p "$OLD_PASSWORD" --auth-factor-token "$SIGN_IN_CODE"
goat account plc request-token
CODE=ABCDE-FGHIJ                      # from the mail
goat account plc add-rotation-key --first --token "$CODE" "$OWN_KEY"

goat repo export -o repo.car "$WHO"
goat blob export -o blobs "$WHO"
```

`--first` matters: the keys in a DID have an order, and for 72 hours a key can undo what one behind it has done.

**If signing in takes a code from a mail as well**, `login` ends with `AuthFactorTokenRequired`, and the mail is on its way. Put its code into `SIGN_IN_CODE` and do that line once more. It is another code than the one for the DID, and good for one time. That holds for
all commands on this page that sign in at the old server.

**If the old server is a diamondback and you have a YubiKey there**, no mail comes for signing in. Type `SIGN_IN_CODE=`, touch the key, and it types the rest and presses Enter. Do that anew before each command that signs in, as every touch is good once. The code for the DID still comes by mail.

**Don't post, like or follow while you move.** What you write at the old server after its repository was fetched isn't at the new one.

## With goat, in one command

For accounts with up to some hundred pictures and videos:

```bash
WHO=alice.old.example.com             # your handle now, or your DID
NEW=https://new.example.com           # where the account goes
NEW_HANDLE=alice.new.example.com
EMAIL=alice@example.org
INVITE=                               # a code, if the new server wants one
SIGN_IN_CODE=                         # empty at first, see "Before you go"
read -rsp 'The old password: ' OLD_PASSWORD
read -rsp 'A new password: ' NEW_PASSWORD

goat account login -u "$WHO" -p "$OLD_PASSWORD" --auth-factor-token "$SIGN_IN_CODE"
goat account plc request-token
CODE=ABCDE-FGHIJ                      # from the mail. It works for 15 minutes
goat account migrate --pds-host "$NEW" --new-handle "$NEW_HANDLE" --new-email "$EMAIL" --new-password "$NEW_PASSWORD" --invite-code "$INVITE" --plc-token "$CODE"

goat account logout
goat account login --pds-host "$NEW" -u "$NEW_HANDLE" -p "$NEW_PASSWORD"
goat account missing-blobs            # has to print nothing
```

goat finds the old server by itself, by what your DID says. **Don't name it with `--pds-host`**, least of all `bsky.social`: [that is no server that has your posts](#from-blueskys-servers).

**Read what `migrate` prints.** It goes on when a file can't be moved, and says so with a line that has `WARN` in it. `missing-blobs` names those that aren't there, and the old server still has them: step 4 below brings them.

**The code is asked for before anything is moved, and it ends after 15 minutes.** If moving takes longer, `migrate` stops with `failed requesting PLC operation signature`. Nothing is lost then. The new server has everything already, so go on with step 6 below.

**It writes the new server's keys into your DID, and no others.** A key of your own that was in there is gone. Put it in again at the new server, with the commands under "Before you go".

## With goat, step by step

The same in pieces. Each of them can be done again if it fails. goat remembers one session, so here it gets a folder for each server.

```bash
WHO=alice.old.example.com             # your handle now, or your DID
NEW=https://new.example.com           # where the account goes
NEW_HANDLE=alice.new.example.com
EMAIL=alice@example.org
INVITE=                               # a code, if the new server wants one
SIGN_IN_CODE=                         # empty at first, see "Before you go"
read -rsp 'The old password: ' OLD_PASSWORD
read -rsp 'A new password: ' NEW_PASSWORD

umask 077                             # the folders have sessions in them
old() { XDG_STATE_HOME="$PWD/old" goat "$@"; }
new() { XDG_STATE_HOME="$PWD/new" goat "$@"; }

# 1. An account at the new server, for the same DID. It is off.
old account login -u "$WHO" -p "$OLD_PASSWORD" --auth-factor-token "$SIGN_IN_CODE"
DID=$(goat resolve --did "$WHO")
NEW_DID=$(goat pds describe "$NEW" | jq -r .did)
TOKEN=$(old account service-auth --lxm com.atproto.server.createAccount --aud "$NEW_DID" --duration-sec 600)
goat account create --pds-host "$NEW" --existing-did "$DID" --service-auth "$TOKEN" --handle "$NEW_HANDLE" --email "$EMAIL" --password "$NEW_PASSWORD" --invite-code "$INVITE"
new account login --pds-host "$NEW" -u "$DID" -p "$NEW_PASSWORD"

# 2. What there is to move
goat repo export -o repo.car "$DID"
goat blob export -o blobs "$DID"
old bsky prefs export > preferences.json

# 3. The repository. It comes before the files: once the records are there, the server knows which files it waits for.
new repo import repo.car

# 4. The files that aren't there yet. Do this again until the last command prints nothing.
new account missing-blobs | cut -f1 | while read -r cid; do new blob upload "blobs/$cid" > /dev/null; done
new account missing-blobs

# 5. The preferences
new bsky prefs import preferences.json

# 6. The DID. This is the step that moves you.
new account plc recommended > recommended.json
old account plc request-token
CODE=ABCDE-FGHIJ                      # from the mail
old account plc sign --token "$CODE" recommended.json > signed.json
new account plc submit signed.json

# 7. On at the new server, off at the old one
new account activate
old account deactivate
```

To keep a key of your own, put it into `recommended.json` before it is signed, in front of the others in `rotationKeys`.

## With curl

You need `curl` and `jq`. This is also what every other tool does, request by request.

```bash
OLD=https://old.example.com           # where you sign in now. That may be https://bsky.social
NEW=https://new.example.com           # where the account goes
WHO=alice.old.example.com             # your handle now, or your DID
NEW_HANDLE=alice.new.example.com
EMAIL=alice@example.org
INVITE=                               # a code, if the new server wants one
SIGN_IN_CODE=                         # empty at first, see "Before you go"
OWN_KEY=                              # did:key:..., a key of your own for the DID, if you have one
read -rsp 'The old password: ' OLD_PASSWORD
read -rsp 'A new password: ' NEW_PASSWORD

umask 077                             # what is written here has tokens in it
JSON='Content-Type: application/json'
ask() { curl --silent --show-error --fail-with-body "$@"; }
session() { jq -n --arg id "$2" --arg password "$3" --arg code "${4:-}" '{identifier: $id, password: $password} + if $code == "" then {} else {authFactorToken: $code} end' |
  ask -H "$JSON" -d @- "$1/xrpc/com.atproto.server.createSession"; }

# 1. An account at the new server, for the same DID. It is off.
old=$(session "$OLD" "$WHO" "$OLD_PASSWORD" "$SIGN_IN_CODE")
DID=$(jq -r .did <<< "$old")
AT_OLD="Authorization: Bearer $(jq -r .accessJwt <<< "$old")"
# From here on the server that the DID names. Several may stand behind the one where you sign in.
case $DID in did:web:*) document=https://${DID#did:web:}/.well-known/did.json ;; *) document=https://plc.directory/$DID ;; esac
OLD=$(ask "$document" | jq -r '.service[] | select(.id | endswith("#atproto_pds")).serviceEndpoint')
NEW_DID=$(ask "$NEW/xrpc/com.atproto.server.describeServer" | jq -r .did)
TOKEN=$(ask -H "$AT_OLD" "$OLD/xrpc/com.atproto.server.getServiceAuth?aud=$NEW_DID&lxm=com.atproto.server.createAccount" | jq -r .token)
jq -n --arg did "$DID" --arg handle "$NEW_HANDLE" --arg email "$EMAIL" --arg password "$NEW_PASSWORD" --arg code "$INVITE" \
    '{did: $did, handle: $handle, email: $email, password: $password} + if $code == "" then {} else {inviteCode: $code} end' |
  ask -H "Authorization: Bearer $TOKEN" -H "$JSON" -d @- "$NEW/xrpc/com.atproto.server.createAccount" > /dev/null
AT_NEW="Authorization: Bearer $(session "$NEW" "$DID" "$NEW_PASSWORD" | jq -r .accessJwt)"

# 2. The repository
ask -o repo.car "$OLD/xrpc/com.atproto.sync.getRepo?did=$DID"
ask -H "$AT_NEW" -H 'Content-Type: application/vnd.ipld.car' -X POST -T repo.car "$NEW/xrpc/com.atproto.repo.importRepo"

# 3. The files that aren't there yet. Do this again until it says that all are there.
cursor=
while page=$(ask -H "$AT_NEW" "$NEW/xrpc/com.atproto.repo.listMissingBlobs?limit=500${cursor:+&cursor=$cursor}"); do
  for cid in $(jq -r '.blobs[].cid' <<< "$page"); do
    # -L, as some servers have their files at another address
    type=$(ask -L -o file -w '%{content_type}' -H "$AT_OLD" "$OLD/xrpc/com.atproto.sync.getBlob?did=$DID&cid=$cid") &&
      [ "$(ask -H "$AT_NEW" -H "Content-Type: ${type:-application/octet-stream}" -X POST -T file "$NEW/xrpc/com.atproto.repo.uploadBlob" | jq -r '.blob.ref["$link"]')" = "$cid" ] || echo "$cid is still missing"
  done
  cursor=$(jq -r '.cursor // empty' <<< "$page")
  [ -n "$cursor" ] || break
done
left=$(ask -H "$AT_NEW" "$NEW/xrpc/com.atproto.repo.listMissingBlobs?limit=500" | jq '.blobs | length')
[ "$left" = 0 ] && echo 'All files are there' || { echo "$left files or more are still missing. Do step 3 again before you go on"; false; }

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

## From Bluesky's servers

You sign in at `https://bsky.social`, but that has no posts. Your account is at one of the servers behind it, such as `https://morel.us-east.host.bsky.network`, and only your DID says at which. Everything else on this page holds there too, and what is different is below.

**Nobody has done this with a real account yet by this page.** The program at bsky.social isn't public, so the tests have a stand-in for it (`tools/moves/entryway.mjs`), which is made of the reference's own code and of what Bluesky has written about it. From that an account comes here with goat, with curl, with PDS MOOver, and fetched by the new server. So each line says
what it rests on: "Bluesky", with a link, "tested", with that stand-in, or "not known".

| | | |
|---|---|---|
| **The address** | With goat don't name one. If you have named `https://bsky.social`, `migrate` ends with `failed exporting repo`. Nothing has changed for anybody then, and the new server has an account of yours that is off: [go on with that](#back-to-a-server-where-you-were-before). For curl it is fine as `OLD`, as the first step looks where your account is | [Bluesky](https://atproto.com/blog/repo-export): it gives no repository. The rest is tested |
| **Your password** | the one with which you sign in to the Bluesky app, and no app password. If a mail with a code comes when you sign in, it goes into `SIGN_IN_CODE` | tested |
| **A web page that signs you in** | takes you to `bsky.social`, which asks for that password. Look at the address | [Bluesky](https://docs.bsky.app/docs/advanced-guides/entryway): it signs the sessions. Tested with PDS MOOver |
| **The mail with the code for the DID** | goes to the address that your account has at Bluesky. The pages that move accounts say that it comes from `noreply@bsky.app` | tested, but for the sender |
| **How much at a time** | 3,000 requests in 5 minutes from one address, and each file is one. After that everything is `RateLimitExceeded` for some minutes. Then do the step for the files once more | [Bluesky](https://docs.bsky.app/docs/advanced-guides/rate-limits) |
| **Videos** | a post may have one of [300 MB](https://github.com/bluesky-social/atproto/blob/main/lexicons/app/bsky/embed/video.json), and few servers take that much. Ask the new one's operator before you go | Bluesky, in the lexicon |
| **`alice.bsky.social`** | can't come along. Whether it stays yours while you are away, or somebody else can have it, isn't said anywhere | not known |
| **Turning the old account off** | do it right after the last step. The server there may still ask with your old key, and once bsky.social has seen the new one it may refuse that. If `deactivate` ends with an error, sign in at bsky.social itself, as below | tested. How long the old key is good there is not known |
| **The Bluesky app** | go on with the new server in it: sign out, and sign in with the new server's address as the hosting provider. If it is still signed in at the old one, it may offer to reactivate your account. [Don't](https://jola.dev/posts/migrating-atproto-account-hard-way) | somebody who has moved |
| **Signing in there later** | your old password still opens the old account, which is off | [Bluesky](https://atproto.com/guides/account-migration), and tested |

```bash
goat account login --pds-host https://bsky.social -u "$DID" -p "$OLD_PASSWORD"
goat account deactivate
```

### And back

**Only whoever has had an account there can move there**, says [Bluesky](https://atproto.com/blog/incoming-migration) (September 2025): you sign in to the one that you had, bring your repository, and turn it on. So take the steps for ["Back to a server where you were before"](#back-to-a-server-where-you-were-before), with `NEW=https://bsky.social`
and the password that you had there. That is tested with goat and with PDS MOOver, with the stand-in as with other servers. Therefore don't delete the old account there if you may want to go back.

- It takes files of up to [50 MB](https://docs.bsky.app/docs/advanced-guides/rate-limits), and [1,000 a day](https://atproto.com/guides/account-migration). It still has those from before, and `missing-blobs` names the others.
- How large a repository it takes, and whether it takes [spaces](#an-account-with-spaces), is not known.

## Handles

- **Below the old server's name** (`alice.old.example.com`): it can't come along. You take one below the new server's name, or a domain of your own.
- **A domain of your own**: change nothing, and give it as the new handle. It leads to your DID by the DNS (a TXT record at `_atproto.alice.example.org` that says `did=did:plc:...`) or by a file
  (`https://alice.example.org/.well-known/atproto-did` with the DID in it), and the DID stays the same. The new server looks before it opens the account.
- **From now on a domain of your own**: move first, with a handle below the new server's name, and change it there afterwards.

Others see a new handle within minutes. Some keep the old one for up to a day.

## Large accounts

- **The code from the mail works for 15 minutes.** `goat account migrate` asks for it first. A file takes about a second between two servers that are far from each other, so with more than some
  hundred of them take the steps, where the code comes last.
- **Files.** A server lets an account upload so many in a day, 1,000 for instance, and may count those that an account brings with it too. Then go on with the files of `missing-blobs` the next day.
  Here those that your records name don't count for that, up to 50,000 a day. The largest upload is a setting of each server, and `describeServer` doesn't say it. Here it is 5 MB if the
  operator hasn't changed it, and larger videos are refused with a 413, `request entity too large`. A proxy in front of the server may take less than the server does (100 MB with Cloudflare for most). Then let [the server fetch them](#the-new-server-fetches-it).
  Of files over 8 MB a diamondback takes two at a time from an account. A tool that sends more at once has the others wait for up to 25 seconds, and what is refused then is among `missing-blobs`. So on a slow line send one or two at a time: of six files of 20 MB at once all came through with 30 Mbit/s, and two with 10. The commands here send one after the other.
- **The repository** goes in one request, whatever its size. If the server is behind a proxy such as Cloudflare's, that has a limit of its own for one request, which is 100 MB for most. A million records are about 330 MB. A diamondback
  takes 5 GB. A very large repository may be more than another server takes, so ask its operator before you begin: they may have a setting for it. Nothing is lost if it is refused, as you are still where you were.
- **Patience.** `goat repo import` waits for 5 minutes, and so does everything that is made with Node's `fetch`, unless it says otherwise. `curl` waits for as long as it takes. If the client has given up, look at
  `checkAccountStatus`: the server may have got further than the client knows.

### The new server fetches it

A diamondback can fetch the repository and all files from the old server by itself, if its operator allows that (`DIAMONDBACK_PULL`). Then nothing goes through your computer, no proxy in front of the new server is in the way, and
the server goes on by itself after whatever breaks off: if the old one is away, it tries again for some days. This takes the place of steps 2 and 3 for curl, and the account has to be off at the new server and still active at the old one:

```bash
pull="$NEW/xrpc/at.hailey.diamondback"
ask -H "$AT_NEW" -X POST "$pull.startPull" | jq
until [ "$(ask -H "$AT_NEW" "$pull.getPull" | tee pull.json | jq -r .state)" != running ]; do sleep 5; done
jq . pull.json
[ "$(jq -r .state pull.json)" = done ] || { echo 'Not all of it is there'; false; }
```

At the end `state` has to be `done`, and `missing` in `blobs` 0. If something is in the way, `problem` says what, and `nextTryAt` when it tries again. You can turn your computer off meanwhile and ask later. `stopPull` ends it, and what has come stays. An answer
with `MethodNotImplemented` means that this server doesn't do it.

**Some servers have their files at another address** and send whoever asks there. This server doesn't go there, so the pull ends as `failed` once the repository is here. Go on with step 3, which brings the files. If `fetched` stays as it is while `nextTryAt` gets later and later, end the pull with `stopPull` and do the same.
A diamondback from before 2026-12-24 does that with such servers, and with those that send large files without saying how long they are.

With goat it is the same: create the account (step 1), start the pull with curl, and go on with step 5.

### A repository that is larger than a proxy lets through

A diamondback also takes the file in pieces, by the IETF's draft for [resumable uploads](https://datatracker.ietf.org/doc/draft-ietf-httpbis-resumable-upload/). Each piece is a request of its own, so it may be as small as the proxy wants it, and a connection that breaks off costs one piece and no more.
This takes the place of step 2 for curl:

```bash
PIECE=90000000                        # bytes. Less than what the proxy lets through
ask -o repo.car "$OLD/xrpc/com.atproto.sync.getRepo?did=$DID"
header() { tr -d '\r' | sed -n "s/^$1: //Ip"; }
place=$NEW$(ask -D - -o /dev/null -H "$AT_NEW" -H 'Upload-Complete: ?0' -H 'Content-Type: application/vnd.ipld.car' -d '' "$NEW/xrpc/com.atproto.repo.importRepo" | header Location)
[ "$place" != "$NEW" ] || { echo 'This server takes no pieces, so this is not the way'; false; }

# If this stops in the middle, do it again. It goes on where the server is.
size=$(wc -c < repo.car)
while offset=$(ask -I -H "$AT_NEW" "$place" | header Upload-Offset) && [ "$offset" -lt "$size" ]; do
  tail -c "+$((offset + 1))" repo.car | head -c "$PIECE" > piece
  last=$([ $((offset + $(wc -c < piece))) = $((size)) ] && echo 1 || echo 0)
  ask -H "$AT_NEW" -H "Upload-Offset: $offset" -H "Upload-Complete: ?$last" -H 'Content-Type: application/partial-upload' -X PATCH -T piece "$place"
done
[ "$offset" = $((size)) ] || { echo 'Not all of it is there. Once more from the last comment on'; false; }
```

The last piece is answered when the repository has been imported, so that takes longer than the others. What has come stays for a day after the last piece, and nothing of it is in the account before all of it is there.

## Accounts that aren't like others

### did:web

Your DID is a file on a domain of your own, so no server can change it, and there is no code from a mail. Do the steps for goat or curl without the sixth. In its place, ask the new server what your
document has to say, and write that into `https://YOUR.DOMAIN/.well-known/did.json`:

```bash
goat account plc recommended          # at the new server
```

`verificationMethods.atproto`, without the `did:key:` in front, is the `publicKeyMultibase` of the key with the id `#atproto`, and `atproto_kem`, if it is there, that of `#atproto_kem`, the endpoint is the one of the service `#atproto_pds`, and `alsoKnownAs` has your handle.
Then activate the account.

### An account with spaces

[Permissioned spaces](https://atproto.com/specs) are apart from the repository, and few tools move them yet: PDS MOOver does, and with curl these lines do, **between the third step and the fourth**. The new server has to have spaces too (`DIAMONDBACK_SPACES`). First come the spaces that are yours, with their members and
their rules, and then what you have written in any space. What others have written in yours stays with them, and their servers find the new place by your DID.

```bash
# each FIELD of all pages of a list: all URL FIELD
all() { local page cursor=; while page=$(ask -H "$AT_OLD" "$1${cursor:+&cursor=$cursor}"); do jq -r "$2" <<< "$page"; cursor=$(jq -r '.cursor // empty' <<< "$page"); [ -n "$cursor" ] || break; done; }
spaces=com.atproto.space

for space in $(all "$OLD/xrpc/$spaces.listSpaces?limit=100" '.spaces[].space' | grep "^at:space/$DID/"); do
  type=$(ask -o file -w '%{content_type}' -H "$AT_OLD" "$OLD/xrpc/$spaces.exportSpaceMeta?space=$space")
  ask -H "$AT_NEW" -H "Content-Type: $type" -X POST -T file "$NEW/xrpc/$spaces.importSpaceMeta"
done
for space in $(all "$OLD/xrpc/$spaces.listSpaces?limit=100" '.spaces[] | select(.repoRev) | .space'); do
  type=$(ask -o file -w '%{content_type}' -H "$AT_OLD" "$OLD/xrpc/$spaces.getRepo?space=$space&repo=$DID")
  ask -H "$AT_NEW" -H "Content-Type: $type" -X POST -T file "$NEW/xrpc/$spaces.importRepo"
  for cid in $(all "$OLD/xrpc/$spaces.listBlobs?space=$space&repo=$DID" '.cids[]'); do
    type=$(ask -L -o file -w '%{content_type}' -H "$AT_OLD" "$OLD/xrpc/$spaces.getBlob?space=$space&repo=$DID&cid=$cid")
    ask -o /dev/null -H "$AT_NEW" -H "Content-Type: $type" -X POST -T file "$NEW/xrpc/com.atproto.repo.uploadBlob"
  done
done
```

Then compare what `listSpaces` says at both servers. `checkAccountStatus` and `missing-blobs` say nothing of spaces. Servers of others remember for up to an hour where you were, and what somebody writes in your space meanwhile may show there only with the next thing that they write.

### Back to a server where you were before

It may still have your account, turned off. Then you can't open another one there. Take the steps for goat, with that server as `NEW` and the password that you had there as `NEW_PASSWORD`. In place of the first step sign in to the account that you have:

```bash
NEW_SIGN_IN_CODE=                     # empty at first. A code from a mail, if signing in there takes one
old account login -u "$WHO" -p "$OLD_PASSWORD" --auth-factor-token "$SIGN_IN_CODE"
DID=$(goat resolve --did "$WHO")
new account login --pds-host "$NEW" -u "$DID" -p "$NEW_PASSWORD" --auth-factor-token "$NEW_SIGN_IN_CODE"
```

You have the handle again that you had there. The repository that you bring takes the place of the old one: what you have deleted elsewhere is gone here too.

### An account that was taken down

It may leave a diamondback server. Its owner signs in with `"allowTakendown": true` in the body of `createSession`. goat and most pages don't offer that, but with curl you add it to `session`, and send
`-H "$AT_OLD"` with getRepo and getBlob too. The birth date isn't in the preferences that such a session sees. Some servers don't let such an account go, and then their operator has to help.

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

public() { goat key inspect "$1" | grep -o 'did:key:.*'; }
send() { goat plc sign --plc-signing-key "$OWN_SECRET" operation.json > signed.json && goat plc submit --did "$DID" signed.json; }

# 1. A new signing key for the account, which speaks for it for as long as this takes
goat key generate --terse > signing.key
SIGNING=$(cat signing.key)
goat plc update --atproto-key "$(public "$SIGNING")" "$DID" > operation.json
send

# 2. An account at the new server, for the same DID
NEW_DID=$(goat pds describe "$NEW" | jq -r .did)
TOKEN=$(goat account service-auth-offline --atproto-signing-key "$SIGNING" --iss "$DID" --lxm com.atproto.server.createAccount --aud "$NEW_DID")
goat account create --pds-host "$NEW" --existing-did "$DID" --service-auth "$TOKEN" --handle "$NEW_HANDLE" --email "$EMAIL" --password "$NEW_PASSWORD" --invite-code "$INVITE"

# 3. What you have a copy of
goat account login --pds-host "$NEW" -u "$DID" -p "$NEW_PASSWORD"
goat repo import repo.car
goat account missing-blobs | cut -f1 | while read -r cid; do goat blob upload "blobs/$cid" > /dev/null; done

# 4. The new server's keys and address into the DID, behind your own key, and on
goat account plc recommended > recommended.json
goat plc update --pds "$NEW" --handle "$NEW_HANDLE" "$DID" |
  jq --arg own "$(public "$OWN_SECRET")" --slurpfile new recommended.json '.rotationKeys = [$own] + $new[0].rotationKeys | .verificationMethods = $new[0].verificationMethods' > operation.json
send
goat account activate
```

**The old server's key is out of your DID after the last step.** As long as it is in there, whoever has it can change where your account lives, and `goat plc update` alone only adds keys. If you have more keys of your own in the DID, look at `goat plc data "$DID"` before that step, and write them all: `[$own, "did:key:zQ3sh..."]` in the place of `[$own]`.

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
| `AuthFactorTokenRequired` | signing in takes a code too, and it has just been mailed, or it takes a touch of your YubiKey: the message says which. See "Before you go" |
| `failed exporting repo` with `bsky.social` in it | goat was told that address. See [From Bluesky's servers](#from-blueskys-servers) |
| 413 `PayloadTooLarge`, or a 413 with a page of HTML | the first is the server's: a file is larger than it takes, or the repository is. The second comes from a proxy in front of it: ask the operator for a way past it |
| `The repository isn't whole: ...` | the import was cut off. Send the same file again, then activate |
| `DID document atproto_pds service endpoint does not match PDS public url`, `Server rotation key not included in PLC DID data` | step 6 hasn't happened yet, or named something else. Look at `goat account plc current` |
| `RateLimitExceeded` | wait until the time in the header `RateLimit-Reset`, and go on where you were |
| `failed uploading blob`, or `API request failed (HTTP 400): InvalidRequest` for each file, with goat | goat doesn't say of what type a file is, and some servers take none without a type. curl says it, so [bring them with that](#files-that-stayed-behind) |
| Pictures are missing after the move | `goat account missing-blobs` at the new server names them. As long as the old one still has the account, [these lines](#files-that-stayed-behind) bring them |
| Others see the account as deactivated, or your posts don't show | wait for some minutes. The old server's "off" may have reached others after the new one's "on", and a diamondback says its own once more after a minute. If it stays so, turn the account off and on again at the new server (`goat account deactivate`, `goat account activate`) |

### Files that stayed behind

The old server still has them, also if the account is off there by now. Go through the lines of ["With curl"](#with-curl) that stand above its first step, with the values that you moved with, then through these, and then through its third step:

```bash
old=$(session "$OLD" "$WHO" "$OLD_PASSWORD" "$SIGN_IN_CODE")
DID=$(jq -r .did <<< "$old")
AT_OLD="Authorization: Bearer $(jq -r .accessJwt <<< "$old")"
AT_NEW="Authorization: Bearer $(session "$NEW" "$DID" "$NEW_PASSWORD" | jq -r .accessJwt)"
# Where the DID lived before. For a did:web write the old server's address yourself.
OLD=$(ask "https://plc.directory/$DID/log/audit" | jq -r --arg new "$NEW" '[.[].operation | .services.atproto_pds.endpoint // .service | select(. != null and . != $new)] | last')
```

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
- `DIAMONDBACK_BLOB_LIMIT` is 5 MB if you don't set it. **For people who come from Bluesky's servers set it to `300000000`**: a post in Bluesky's app may have a video of [300 MB](https://github.com/bluesky-social/atproto/blob/main/lexicons/app/bsky/embed/video.json), and whoever has some can't bring them otherwise. Do that only with the commit that [the README](../README.md#settings) names
  or a later one, for the reason that it gives. It costs no memory worth mentioning, but the disk: each video takes what it has, and the backup as much again. An account may upload 1,000 files a day, which would be 300 GB, and one that moves in as many as its records name. So set `DIAMONDBACK_ACCOUNT_BLOBS` with it, such as `20000000000` for 20 GB. Whoever has more by then can't bring the rest.
- An upload that comes packed (`Content-Encoding`) may have 8 MiB once it is unpacked. Larger ones have to come as they are, and all tools on this page send them so.
- `DIAMONDBACK_PULL=true` lets accounts that move here have this server fetch their data.
- `DIAMONDBACK_ACCOUNT_BLOBS` limits what the files of one account may take. An account that moves in may upload 50,000 files a day, if its records name them, so without that limit it is the free space on the disk that ends it (`DIAMONDBACK_KEEP_FREE`).
- A proxy in front must take the whole repository in one request, and wait until the server has answered.
- Which of all this is ours and not the reference's is in [SURFACE.md](SURFACE.md), and what an app needs for it in [crates/server/OAUTH.md](../crates/server/OAUTH.md), "Moving away with an app".
